//! The email settings: how this installation sends mail, and to whom it says it
//! is from (design §18.2).
//!
//! One transport, configured the way an admin already knows how to configure a
//! mail client: a host, a port, a security mode, a username and password, and
//! the address messages come from. An installation with a `smtp_host` sends mail
//! and one without it does not, which is why [`EmailSettings::load`] answers
//! `Option` rather than a "disabled" variant.
//!
//! **How the transport signs in** is `smtp_auth_method` ([`SmtpAuth`]), and it
//! says so in the setting rather than guessing from the host:
//!
//! - `password` (the default, and what every installation that predates the
//!   setting is): a username and password, or none for an unauthenticated relay.
//! - `oauth2`: SMTP with an OAuth 2.0 access token (`AUTH XOAUTH2`), for a
//!   provider that has turned basic authentication off.
//! - `microsoft_graph`: **not SMTP at all** — the message is posted to
//!   Microsoft Graph's `sendMail` with an OAuth 2.0 access token, for a Microsoft
//!   365 tenant where SMTP AUTH is disabled. No host, port or TLS settings apply.
//!
//! The two OAuth methods share the provider's settings (`smtp_oauth_*`): the
//! authorization and token endpoints, the client id and secret registered with
//! the provider, and the scopes. The **tokens** an admin's consent grants
//! ([`SMTP_OAUTH_TOKENS`]) are not a setting anybody types: Settings → Email's
//! *Authorize* button runs the consent flow and the server stores them, and the
//! transport renews the access token with the refresh token when it is due.
//!
//! The keys live here, next to the type that reads them, so adding one cannot
//! leave the declaration and the reader disagreeing about its name or its type —
//! the arrangement [`crate::ssl`] is in.
//!
//! **The password is a `secret`** ([`FormField::secret`]): redacted wherever the
//! settings are serialised, and a save that submits the sentinel back keeps what
//! is stored. It is *not* encrypted at rest — it sits in the primary database
//! like the TLS private key and like an LLM provider's API key (§11.1) — and
//! saying so is better than implying a protection a database dump would
//! disprove.
//!
//! [`ssl`]: crate::ssl

use sc_catalog::Catalog;
use sc_error::{Error, Result};
use sc_types::{Attrs, BasicType, FormField};
use serde_json::Value as Json;

use crate::defs::{ConfigDef, ConfigSection};

/// The SMTP server's hostname. Empty means this installation sends no mail.
pub const SMTP_HOST: &str = "smtp_host";
/// The port to connect to — 587 by default, the submission port.
pub const SMTP_PORT: &str = "smtp_port";
/// How the connection is secured: `starttls`, `tls` or `none`.
pub const SMTP_SECURITY: &str = "smtp_security";
/// The username to authenticate with. Empty means no authentication.
pub const SMTP_USERNAME: &str = "smtp_username";
/// The password to authenticate with. A [`secret`](FormField::secret).
pub const SMTP_PASSWORD: &str = "smtp_password";
/// The address messages are sent from — a mailbox, with or without a name.
pub const EMAIL_FROM: &str = "email_from";
/// The name the server's certificate is checked against, when it is not the
/// host — a host given as an IP address. Empty means the host.
pub const SMTP_CERTIFICATE_NAME: &str = "smtp_certificate_name";
/// Whether the server's certificate is checked: `verify` or `accept_any`.
pub const SMTP_CERTIFICATE_CHECK: &str = "smtp_certificate_check";
/// How the transport signs in: `password`, `oauth2` or `microsoft_graph`
/// ([`SmtpAuth`]).
pub const SMTP_AUTH_METHOD: &str = "smtp_auth_method";
/// The provider's authorization endpoint, where the admin's browser is sent to
/// consent.
pub const SMTP_OAUTH_AUTHORIZATION_URL: &str = "smtp_oauth_authorization_url";
/// The provider's token endpoint, where a code and a refresh token are
/// exchanged for an access token.
pub const SMTP_OAUTH_TOKEN_URL: &str = "smtp_oauth_token_url";
/// The client (application) id registered with the provider.
pub const SMTP_OAUTH_CLIENT_ID: &str = "smtp_oauth_client_id";
/// The client secret registered with the provider. A [`secret`](FormField::secret).
pub const SMTP_OAUTH_CLIENT_SECRET: &str = "smtp_oauth_client_secret";
/// The scopes asked for, space separated.
pub const SMTP_OAUTH_SCOPES: &str = "smtp_oauth_scopes";
/// The tokens the admin's consent granted: `{ access_token, refresh_token,
/// expires_at, client_id, authorized_at }`. Internal ([`crate::internal_defs`]):
/// written by the consent flow and the renewal, never by a form.
pub const SMTP_OAUTH_TOKENS: &str = "smtp_oauth_tokens";

/// `smtp_auth_method = "password"`: a username and password, or none.
pub const AUTH_PASSWORD: &str = "password";
/// `smtp_auth_method = "oauth2"`: SMTP with an OAuth 2.0 access token.
pub const AUTH_OAUTH2: &str = "oauth2";
/// `smtp_auth_method = "microsoft_graph"`: Microsoft Graph's `sendMail`, not
/// SMTP.
pub const AUTH_MICROSOFT_GRAPH: &str = "microsoft_graph";

/// `smtp_certificate_check = "verify"`: the certificate must be issued by a
/// trusted CA for the host (or the certificate name).
pub const CERTIFICATE_VERIFY: &str = "verify";
/// `smtp_certificate_check = "accept_any"`: any certificate is accepted —
/// self-signed, expired, or for another name. The connection is encrypted but
/// nothing proves it reaches the right server.
pub const CERTIFICATE_ACCEPT_ANY: &str = "accept_any";

/// `smtp_security = "starttls"`: connect in the clear, then upgrade.
pub const SECURITY_STARTTLS: &str = "starttls";
/// `smtp_security = "tls"`: TLS from the first byte (implicit TLS, port 465).
pub const SECURITY_TLS: &str = "tls";
/// `smtp_security = "none"`: no TLS at all.
pub const SECURITY_NONE: &str = "none";

/// The submission port (RFC 6409), which is what STARTTLS submission uses.
pub const DEFAULT_SMTP_PORT: i64 = 587;

