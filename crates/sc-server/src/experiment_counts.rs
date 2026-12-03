//! **The counts of A/B tests on conversions, kept for a minute**
//! (TODO-web-analytics WA9.5). Every new visitor of a test needs them, and they
//! are a join over two growing tables. One run per test at a time: the others
//! wait for it, and past [`WAIT`] go on with the last counts there were.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use sc_analytics::experiments::{ArmCounts, ConversionGoal, conversion_counts};
use sc_catalog::Catalog;

/// How long counts are kept.
const KEEP: Duration = Duration::from_secs(60);

/// How long a page waits for counts.
const WAIT: Duration = Duration::from_secs(1);

/// How many tests' counts are kept at once. A test's name is the site's own,
/// but nothing stops a site from making one up per request.
const MOST: usize = 500;

/// Counts by variant; `None` when the goal is not a conversion.
pub(crate) type Counts = Option<BTreeMap<String, ArmCounts>>;

#[derive(Default)]
struct Entry {
    /// The last answer, and when it was asked for. Absent until there is one.
    last: Mutex<Option<(Instant, Counts)>>,
    /// Held by the run that is getting a new one.
    busy: tokio::sync::Mutex<()>,
}

impl Entry {
    fn last(&self) -> Option<(Instant, Counts)> {
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn fresh(&self) -> Option<Counts> {
        self.last()
            .filter(|(at, _)| at.elapsed() < KEEP)
            .map(|(_, counts)| counts)
    }

    fn keep(&self, counts: Counts) {
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = Some((Instant::now(), counts));
    }
}

/// The kept counts of every test asked about lately.
#[derive(Default)]
pub(crate) struct ExperimentCounts {
    entries: Mutex<HashMap<ConversionGoal, Arc<Entry>>>,
}

impl ExperimentCounts {
    fn entry(&self, goal: &ConversionGoal) -> Arc<Entry> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if entries.len() >= MOST && !entries.contains_key(goal) {
            entries.retain(|_, entry| entry.fresh().is_some());
            if entries.len() >= MOST {
                entries.clear();
            }
        }
        Arc::clone(entries.entry(goal.clone()).or_default())
    }

    /// The counts for `goal`, at most a minute old when they can be had.
    pub(crate) async fn get(&self, catalog: &Arc<Catalog>, goal: ConversionGoal) -> Counts {
        let entry = self.entry(&goal);
        if let Some(counts) = entry.fresh() {
            return counts;
        }
        // What is answered, and kept for the minute, when counting fails: what
        // it was before, or nothing known. A name that may be a goal of the
        // site's is then taken for one, as it is without this.
        let fallback = entry
            .last()
            .map_or_else(|| goal.explicit.then(BTreeMap::new), |(_, counts)| counts);
        let (catalog, kept, failed) = (Arc::clone(catalog), Arc::clone(&entry), fallback.clone());
        // A task of its own, so a page that stops waiting does not lose the work.
        let counting = sc_catalog::spawn_scoped(async move {
            let _busy = kept.busy.lock().await;
            if let Some(counts) = kept.fresh() {
                return counts;
            }
            let counts = match conversion_counts(&catalog, &goal, chrono::Utc::now()).await {
                Ok(counts) => counts,
                Err(e) => {
                    sc_log::log_error!(
                        "feldspar: the A/B test `{}` could not be counted: {}",
                        goal.experiment,
                        e.chain()
                    );
                    failed
                }
            };
            kept.keep(counts.clone());
            counts
        });
        match tokio::time::timeout(WAIT, counting).await {
            Ok(Ok(counts)) => counts,
            _ => fallback,
        }
    }
}
