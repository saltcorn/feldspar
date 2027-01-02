//! **Modules**: Saltcorn v1 JavaScript plugins, installed with npm and run on a
//! Deno worker in this process (design §15; TODO "Modules", "Modules
//! in-process").
//!
//! A module is an npm package exporting v1's plugin object — `{ actions,
//! configuration_workflow, viewtemplates, … }` — and this milestone reads two of
//! those keys: `actions`, which become [`Action`](sc_action::Action)s in the
//! registry the built-ins live in, and `configuration_workflow`, whose first
//! form is the module's own settings.
//!
//! ## Where a module runs
//!
//! A v1 plugin is a CommonJS Node package **whose dependencies are the point**:
//! `@saltcorn/mqtt` is a wrapper over `async-mqtt` (a TCP/TLS socket),
//! `@saltcorn/proxmox` a wrapper over `proxmox-api` (HTTPS). `sc-expr`'s
//! `CodeRuntime` is a bare V8 with four ops and no module loader — no `require`,
//! no `net`, no `fs` — so a module cannot run there.
//!
//! It runs on an implementation of Node instead: [`deno`], a `deno_runtime`
//! worker thread **in this process**, on the same V8 the code pool already
//! links, entered by an ordinary V8 function call. [`host`] is the façade the
//! rest of the server names — `load`, `run`, `unload`, and the manifest.
//!
//! It used to be a `node` child process behind a newline-JSON pipe, and the
//! change was made for what it makes possible rather than what it saves: `node`
//! is no longer a runtime requirement of a Saltcorn server (npm still installs
//! modules, so it is still a requirement of *installing* one), and a module's
//! worker can be handed a permission set, which `node` had no way to offer.
//!
//! ## The pieces
//!
//! - [`module`] — what a module is: the row, and where its package came from.
//! - [`bundled`] — the modules this server ships with, and installs from itself.
//! - [`store`] — `_fd_modules`, the row's schema and its lifecycle.
//! - [`paths`] — where packages are installed.
//! - [`install`] — npm, and what it turned out to have installed.
//! - [`bounds`] — the four bounds a module call is under, and the pool's size.
//! - [`permissions`] — what a module's worker may reach, and what it may not.
//! - [`unsafe_modules`] — modules that declare they can run any program, and
//!   `FELDSPAR_ALLOW_UNSAFE_MODULES`, the operator's switch that allows them.
//! - [`host`] — the module host as the rest of the server sees it.
//! - [`deno`] — the in-process worker pool (feature `deno-host`).
//! - [`spec`] — v1's `configFields` translated into this system's `FormField`.
//! - [`action`] — a module's action as an `Action`.
//! - [`agent_skills`] — a module's agent skills (v1's `exchange.agent_skills`),
//!   which the server makes agent traits.
//! - [`functions`] — a module's functions, as `sc-expr`'s fifth host surface.
//! - [`table_providers`] — a module's table providers, as `sc-catalog`'s seam.
//! - [`tables`] — the tables a module declares, created through the schema
//!   editor when it loads (TODO-imap M4).
//! - [`services`] — what a module runs in the background, over its own tables,
//!   and the supervisor that restarts it (TODO-imap M5).
//! - [`frameworks`] — a module's application frameworks, as `sc-app`'s seam.
//! - [`modules`] — the loaded set: every stored module, its actions, its issues.
//! - [`view_runtime`] — Saltcorn UI's view runtime, the built-in
//!   `@feldspar/saltcorn-ui`, as `sc-viewpattern`'s render seam.
//!
//! ## What is *not* here
//!
//! Every other entity type a v1 plugin can export. They are counted and reported
//! ([`ModuleManifest::unsupported`](host::ModuleManifest::unsupported)) so an
//! admin knows what they are not getting, and loading them is a later milestone.

/// This crate's own tables' access to the primary database
/// (TODO-code-quality Q3.5): the one `Unchecked::system` its internal stores
/// make, listed in docs/SECURITY_REVIEW_2026-10.md's system-authority
/// inventory. Crate-private, so nothing outside the crate borrows it.
pub(crate) const INTERNAL_TABLES: sc_catalog::Unchecked<'static> =
    sc_catalog::Unchecked::system("sc-module: the module store");

