//! What a server does with the message bus (TODO-bus B1–B2, design §16): it
//! listens, and re-reads what each hint names.
//!
//! The database holds the state and the bus carries **hints** — "user 42's
//! sessions ended", "`log_sql` changed", "the trigger set changed", "a run
//! wants the engine at 12:00:05". Each topic's handler here re-reads the thing
//! named and applies it to this process:
//!
//! | topic      | payload                               | what this node does                         |
//! |------------|---------------------------------------|---------------------------------------------|
//! | `sessions` | `{token_hash}`, `{user}`, `{user, except_token_hash}`, `{all}` | forgets its cached copies and closes the live sockets holding one ([`SessionStore::ended_elsewhere`]) |
//! | `config`   | `{key}`                               | re-reads the configuration and applies the keys that are live ([`apply_config`]) |
//! | `catalog`  | `{kind: table\|app\|trigger, id}`     | reloads, coalescing a burst into one ([`CATALOG_DEBOUNCE`]) |
//! | `wakeups`  | `{at}`                                | tells the workflow engine ([`sc_catalog::RunWakeups::note`]) |
//!
//! A **resync** — the driver lost messages, reconnected, or `SIGHUP` asked for
//! one — re-reads all of it: every session is re-read at its next use, the
//! configuration is applied whole, the catalog and the applications are
//! reloaded, and the wakeups cache forgets what it believed.
//!
//! The configuration is also re-read on a **backstop** timer
//! ([`CONFIG_BACKSTOP`]), so a server with the bus `off` — or one whose hint
//! was lost without the driver noticing — still takes a change made by
//! `feldspar set-cfg` in another process, only later.
//!
//! A message this bus published itself is skipped for the topics where the
//! publisher has already done the work (sessions, catalog, wakeups) and
//! applied for `config`, which the writer may not have applied live (a CLI or
//! an MCP write in this process).
//!
//! The listener holds a [`Subscription`] and never the [`Bus`]: when the
//! catalog is torn down the bus goes, the subscription ends and so does the
//! task.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use sc_auth::SessionStore;
use sc_catalog::Catalog;
use sc_catalog::sc_bus::{Delivery, Message, Subscription, topics};
use sc_error::Result;

use crate::apps::AppMounts;

/// How often the configuration is re-read with no hint.
pub const CONFIG_BACKSTOP: Duration = Duration::from_secs(60);

/// How long a `catalog` hint waits for others before the reload it asks for:
/// a schema edit is a burst of them, and one reload answers the lot.
pub const CATALOG_DEBOUNCE: Duration = Duration::from_millis(250);

/// The bus listener of one server, as [`spawn_bus_listener`] starts it.
pub struct BusListener {
    apps: Arc<AppMounts>,
    sessions: Arc<SessionStore>,
    backstop: Duration,
}

impl BusListener {
    /// A listener for the server whose registry is `apps` and whose sessions
    /// are `sessions`, with the default backstop.
    pub fn new(apps: Arc<AppMounts>, sessions: Arc<SessionStore>) -> BusListener {
        BusListener {
            apps,
            sessions,
            backstop: CONFIG_BACKSTOP,
        }
    }

    /// Re-read the configuration this often with no hint (a test's is short).
    pub fn with_backstop(mut self, backstop: Duration) -> BusListener {
        self.backstop = backstop;
        self
    }

