//! The two links an administrator makes for a user from the Users screen
//! (design §7.2), and the pages they open. Both are raw routes on every
//! application's host, so they work whatever framework the application has.
//!
//! - [`SET_PASSWORD_ROUTE`]: the page an administrator's "set a password" email
//!   opens. It spends the same token an application's own `/set-password` page
//!   does, then signs in through the one session path, second factor and access
//!   settings included.
//! - [`IMPERSONATE_ROUTE`]: the page an impersonation link opens
//!   ([`sc_auth::issue_impersonation_link`]). It says who it signs in and to
//!   what, and only a click spends the link: a chat program that opens links to
//!   preview them does not.
//!
//! The token is in the link's fragment, which a browser sends to no server, so
//! it is in no access log. [`SCRIPT_ROUTE`] moves it into the page's form.
//!
//! An impersonated session is [`SessionScope::Impersonated`]: one application,
//! [`IMPERSONATION_SESSION_MINUTES`], a host-only cookie. It fires no `login`
//! event, because the user did not sign in. A browser that is already signed in
//! is told to use a private window, so a link never replaces a session.

use axum::Extension;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{AppendHeaders, IntoResponse, Redirect, Response};
use axum_extra::extract::CookieJar;
use sc_api::SessionAction;
use sc_app::{AppId, Application};
use sc_auth::{
    FirstFactor, IMPERSONATION_SESSION_MINUTES, PasswordTokenPurpose, PasswordVerified,
    SessionScope, User, user_email,
};
use sc_catalog::{Catalog, PublicBaseUrl, PublicOrigin};
use sc_error::{Error, Result};
use sc_expr::html::SafeHtml;
use sc_expr::safe_html;
use std::sync::Arc;
use uuid::Uuid;

use crate::apps::{AppMounts, MountedApp};
use crate::router::{
    AppState, Resolved, SessionClient, apply_session, base_domain_of, json_error, log_failure,
    parse_form, refuse_sign_in, resolve_app, session_cookie, session_cookie_removal,
};
use crate::security::{CsrfToken, SESSION_COOKIE};
use crate::session::AppSession;

/// `GET` the page, `POST` the new password.
pub const SET_PASSWORD_ROUTE: &str = "/_feldspar/set-password";
/// `GET` the page, `POST` to see who it signs in and then to do it.
pub const IMPERSONATE_ROUTE: &str = "/_feldspar/impersonate";
/// The pages' script.
pub const SCRIPT_ROUTE: &str = "/_feldspar/account-link.js";

/// Moves the token from the fragment into the form, and out of the address
/// bar. A form marked `data-auto` is then submitted; that spends nothing.
const SCRIPT: &str = r#"(function () {
  var form = document.getElementById("account-link");
  if (!form) return;
  var token = new URLSearchParams(location.hash.slice(1)).get("token");
  if (!token) return;
  form.elements.token.value = token;
  history.replaceState(null, "", location.pathname);
  if (form.hasAttribute("data-auto")) form.submit();
})();
"#;

// --- what the admin endpoints do ---------------------------------------------

/// Which message a password email carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PasswordEmail {
    /// Somebody's first password.
    Initial,
    /// A forgotten one.
    Forgot,
}

impl PasswordEmail {
    pub(crate) fn parse(kind: &str) -> Result<PasswordEmail> {
        match kind {
            "initial" => Ok(PasswordEmail::Initial),
            "forgot" => Ok(PasswordEmail::Forgot),
            other => Err(Error::invalid(format!(
                "`kind` must be `initial` or `forgot`, not `{other}`"
            ))),
        }
    }

    fn purpose(self) -> PasswordTokenPurpose {
        match self {
            PasswordEmail::Initial => PasswordTokenPurpose::Invite,
            PasswordEmail::Forgot => PasswordTokenPurpose::Reset,
        }
    }

    /// The template, and how long the link works (Settings → Authentication).
    fn template(
        self,
        lifetimes: sc_config::PasswordLinkLifetimes,
    ) -> (sc_config::AccountEmailKind, sc_config::Validity) {
        match self {
            PasswordEmail::Initial => (sc_config::AccountEmailKind::Invitation, lifetimes.invite),
            PasswordEmail::Forgot => (sc_config::AccountEmailKind::PasswordReset, lifetimes.reset),
        }
    }
}

