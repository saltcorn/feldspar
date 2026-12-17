//! The **account emails**: the messages this server sends about a user's
//! account, and the wording an admin gives them (Settings → Email).
//!
//! Three kinds ([`AccountEmailKind`]):
//!
//! - **initial password** — the sign-in details an admin set or generated,
//!   from the Users screen;
//! - **invitation** — a link to choose a first password: an admin's "send a
//!   link to set a password" and an application's `invite` endpoint when the
//!   call writes no message of its own;
//! - **password reset** — a link to choose a new one: an admin's "send a reset
//!   link" and an application's public `forgot-password`.
//!
//! Each has a built-in text in English and German ([`builtin`]). An admin may
//! store their own, **per locale** and either **instance-wide** or **for one
//! application**; an application may also have its own sender. Which one a
//! message uses is [`AccountEmails::resolve`]'s answer: for each locale in
//! turn — the recipient's language, the instance's default locale, English —
//! the application's template, then the instance's, then the built-in. A
//! locale matches its own tag exactly or by language (`de` serves `de-CH`).
//!
//! Everything is stored under one internal key, [`ACCOUNT_EMAILS`], the way
//! the identity providers are: a list of records, checked one at a time on
//! save. A record that no longer reads is skipped rather than failing the
//! mail, so a password reset is never lost to a bad template.
//!
//! # Placeholders
//!
//! `{{name}}` (spaces inside the braces allowed) for the names
//! [`placeholders`] lists for the kind. In the HTML body each value is
//! escaped; in the subject and the text body it is inserted as it is. A
//! template that names one the kind does not have, or a link message whose
//! bodies have no `{{link}}`, is refused on save: a message without the link is
//! an account nobody can reach.

use sc_catalog::Catalog;
use sc_error::{Error, Result};
use sc_i18n::Locale;
use serde_json::{Map, Value as Json, json};

use crate::email::{Mailbox, parse_mailbox};

/// The internal key every stored template and application sender is under.
pub const ACCOUNT_EMAILS: &str = "account_emails";

/// The recipient's address.
pub const PH_EMAIL: &str = "email";
/// The application's name (the admin UI's name where there is no application).
pub const PH_APP_NAME: &str = "app_name";
/// The link: the one that sets a password, or for the initial password, the
/// address to sign in at.
pub const PH_LINK: &str = "link";
/// How long the link works, in words: "7 days", "60 Minuten".
pub const PH_VALID_FOR: &str = "valid_for";
/// The password itself — the initial-password message only.
pub const PH_PASSWORD: &str = "password";

/// The longest subject or body accepted: a message, not an attachment.
const MAX_TEMPLATE_CHARS: usize = 100_000;

/// Which message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccountEmailKind {
    /// The sign-in details an admin set.
    InitialPassword,
    /// A link to choose a first password.
    Invitation,
    /// A link to choose a new password.
    PasswordReset,
}

impl AccountEmailKind {
    /// Every kind, in the order the settings screen lists them.
    pub const ALL: [AccountEmailKind; 3] = [
        AccountEmailKind::InitialPassword,
        AccountEmailKind::Invitation,
        AccountEmailKind::PasswordReset,
    ];

    /// The name stored and sent over the API.
    pub fn as_str(self) -> &'static str {
        match self {
            AccountEmailKind::InitialPassword => "initial_password",
            AccountEmailKind::Invitation => "invitation",
            AccountEmailKind::PasswordReset => "password_reset",
        }
    }

    /// Parse [`as_str`](AccountEmailKind::as_str)'s name.
    pub fn parse(raw: &str) -> Result<AccountEmailKind> {
        AccountEmailKind::ALL
            .into_iter()
            .find(|k| k.as_str() == raw)
            .ok_or_else(|| {
                Error::invalid(format!(
                    "`{raw}` is not an account email; it is one of initial_password, \
                     invitation, password_reset"
                ))
            })
    }

    /// A label for a screen.
    pub fn label(self) -> &'static str {
        match self {
            AccountEmailKind::InitialPassword => "Initial password",
            AccountEmailKind::Invitation => "Invitation (set a password)",
            AccountEmailKind::PasswordReset => "Password reset",
        }
    }

    /// The placeholder the message cannot do without.
    pub fn required_placeholder(self) -> &'static str {
        match self {
            AccountEmailKind::InitialPassword => PH_PASSWORD,
            AccountEmailKind::Invitation | AccountEmailKind::PasswordReset => PH_LINK,
        }
    }
}