    /// Start listening, on a task of its own, for as long as the catalog's
    /// bus lives. Nothing when the catalog has no bus (a test server).
    pub fn spawn(self) {
        let Some(catalog) = self.apps.catalog().cloned() else {
            return;
        };
        let Some(bus) = catalog.bus() else {
            return;
        };
        let subscription = bus.subscribe(&[
            topics::SESSIONS,
            topics::CONFIG,
            topics::CATALOG,
            topics::WAKEUPS,
        ]);
        let origin = bus.origin();
        // Not the bus: see the module docs.
        drop(bus);
        // Nor the catalog: the registry holds it, and the task must not keep it
        // alive past its teardown on a second path.
        drop(catalog);
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            sc_log::log_warn!("bus: no runtime to listen on");
            return;
        };
        runtime.spawn(self.listen(subscription, origin));
    }

    async fn listen(self, mut subscription: Subscription, origin: uuid::Uuid) {
        let mut backstop = tokio::time::interval(self.backstop);
        backstop.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // The first tick is immediate, and boot has just read everything.
        backstop.tick().await;
        // A catalog reload asked for, and by when it is to run.
        let mut catalog_due: Option<(tokio::time::Instant, CatalogWork)> = None;
        loop {
            let deadline = catalog_due.as_ref().map(|(at, _)| *at);
            tokio::select! {
                delivery = subscription.next() => {
                    let Some(delivery) = delivery else { return };
                    match delivery {
                        Delivery::Message(message) => {
                            if let Some(work) = self.on_message(&message, origin).await {
                                let at = tokio::time::Instant::now() + CATALOG_DEBOUNCE;
                                catalog_due = Some(match catalog_due.take() {
                                    Some((due, pending)) => (due, pending.and(work)),
                                    None => (at, work),
                                });
                            }
                        }
                        Delivery::Resync { reason } => {
                            sc_log::log_verbose!("bus: resync ({reason}): re-reading everything");
                            catalog_due = None;
                            self.resync().await;
                        }
                    }
                }
                () = sleep_until(deadline) => {
                    if let Some((_, work)) = catalog_due.take() {
                        self.reload_catalog(work).await;
                    }
                }
                _ = backstop.tick() => {
                    self.apply_config(None).await;
                }
            }
        }
    }

    /// Act on one hint; the catalog work it asks for, which waits for the
    /// debounce.
    async fn on_message(&self, message: &Message, origin: uuid::Uuid) -> Option<CatalogWork> {
        let own = message.origin == origin;
        match message.topic.as_str() {
            topics::SESSIONS if !own => {
                self.sessions.ended_elsewhere(&message.payload);
                None
            }
            topics::CONFIG => {
                let key = message.payload.get("key").and_then(|k| k.as_str());
                match key {
                    Some(key) => {
                        let keys = BTreeSet::from([key.to_owned()]);
                        self.apply_config(Some(&keys)).await;
                    }
                    None => self.apply_config(None).await,
                }
                None
            }
            topics::CATALOG if !own => {
                let kind = message.payload.get("kind").and_then(|k| k.as_str());
                Some(match kind {
                    Some("trigger") => CatalogWork::Triggers,
                    _ => CatalogWork::Everything,
                })
            }
            topics::WAKEUPS if !own => {
                let at = message
                    .payload
                    .get("at")
                    .and_then(|a| a.as_str())
                    .and_then(|a| chrono::DateTime::parse_from_rfc3339(a).ok());
                if let Some(catalog) = self.apps.catalog() {
                    match at {
                        Some(at) => catalog.run_wakeups().note(at.with_timezone(&chrono::Utc)),
                        None => catalog.run_wakeups().forget(),
                    }
                }
                None
            }
            _ => None,
        }
    }

    /// Re-read everything a hint could have named.
    async fn resync(&self) {
        let report = resync(&self.apps, Some(&self.sessions)).await;
        if !report.is_ok() {
            report.log();
        }
    }

    async fn apply_config(&self, keys: Option<&BTreeSet<String>>) {
        let Some(catalog) = self.apps.catalog().cloned() else {
            return;
        };
        if let Err(e) = apply_config(&catalog, &self.apps, keys).await {
            sc_log::log_warn!("bus: the configuration could not be applied: {e}");
        }
    }

    async fn reload_catalog(&self, work: CatalogWork) {
        if matches!(work, CatalogWork::Everything) {
            let report = crate::reload::reload_all(&self.apps).await;
            if !report.is_ok() {
                report.log();
            }
        }
        reload_triggers(&self.apps).await;
    }
}

/// What the `catalog` hints since the last reload ask for.
#[derive(Debug, Clone, Copy)]
enum CatalogWork {
    /// Only the trigger set changed.
    Triggers,
    /// A table, an application or something else: the catalog, the
    /// applications, the streams and the modules (`reload_all`), and the
    /// triggers, which follow the tables.
    Everything,
}

