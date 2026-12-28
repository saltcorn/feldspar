//! Configuration values: `_fd_config`, and what may be in it (layer 5).
//!
//! Saltcorn's settings are **rows**, not a file: an admin edits them in the
//! admin UI, and every node against the same database sees the same answer. The
//! design's table catalogue (§9) describes `_fd_config` as "per-key value-type
//! restriction; values stored as JSON", and that is exactly this crate's shape:
//!
//! - [`defs`] declares every key as a [`FormField`](sc_types::FormField) — the
//!   same vocabulary a file store's backend or an LLM provider declares its
//!   settings in (§6.2) — so a key has a type, a label, a default, an optional
//!   set of allowed values and a `secret` flag, and the admin UI renders the
//!   settings screen without knowing what any particular setting means.
//! - [`store`] is the table: writing checks the value against its declaration,
//!   so `smtp_port = "yes"` is refused where the admin can fix it rather than
//!   at the next restart.
//! - [`ssl`] is the first section of settings — how this server obtains the
//!   certificates it serves HTTPS with (§13.5) — and [`acme`] is where the ACME
//!   account and the issued certificates are cached, in the database so a
//!   renewal survives a restart and a second node does not order its own.
//! - [`email`] is the second section: the SMTP transport every message this
//!   installation sends goes out through (§18.2).
//! - [`localisation`] is the fourth: which languages this installation serves
//!   (§16.1). Two keys, and a server that has never opened the section runs
//!   exactly as it did before there was one.
//! - [`account_emails`] is not a section either: the wording of the mails
//!   sent about a user's account, edited under Settings → Email.
//! - [`branding`] is not a section either: the admin UI's own name and icon,
//!   edited at the top of Settings → System.
//! - [`maps`] is not a section: the base map the Analytics UI draws its map
//!   layers over, and with it the hosts its Content-Security-Policy lets a map
//!   load from (analytics A5.6). The Analytics UI's own Settings page edits it.
//! - [`authentication`] follows Development: whether a sign-in is shared
//!   between applications, how long a session lasts, and the external
//!   identity providers (OAuth 2.0) people may sign in with.
//! - [`visitors`] follows Localisation: where the server learns a visitor's
//!   country and region (TODO-web-analytics WA1.9).
//! - [`development`] is the third: what this server prints while it runs — the
//!   SQL echo and the log verbosity, both of which are switches on the
//!   process-wide atomics in `sc-log` rather than values anybody reads from
//!   here on a hot path.
//!
//! The TLS *machinery* is a layer up, in `sc-server`, which is where the
//! listener and the rustls stack are. This crate says what was configured; it
//! does not serve anything.

/// This crate's own tables' access to the primary database
/// (TODO-code-quality Q3.5): the one `Unchecked::system` its internal stores
/// make, listed in docs/SECURITY_REVIEW_2026-10.md's system-authority
/// inventory. Crate-private, so nothing outside the crate borrows it.
pub(crate) const INTERNAL_TABLES: sc_catalog::Unchecked<'static> =
    sc_catalog::Unchecked::system("sc-config: configuration and ACME state");

pub mod account_emails;
pub mod acme;
pub mod authentication;
pub mod branding;
pub mod defs;
pub mod development;
pub mod email;
pub mod localisation;
pub mod maps;
pub mod security_events;
pub mod ssl;
pub mod store;
pub mod switches;
pub mod visitors;