pub mod action;
pub mod agent_skills;
pub mod bounds;
pub mod bundled;
pub mod consent;
pub mod credits;
pub mod csp;
#[cfg(feature = "deno-host")]
pub mod deno;
pub mod files;
pub mod frameworks;
pub mod functions;
pub mod host;
pub mod install;
pub mod lifecycle;
pub mod model_providers;
pub mod module;
pub mod modules;
pub mod page_scripts;
pub mod paths;
pub mod permission_request;
pub mod permissions;
pub mod reads;
pub mod roles;
pub mod routes;
pub mod schema;
pub mod server_asks;
pub mod services;
pub mod spec;
pub mod store;
pub mod stream_providers;
pub mod table_providers;
pub mod tables;
pub mod unsafe_modules;
pub mod view_runtime;
pub mod webhooks;

pub use action::ModuleAction;
pub use agent_skills::{
    ModuleAgentSkill, SkillCaller, SkillDescription, SkillTool, module_agent_skills,
};
pub use bounds::{
    DEFAULT_CALL_TIMEOUT, DEFAULT_MODULE_JS_SLICE, DEFAULT_MODULE_MAX_HEAP, DEFAULT_MODULE_WORKERS,
};
pub use bundled::{BUNDLED_IN_CHECKOUT, BundledModule, BundledModules};
pub use credits::ModuleCredits;
pub use csp::{CspSuggestion, SUGGESTIBLE_DIRECTIVES};
#[cfg(feature = "deno-host")]
pub use deno::{DenoModuleHost, PoolBounds};
pub use frameworks::ModuleFrameworks;
pub use functions::ModuleFunctions;
pub use host::{
    ActionManifest, AdminScreenManifest, AgentSkillManifest, AppSettingManifest, Ask, AskSurface,
    Asks, CallHosts, CheckStepManifest, FrameworkManifest, FunctionArg, FunctionManifest,
    ModelProviderManifest, ModuleHost, ModuleManifest, RouteManifest, ServiceManifest,
    TableProviderManifest, UnsupportedEntity, WebhookManifest, prime_v8,
};
pub use install::{
    InstalledPackage, Installer, MIN_NPM_VERSION, have_node, have_npm, npm_too_old, npm_version,
};
pub use lifecycle::{MODULE_HOOK, application_deleted, application_deleted_modules};
pub use model_providers::ModuleModelProviders;
pub use module::{
    MODULE_LANGUAGES, MODULE_SOURCES, Module, ModuleId, ModuleLanguage, ModuleSource,
};
pub use modules::{LoadedModule, ModuleIssue, ModuleSet, redacted_configuration, unsupported_json};
pub use page_scripts::{
    InstanceSetup, PAGE_SCRIPT_MAX_BYTES, PAGE_SCRIPT_NEEDS, PAGE_SCRIPTS_PREFIX, PageScript,
    is_page_script_key, read_page_scripts, setup_warnings,
};
pub use paths::default_modules_root;
pub use permissions::{
    ANY_HOST, AgentGrant, AppsGrant, MAX_SCHEMA_PREFIX, ModulePermissions, PERM_AGENTS, PERM_APPS,
    PERM_ENV, PERM_NET, PERM_READ, PERM_ROLES, PERM_SCHEMA, PERM_WRITE, SchemaGrant,
    check_schema_prefix,
};
pub use roles::ModuleRoles;
pub use routes::{
    MatchedRoute, ROUTES_PREFIX, RouteRequest, allowed_methods, match_route, route_module,
    route_path, run_route,
};
pub use schema::{MODULE_SCHEMA_EDIT, ModuleSchema};
pub use server_asks::ServerAsks;
pub use services::{
    Backoff, SERVICE_EVENTS, SERVICE_LEASE_TTL, ServiceState, ServiceStatus, ServiceSupervisor,
    service_lease,
};
pub use spec::config_fields_to_form_fields;
pub use store::{
    COL_LANGUAGE, COL_PERMISSIONS, MODULES_TABLE, bootstrap_modules, delete_module, list_modules,
    load_module, load_module_by_name, require_module, save_module,
};
pub use stream_providers::ModuleStreamProviders;
pub use table_providers::ModuleTableProviders;
pub use tables::{FieldDecl, MODULE_TABLE_KEY, SyncReport, TableDecl};
pub use unsafe_modules::{
    ALLOW_UNSAFE_MODULES, ModuleShell, declared_unsafe, unsafe_modules_allowed,
};
pub use view_runtime::{BUILTIN_VIEW_RUNTIME, ModuleViewRuntime};
pub use webhooks::{
    CookieAnswer, HOOKS_PREFIX, VisitorAnswer, WEBHOOK_MAX_BODY, WebhookApp, WebhookRequest,
    WebhookResponse, check_webhook_cookies, hook_path, hook_segment, run_visitors_check,
    run_visitors_event, run_webhook, webhook_module,
};
