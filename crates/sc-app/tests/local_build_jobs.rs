//! A target build on this server is a row of `_fd_build_jobs` too, so the
//! admin's Activity card keeps it past a restart. No build host claims it, no
//! lease expires it, and a restart that cut it off ends it as failed.

use std::sync::Arc;

use sc_app::{
    CUT_OFF_BY_RESTART, JobOutcome, JobState, QueuedJob, add_build_host, claim_build_job,
    finish_build_job, list_build_hosts, queue_build_job, recent_build_jobs, record_heartbeat,
    start_local_build_job,
};
use sc_catalog::Catalog;
use sc_db::DatabaseDriver;
use sc_db_postgres::PgDriver;
use sc_error::Result;
use sc_test_harness::TestDb;
use uuid::Uuid;

async fn catalog(db: &TestDb) -> Result<Catalog> {
    let driver = Arc::new(PgDriver::from_pool(db.pool().clone()));
    let cat = Catalog::init(driver as Arc<dyn DatabaseDriver>).await?;
    sc_app::bootstrap(&cat).await?;
    Ok(cat)
}

fn android(application: Uuid) -> QueuedJob<'static> {
    QueuedJob {
        application,
        target: "android",
        label: "Android APK",
        store: "apps",
        log_path: "todo/build-logs/android-1.log",
    }
}

#[tokio::test]
async fn a_local_build_is_kept_with_the_hosts_jobs_and_a_restart_ends_it() -> Result<()> {
    let db = TestDb::new().await?;
    let cat = catalog(&db).await?;
    let app = Uuid::new_v4();

    // A local build that succeeds.
    let done = Uuid::new_v4();
    start_local_build_job(&cat, done, android(app)).await?;
    let [running] = recent_build_jobs(&cat, 10).await?.try_into().unwrap();
    assert_eq!(running.id, done);
    assert_eq!(running.state, JobState::Running);
    assert_eq!((running.host, running.lease_until), (None, None));
    assert!(running.started_at.is_some());
    finish_build_job(
        &cat,
        done,
        JobOutcome::Succeeded {
            artifact: "todo/android-output/app-release.aab".into(),
            size: 48,
            log: "BUILD SUCCESSFUL".into(),
        },
    )
    .await?;

    // A local build still running, and a host's job beside it.
    let cut_off = Uuid::new_v4();
    start_local_build_job(&cat, cut_off, android(app)).await?;
    let (host, _) =
        add_build_host(&cat, "Mac mini", &["android".to_owned(), "ios".to_owned()]).await?;
    // Heard from, so it counts as online and its queued job is not given up.
    record_heartbeat(&cat, host.id, &serde_json::json!({})).await?;
    let ios = QueuedJob {
        target: "ios",
        label: "iOS app",
        ..android(app)
    };
    let queued = queue_build_job(&cat, ios).await?;

    // No build host takes the local build, and no lease runs out on it.
    let [host] = list_build_hosts(&cat).await?.try_into().unwrap();
    // It builds Android too, and still takes only its own queued job.
    assert!(host.targets.contains(&"android".to_owned()));
    let claimed = claim_build_job(&cat, &host).await?;
    assert_eq!(claimed.map(|j| j.id), Some(queued.id));
    let local = |jobs: &[sc_app::BuildJob], id| jobs.iter().find(|j| j.id == id).cloned().unwrap();
    let jobs = recent_build_jobs(&cat, 10).await?;
    assert_eq!(local(&jobs, cut_off).state, JobState::Running);
    assert_eq!(local(&jobs, done).state, JobState::Succeeded);
    assert_eq!(
        local(&jobs, done).artifact.as_deref(),
        Some("todo/android-output/app-release.aab")
    );

    // The server starts again: the local build's task is gone, the host's
    // job goes on.
    sc_app::bootstrap(&cat).await?;
    let jobs = recent_build_jobs(&cat, 10).await?;
    let ended = local(&jobs, cut_off);
    assert_eq!(ended.state, JobState::Failed);
    assert_eq!(ended.error.as_deref(), Some(CUT_OFF_BY_RESTART));
    assert!(ended.finished_at.is_some());
    assert_eq!(local(&jobs, queued.id).state, JobState::Running);
    assert_eq!(local(&jobs, done).state, JobState::Succeeded);
    Ok(())
}
