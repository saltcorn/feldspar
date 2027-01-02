//! **The marketing link** (TODO-web-analytics WA10), the property's side of it.
//!
//! - [`routes`]: what a marketing instance calls;
//! - [`drafting`]: a brief becomes a draft page, made by the application's coding agent;
//! - [`publishing`]: a draft becomes part of the live application;
//! - [`preview`]: looking at a draft in a browser.
//!
//! What is stored is [`sc_app::marketing`]. This module keeps a little in memory ([`Marketing`]),
//! which a restart may lose.

pub(crate) mod drafting;
pub(crate) mod preview;
pub(crate) mod publishing;
pub(crate) mod routes;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use sc_app::marketing::briefs::{self, Brief};
use sc_app::marketing::{calls, links};
use sc_catalog::Catalog;
use sc_error::{Error, Result};
use uuid::Uuid;

use crate::apps::AppMounts;
use crate::router::log_failure;

/// How long the list of ended pages is kept.
const ENDED_KEEP: Duration = Duration::from_secs(60);

/// `(application, path)` of an ended page, and the path its visitors go to.
type Ended = HashMap<(Uuid, String), String>;

/// Who may see a preview until when.
#[derive(Debug, Clone)]
struct Pass {
    brief: Uuid,
    revision: i64,
    until: DateTime<Utc>,
    /// Whether it is an admin's, from Settings → Visitors, and not a shared link's.
    own: bool,
}

/// What is kept in memory, per catalog.
pub(crate) struct Marketing {
    /// One page is built at a time: each is an agent's run and several builds.
    building: tokio::sync::Semaphore,
    /// One draft is published at a time.
    publishing: tokio::sync::Mutex<()>,
    /// Held while a brief's draft is made, read or published.
    drafts: Mutex<HashMap<Uuid, Arc<tokio::sync::Mutex<()>>>>,
    passes: Mutex<HashMap<String, Pass>>,
    ended: Mutex<Option<(Instant, Arc<Ended>)>>,
    /// Told when a draft is scheduled, so the scheduler looks again sooner than in a minute.
    scheduled: tokio::sync::Notify,
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Marketing {
    /// This catalog's.
    pub(crate) fn of(catalog: &Catalog) -> Arc<Marketing> {
        static MAKING: Mutex<()> = Mutex::new(());
        if let Some(found) = catalog.extension::<Marketing>() {
            return found;
        }
        let _making = held(&MAKING);
        if let Some(found) = catalog.extension::<Marketing>() {
            return found;
        }
        let made = Arc::new(Marketing {
            building: tokio::sync::Semaphore::new(1),
            publishing: tokio::sync::Mutex::new(()),
            drafts: Mutex::default(),
            passes: Mutex::default(),
            ended: Mutex::default(),
            scheduled: tokio::sync::Notify::new(),
        });
        catalog.set_extension(Some(Arc::clone(&made)));
        made
    }

    fn draft_lock(&self, brief: Uuid) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(held(&self.drafts).entry(brief).or_default())
    }

    /// A brief changed: what was worked out from the briefs is worked out again.
    pub(crate) fn changed(&self) {
        *held(&self.ended) = None;
    }

    /// A draft was scheduled: the scheduler looks again now.
    pub(crate) fn wake_scheduler(&self) {
        // A permit is kept if it is not waiting, so a wake while it works is not lost.
        self.scheduled.notify_one();
    }

    /// Where a visitor of an ended brief's page goes (WA10.6).
    pub(crate) async fn after_end(
        &self,
        catalog: &Catalog,
        application: Uuid,
        path: &str,
    ) -> Option<String> {
        let kept = held(&self.ended)
            .clone()
            .filter(|(at, _)| at.elapsed() < ENDED_KEEP)
            .map(|(_, ended)| ended);
        let ended = match kept {
            Some(ended) => ended,
            None => {
                let ended = match briefs::list_briefs(catalog, None).await {
                    Ok(list) => Arc::new(briefs::ended_pages(&list, Utc::now().date_naive())),
                    Err(e) => {
                        // A page is shown rather than refused.
                        log_failure("reading which briefs have ended", &e);
                        Arc::default()
                    }
                };
                *held(&self.ended) = Some((Instant::now(), Arc::clone(&ended)));
                ended
            }
        };
        if ended.is_empty() {
            return None;
        }
        let path = match path.trim_end_matches('/') {
            "" => "/",
            path => path,
        };
        ended.get(&(application, path.to_owned())).cloned()
    }
}

/// Whether the admin who made `link` still is one: what happens without a person's approval happens
/// with theirs.
async fn creator_is_admin(catalog: &Catalog, link: &links::Link) -> Result<bool> {
    Ok(sc_auth::load_user(catalog, link.created_by)
        .await?
        .is_some_and(|user| user.is_admin()))
}