/// The email settings, as one section of the settings screen.
pub fn email_section() -> ConfigSection {
    ConfigSection {
        name: "email",
        label: "Email",
        description: "The SMTP server used by this instance to send mail.",
        // This instance's own: never in the installation's structure (§3.4).
        portable: false,
        fields: vec![
            ConfigDef::help(
                FormField::new(SMTP_AUTH_METHOD, BasicType::Text)
                    .label("Sending method")
                    .labelled_options([
                        (AUTH_PASSWORD, "SMTP with a password"),
                        (AUTH_OAUTH2, "SMTP with OAuth 2.0"),
                        (AUTH_MICROSOFT_GRAPH, "Microsoft 365 (Graph API)"),
                    ])
                    .default_value(AUTH_PASSWORD),
                "SMTP with a password: a username and password, or none for a relay that does \
                 not authenticate. SMTP with OAuth 2.0: an access token from the provider \
                 (XOAUTH2). Microsoft 365 (Graph API): sends through Microsoft Graph instead \
                 of SMTP, for a tenant where SMTP AUTH is turned off.",
            ),
            ConfigDef::help(
                FormField::new(SMTP_HOST, BasicType::Text)
                    .label("SMTP host")
                    .show_if(SMTP_AUTH_METHOD, smtp_methods()),
                "The mail server's hostname, e.g. smtp.example.com.",
            ),
            ConfigDef::help(
                FormField::new(SMTP_PORT, BasicType::Int)
                    .label("Port")
                    .default_value(DEFAULT_SMTP_PORT)
                    .show_if(SMTP_AUTH_METHOD, smtp_methods()),
                "587 for STARTTLS submission, 465 for implicit TLS, 25 for an unauthenticated \
                 relay on the local network.",
            ),
            ConfigDef::help(
                FormField::new(SMTP_SECURITY, BasicType::Text)
                    .label("Connection security")
                    .options([SECURITY_STARTTLS, SECURITY_TLS, SECURITY_NONE])
                    .default_value(SECURITY_STARTTLS)
                    .show_if(SMTP_AUTH_METHOD, smtp_methods()),
                "starttls: upgrades, port 587. tls: encrypted from the start, port 465. none: \
                 plain SMTP, local network only, no credentials.",
            ),
            ConfigDef::help(
                FormField::new(SMTP_USERNAME, BasicType::Text)
                    .label("Username")
                    .show_if(SMTP_AUTH_METHOD, smtp_methods()),
                "Leave empty for a relay that does not authenticate. With OAuth 2.0, the \
                 mailbox the token was granted for.",
            ),
            ConfigDef::help(
                FormField::new(SMTP_PASSWORD, BasicType::Text)
                    .label("Password")
                    .secret()
                    .show_if(SMTP_AUTH_METHOD, vec![Json::from(AUTH_PASSWORD)]),
                "Leave empty for a relay that does not authenticate.",
            ),
            ConfigDef::help(
                FormField::new(SMTP_OAUTH_AUTHORIZATION_URL, BasicType::Text)
                    .label("OAuth authorization URL")
                    .show_if(SMTP_AUTH_METHOD, oauth_methods()),
                "Where the provider asks for consent. Microsoft: \
                 https://login.microsoftonline.com/<tenant>/oauth2/v2.0/authorize",
            ),
            ConfigDef::help(
                FormField::new(SMTP_OAUTH_TOKEN_URL, BasicType::Text)
                    .label("OAuth token URL")
                    .show_if(SMTP_AUTH_METHOD, oauth_methods()),
                "Where tokens are issued and renewed. Microsoft: \
                 https://login.microsoftonline.com/<tenant>/oauth2/v2.0/token",
            ),
            ConfigDef::help(
                FormField::new(SMTP_OAUTH_CLIENT_ID, BasicType::Text)
                    .label("OAuth client ID")
                    .show_if(SMTP_AUTH_METHOD, oauth_methods()),
                "The application (client) id registered with the provider. Register this \
                 server's /_feldspar/oauth/callback address as its redirect URI.",
            ),
            ConfigDef::help(
                FormField::new(SMTP_OAUTH_CLIENT_SECRET, BasicType::Text)
                    .label("OAuth client secret")
                    .secret()
                    .show_if(SMTP_AUTH_METHOD, oauth_methods()),
                "The client secret registered with the provider.",
            ),
            ConfigDef::help(
                FormField::new(SMTP_OAUTH_SCOPES, BasicType::Text)
                    .label("OAuth scopes")
                    .show_if(SMTP_AUTH_METHOD, oauth_methods()),
                "Space separated. Include offline_access so the token can be renewed. Microsoft \
                 SMTP: offline_access https://outlook.office.com/SMTP.Send. Microsoft Graph: \
                 offline_access https://graph.microsoft.com/Mail.Send",
            ),
            ConfigDef::help(
                FormField::new(EMAIL_FROM, BasicType::Text).label("From address"),
                "From address on messages — either a bare address \
                 (saltcorn@example.com) or a name and one (Saltcorn <saltcorn@example.com>). \
                 With Microsoft 365, the mailbox that authorized sending, or one it may send as.",
            ),
            ConfigDef::help(
                FormField::new(SMTP_CERTIFICATE_NAME, BasicType::Text)
                    .label("Certificate name")
                    .show_if(SMTP_AUTH_METHOD, smtp_methods()),
                "Check the certificate against this name instead of the host. Needed when the \
                 host is an IP, or the certificate has another name.",
            ),
            ConfigDef::help(
                FormField::new(SMTP_CERTIFICATE_CHECK, BasicType::Text)
                    .label("Certificate check")
                    .options([CERTIFICATE_VERIFY, CERTIFICATE_ACCEPT_ANY])
                    .default_value(CERTIFICATE_VERIFY)
                    .show_if(SMTP_AUTH_METHOD, smtp_methods()),
                "verify: only a trusted certificate for the host. accept_any: any certificate, \
                 still encrypted, but use only on a trusted network.",
            ),
        ]
        // Applied as one: the server checks these together (`EmailSettings::from_config`), so a
        // field saved as it was typed would be refused half-way through.
        .into_iter()
        .map(ConfigDef::applied)
        .collect(),
    }
}