/// The application an administrator chose, which must be running and let
/// `user` in, with its address from this server's own configuration — never
/// from a request's `Host`.
async fn target(
    catalog: &Catalog,
    apps: &AppMounts,
    app: Uuid,
    user: &User,
) -> Result<(Application, PublicBaseUrl)> {
    if user.is_disabled() {
        return Err(Error::invalid("that account is disabled; enable it first"));
    }
    let app = sc_app::load_application(catalog, AppId(app))
        .await?
        .ok_or_else(|| Error::not_found("no such application"))?;
    let running = apps
        .get(&app.subdomain)
        .is_some_and(|mounted| mounted.app.id == app.id);
    if !running {
        return Err(Error::invalid(format!(
            "the application `{}` is not running; build it first",
            app.name
        )));
    }
    let evaluator = apps.evaluator();
    let admitted = sc_app::admit(&app, Some(user.clone()), evaluator.as_deref()).await;
    if admitted.admitted().is_none() {
        return Err(Error::invalid(format!(
            "this user may not use the application `{}`",
            app.name
        )));
    }
    let origin = match catalog.public_origin() {
        Some(origin) => origin,
        // A server assembled without one recorded (a test's).
        None => PublicOrigin::new(
            apps.base_domain().ok_or_else(|| {
                Error::config("this server has no base domain, so applications have no address")
            })?,
            80,
        ),
    };
    let base = origin.base_url_for(&app.subdomain)?;
    Ok((app, base))
}

/// Email `user` a link to choose a password on `app`, returning the address it
/// went to: the account's own, always.
pub(crate) async fn send_password_email(
    catalog: &Catalog,
    apps: &AppMounts,
    user: &User,
    app: Uuid,
    kind: PasswordEmail,
) -> Result<String> {
    PasswordMail::prepare(catalog, apps, user, app, kind)
        .await?
        .send(catalog, user.id())
        .await
}

/// A password email that has passed every check that can refuse it — the
/// application, the account's access to it, its address, the mail transport and
/// its sender — and has only the token and the sending left. Making one issues
/// no token, so "Add user" can check before an account exists
/// ([`PasswordMail::prepare`] on the account it is about to create) and send
/// once it does.
pub(crate) struct PasswordMail {
    app: Application,
    base: PublicBaseUrl,
    to: String,
    language: Option<String>,
    kind: PasswordEmail,
    mailer: Arc<dyn sc_email::Mailer>,
    recipients: Vec<sc_config::Mailbox>,
    sender: sc_config::Mailbox,
}

impl PasswordMail {
    /// Check that `user` can be mailed a `kind` link to `app`. `user` need not
    /// be stored yet: only its role, address, language and other columns are
    /// read, which is what the application's admission looks at.
    pub(crate) async fn prepare(
        catalog: &Catalog,
        apps: &AppMounts,
        user: &User,
        app: Uuid,
        kind: PasswordEmail,
    ) -> Result<PasswordMail> {
        let (app, base) = target(catalog, apps, app, user).await?;
        let to = user_email(user)
            .ok_or_else(|| Error::invalid("this user has no email address to send to"))?
            .to_owned();
        let mailer = apps
            .triggers()
            .and_then(|t| t.services().mailer.clone())
            .ok_or_else(|| {
                Error::config("this server has no mail transport; configure Settings → Email")
            })?;
        let recipients = sc_email::parse_recipients(&to)?;
        let sender = mailer.sender().await?;
        Ok(PasswordMail {
            app,
            base,
            to,
            language: sc_auth::user_language(user).map(str::to_owned),
            kind,
            mailer,
            recipients,
            sender,
        })
    }