pub use account_emails::{
    ACCOUNT_EMAILS, AccountEmail, AccountEmailKind, AccountEmails, MessageTemplate, Placeholders,
    RenderedMessage, ResolvedTemplate, StoredTemplate, TemplateSource, Validity, account_email,
    account_emails, delete_account_email, save_account_email, set_account_email_sender,
};
pub use acme::{ACME_CACHE_TABLE, AcmeCache, bootstrap_acme_cache};
pub use authentication::{
    DEFAULT_SESSION_TTL_HOURS, FIRST_USER_TOKEN, FIRST_USER_TOKEN_ENV, IMPERSONATION_LINKS,
    INVITE_LINK_TTL_DAYS, MAX_SESSION_TTL_HOURS, OAUTH_PRESETS, OAUTH_PROVIDERS, OAuthPreset,
    OAuthProvider, PERSISTENT_SESSION_COOKIE, PasswordLinkLifetimes, RESET_LINK_TTL_MINUTES,
    SECOND_FACTOR_FOR_IDENTITY_PROVIDERS, SECOND_FACTOR_ISSUER, SESSION_TTL_HOURS,
    SHARED_SESSION_COOKIE, SHARED_VISITOR_COOKIE, authentication_section, first_user_tokens,
    first_user_tokens_with, impersonation_links, oauth_preset, oauth_provider,
    oauth_provider_records, oauth_provider_spec, oauth_providers, password_link_lifetimes,
    password_link_lifetimes_from, persistent_session_cookie_from, save_oauth_provider_records,
    second_factor_issuer, session_policy, session_policy_from, session_ttl_hours,
    session_ttl_hours_from, shared_session_cookie, shared_session_cookie_from,
    shared_visitor_cookie, shared_visitor_cookie_from,
};
pub use branding::{
    ADMIN_BRAND_ICON, ADMIN_BRAND_NAME, BrandIcon, Branding, MAX_BRAND_ICON_BYTES,
    MAX_BRAND_NAME_CHARS, brand_icon, brand_icon_from, branding, clear_brand_icon, set_brand_icon,
    set_brand_name, sniff_image,
};
pub use defs::{
    ADMIN_NOTICES, BACKUP_INCLUDE, BACKUP_SCHEDULE_STATUS, BACKUP_SCHEDULES, ConfigDef,
    ConfigSection, DEFAULT_LLM_PROVIDER, ONBOARDING_DONE, RLS_BOUNDARY_REPORTED, STARTUP_HISTORY,
    STARTUP_HISTORY_DAYS, config_sections, config_spec, definition, hidden_sections, internal_defs,
    known_keys, portable_sections,
};
pub use development::{
    ACCESS_RECORDS_ENABLED, ACCESS_RECORDS_RETENTION_DAYS, ADMIN_SUBDOMAIN, CLAUDE_CODE_PATH,
    DEFAULT_ACCESS_RECORDS_RETENTION_DAYS, DEFAULT_LLM_USAGE_RETENTION_DAYS, DevelopmentSettings,
    IDE_TERMINAL_ENABLED, LLM_USAGE_RETENTION_DAYS, LOG_SQL, LOG_SQL_LIFETIME_SECS, LOG_SQL_SINCE,
    LOG_SQL_VALUES, LOG_VERBOSITY, MCP_ENABLED, MCP_LOOPBACK_ONLY, McpSettings, ROOT_SUBDOMAIN,
    access_records_on, access_records_retention_days, admin_subdomain, admin_subdomain_from,
    apply_development_settings, check_admin_subdomain, check_claude_code_path, claude_code_path,
    claude_code_path_from, development_section, development_settings, development_settings_from,
    ide_terminal_enabled, ide_terminal_enabled_from, install_scripts_on_save,
    install_scripts_on_save_from, mcp_settings, mcp_settings_from, unix_now,
};
pub use email::{
    AUTH_MICROSOFT_GRAPH, AUTH_OAUTH2, AUTH_PASSWORD, CERTIFICATE_ACCEPT_ANY, CERTIFICATE_VERIFY,
    DEFAULT_SMTP_PORT, EMAIL_FROM, EmailSettings, Mailbox, OAuthClient, OAuthTokens, SECURITY_NONE,
    SECURITY_STARTTLS, SECURITY_TLS, SMTP_AUTH_METHOD, SMTP_CERTIFICATE_CHECK,
    SMTP_CERTIFICATE_NAME, SMTP_HOST, SMTP_OAUTH_AUTHORIZATION_URL, SMTP_OAUTH_CLIENT_ID,
    SMTP_OAUTH_CLIENT_SECRET, SMTP_OAUTH_SCOPES, SMTP_OAUTH_TOKEN_URL, SMTP_OAUTH_TOKENS,
    SMTP_PASSWORD, SMTP_PORT, SMTP_SECURITY, SMTP_USERNAME, SmtpAuth, SmtpSecurity, email_section,
    oauth_tokens, parse_mailbox, store_oauth_tokens,
};
pub use localisation::{
    DEFAULT_LOCALE, ENABLED_LOCALES, apply_localisation_settings, localisation_section,
    localisation_settings, localisation_settings_from,
};
pub use maps::{
    DEFAULT_MAP_STYLE, DEFAULT_MAP_STYLE_DARK, MAP_HOSTS, MAP_STYLE, MAP_STYLE_DARK, MAPS_SECTION,
    MapSettings, allow_map_host, hosts_with, map_defs, map_settings, map_settings_from, origin_of,
    save_map_settings,
};
pub use ssl::{
    ACME_CONTACT_EMAIL, ACME_DIRECTORY_URL, HOST_KEYS, LETSENCRYPT_PRODUCTION, LETSENCRYPT_STAGING,
    MODE_CUSTOM, MODE_LETSENCRYPT, MODE_OFF, MODE_PROXY, REDIRECT_HTTP_TO_HTTPS, SSL_CERTIFICATE,
    SSL_EXTRA_DOMAINS, SSL_MODE, SSL_PRIVATE_KEY, SSL_SECTION, SslMode, SslSettings,
    host_serving_keys, parse_domains, proxy_pinned, ssl_keys, ssl_settings, ssl_settings_from,
};
pub use store::{
    CONFIG_TABLE, all_config, bootstrap_config, config_value, delete_config, host_config_keys,
    set_config, set_config_many, set_host_config, stored_config, stored_configs, stray_config_keys,
};
pub use switches::{
    APP_SWITCHES, AppSwitch, AppSwitches, Refusal, Switch, SwitchKind, app_switches,
    normalise_route, set_app_switch,
};
pub use visitors::{
    LocationSource, VISITOR_COUNTRY_HEADER, VISITOR_GEOIP_FILE, VISITOR_LOCATION,
    VISITOR_REGION_HEADER, VISITORS_SECTION, location_source, location_source_from,
    visitors_section,
};

/// Ensure every table this crate owns exists: the configuration values and the
/// ACME cache.
///
/// Idempotent, and called once at startup — the same contract every other
/// bootstrap has.
pub async fn bootstrap(catalog: &sc_catalog::Catalog) -> sc_error::Result<()> {
    bootstrap_config(catalog).await?;
    bootstrap_acme_cache(catalog).await?;
    Ok(())
}
