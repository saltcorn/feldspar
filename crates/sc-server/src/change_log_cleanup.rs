//! The change log's cleanup, on a timer: entries offline sync and row history
//! are both done with, then the files of rows whose delete entries expired,
//! then the changesets left empty (§14.11 "Cleanup", §14.12 "Schema edits and
//! retention"). The work is [`sc_catalog::retention::clean_change_log`].

use std::sync::Arc;

use crate::router::log_failure;

/// How often the cleanup runs. Retention is counted in days, so an hour late
/// is nothing.
const INTERVAL_SECS: u64 = 3600;

/// The lease a pass holds while it runs (TODO-bus B3.4).
const LEASE_NAME: &str = "change-log-cleanup";

/// How long the lease lasts unrenewed; renewed every half of it while the pass runs.
const LEASE_TTL: std::time::Duration = std::time::Duration::from_secs(300);

/// Clean the change log every hour, for the life of the process.
/// Supervised ([`sc_catalog::supervise`]): a pass that panics is logged and the
/// loop starts again.
pub(crate) fn spawn_change_log_cleanup(apps: Arc<crate::apps::AppMounts>) {
    sc_catalog::supervise("the change log cleanup", move || {
        let apps = Arc::clone(&apps);
        async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(INTERVAL_SECS));
            loop {
                tick.tick().await;
                let Some(catalog) = apps.catalog() else {
                    continue;
                };
                // With several servers on one database, one at a time (TODO-bus
                // B3.4): two passes at once would each delete the same entries'
                // files and changesets, and fail on what the other took first.
                // A server that finds the lease held skips this hour; the
                // holder's pass did the work.
                let cleaned = catalog
                    .with_lease(
                        LEASE_NAME,
                        LEASE_TTL,
                        Box::pin(sc_catalog::retention::clean_change_log(
                            catalog,
                            chrono::Utc::now(),
                        )),
                    )
                    .await;
                match cleaned.and_then(|held| held.unwrap_or(Ok(Default::default()))) {
                    Ok(done) if done == Default::default() => {}
                    Ok(done) => sc_log::log_info!(
                        "change log cleanup: removed {} entries, {} files, {} changesets, {} \
                         sync keys",
                        done.entries,
                        done.files,
                        done.changesets,
                        done.sync_keys
                    ),
                    Err(e) => log_failure("cleaning the change log", &e),
                }
            }
        }
    });
}