/// The placeholders a kind's message may use.
pub fn placeholders(kind: AccountEmailKind) -> &'static [&'static str] {
    match kind {
        AccountEmailKind::InitialPassword => &[PH_EMAIL, PH_APP_NAME, PH_LINK, PH_PASSWORD],
        AccountEmailKind::Invitation | AccountEmailKind::PasswordReset => {
            &[PH_EMAIL, PH_APP_NAME, PH_LINK, PH_VALID_FOR]
        }
    }
}

/// A message before its placeholders are filled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageTemplate {
    /// The subject line.
    pub subject: String,
    /// The plain-text body.
    pub text: Option<String>,
    /// The HTML body.
    pub html: Option<String>,
}

/// Where a resolved template came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateSource {
    /// The application's own.
    App,
    /// The instance-wide one.
    Instance,
    /// The built-in text.
    Builtin,
}

impl TemplateSource {
    /// The name sent over the API.
    pub fn as_str(&self) -> &'static str {
        match self {
            TemplateSource::App => "app",
            TemplateSource::Instance => "instance",
            TemplateSource::Builtin => "builtin",
        }
    }
}

/// The template a message uses, the locale it is in, and whose it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTemplate {
    /// The template.
    pub template: MessageTemplate,
    /// The locale tag it is stored (or built in) under.
    pub locale: String,
    /// Whose it is.
    pub source: TemplateSource,
}

/// One stored template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredTemplate {
    /// The application it is for (its id), or `None` for the whole instance.
    pub app: Option<String>,
    /// Which message.
    pub kind: AccountEmailKind,
    /// The canonical locale tag.
    pub locale: String,
    /// The message.
    pub template: MessageTemplate,
}

impl StoredTemplate {
    fn to_json(&self) -> Json {
        let mut out = Map::new();
        if let Some(app) = &self.app {
            out.insert("app".into(), json!(app));
        }
        out.insert("kind".into(), json!(self.kind.as_str()));
        out.insert("locale".into(), json!(self.locale));
        out.insert("subject".into(), json!(self.template.subject));
        if let Some(text) = &self.template.text {
            out.insert("text".into(), json!(text));
        }
        if let Some(html) = &self.template.html {
            out.insert("html".into(), json!(html));
        }
        Json::Object(out)
    }

    fn from_json(value: &Json) -> Option<StoredTemplate> {
        let text = |key: &str| value.get(key).and_then(Json::as_str).map(str::to_owned);
        Some(StoredTemplate {
            app: text("app").filter(|a| !a.is_empty()),
            kind: AccountEmailKind::parse(value.get("kind")?.as_str()?).ok()?,
            locale: text("locale")?,
            template: MessageTemplate {
                subject: text("subject")?,
                text: text("text"),
                html: text("html"),
            },
        })
    }

    /// The record as the admin API returns it.
    pub fn api_json(&self) -> Json {
        let mut out = self.to_json();
        if let Json::Object(map) = &mut out {
            map.entry("app").or_insert(Json::Null);
        }
        out
    }
}

/// Everything stored: the templates and the applications' senders.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountEmails {
    /// The stored templates, in the order they were saved.
    pub templates: Vec<StoredTemplate>,
    /// Application id → the mailbox its account emails are sent from.
    pub senders: Vec<(String, String)>,
}

impl AccountEmails {
    fn from_json(value: Option<&Json>) -> AccountEmails {
        let Some(value) = value else {
            return AccountEmails::default();
        };
        let templates = value
            .get("templates")
            .and_then(Json::as_array)
            .map(|list| list.iter().filter_map(StoredTemplate::from_json).collect())
            .unwrap_or_default();
        let senders = value
            .get("senders")
            .and_then(Json::as_object)
            .map(|map| {
                map.iter()
                    .filter_map(|(app, from)| Some((app.clone(), from.as_str()?.to_owned())))
                    .collect()
            })
            .unwrap_or_default();
        AccountEmails { templates, senders }
    }