/// The methods that send over SMTP, for the fields only SMTP has.
fn smtp_methods() -> Vec<Json> {
    vec![Json::from(AUTH_PASSWORD), Json::from(AUTH_OAUTH2)]
}

/// The methods that sign in with an OAuth 2.0 access token.
fn oauth_methods() -> Vec<Json> {
    vec![Json::from(AUTH_OAUTH2), Json::from(AUTH_MICROSOFT_GRAPH)]
}

/// The declaration of [`SMTP_OAUTH_TOKENS`], for [`crate::internal_defs`].
pub(crate) fn oauth_tokens_def() -> ConfigDef {
    ConfigDef::new(
        FormField::new(SMTP_OAUTH_TOKENS, BasicType::Json)
            .label("Email OAuth tokens")
            .secret(),
    )
}

/// The OAuth 2.0 client the email transport signs in as: the provider's two
/// endpoints, the client registered with it and the scopes asked for.
#[derive(Clone, PartialEq, Eq)]
pub struct OAuthClient {
    /// Where the admin's browser is sent to consent.
    pub authorization_url: String,
    /// Where codes and refresh tokens are exchanged for access tokens.
    pub token_url: String,
    /// The client id.
    pub client_id: String,
    /// The client secret, empty for a public client.
    pub client_secret: sc_error::Secret<String>,
    /// The scopes, space separated.
    pub scopes: String,
}

impl std::fmt::Debug for OAuthClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthClient")
            .field("authorization_url", &self.authorization_url)
            .field("token_url", &self.token_url)
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &if self.client_secret.is_empty() {
                    ""
                } else {
                    "<redacted>"
                },
            )
            .field("scopes", &self.scopes)
            .finish()
    }
}

/// How the transport signs in (`smtp_auth_method`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SmtpAuth {
    /// SMTP with [`username`](EmailSettings::username) and
    /// [`password`](EmailSettings::password), or no authentication when there
    /// is no username.
    Password,
    /// SMTP, signing in as [`username`](EmailSettings::username) with an access
    /// token from this client (`AUTH XOAUTH2`).
    OAuth2(OAuthClient),
    /// Microsoft Graph's `sendMail`, with an access token from this client. Not
    /// SMTP: the host, port and TLS settings do not apply.
    MicrosoftGraph(OAuthClient),
}

impl SmtpAuth {
    /// The OAuth client, for the two methods that have one.
    pub fn oauth_client(&self) -> Option<&OAuthClient> {
        match self {
            SmtpAuth::Password => None,
            SmtpAuth::OAuth2(client) | SmtpAuth::MicrosoftGraph(client) => Some(client),
        }
    }

    /// The stored spelling.
    pub fn as_str(&self) -> &'static str {
        match self {
            SmtpAuth::Password => AUTH_PASSWORD,
            SmtpAuth::OAuth2(_) => AUTH_OAUTH2,
            SmtpAuth::MicrosoftGraph(_) => AUTH_MICROSOFT_GRAPH,
        }
    }
}

/// The tokens the admin's consent granted, as [`SMTP_OAUTH_TOKENS`] holds them.
#[derive(Clone, PartialEq, Eq)]
pub struct OAuthTokens {
    /// The access token a message is sent with.
    pub access_token: sc_error::Secret<String>,
    /// The token that renews it, when the provider granted one.
    pub refresh_token: Option<sc_error::Secret<String>>,
    /// When the access token lapses, when the provider said.
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
    /// The client the tokens were granted to: tokens for another client cannot
    /// be renewed by this one, so a changed client id asks for consent again.
    pub client_id: String,
    /// When the admin consented.
    pub authorized_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl std::fmt::Debug for OAuthTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthTokens")
            .field("access_token", &"<redacted>")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "<redacted>"),
            )
            .field("expires_at", &self.expires_at)
            .field("client_id", &self.client_id)
            .field("authorized_at", &self.authorized_at)
            .finish()
    }
}

impl OAuthTokens {
    /// Read the stored record; `None` for one that is not a record with an
    /// access token (nothing stored, or something else).
    pub fn from_json(value: &Json) -> Option<OAuthTokens> {
        let text = |key: &str| {
            value
                .get(key)
                .and_then(Json::as_str)
                .filter(|s| !s.is_empty())
        };
        let time = |key: &str| {
            text(key)
                .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                .map(|t| t.with_timezone(&chrono::Utc))
        };
        Some(OAuthTokens {
            access_token: text("access_token")?.to_owned().into(),
            refresh_token: text("refresh_token").map(|t| t.to_owned().into()),
            expires_at: time("expires_at"),
            client_id: text("client_id").unwrap_or_default().to_owned(),
            authorized_at: time("authorized_at"),
        })
    }

    /// The record as [`SMTP_OAUTH_TOKENS`] stores it.
    pub fn to_json(&self) -> Json {
        serde_json::json!({
            "access_token": self.access_token.expose(),
            "refresh_token": self.refresh_token.as_ref().map(|t| t.expose().clone()),
            "expires_at": self.expires_at.map(|t| t.to_rfc3339()),
            "client_id": self.client_id,
            "authorized_at": self.authorized_at.map(|t| t.to_rfc3339()),
        })
    }

    /// A provider's token response (`{ access_token, refresh_token?,
    /// expires_in? }`) for `client_id`, keeping `previous`'s refresh token
    /// when the response carries none (Google keeps the one it gave; Microsoft
    /// sends a new one each time) and its consent time.
    pub fn from_response(
        response: &Json,
        client_id: &str,
        previous: Option<&OAuthTokens>,
    ) -> Result<OAuthTokens> {
        let access_token = response
            .get("access_token")
            .and_then(Json::as_str)
            .filter(|t| !t.is_empty())
            .ok_or_else(|| Error::invalid("the provider's answer has no access token"))?;
        let refresh_token = response
            .get("refresh_token")
            .and_then(Json::as_str)
            .filter(|t| !t.is_empty())
            .map(|t| t.to_owned().into())
            .or_else(|| previous.and_then(|p| p.refresh_token.clone()));
        let seconds = match response.get("expires_in") {
            Some(Json::Number(n)) => n.as_i64(),
            Some(Json::String(s)) => s.trim().parse().ok(),
            _ => None,
        };
        let now = chrono::Utc::now();
        Ok(OAuthTokens {
            access_token: access_token.to_owned().into(),
            refresh_token,
            expires_at: seconds.map(|s| now + chrono::Duration::seconds(s)),
            client_id: client_id.to_owned(),
            authorized_at: previous.and_then(|p| p.authorized_at).or(Some(now)),
        })
    }

