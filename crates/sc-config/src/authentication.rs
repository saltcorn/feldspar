//! The Authentication settings: how a sign-in is shared, how long it lasts,
//! and the external identity providers (OAuth 2.0) people may sign in with.
//!
//! Three of these are ordinary keys on the settings form — whether the session
//! cookie is scoped to the base domain, how long a session lasts, and whether
//! its cookie outlives the browser — and all three apply to every sign-in, a password's or a provider's, because every session
//! starts in the one place the router starts them.
//!
//! The providers are **not** fields of the form: they are a list of records,
//! each with its own client secret, edited one at a time on the Authentication
//! tab. So they are stored under one internal key ([`OAUTH_PROVIDERS`], the
//! arrangement the automated backups have) and declared field by field in
//! [`oauth_provider_spec`], which is what the tab renders and what a save is
//! checked against. The secret is redacted wherever a provider is serialised
//! and merged back on save, as an LLM provider's key is.

use sc_catalog::Catalog;
use sc_error::{Error, Result};
use sc_types::Role;
use sc_types::{Attrs, BasicType, FormField};
use serde_json::Value as Json;

use crate::account_emails::Validity;
use crate::defs::{ConfigDef, ConfigSection};

/// Whether the session cookie is scoped to the base domain, so that one sign-in
/// is good for the admin UI and every application under it.
pub const SHARED_SESSION_COOKIE: &str = "shared_session_cookie";
/// Whether the anonymous **visitor id** is kept in a cookie scoped to the base
/// domain (`sc_visitor_shared`), so a visitor is one visitor on every
/// application under it (TODO-web-analytics WA1.8). Off by default: the id is
/// each application's own (`sc_visitor`).
pub const SHARED_VISITOR_COOKIE: &str = "shared_visitor_cookie";
/// How long a session lasts from sign-in, in hours.
pub const SESSION_TTL_HOURS: &str = "session_ttl_hours";
/// Whether a browser's session cookie outlives the browser: a `Max-Age` of the
/// session's lifetime, so closing the browser does not sign anybody out. On
/// unless stored as `false` (TODO A1.1).
pub const PERSISTENT_SESSION_COOKIE: &str = "persistent_session_cookie";
/// Retired: whether a sign-in with an external identity provider was asked for
/// a second factor. It is now always asked for when the account has one on or
/// its role requires one, as a password sign-in is (security review 2026-11,
/// #10), so a stored value is no longer read and the setting is not shown.
pub const SECOND_FACTOR_FOR_IDENTITY_PROVIDERS: &str = "second_factor_for_identity_providers";
/// The name an authenticator app lists this installation's accounts under.
/// Blank: the base domain, or the host the setup was on.
pub const SECOND_FACTOR_ISSUER: &str = "second_factor_issuer";
/// Whether administrators may make links that sign a browser in to an
/// application as another user. Off unless stored as `true`.
pub const IMPERSONATION_LINKS: &str = "impersonation_links";
/// How long an **invitation link** works (one that sets a first password), in
/// days: what `{{valid_for}}` says in the Invitation email. A token keeps the
/// expiry it was issued with, so a change applies to links sent afterwards.
pub const INVITE_LINK_TTL_DAYS: &str = "invite_link_ttl_days";
/// How long a **password-reset link** works, in minutes: what `{{valid_for}}`
/// says in the Password reset email. Applies to links sent afterwards.
pub const RESET_LINK_TTL_MINUTES: &str = "reset_link_ttl_minutes";
/// The external identity providers: a list of provider records (see
/// [`oauth_provider_spec`]). Internal: the Authentication tab edits it a
/// provider at a time, not as a form field.
pub const OAUTH_PROVIDERS: &str = "oauth_providers";

/// The token that creating the **first user** needs, when one is set: what a
/// hosting control panel stores with `feldspar set-cfg` before the instance
/// first starts, and puts in the link it gives the instance's owner
/// (`/?first_user_token=…`). Unset, whoever reaches a fresh installation first
/// creates its admin.
///
/// Internal and secret: nobody types it into the settings form, and nothing
/// prints it back. It only matters while there are no users, so it is not
/// consumed. Clear all keeps it, so the installation it empties is still
/// claimable only through the same link.
///
/// [`FIRST_USER_TOKEN_ENV`] sets a token too, and is the better place for one.
pub const FIRST_USER_TOKEN: &str = "first_user_token";

/// The environment variable that sets a first-user token outside the
/// database. Unlike [`FIRST_USER_TOKEN`] it survives Clear all and is never
/// in a backup. When both are set and differ, either one is accepted.
pub const FIRST_USER_TOKEN_ENV: &str = "FELDSPAR_FIRST_USER_TOKEN";

/// A session's lifetime when nothing is stored: one day.
pub const DEFAULT_SESSION_TTL_HOURS: i64 = 24;
/// The longest session the setting allows: a year. Past that a session is a
/// password nobody chose.
pub const MAX_SESSION_TTL_HOURS: i64 = 24 * 365;

/// An invitation link's lifetime when nothing is stored: a week.
pub const DEFAULT_INVITE_LINK_TTL_DAYS: i64 = 7;
/// The longest invitation link the setting allows: a year.
pub const MAX_INVITE_LINK_TTL_DAYS: i64 = 365;
/// A reset link's lifetime when nothing is stored: an hour.
pub const DEFAULT_RESET_LINK_TTL_MINUTES: i64 = 60;
/// The shortest reset link the setting allows: a message can take a few
/// minutes to arrive.
pub const MIN_RESET_LINK_TTL_MINUTES: i64 = 5;
/// The longest reset link the setting allows: a week. A reset link is a
/// password for whoever reads the mailbox, so it should not linger.
pub const MAX_RESET_LINK_TTL_MINUTES: i64 = 7 * 24 * 60;