    fn to_json(&self) -> Json {
        let senders: Map<String, Json> = self
            .senders
            .iter()
            .map(|(app, from)| (app.clone(), json!(from)))
            .collect();
        json!({
            "templates": self.templates.iter().map(StoredTemplate::to_json).collect::<Vec<_>>(),
            "senders": senders,
        })
    }

    /// The stored template for exactly this application (or the instance),
    /// kind and locale tag.
    pub fn find(
        &self,
        app: Option<&str>,
        kind: AccountEmailKind,
        locale: &str,
    ) -> Option<&StoredTemplate> {
        self.templates
            .iter()
            .find(|t| t.app.as_deref() == app && t.kind == kind && t.locale == locale)
    }

    /// The sender an application's account emails go out from, when it has one.
    pub fn sender(&self, app: Option<&str>) -> Option<Mailbox> {
        let app = app?;
        self.senders
            .iter()
            .find(|(a, _)| a == app)
            .and_then(|(_, from)| parse_mailbox(from).ok())
    }

    /// The template a message to somebody whose language is `language` uses,
    /// for `app` (or no application): see the module docs for the order.
    /// `default_locale` is the instance's.
    pub fn resolve(
        &self,
        kind: AccountEmailKind,
        app: Option<&str>,
        language: Option<&str>,
        default_locale: &str,
    ) -> ResolvedTemplate {
        for wanted in candidate_tags(language, default_locale) {
            let stored = |scope: Option<&str>| {
                self.templates
                    .iter()
                    .find(|t| t.app.as_deref() == scope && t.kind == kind && t.locale == wanted)
            };
            if let Some(t) = app.and_then(|app| stored(Some(app))) {
                return resolved(t, TemplateSource::App);
            }
            if let Some(t) = stored(None) {
                return resolved(t, TemplateSource::Instance);
            }
            if let Some(template) = builtin(kind, &wanted) {
                return ResolvedTemplate {
                    template,
                    locale: wanted,
                    source: TemplateSource::Builtin,
                };
            }
        }
        // `candidate_tags` always ends with English, which is built in.
        ResolvedTemplate {
            template: builtin(kind, "en").unwrap_or_else(|| MessageTemplate {
                subject: String::new(),
                text: None,
                html: None,
            }),
            locale: "en".to_owned(),
            source: TemplateSource::Builtin,
        }
    }
}

fn resolved(t: &StoredTemplate, source: TemplateSource) -> ResolvedTemplate {
    ResolvedTemplate {
        template: t.template.clone(),
        locale: t.locale.clone(),
        source,
    }
}

/// The locale tags to try, in order and without repeats: each of the
/// recipient's language, the default locale and English, first as its full
/// tag and then as its language alone.
fn candidate_tags(language: Option<&str>, default_locale: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in [language.unwrap_or(""), default_locale, "en"] {
        let Ok(locale) = Locale::parse(raw) else {
            continue;
        };
        for tag in [locale.as_str(), locale.language()] {
            if !out.iter().any(|t| t == tag) {
                out.push(tag.to_owned());
            }
        }
    }
    out
}

/// A message ready to send: its content, and the sender its application
/// names, if any (otherwise the transport's own).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountEmail {
    /// Subject and bodies, filled.
    pub message: RenderedMessage,
    /// The application's sender, where it has one.
    pub sender: Option<Mailbox>,
}

/// The `kind` message for somebody whose language is `language`, about `app`
/// (its id) or no application: the stored template [`AccountEmails::resolve`]
/// picks, filled with `values`.
pub async fn account_email(
    catalog: &Catalog,
    kind: AccountEmailKind,
    app: Option<&str>,
    language: Option<&str>,
    values: &Placeholders,
) -> AccountEmail {
    // A message about somebody's account goes out whatever happened to the
    // stored wording: one that cannot be read is logged, and the built-in text
    // used.
    let emails = account_emails(catalog).await.unwrap_or_else(|e| {
        sc_log::log_warn!(
            "the account email templates could not be read, so the built-in text is used: {}",
            sc_error::format_chain(&e)
        );
        AccountEmails::default()
    });
    let default_locale = crate::localisation::localisation_settings(catalog)
        .await
        .map(|s| s.default_locale().as_str().to_owned())
        .unwrap_or_else(|_| "en".to_owned());
    let resolved = emails.resolve(kind, app, language, &default_locale);
    AccountEmail {
        message: render(&resolved, values),
        sender: emails.sender(app),
    }
}