    /// Whether the access token is good for at least `margin` more.
    pub fn good_for(&self, margin: chrono::Duration) -> bool {
        self.expires_at
            .is_none_or(|at| at - chrono::Utc::now() > margin)
    }
}

/// The stored tokens, `None` when the admin has not authorized sending.
pub async fn oauth_tokens(catalog: &Catalog) -> Result<Option<OAuthTokens>> {
    Ok(crate::store::stored_config(catalog, SMTP_OAUTH_TOKENS)
        .await?
        .as_ref()
        .and_then(OAuthTokens::from_json))
}

/// Store `tokens` as the ones the transport sends with.
pub async fn store_oauth_tokens(catalog: &Catalog, tokens: &OAuthTokens) -> Result<()> {
    crate::store::set_config(catalog, SMTP_OAUTH_TOKENS, tokens.to_json()).await
}

/// How the SMTP connection is secured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtpSecurity {
    /// Connect in the clear and issue `STARTTLS`.
    StartTls,
    /// TLS from the first byte.
    Tls,
    /// No TLS.
    None,
}

impl SmtpSecurity {
    /// Parse a stored `smtp_security`. An unrecognised value is an error naming
    /// it — the declaration's `options` mean this can only happen to a row
    /// written before the option existed.
    pub fn parse(raw: &str) -> Result<SmtpSecurity> {
        match raw {
            SECURITY_STARTTLS => Ok(SmtpSecurity::StartTls),
            SECURITY_TLS => Ok(SmtpSecurity::Tls),
            SECURITY_NONE => Ok(SmtpSecurity::None),
            other => Err(Error::invalid(format!(
                "unknown `{SMTP_SECURITY}` `{other}`; expected {SECURITY_STARTTLS}, \
                 {SECURITY_TLS} or {SECURITY_NONE}"
            ))),
        }
    }

    /// The stored spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            SmtpSecurity::StartTls => SECURITY_STARTTLS,
            SmtpSecurity::Tls => SECURITY_TLS,
            SmtpSecurity::None => SECURITY_NONE,
        }
    }
}

/// One email address, with the display name it may be written with.
///
/// Parsed here, at layer 5, rather than by the transport, because the *from*
/// address is a setting and a setting is checked where it is declared — the same
/// reason `ssl_mode` is parsed beside its key. The transport reuses this rather
/// than parsing a second time in a second grammar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mailbox {
    /// The display name, when the address was written with one.
    pub name: Option<String>,
    /// The address itself: `local@domain`.
    pub address: String,
}

impl Mailbox {
    /// The mailbox as a message header writes it.
    pub fn to_header(&self) -> String {
        match &self.name {
            // A name with a comma, an angle bracket or a quote in it has to be a
            // quoted string, or the header parses as two mailboxes. Cheap to do
            // and impossible to notice missing until a recipient list splits in
            // the wrong place.
            Some(name) if name.contains([',', '<', '>', '"', ':', ';', '@']) => {
                format!("\"{}\" <{}>", name.replace('"', "\\\""), self.address)
            }
            Some(name) => format!("{name} <{}>", self.address),
            None => self.address.clone(),
        }
    }
}

/// Parse `ada@example.com` or `Ada Lovelace <ada@example.com>` into a mailbox.
///
/// Deliberately syntactic and deliberately strict about the shape rather than
/// the character set: this exists to catch the address an admin *mistyped*
/// (a missing `@`, a stray space, a name with no address behind it), not to
/// re-implement RFC 5322 — the mail server is the authority on whether an
/// address exists, and no parser can know that.
pub fn parse_mailbox(raw: &str) -> Result<Mailbox> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(Error::invalid(
            "an email address is required, but this one is empty",
        ));
    }
    let (name, address) = match raw.rfind('<') {
        Some(open) => {
            let Some(close) = raw.rfind('>') else {
                return Err(Error::invalid(format!(
                    "`{raw}` opens a `<` for the address but never closes it"
                )));
            };
            if close < open {
                return Err(Error::invalid(format!(
                    "`{raw}` closes the address's `>` before it opens the `<`"
                )));
            }
            let name = raw[..open].trim().trim_matches('"').trim();
            let name = if name.is_empty() {
                None
            } else {
                Some(name.to_owned())
            };
            (name, raw[open + 1..close].trim())
        }
        None => (None, raw),
    };
    check_address(address, raw)?;
    Ok(Mailbox {
        name,
        address: address.to_owned(),
    })
}

/// The shape an address has to have. `whole` is what the admin typed, so the
/// error can quote it rather than the fragment this function was handed.
fn check_address(address: &str, whole: &str) -> Result<()> {
    let invalid = |why: &str| {
        Err(Error::invalid(format!(
            "`{whole}` is not an email address: {why}"
        )))
    };
    if address.is_empty() {
        return invalid("there is no address between the angle brackets");
    }
    if address.chars().any(char::is_whitespace) {
        return invalid("an address cannot contain spaces");
    }
    let mut parts = address.rsplitn(2, '@');
    // `rsplitn` yields the last part first, so this is domain-then-local.
    let (Some(domain), Some(local)) = (parts.next(), parts.next()) else {
        return invalid("it has no `@`");
    };
    if local.is_empty() {
        return invalid("there is nothing before the `@`");
    }
    if domain.is_empty() {
        return invalid("there is nothing after the `@`");
    }
    if domain.starts_with('.') || domain.ends_with('.') || domain.contains("..") {
        return invalid("the domain is not a hostname");
    }
    Ok(())
}

