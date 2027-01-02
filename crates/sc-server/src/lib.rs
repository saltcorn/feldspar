//! HTTP server (axum): mounts the typed API, serves the `ui/admin` React SPA
//! bundle, sessions + strict CSP (layer 9; technical design §12, §16).
//!
//! The admin UI is a React SPA over a typed JSON API — there is **no**
//! server-rendered admin HTML. This crate provides the server half:
//!
//! - [`ServerConfig`] — bind address, static bundle directory, cookie/session
//!   settings, parsed from the CLI ([`ServerConfig::from_args`]).
//! - [`HandlerRegistry`] / [`HandlerCtx`] / [`HandlerResponse`] — the name→code
//!   map that endpoint dispatch resolves against; handlers stay free of HTTP
//!   plumbing and manage sessions declaratively via [`SessionAction`].
//! - [`build_router`] — assembles an axum [`Router`](axum::Router) that dispatches
//!   every [`sc_api::Endpoint`] through a single [`matchit`] router (runtime
//!   routes included), enforces per-endpoint auth, applies strict CSP/security
//!   headers and CSRF protection, and serves the static bundle / bootstrap doc.
//! - [`serve`] — binds the listener and runs with graceful shutdown.
//!
//! The concrete admin handlers (login, tables, rows, users) live in
//! [`admin_handlers`]; they are resolved by name against the [`sc_api`] admin
//! endpoint set at dispatch time.
//!
//! Indexing, string slicing and unchecked arithmetic are warned about here
//! (security review 2026-11, §6; TODO-type-hardening H1.7) when built with
//! `--cfg feldspar_advisory_lints` (the CI `clippy-advisory` job): this crate
//! handles request input, where each is a panic a request can cause. Advisory
//! until the existing hits are fixed, so they do not fail `-D warnings`.
#![cfg_attr(
    feldspar_advisory_lints,
    warn(
        clippy::indexing_slicing,
        clippy::string_slice,
        clippy::arithmetic_side_effects
    )
)]

/// The administrator's tasks' access to the primary database and to the raw
/// file stores (TODO-code-quality Q3.5, Q3.6): the one `Unchecked::system` the
/// admin handlers that run their own statements make (each behind an admin
/// session), listed in docs/SECURITY_REVIEW_2026-10.md's system-authority
/// inventory. Crate-private, so nothing outside the crate borrows it.
pub(crate) const ADMIN_TASKS: sc_catalog::Unchecked<'static> = sc_catalog::Unchecked::system(
    "sc-server: an administrator's task on the primary database or a raw file store (clear all, \
         table rename, the user and checklist-user lists, system info, an application's \
         translation catalogues and its chosen mockup's screens)",
);

mod account_links;
mod activity;
mod admin_host;
mod admin_session;
mod agents;
mod api_tokens;
// An application's exposed agents: chat, prompts and history (§11.7).
mod analytics;
mod analytics_app;
mod app_agents;
mod apps;
mod branding;
mod browser;
mod build_agent;
mod build_archive;
mod builder;
mod bus;
mod change_log_cleanup;
mod chat;
mod check_steps;
mod checklist_live;
mod checklists;
mod clear_all;
mod config;
mod db_errors;
mod entities;
mod experiment_counts;
mod file_response;
mod fit_progress;
mod handler;
mod handlers;
mod html_page;
mod i18n;
mod live;
mod live_turns;
mod llm_usage_cleanup;
mod marketing;
mod module_agents;
mod module_apps;
mod test_email_live;
// An application's own strings: the Translations screen's server half
// (§16.1, 4.4).
mod agent_memory;
mod logging;
mod lsp;
mod mcp;
mod mcp_proxy;
mod mcp_servers;
mod models;
mod module_routes;
mod module_traits;
mod modules;
mod notices;
mod oauth;
mod observe;
mod oidc;
// Module page scripts: served, and added to an application's HTML pages
// (TODO-web-analytics WA1.2, WA1.4).
mod page_scripts;
// A visitor's country and region (TODO-web-analytics WA1.9).
mod location;
// The visitor cookie, host-only or shared (TODO-web-analytics WA1.7, WA1.8).
mod posterior;
pub mod proxy_protocol;
mod raw_routes;
mod reload;
mod requests;
mod restore_host;
mod router;
mod second_factor;
mod security;
mod serve;
mod session;
mod streams;
mod system;
mod systemd;
mod table_rename;
mod terminal;
#[cfg(unix)]
mod terminal_tools;
mod terminal_view;
mod terminal_watch;
mod visitor;
mod visitor_host;
mod visits;
// Build targets as background jobs the admin UI polls (§13.3).
pub mod public_datasets;
pub mod target_builds;
mod tls;
pub mod translations;
mod triggers;
mod uploads;
mod webhooks;
mod ws;

