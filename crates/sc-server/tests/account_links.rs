//! The links an administrator makes for a user (design §7.2): the password
//! email with its built-in page, and the impersonation link. Driven through
//! the real router against Postgres, with a recording mailer.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use sc_action::{ActionRegistry, TriggerDispatcher};
use sc_api::auth::{CSRF_COOKIE, CSRF_HEADER};
use sc_app::{ApiConfig, Application, AssetBundle, CodeFramework, FrameworkRef};
use sc_auth::{
    NewOAuthClient, RoleDef, SessionScope, SessionStore, User, authenticate, create_user,
    save_role, set_user_disabled,
};
use sc_catalog::{Catalog, SecretKey};
use sc_email::{Mailer, RecordingMailer};
use sc_server::{
    AppMounts, MountedApp, SESSION_COOKIE, ServerConfig, admin_handlers, build_router_with_apps,
    default_js_evaluator,
};
use sc_test_harness::{TestDb, TestServer};
use sc_types::Role;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

const ADMIN_HOST: &str = "example.com";
const NOTES: &str = "notes.example.com";
const OTHER: &str = "other.example.com";
const PASSWORD: &str = "correct-horse";
const MEMBER: Role = Role::of(80);

struct Fixture {
    router: Router,
    catalog: Arc<Catalog>,
    apps: Arc<AppMounts>,
    sessions: Arc<SessionStore>,
    mailer: Arc<RecordingMailer>,
    ids: HashMap<String, Uuid>,
    admin: User,
    ann: User,
    db: TestDb,
}

async fn setup() -> sc_error::Result<Fixture> {
    let TestServer { db, catalog, .. } = TestServer::builder().build().await?;
    catalog.set_secret_key(SecretKey::generate()?);
    sc_auth::bootstrap(&catalog).await?;
    sc_app::bootstrap(&catalog).await?;
    sc_catalog::bootstrap_table_meta(&catalog).await?;
    sc_config::bootstrap(&catalog).await?;
    sc_config::set_config(&catalog, sc_config::IMPERSONATION_LINKS, json!(true)).await?;
    save_role(&catalog, &RoleDef::new(MEMBER, "Member")).await?;
    let admin = create_user(&catalog, "admin@example.com", PASSWORD, Role::ADMIN).await?;
    let ann = create_user(&catalog, "ann@example.com", PASSWORD, MEMBER).await?;

    let mailer = Arc::new(RecordingMailer::sending_as(
        sc_config::parse_mailbox("Feldspar <noreply@example.com>").unwrap(),
    ));
    let dispatcher = Arc::new(
        TriggerDispatcher::new(Arc::new(ActionRegistry::new()))
            .with_mailer(mailer.clone() as Arc<dyn Mailer>),
    );
    let apps = Arc::new(
        AppMounts::new(catalog.clone())
            .with_base_domain(Some(ADMIN_HOST.to_owned()))
            .with_evaluator(default_js_evaluator())
            .with_triggers(dispatcher),
    );
    let mut ids = HashMap::new();
    for subdomain in ["notes", "other", "staff"] {
        let framework = FrameworkRef::new("none")
            .with("store", "site")
            .with("source", subdomain);
        let mut app = Application::new(subdomain, subdomain, framework)
            .with_api(ApiConfig::new("rest", "/api"))
            .identity_provider(true);
        app.attributes
            .insert(sc_app::API_TOKENS_ATTRIBUTE.to_owned(), json!(true));
        if subdomain == "staff" {
            app.min_role = Role::of(40);
        }
        let app = sc_app::save_application(&catalog, &app).await?;
        ids.insert(subdomain.to_owned(), app.id.0);
        let app = sc_app::load_application(&catalog, app.id).await?.unwrap();
        apps.mount(MountedApp::new_with(
            app,
            Arc::new(CodeFramework::new(
                "code",
                AssetBundle::new().with("index.html", "<!doctype html>"),
            )),
            &catalog,
            apps.evaluator(),
            apps.triggers(),
        )?)?;
    }
    let sessions = Arc::new(SessionStore::database(catalog.clone()));
    let router = build_router_with_apps(
        &sc_api::admin_endpoints(),
        admin_handlers(catalog.clone(), apps.clone()),
        sessions.clone(),
        &ServerConfig {
            base_domain: Some(ADMIN_HOST.to_owned()),
            ..ServerConfig::default()
        },
        apps.clone(),
    )?;
    Ok(Fixture {
        router,
        catalog,
        apps,
        sessions,
        mailer,
        ids,
        admin,
        ann,
        db,
    })
}

