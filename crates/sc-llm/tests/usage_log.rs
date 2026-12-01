//! The usage log (TODO LU1.1) against real databases: what [`record`] is
//! given is what `_fd_llm_usage` holds once the writer has caught up, on
//! Postgres and on SQLite, and a catalog without the log records nothing.

use std::sync::Arc;

use rust_decimal::Decimal;
use sc_catalog::Catalog;
use sc_db::DatabaseDriver;
use sc_db_postgres::PgDriver;
use sc_db_sqlite::SqliteDriver;
use sc_error::Result;
use sc_llm::usage::record;
use sc_llm::{
    LLM_USAGE_TABLE, ModelCall, ModelKind, SourceKind, Usage, UsageEntry, UsageLog,
    bootstrap_llm_usage, flush_usage, install_usage_log, recent_llm_usage,
};
use sc_test_harness::TestDb;
use uuid::Uuid;

fn two_entries() -> (UsageEntry, UsageEntry) {
    let app = Uuid::new_v4();
    let user = Uuid::new_v4();
    let chat = UsageEntry::of_chat(
        "OpenAI",
        "gpt-5-mini",
        Usage {
            input_tokens: 1200,
            output_tokens: 300,
            cached_input_tokens: 1000,
            cache_write_input_tokens: 0,
        },
        Some(0.0042),
        850,
        SourceKind::Agent,
    )
    .application(Some(app))
    .user(Some(user))
    .source(Some(Uuid::new_v4().to_string()), Some("helper".into()))
    .charged(Some(Decimal::new(42, 2)));
    let call = ModelCall {
        kind: ModelKind::Transcription,
        provider: "OpenAI".into(),
        model: "whisper-1".into(),
        usage: Usage::default(),
        units: 61,
        cost: None,
        elapsed_ms: 2100,
    };
    let transcription = UsageEntry::of_call(&call, SourceKind::Code).user(Some(user));
    (chat, transcription)
}

/// Record two entries and a failure, then read them back, newest first.
async fn round_trip(catalog: &Arc<Catalog>) -> Result<()> {
    install_usage_log(catalog).await?;
    // A second bootstrap finds the table and its indexes and changes nothing.
    bootstrap_llm_usage(catalog).await?;
    let (chat, transcription) = two_entries();
    record(catalog, chat.clone());
    record(catalog, transcription.clone());
    let failed = UsageEntry::failed(
        "OpenAI",
        "tts-1",
        ModelKind::Speech,
        12,
        &sc_error::Error::msg("the provider refused the key"),
        SourceKind::Trigger,
    );
    record(catalog, failed.clone());
    flush_usage(catalog).await;

    let rows = recent_llm_usage(catalog, 10).await?;
    assert_eq!(rows.len(), 3, "{rows:#?}");
    let find = |model: &str| rows.iter().find(|r| r.model == model).cloned();

    let got = find("gpt-5-mini").expect("the chat row");
    assert_eq!(got.application_id, chat.application_id);
    assert_eq!(got.user_id, chat.user_id);
    assert_eq!(got.source_kind, SourceKind::Agent);
    assert_eq!(got.source, chat.source);
    assert_eq!(got.name.as_deref(), Some("helper"));
    assert_eq!(got.usage.input_tokens, 1200);
    assert_eq!(got.usage.cached_input_tokens, 1000);
    assert_eq!(got.usage.output_tokens, 300);
    assert_eq!(got.cost, Some(0.0042));
    assert_eq!(got.credits_charged, Some(Decimal::new(42, 2)));
    assert_eq!(got.elapsed_ms, 850);
    assert!(got.ok());
    // Stored to the microsecond at worst.
    assert!((got.at - chat.at).num_milliseconds().abs() <= 1);

    let got = find("whisper-1").expect("the transcription row");
    assert_eq!(got.kind, ModelKind::Transcription);
    assert_eq!(got.units, 61);
    assert_eq!(got.cost, None, "an unknown cost stays unknown, not 0");
    assert_eq!(got.credits_charged, None);
    assert_eq!(got.application_id, None);

    let got = find("tts-1").expect("the failed row");
    assert!(!got.ok());
    assert!(
        got.error
            .as_deref()
            .is_some_and(|m| m.contains("the provider refused the key"))
    );
    assert_eq!(got.source_kind, SourceKind::Trigger);
    Ok(())
}

