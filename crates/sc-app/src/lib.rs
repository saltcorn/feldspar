//! Application model, Framework trait, routing (layer 8; design §13.2–§13.3).
//!
//! An [`Application`] is v2's unit of multi-tenancy: multiple apps share one data
//! layer, each seeing only its declared subset of tables and file stores, served
//! on its own subdomain by one primary [`Framework`] with a strict [`CspPolicy`]
//! by default. A [`Framework`] owns an app's UI; [`CodeFramework`] is the MVP
//! implementation, serving a pre-built [`AssetBundle`] of static files (a bundled
//! React/Svelte/… SPA) with an SPA fallback so client-routed deep links resolve.
//!
//! A code framework's source lives in a git repository inside one of the app's
//! file stores and has a **build step**: [`build_code_framework`] invokes the
//! bundler over that source and hands back a [`CodeFramework`] serving the built
//! bundle.
//!
//! Two code frameworks are registered (§13.3). `code` is the generic one — any
//! bundler, any layout, stated as five settings. [`react`](crate::react) is the
//! opinionated one: it asks for the file store and a project directory and
//! *derives* the rest, and (from §2.3) the server scaffolds the project itself.
//! It is not a second serving implementation — a built React app is a static
//! bundle with an SPA fallback, so it mounts as a [`CodeFramework`] under its own
//! name, and [`app_source_from_config`] resolves both to the same [`AppSource`].
//!
//! An [`Application`] is pure data; [`app_providers`]/[`app_endpoints`] are the
//! wiring that resolves it into running API providers and the single endpoint set
//! they project. [`app_client`] generates the app's typed TypeScript client from
//! that set — the same generator the admin SPA uses — and [`build_application`]
//! emits it into the app's source tree before invoking the bundler.
//!
//! Applications are **created in the admin UI, not in Rust** (§13.2), so an app
//! is defined by its `_fd_applications` row and nothing else — there is nothing
//! to introspect one from, which is why this is the one stored-metadata table
//! the MVP needs. [`bootstrap`] creates the table (idempotently, on any database
//! including one that has never seen Saltcorn) and [`save_application`] /
//! [`load_application`] / [`list_applications`] / [`delete_application`] are the
//! row ⇄ [`Application`] path. Saving is not building or mounting: an app that is
//! saved but unbuilt is a normal state.
//!
//! An application is also created with the **agent that builds it**, and which
//! agent that is belongs to its framework: [`framework_builder_agent`] is the
//! declaration, beside the framework's settings and its default CSP. Both code
//! frameworks declare a coding agent over the source tree they build from; the
//! record itself is created by the server, which is the layer that knows agents
//! exist.

/// The raw file store an application's sources are in (TODO-code-quality
/// Q3.6): the one `Unchecked::system` the build pipeline (build, scaffold,
/// targets, catalogues) makes, listed in docs/SECURITY_REVIEW_2026-10.md's
/// system-authority inventory. Crate-private, so nothing outside the crate
/// borrows it; a caller's files go through `Catalog::checked_file_store`.
pub(crate) const APP_SOURCES: sc_catalog::Unchecked<'static> = sc_catalog::Unchecked::system(
    "sc-app: an application's source store, which its build, scaffold, targets and \
     catalogues read and write (an admin-started task)",
);

/// This crate's own tables' access to the primary database
/// (TODO-code-quality Q3.5): the one `Unchecked::system` its internal stores
/// make, listed in docs/SECURITY_REVIEW_2026-10.md's system-authority
/// inventory. Crate-private, so nothing outside the crate borrows it.
pub(crate) const INTERNAL_TABLES: sc_catalog::Unchecked<'static> = sc_catalog::Unchecked::system(
    "sc-app: the application, build, host, upload-slot and translation stores",
);

mod access;
mod api;
mod application;
mod applications;
mod build;
mod build_cache;
mod build_hosts;
mod build_jobs;
mod builder_agent;
mod code_libraries;
pub mod crawlers;
// The frameworks a module declares (§13.3, §15.1): the same registry answers,
// written down as data instead of compiled.
mod declared;
mod diagnostics;
// The agents an application exposes to its client (§11.7).
mod app_tables;
mod exposed_agents;
mod exposed_triggers;
// Frameworks written in Rust above this crate (Saltcorn UI): named constructors.
mod factory;
mod framework;
// An application's own catalogue: the `CatalogStore` seam and `_fd_translations`
// (§16.1, D4).
pub mod i18n;
// The application third of the administrative tool surface (§13.6), and the one
// constructor of the whole nine-tool set.
mod location;
pub mod marketing;
pub mod mcp;
// The framework with no UI and no build: APIs, static directories and streams.
mod none;
mod preview_build;
mod react;
mod scaffold;
pub mod server_render;
mod settings_check;
mod settings_tabs;
mod skill;
mod store;
mod streams;
mod target_ops;
mod uploads;