/// The catalog of a server that has one.
fn catalog_of(apps: &AppMounts) -> Result<&Arc<Catalog>> {
    apps.catalog()
        .ok_or_else(|| Error::config("this server has no catalog"))
}

/// The brief `id`, or a 404.
pub(crate) async fn require_brief(catalog: &Catalog, id: Uuid) -> Result<Brief> {
    briefs::load_brief(catalog, id)
        .await?
        .ok_or_else(|| Error::not_found("there is no such brief"))
}

/// Take the previews of `brief` away from everybody.
fn close_previews(apps: &AppMounts, brief: Uuid) {
    apps.unmount_run_previews(preview::run_of(brief));
}

/// Refuse or retire a brief, from any status but the same one. Its previews go.
pub(crate) async fn close(
    apps: &AppMounts,
    brief: &Brief,
    to: briefs::BriefStatus,
    reason: Option<String>,
) -> Result<bool> {
    use briefs::BriefStatus::*;
    let catalog = catalog_of(apps)?;
    let from: Vec<_> = [
        Received, Building, Ready, Scheduled, Published, Refused, Retired,
    ]
    .into_iter()
    // A published page is retired, not refused.
    .filter(|s| *s != to && !(to == Refused && matches!(*s, Published | Retired)))
    .collect();
    let step = briefs::Step {
        reason,
        ..briefs::Step::default()
    };
    let done = briefs::advance(catalog, brief, &from, to, step).await?;
    if done {
        close_previews(apps, brief.id);
        Marketing::of(catalog).changed();
    }
    Ok(done)
}

/// What the scheduler does each time it wakes, and first as the server starts (TODO MK1.5): publish
/// the scheduled drafts that are due, each once. When the next one is due.
pub async fn publish_scheduled_pages(apps: &Arc<AppMounts>) -> Result<Option<DateTime<Utc>>> {
    publishing::publish_due(apps).await
}

/// The lease the node publishing the scheduled pages holds (TODO-bus B3.4).
const PUBLISH_LEASE: &str = "marketing-scheduled-pages";

/// How long that lease lasts unrenewed; renewed every half of it while pages are published.
const PUBLISH_LEASE_TTL: Duration = Duration::from_secs(120);

/// The longest the scheduler sleeps.
const SCHEDULER_SLEEP: Duration = Duration::from_secs(60);

/// The module's timers, for the life of the process: shared previews end, old calls are deleted, and
/// scheduled drafts are published.
pub(crate) fn spawn_marketing(apps: Arc<AppMounts>) {
    sc_catalog::supervise("the marketing link's schedule", {
        let apps = Arc::clone(&apps);
        move || {
            let apps = Arc::clone(&apps);
            async move {
                loop {
                    let Some(catalog) = apps.catalog().cloned() else {
                        tokio::time::sleep(SCHEDULER_SLEEP).await;
                        continue;
                    };
                    let marketing = Marketing::of(&catalog);
                    // As the server starts too: what fell due while it was down. With several
                    // servers on one database, the one holding the lease publishes (TODO-bus
                    // B3.4), reading the briefs once it holds it, so a page is published once;
                    // the others look again in a minute.
                    let published = catalog
                        .with_lease(
                            PUBLISH_LEASE,
                            PUBLISH_LEASE_TTL,
                            Box::pin(publish_scheduled_pages(&apps)),
                        )
                        .await;
                    drop(catalog);
                    let next = match published.and_then(|held| held.unwrap_or(Ok(None))) {
                        Ok(next) => next,
                        Err(e) => {
                            log_failure("publishing the scheduled pages", &e);
                            None
                        }
                    };
                    let sleep = next
                        .and_then(|at| (at - Utc::now()).to_std().ok())
                        .unwrap_or(SCHEDULER_SLEEP)
                        .min(SCHEDULER_SLEEP);
                    tokio::select! {
                        () = tokio::time::sleep(sleep) => {}
                        () = marketing.scheduled.notified() => {}
                    }
                }
            }
        }
    });

    sc_catalog::supervise("the marketing link", move || {
        let apps = Arc::clone(&apps);
        async move {
            if let Some(catalog) = apps.catalog() {
                match briefs::reset_building(catalog).await {
                    Ok(0) => {}
                    Ok(n) => sc_log::log_info!("marketing: {n} builds were cut off by a restart"),
                    Err(e) => log_failure("resetting the briefs that were building", &e),
                }
            }
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            let mut minute = 0_u64;
            loop {
                tick.tick().await;
                let Some(catalog) = apps.catalog() else {
                    continue;
                };
                preview::end_passes(&apps, &Marketing::of(catalog), Utc::now());
                if minute % 60 == 0
                    && let Err(e) = calls::prune_calls(catalog, Utc::now()).await
                {
                    log_failure("deleting old calls of marketing links", &e);
                }
                minute += 1;
            }
        }
    });
}