pub use admin_host::{AdminHost, HANDOFF_ROUTE, HANDOFF_TTL};
pub use agents::{AgentServices, install_agents, install_agents_on};
pub use analytics_app::{ANALYTICS_FRAMEWORK_ENABLED, install_analytics_framework};
pub use apps::{
    AppMounts, MountedApp, build_and_mount, local_network_domain, mount_all, subdomain_in,
    subdomain_of,
};
pub use browser::{
    BROWSER_NAMES, ChromiumDriver, DriverConfig, check_browser_sandbox, detect_browser,
    install_pdf_renderer,
};
pub use chat::AGENT_CHAT_ROUTE;
pub use oauth::{
    BINDING_COOKIE as OAUTH_BINDING_COOKIE, CALLBACK_ROUTE as OAUTH_CALLBACK_ROUTE,
    COMPLETE_ROUTE as OAUTH_COMPLETE_ROUTE, CONSENT_ROUTE as OAUTH_CONSENT_ROUTE,
    PROVIDERS_ROUTE as OAUTH_PROVIDERS_ROUTE,
};
pub use raw_routes::{RouteAuth, raw_routes};
pub use second_factor::{
    CHALLENGE_COOKIE as SECOND_FACTOR_COOKIE, DISABLE_ROUTE as SECOND_FACTOR_DISABLE_ROUTE,
    ENABLE_ROUTE as SECOND_FACTOR_ENABLE_ROUTE, PAGE_ROUTE as SECOND_FACTOR_PAGE_ROUTE,
    RECOVERY_CODES_ROUTE as SECOND_FACTOR_RECOVERY_CODES_ROUTE,
    SETUP_ROUTE as SECOND_FACTOR_SETUP_ROUTE, STATUS_ROUTE as SECOND_FACTOR_STATUS_ROUTE,
    VERIFY_ROUTE as SECOND_FACTOR_VERIFY_ROUTE,
};

/// The server's JavaScript evaluator: the `deno_core`-backed engine ownership
/// formulas' reified path runs on (§7.3). Constructed once at boot and shared —
/// `AppMounts::with_evaluator(default_js_evaluator())` — so every provider of
/// every mount evaluates on one isolate.
///
/// The code pool it lazily builds for `run_js_code` bodies takes its defaults;
/// [`js_evaluator`] is the same thing with a [`ServerConfig`]'s knobs applied.
pub fn default_js_evaluator() -> std::sync::Arc<dyn sc_expr::JsEvaluator> {
    js_evaluator(&ServerConfig::default())
}

/// The server's JavaScript evaluator, configured: `--code-workers` isolates in
/// the code pool, each admitting `--code-max-inflight` runs at once (§10.1).
///
/// The formula isolate is unaffected by either — it is one isolate serving
/// evaluations serially and has no host to wait on. The code pool is built on
/// first use, so a server that never fires a `run_js_code` trigger pays for
/// neither knob.
pub fn js_evaluator(config: &ServerConfig) -> std::sync::Arc<dyn sc_expr::JsEvaluator> {
    // **The V8 ordering, kept once for the whole process.** A module worker
    // deserialises a startup snapshot, and V8's read-only heap belongs to
    // whichever isolate is built first — so a module loaded after a formula has
    // run would abort the process rather than fail. Registering the module
    // runtime's prime here, rather than calling it here, is what makes the order
    // hold no matter which pool wakes first: `sc_expr` runs it before building
    // an isolate of its own, and a module worker needs no prime because it *is*
    // a snapshot isolate. Every server and every test that asks for an evaluator
    // gets it, and nothing has to be sequenced by hand.
    sc_expr::set_isolate_prime(sc_module::prime_v8);
    std::sync::Arc::new(
        sc_expr::DenoEvaluator::new()
            .with_code_workers(config.code_workers)
            .with_max_inflight(config.code_max_inflight),
    )
}
/// The server's **Python** adapter: the runtime a `run_python_code` body runs
/// on, with this process's knobs applied (§15, §7).
///
/// Built at boot and registered on the dispatcher by [`install_triggers`] —
/// whether or not this binary has an interpreter linked in, and whether or not
/// this process was started with `--python off`. Registering it either way is
/// what keeps a Python trigger's stored configuration meaningful across
/// deployments: what changes between the three cases is the sentence firing it
/// answers with, and every one of those sentences names its own remedy.
///
/// Constructing one starts nothing. The interpreter is started by the first body
/// that needs it, exactly as the code isolate pool is built by the first
/// `run_js_code` — so a server that fires no Python pays for no interpreter.
/// The concrete runtime rather than an `Arc<dyn CodeAdapter>`, because the
/// diagnostics screen (§7's three states, phase 4.2) asks it questions the
/// adapter trait has no business carrying: which state this process is in, where
/// its environment is, and how many runs are resident. It coerces to the trait
/// object where a dispatcher wants one.
pub fn python_adapter(config: &ServerConfig) -> std::sync::Arc<sc_python::PythonRuntime> {
    std::sync::Arc::new(
        sc_python::PythonRuntime::with_bounds(config.python_max_inflight, config.python_max_stuck)
            .with_enabled(config.python == config::PythonMode::Auto)
            .with_env(config.python_env.clone()),
    )
}

