//! The LLM usage log's retention, on a timer (TODO LU1.5): the rows older than
//! `llm_usage_retention_days` go, every hour. The work is
//! [`sc_llm::prune_llm_usage`].
//!
//! Access records (§14.13) are pruned beside it, by the same hour's pass: their
//! retention is `access_records_retention_days`, or a table's own `keep_days`.
//! The pass also reads the instance switch again, so a change made with
//! `feldspar set-cfg` (or by another server) applies within the hour.
//!
//! With several servers on one database every one runs this pass, with no lease
//! (TODO-bus B3.4): each prune is one `DELETE` of rows past a cut-off, which two
//! servers may run at once and the second finds nothing to do; and the switch
//! it reads again is this server's own copy, which every server must refresh.

use std::sync::Arc;

use crate::router::log_failure;

/// How often the pruning runs. Retention is counted in days, so an hour late
/// is nothing.
const INTERVAL_SECS: u64 = 3600;

/// Prune the LLM usage log every hour, for the life of the process.
/// Supervised ([`sc_catalog::supervise`]): a pass that panics is logged and the
/// loop starts again.
pub(crate) fn spawn_llm_usage_cleanup(apps: Arc<crate::apps::AppMounts>) {
    sc_catalog::supervise("the LLM usage log cleanup", move || {
        let apps = Arc::clone(&apps);
        async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(INTERVAL_SECS));
            loop {
                tick.tick().await;
                let Some(catalog) = apps.catalog() else {
                    continue;
                };
                match sc_llm::prune_llm_usage(catalog, chrono::Utc::now()).await {
                    Ok(0) => {}
                    Ok(gone) => sc_log::log_info!(
                        "LLM usage log cleanup: removed {gone} rows past their retention"
                    ),
                    Err(e) => log_failure("pruning the LLM usage log", &e),
                }
                if let Err(e) = prune_access_records(catalog).await {
                    log_failure("pruning the access records", &e);
                }
            }
        }
    });
}

/// One hour's pass over the access records: the instance switch read again,
/// then what retention says may go.
pub(crate) async fn prune_access_records(
    catalog: &Arc<sc_catalog::Catalog>,
) -> sc_error::Result<u64> {
    sc_catalog::access_records::set_instance_enabled(
        catalog,
        sc_config::access_records_on(catalog).await?,
    );
    let days = sc_config::access_records_retention_days(catalog).await?;
    let gone = sc_catalog::access_records::prune(catalog, chrono::Utc::now(), days).await?;
    if gone > 0 {
        sc_log::log_info!("access records cleanup: removed {gone} records past their retention");
    }
    Ok(gone)
}
