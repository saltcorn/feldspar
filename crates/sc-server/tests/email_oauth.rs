//! Settings → Email's OAuth 2.0 sending methods end to end, through the
//! assembled router, against a fake provider on a real port:
//!
//! - *Authorize* (`authorizeEmail`) → `/_feldspar/oauth/consent/{id}` in the
//!   admin's browser → the provider → the shared callback → the completion,
//!   which stores the tokens in the email settings (never in the browser) and
//!   sends the browser back to the settings screen;
//! - a send with an access token that has lapsed renews it with the refresh
//!   token first, and signs in to SMTP with `AUTH XOAUTH2`;
//! - `microsoft_graph` needs no SMTP host, and its transport posts the message
//!   to Graph's `sendMail` with the access token.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(
    clippy::disallowed_methods,
    reason = "test code: it drives its own servers, tasks and channels; the replacements are for production paths"
)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header};
use base64::Engine;
use sc_api::auth::{CSRF_COOKIE, CSRF_HEADER};
use sc_auth::SessionStore;
use sc_catalog::Catalog;
use sc_config::{
    AUTH_MICROSOFT_GRAPH, AUTH_OAUTH2, EMAIL_FROM, OAuthTokens, SMTP_AUTH_METHOD, SMTP_HOST,
    SMTP_OAUTH_AUTHORIZATION_URL, SMTP_OAUTH_CLIENT_ID, SMTP_OAUTH_CLIENT_SECRET,
    SMTP_OAUTH_SCOPES, SMTP_OAUTH_TOKEN_URL, SMTP_PORT, SMTP_SECURITY, SMTP_USERNAME,
};
use sc_email::Mailer;
use sc_server::{
    AppMounts, OAUTH_BINDING_COOKIE, ServerConfig, admin_handlers, build_router_with_apps,
};
use sc_test_harness::{TestDb, TestServer, TestSmtp};
use sc_types::SECRET_SENTINEL;
use serde_json::{Value, json};
use tower::ServiceExt;

const HOST: &str = "localhost";

/// One browser: its cookies, and the last response's `Location`.
struct Browser {
    router: Router,
    cookies: HashMap<String, String>,
    location: Option<String>,
}

impl Browser {
    async fn send(&mut self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, HOST);
        if !self.cookies.is_empty() {
            let jar = (self.cookies.iter())
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ");
            builder = builder.header(header::COOKIE, jar);
        }
        if method != "GET"
            && let Some(csrf) = self.cookies.get(CSRF_COOKIE)
        {
            builder = builder.header(CSRF_HEADER, csrf);
        }
        let request = match body {
            Some(b) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&b).unwrap()))
                .unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        };
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        self.location = response
            .headers()
            .get(header::LOCATION)
            .map(|v| v.to_str().unwrap().to_owned());
        for line in response.headers().get_all(header::SET_COOKIE) {
            let pair = line.to_str().unwrap().split(';').next().unwrap_or("");
            if let Some((name, value)) = pair.split_once('=') {
                if value.is_empty() {
                    self.cookies.remove(name);
                } else {
                    self.cookies.insert(name.to_owned(), value.to_owned());
                }
            }
        }
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        let value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        (status, value)
    }
}

fn query_of(url: &str) -> HashMap<String, String> {
    let query = url.split_once('?').map_or("", |(_, q)| q);
    let query = query.split_once('#').map_or(query, |(q, _)| q);
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (decode(k), decode(v)))
        .collect()
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                out.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap());
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8(out).unwrap()
}

/// What the fake provider was asked.
#[derive(Default)]
struct Heard {
    /// Every token request's form.
    token_requests: Vec<HashMap<String, String>>,
    /// Every `sendMail`: its `Authorization` header and body.
    sent: Vec<(String, Value)>,
}