struct Answer {
    status: StatusCode,
    text: String,
    set_cookie: Vec<String>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or(Value::Null)
    }
}

/// A browser on one host.
struct Browser {
    router: Router,
    host: &'static str,
    cookies: HashMap<String, String>,
}

impl Browser {
    async fn new(fx: &Fixture, host: &'static str) -> Browser {
        let mut browser = Browser {
            router: fx.router.clone(),
            host,
            cookies: HashMap::new(),
        };
        browser.get("/").await;
        browser
    }

    async fn admin(fx: &Fixture) -> Browser {
        let mut browser = Browser::new(fx, ADMIN_HOST).await;
        let token = fx.sessions.login(fx.admin.clone()).await.unwrap();
        browser.cookies.insert(SESSION_COOKIE.to_owned(), token);
        browser
    }

    async fn send(&mut self, method: &str, path: &str, kind: &str, body: String) -> Answer {
        let jar = self
            .cookies
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, self.host)
            .header(header::COOKIE, jar)
            .header(header::CONTENT_TYPE, kind);
        if method != "GET"
            && let Some(csrf) = self.cookies.get(CSRF_COOKIE)
        {
            request = request.header(CSRF_HEADER, csrf);
        }
        let response = self
            .router
            .clone()
            .oneshot(request.body(Body::from(body)).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let set_cookie: Vec<String> = response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .map(|v| v.to_str().unwrap().to_owned())
            .collect();
        for line in &set_cookie {
            let pair = line.split(';').next().unwrap();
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
        Answer {
            status,
            text: String::from_utf8_lossy(&bytes).into_owned(),
            set_cookie,
        }
    }

    async fn get(&mut self, path: &str) -> Answer {
        self.send("GET", path, "text/plain", String::new()).await
    }

    async fn post(&mut self, path: &str, body: Value) -> Answer {
        self.send("POST", path, "application/json", body.to_string())
            .await
    }

    async fn form(&mut self, path: &str, body: String) -> Answer {
        self.send("POST", path, "application/x-www-form-urlencoded", body)
            .await
    }

    async fn whoami(&mut self) -> Option<String> {
        let answer = self.get("/api/whoami").await;
        answer.json()["email"].as_str().map(str::to_owned)
    }

    async fn impersonate(&mut self, token: &str) -> Answer {
        self.form("/_feldspar/impersonate", format!("token={token}&go=1"))
            .await
    }
}

async fn ask_link(fx: &Fixture, user: &User, app: &str) -> Answer {
    let path = format!("/api/users/{}/impersonation-link", user.id());
    Browser::admin(fx)
        .await
        .post(&path, json!({ "app": fx.ids[app] }))
        .await
}

/// The token of a fresh link to `notes` as Ann.
async fn link(fx: &Fixture) -> String {
    let answer = ask_link(fx, &fx.ann, "notes").await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    let url = answer.json()["url"].as_str().unwrap().to_owned();
    url.strip_prefix("http://notes.example.com/_feldspar/impersonate#token=")
        .unwrap_or_else(|| panic!("{url}"))
        .to_owned()
}

async fn email(fx: &Fixture, user: &User, app: &str, kind: &str) -> Answer {
    let path = format!("/api/users/{}/password-email", user.id());
    Browser::admin(fx)
        .await
        .post(&path, json!({ "app": fx.ids[app], "kind": kind }))
        .await
}

fn mailed_token(fx: &Fixture) -> String {
    let sent = fx.mailer.sent();
    let text = sent.last().unwrap().text.clone().unwrap();
    let prefix = "http://notes.example.com/_feldspar/set-password#token=";
    let start = text.find(prefix).unwrap_or_else(|| panic!("{text}")) + prefix.len();
    text[start..].split_whitespace().next().unwrap().to_owned()
}

#[tokio::test]
async fn a_password_email_opens_the_built_in_page_and_works_once() -> sc_error::Result<()> {
    let fx = setup().await?;
    for (kind, subject) in [
        ("initial", "Set your password for notes"),
        ("forgot", "Reset your password for notes"),
    ] {
        let answer = email(&fx, &fx.ann, "notes", kind).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
        assert_eq!(answer.json()["sent_to"], "ann@example.com");
        let sent = fx.mailer.sent();
        assert_eq!(sent.last().unwrap().subject, subject);
        assert_eq!(sent.last().unwrap().to[0].address, "ann@example.com");
    }
    // A token, not the old password, is what the last one carries.
    let token = mailed_token(&fx);
    let mut ann = Browser::new(&fx, NOTES).await;
    let page = ann.get("/_feldspar/set-password").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.text.contains("/_feldspar/account-link.js"));
    let path = "/_feldspar/set-password";
    // A slip does not spend the link.
    let slip = ann
        .form(path, format!("token={token}&password=a&repeat=b"))
        .await;
    assert!(slip.text.contains("not the same"), "{}", slip.text);
    let body = format!("token={token}&password=new-pass&repeat=new-pass");
    let done = ann.form(path, body.clone()).await;
    assert_eq!(done.status, StatusCode::SEE_OTHER, "{}", done.text);
    assert_eq!(ann.whoami().await.as_deref(), Some("ann@example.com"));
    let check = |p| authenticate(&fx.catalog, "ann@example.com", p);
    assert!(check("new-pass").await?.is_some() && check(PASSWORD).await?.is_none());
    let again = Browser::new(&fx, NOTES).await.form(path, body).await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    // Not a page of the admin UI's host.
    let admin = Browser::new(&fx, ADMIN_HOST).await.get(path).await;
    assert_eq!(admin.status, StatusCode::NOT_FOUND);
    Ok(())
}

