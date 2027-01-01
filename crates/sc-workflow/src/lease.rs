//! Keeping a run's lease while one step runs (TODO-pdf PD3.3).
//!
//! The engine claims a run for a lease (60 s by default) and renews it between
//! steps. That leaves one step, such as `pdf.build` over a long pack, free to
//! outlast the whole lease: another node would then claim the run and run
//! the same step again. So while a step's action or formulas run, a
//! [`LeaseKeeper`] renews the lease every half lease, in real time, and the
//! driver writes the latest lease onto the row with the step, so the write
//! at the end of the step does not put back the lease the claim took.
//!
//! A renewal is never cancelled once it has started. The step is not polled
//! while it is in flight, which only delays the step by one short write. A
//! failed renewal is logged, not fatal: the step's work matters more, and the
//! renewal between steps tries again.

use std::future::Future;
use std::sync::Mutex;

use chrono::{DateTime, Duration, Utc};
use sc_agent::Run;
use sc_types::clock::Clock;

use crate::queue::WorkQueue;

/// The shortest wait between renewals, whatever the lease: a test's lease of a
/// few milliseconds must not become a busy loop.
const MIN_EVERY: std::time::Duration = std::time::Duration::from_millis(10);

/// Renews one run's lease while a step runs.
pub struct LeaseKeeper<'a> {
    queue: &'a dyn WorkQueue,
    clock: &'a dyn Clock,
    lease: Duration,
    latest: Mutex<Option<DateTime<Utc>>>,
}

impl<'a> LeaseKeeper<'a> {
    /// A keeper that renews through `queue` for `lease` at a time, the lease
    /// ending `lease` after `clock`'s now.
    pub fn new(queue: &'a dyn WorkQueue, clock: &'a dyn Clock, lease: Duration) -> LeaseKeeper<'a> {
        LeaseKeeper {
            queue,
            clock,
            lease,
            latest: Mutex::new(None),
        }
    }

    /// How long to wait between renewals: half the lease, in real time.
    fn every(&self) -> std::time::Duration {
        (self.lease / 2)
            .to_std()
            .unwrap_or(MIN_EVERY)
            .max(MIN_EVERY)
    }

    /// Run `work`, renewing `run`'s lease every half lease until it is done.
    pub async fn keep<T>(&self, run: &Run, work: impl Future<Output = T>) -> T {
        let every = self.every();
        let mut ticks = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut work = std::pin::pin!(work);
        loop {
            tokio::select! {
                biased;
                out = &mut work => return out,
                _ = ticks.tick() => {
                    // Awaited here, outside the select, so it is never dropped
                    // half done.
                    let until = self.clock.now() + self.lease;
                    match self.queue.renew(run, until).await {
                        Ok(()) => {
                            if let Ok(mut latest) = self.latest.lock() {
                                *latest = Some(until);
                            }
                        }
                        Err(e) => sc_log::log_warn!(
                            "workflow `{}` run {}: renewing its lease during a step: {e}",
                            run.subject,
                            run.id
                        ),
                    }
                }
            }
        }
    }

    /// The lease the last renewal took, if any did.
    pub fn latest(&self) -> Option<DateTime<Utc>> {
        self.latest.lock().ok().and_then(|l| *l)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use sc_agent::RunId;
    use sc_error::Result;
    use sc_types::clock::ManualClock;

    #[derive(Default)]
    struct Renewals(Mutex<Vec<DateTime<Utc>>>);

    #[async_trait]
    impl WorkQueue for Renewals {
        async fn claim(&self, _: DateTime<Utc>, _: DateTime<Utc>, _: usize) -> Result<Vec<Run>> {
            Ok(Vec::new())
        }
        async fn renew(&self, _: &Run, until: DateTime<Utc>) -> Result<()> {
            self.0.lock().unwrap().push(until);
            Ok(())
        }
        async fn wake(&self) {}
        fn node(&self) -> &str {
            "test"
        }
    }

    fn run() -> Run {
        let now = Utc::now();
        Run {
            id: RunId::new(),
            kind: sc_agent::RunKind::Workflow,
            subject: "pack".to_owned(),
            description: String::new(),
            state: sc_agent::RunState::Running,
            error: None,
            context: serde_json::Value::Null,
            user: None,
            subject_version: Some(1),
            wake_at: None,
            lease_until: None,
            claimed_by: None,
            attributes: sc_types::Attrs::new(),
            created_at: now,
            updated_at: now,
        }
    }

    #[tokio::test]
    async fn a_step_longer_than_its_lease_has_it_renewed_while_it_runs() {
        let queue = Renewals::default();
        let clock = ManualClock::new(Utc::now());
        let keeper = LeaseKeeper::new(&queue, &clock, Duration::milliseconds(200));
        let run = run();
        // A step that takes three leases.
        let out = keeper
            .keep(&run, async {
                tokio::time::sleep(std::time::Duration::from_millis(600)).await;
                42
            })
            .await;
        assert_eq!(out, 42);
        let renewals = queue.0.lock().unwrap().clone();
        assert!(renewals.len() >= 4, "every 100 ms: {renewals:?}");
        assert_eq!(keeper.latest(), renewals.last().copied());
        assert_eq!(
            keeper.latest(),
            Some(clock.now() + Duration::milliseconds(200))
        );
    }

    #[tokio::test]
    async fn a_quick_step_is_not_renewed() {
        let queue = Renewals::default();
        let clock = ManualClock::new(Utc::now());
        let keeper = LeaseKeeper::new(&queue, &clock, Duration::seconds(60));
        assert_eq!(keeper.keep(&run(), async { "done" }).await, "done");
        assert!(queue.0.lock().unwrap().is_empty());
        assert_eq!(keeper.latest(), None);
    }
}