/// The authentication settings, as one section of the settings screen.
pub fn authentication_section() -> ConfigSection {
    ConfigSection {
        name: "authentication",
        label: "Authentication",
        description: "How long a sign-in lasts, whether it is shared between applications, and \
                      the external identity providers people can sign in with",
        // This instance's own: never in the installation's structure (§3.4).
        portable: false,
        fields: vec![
            // Live: the next cookie the server sets is scoped by it. Saving a
            // change ends every session, the admin's own included, because a
            // cookie already handed out keeps the scope it was given.
            ConfigDef::help(
                FormField::new(SHARED_SESSION_COOKIE, BasicType::Bool)
                    .label("Share sign-in between applications")
                    .default_value(false),
                "Includes the admin UI and identity-provider sign-ins. Changing this signs \
                 everyone out.",
            ),
            // Live, and unlike the session cookie nobody is signed out: a
            // visitor id is not a credential, and a host-only id a request
            // still carries is adopted into the shared cookie (WA1.8).
            ConfigDef::help(
                FormField::new(SHARED_VISITOR_COOKIE, BasicType::Bool)
                    .label("Share visitor ids between applications")
                    .default_value(false),
                "A visitor is one visitor on every application under the base domain: A/B tests \
                 and visit counts follow them from one to another.",
            ),
            // Live too: the next session started gets it. A session already
            // started keeps the expiry it was given.
            ConfigDef::help(
                FormField::new(SESSION_TTL_HOURS, BasicType::Int)
                    .label("Session lifetime (hours)")
                    .default_value(DEFAULT_SESSION_TTL_HOURS),
                "How long a sign-in lasts. Applies to new sessions.",
            ),
            // Live as well: read at every sign-in. A cookie already in a
            // browser keeps what it was given, so nobody is signed out by it.
            ConfigDef::help(
                FormField::new(PERSISTENT_SESSION_COOKIE, BasicType::Bool)
                    .label("Keep people signed in when the browser closes")
                    .default_value(true),
                "Keep sign-ins across browser restarts. Unticking \"Remember me\" still ends a \
                 sign-in with the browser.",
            ),
            // Live: read each time a link is sent. A link already sent keeps
            // the expiry it was issued with.
            ConfigDef::help(
                FormField::new(INVITE_LINK_TTL_DAYS, BasicType::Int)
                    .label("Invitation link lifetime (days)")
                    .default_value(DEFAULT_INVITE_LINK_TTL_DAYS),
                "How long a link to set a first password works: valid_for in the Invitation email. \
                 Applies to links sent afterwards.",
            ),
            ConfigDef::help(
                FormField::new(RESET_LINK_TTL_MINUTES, BasicType::Int)
                    .label("Password reset link lifetime (minutes)")
                    .default_value(DEFAULT_RESET_LINK_TTL_MINUTES),
                "How long a link to choose a new password works: valid_for in the Password reset \
                 email. Applies to links sent afterwards.",
            ),
            ConfigDef::help(
                FormField::new(SECOND_FACTOR_ISSUER, BasicType::Text)
                    .label("Name in authenticator apps")
                    .default_value(""),
                "Defaults to this server's domain.",
            ),
            // Live: read when a link is made and again when it is used.
            ConfigDef::help(
                FormField::new(IMPERSONATION_LINKS, BasicType::Bool)
                    .label("Allow impersonation links")
                    .default_value(false),
                "Let administrators create a link, on the Users screen, that signs in to an \
                 application as another user. A link works once, within 5 minutes.",
            ),
        ],
    }
}

/// Read whether the session cookie is shared between applications out of a
/// settings bag (stored values over the declared default, which is off).
///
/// Anything but `true` reads as off: a junk value must not hand a credential to
/// every application.
pub fn shared_session_cookie_from(config: &Attrs) -> bool {
    matches!(config.get(SHARED_SESSION_COOKIE), Some(Json::Bool(true)))
}

/// Read whether the visitor cookie is shared between applications out of a
/// settings bag: anything but `true` reads as off.
pub fn shared_visitor_cookie_from(config: &Attrs) -> bool {
    matches!(config.get(SHARED_VISITOR_COOKIE), Some(Json::Bool(true)))
}

/// Read whether the visitor cookie is shared out of `_fd_config`.
pub async fn shared_visitor_cookie(catalog: &Catalog) -> Result<bool> {
    Ok(shared_visitor_cookie_from(
        &crate::store::all_config(catalog).await?,
    ))
}

/// Read whether the session cookie is shared out of `_fd_config`.
pub async fn shared_session_cookie(catalog: &Catalog) -> Result<bool> {
    Ok(shared_session_cookie_from(
        &crate::store::all_config(catalog).await?,
    ))
}

/// Read whether a browser's session cookie outlives the browser out of a
/// settings bag: on unless stored as `false`, the declared default.
pub fn persistent_session_cookie_from(config: &Attrs) -> bool {
    !matches!(
        config.get(PERSISTENT_SESSION_COOKIE),
        Some(Json::Bool(false))
    )
}

/// What a sign-in started now is given, read from a settings bag: the
/// session's lifetime in hours and whether its cookie outlives the browser.
pub fn session_policy_from(config: &Attrs) -> Result<(i64, bool)> {
    Ok((
        session_ttl_hours_from(config)?,
        persistent_session_cookie_from(config),
    ))
}

/// [`session_policy_from`] `_fd_config`, read once.
pub async fn session_policy(catalog: &Catalog) -> Result<(i64, bool)> {
    session_policy_from(&crate::store::all_config(catalog).await?)
}

/// Read the session lifetime, in hours, out of a settings bag.
///
/// Refused outside `1..=`[`MAX_SESSION_TTL_HOURS`] rather than clamped, so the
/// admin who typed `0` is told on the screen they typed it into.
pub fn session_ttl_hours_from(config: &Attrs) -> Result<i64> {
    let hours = match config.get(SESSION_TTL_HOURS) {
        None | Some(Json::Null) => return Ok(DEFAULT_SESSION_TTL_HOURS),
        Some(value) => value.as_i64().ok_or_else(|| {
            Error::invalid(format!("`{SESSION_TTL_HOURS}` should be a number of hours"))
        })?,
    };
    if !(1..=MAX_SESSION_TTL_HOURS).contains(&hours) {
        return Err(Error::invalid(format!(
            "`{SESSION_TTL_HOURS}` must be from 1 to {MAX_SESSION_TTL_HOURS} hours, got {hours}"
        )));
    }
    Ok(hours)
}

/// Read the session lifetime, in hours, out of `_fd_config`.
pub async fn session_ttl_hours(catalog: &Catalog) -> Result<i64> {
    session_ttl_hours_from(&crate::store::all_config(catalog).await?)
}