impl CatalogWork {
    fn and(self, other: CatalogWork) -> CatalogWork {
        match (self, other) {
            (CatalogWork::Triggers, CatalogWork::Triggers) => CatalogWork::Triggers,
            _ => CatalogWork::Everything,
        }
    }
}

/// Re-read everything a bus hint could have named: what a resync does, and
/// what `SIGHUP` does (TODO-bus B2.3). Every session is re-read at its next use
/// (nobody is signed out), the configuration is applied whole, the wakeups
/// cache forgets what it believed, the catalog, the applications, the streams,
/// the code libraries and changed modules are reloaded ([`reload_all`]), and
/// so is the trigger set.
///
/// [`reload_all`]: crate::reload::reload_all
pub(crate) async fn resync(
    apps: &AppMounts,
    sessions: Option<&SessionStore>,
) -> crate::reload::ReloadReport {
    if let Some(sessions) = sessions {
        sessions.resync();
    }
    if let Some(catalog) = apps.catalog() {
        if let Err(e) = apply_config(catalog, apps, None).await {
            sc_log::log_warn!("bus: the configuration could not be applied: {e}");
        }
        catalog.run_wakeups().forget();
    }
    let report = crate::reload::reload_all(apps).await;
    reload_triggers(apps).await;
    report
}

/// Load the trigger set again, without telling the other processes.
async fn reload_triggers(apps: &AppMounts) {
    if let (Some(catalog), Some(triggers)) = (apps.catalog(), apps.triggers())
        && let Err(e) = triggers.reload_from_elsewhere(catalog).await
    {
        sc_log::log_warn!("bus: the trigger set could not be reloaded: {e}");
    }
}

async fn sleep_until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Whether `keys` (all of them when `None`) names any of `these`.
fn names(keys: Option<&BTreeSet<String>>, these: &[&str]) -> bool {
    keys.is_none_or(|keys| these.iter().any(|key| keys.contains(*key)))
}

/// Re-read the configuration and apply to this process the settings that are
/// applied live — the same ones the settings screen's save applies to the
/// server that saved them — for `keys`, or for every key when `None`.
///
/// A key that is read where it is used (most of them) needs nothing here: the
/// next use reads the new value.
pub(crate) async fn apply_config(
    catalog: &Catalog,
    apps: &AppMounts,
    keys: Option<&BTreeSet<String>>,
) -> Result<()> {
    // Not the admin subdomain: moving the admin UI orders a certificate and
    // is checked against the mounts by the server that saved it; another
    // node moves at its next start.
    let stored = sc_config::all_config(catalog).await?;
    apps.set_shared_session_cookie(sc_config::shared_session_cookie_from(&stored));
    apps.set_session_ttl_hours(sc_config::session_ttl_hours_from(&stored)?);
    apps.set_persistent_session_cookie(sc_config::persistent_session_cookie_from(&stored));
    apps.set_shared_visitor_cookie(sc_config::shared_visitor_cookie_from(&stored));
    if names(
        keys,
        &[sc_config::VISITOR_LOCATION, sc_config::VISITOR_GEOIP_FILE],
    ) {
        apps.visitor_location()
            .set(sc_config::location_source_from(&stored)?);
    }
    if names(
        keys,
        &[
            sc_config::LOG_SQL,
            sc_config::LOG_SQL_VALUES,
            sc_config::LOG_VERBOSITY,
        ],
    ) {
        sc_config::apply_development_settings(catalog).await?;
    }
    if names(keys, &[sc_config::ACCESS_RECORDS_ENABLED]) {
        let on = sc_config::access_records_on(catalog).await?;
        sc_catalog::access_records::set_instance_enabled(catalog, on);
    }
    sc_i18n::set_active(sc_config::localisation_settings_from(&stored)?);
    if names(keys, &[sc_config::APP_SWITCHES]) {
        apps.set_switches(sc_config::app_switches(catalog).await?);
    }
    Ok(())
}
