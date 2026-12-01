//! The LLM usage log's retention, on a timer (TODO LU1.5): the rows older than
//! `llm_usage_retention_days` go, every hour. The work is
//! [`sc_llm::prune_llm_usage`].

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
            }
        }
    });
}