/// The stored templates and senders. Nothing stored is the empty set.
pub async fn account_emails(catalog: &Catalog) -> Result<AccountEmails> {
    let stored = crate::store::stored_config(catalog, ACCOUNT_EMAILS).await?;
    Ok(AccountEmails::from_json(stored.as_ref()))
}

async fn save(catalog: &Catalog, emails: &AccountEmails) -> Result<()> {
    if emails.templates.is_empty() && emails.senders.is_empty() {
        crate::store::delete_config(catalog, ACCOUNT_EMAILS).await?;
        return Ok(());
    }
    crate::store::set_config(catalog, ACCOUNT_EMAILS, emails.to_json()).await
}

/// Check and store a template, replacing the one for the same application,
/// kind and locale. Returns it as stored (the locale tag canonical).
pub async fn save_account_email(
    catalog: &Catalog,
    app: Option<&str>,
    kind: AccountEmailKind,
    locale: &str,
    template: MessageTemplate,
) -> Result<StoredTemplate> {
    let record = checked(app, kind, locale, template)?;
    let mut emails = account_emails(catalog).await?;
    emails
        .templates
        .retain(|t| !(t.app == record.app && t.kind == record.kind && t.locale == record.locale));
    emails.templates.push(record.clone());
    save(catalog, &emails).await?;
    Ok(record)
}

/// Remove a stored template, so the message falls back again ("reset to
/// default"). Whether there was one.
pub async fn delete_account_email(
    catalog: &Catalog,
    app: Option<&str>,
    kind: AccountEmailKind,
    locale: &str,
) -> Result<bool> {
    let locale = canonical_locale(locale)?;
    let mut emails = account_emails(catalog).await?;
    let before = emails.templates.len();
    emails
        .templates
        .retain(|t| !(t.app.as_deref() == app && t.kind == kind && t.locale == locale));
    if emails.templates.len() == before {
        return Ok(false);
    }
    save(catalog, &emails).await?;
    Ok(true)
}

/// Set (or with `None` or an empty string, clear) the sender an
/// application's account emails go out from.
pub async fn set_account_email_sender(
    catalog: &Catalog,
    app: &str,
    from: Option<&str>,
) -> Result<()> {
    let app = app.trim();
    if app.is_empty() {
        return Err(Error::invalid("a sender is set for an application"));
    }
    let from = from.map(str::trim).filter(|f| !f.is_empty());
    if let Some(from) = from {
        parse_mailbox(from).map_err(|e| Error::invalid(format!("the sender: {e}")))?;
    }
    let mut emails = account_emails(catalog).await?;
    emails.senders.retain(|(a, _)| a != app);
    if let Some(from) = from {
        emails.senders.push((app.to_owned(), from.to_owned()));
    }
    save(catalog, &emails).await
}

fn canonical_locale(raw: &str) -> Result<String> {
    Ok(Locale::parse(raw)?.as_str().to_owned())
}