#[tokio::test]
async fn the_password_page_asks_for_the_second_factor() -> sc_error::Result<()> {
    let fx = setup().await?;
    email(&fx, &fx.ann, "notes", "forgot").await;
    let token = mailed_token(&fx);
    let mut role = sc_auth::load_role(&fx.catalog, MEMBER).await?.unwrap();
    role.attributes.insert(
        sc_auth::ATTR_REQUIRE_SECOND_FACTOR.to_owned(),
        Value::Bool(true),
    );
    save_role(&fx.catalog, &role).await?;
    let mut ann = Browser::new(&fx, NOTES).await;
    let done = ann
        .form(
            "/_feldspar/set-password",
            format!("token={token}&password=p&repeat=p"),
        )
        .await;
    assert!(
        done.set_cookie.iter().any(|c| c.starts_with("sc_2fa=")),
        "{:?}",
        done.set_cookie
    );
    assert!(!ann.cookies.contains_key(SESSION_COOKIE));
    Ok(())
}

#[tokio::test]
async fn both_actions_refuse_who_and_where_they_should() -> sc_error::Result<()> {
    let fx = setup().await?;
    assert_eq!(
        email(&fx, &fx.ann, "notes", "other").await.status,
        StatusCode::BAD_REQUEST
    );
    // Ann's role is below the staff application's floor.
    for answer in [
        email(&fx, &fx.ann, "staff", "forgot").await,
        ask_link(&fx, &fx.ann, "staff").await,
    ] {
        assert_eq!(answer.status, StatusCode::BAD_REQUEST);
        assert!(answer.text.contains("may not use"), "{}", answer.text);
    }
    let on_admin = ask_link(&fx, &fx.admin, "notes").await;
    assert!(on_admin.text.contains("administrator"), "{}", on_admin.text);
    // A forged Host does not move the link.
    let path = format!("/api/users/{}/impersonation-link", fx.ann.id());
    let mut forged = Browser::admin(&fx).await;
    forged.host = "evil.test";
    let answer = forged.post(&path, json!({ "app": fx.ids["notes"] })).await;
    let url = answer.json()["url"].as_str().unwrap().to_owned();
    assert!(url.starts_with("http://notes.example.com/"), "{url}");
    // Nobody but an admin, on the admin host.
    let mut ann = Browser::new(&fx, NOTES).await;
    ann.post(
        "/api/login",
        json!({ "email": "ann@example.com", "password": PASSWORD }),
    )
    .await;
    let answer = ann.post(&path, json!({ "app": fx.ids["notes"] })).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);

    let _changed = set_user_disabled(&fx.catalog, fx.ann.id(), true).await?;
    for answer in [
        email(&fx, &fx.ann, "notes", "forgot").await,
        ask_link(&fx, &fx.ann, "notes").await,
    ] {
        assert!(answer.text.contains("disabled"), "{}", answer.text);
    }
    assert!(fx.mailer.sent().is_empty());
    Ok(())
}