/// A fake provider: a token endpoint that grants `at-<code>` for a code and
/// `at-renewed` for a refresh token, and a Graph `sendMail`.
async fn fake_provider(heard: Arc<Mutex<Heard>>) -> String {
    let token = {
        let heard = heard.clone();
        move |body: String| {
            let heard = heard.clone();
            async move {
                let form = query_of(&format!("?{body}"));
                heard.lock().unwrap().token_requests.push(form.clone());
                if form.get("client_secret").map(String::as_str) != Some("csecret") {
                    return (
                        StatusCode::BAD_REQUEST,
                        axum::Json(json!({ "error": "invalid_client" })),
                    );
                }
                let answer = match form.get("grant_type").map(String::as_str) {
                    Some("authorization_code") => json!({
                        "access_token": format!("at-{}", form["code"]),
                        "refresh_token": "rt-1",
                        "expires_in": 3600,
                        "token_type": "Bearer",
                    }),
                    Some("refresh_token")
                        if form.get("refresh_token").map(String::as_str) == Some("rt-1") =>
                    {
                        json!({
                            "access_token": "at-renewed",
                            "refresh_token": "rt-2",
                            "expires_in": 3600,
                            "token_type": "Bearer",
                        })
                    }
                    _ => {
                        return (
                            StatusCode::BAD_REQUEST,
                            axum::Json(json!({ "error": "invalid_grant" })),
                        );
                    }
                };
                (StatusCode::OK, axum::Json(answer))
            }
        }
    };
    let send_mail = move |headers: HeaderMap, axum::Json(body): axum::Json<Value>| {
        let heard = heard.clone();
        async move {
            let auth = headers
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_owned();
            heard.lock().unwrap().sent.push((auth, body));
            StatusCode::ACCEPTED
        }
    };
    let app = Router::new()
        .route("/token", axum::routing::post(token))
        .route("/v1.0/me/sendMail", axum::routing::post(send_mail));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{addr}")
}