/// How long the links in the account emails work: the token's lifetime and the
/// `{{valid_for}}` its message states, which are the same value by
/// construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PasswordLinkLifetimes {
    /// An invitation link (a first password): [`Validity::Days`].
    pub invite: Validity,
    /// A password-reset link: [`Validity::Minutes`].
    pub reset: Validity,
}

impl Default for PasswordLinkLifetimes {
    fn default() -> Self {
        PasswordLinkLifetimes {
            invite: Validity::Days(DEFAULT_INVITE_LINK_TTL_DAYS),
            reset: Validity::Minutes(DEFAULT_RESET_LINK_TTL_MINUTES),
        }
    }
}

/// Read the link lifetimes out of a settings bag (stored values over the
/// declared defaults).
///
/// Refused outside their ranges rather than clamped, so the admin who typed `0`
/// is told on the screen they typed it into.
pub fn password_link_lifetimes_from(config: &Attrs) -> Result<PasswordLinkLifetimes> {
    Ok(PasswordLinkLifetimes {
        invite: Validity::Days(bounded_int(
            config,
            INVITE_LINK_TTL_DAYS,
            DEFAULT_INVITE_LINK_TTL_DAYS,
            1..=MAX_INVITE_LINK_TTL_DAYS,
            "days",
        )?),
        reset: Validity::Minutes(bounded_int(
            config,
            RESET_LINK_TTL_MINUTES,
            DEFAULT_RESET_LINK_TTL_MINUTES,
            MIN_RESET_LINK_TTL_MINUTES..=MAX_RESET_LINK_TTL_MINUTES,
            "minutes",
        )?),
    })
}

/// The link lifetimes an account email is sent with, out of `_fd_config`.
///
/// Never fails: a password reset goes out whatever happened to the settings,
/// as it does whatever happened to the templates
/// ([`account_email`](crate::account_email)). Settings that cannot be read are
/// logged, and the defaults used.
pub async fn password_link_lifetimes(catalog: &Catalog) -> PasswordLinkLifetimes {
    let read = match crate::store::all_config(catalog).await {
        Ok(config) => password_link_lifetimes_from(&config),
        Err(e) => Err(e),
    };
    read.unwrap_or_else(|e| {
        sc_log::log_warn!(
            "the link lifetimes could not be read, so the defaults are used: {}",
            sc_error::format_chain(&e)
        );
        PasswordLinkLifetimes::default()
    })
}

/// `key` out of `config` as a whole number in `range`, or `default` when unset.
fn bounded_int(
    config: &Attrs,
    key: &str,
    default: i64,
    range: std::ops::RangeInclusive<i64>,
    unit: &str,
) -> Result<i64> {
    let n = match config.get(key) {
        None | Some(Json::Null) => return Ok(default),
        Some(value) => value
            .as_i64()
            .ok_or_else(|| Error::invalid(format!("`{key}` should be a number of {unit}")))?,
    };
    if !range.contains(&n) {
        return Err(Error::invalid(format!(
            "`{key}` must be from {} to {} {unit}, got {n}",
            range.start(),
            range.end()
        )));
    }
    Ok(n)
}

/// Whether impersonation links are on. Anything but a stored `true` is off.
pub async fn impersonation_links(catalog: &Catalog) -> Result<bool> {
    Ok(matches!(
        crate::store::all_config(catalog)
            .await?
            .get(IMPERSONATION_LINKS),
        Some(Json::Bool(true))
    ))
}

/// The issuer an authenticator app lists accounts under, when one is set.
pub async fn second_factor_issuer(catalog: &Catalog) -> Result<Option<String>> {
    Ok(
        match crate::store::all_config(catalog)
            .await?
            .get(SECOND_FACTOR_ISSUER)
        {
            Some(Json::String(issuer)) if !issuer.trim().is_empty() => {
                Some(issuer.trim().to_owned())
            }
            _ => None,
        },
    )
}

/// The tokens that may create the first user: [`FIRST_USER_TOKEN_ENV`]'s and
/// the stored [`FIRST_USER_TOKEN`]'s, either of which is accepted. Empty
/// means none is needed.
pub async fn first_user_tokens(catalog: &Catalog) -> Result<Vec<String>> {
    first_user_tokens_with(catalog, std::env::var(FIRST_USER_TOKEN_ENV).ok()).await
}

/// [`first_user_tokens`] with the environment's token given as `env`. Blank
/// counts as none, for both, so `set-cfg first_user_token ""` cannot leave a
/// token nobody can type. A database without the configuration table holds
/// no token: `serve` always creates it, but the create-first-user route also
/// serves catalogs assembled without it.
pub async fn first_user_tokens_with(catalog: &Catalog, env: Option<String>) -> Result<Vec<String>> {
    let stored = if catalog.get(crate::store::CONFIG_TABLE)?.is_none() {
        None
    } else {
        match crate::store::stored_config(catalog, FIRST_USER_TOKEN).await? {
            Some(Json::String(token)) => Some(token),
            _ => None,
        }
    };
    let mut tokens = Vec::new();
    for token in [env, stored].into_iter().flatten() {
        let token = token.trim();
        if !token.is_empty() && !tokens.iter().any(|t| t == token) {
            tokens.push(token.to_owned());
        }
    }
    Ok(tokens)
}

// --- external identity providers --------------------------------------------