/// The Python adapter with this process's defaults — [`python_adapter`] of a
/// [`ServerConfig::default`], for the callers that have no configuration to hand
/// (tests, and any tool that boots a dispatcher without parsing flags).
pub fn default_python_adapter() -> std::sync::Arc<sc_python::PythonRuntime> {
    python_adapter(&ServerConfig::default())
}
pub use build_agent::{
    BUILD_AGENT_CLAIM_ROUTE, BUILD_AGENT_HEARTBEAT_ROUTE, BUILD_AGENT_JOBS_ROUTE,
};
pub use build_archive::{pack_project, remove_signing_keys, unpack_project};
pub use builder::{BUILDER_BOOT_ID, BUILDER_PAGE_MODE, BUILDER_PREFIX, BUILDER_VIEW_MODES};
pub use bus::{BusListener, CATALOG_DEBOUNCE, CONFIG_BACKSTOP};
pub use checklist_live::{CHECKLIST_RUN_LIVE_ROUTE, CHECKLISTS_RUN_LIVE_ROUTE};
pub use config::{
    DEFAULT_BIND, DEFAULT_HTTPS_PORT, DEFAULT_MAX_UPLOAD_BYTES, LOOPBACK_BASE_DOMAIN, PythonMode,
    ServerConfig, implied_base_domain,
};
pub use handler::{
    Admin, AdminSession, AnalyticsCaller, BoxFuture, Caller, Gate, HandlerCtx, HandlerFn,
    HandlerRegistry, HandlerResponse, Who,
};
pub use handlers::{admin_handlers, admin_handlers_with};
pub use i18n::{LANG_COOKIE, LANG_QUERY};
pub use live::LiveServices;
pub use location::VisitorLocator;
pub use logging::log_requests;
pub use lsp::{LSP_ROUTE, MAX_LANGUAGE_SERVERS};
pub use marketing::publish_scheduled_pages;
pub use mcp::{MCP_PROTOCOL_VERSION, MCP_ROUTE, MCP_SERVER_NAME};
pub use mcp_proxy::MCP_PROXY_ROUTE;
pub use models::{
    ModelServices, StanSettings, install_model_host, install_models, install_models_with,
    stan_cache_dir,
};
pub use modules::ModuleServices;
pub use notices::{
    AdminNotice, RLS_REPORT_TITLE, add_notice, dismiss_notice, list_notices, report_rls_elevation,
    rls_elevation_report,
};
pub use observe::STREAM_OBSERVE_ROUTE;
pub use reload::{ReloadReport, reload_all, spawn_sighup_reload};
pub use requests::{AppRequests, MAX_RESPONSE_BYTES, install_app_requests};
pub use router::{
    ANALYTICS_PREFIX, BOOTSTRAP_HTML, CSRF_REQUEST_HEADER, IDE_PREFIX, URL_SCHEME_ATTRIBUTE,
    build_router, build_router_with_apps,
};
pub use security::{
    ANALYTICS_CONTENT_SECURITY_POLICY, IDE_CONTENT_SECURITY_POLICY,
    analytics_content_security_policy,
};
pub use security::{BUILDER_CONTENT_SECURITY_POLICY, builder_content_security_policy};
pub use security::{
    CONTENT_SECURITY_POLICY, GUEST_COOKIE, PREVIEW_COOKIE, SESSION_COOKIE, VISITOR_COOKIE,
};
pub use serve::{serve, serve_browser};
pub use streams::{StreamServices, TriggerBridge, install_streams, install_streams_with};
pub use system::{VERSION, build_commit, build_time, version_line};
pub use systemd::ServiceManager;
pub use terminal::{MAX_TERMINALS, TERMINAL_ROUTE};
pub use test_email_live::TEST_EMAIL_LIVE_ROUTE;
pub use tls::{
    AcmeCertificate, Certificate, CertificateStatus, PastedCertificate, TlsHandle, TlsNames,
    TlsSettings, check_certificate, https_addr, install_crypto_provider, redirect_router,
    serve_https, serve_https_proxied, tls_domains,
};
pub use translations::{LlmTranslator, parse_answer};
pub use triggers::{
    base_action_registry, fire_startup, install_triggers, install_triggers_with_adapters,
    start_scheduler, start_workflow_engine,
};
pub use uploads::{
    ABANDONED_AFTER_SECS, FILE_PATH_HEADER, FILE_URL_HEADER, TEMP_DIR as UPLOAD_TEMP_DIR,
    sweep_uploads,
};
pub use visitor::SHARED_VISITOR_COOKIE;