/// A router over a real database, and an admin signed in.
async fn setup() -> sc_error::Result<(Browser, Arc<Catalog>, TestDb)> {
    let TestServer { db, catalog, .. } = TestServer::builder().build().await?;
    sc_auth::bootstrap(&catalog).await?;
    sc_config::bootstrap(&catalog).await?;
    let apps = Arc::new(AppMounts::new(catalog.clone()));
    let router = build_router_with_apps(
        &sc_api::admin_endpoints(),
        admin_handlers(catalog.clone(), apps.clone()),
        Arc::new(SessionStore::default()),
        &ServerConfig::default(),
        apps,
    )?;
    let mut admin = Browser {
        router,
        cookies: HashMap::new(),
        location: None,
    };
    admin.send("GET", "/api/auth/status", None).await;
    let (status, body) = admin
        .send(
            "POST",
            "/api/first-user",
            Some(json!({ "email": "admin@example.com", "password": "hunter2pass" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    Ok((admin, catalog, db))
}

/// Save the OAuth settings for `method` through the settings screen's save:
/// its answer.
async fn save_oauth_settings(
    admin: &mut Browser,
    provider: &str,
    method: &str,
    smtp_port: u16,
    security: &str,
) -> (StatusCode, Value) {
    admin
        .send(
            "POST",
            "/api/settings",
            Some(json!({ "values": {
                SMTP_AUTH_METHOD: method,
                SMTP_HOST: if method == AUTH_OAUTH2 { "127.0.0.1" } else { "" },
                SMTP_PORT: smtp_port,
                SMTP_SECURITY: security,
                SMTP_USERNAME: "ada@example.com",
                EMAIL_FROM: "Ada <ada@example.com>",
                SMTP_OAUTH_AUTHORIZATION_URL: format!("{provider}/authorize"),
                SMTP_OAUTH_TOKEN_URL: format!("{provider}/token"),
                SMTP_OAUTH_CLIENT_ID: "cid",
                SMTP_OAUTH_CLIENT_SECRET: "csecret",
                SMTP_OAUTH_SCOPES: "offline_access https://outlook.office.com/SMTP.Send",
            }})),
        )
        .await
}

/// Press *Authorize* and consent at the provider with `code`: where the
/// browser is sent at the end.
async fn authorize(admin: &mut Browser, provider: &str, code: &str) -> String {
    let (status, begun) = admin
        .send(
            "POST",
            "/api/settings/email/authorize",
            Some(json!({ "return_to": "/#/settings/email" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{begun}");
    let url = begun["url"].as_str().unwrap().to_owned();
    assert!(url.starts_with("/_feldspar/oauth/consent/"), "{url}");

    let (status, _) = admin.send("GET", &url, None).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let to_provider = admin.location.clone().unwrap();
    assert!(
        to_provider.starts_with(&format!("{provider}/authorize?")),
        "{to_provider}"
    );
    assert!(admin.cookies.contains_key(OAUTH_BINDING_COOKIE));
    let params = query_of(&to_provider);
    assert_eq!(params["client_id"], "cid");
    assert_eq!(
        params["scope"],
        "offline_access https://outlook.office.com/SMTP.Send"
    );
    assert_eq!(
        params["redirect_uri"],
        format!("http://{HOST}/_feldspar/oauth/callback"),
        "the same callback every flow uses"
    );
    let (status, _) = admin
        .send(
            "GET",
            &format!(
                "/_feldspar/oauth/callback?code={code}&state={}",
                params["state"]
            ),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let complete = admin.location.clone().unwrap();
    let complete = complete
        .strip_prefix(&format!("http://{HOST}"))
        .unwrap()
        .to_owned();
    let (status, page) = admin.send("GET", &complete, None).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    page.as_str().unwrap_or_default().to_owned()
}

#[tokio::test]
async fn smtp_with_oauth2_is_authorized_renewed_and_signed_in_with_xoauth2() -> sc_error::Result<()>
{
    let (mut admin, catalog, _db) = setup().await?;
    let heard = Arc::new(Mutex::new(Heard::default()));
    let provider = fake_provider(heard.clone()).await;
    let smtp = TestSmtp::start().await?;

    // Not before the method is an OAuth one.
    let (status, refused) = admin
        .send("POST", "/api/settings/email/authorize", Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");

    // Over `none` the access token would cross the network in the clear.
    let (status, refused) =
        save_oauth_settings(&mut admin, &provider, AUTH_OAUTH2, smtp.port(), "none").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(refused.to_string().contains("in the clear"), "{refused}");
    let (status, saved) =
        save_oauth_settings(&mut admin, &provider, AUTH_OAUTH2, smtp.port(), "starttls").await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(
        saved["values"][SMTP_OAUTH_CLIENT_SECRET],
        json!(SECRET_SENTINEL),
        "the client secret is a secret"
    );

    let (_, status) = admin.send("GET", "/api/settings/email/status", None).await;
    assert_eq!(status["method"], json!(AUTH_OAUTH2));
    assert_eq!(status["authorized"], json!(false));

    let page = authorize(&mut admin, &provider, "one").await;
    assert!(
        page.contains("/#/settings/email"),
        "back to the screen: {page}"
    );
    assert!(!page.contains("oauth_error"), "{page}");
    assert!(
        !page.contains("at-one"),
        "the token never reaches the browser"
    );

    let tokens = sc_config::oauth_tokens(&catalog).await?.expect("stored");
    assert_eq!(tokens.access_token.expose(), "at-one");
    assert_eq!(tokens.refresh_token.as_ref().unwrap().expose(), "rt-1");
    assert_eq!(tokens.client_id, "cid");
    assert!(tokens.expires_at.is_some() && tokens.authorized_at.is_some());
    let (_, status) = admin.send("GET", "/api/settings/email/status", None).await;
    assert_eq!(status["authorized"], json!(true), "{status}");

    // The token has lapsed: the send renews it first, and signs in with the
    // new one.
    sc_config::store_oauth_tokens(
        &catalog,
        &OAuthTokens {
            expires_at: Some(chrono::Utc::now() - chrono::Duration::minutes(1)),
            ..tokens
        },
    )
    .await?;
    let settings = sc_config::EmailSettings::load(&catalog).await?.unwrap();
    let token =
        sc_email::oauth::access_token(&catalog, settings.auth.oauth_client().unwrap()).await?;
    // `TestSmtp` speaks no TLS, so the transport is pointed at it in the clear
    // — which only a test can do, since the save refuses it.
    let plain = sc_config::EmailSettings {
        security: sc_config::SmtpSecurity::None,
        ..settings.clone()
    };
    let mailer = sc_email::SmtpMailer::with_access_token(&plain, token)?;
    let mut email = sc_email::Email::new(settings.from.clone());
    email.to = sc_email::parse_recipients("bob@example.com")?;
    email.subject = "Hello".to_owned();
    email.text = Some("Hello, Bob.".to_owned());
    mailer.send(&email).await?;
    let message = smtp.message().await?;
    let xoauth2 = base64::engine::general_purpose::STANDARD
        .encode("user=ada@example.com\x01auth=Bearer at-renewed\x01\x01");
    assert!(
        message
            .transcript()
            .contains(&format!("AUTH XOAUTH2 {xoauth2}")),
        "{}",
        message.transcript()
    );
    let renewed = sc_config::oauth_tokens(&catalog).await?.unwrap();
    assert_eq!(renewed.access_token.expose(), "at-renewed");
    assert_eq!(
        renewed.refresh_token.as_ref().unwrap().expose(),
        "rt-2",
        "the rotated refresh token is kept"
    );
    let refresh = heard.lock().unwrap().token_requests.last().unwrap().clone();
    assert_eq!(refresh["grant_type"], "refresh_token");
    assert_eq!(refresh["client_id"], "cid");

    // Another client id: the stored consent is not for it.
    sc_config::set_config(&catalog, SMTP_OAUTH_CLIENT_ID, json!("other")).await?;
    let settings = sc_config::EmailSettings::load(&catalog).await?.unwrap();
    let refused = sc_email::configured_mailer(&catalog, &settings)
        .await
        .err()
        .expect("refused")
        .to_string();
    assert!(refused.contains("Authorize"), "{refused}");
    Ok(())
}

#[tokio::test]
async fn microsoft_graph_needs_no_host_and_posts_to_send_mail() -> sc_error::Result<()> {
    let (mut admin, catalog, _db) = setup().await?;
    let heard = Arc::new(Mutex::new(Heard::default()));
    let provider = fake_provider(heard.clone()).await;

    let (status, saved) =
        save_oauth_settings(&mut admin, &provider, AUTH_MICROSOFT_GRAPH, 587, "starttls").await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let settings = sc_config::EmailSettings::load(&catalog)
        .await?
        .expect("Graph is a transport without an SMTP host");
    assert!(matches!(
        settings.auth,
        sc_config::SmtpAuth::MicrosoftGraph(_)
    ));
    let (_, status) = admin.send("GET", "/api/settings/email/status", None).await;
    assert_eq!(status["configured"], json!(true));
    assert_eq!(status["method"], json!(AUTH_MICROSOFT_GRAPH));

    // Sending before anybody authorized says what to do.
    let (status, refused) = admin
        .send("POST", "/api/settings/email/test", Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(refused.to_string().contains("Authorize"), "{refused}");

    let page = authorize(&mut admin, &provider, "graph").await;
    assert!(!page.contains("oauth_error"), "{page}");
    let token =
        sc_email::oauth::access_token(&catalog, settings.auth.oauth_client().unwrap()).await?;
    assert_eq!(token, "at-graph");

    // The transport itself, pointed at the fake Graph.
    let mailer = sc_email::GraphMailer::at(
        &format!("{provider}/v1.0/me/sendMail"),
        token,
        settings.from.clone(),
    );
    let mut email = sc_email::Email::new(settings.from.clone());
    email.to = sc_email::parse_recipients("Bob <bob@example.com>, carol@example.com")?;
    email.bcc = sc_email::parse_recipients("dave@example.com")?;
    email.subject = "Hello".to_owned();
    email.text = Some("Hello.".to_owned());
    email.html = Some("<p>Hello.</p>".to_owned());
    email.attachments = vec![sc_email::Attachment {
        filename: "a.txt".to_owned(),
        content_type: "text/plain".to_owned(),
        bytes: b"abc".to_vec(),
    }];
    mailer.send(&email).await?;
    let heard = heard.lock().unwrap();
    let (auth, body) = heard.sent.last().unwrap();
    assert_eq!(auth, "Bearer at-graph");
    let message = &body["message"];
    assert_eq!(message["subject"], json!("Hello"));
    assert_eq!(
        message["body"],
        json!({ "contentType": "HTML", "content": "<p>Hello.</p>" })
    );
    assert_eq!(
        message["toRecipients"],
        json!([
            { "emailAddress": { "address": "bob@example.com", "name": "Bob" } },
            { "emailAddress": { "address": "carol@example.com" } },
        ])
    );
    assert_eq!(
        message["bccRecipients"],
        json!([{ "emailAddress": { "address": "dave@example.com" } }])
    );
    assert_eq!(
        message["from"],
        json!({ "emailAddress": { "address": "ada@example.com", "name": "Ada" } })
    );
    assert_eq!(message["attachments"][0]["contentBytes"], json!("YWJj"));
    assert_eq!(body["saveToSentItems"], json!(true));
    Ok(())
}