    /// Issue the token for the stored account `user_id` and send the mail,
    /// returning the address it went to.
    pub(crate) async fn send(self, catalog: &Catalog, user_id: Uuid) -> Result<String> {
        let PasswordMail {
            app,
            base,
            to,
            language,
            kind,
            mailer,
            recipients,
            sender,
        } = self;
        let lifetimes = sc_config::password_link_lifetimes(catalog).await;
        let (template, valid_for) = kind.template(lifetimes);
        let token = sc_auth::issue_password_token_valid_for(
            catalog,
            user_id,
            kind.purpose(),
            valid_for.duration(),
        )
        .await?;
        let link = base.join(&format!("{SET_PASSWORD_ROUTE}#token={token}"));
        let app_id = app.id.0.to_string();
        let made = sc_config::account_email(
            catalog,
            template,
            Some(&app_id),
            language.as_deref(),
            &sc_config::Placeholders {
                email: to.clone(),
                app_name: app.name.clone(),
                link,
                valid_for: Some(valid_for),
                password: None,
            },
        )
        .await;
        let email = sc_email::Email::account(made, sender, recipients);
        mailer.send(&email).await?;
        Ok(to)
    }
}

/// A link that signs a browser in to `app` as `user`, made by `admin`.
pub(crate) async fn impersonation_url(
    catalog: &Catalog,
    apps: &AppMounts,
    admin: Uuid,
    user: &User,
    app: Uuid,
) -> Result<String> {
    if !sc_config::impersonation_links(catalog).await? {
        return Err(Error::invalid(
            "impersonation links are off; turn them on in Settings → Authentication",
        ));
    }
    let (app, base) = target(catalog, apps, app, user).await?;
    let token = sc_auth::issue_impersonation_link(catalog, admin, user, app.id.0).await?;
    sc_log::log_info!(
        "impersonation link created by admin {admin} for user {} on {}",
        user.id(),
        app.subdomain
    );
    Ok(base.join(&format!("{IMPERSONATE_ROUTE}#token={token}")))
}

// --- the pages ---------------------------------------------------------------

/// The application a request is on, and the catalog; `404` on the admin host.
fn on_app<'s>(
    state: &'s AppState,
    headers: &HeaderMap,
    jar: &CookieJar,
) -> Option<(Arc<MountedApp>, &'s Arc<Catalog>)> {
    match resolve_app(state, headers, jar) {
        Resolved::App(app) => Some((app, state.apps.catalog()?)),
        Resolved::Admin | Resolved::HiddenPreview => None,
    }
}

fn not_here() -> Response {
    json_error(StatusCode::NOT_FOUND, "there is nothing at this path")
}

fn failed(context: &str, e: &Error) -> Response {
    log_failure(context, e);
    page(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Something went wrong",
        safe_html!("<h1>Something went wrong</h1><p>Try again.</p>"),
    )
}

/// A page, never stored: it may hold a token.
fn page(status: StatusCode, title: &str, body: SafeHtml) -> Response {
    let mut out = (
        status,
        crate::html_page::html(crate::second_factor::page_html(title, body)),
    )
        .into_response();
    out.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    out
}

fn message(status: StatusCode, title: &str, text: &str) -> Response {
    page(
        status,
        title,
        safe_html!(
            "<h1>{}</h1><p>{}</p>",
            SafeHtml::escape(title),
            SafeHtml::escape(text)
        ),
    )
}

fn bad_link() -> Response {
    message(
        StatusCode::BAD_REQUEST,
        "This link does not work",
        "It may have expired or been used already. Ask for a new one.",
    )
}

fn csrf_of(csrf: Option<Extension<CsrfToken>>) -> String {
    csrf.map(|Extension(CsrfToken(token))| token)
        .unwrap_or_default()
}

/// The hidden fields of a form, and the script that fills the token in.
fn hidden(csrf: &str, token: &str) -> SafeHtml {
    safe_html!(
        "<input type=\"hidden\" name=\"_csrf\" value=\"{}\">\
         <input type=\"hidden\" name=\"token\" value=\"{}\">\
         <script src=\"{}\" defer></script>",
        SafeHtml::escape(csrf),
        SafeHtml::escape(token),
        SafeHtml::trusted(SCRIPT_ROUTE)
    )
}

/// A form body's fields.
struct Form(Vec<(String, String)>);

impl Form {
    fn of(body: &Bytes) -> Form {
        Form(parse_form(&String::from_utf8_lossy(body)))
    }

    fn get(&self, name: &str) -> &str {
        self.0
            .iter()
            .find(|(k, _)| k == name)
            .map_or("", |(_, v)| v.as_str())
    }
}