pub use access::{Admission, admit, cap_role};
pub use api::{
    ApiProviderInfo, AppGraphql, api_provider_config_spec, app_api_tables, app_client,
    app_client_with, app_endpoints, app_endpoints_with, app_graphql, app_providers,
    app_providers_with, app_schema_sql, app_tables, app_triggers, registered_api_provider_info,
    select_api, serves_custom_queries, validate_api_config, validate_api_mounts,
    validate_static_dirs,
};
pub use app_tables::{
    TableChange, change_app_api_tables, change_app_tables, change_stored_app_tables,
    validate_api_tables,
};
pub use application::{
    API_TOKEN_MIN_ROLE_ATTRIBUTE, API_TOKENS_ATTRIBUTE, ApiConfig, AppFileUrls, AppId, Application,
    CSP_SOURCES_ATTRIBUTE, CspPolicy, FRAME_ANCESTORS, FrameworkRef, GUEST_SESSION_DAYS_ATTRIBUTE,
    GUEST_SESSIONS_ATTRIBUTE, PAGE_SCRIPTS_ATTRIBUTE, StaticDir, StoredAppFiles, StreamRef,
    TriggerRef, allow_admin_framing, follow_admin_host,
};
pub use applications::{
    APPLICATIONS_TABLE, COL_AGENTS, COL_API_TABLES, COL_APIS, COL_ATTRIBUTES, COL_CSP,
    COL_DESCRIPTION, COL_EXTRA_FRAMEWORKS, COL_FILE_STORES, COL_FRAMEWORK, COL_ID, COL_NAME,
    COL_STATIC_DIRS, COL_STREAMS, COL_SUBDOMAIN, COL_TABLES, COL_TRIGGERS, COL_UPLOADS, bootstrap,
};
pub use build::{
    APP_BUILD, AppSource, BuildReport, InstallScripts, TargetInfo, TargetReadiness, TargetReport,
    TypecheckReport, app_output_dir, app_source_from_config, app_source_in, app_store_root,
    app_target_readiness, app_target_spec, build_app, build_application,
    build_application_if_changed, build_application_quick, build_application_target,
    build_code_framework, emit_app_client, emit_client, framework_build_targets, load_app_bundle,
    prepare_remote_target, remove_app_dependencies, remove_dependencies, require_target_ready,
    requirements_readiness, run_build, run_target, target_log_path, target_log_tail,
    typecheck_application,
};
pub use build_hosts::{
    AgentReport, AnsweredTarget, BUILD_AGENT_PROTOCOL, BUILD_HOST_TOKEN_PREFIX, BUILD_HOSTS_TABLE,
    BUILD_TOKEN_ENV, BuildHost, HEARTBEAT_SECONDS, ONLINE_SECONDS, add_build_host,
    answered_targets, authenticate_build_host, bootstrap_build_hosts, check_protocol,
    delete_build_host, heartbeat_answer, list_build_hosts, record_heartbeat, update_build_host,
};
pub use build_jobs::{
    BuildJob, CANCELLED, CUT_OFF_BY_RESTART, JobOutcome, JobState, LOCAL_LEASE_SECONDS,
    LOCAL_RENEW_SECONDS, QueuedJob, cancel_build_job, claim_build_job, finish_build_job,
    held_build_job, host_for_target, latest_build_job, lock_build_queue, queue_build_job,
    recent_build_jobs, renew_leases, renew_local_build_job, start_local_build_job,
    target_spec_from_json, target_spec_json,
};
pub use builder_agent::{
    BuilderAgentSpec, BuilderTrait, EDIT_FORMAT_AUTO, HTTP_NAME_WEB, TRAIT_CFG_ALLOW_ALL,
    TRAIT_CFG_APPLICATION, TRAIT_CFG_CHECKS, TRAIT_CFG_EDIT_FORMAT, TRAIT_CFG_HTTP_MAY_SEND,
    TRAIT_CFG_HTTP_NAME, TRAIT_CFG_HTTP_PRIVATE_NETWORK, TRAIT_CFG_MAY_CHECK, TRAIT_CFG_MAY_EDIT,
    TRAIT_CFG_MAY_INSTALL_MODULES, TRAIT_CFG_MAY_RUN_SCRIPTS, TRAIT_CFG_MAY_USE_SHELL,
    TRAIT_CFG_MAY_VIEW_APP, TRAIT_CFG_PREVIEW_RELOAD, TRAIT_CFG_PREVIEW_URL, TRAIT_CFG_ROOT,
    TRAIT_CFG_STORE, TRAIT_CFG_WORKFLOW, TRAIT_CODING, TRAIT_HTTP, TRAIT_PREVIEW_PANE,
    WORKFLOW_PLANNED, builder_agent_in, builder_agent_name, framework_builder_agent,
    preview_pane_url,
};
pub use code_libraries::{
    LibraryUse, code_library_from_json, code_library_json, code_library_uses,
    describe_code_libraries, save_code_library_checked,
};
pub use declared::{
    BuildTemplate, DeclaredFile, FilePhase, FrameworkDecl, FrameworkHost, FrameworkSet,
    OperationAnswer, PathTemplate, TargetOperation, TargetRequirement, TargetRequirementKind,
    TargetSpec, TargetTemplate, clean_path, declared_framework, install_frameworks,
    installed_frameworks, requires_json, target_requires,
};
pub use diagnostics::{Diagnostic, build_diagnostics, parse_diagnostics};
pub use exposed_agents::{
    AGENTS_SEGMENT, AgentExposure, AgentRequest, AgentRoute, ToolDetail, agent_exports,
    agent_exposures_from_json, agent_exposures_json, agent_path, agent_route,
    applications_exposing_agent, check_exposed_agents, validate_agent_exposures,
};
pub use exposed_triggers::{
    TriggerChange, app_triggers_json, change_app_triggers, public_triggers,
};
pub use factory::{
    FrameworkFactory, MountContext, framework_factories, framework_factory,
    install_framework_factory,
};
pub use framework::{
    AppRequest, AppResponse, Asset, AssetBundle, BuildSpec, CFG_CLIENT, CFG_COMMAND, CFG_OUTPUT,
    CFG_SOURCE, CFG_STORE, CODE_FRAMEWORK, CodeFramework, Framework, FrameworkInfo, InstallSpec,
    RequestBody, asset_content_type, code_config_spec, config_spec_in, default_csp_in,
    framework_config_spec, framework_default_csp, framework_info_in, framework_known,
    framework_serves_ui, framework_settings_tabs, registered_framework_info, registered_frameworks,
    serves_ui_in, validate_config_in, validate_config_structure_in, validate_framework_config,
    validate_framework_config_structure,
};
pub use i18n::{
    ATTR_DEFAULT_LOCALE, ATTR_LOCALES, CatalogStore, FileCatalogStore, I18N_SEGMENT, LOCALES_DIR,
    RowCatalogStore, TRANSLATIONS_TABLE, app_catalog_store, app_default_locale, app_is_translated,
    app_locales, bootstrap_translations, delete_application_translations, i18n_catalog_path,
    i18n_catalog_path_template, i18n_locale_in_path, instance_catalog_store,
    load_instance_catalogue, merge_catalogues, merged_app_catalogue, message_is_blank,
    set_app_locales,
};
pub use location::{app_project_dir, app_source_location, store_dir};
pub use none::{NONE_FRAMEWORK, NoneFramework, none_config_spec, none_source_dir};
pub use preview_build::{PreviewBuild, build_application_preview};
pub use react::{
    CFG_PROJECT, REACT_BUILD_ARGS, REACT_BUILD_COMMAND, REACT_CLIENT_FILE, REACT_FRAMEWORK,
    REACT_OUTPUT_SUBDIR, REACT_RUNTIME_SUBDIR, check_project_name, project_description,
    project_path, react_build_spec, react_client_path, react_config_spec, react_csp,
    react_runtime_dir, valid_project_name,
};
pub use scaffold::{
    ClientUpdate, GeneratedFile, RUNTIME_DOC_FILE, ScaffoldReport, emit_app_runtime,
    has_generated_runtime, live_doc_ts, require_api_provider, require_scaffoldable,
    require_scaffoldable_in, scaffold_app, update_app_client,
};
pub use server_render::{
    ServerRendered, check_server_entry, mount_code_framework, prerender as prerender_site,
};
pub use settings_check::framework_settings_warnings;
pub use settings_tabs::{
    GROUP_ACCESS, GROUP_AGENTS, GROUP_API_TOKENS, GROUP_APIS, GROUP_CHECKLISTS, GROUP_CODING_AGENT,
    GROUP_CSP, GROUP_FILE_STORES, GROUP_FRAMEWORK, GROUP_GUEST_SESSIONS, GROUP_IDENTITY,
    GROUP_IDENTITY_PROVIDER, GROUP_LIBRARY, GROUP_PAGES, GROUP_ROW_API, GROUP_SETTINGS,
    GROUP_STATIC_DIRS, GROUP_STREAMS, GROUP_TABLES, GROUP_TARGETS, GROUP_TRANSLATIONS,
    GROUP_TRIGGERS, GROUP_UPLOADS, GROUP_VIEWS, RECORD_GROUPS, SCREEN_GROUPS, SettingsTab,
    VIEW_SCREENS, default_settings_tabs, resolve_settings_tabs, settings_tabs_problems,
};
pub use skill::{SKILL_FILE, generate_skill};
pub use store::{
    applications_using_file_store, delete_application, list_applications, load_application,
    load_application_by_subdomain, save_application,
};
pub use streams::{
    ExposedStream, app_streams, app_streams_with, catalog_stream_registry, element_value_schema,
    install_stream_registry, is_live_path, live_socket_path, stream_exports, stream_registry,
};
pub use target_ops::{OperationOutcome, run_target_operation};
pub use uploads::{
    DEFAULT_SLOT_MIN_ROLE, DEFAULT_SLOT_READ_ROLE, UPLOAD_SEGMENT, UPLOADS_TABLE, UploadRecord,
    UploadRoute, UploadSlot, bootstrap_uploads, delete_upload, fill_read_roles, insert_upload,
    load_upload, set_upload_ceiling, set_upload_progress, upload_ceiling, upload_ceiling_warnings,
    upload_exports, upload_exposure_warnings, upload_path, upload_route, upload_slot_routes,
    upload_slots_from_json, upload_slots_json, upload_slots_report, uploads_begun_before,
    validate_upload_slots,
};