/// The email settings as the sender acts on them.
///
/// Constructed only through [`EmailSettings::load`] or
/// [`EmailSettings::from_config`], both of which run [`EmailSettings::check`],
/// so holding one of these means the settings were coherent when they were read.
///
/// `Debug` is written by hand so the password never reaches a log line or a
/// test failure: an override's settings are rendered from a row, and an
/// error that prints them would print the account's password.
#[derive(Clone)]
pub struct EmailSettings {
    /// The SMTP server's hostname.
    pub host: String,
    /// The port to connect to.
    pub port: u16,
    /// How the connection is secured.
    pub security: SmtpSecurity,
    /// The username, empty when the relay does not authenticate.
    pub username: String,
    /// The password that goes with [`username`](EmailSettings::username).
    pub password: sc_error::Secret<String>,
    /// What messages say they are from.
    pub from: Mailbox,
    /// The name the certificate is checked against in place of
    /// [`host`](EmailSettings::host), when the host is an IP address or a name
    /// the certificate does not carry.
    pub certificate_name: Option<String>,
    /// Accept any certificate: self-signed, expired, or for another name.
    pub accept_any_certificate: bool,
    /// How the transport signs in.
    pub auth: SmtpAuth,
}

impl std::fmt::Debug for EmailSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmailSettings")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("security", &self.security)
            .field("username", &self.username)
            .field(
                "password",
                &if self.password.is_empty() {
                    ""
                } else {
                    "<redacted>"
                },
            )
            .field("from", &self.from)
            .field("certificate_name", &self.certificate_name)
            .field("accept_any_certificate", &self.accept_any_certificate)
            .field("auth", &self.auth)
            .finish()
    }
}

impl EmailSettings {
    /// Whether this transport authenticates with a password.
    pub fn authenticates(&self) -> bool {
        self.auth == SmtpAuth::Password && !self.username.is_empty()
    }

    /// Read the email settings out of a settings bag (stored values over
    /// declared defaults) — [`crate::store::all_config`]'s output, or a test's
    /// own.
    ///
    /// `None` when no host is configured: an installation that has not set one
    /// up has no transport, and that is a different answer from a transport
    /// whose settings are wrong. The caller that gets `None` says "configure
    /// Settings → Email"; the caller that gets an error says what is wrong with
    /// what is there.
    pub fn from_config(config: &Attrs) -> Result<Option<EmailSettings>> {
        let text = |key: &str| match config.get(key) {
            Some(Json::String(s)) => s.trim().to_owned(),
            _ => String::new(),
        };
        let auth = match text(SMTP_AUTH_METHOD).as_str() {
            "" | AUTH_PASSWORD => SmtpAuth::Password,
            method @ (AUTH_OAUTH2 | AUTH_MICROSOFT_GRAPH) => {
                let client = OAuthClient {
                    authorization_url: text(SMTP_OAUTH_AUTHORIZATION_URL),
                    token_url: text(SMTP_OAUTH_TOKEN_URL),
                    client_id: text(SMTP_OAUTH_CLIENT_ID),
                    client_secret: match config.get(SMTP_OAUTH_CLIENT_SECRET) {
                        Some(Json::String(s)) => s.clone().into(),
                        _ => sc_error::Secret::default(),
                    },
                    scopes: text(SMTP_OAUTH_SCOPES),
                };
                if method == AUTH_OAUTH2 {
                    SmtpAuth::OAuth2(client)
                } else {
                    SmtpAuth::MicrosoftGraph(client)
                }
            }
            other => {
                return Err(Error::invalid(format!(
                    "unknown `{SMTP_AUTH_METHOD}` `{other}`; expected {AUTH_PASSWORD}, \
                     {AUTH_OAUTH2} or {AUTH_MICROSOFT_GRAPH}"
                )));
            }
        };
        let host = text(SMTP_HOST);
        // Microsoft Graph is not SMTP: it needs no host, and the method alone
        // says this installation sends mail.
        let graph = matches!(auth, SmtpAuth::MicrosoftGraph(_));
        if host.is_empty() && !graph {
            return Ok(None);
        }
        let port = match config.get(SMTP_PORT) {
            Some(Json::Number(n)) => match n.as_i64().and_then(|p| u16::try_from(p).ok()) {
                Some(port) if port > 0 => port,
                // Refused rather than quietly swapped for 587: connecting
                // somewhere the admin did not ask for is worse than not
                // connecting, and this is the same rule `https_port` follows.
                _ => {
                    return Err(Error::invalid(format!(
                        "`{SMTP_PORT}` should be a TCP port (1–65535), got {n}"
                    )));
                }
            },
            _ => u16::try_from(DEFAULT_SMTP_PORT).unwrap_or(587),
        };
        let security = match config.get(SMTP_SECURITY) {
            Some(Json::String(s)) if !s.trim().is_empty() => SmtpSecurity::parse(s.trim())?,
            _ => SmtpSecurity::StartTls,
        };
        let accept_any_certificate = match text(SMTP_CERTIFICATE_CHECK).as_str() {
            "" | CERTIFICATE_VERIFY => false,
            CERTIFICATE_ACCEPT_ANY => true,
            other => {
                return Err(Error::invalid(format!(
                    "unknown `{SMTP_CERTIFICATE_CHECK}` `{other}`; expected \
                     {CERTIFICATE_VERIFY} or {CERTIFICATE_ACCEPT_ANY}"
                )));
            }
        };
        let certificate_name = Some(text(SMTP_CERTIFICATE_NAME)).filter(|name| !name.is_empty());
        let raw_from = text(EMAIL_FROM);
        if raw_from.is_empty() {
            let why = if graph {
                format!("`{SMTP_AUTH_METHOD}` is `{AUTH_MICROSOFT_GRAPH}`")
            } else {
                format!("`{SMTP_HOST}` is set")
            };
            return Err(Error::invalid(format!(
                "{why}, so `{EMAIL_FROM}` is required: a message has to say who it is from, and \
                 most relays refuse one that does not"
            )));
        }
        let settings = EmailSettings {
            host,
            port,
            security,
            username: text(SMTP_USERNAME),
            // Not trimmed: leading and trailing space is legal in a password,
            // and silently removing it is a login failure nobody can explain.
            password: match config.get(SMTP_PASSWORD) {
                Some(Json::String(s)) => s.clone().into(),
                _ => sc_error::Secret::default(),
            },
            from: parse_mailbox(&raw_from)
                .map_err(|e| Error::invalid(format!("`{EMAIL_FROM}` is not a mailbox: {e}")))?,
            certificate_name,
            accept_any_certificate,
            auth,
        };
        settings.check()?;
        Ok(Some(settings))
    }