/// `GET` [`SCRIPT_ROUTE`].
pub(crate) async fn script() -> Response {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        SCRIPT,
    )
        .into_response()
}

fn password_page(app: &str, csrf: &str, token: &str, problem: &str) -> Response {
    let error = if problem.is_empty() {
        SafeHtml::trusted("")
    } else {
        safe_html!(
            "<p class=\"error\" role=\"alert\">{}</p>",
            SafeHtml::escape(problem)
        )
    };
    page(
        StatusCode::OK,
        "Choose a password",
        safe_html!(
            "<h1>Choose a password</h1><p>For your account on {app}.</p>{error}\
             <form id=\"account-link\" method=\"post\" action=\"{action}\">{hidden}\
             <label for=\"password\">New password</label>\
             <input id=\"password\" name=\"password\" type=\"password\" \
              autocomplete=\"new-password\" autofocus required>\
             <label for=\"repeat\">New password again</label>\
             <input id=\"repeat\" name=\"repeat\" type=\"password\" \
              autocomplete=\"new-password\" required>\
             <button type=\"submit\">Set password</button></form>",
            app = SafeHtml::escape(app),
            error = error,
            action = SafeHtml::trusted(SET_PASSWORD_ROUTE),
            hidden = hidden(csrf, token),
        ),
    )
}

/// `GET` [`SET_PASSWORD_ROUTE`].
pub(crate) async fn set_password_page(
    State(state): State<AppState>,
    headers: HeaderMap,
    jar: CookieJar,
    csrf: Option<Extension<CsrfToken>>,
) -> Response {
    match on_app(&state, &headers, &jar) {
        Some((app, _)) => password_page(&app.app.name, &csrf_of(csrf), "", ""),
        None => not_here(),
    }
}

/// `POST` [`SET_PASSWORD_ROUTE`].
pub(crate) async fn set_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    jar: CookieJar,
    csrf: Option<Extension<CsrfToken>>,
    body: Bytes,
) -> Response {
    let Some((app, catalog)) = on_app(&state, &headers, &jar) else {
        return not_here();
    };
    let form = Form::of(&body);
    let (token, password) = (form.get("token"), form.get("password"));
    // Checked before the token is spent, so the link still works.
    let problem = if password.is_empty() {
        "Enter a password."
    } else if password != form.get("repeat") {
        "The two passwords are not the same."
    } else {
        ""
    };
    if !problem.is_empty() {
        return password_page(&app.app.name, &csrf_of(csrf), token, problem);
    }
    let user = match sc_auth::redeem_password_token(catalog, token, password).await {
        Ok(Some(user)) => user,
        Ok(None) => return bad_link(),
        Err(e) => return failed("could not set a password", &e),
    };
    // The rows are gone already; this drops this node's copies and sockets.
    if let Err(e) = state.sessions.end_user_sessions(user.id()).await {
        log_failure("could not end a user's sessions", &e);
    }
    if refuse_sign_in(&state, &app.app, &user).await.is_some() {
        return message(
            StatusCode::FORBIDDEN,
            "Your password is set",
            "Your account may not use this application.",
        );
    }
    let signing_in = match PasswordVerified::by(catalog, user, FirstFactor::PasswordLink).await {
        Ok(signing_in) => signing_in,
        Err(e) => return failed("could not sign in after setting a password", &e),
    };
    let previous = jar.get(SESSION_COOKIE).map(|c| c.value().to_owned());
    let client = SessionClient::of(&headers).for_app(&app).returning_to("/");
    match apply_session(
        &state,
        jar,
        previous,
        client,
        SessionAction::Start(signing_in),
    )
    .await
    {
        Ok(cookies) => (cookies.jar, cookies.stale, Redirect::to("/")).into_response(),
        Err(rejection) => *rejection,
    }
}