/// A provider's identifier: the slug in its sign-in URL.
pub const PROVIDER_NAME: &str = "name";
/// The text on its sign-in button.
pub const PROVIDER_LABEL: &str = "label";
/// Which well-known provider it is, or `custom`: a preset supplies the three
/// URLs and the scopes.
pub const PROVIDER_PRESET: &str = "preset";
/// The OAuth client id.
pub const PROVIDER_CLIENT_ID: &str = "client_id";
/// The OAuth client secret. Secret: redacted wherever a provider is serialised.
pub const PROVIDER_CLIENT_SECRET: &str = "client_secret";
/// Where the browser is sent to sign in (custom providers).
pub const PROVIDER_AUTHORIZATION_URL: &str = "authorization_url";
/// Where the code is exchanged for an access token (custom providers).
pub const PROVIDER_TOKEN_URL: &str = "token_url";
/// Where the access token reads the signed-in person's email (custom
/// providers).
pub const PROVIDER_USERINFO_URL: &str = "userinfo_url";
/// The scopes asked for, space-separated (custom providers).
pub const PROVIDER_SCOPES: &str = "scopes";
/// Whether the provider is offered at all.
pub const PROVIDER_ENABLED: &str = "enabled";
/// Whether administrators may sign in to the admin UI with it.
pub const PROVIDER_ADMIN_LOGIN: &str = "admin_login";
/// Whether applications offer it.
pub const PROVIDER_APP_LOGIN: &str = "app_login";
/// Whether a sign-in to an application by an address with no account creates
/// one.
pub const PROVIDER_CREATE_USERS: &str = "create_users";
/// The role an account created that way gets.
pub const PROVIDER_NEW_USER_ROLE: &str = "new_user_role";
/// Whether an address the provider answers without saying it verified it
/// (no `email_verified`) is taken as verified. Off, such a sign-in is refused:
/// an account is found by its address, so an address the signer-in chose
/// themselves would sign them in as whoever has it.
pub const PROVIDER_TRUST_EMAILS: &str = "trust_emails";
/// The Microsoft preset's directory (tenant): `common` (any work, school or
/// personal account), `organizations`, `consumers`, or one directory's id or
/// domain.
pub const PROVIDER_TENANT: &str = "tenant";
/// Which of the provider's claims are written onto which fields of the users
/// table at every sign-in: one `claim=field` per line (`given_name=first_name`).
/// The fields are ones the admin added; a system column is refused.
pub const PROVIDER_CLAIM_FIELDS: &str = "claim_fields";
/// The claim the provider lists the person's groups in (`groups`).
pub const PROVIDER_GROUPS_CLAIM: &str = "groups_claim";
/// Which group gives which role, one `group=role` per line (`apps-plus=30`).
/// Never the administrator's role: whoever runs the provider's groups would
/// then make administrators here.
pub const PROVIDER_GROUP_ROLES: &str = "group_roles";
/// The claim [`PROVIDER_GROUPS_CLAIM`] defaults to: Keycloak's group mapper's.
pub const DEFAULT_GROUPS_CLAIM: &str = "groups";

/// The custom preset: every URL is the admin's to give.
pub const PRESET_CUSTOM: &str = "custom";
/// GitHub, whose user endpoint may not show the address: the verified primary
/// one is read from `/user/emails` instead.
pub const PRESET_GITHUB: &str = "github";
/// Microsoft, whose endpoints name a directory ([`PROVIDER_TENANT`]) and
/// whose userinfo never says whether the address is verified: any directory's
/// administrator sets its users' addresses.
pub const PRESET_MICROSOFT: &str = "microsoft";
/// The Microsoft directories anybody can make an account in, so whose
/// addresses are never trusted.
const MICROSOFT_OPEN_TENANTS: &[&str] = &["common", "organizations", "consumers"];

/// A well-known provider's endpoints, so an admin gives only a client id and
/// secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OAuthPreset {
    /// The [`PROVIDER_PRESET`] value.
    pub name: &'static str,
    /// The provider's own name, the default button label.
    pub label: &'static str,
    pub authorization_url: &'static str,
    pub token_url: &'static str,
    pub userinfo_url: &'static str,
    pub scopes: &'static str,
}

/// The presets, in the order the form offers them (after `custom`).
pub const OAUTH_PRESETS: &[OAuthPreset] = &[
    OAuthPreset {
        name: "google",
        label: "Google",
        authorization_url: "https://accounts.google.com/o/oauth2/v2/auth",
        token_url: "https://oauth2.googleapis.com/token",
        userinfo_url: "https://openidconnect.googleapis.com/v1/userinfo",
        scopes: "openid email profile",
    },
    OAuthPreset {
        name: PRESET_MICROSOFT,
        label: "Microsoft",
        authorization_url: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
        token_url: "https://login.microsoftonline.com/common/oauth2/v2.0/token",
        userinfo_url: "https://graph.microsoft.com/oidc/userinfo",
        scopes: "openid email profile",
    },
    OAuthPreset {
        name: PRESET_GITHUB,
        label: "GitHub",
        authorization_url: "https://github.com/login/oauth/authorize",
        token_url: "https://github.com/login/oauth/access_token",
        userinfo_url: "https://api.github.com/user",
        scopes: "read:user user:email",
    },
    OAuthPreset {
        name: "gitlab",
        label: "GitLab",
        authorization_url: "https://gitlab.com/oauth/authorize",
        token_url: "https://gitlab.com/oauth/token",
        userinfo_url: "https://gitlab.com/oauth/userinfo",
        scopes: "openid email profile",
    },
];

/// The preset called `name`, if there is one (`custom` is not).
pub fn oauth_preset(name: &str) -> Option<&'static OAuthPreset> {
    OAUTH_PRESETS.iter().find(|p| p.name == name)
}