#[tokio::test]
async fn an_impersonation_link_is_confirmed_then_works_once_on_its_application()
-> sc_error::Result<()> {
    let fx = setup().await?;
    let token = link(&fx).await;
    let path = "/_feldspar/impersonate";
    let wrong = Browser::new(&fx, OTHER).await.impersonate(&token).await;
    assert_eq!(wrong.status, StatusCode::BAD_REQUEST);

    // Opening it, and the confirmation, spend nothing and sign nobody in.
    let mut browser = Browser::new(&fx, NOTES).await;
    assert_eq!(browser.get(path).await.status, StatusCode::OK);
    let confirm = browser.form(path, format!("token={token}")).await;
    assert!(
        confirm.text.contains("Continue as ann@example.com"),
        "{}",
        confirm.text
    );
    assert_eq!(browser.whoami().await, None);

    let done = browser.impersonate(&token).await;
    assert_eq!(done.status, StatusCode::SEE_OTHER, "{}", done.text);
    assert_eq!(browser.whoami().await.as_deref(), Some("ann@example.com"));
    let again = Browser::new(&fx, NOTES).await.impersonate(&token).await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);

    // The record of it is kept, without the token.
    let row = fx
        .db
        .client()
        .await?
        .query_one(
            "SELECT user_id, admin_id, application_id, used_at IS NOT NULL, token_hash, \
             expires_at - created_at = interval '5 minutes' FROM _fd_impersonation_links",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, Uuid>(0), fx.ann.id());
    assert_eq!(row.get::<_, Uuid>(1), fx.admin.id());
    assert_eq!(row.get::<_, Uuid>(2), fx.ids["notes"]);
    assert!(row.get::<_, bool>(3));
    assert_ne!(row.get::<_, String>(4), token);
    assert!(row.get::<_, bool>(5));
    Ok(())
}