    /// Read the email settings out of `_fd_config`.
    pub async fn load(catalog: &Catalog) -> Result<Option<EmailSettings>> {
        EmailSettings::from_config(&crate::store::all_config(catalog).await?)
    }

    /// What has to be true of these settings together.
    ///
    /// Run on save, so the combination that cannot work is refused at the
    /// keyboard rather than discovered by the first message that fails to send.
    pub fn check(&self) -> Result<()> {
        if let Some(client) = self.auth.oauth_client() {
            return self.check_oauth(client);
        }
        if self.authenticates() && self.password.is_empty() {
            return Err(Error::invalid(format!(
                "`{SMTP_USERNAME}` is set, so `{SMTP_PASSWORD}` is required: a server that asks \
                 for authentication will refuse an empty password"
            )));
        }
        if !self.authenticates() && !self.password.is_empty() {
            return Err(Error::invalid(format!(
                "`{SMTP_PASSWORD}` is set, so `{SMTP_USERNAME}` is required: there is nobody for \
                 the password to authenticate"
            )));
        }
        if self.security == SmtpSecurity::None && self.authenticates() {
            return Err(Error::invalid(format!(
                "`{SMTP_SECURITY}` is `{SECURITY_NONE}` and `{SMTP_USERNAME}` is set, which \
                 would send `{SMTP_PASSWORD}` over the network in the clear. Use \
                 `{SECURITY_STARTTLS}` or `{SECURITY_TLS}`, or drop the credentials if the \
                 relay does not need them"
            )));
        }
        self.check_certificate_name()
    }

    /// The rules of the two OAuth methods: the provider's settings, and for
    /// SMTP the mailbox to sign in as over an encrypted connection.
    fn check_oauth(&self, client: &OAuthClient) -> Result<()> {
        let method = self.auth.as_str();
        for (key, value) in [
            (SMTP_OAUTH_AUTHORIZATION_URL, &client.authorization_url),
            (SMTP_OAUTH_TOKEN_URL, &client.token_url),
        ] {
            if value.is_empty() {
                return Err(Error::invalid(format!(
                    "`{SMTP_AUTH_METHOD}` is `{method}`, so `{key}` is required"
                )));
            }
            if !(value.starts_with("https://") || is_loopback_http(value)) {
                return Err(Error::invalid(format!(
                    "`{key}` should be an https:// address, got `{value}`"
                )));
            }
        }
        if client.client_id.is_empty() {
            return Err(Error::invalid(format!(
                "`{SMTP_AUTH_METHOD}` is `{method}`, so `{SMTP_OAUTH_CLIENT_ID}` is required: \
                 the id of the application registered with the provider"
            )));
        }
        if let SmtpAuth::OAuth2(_) = self.auth {
            if self.username.is_empty() {
                return Err(Error::invalid(format!(
                    "`{SMTP_AUTH_METHOD}` is `{AUTH_OAUTH2}`, so `{SMTP_USERNAME}` is required: \
                     the mailbox the access token signs in as"
                )));
            }
            if self.security == SmtpSecurity::None {
                return Err(Error::invalid(format!(
                    "`{SMTP_SECURITY}` is `{SECURITY_NONE}`, which would send the access token \
                     over the network in the clear. Use `{SECURITY_STARTTLS}` or \
                     `{SECURITY_TLS}`"
                )));
            }
            return self.check_certificate_name();
        }
        Ok(())
    }

    /// The certificate name, when there is one, is a DNS name.
    fn check_certificate_name(&self) -> Result<()> {
        if let Some(name) = &self.certificate_name
            && (name.parse::<std::net::IpAddr>().is_ok()
                || !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-.*".contains(c)))
        {
            return Err(Error::invalid(format!(
                "`{SMTP_CERTIFICATE_NAME}` `{name}` is not a host name: it is the DNS name the \
                 server's certificate is issued for, e.g. mail.example.com"
            )));
        }
        Ok(())
    }
}

/// `http://` to this machine: a provider under test.
fn is_loopback_http(url: &str) -> bool {
    ["http://127.0.0.1", "http://localhost", "http://[::1]"]
        .iter()
        .any(|p| {
            url.strip_prefix(p)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with([':', '/']))
        })
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    reason = "test code: casts over test data whose range the test chose"
)]
mod tests {
    use super::*;
    use serde_json::json;

    fn attrs(pairs: &[(&str, Json)]) -> Attrs {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect()
    }