/// A provider's settings, as the Authentication tab's form renders them and a
/// save is checked against.
pub fn oauth_provider_spec() -> Vec<FormField> {
    let custom = || vec![Json::from(PRESET_CUSTOM)];
    let presets = std::iter::once(PRESET_CUSTOM)
        .chain(OAUTH_PRESETS.iter().map(|p| p.name))
        .collect::<Vec<_>>();
    vec![
        FormField::new(PROVIDER_PRESET, BasicType::Text)
            .label("Provider")
            .options(presets)
            .default_value(PRESET_CUSTOM)
            .sublabel(
                "A well-known provider fills in its own addresses; custom is any OAuth 2.0 or \
                 OpenID Connect provider.",
            ),
        FormField::new(PROVIDER_NAME, BasicType::Text)
            .label("Name")
            .required()
            .pattern(
                "[a-z0-9][a-z0-9_-]*",
                Some("lower-case letters, digits, - and _".to_owned()),
            )
            .sublabel("The provider's identifier in its sign-in address."),
        FormField::new(PROVIDER_LABEL, BasicType::Text)
            .label("Button label")
            .required()
            .sublabel("Shown on the sign-in button: Sign in with …"),
        FormField::new(PROVIDER_CLIENT_ID, BasicType::Text)
            .label("Client ID")
            .required(),
        FormField::new(PROVIDER_CLIENT_SECRET, BasicType::Text)
            .label("Client secret")
            .secret(),
        FormField::new(PROVIDER_AUTHORIZATION_URL, BasicType::Text)
            .label("Authorization URL")
            .show_if(PROVIDER_PRESET, custom()),
        FormField::new(PROVIDER_TOKEN_URL, BasicType::Text)
            .label("Token URL")
            .show_if(PROVIDER_PRESET, custom()),
        FormField::new(PROVIDER_USERINFO_URL, BasicType::Text)
            .label("User info URL")
            .show_if(PROVIDER_PRESET, custom())
            .sublabel("Answers the signed-in person's email for the access token."),
        FormField::new(PROVIDER_SCOPES, BasicType::Text)
            .label("Scopes")
            .default_value("openid email profile")
            .show_if(PROVIDER_PRESET, custom()),
        FormField::new(PROVIDER_TENANT, BasicType::Text)
            .label("Directory (tenant)")
            .default_value("common")
            .pattern(
                "[A-Za-z0-9][A-Za-z0-9.-]*",
                Some("a directory id or domain".to_owned()),
            )
            .show_if(PROVIDER_PRESET, vec![Json::from(PRESET_MICROSOFT)])
            .sublabel(
                "Your directory id or domain. Sign-ins via `common` are refused, as Microsoft \
                 doesn't report verified addresses. With your own directory, tick \"Trust \
                 unverified addresses\".",
            ),
        FormField::new(PROVIDER_ENABLED, BasicType::Bool)
            .label("Enabled")
            .default_value(true),
        FormField::new(PROVIDER_ADMIN_LOGIN, BasicType::Bool)
            .label("Offer on the admin UI's sign-in")
            .default_value(true)
            .sublabel("Only administrators can sign in to the admin UI, whichever way."),
        FormField::new(PROVIDER_APP_LOGIN, BasicType::Bool)
            .label("Offer to applications")
            .default_value(true),
        FormField::new(PROVIDER_CREATE_USERS, BasicType::Bool)
            .label("Create accounts for new addresses")
            .default_value(false)
            .sublabel(
                "An application sign-in by an address with no account creates one. Off, only \
                 existing accounts can sign in.",
            ),
        FormField::new(PROVIDER_NEW_USER_ROLE, BasicType::Int)
            .label("Role of a created account")
            .default_value(i64::from(DEFAULT_NEW_USER_ROLE))
            .show_if(PROVIDER_CREATE_USERS, vec![Json::Bool(true)]),
        FormField::new(PROVIDER_TRUST_EMAILS, BasicType::Bool)
            .label("Trust unverified addresses")
            .default_value(false)
            .sublabel(
                "Accept addresses the provider hasn't verified. Sign-in matches accounts by \
                 address, administrators' included, so use only for a provider where only your \
                 organisation sets addresses.",
            ),
        FormField::new(PROVIDER_CLAIM_FIELDS, BasicType::Text)
            .label("Copy claims to user fields")
            .multiline()
            .default_value("")
            .sublabel(
                "One claim=field per line, e.g. given_name=first_name. Written at every \
                 sign-in onto fields you added to the users table.",
            ),
        FormField::new(PROVIDER_GROUPS_CLAIM, BasicType::Text)
            .label("Groups claim")
            .default_value(DEFAULT_GROUPS_CLAIM)
            .sublabel("The claim listing the person's groups."),
        FormField::new(PROVIDER_GROUP_ROLES, BasicType::Text)
            .label("Roles from groups")
            .multiline()
            .default_value("")
            .sublabel(
                "One group=role per line, e.g. apps-plus=30. Set at every sign-in: the most \
                 privileged matching group wins. A role not listed here is never lowered, and \
                 no group can give the admin role.",
            ),
    ]
}

/// Parse `key=value` lines: blank lines and `#` comments skipped, both sides
/// trimmed. `what` names the setting in an error.
fn mapping_lines(text: &str, what: &str) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match line.split_once('=') {
            Some((key, value)) if !key.trim().is_empty() && !value.trim().is_empty() => {
                out.push((key.trim().to_owned(), value.trim().to_owned()));
            }
            _ => {
                return Err(Error::invalid(format!(
                    "`{what}`: `{line}` should be written name=value"
                )));
            }
        }
    }
    Ok(out)
}

/// The role an account a provider creates gets unless the admin chose one: the
/// public role, which can do no more than an anonymous caller until an admin
/// says otherwise.
pub const DEFAULT_NEW_USER_ROLE: Role = Role::PUBLIC;

/// One provider, read and checked: the endpoints resolved from its preset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthProvider {
    pub name: String,
    pub label: String,
    pub preset: String,
    pub client_id: String,
    pub client_secret: sc_error::Secret<String>,
    pub authorization_url: String,
    pub token_url: String,
    pub userinfo_url: String,
    pub scopes: String,
    pub enabled: bool,
    pub admin_login: bool,
    pub app_login: bool,
    pub create_users: bool,
    pub new_user_role: Role,
    /// [`PROVIDER_TRUST_EMAILS`].
    pub trust_emails: bool,
    /// [`PROVIDER_CLAIM_FIELDS`]: `(claim, users field)`, in order.
    pub claim_fields: Vec<(String, String)>,
    /// [`PROVIDER_GROUPS_CLAIM`].
    pub groups_claim: String,
    /// [`PROVIDER_GROUP_ROLES`]: `(group, role)`, in order; never the admin
    /// role.
    pub group_roles: Vec<(String, Role)>,
}