#[tokio::test]
async fn an_impersonated_session_is_short_and_confined() -> sc_error::Result<()> {
    let fx = setup().await?;
    // Even where sign-in is shared between applications.
    fx.apps.set_shared_session_cookie(true);
    let token = link(&fx).await;
    let mut browser = Browser::new(&fx, NOTES).await;
    let done = browser.impersonate(&token).await;
    let cookie = done
        .set_cookie
        .iter()
        .find(|c| c.starts_with(SESSION_COOKIE))
        .unwrap();
    assert!(!cookie.contains("Domain"), "{cookie}");
    let session = browser.cookies[SESSION_COOKIE].clone();
    assert_eq!(
        SessionScope::of_token(&session),
        SessionScope::Impersonated(fx.ids["notes"])
    );
    let short: bool = fx
        .db
        .client()
        .await?
        .query_one(
            "SELECT bool_and(expires_at < now() + interval '61 minutes') FROM _fd_sessions \
             WHERE user_id = $1",
            &[&fx.ann.id()],
        )
        .await
        .unwrap()
        .get(0);
    assert!(short);

    // Nobody on another application, nor on the admin host.
    for host in [OTHER, ADMIN_HOST] {
        let mut elsewhere = Browser::new(&fx, host).await;
        elsewhere
            .cookies
            .insert(SESSION_COOKIE.to_owned(), session.clone());
        assert_eq!(elsewhere.whoami().await, None, "{host}");
    }
    // No credential that outlives it, and no change to the account.
    for (path, body) in [
        ("/_feldspar/api-tokens", json!({ "label": "x" })),
        (
            "/_feldspar/second-factor/setup",
            json!({ "password": PASSWORD }),
        ),
    ] {
        let answer = browser.post(path, body).await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{path}");
    }
    // No sign-in to another site.
    let client = sc_auth::register_oauth_client(
        &fx.catalog,
        NewOAuthClient {
            app_id: fx.ids["notes"],
            name: "RP".into(),
            confidential: true,
            redirect_uris: vec!["https://rp.example.net/callback".into()],
            scopes: vec![],
            skip_consent: true,
            created_by: None,
            claim_fields: vec![],
            post_logout_redirect_uris: vec![],
        },
    )
    .await?;
    let authorize = format!(
        "/_feldspar/oidc/authorize?response_type=code&client_id={}&scope=openid&state=s&nonce=n\
         &redirect_uri=https%3A%2F%2Frp.example.net%2Fcallback\
         &code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256",
        client.client.client_id
    );
    let mut page = browser.get(&authorize).await;
    if let Some(at) = page.text.find("url=/") {
        let next = &page.text[at + 4..];
        let next = next[..next.find('"').unwrap()].replace("&amp;", "&");
        page = browser.get(&next).await;
    }
    assert!(page.text.contains("impersonated session"), "{}", page.text);
    // Signing out ends it.
    browser.post("/api/logout", json!({})).await;
    assert!(fx.sessions.user_for(&session).await?.is_none());
    Ok(())
}

#[tokio::test]
async fn a_link_stops_working_when_it_should() -> sc_error::Result<()> {
    let fx = setup().await?;
    let refused = async |token: &str| {
        let mut browser = Browser::new(&fx, NOTES).await;
        let answer = browser.impersonate(token).await;
        assert!(!browser.cookies.contains_key(SESSION_COOKIE));
        answer.status
    };
    let sql = async |statement: &str| {
        fx.db
            .client()
            .await
            .unwrap()
            .batch_execute(statement)
            .await
            .unwrap();
    };

    // Expired.
    let token = link(&fx).await;
    sql("UPDATE _fd_impersonation_links SET expires_at = now() - interval '1 second'").await;
    assert_eq!(refused(&token).await, StatusCode::BAD_REQUEST);

    // Already signed in: refused, and not spent.
    let token = link(&fx).await;
    let mut signed_in = Browser::new(&fx, NOTES).await;
    let login = json!({ "email": "ann@example.com", "password": PASSWORD });
    signed_in.post("/api/login", login).await;
    let before = signed_in.cookies[SESSION_COOKIE].clone();
    assert_eq!(
        signed_in.impersonate(&token).await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(signed_in.cookies[SESSION_COOKIE], before);

    // Turned off, for links already made and for new ones.
    sc_config::set_config(&fx.catalog, sc_config::IMPERSONATION_LINKS, json!(false)).await?;
    assert_eq!(refused(&token).await, StatusCode::BAD_REQUEST);
    let off = ask_link(&fx, &fx.ann, "notes").await;
    assert!(off.text.contains("are off"), "{}", off.text);
    sc_config::set_config(&fx.catalog, sc_config::IMPERSONATION_LINKS, json!(true)).await?;

    // The user disabled, or made an administrator.
    sql("UPDATE users SET disabled = true WHERE email = 'ann@example.com'").await;
    assert_eq!(refused(&token).await, StatusCode::BAD_REQUEST);
    sql("UPDATE users SET disabled = false, role = 1 WHERE email = 'ann@example.com'").await;
    assert_eq!(refused(&token).await, StatusCode::BAD_REQUEST);
    sql("UPDATE users SET role = 80 WHERE email = 'ann@example.com'").await;

    // Its administrator no longer one.
    sql("UPDATE users SET role = 80 WHERE email = 'admin@example.com'").await;
    assert_eq!(refused(&token).await, StatusCode::BAD_REQUEST);
    sql("UPDATE users SET role = 1 WHERE email = 'admin@example.com'").await;

    // None of which spent it.
    let mut browser = Browser::new(&fx, NOTES).await;
    let answer = browser.impersonate(&token).await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.text);
    Ok(())
}