/// A template as it would be stored, or why it cannot be.
pub fn checked(
    app: Option<&str>,
    kind: AccountEmailKind,
    locale: &str,
    template: MessageTemplate,
) -> Result<StoredTemplate> {
    let locale = canonical_locale(locale)?;
    let app = app
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(str::to_owned);
    let blank = |s: Option<String>| s.filter(|s| !s.trim().is_empty());
    let template = MessageTemplate {
        subject: template.subject.trim().to_owned(),
        text: blank(template.text),
        html: blank(template.html),
    };
    if template.subject.is_empty() {
        return Err(Error::invalid("the subject must not be empty"));
    }
    if template.text.is_none() && template.html.is_none() {
        return Err(Error::invalid("give a text body, an HTML body, or both"));
    }
    if template.subject.contains(['\r', '\n']) {
        return Err(Error::invalid("the subject must be one line"));
    }
    let allowed = placeholders(kind);
    for (part, value) in [
        ("subject", Some(&template.subject)),
        ("text body", template.text.as_ref()),
        ("HTML body", template.html.as_ref()),
    ] {
        let Some(value) = value else { continue };
        if value.chars().count() > MAX_TEMPLATE_CHARS {
            return Err(Error::invalid(format!(
                "the {part} is longer than {MAX_TEMPLATE_CHARS} characters"
            )));
        }
        for name in placeholder_names(value) {
            if !allowed.contains(&name) {
                return Err(Error::invalid(format!(
                    "the {part} uses `{{{{{name}}}}}`, which this message does not have; \
                     it has {}",
                    allowed
                        .iter()
                        .map(|p| format!("{{{{{p}}}}}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
        }
    }
    let required = kind.required_placeholder();
    let carries = |body: &Option<String>| {
        body.as_deref()
            .is_some_and(|b| placeholder_names(b).contains(&required))
    };
    if !carries(&template.text) && !carries(&template.html) {
        let what = match kind {
            AccountEmailKind::InitialPassword => "the password",
            _ => "the link to choose a password",
        };
        return Err(Error::invalid(format!(
            "the body must contain `{{{{{required}}}}}`, where {what} goes"
        )));
    }
    Ok(StoredTemplate {
        app,
        kind,
        locale,
        template,
    })
}

/// How long a link works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Validity {
    /// So many days.
    Days(i64),
    /// So many minutes.
    Minutes(i64),
}

impl Validity {
    /// As a duration: how long a token issued for it works.
    pub fn duration(self) -> chrono::Duration {
        match self {
            Validity::Days(n) => chrono::Duration::days(n),
            Validity::Minutes(n) => chrono::Duration::minutes(n),
        }
    }

    /// In words, in `locale`'s language (English unless it is German).
    pub fn words(self, locale: &str) -> String {
        let german = locale == "de" || locale.starts_with("de-");
        let (n, unit) = match (self, german) {
            (Validity::Days(1), false) => (1, "day"),
            (Validity::Days(n), false) => (n, "days"),
            (Validity::Minutes(1), false) => (1, "minute"),
            (Validity::Minutes(n), false) => (n, "minutes"),
            (Validity::Days(1), true) => (1, "Tag"),
            (Validity::Days(n), true) => (n, "Tagen"),
            (Validity::Minutes(1), true) => (1, "Minute"),
            (Validity::Minutes(n), true) => (n, "Minuten"),
        };
        format!("{n} {unit}")
    }
}

/// What the placeholders are filled with.
#[derive(Debug, Clone, Default)]
pub struct Placeholders {
    /// `{{email}}`.
    pub email: String,
    /// `{{app_name}}`.
    pub app_name: String,
    /// `{{link}}`.
    pub link: String,
    /// `{{valid_for}}`, in the template's locale.
    pub valid_for: Option<Validity>,
    /// `{{password}}`.
    pub password: Option<String>,
}

/// A message with its placeholders filled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedMessage {
    /// The subject line.
    pub subject: String,
    /// The plain-text body.
    pub text: Option<String>,
    /// The HTML body.
    pub html: Option<String>,
}

/// Fill `resolved`'s placeholders.
pub fn render(resolved: &ResolvedTemplate, values: &Placeholders) -> RenderedMessage {
    let valid_for = values
        .valid_for
        .map(|v| v.words(&resolved.locale))
        .unwrap_or_default();
    let value = |name: &str| -> Option<String> {
        Some(match name {
            PH_EMAIL => values.email.clone(),
            PH_APP_NAME => values.app_name.clone(),
            PH_LINK => values.link.clone(),
            PH_VALID_FOR => valid_for.clone(),
            PH_PASSWORD => values.password.clone().unwrap_or_default(),
            _ => return None,
        })
    };
    let t = &resolved.template;
    RenderedMessage {
        // One line, whatever a value holds.
        subject: fill(&t.subject, |n| {
            value(n).map(|v| v.replace(['\r', '\n'], " "))
        }),
        text: t.text.as_deref().map(|s| fill(s, value)),
        html: t
            .html
            .as_deref()
            .map(|s| fill(s, |n| value(n).map(|v| escape_html(&v)))),
    }
}

/// `template` with each `{{name}}` that `value` knows replaced; any other
/// `{{…}}` is left as it is.
fn fill(template: &str, value: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find("{{") {
        out.push_str(&rest[..open]);
        let after = &rest[open + 2..];
        match after.find("}}") {
            Some(close) => match value(after[..close].trim()) {
                Some(v) => {
                    out.push_str(&v);
                    rest = &after[close + 2..];
                }
                None => {
                    out.push_str("{{");
                    rest = after;
                }
            },
            None => {
                out.push_str(&rest[open..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// The names of the `{{…}}` placeholders in `s`.
fn placeholder_names(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(open) = rest.find("{{") {
        let after = &rest[open + 2..];
        let Some(close) = after.find("}}") else { break };
        out.push(after[..close].trim());
        rest = &after[close + 2..];
    }
    out
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// The locales with a built-in text.
pub const BUILTIN_LOCALES: [&str; 2] = ["en", "de"];

/// The built-in text of `kind` in `locale`, where there is one.
pub fn builtin(kind: AccountEmailKind, locale: &str) -> Option<MessageTemplate> {
    let (subject, text) = match (kind, locale) {
        (AccountEmailKind::InitialPassword, "en") => (
            "Your sign-in details for {{app_name}}",
            "A password has been set for your account. Sign in with these details:\n\n\
             Site:     {{link}}\nEmail:    {{email}}\nPassword: {{password}}\n",
        ),
        (AccountEmailKind::InitialPassword, "de") => (
            "Ihre Zugangsdaten für {{app_name}}",
            "Für Ihr Konto wurde ein Passwort festgelegt. Melden Sie sich mit diesen Daten an:\n\n\
             Adresse:  {{link}}\nE-Mail:   {{email}}\nPasswort: {{password}}\n",
        ),
        (AccountEmailKind::Invitation, "en") => (
            "Set your password for {{app_name}}",
            "You have an account ({{email}}) for {{app_name}}.\n\n\
             To choose your password and sign in, open this link:\n\n{{link}}\n\n\
             The link works once, and expires in {{valid_for}}.\n",
        ),
        (AccountEmailKind::Invitation, "de") => (
            "Legen Sie Ihr Passwort für {{app_name}} fest",
            "Für Sie wurde ein Konto ({{email}}) für {{app_name}} angelegt.\n\n\
             Um Ihr Passwort zu wählen und sich anzumelden, öffnen Sie diesen Link:\n\n{{link}}\n\n\
             Der Link funktioniert einmal und läuft in {{valid_for}} ab.\n",
        ),
        (AccountEmailKind::PasswordReset, "en") => (
            "Reset your password for {{app_name}}",
            "A new password was requested for your account ({{email}}) on {{app_name}}.\n\n\
             To choose a new password, open this link:\n\n{{link}}\n\n\
             The link works once, and expires in {{valid_for}}. Until you use it, your \
             password does not change. If you did not ask for this, you can ignore this email.\n",
        ),
        (AccountEmailKind::PasswordReset, "de") => (
            "Setzen Sie Ihr Passwort für {{app_name}} zurück",
            "Für Ihr Konto ({{email}}) bei {{app_name}} wurde ein neues Passwort angefordert.\n\n\
             Um ein neues Passwort zu wählen, öffnen Sie diesen Link:\n\n{{link}}\n\n\
             Der Link funktioniert einmal und läuft in {{valid_for}} ab. Bis Sie ihn verwenden, \
             bleibt Ihr Passwort unverändert. Wenn Sie dies nicht angefordert haben, können Sie \
             diese E-Mail ignorieren.\n",
        ),
        _ => return None,
    };
    Some(MessageTemplate {
        subject: subject.to_owned(),
        text: Some(text.to_owned()),
        html: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template(subject: &str, text: &str) -> MessageTemplate {
        MessageTemplate {
            subject: subject.to_owned(),
            text: Some(text.to_owned()),
            html: None,
        }
    }

    fn stored(
        app: Option<&str>,
        kind: AccountEmailKind,
        locale: &str,
        subject: &str,
    ) -> StoredTemplate {
        checked(app, kind, locale, template(subject, "go: {{link}}")).unwrap()
    }

    #[test]
    fn every_builtin_passes_its_own_check() {
        for kind in AccountEmailKind::ALL {
            for locale in BUILTIN_LOCALES {
                let t = builtin(kind, locale).unwrap();
                checked(None, kind, locale, t).unwrap();
            }
        }
    }

    #[test]
    fn a_template_is_resolved_app_then_instance_then_builtin_per_locale() {
        let kind = AccountEmailKind::PasswordReset;
        let mut emails = AccountEmails::default();
        let r = emails.resolve(kind, Some("A"), Some("de-CH"), "en");
        assert_eq!(
            (r.source, r.locale.as_str()),
            (TemplateSource::Builtin, "de")
        );

        emails
            .templates
            .push(stored(None, kind, "de", "instance de"));
        let r = emails.resolve(kind, Some("A"), Some("de-CH"), "en");
        assert_eq!(r.template.subject, "instance de");

        emails
            .templates
            .push(stored(Some("A"), kind, "de", "app de"));
        let r = emails.resolve(kind, Some("A"), Some("de-CH"), "en");
        assert_eq!(
            (r.source, r.template.subject.as_str()),
            (TemplateSource::App, "app de")
        );
        // Another application gets the instance's.
        assert_eq!(
            emails
                .resolve(kind, Some("B"), Some("de"), "en")
                .template
                .subject,
            "instance de"
        );

        // A language with nothing at all falls to the default locale.
        let r = emails.resolve(kind, None, Some("fr"), "de");
        assert_eq!(r.template.subject, "instance de");
        // …and with no default either, to English.
        let r = emails.resolve(kind, None, Some("fr"), "fr");
        assert_eq!(
            (r.source, r.locale.as_str()),
            (TemplateSource::Builtin, "en")
        );
    }

    #[test]
    fn a_template_without_its_link_or_with_an_unknown_placeholder_is_refused() {
        let kind = AccountEmailKind::Invitation;
        let err = checked(None, kind, "en", template("Hi", "Welcome")).unwrap_err();
        assert!(err.to_string().contains("{{link}}"), "{err}");
        let err = checked(None, kind, "en", template("Hi", "{{link}} {{password}}")).unwrap_err();
        assert!(err.to_string().contains("{{password}}"), "{err}");
        let err = checked(
            None,
            AccountEmailKind::InitialPassword,
            "en",
            template("Hi", "{{link}}"),
        )
        .unwrap_err();
        assert!(err.to_string().contains("{{password}}"), "{err}");
        assert!(checked(None, kind, "xx-!!", template("Hi", "{{link}}")).is_err());
        assert!(checked(None, kind, "en", template("", "{{link}}")).is_err());
        // An HTML body alone may carry it.
        let html = MessageTemplate {
            subject: "Hi".into(),
            text: None,
            html: Some("<a href=\"{{ link }}\">go</a>".into()),
        };
        assert_eq!(checked(None, kind, "DE", html).unwrap().locale, "de");
    }

    #[test]
    fn rendering_fills_each_body_and_escapes_only_html() {
        let resolved = ResolvedTemplate {
            template: MessageTemplate {
                subject: "{{app_name}}: {{ email }}".into(),
                text: Some("{{link}} for {{valid_for}} {{unknown}}".into()),
                html: Some("<b>{{app_name}}</b>".into()),
            },
            locale: "de".into(),
            source: TemplateSource::Instance,
        };
        let out = render(
            &resolved,
            &Placeholders {
                email: "a@b.c".into(),
                app_name: "R&D <app>".into(),
                link: "https://x/#token=1".into(),
                valid_for: Some(Validity::Days(7)),
                password: None,
            },
        );
        assert_eq!(out.subject, "R&D <app>: a@b.c");
        assert_eq!(
            out.text.unwrap(),
            "https://x/#token=1 for 7 Tagen {{unknown}}"
        );
        assert_eq!(out.html.unwrap(), "<b>R&amp;D &lt;app&gt;</b>");
    }

    #[test]
    fn the_stored_form_reads_back() {
        let mut emails = AccountEmails::default();
        emails
            .templates
            .push(stored(Some("A"), AccountEmailKind::Invitation, "en", "x"));
        emails
            .senders
            .push(("A".into(), "Support <s@example.com>".into()));
        let back = AccountEmails::from_json(Some(&emails.to_json()));
        assert_eq!(back, emails);
        assert_eq!(back.sender(Some("A")).unwrap().address, "s@example.com");
        assert!(back.sender(None).is_none());
    }
}
