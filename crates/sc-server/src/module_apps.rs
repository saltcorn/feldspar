//! This file lets a module work with applications (TODO-app-constructor
//! AC12.3). A module reaches them as `req.feldspar.apps` in a route and as
//! `ctx.apps` in a service, and can read applications, start and follow their
//! builds, and read and write the files of their projects. Each of those calls
//! is answered here.
//!
//! **What a module may do depends on its `apps` permission** ([`AppsGrant`]),
//! which an admin grants on the Modules tab. With `read` it may read
//! applications and their builds. With `build` it may also write an
//! application's project files and build it, which runs the project's own
//! scripts. A module without the permission has every ask refused, and the
//! error names the permission it lacks.
//!
//! **Administrators only.** Applications are the admin's to read and build, so
//! at a route only an administrator's call is answered; a service asks as the
//! module, with what it was granted.
//!
//! **Builds run in this process**, each in its own task, and do the same work
//! as the admin's Build button: they bring the client up to date, build and
//! mount the bundle, and run the checklists that follow a build. A module starts
//! a build and then either waits for it or later reads how it ended. Only the
//! last build of each application is remembered, and only in memory, so after
//! a restart there is no last build until the next one runs.
//!
//! **Target builds** (an Android APK, an iOS app) are the ones the admin's
//! target buttons start (`handlers::applications::start_target_build`): here
//! or on a build host, with the same record. A module lists an application's
//! targets with whether each can be built now, starts one, and reads how the
//! latest one stands; they take minutes, so it polls rather than waits.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};
use std::time::Duration;

use chrono::{DateTime, Utc};
use sc_app::{AppId, Application};
use sc_catalog::{Catalog, Principal};
use sc_error::{Error, Result};
use sc_module::{AppsGrant, Ask};
use serde_json::{Value as Json, json};
use tokio::sync::watch;

use crate::apps::AppMounts;

/// The longest a `wait_build` holds its call.
const MAX_WAIT: Duration = Duration::from_secs(60);

/// The server's half of `apps`: one per server, a surface per call.
#[derive(Clone)]
pub struct ModuleAppHost {
    shared: Arc<SharedAppState>,
}

/// What the host and every call's [`AppsAsk`] share: the application mounts a
/// build goes through, and each application's last build.
struct SharedAppState {
    catalog: Arc<Catalog>,
    /// The application mounts a build goes through, set once the server has
    /// them (they hold the modules, so this cannot be a strong reference).
    mounts: RwLock<Weak<AppMounts>>,
    /// The last build of each application, by id.
    builds: Mutex<HashMap<uuid::Uuid, Build>>,
}

/// One build: how it stands, and how to learn it has finished.
#[derive(Clone)]
struct Build {
    state: BuildState,
    log: String,
    error: Option<String>,
    started_at: DateTime<Utc>,
    finished_at: Option<DateTime<Utc>>,
    finished: watch::Receiver<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BuildState {
    Running,
    Succeeded,
    Failed,
}

impl BuildState {
    fn as_str(self) -> &'static str {
        match self {
            BuildState::Running => "running",
            BuildState::Succeeded => "succeeded",
            BuildState::Failed => "failed",
        }
    }
}

impl Build {
    fn json(&self) -> Json {
        json!({
            "state": self.state.as_str(),
            "log": self.log,
            "error": self.error,
            "started_at": self.started_at.to_rfc3339(),
            "finished_at": self.finished_at.map(|t| t.to_rfc3339()),
        })
    }
}