/// Settings → Authentication: how long an invitation and a reset link work is
/// the admin's to set, and both the token's expiry and the `{{valid_for}}` its
/// email states follow it. A value out of range is refused on save.
#[tokio::test]
async fn the_link_lifetimes_are_the_admins_to_set() -> sc_error::Result<()> {
    let fx = setup().await?;
    let mut admin = Browser::admin(&fx).await;
    // Seconds from now to the newest token's expiry.
    let newest_expiry = async || -> f64 {
        fx.db
            .client()
            .await
            .unwrap()
            .query_one(
                "SELECT extract(epoch FROM max(expires_at) - now())::float8 \
                 FROM _fd_password_tokens",
                &[],
            )
            .await
            .unwrap()
            .get(0)
    };

    // The defaults: a week, an hour.
    assert_eq!(
        email(&fx, &fx.ann, "notes", "forgot").await.status,
        StatusCode::OK
    );
    let text = fx.mailer.sent().last().cloned().unwrap().text.unwrap();
    assert!(text.contains("expires in 60 minutes"), "{text}");
    let forget_tokens = async || {
        fx.db
            .client()
            .await
            .unwrap()
            .batch_execute("DELETE FROM _fd_password_tokens")
            .await
            .unwrap();
    };
    forget_tokens().await;

    let saved = admin
        .post(
            "/api/settings",
            json!({ "values": {
                sc_config::INVITE_LINK_TTL_DAYS: 14,
                sc_config::RESET_LINK_TTL_MINUTES: 30,
            }}),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);

    assert_eq!(
        email(&fx, &fx.ann, "notes", "forgot").await.status,
        StatusCode::OK
    );
    let text = fx.mailer.sent().last().cloned().unwrap().text.unwrap();
    assert!(text.contains("expires in 30 minutes"), "{text}");
    let left = newest_expiry().await;
    assert!((29.0 * 60.0..=30.0 * 60.0).contains(&left), "{left}");
    forget_tokens().await;

    assert_eq!(
        email(&fx, &fx.ann, "notes", "initial").await.status,
        StatusCode::OK
    );
    let text = fx.mailer.sent().last().cloned().unwrap().text.unwrap();
    assert!(text.contains("expires in 14 days"), "{text}");
    let left = newest_expiry().await;
    assert!(left > 13.9 * 86400.0 && left <= 14.0 * 86400.0, "{left}");

    // Nonsense is refused where it was typed, and the stored value stays.
    let refused = admin
        .post(
            "/api/settings",
            json!({ "values": { sc_config::RESET_LINK_TTL_MINUTES: 0 } }),
        )
        .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.text);
    assert_eq!(
        sc_config::password_link_lifetimes(&fx.catalog).await.reset,
        sc_config::Validity::Minutes(30)
    );
    Ok(())
}