/// `GET` [`IMPERSONATE_ROUTE`]: carries the token from the fragment to the
/// confirmation, and nothing else.
pub(crate) async fn impersonate_page(
    State(state): State<AppState>,
    headers: HeaderMap,
    jar: CookieJar,
    csrf: Option<Extension<CsrfToken>>,
) -> Response {
    if on_app(&state, &headers, &jar).is_none() {
        return not_here();
    }
    page(
        StatusCode::OK,
        "Impersonate a user",
        safe_html!(
            "<h1>Impersonate a user</h1>\
             <form id=\"account-link\" data-auto method=\"post\" action=\"{action}\">{hidden}\
             <button type=\"submit\">Next</button></form>",
            action = SafeHtml::trusted(IMPERSONATE_ROUTE),
            hidden = hidden(&csrf_of(csrf), ""),
        ),
    )
}

/// `POST` [`IMPERSONATE_ROUTE`]: the confirmation, or with `go` the session.
pub(crate) async fn impersonate(
    State(state): State<AppState>,
    headers: HeaderMap,
    jar: CookieJar,
    csrf: Option<Extension<CsrfToken>>,
    body: Bytes,
) -> Response {
    let Some((app, catalog)) = on_app(&state, &headers, &jar) else {
        return not_here();
    };
    match sc_config::impersonation_links(catalog).await {
        Ok(true) => {}
        Ok(false) => return bad_link(),
        Err(e) => return failed("could not read the settings", &e),
    }
    match AppSession::of_request(&state.sessions, app.app.id.0, &jar).await {
        Ok(None) => {}
        Ok(Some(_)) => {
            return message(
                StatusCode::CONFLICT,
                "You are already signed in",
                "Open the link in a private (incognito) window instead. It has not been used.",
            );
        }
        Err(e) => return e.into_response(),
    }
    let form = Form::of(&body);
    let token = form.get("token");
    let link = match sc_auth::impersonation_link(catalog, token, app.app.id.0).await {
        Ok(Some(link)) => link,
        Ok(None) => return bad_link(),
        Err(e) => return failed("could not read an impersonation link", &e),
    };
    if refuse_sign_in(&state, &app.app, &link.user).await.is_some() {
        return message(
            StatusCode::FORBIDDEN,
            "No access",
            "This user may not use this application.",
        );
    }
    if form.get("go").is_empty() {
        let email = user_email(&link.user).unwrap_or_default();
        return page(
            StatusCode::OK,
            "Impersonate a user",
            safe_html!(
                "<h1>Continue as {email}?</h1>\
                 <p>You will use {app} as this user for {minutes} minutes. \
                 What you do is done as them.</p>\
                 <form id=\"account-link\" method=\"post\" action=\"{action}\">{hidden}\
                 <input type=\"hidden\" name=\"go\" value=\"1\">\
                 <button type=\"submit\">Continue as {email}</button></form>",
                email = SafeHtml::escape(email),
                app = SafeHtml::escape(&app.app.name),
                minutes = SafeHtml::escape(&IMPERSONATION_SESSION_MINUTES.to_string()),
                action = SafeHtml::trusted(IMPERSONATE_ROUTE),
                hidden = hidden(&csrf_of(csrf), token),
            ),
        );
    }
    let who = match sc_auth::redeem_impersonation_link(catalog, token, app.app.id.0).await {
        Ok(Some(who)) => who,
        Ok(None) => return bad_link(),
        Err(e) => return failed("could not spend an impersonation link", &e),
    };
    let user = who.user().id();
    let started = state
        .sessions
        .start(
            who,
            chrono::Duration::minutes(IMPERSONATION_SESSION_MINUTES),
            SessionScope::Impersonated(app.app.id.0),
        )
        .await;
    let session = match started {
        Ok(session) => session,
        Err(e) => return failed("could not start an impersonated session", &e),
    };
    sc_log::log_info!(
        "admin {} is impersonating user {user} on {}",
        link.admin,
        app.app.subdomain
    );
    // Host-only even where sign-in is shared: the session is this
    // application's alone. A dead shared cookie would shadow it.
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    let stale = jar
        .get(SESSION_COOKIE)
        .and_then(|_| base_domain_of(&state, host))
        .and_then(|domain| {
            let cookie = session_cookie_removal(Some(&domain)).encoded().to_string();
            HeaderValue::from_str(&cookie).ok()
        })
        .map(|value| (header::SET_COOKIE, value));
    (
        jar.add(session_cookie(&state, session, None)),
        AppendHeaders(stale),
        Redirect::to("/"),
    )
        .into_response()
}