impl OAuthProvider {
    /// Read and check one stored record. A preset's URLs win over anything
    /// stored beside them, which the form hides for a preset anyway.
    pub fn from_attrs(attrs: &Attrs) -> Result<OAuthProvider> {
        let spec = oauth_provider_spec();
        sc_types::validate_attrs(&spec, attrs)?;
        let text = |key: &str| -> String {
            let field = spec.iter().find(|f| f.name() == key);
            match attrs
                .get(key)
                .or_else(|| field.and_then(|f| f.default.as_ref()))
            {
                Some(Json::String(s)) => s.trim().to_owned(),
                _ => String::new(),
            }
        };
        let flag = |key: &str| -> bool {
            let field = spec.iter().find(|f| f.name() == key);
            matches!(
                attrs
                    .get(key)
                    .filter(|v| !v.is_null())
                    .or_else(|| field.and_then(|f| f.default.as_ref())),
                Some(Json::Bool(true))
            )
        };
        let preset = match text(PROVIDER_PRESET) {
            p if p.is_empty() => PRESET_CUSTOM.to_owned(),
            p => p,
        };
        let name = text(PROVIDER_NAME);
        let tenant = match text(PROVIDER_TENANT) {
            t if t.is_empty() => "common".to_owned(),
            t => t,
        };
        let trust_emails = flag(PROVIDER_TRUST_EMAILS);
        if preset == PRESET_MICROSOFT {
            let open = MICROSOFT_OPEN_TENANTS
                .iter()
                .any(|t| t.eq_ignore_ascii_case(&tenant));
            if open && trust_emails {
                return Err(Error::invalid(format!(
                    "identity provider `{name}`: addresses from the `{tenant}` Microsoft \
                     directory cannot be trusted — anybody can make a directory and give its \
                     users any address; name your own directory"
                )));
            }
        }
        let (authorization_url, token_url, userinfo_url, scopes) = match oauth_preset(&preset) {
            Some(p) if p.name == PRESET_MICROSOFT => (
                p.authorization_url
                    .replace("/common/", &format!("/{tenant}/")),
                p.token_url.replace("/common/", &format!("/{tenant}/")),
                p.userinfo_url.to_owned(),
                p.scopes.to_owned(),
            ),
            Some(p) => (
                p.authorization_url.to_owned(),
                p.token_url.to_owned(),
                p.userinfo_url.to_owned(),
                p.scopes.to_owned(),
            ),
            None if preset == PRESET_CUSTOM => (
                text(PROVIDER_AUTHORIZATION_URL),
                text(PROVIDER_TOKEN_URL),
                text(PROVIDER_USERINFO_URL),
                text(PROVIDER_SCOPES),
            ),
            None => {
                return Err(Error::invalid(format!(
                    "`{preset}` is not a provider preset"
                )));
            }
        };
        for (key, url) in [
            (PROVIDER_AUTHORIZATION_URL, &authorization_url),
            (PROVIDER_TOKEN_URL, &token_url),
            (PROVIDER_USERINFO_URL, &userinfo_url),
        ] {
            if !(url.starts_with("https://") || url.starts_with("http://")) {
                return Err(Error::invalid(format!(
                    "identity provider `{name}`: `{key}` must be an http or https address"
                )));
            }
        }
        let new_user_role = match attrs.get(PROVIDER_NEW_USER_ROLE) {
            None | Some(Json::Null) => DEFAULT_NEW_USER_ROLE,
            Some(value) => value
                .as_u64()
                .and_then(|r| Role::try_from(r).ok())
                // Never the administrator's: an account anybody with an
                // address at the provider can make must not be one.
                .filter(|r| !r.is_admin())
                .ok_or_else(|| {
                    Error::invalid(format!(
                        "identity provider `{name}`: `{PROVIDER_NEW_USER_ROLE}` must be a role \
                         from 2 to 100; an account a sign-in creates cannot be an administrator"
                    ))
                })?,
        };
        let claim_fields = mapping_lines(&text(PROVIDER_CLAIM_FIELDS), PROVIDER_CLAIM_FIELDS)?;
        let groups_claim = match text(PROVIDER_GROUPS_CLAIM) {
            c if c.is_empty() => DEFAULT_GROUPS_CLAIM.to_owned(),
            c => c,
        };
        let group_roles = mapping_lines(&text(PROVIDER_GROUP_ROLES), PROVIDER_GROUP_ROLES)?
            .into_iter()
            .map(|(group, role)| {
                role.parse::<u64>()
                    .ok()
                    .and_then(|r| Role::try_from(r).ok())
                    // Never the administrator's: the provider's groups are
                    // whoever runs its directory's to set.
                    .filter(|r| !r.is_admin())
                    .map(|r| (group.clone(), r))
                    .ok_or_else(|| {
                        Error::invalid(format!(
                            "identity provider `{name}`: group `{group}` must give a role from \
                             2 to 100, got `{role}`; a group cannot make administrators"
                        ))
                    })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(OAuthProvider {
            label: text(PROVIDER_LABEL),
            client_id: text(PROVIDER_CLIENT_ID),
            client_secret: text(PROVIDER_CLIENT_SECRET).into(),
            name,
            preset,
            authorization_url,
            token_url,
            userinfo_url,
            scopes,
            enabled: flag(PROVIDER_ENABLED),
            admin_login: flag(PROVIDER_ADMIN_LOGIN),
            app_login: flag(PROVIDER_APP_LOGIN),
            create_users: flag(PROVIDER_CREATE_USERS),
            new_user_role,
            trust_emails,
            claim_fields,
            groups_claim,
            group_roles,
        })
    }

    /// The role a sign-in by somebody now at `current`, in `groups`, leaves
    /// them at — `None` to leave it alone ([`PROVIDER_GROUP_ROLES`]).
    ///
    /// The most privileged role a group gives wins. A promotion always
    /// applies; a less privileged group, or no group (which is
    /// [`new_user_role`](OAuthProvider::new_user_role)), applies only to a
    /// role the mapping manages — one it lists, or the new-user role — so an
    /// administrator, or a role an admin gave by hand, is never lowered.
    /// `groups` is `None` when the provider sent no such claim: a mapper
    /// switched off must not demote everybody.
    pub fn role_from_groups(&self, current: Role, groups: Option<&[String]>) -> Option<Role> {
        if self.group_roles.is_empty() {
            return None;
        }
        let groups = groups?;
        let managed =
            current == self.new_user_role || self.group_roles.iter().any(|(_, r)| *r == current);
        let target = self
            .group_roles
            .iter()
            .filter(|(group, _)| groups.iter().any(|g| group_matches(group, g)))
            .map(|(_, role)| *role)
            .reduce(Role::most_privileged);
        match target {
            Some(target) if target != current && (target.outranks(current) || managed) => {
                Some(target)
            }
            // In no group: back to the new-user role, but only from a role
            // the mapping gave.
            None if managed && current != self.new_user_role => Some(self.new_user_role),
            _ => None,
        }
    }
}

/// Whether the mapping's `group` names the provider's `claimed` one. Keycloak
/// sends full paths (`/staff/apps-plus`) when asked to, so a leading `/` on
/// either side is not a difference.
fn group_matches(group: &str, claimed: &str) -> bool {
    group.trim_start_matches('/') == claimed.trim_start_matches('/')
}

/// The stored provider records, as stored (secrets included), in order.
pub async fn oauth_provider_records(catalog: &Catalog) -> Result<Vec<Attrs>> {
    let stored = crate::store::stored_config(catalog, OAUTH_PROVIDERS).await?;
    Ok(stored
        .as_ref()
        .and_then(Json::as_array)
        .map(|list| list.iter().filter_map(|v| v.as_object().cloned()).collect())
        .unwrap_or_default())
}

/// Replace the stored provider records, checking each one and that no two
/// share a name.
pub async fn save_oauth_provider_records(catalog: &Catalog, records: &[Attrs]) -> Result<()> {
    let mut names = std::collections::HashSet::new();
    for record in records {
        let provider = OAuthProvider::from_attrs(record)?;
        if !names.insert(provider.name.clone()) {
            return Err(Error::invalid(format!(
                "there is already an identity provider called `{}`",
                provider.name
            )));
        }
    }
    let list = records.iter().cloned().map(Json::Object).collect();
    crate::store::set_config(catalog, OAUTH_PROVIDERS, Json::Array(list)).await
}

/// Every stored provider that reads cleanly. One that does not is skipped: a
/// broken record must not take the sign-in page with it.
pub async fn oauth_providers(catalog: &Catalog) -> Result<Vec<OAuthProvider>> {
    Ok(oauth_provider_records(catalog)
        .await?
        .iter()
        .filter_map(|record| OAuthProvider::from_attrs(record).ok())
        .collect())
}

/// The enabled provider called `name`, if there is one.
pub async fn oauth_provider(catalog: &Catalog, name: &str) -> Result<Option<OAuthProvider>> {
    Ok(oauth_providers(catalog)
        .await?
        .into_iter()
        .find(|p| p.name == name && p.enabled))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn attrs(value: Json) -> Attrs {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn the_section_has_the_shared_cookie_and_the_lifetime() {
        let section = authentication_section();
        assert_eq!(section.name, "authentication");
        let keys: Vec<&str> = section.fields.iter().map(|def| def.key()).collect();
        assert_eq!(
            keys,
            [
                SHARED_SESSION_COOKIE,
                SHARED_VISITOR_COOKIE,
                SESSION_TTL_HOURS,
                PERSISTENT_SESSION_COOKIE,
                INVITE_LINK_TTL_DAYS,
                RESET_LINK_TTL_MINUTES,
                SECOND_FACTOR_ISSUER,
                IMPERSONATION_LINKS,
            ]
        );
    }

    #[test]
    fn the_link_lifetimes_default_to_a_week_and_an_hour_and_refuse_nonsense() {
        assert_eq!(
            password_link_lifetimes_from(&Attrs::new()).unwrap(),
            PasswordLinkLifetimes {
                invite: Validity::Days(7),
                reset: Validity::Minutes(60),
            }
        );
        assert_eq!(
            password_link_lifetimes_from(&attrs(
                json!({ INVITE_LINK_TTL_DAYS: 14, RESET_LINK_TTL_MINUTES: 30 })
            ))
            .unwrap(),
            PasswordLinkLifetimes {
                invite: Validity::Days(14),
                reset: Validity::Minutes(30),
            }
        );
        for bad in [
            json!({ INVITE_LINK_TTL_DAYS: 0 }),
            json!({ INVITE_LINK_TTL_DAYS: MAX_INVITE_LINK_TTL_DAYS + 1 }),
            json!({ INVITE_LINK_TTL_DAYS: "x" }),
            json!({ RESET_LINK_TTL_MINUTES: MIN_RESET_LINK_TTL_MINUTES - 1 }),
            json!({ RESET_LINK_TTL_MINUTES: MAX_RESET_LINK_TTL_MINUTES + 1 }),
        ] {
            assert!(
                password_link_lifetimes_from(&attrs(bad.clone())).is_err(),
                "{bad}"
            );
        }
    }

    /// On when nothing is stored, and off only for a stored `false`.
    #[test]
    fn the_session_cookie_is_persistent_unless_turned_off() {
        assert!(persistent_session_cookie_from(&Attrs::new()));
        assert!(persistent_session_cookie_from(&attrs(
            json!({ PERSISTENT_SESSION_COOKIE: true })
        )));
        assert!(!persistent_session_cookie_from(&attrs(
            json!({ PERSISTENT_SESSION_COOKIE: false })
        )));
        assert_eq!(
            session_policy_from(&attrs(
                json!({ SESSION_TTL_HOURS: 48, PERSISTENT_SESSION_COOKIE: false })
            ))
            .unwrap(),
            (48, false)
        );
    }

    /// Off unless it is stored as `true`: a value that is not a boolean must
    /// not widen where the session cookie goes.
    #[test]
    fn the_session_cookie_is_shared_only_when_ticked() {
        assert!(!shared_session_cookie_from(&Attrs::new()));
        assert!(!shared_session_cookie_from(&attrs(
            json!({ SHARED_SESSION_COOKIE: "true" })
        )));
        assert!(shared_session_cookie_from(&attrs(
            json!({ SHARED_SESSION_COOKIE: true })
        )));
    }

    #[test]
    fn the_lifetime_defaults_to_a_day_and_refuses_nonsense() {
        assert_eq!(session_ttl_hours_from(&Attrs::new()).unwrap(), 24);
        assert_eq!(
            session_ttl_hours_from(&attrs(json!({ SESSION_TTL_HOURS: 168 }))).unwrap(),
            168
        );
        for bad in [
            json!(0),
            json!(-3),
            json!(MAX_SESSION_TTL_HOURS + 1),
            json!("x"),
        ] {
            assert!(
                session_ttl_hours_from(&attrs(json!({ SESSION_TTL_HOURS: bad }))).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_preset_supplies_the_endpoints() {
        let provider = OAuthProvider::from_attrs(&attrs(json!({
            "name": "google", "label": "Google", "preset": "google",
            "client_id": "id", "client_secret": "s",
            "authorization_url": "https://evil.example/auth",
        })))
        .unwrap();
        assert_eq!(
            provider.authorization_url,
            "https://accounts.google.com/o/oauth2/v2/auth"
        );
        assert!(provider.enabled && provider.admin_login && provider.app_login);
        assert!(!provider.create_users);
        assert_eq!(provider.new_user_role, DEFAULT_NEW_USER_ROLE);
    }

    #[test]
    fn a_custom_provider_needs_its_addresses_and_cannot_make_admins() {
        let base = json!({
            "name": "corp", "label": "Corp SSO", "preset": "custom", "client_id": "id",
            "authorization_url": "https://sso.corp/auth",
            "token_url": "https://sso.corp/token",
            "userinfo_url": "https://sso.corp/me",
        });
        let provider = OAuthProvider::from_attrs(&attrs(base.clone())).unwrap();
        assert_eq!(provider.token_url, "https://sso.corp/token");
        assert_eq!(provider.scopes, "openid email profile");

        let mut no_url = base.clone();
        no_url["token_url"] = json!("");
        assert!(OAuthProvider::from_attrs(&attrs(no_url)).is_err());

        let mut admin = base.clone();
        admin["new_user_role"] = json!(1);
        assert!(OAuthProvider::from_attrs(&attrs(admin)).is_err());

        let mut bad_name = base;
        bad_name["name"] = json!("Corp SSO");
        assert!(OAuthProvider::from_attrs(&attrs(bad_name)).is_err());
    }

    #[test]
    fn addresses_are_trusted_only_when_ticked_and_never_from_an_open_microsoft_directory() {
        let google = attrs(json!({
            "name": "google", "label": "Google", "preset": "google", "client_id": "id",
        }));
        assert!(!OAuthProvider::from_attrs(&google).unwrap().trust_emails);

        let microsoft = |tenant: Option<&str>, trust: bool| {
            let mut a = attrs(json!({
                "name": "ms", "label": "Microsoft", "preset": "microsoft", "client_id": "id",
                "trust_emails": trust,
            }));
            if let Some(t) = tenant {
                a.insert(PROVIDER_TENANT.to_owned(), json!(t));
            }
            OAuthProvider::from_attrs(&a)
        };
        let common = microsoft(None, false).unwrap();
        assert!(!common.trust_emails);
        assert_eq!(
            common.token_url,
            "https://login.microsoftonline.com/common/oauth2/v2.0/token"
        );
        for open in [
            None,
            Some("common"),
            Some("Organizations"),
            Some("consumers"),
        ] {
            assert!(microsoft(open, true).is_err(), "{open:?}");
        }
        let own = microsoft(Some("corp.onmicrosoft.com"), true).unwrap();
        assert!(own.trust_emails);
        assert_eq!(
            own.authorization_url,
            "https://login.microsoftonline.com/corp.onmicrosoft.com/oauth2/v2.0/authorize"
        );
        assert!(microsoft(Some("evil/path"), false).is_err());
    }

    fn mapped(group_roles: &str) -> OAuthProvider {
        OAuthProvider::from_attrs(&attrs(json!({
            "name": "corp", "label": "Corp", "preset": "custom", "client_id": "id",
            "authorization_url": "https://sso.corp/auth",
            "token_url": "https://sso.corp/token",
            "userinfo_url": "https://sso.corp/me",
            "new_user_role": 80,
            "claim_fields": "# names\n name = full_name \n\ngiven_name=first_name\n",
            "group_roles": group_roles,
        })))
        .unwrap()
    }

    #[test]
    fn claim_and_group_mappings_are_lines_of_name_value() {
        let provider = mapped("apps-plus=30\n/staff=40");
        assert_eq!(
            provider.claim_fields,
            [
                ("name".to_owned(), "full_name".to_owned()),
                ("given_name".to_owned(), "first_name".to_owned()),
            ]
        );
        assert_eq!(provider.groups_claim, DEFAULT_GROUPS_CLAIM);
        assert_eq!(
            provider.group_roles,
            [
                ("apps-plus".to_owned(), Role::of(30)),
                ("/staff".to_owned(), Role::of(40)),
            ]
        );
        // Nothing stored: no mapping, as a provider saved before there was one.
        let plain = OAuthProvider::from_attrs(&attrs(json!({
            "name": "google", "label": "Google", "preset": "google", "client_id": "id",
        })))
        .unwrap();
        assert!(plain.claim_fields.is_empty() && plain.group_roles.is_empty());
        assert_eq!(plain.role_from_groups(Role::of(80), Some(&[])), None);
    }

    #[test]
    fn a_group_cannot_give_the_admin_role_or_nonsense() {
        let build = |group_roles: &str| {
            OAuthProvider::from_attrs(&attrs(json!({
                "name": "corp", "label": "Corp", "preset": "google", "client_id": "id",
                "group_roles": group_roles,
            })))
        };
        for bad in ["admins=1", "x=0", "x=101", "x=staff", "no-equals", "=30"] {
            assert!(build(bad).is_err(), "{bad}");
        }
        assert!(build("x=2").is_ok());
        assert!(
            OAuthProvider::from_attrs(&attrs(json!({
                "name": "corp", "label": "Corp", "preset": "google", "client_id": "id",
                "claim_fields": "name",
            })))
            .is_err()
        );
    }

    #[test]
    fn groups_set_the_role_but_never_lower_one_the_mapping_does_not_manage() {
        let provider = mapped("apps-plus=30\nstaff=40");
        let groups = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        let role = |current: u8, names: Option<&[&str]>| {
            let names = names.map(groups);
            provider.role_from_groups(Role::of(current), names.as_deref())
        };
        // The most privileged matching group wins; Keycloak's paths match.
        assert_eq!(role(80, Some(&["staff", "/apps-plus"])), Some(Role::of(30)));
        assert_eq!(role(80, Some(&["/staff"])), Some(Role::of(40)));
        assert_eq!(role(40, Some(&["staff"])), None, "already there");
        // Out of the group: back to the new-user role, from a mapped role.
        assert_eq!(role(30, Some(&["staff"])), Some(Role::of(40)));
        assert_eq!(role(30, Some(&[])), Some(Role::of(80)));
        // No claim at all (the mapper is off): nothing changes.
        assert_eq!(role(30, None), None);
        // A role the mapping does not list is never lowered, only raised.
        assert_eq!(role(10, Some(&["staff"])), None);
        assert_eq!(role(10, Some(&[])), None);
        assert_eq!(role(1, Some(&["apps-plus"])), None, "an administrator");
        assert_eq!(role(90, Some(&["staff"])), Some(Role::of(40)));
        assert_eq!(role(90, Some(&["other"])), None);
    }
}