    /// The host is the switch: without one there is no transport, and that is
    /// `None` rather than an error about everything else being empty.
    #[test]
    fn no_host_is_no_transport() {
        assert!(EmailSettings::from_config(&Attrs::new()).unwrap().is_none());
        assert!(
            EmailSettings::from_config(&attrs(&[(SMTP_HOST, json!("   "))]))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn the_stored_values_are_what_the_sender_acts_on() {
        let settings = EmailSettings::from_config(&attrs(&[
            (SMTP_HOST, json!(" smtp.example.com ")),
            (SMTP_PORT, json!(465)),
            (SMTP_SECURITY, json!(SECURITY_TLS)),
            (SMTP_USERNAME, json!("postmaster@example.com")),
            (SMTP_PASSWORD, json!(" hunter2 ")),
            (EMAIL_FROM, json!("Saltcorn <saltcorn@example.com>")),
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(settings.host, "smtp.example.com");
        assert_eq!(settings.port, 465);
        assert_eq!(settings.security, SmtpSecurity::Tls);
        assert!(settings.authenticates());
        // A password keeps its spaces: they are legal, and removing them is a
        // login failure with no visible cause.
        assert_eq!(settings.password.expose(), " hunter2 ");
        assert_eq!(settings.from.name.as_deref(), Some("Saltcorn"));
        assert_eq!(settings.from.address, "saltcorn@example.com");
    }

    #[test]
    fn the_defaults_are_submission_over_starttls() {
        let settings = EmailSettings::from_config(&attrs(&[
            (SMTP_HOST, json!("smtp.example.com")),
            (EMAIL_FROM, json!("saltcorn@example.com")),
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(settings.port, DEFAULT_SMTP_PORT as u16);
        assert_eq!(settings.security, SmtpSecurity::StartTls);
        assert!(!settings.authenticates());
        assert_eq!(
            settings.from,
            Mailbox {
                name: None,
                address: "saltcorn@example.com".to_owned()
            }
        );
    }

    /// The three cross-field rules, each refused by the name of the setting that
    /// is wrong — which is what makes the message actionable in the form.
    #[test]
    fn the_cross_field_rules_are_refused_by_name() {
        let with = |extra: &[(&str, Json)]| {
            let mut pairs = vec![
                (SMTP_HOST, json!("smtp.example.com")),
                (EMAIL_FROM, json!("saltcorn@example.com")),
            ];
            pairs.extend_from_slice(extra);
            EmailSettings::from_config(&attrs(&pairs))
        };

        let err = with(&[(SMTP_USERNAME, json!("ada"))])
            .unwrap_err()
            .to_string();
        assert!(err.contains(SMTP_PASSWORD), "{err}");

        let err = with(&[(SMTP_PASSWORD, json!("hunter2"))])
            .unwrap_err()
            .to_string();
        assert!(err.contains(SMTP_USERNAME), "{err}");

        let err = with(&[
            (SMTP_SECURITY, json!(SECURITY_NONE)),
            (SMTP_USERNAME, json!("ada")),
            (SMTP_PASSWORD, json!("hunter2")),
        ])
        .unwrap_err()
        .to_string();
        assert!(err.contains("clear"), "{err}");

        // …and `none` with no credentials is fine: an unauthenticated relay on a
        // trusted network is the case that mode exists for.
        assert!(with(&[(SMTP_SECURITY, json!(SECURITY_NONE))]).is_ok());
    }

    /// The two certificate settings: an IP host checked against a name, and a
    /// server whose certificate is not checked at all. Unset, the certificate is
    /// checked against the host.
    #[test]
    fn the_certificate_settings_are_read_and_checked() {
        let with = |extra: &[(&str, Json)]| {
            let mut pairs = vec![
                (SMTP_HOST, json!("188.65.204.58")),
                (EMAIL_FROM, json!("saltcorn@example.com")),
            ];
            pairs.extend_from_slice(extra);
            EmailSettings::from_config(&attrs(&pairs))
        };
        let plain = with(&[]).unwrap().unwrap();
        assert_eq!(plain.certificate_name, None);
        assert!(!plain.accept_any_certificate);

        let named = with(&[
            (SMTP_CERTIFICATE_NAME, json!(" mail.example.com ")),
            (SMTP_CERTIFICATE_CHECK, json!(CERTIFICATE_VERIFY)),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(named.certificate_name.as_deref(), Some("mail.example.com"));
        assert!(!named.accept_any_certificate);

        let any = with(&[(SMTP_CERTIFICATE_CHECK, json!(CERTIFICATE_ACCEPT_ANY))])
            .unwrap()
            .unwrap();
        assert!(any.accept_any_certificate);

        let err = with(&[(SMTP_CERTIFICATE_CHECK, json!("lenient"))])
            .unwrap_err()
            .to_string();
        assert!(err.contains(SMTP_CERTIFICATE_CHECK), "{err}");
        // The name is a DNS name: an IP there is the mistake the setting exists
        // to fix, and a URL is a paste of the wrong thing.
        for bad in ["188.65.204.58", "https://mail.example.com", "mail example"] {
            let err = with(&[(SMTP_CERTIFICATE_NAME, json!(bad))])
                .unwrap_err()
                .to_string();
            assert!(err.contains(SMTP_CERTIFICATE_NAME), "{bad}: {err}");
        }
    }

    #[test]
    fn a_host_without_a_sender_is_refused() {
        let err = EmailSettings::from_config(&attrs(&[(SMTP_HOST, json!("smtp.example.com"))]))
            .unwrap_err()
            .to_string();
        assert!(err.contains(EMAIL_FROM), "{err}");
    }

    #[test]
    fn a_sender_that_is_not_a_mailbox_is_refused() {
        for bad in [
            "not-an-address",
            "Ada <ada@example.com",
            "Ada <>",
            "@example.com",
            "ada@",
            "ada @example.com",
            "ada@.example.com",
        ] {
            let err = EmailSettings::from_config(&attrs(&[
                (SMTP_HOST, json!("smtp.example.com")),
                (EMAIL_FROM, json!(bad)),
            ]))
            .unwrap_err()
            .to_string();
            assert!(err.contains(EMAIL_FROM), "`{bad}` should be refused: {err}");
        }
    }

    #[test]
    fn a_port_that_is_not_a_port_is_an_error_not_a_default() {
        let err = EmailSettings::from_config(&attrs(&[
            (SMTP_HOST, json!("smtp.example.com")),
            (SMTP_PORT, json!(70000)),
        ]))
        .unwrap_err()
        .to_string();
        assert!(err.contains(SMTP_PORT), "{err}");
    }

    #[test]
    fn a_mailbox_renders_the_header_it_was_written_as() {
        assert_eq!(
            parse_mailbox("ada@example.com").unwrap().to_header(),
            "ada@example.com"
        );
        assert_eq!(
            parse_mailbox("Ada Lovelace <ada@example.com>")
                .unwrap()
                .to_header(),
            "Ada Lovelace <ada@example.com>"
        );
        // A name holding a comma has to come back quoted, or a header carrying
        // it parses as two mailboxes.
        assert_eq!(
            parse_mailbox("\"Lovelace, Ada\" <ada@example.com>")
                .unwrap()
                .to_header(),
            "\"Lovelace, Ada\" <ada@example.com>"
        );
    }

    fn oauth(method: &str, extra: &[(&str, Json)]) -> Result<Option<EmailSettings>> {
        let mut pairs = vec![
            (SMTP_AUTH_METHOD, json!(method)),
            (EMAIL_FROM, json!("ada@example.com")),
            (
                SMTP_OAUTH_AUTHORIZATION_URL,
                json!("https://login.microsoftonline.com/t/oauth2/v2.0/authorize"),
            ),
            (
                SMTP_OAUTH_TOKEN_URL,
                json!("https://login.microsoftonline.com/t/oauth2/v2.0/token"),
            ),
            (SMTP_OAUTH_CLIENT_ID, json!("cid")),
            (SMTP_OAUTH_CLIENT_SECRET, json!("csecret")),
            (SMTP_OAUTH_SCOPES, json!("offline_access Mail.Send")),
        ];
        pairs.extend_from_slice(extra);
        EmailSettings::from_config(&attrs(&pairs))
    }

    /// An installation from before `smtp_auth_method` sends with a password,
    /// exactly as it did.
    #[test]
    fn no_auth_method_is_a_password() {
        let settings = EmailSettings::from_config(&attrs(&[
            (SMTP_HOST, json!("smtp.example.com")),
            (EMAIL_FROM, json!("saltcorn@example.com")),
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(settings.auth, SmtpAuth::Password);
        let err = EmailSettings::from_config(&attrs(&[
            (SMTP_HOST, json!("smtp.example.com")),
            (EMAIL_FROM, json!("saltcorn@example.com")),
            (SMTP_AUTH_METHOD, json!("graph")),
        ]))
        .unwrap_err()
        .to_string();
        assert!(err.contains(SMTP_AUTH_METHOD), "{err}");
    }

    /// Microsoft Graph is chosen by the setting, and is a transport with no
    /// SMTP host; nothing about the host decides it.
    #[test]
    fn microsoft_graph_is_a_transport_without_a_host() {
        let settings = oauth(AUTH_MICROSOFT_GRAPH, &[]).unwrap().unwrap();
        let SmtpAuth::MicrosoftGraph(client) = &settings.auth else {
            panic!("{settings:?}");
        };
        assert_eq!(client.client_id, "cid");
        assert_eq!(client.client_secret.expose(), "csecret");
        assert!(!settings.authenticates(), "no password is sent");
        // A Microsoft SMTP host with the password method stays SMTP.
        let smtp = EmailSettings::from_config(&attrs(&[
            (SMTP_HOST, json!("smtp.office365.com")),
            (EMAIL_FROM, json!("ada@example.com")),
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(smtp.auth, SmtpAuth::Password);
        // Without a host, the password method is still "no transport".
        assert!(
            EmailSettings::from_config(&attrs(&[(EMAIL_FROM, json!("ada@example.com"))]))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn the_oauth_methods_need_their_provider_settings() {
        for key in [
            SMTP_OAUTH_AUTHORIZATION_URL,
            SMTP_OAUTH_TOKEN_URL,
            SMTP_OAUTH_CLIENT_ID,
        ] {
            let err = oauth(AUTH_MICROSOFT_GRAPH, &[(key, json!(""))])
                .unwrap_err()
                .to_string();
            assert!(err.contains(key), "{key}: {err}");
        }
        let err = oauth(
            AUTH_MICROSOFT_GRAPH,
            &[(
                SMTP_OAUTH_TOKEN_URL,
                json!("http://login.example.com/token"),
            )],
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("https://"), "{err}");

        // SMTP with OAuth: a host, the mailbox to sign in as, and TLS.
        let smtp = [
            (SMTP_HOST, json!("smtp.office365.com")),
            (SMTP_USERNAME, json!("ada@example.com")),
        ];
        let settings = oauth(AUTH_OAUTH2, &smtp).unwrap().unwrap();
        assert!(matches!(settings.auth, SmtpAuth::OAuth2(_)));
        let err = oauth(AUTH_OAUTH2, &smtp[..1]).unwrap_err().to_string();
        assert!(err.contains(SMTP_USERNAME), "{err}");
        let err = oauth(
            AUTH_OAUTH2,
            &[
                smtp[0].clone(),
                smtp[1].clone(),
                (SMTP_SECURITY, json!("none")),
            ],
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("clear"), "{err}");
        // A password left over from the password method is not an error.
        assert!(
            oauth(
                AUTH_OAUTH2,
                &[
                    smtp[0].clone(),
                    smtp[1].clone(),
                    (SMTP_PASSWORD, json!("old"))
                ]
            )
            .is_ok()
        );
    }

    #[test]
    fn a_token_response_becomes_the_stored_tokens() {
        let first = OAuthTokens::from_response(
            &json!({ "access_token": "a1", "refresh_token": "r1", "expires_in": 3600 }),
            "cid",
            None,
        )
        .unwrap();
        assert!(first.good_for(chrono::Duration::minutes(5)));
        assert!(first.authorized_at.is_some());
        assert_eq!(
            OAuthTokens::from_json(&first.to_json()),
            Some(first.clone())
        );
        // A renewal without a new refresh token keeps the old one, and the
        // time of the consent.
        let renewed = OAuthTokens::from_response(
            &json!({ "access_token": "a2", "expires_in": "60" }),
            "cid",
            Some(&first),
        )
        .unwrap();
        assert_eq!(renewed.access_token.expose(), "a2");
        assert_eq!(renewed.refresh_token, first.refresh_token);
        assert_eq!(renewed.authorized_at, first.authorized_at);
        assert!(!renewed.good_for(chrono::Duration::minutes(5)));
        assert!(OAuthTokens::from_response(&json!({ "error": "x" }), "cid", None).is_err());
        assert_eq!(OAuthTokens::from_json(&json!("sentinel")), None);
    }

    #[test]
    fn the_password_is_declared_a_secret() {
        let password = email_section()
            .fields
            .into_iter()
            .find(|def| def.key() == SMTP_PASSWORD)
            .unwrap();
        assert!(
            password.field.secret,
            "the SMTP password must never be returned"
        );
        let secret = email_section()
            .fields
            .into_iter()
            .find(|def| def.key() == SMTP_OAUTH_CLIENT_SECRET)
            .unwrap();
        assert!(secret.field.secret);
        assert!(oauth_tokens_def().field.secret);
    }
}