impl ModuleAppHost {
    pub fn new(catalog: &Arc<Catalog>) -> ModuleAppHost {
        ModuleAppHost {
            shared: Arc::new(SharedAppState {
                catalog: Arc::clone(catalog),
                mounts: RwLock::new(Weak::new()),
                builds: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// The mounts a module's build goes through.
    pub fn set_mounts(&self, mounts: &Arc<AppMounts>) {
        if let Ok(mut slot) = self.shared.mounts.write() {
            *slot = Arc::downgrade(mounts);
        }
    }

    /// The surface for one call of `module`.
    pub fn surface(
        &self,
        module: &str,
        grant: Option<AppsGrant>,
        caller: Option<&Principal>,
    ) -> Box<dyn Ask> {
        Box::new(AppsAsk {
            shared: Arc::clone(&self.shared),
            module: module.to_owned(),
            grant,
            admin: caller.is_none_or(|c| c.role().is_admin()),
        })
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Handles a module's `apps` requests for one route call or service.
/// Knows which module is asking, what its grant allows, and whether
/// the caller is an admin, so [`ask`](Ask::ask) can refuse what isn't allowed.
struct AppsAsk {
    shared: Arc<SharedAppState>,
    module: String,
    grant: Option<AppsGrant>,
    /// Whether the call is an administrator's route or the module's service.
    admin: bool,
}

#[async_trait::async_trait]
impl Ask for AppsAsk {
    async fn ask(&self, plan: Json) -> Result<Json> {
        let Some(grant) = self.grant else {
            return Err(Error::invalid(format!(
                "module `{}` has not been allowed to reach applications; an admin allows it on \
                 the Modules tab (\"Applications\")",
                self.module
            )));
        };
        if !self.admin {
            return Err(Error::auth(format!(
                "only an administrator may reach applications through module `{}`",
                self.module
            )));
        }
        let op = plan.get("op").and_then(Json::as_str).unwrap_or_default();
        let builds = |what: &str| -> Result<()> {
            if grant == AppsGrant::Build {
                Ok(())
            } else {
                Err(Error::invalid(format!(
                    "module `{}` may read applications but not {what}; an admin allows it on the \
                     Modules tab (\"Applications\": build)",
                    self.module
                )))
            }
        };
        match op {
            // One application, or `null`.
            "get" => Ok(match self.find(&plan).await? {
                Some(app) => app_json(&app, self.has_browser()),
                None => Json::Null,
            }),
            // Every application.
            "list" => {
                let has_browser = self.has_browser();
                Ok(Json::Array(
                    sc_app::list_applications(&self.shared.catalog)
                        .await?
                        .iter()
                        .map(|app| app_json(app, has_browser))
                        .collect(),
                ))
            }
            // This process's last build of the application, or `null`.
            "last_build" => {
                let app = self.require(&plan).await?;
                Ok(lock(&self.shared.builds)
                    .get(&app.id.0)
                    .map_or(Json::Null, Build::json))
            }
            "wait_build" => self.wait_build(&plan).await,
            // The application's build targets, each with whether it can be
            // built now.
            "targets" => {
                let app = self.require(&plan).await?;
                crate::handlers::applications::targets_of(&self.shared.catalog, &app).await
            }
            "build_target" => {
                builds("build them")?;
                let app = self.require(&plan).await?;
                let target = target_of(&plan)?;
                crate::handlers::applications::start_target_build(
                    &self.shared.catalog,
                    &*self.mounts()?,
                    app,
                    target,
                )
                .await
            }
            // The latest build of the target, or `null`.
            "target_build" => {
                let app = self.require(&plan).await?;
                let target = target_of(&plan)?;
                Ok(crate::handlers::applications::latest_target_build(
                    &self.shared.catalog,
                    &*self.mounts()?,
                    app.id,
                    target,
                )
                .await?
                .unwrap_or(Json::Null))
            }
            "read" => self.read(&plan).await,
            "files" => self.files(&plan).await,
            "build" => {
                builds("build them")?;
                self.build(&plan).await
            }
            "write" => {
                builds("change their projects")?;
                self.write(&plan).await
            }
            "remove" => {
                builds("change their projects")?;
                self.remove(&plan).await
            }
            "set_setting" => self.set_setting(&plan).await,
            other => Err(Error::invalid(format!(
                "`{other}` is not something `apps` does; it does get, list, build, last_build, \
                 wait_build, targets, build_target, target_build, read, write, files, remove and \
                 set_setting"
            ))),
        }
    }
}

impl AppsAsk {
    /// The application named by `app` (its id or subdomain), or `None`.
    async fn find(&self, plan: &Json) -> Result<Option<Application>> {
        let named = plan
            .get("app")
            .and_then(Json::as_str)
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .ok_or_else(|| Error::invalid("which application? `app` is its id or subdomain"))?;
        let catalog = &self.shared.catalog;
        match uuid::Uuid::parse_str(named) {
            Ok(id) => sc_app::load_application(catalog, AppId(id)).await,
            Err(_) => sc_app::load_application_by_subdomain(catalog, named).await,
        }
    }

    /// Like `find`, but "not found" when it doesn't exist.
    async fn require(&self, plan: &Json) -> Result<Application> {
        self.find(plan).await?.ok_or_else(|| {
            Error::not_found(format!(
                "there is no application {}",
                plan.get("app").unwrap_or(&Json::Null)
            ))
        })
    }

    /// `set_setting`: set one of the module's own application settings (its
    /// `application_settings`) on the application to `value`, or clear it with
    /// `null`, as the settings form does. Answers the application.
    async fn set_setting(&self, plan: &Json) -> Result<Json> {
        let mut app = self.require(plan).await?;
        let name = plan
            .get("name")
            .and_then(Json::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .ok_or_else(|| {
                Error::invalid("which setting? `name` is one of the module's application settings")
            })?;
        if !self.declares_setting(name) {
            return Err(Error::invalid(format!(
                "`{name}` is not one of module `{}`'s application settings, so it may not set it",
                self.module
            )));
        }
        match plan.get("value") {
            None | Some(Json::Null) => {
                app.attributes.remove(name);
            }
            Some(value) => {
                app.attributes.insert(name.to_owned(), value.clone());
            }
        }
        let saved = sc_app::save_application(&self.shared.catalog, &app).await?;
        Ok(app_json(&saved, self.has_browser()))
    }

    /// Whether this server has a headless browser, which `coding`'s `may_view_app` needs.
    fn has_browser(&self) -> bool {
        let Some(mounts) = self.shared.mounts.read().ok().and_then(|m| m.upgrade()) else {
            return false;
        };
        mounts
            .agents()
            .is_some_and(|agents| agents.registry().host().browser.is_ok())
    }

    /// Whether the asking module declares the application setting `name`.
    fn declares_setting(&self, name: &str) -> bool {
        let Some(mounts) = self.shared.mounts.read().ok().and_then(|m| m.upgrade()) else {
            return false;
        };
        let Some(modules) = mounts.modules() else {
            return false;
        };
        modules
            .modules()
            .get(&self.module)
            .and_then(|loaded| loaded.manifest.as_ref())
            .is_some_and(|manifest| manifest.application_settings.iter().any(|s| s.name == name))
    }

    /// The application mounts a build goes through.
    fn mounts(&self) -> Result<Arc<AppMounts>> {
        self.shared
            .mounts
            .read()
            .ok()
            .and_then(|m| m.upgrade())
            .ok_or_else(|| Error::config("this server cannot build applications"))
    }

    /// Starts a build of the application (or returns the one already running).
    async fn build(&self, plan: &Json) -> Result<Json> {
        let app = self.require(plan).await?;
        Ok(SharedAppState::start_build(
            &self.shared,
            self.mounts()?,
            app,
        ))
    }

    /// Waits until the application's build is done, at most `timeout_ms`,
    /// then returns it. `null` if it was never built.
    async fn wait_build(&self, plan: &Json) -> Result<Json> {
        let app = self.require(plan).await?;
        let timeout = plan
            .get("timeout_ms")
            .and_then(Json::as_u64)
            .map_or(MAX_WAIT, Duration::from_millis)
            .min(MAX_WAIT);
        let finished = lock(&self.shared.builds)
            .get(&app.id.0)
            .map(|b| b.finished.clone());
        let Some(mut finished) = finished else {
            return Ok(Json::Null);
        };
        // Listen for the build's "finished" signal, but no longer than `timeout`.
        let _ = tokio::time::timeout(timeout, async {
            let _ = finished.wait_for(|f| *f).await.map(|_| ());
        })
        .await;
        Ok(lock(&self.shared.builds)
            .get(&app.id.0)
            .map_or(Json::Null, Build::json))
    }

    /// A project file's text, or `null` if it doesn't exist.
    async fn read(&self, plan: &Json) -> Result<Json> {
        let (store, path) = self.project_path(plan).await?;
        if store.stat(&path).await?.is_none() {
            return Ok(Json::Null);
        }
        let bytes = store.read(&path).await?;
        let text = String::from_utf8(bytes.to_vec())
            .map_err(|_| Error::invalid(format!("`{}` is not text", path.as_str())))?;
        Ok(Json::String(text))
    }

    /// Writes `content` to a project file, creating its folder if needed.
    async fn write(&self, plan: &Json) -> Result<Json> {
        let (store, path) = self.project_path(plan).await?;
        let content = plan
            .get("content")
            .and_then(Json::as_str)
            .ok_or_else(|| Error::invalid("`content` must be text"))?;
        if let Some((dir, _)) = path.as_str().rsplit_once('/') {
            let dir = sc_files::StorePath::parse(dir)?;
            if store.stat(&dir).await?.is_none() {
                store.mkdir(&dir).await?;
            }
        }
        store
            .write(&path, bytes::Bytes::from(content.to_owned()))
            .await?;
        Ok(json!({ "written": path.as_str() }))
    }

    /// The entries of a project folder: `{ name, path, dir }` each.
    async fn files(&self, plan: &Json) -> Result<Json> {
        let (store, path) = self.project_path(plan).await?;
        if store.stat(&path).await?.is_none() {
            return Ok(json!([]));
        }
        let base = self.source_dir(plan).await?;
        let entries = store.list(&path).await?;
        Ok(Json::Array(
            entries
                .into_iter()
                .map(|e| {
                    let relative = e
                        .path
                        .strip_prefix(&base)
                        .unwrap_or(&e.path)
                        .trim_start_matches('/')
                        .to_owned();
                    json!({ "name": e.name, "path": relative, "dir": e.is_dir })
                })
                .collect(),
        ))
    }

    /// Deletes a project file.
    async fn remove(&self, plan: &Json) -> Result<Json> {
        let (store, path) = self.project_path(plan).await?;
        Ok(json!({ "deleted": store.delete(&path).await? }))
    }

    /// The directory of the application's project sources in its store.
    async fn source_dir(&self, plan: &Json) -> Result<String> {
        let app = self.require(plan).await?;
        let source = sc_app::app_source_from_config(&app.framework)?;
        Ok(project_base(&source.build.source_dir))
    }

    /// The store of `plan.app`'s project and `plan.path` in it, under the
    /// project's source directory and never outside it.
    async fn project_path(
        &self,
        plan: &Json,
    ) -> Result<(Arc<dyn sc_files::FileStore>, sc_files::StorePath)> {
        let app = self.require(plan).await?;
        let source = sc_app::app_source_from_config(&app.framework)?;
        let store = self
            .shared
            .catalog
            .require_file_store(&source.store.0, crate::ADMIN_TASKS)?;
        let relative = plan
            .get("path")
            .and_then(Json::as_str)
            .unwrap_or_default()
            .trim_matches('/');
        if relative.split('/').any(|part| part == ".." || part == ".") {
            return Err(Error::invalid(format!(
                "`{relative}` leaves the application's project; a path is relative to it"
            )));
        }
        let base = project_base(&source.build.source_dir);
        let joined = match (base.is_empty(), relative.is_empty()) {
            (true, _) => relative.to_owned(),
            (false, true) => base,
            (false, false) => format!("{base}/{relative}"),
        };
        Ok((store, sc_files::StorePath::parse(&joined)?))
    }
}

/// The `target` a target build names: `android`, `ios`, …
fn target_of(plan: &Json) -> Result<&str> {
    plan.get("target")
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| Error::invalid("which target? `target` is one the framework declares"))
}

/// A project's source directory as a store path prefix: `""` for the root.
fn project_base(source_dir: &str) -> String {
    match source_dir.trim_matches('/') {
        "." => String::new(),
        other => other.to_owned(),
    }
}

impl SharedAppState {
    /// Start building `app` unless a build of it is running; answers the
    /// build as it stands.
    #[allow(
        clippy::disallowed_methods,
        reason = "sc_catalog::spawn_scoped: a module's build outlives the call that started it"
    )]
    fn start_build(shared: &Arc<SharedAppState>, mounts: Arc<AppMounts>, app: Application) -> Json {
        let id = app.id.0;
        let (done, finished) = watch::channel(false);
        {
            let mut builds = lock(&shared.builds);
            if let Some(running) = builds.get(&id).filter(|b| b.state == BuildState::Running) {
                return running.json();
            }
            builds.insert(
                id,
                Build {
                    state: BuildState::Running,
                    log: String::new(),
                    error: None,
                    started_at: Utc::now(),
                    finished_at: None,
                    finished,
                },
            );
        }
        let answer = lock(&shared.builds)
            .get(&id)
            .map_or(Json::Null, Build::json);
        let shared = Arc::clone(shared);
        sc_catalog::spawn_scoped(async move {
            let outcome = crate::handlers::applications::build_now(
                &shared.catalog,
                &mounts,
                app,
                String::new(),
                false,
            )
            .await;
            {
                let mut builds = lock(&shared.builds);
                if let Some(build) = builds.get_mut(&id) {
                    build.finished_at = Some(Utc::now());
                    match outcome {
                        Ok(response) => {
                            build.state = BuildState::Succeeded;
                            build.log = response
                                .body
                                .get("log")
                                .and_then(Json::as_str)
                                .unwrap_or_default()
                                .to_owned();
                        }
                        Err(e) => {
                            build.state = BuildState::Failed;
                            build.error = Some(e.to_string());
                        }
                    }
                }
            }
            let _ = done.send(true);
        });
        answer
    }
}

/// An application as a module reads it.
///
/// `coding` is the `coding` trait set up to edit this application's project, as
/// its framework declares it for the application's own builder agent
/// (`{ trait, config }`), or `null` for a framework with no project to edit. A
/// module gives it to an agent that should build the application, and compares
/// an agent's own `coding` config with it to tell which application that agent
/// edits. On a server without a headless browser `may_view_app` is off, as
/// `create_builder_agent` saves it, since `coding` refuses that grant there.
fn app_json(app: &Application, has_browser: bool) -> Json {
    let coding = sc_app::framework_builder_agent(&app.framework, app).and_then(|spec| {
        spec.traits
            .into_iter()
            .find(|t| t.trait_ == sc_app::TRAIT_CODING)
            .map(|mut t| {
                if !has_browser && t.config.contains_key(sc_app::TRAIT_CFG_MAY_VIEW_APP) {
                    t.config
                        .insert(sc_app::TRAIT_CFG_MAY_VIEW_APP.to_owned(), Json::Bool(false));
                }
                json!({ "trait": t.trait_, "config": t.config })
            })
    });
    json!({
        "id": app.id.0.to_string(),
        "name": app.name,
        "subdomain": app.subdomain,
        "description": app.description,
        "framework": app.framework.name,
        "settings": app.attributes,
        "coding": coding,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_path_is_under_its_source_directory() {
        assert_eq!(project_base("."), "");
        assert_eq!(project_base("/crm/"), "crm");
    }
}