#[tokio::test]
async fn entries_round_trip_on_postgres() -> Result<()> {
    let db = TestDb::new().await?;
    let driver = Arc::new(PgDriver::from_pool(db.pool().clone()));
    let catalog = Arc::new(Catalog::init(driver as Arc<dyn DatabaseDriver>).await?);
    db.on_teardown(catalog.teardown_hook());
    round_trip(&catalog).await?;
    // The four indexes are there, as indexes the catalog reads back.
    let table = catalog.require(LLM_USAGE_TABLE)?;
    let indexes = table
        .constraints
        .iter()
        .filter(|c| matches!(c.kind, sc_catalog::ConstraintKind::Index { .. }))
        .count();
    assert_eq!(indexes, 4, "{:?}", table.constraints);
    Ok(())
}

#[tokio::test]
async fn entries_round_trip_on_sqlite() -> Result<()> {
    let driver: Arc<dyn DatabaseDriver> = Arc::new(SqliteDriver::open_in_memory()?);
    let catalog = Arc::new(Catalog::init(driver).await?);
    let teardown = sc_test_harness::Teardown::new();
    teardown.add(catalog.teardown_hook());
    round_trip(&catalog).await
}

#[tokio::test]
async fn a_catalog_without_the_log_records_nothing() -> Result<()> {
    let driver: Arc<dyn DatabaseDriver> = Arc::new(SqliteDriver::open_in_memory()?);
    let catalog = Arc::new(Catalog::init(driver).await?);
    let teardown = sc_test_harness::Teardown::new();
    teardown.add(catalog.teardown_hook());
    bootstrap_llm_usage(&catalog).await?;
    record(&catalog, two_entries().0);
    flush_usage(&catalog).await;
    assert!(recent_llm_usage(&catalog, 10).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn teardown_ends_the_writer_and_frees_the_catalog() -> Result<()> {
    let driver: Arc<dyn DatabaseDriver> = Arc::new(SqliteDriver::open_in_memory()?);
    let catalog = Arc::new(Catalog::init(driver).await?);
    install_usage_log(&catalog).await?;
    let log = catalog.extension::<UsageLog>().expect("installed");
    catalog.teardown();
    assert!(catalog.extension::<UsageLog>().is_none());
    // The last sender is this one; dropping it closes the queue, and the
    // writer, which holds the catalog only weakly, ends.
    drop(log);
    let weak = Arc::downgrade(&catalog);
    drop(catalog);
    assert!(weak.upgrade().is_none(), "the catalog was freed");
    Ok(())
}

/// Retention (TODO LU1.5): rows older than `llm_usage_retention_days` go, the
/// rest stay; unset is a year; 0 keeps everything.
#[tokio::test]
async fn pruning_keeps_what_the_retention_says() -> Result<()> {
    let driver: Arc<dyn DatabaseDriver> = Arc::new(SqliteDriver::open_in_memory()?);
    let catalog = Arc::new(Catalog::init(driver).await?);
    let teardown = sc_test_harness::Teardown::new();
    teardown.add(catalog.teardown_hook());
    sc_config::bootstrap(&catalog).await?;
    install_usage_log(&catalog).await?;
    let now = chrono::Utc::now();
    let aged = |days: i64| {
        let mut entry = two_entries().0;
        entry.at = now - chrono::Duration::days(days);
        entry.model = format!("{days} days old");
        entry
    };
    for days in [0, 20, 400, 4000] {
        record(&catalog, aged(days));
    }
    flush_usage(&catalog).await;
    let models = |rows: Vec<UsageEntry>| {
        let mut models: Vec<String> = rows.into_iter().map(|r| r.model).collect();
        models.sort();
        models
    };

    // Unset: a year.
    assert_eq!(sc_llm::usage_retention_days(&catalog).await?, Some(365));
    assert_eq!(sc_llm::prune_llm_usage(&catalog, now).await?, 2);
    assert_eq!(
        models(recent_llm_usage(&catalog, 10).await?),
        ["0 days old", "20 days old"]
    );

    // 0: forever, whatever the age.
    sc_config::set_config(&catalog, sc_config::LLM_USAGE_RETENTION_DAYS, 0.into()).await?;
    let much_later = now + chrono::Duration::days(100_000);
    assert_eq!(sc_llm::prune_llm_usage(&catalog, much_later).await?, 0);
    assert_eq!(recent_llm_usage(&catalog, 10).await?.len(), 2);

    // A week: the 20-day-old row goes.
    sc_config::set_config(&catalog, sc_config::LLM_USAGE_RETENTION_DAYS, 7.into()).await?;
    assert_eq!(sc_llm::prune_llm_usage(&catalog, now).await?, 1);
    assert_eq!(
        models(recent_llm_usage(&catalog, 10).await?),
        ["0 days old"]
    );
    Ok(())
}