/// Settings → Email → Account emails: the admin's wording, per locale and per
/// application, is what the password emails say; "reset to default" brings the
/// built-in text back; a template without its link is refused.
#[tokio::test]
async fn the_password_emails_use_the_admins_templates() -> sc_error::Result<()> {
    let fx = setup().await?;
    let notes = fx.ids["notes"].to_string();
    let bea = sc_auth::create_user_with(
        &fx.catalog,
        sc_auth::NewUser {
            email: "bea@example.com".to_owned(),
            password: sc_error::Secret::new(PASSWORD.to_owned()),
            role: MEMBER,
            language: Some("de-CH".to_owned()),
            extra: Default::default(),
        },
    )
    .await?
    .user;
    let mut admin = Browser::admin(&fx).await;
    let put = |path: &'static str, body: Value| (path, body.to_string());

    // Every application's English invitation…
    let (path, body) = put(
        "/api/account-emails",
        json!({ "kind": "invitation", "locale": "en",
                "subject": "Welcome to {{app_name}}",
                "text": "Hi {{email}}, open {{link}} within {{valid_for}}." }),
    );
    let saved = admin.send("PUT", path, "application/json", body).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
    // …and the notes application's own German reset, with its own sender.
    let (path, body) = put(
        "/api/account-emails",
        json!({ "app": notes, "kind": "password_reset", "locale": "de",
                "subject": "Neues Passwort für {{ app_name }}",
                "html": "<p><a href=\"{{link}}\">{{link}}</a> ({{valid_for}})</p>" }),
    );
    let saved = admin.send("PUT", path, "application/json", body).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
    let (path, body) = put(
        "/api/account-emails/sender",
        json!({ "app": notes, "from": "Notes Support <help@example.com>" }),
    );
    let saved = admin.send("PUT", path, "application/json", body).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);

    // A message nobody could act on is refused.
    let (path, body) = put(
        "/api/account-emails",
        json!({ "kind": "password_reset", "locale": "en", "subject": "Hi", "text": "Hello" }),
    );
    let refused = admin.send("PUT", path, "application/json", body).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.text);
    assert!(refused.text.contains("{{link}}"), "{}", refused.text);

    // Ann has no language: the instance's English invitation.
    assert_eq!(
        email(&fx, &fx.ann, "notes", "initial").await.status,
        StatusCode::OK
    );
    let sent = fx.mailer.sent().last().cloned().unwrap();
    assert_eq!(sent.subject, "Welcome to notes");
    let text = sent.text.unwrap();
    assert!(
        text.starts_with("Hi ann@example.com, open http://notes.example.com/"),
        "{text}"
    );
    assert!(text.ends_with("within 7 days."), "{text}");
    assert_eq!(
        sent.from.address, "help@example.com",
        "the application's sender"
    );

    // Bea reads German: notes' own reset, in HTML, the value escaped…
    assert_eq!(
        email(&fx, &bea, "notes", "forgot").await.status,
        StatusCode::OK
    );
    let sent = fx.mailer.sent().last().cloned().unwrap();
    assert_eq!(sent.subject, "Neues Passwort für notes");
    assert!(sent.text.is_none());
    assert!(sent.html.unwrap().contains("(60 Minuten)"));
    // …another application has no German reset of its own: the built-in one.
    assert_eq!(
        email(&fx, &bea, "other", "forgot").await.status,
        StatusCode::OK
    );
    let sent = fx.mailer.sent().last().cloned().unwrap();
    assert_eq!(sent.subject, "Setzen Sie Ihr Passwort für other zurück");
    assert_eq!(sent.from.address, "noreply@example.com");

    // What the editor starts from says whose text it is.
    let effective = admin
        .get(&format!(
            "/api/account-emails/effective?kind=password_reset&locale=de&app={notes}"
        ))
        .await;
    assert_eq!(effective.json()["source"], "app", "{}", effective.text);
    assert_eq!(effective.json()["stored"], true);

    // A preview fills the typed draft with the admin's own address.
    let preview = admin
        .post(
            "/api/account-emails/preview",
            json!({ "app": notes, "kind": "initial_password", "locale": "en",
                    "subject": "{{app_name}} for {{email}}", "text": "pw {{password}}" }),
        )
        .await;
    assert_eq!(preview.status, StatusCode::OK, "{}", preview.text);
    assert_eq!(preview.json()["subject"], "notes for admin@example.com");
    assert_eq!(preview.json()["from"], "Notes Support <help@example.com>");

    // Reset to default: the built-in German text again.
    let reset = admin
        .post(
            "/api/account-emails/reset",
            json!({ "app": notes, "kind": "password_reset", "locale": "de" }),
        )
        .await;
    assert_eq!(reset.json()["removed"], true, "{}", reset.text);
    assert_eq!(
        email(&fx, &bea, "notes", "forgot").await.status,
        StatusCode::OK
    );
    let sent = fx.mailer.sent().last().cloned().unwrap();
    assert_eq!(sent.subject, "Setzen Sie Ihr Passwort für notes zurück");

    let list = admin.get("/api/account-emails").await.json();
    assert_eq!(list["templates"].as_array().unwrap().len(), 1, "{list}");
    assert_eq!(
        list["senders"][0]["from"],
        "Notes Support <help@example.com>"
    );
    Ok(())
}

/// Issue #80: "Add user" with `invite_app` creates the account without a
/// password and mails a set-initial-password link to that application, which
/// signs the new user in with the password they choose.
#[tokio::test]
async fn add_user_can_invite_instead_of_setting_a_password() -> sc_error::Result<()> {
    let fx = setup().await?;
    let mut admin = Browser::admin(&fx).await;
    let answer = admin
        .post(
            "/api/users",
            json!({
                "email": "bea@example.com",
                "role": i64::from(MEMBER),
                "invite_app": fx.ids["notes"].to_string(),
            }),
        )
        .await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.text);
    let body = answer.json();
    assert_eq!(body["generated_password"], Value::Null);
    assert_eq!(body["invitation"]["sent_to"], "bea@example.com");
    assert_eq!(body["invitation"]["error"], Value::Null);
    let id = Uuid::parse_str(body["user"]["id"].as_str().unwrap()).unwrap();
    assert!(!sc_auth::user_has_password(&fx.catalog, id).await?);
    let sent = fx.mailer.sent();
    assert_eq!(sent.last().unwrap().subject, "Set your password for notes");
    assert_eq!(sent.last().unwrap().to[0].address, "bea@example.com");

    let token = mailed_token(&fx);
    let mut bea = Browser::new(&fx, NOTES).await;
    let done = bea
        .form(
            "/_feldspar/set-password",
            format!("token={token}&password=bea-pass&repeat=bea-pass"),
        )
        .await;
    assert_eq!(done.status, StatusCode::SEE_OTHER, "{}", done.text);
    assert_eq!(bea.whoami().await.as_deref(), Some("bea@example.com"));
    assert!(
        authenticate(&fx.catalog, "bea@example.com", "bea-pass")
            .await?
            .is_some()
    );
    Ok(())
}

/// What refuses an invitation refuses it before the account exists: a
/// password given as well, and an application the new role may not use.
#[tokio::test]
async fn a_refused_invitation_creates_no_account() -> sc_error::Result<()> {
    let fx = setup().await?;
    let mut admin = Browser::admin(&fx).await;
    for (app, password, says) in [
        ("notes", "typed-one", "without one"),
        ("staff", "", "may not use"),
    ] {
        let answer = admin
            .post(
                "/api/users",
                json!({
                    "email": "cy@example.com",
                    "password": password,
                    "role": i64::from(MEMBER),
                    "invite_app": fx.ids[app].to_string(),
                }),
            )
            .await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.text);
        assert!(answer.text.contains(says), "{}", answer.text);
    }
    let unknown = admin
        .post(
            "/api/users",
            json!({
                "email": "cy@example.com",
                "role": i64::from(MEMBER),
                "invite_app": Uuid::new_v4().to_string(),
            }),
        )
        .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND, "{}", unknown.text);
    assert!(
        sc_auth::load_user_by_email(&fx.catalog, "cy@example.com")
            .await?
            .is_none()
    );
    assert!(fx.mailer.sent().is_empty());
    // Without `invite_app`, "Add user" is what it was: a generated password.
    let plain = admin
        .post(
            "/api/users",
            json!({ "email": "cy@example.com", "role": i64::from(MEMBER) }),
        )
        .await;
    assert_eq!(plain.status, StatusCode::CREATED, "{}", plain.text);
    assert!(plain.json()["generated_password"].is_string());
    assert!(plain.json().get("invitation").is_none());
    Ok(())
}
