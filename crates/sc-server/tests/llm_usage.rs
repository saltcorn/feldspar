//! The LLM usage log as the server sees it (TODO LU1): the LLM translator's
//! calls (LU1.4), and `listLlmUsage` reading it back as totals (LU1.6).

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use rust_decimal::Decimal;
use sc_api::auth::{CSRF_COOKIE, CSRF_HEADER};
use sc_auth::SessionStore;
use sc_llm::{Usage, UsageEntry};
use sc_server::{AppMounts, ServerConfig, admin_handlers, build_router_with_apps};
use sc_test_harness::TestServer;
use serde_json::{Value, json};
use tower::ServiceExt;

use sc_agent::testing::{FakeProvider, Reply};
use sc_catalog::Catalog;
use sc_db::DatabaseDriver;
use sc_db_sqlite::SqliteDriver;
use sc_error::Result;
use sc_i18n::{Locale, Translator};
use sc_llm::{ConnectedModel, ModelKind, Prices, SourceKind};
use uuid::Uuid;

/// A SQLite catalog with the usage log installed, torn down with `teardown`.
async fn logged_catalog(teardown: &sc_test_harness::Teardown) -> Result<Arc<Catalog>> {
    let driver: Arc<dyn DatabaseDriver> = Arc::new(SqliteDriver::open_in_memory()?);
    let catalog = Arc::new(Catalog::init(driver).await?);
    teardown.add(catalog.teardown_hook());
    sc_llm::install_usage_log(&catalog).await?;
    Ok(catalog)
}

#[tokio::test]
async fn each_batch_the_llm_translator_sends_is_in_the_usage_log() -> Result<()> {
    let teardown = sc_test_harness::Teardown::new();
    let catalog = logged_catalog(&teardown).await?;
    let fake = FakeProvider::new([
        Reply::says(r#"{"Add": "Ajouter"}"#),
        Reply::fails("overloaded"),
    ])
    .as_model("translator-model");
    let mut model = ConnectedModel::unconfigured(Arc::new(fake));
    model.provider_name = "openai".into();
    model.prices = Prices {
        input: Some(1.0),
        output: Some(2.0),
        ..Prices::default()
    };
    let (app, user) = (Uuid::new_v4(), Uuid::new_v4());
    let translator =
        sc_server::LlmTranslator::new(model).logged(catalog.clone(), Some(app), Some(user));
    let fr = Locale::parse("fr")?;
    let keys = ["Add".to_owned()];
    let answer = translator
        .translate_batch(&Locale::source(), &fr, &keys)
        .await?;
    assert_eq!(answer["Add"], "Ajouter");
    assert!(
        translator
            .translate_batch(&Locale::source(), &fr, &keys)
            .await
            .is_err()
    );
    sc_llm::flush_usage(&catalog).await;

    let mut rows = sc_llm::recent_llm_usage(&catalog, 10).await?;
    rows.reverse();
    assert_eq!(rows.len(), 2, "{rows:#?}");
    for row in &rows {
        assert_eq!(row.kind, ModelKind::Chat);
        assert_eq!(row.source_kind, SourceKind::Translation);
        assert_eq!(row.provider, "openai");
        assert_eq!(row.model, "translator-model");
        assert_eq!(row.application_id, Some(app));
        assert_eq!(row.user_id, Some(user));
        assert_eq!(row.source.as_deref(), Some("en → fr"));
    }
    assert!(rows[0].ok());
    assert_eq!(rows[0].usage.input_tokens, 10);
    assert_eq!(rows[0].usage.output_tokens, 5);
    // 10 tokens at 1 and 5 at 2, per million.
    assert_eq!(rows[0].cost, Some(20.0 / 1_000_000.0));
    assert!(!rows[1].ok());
    assert!(
        rows[1]
            .error
            .as_deref()
            .is_some_and(|e| e.contains("overloaded"))
    );

    // Unlogged, as the command line builds it: nothing more is written.
    let fake = FakeProvider::new([Reply::says(r#"{"Add": "Ajouter"}"#)]);
    let plain = sc_server::LlmTranslator::new(ConnectedModel::unconfigured(Arc::new(fake)));
    plain.translate_batch(&Locale::source(), &fr, &keys).await?;
    sc_llm::flush_usage(&catalog).await;
    assert_eq!(sc_llm::recent_llm_usage(&catalog, 10).await?.len(), 2);
    Ok(())
}

/// A cookie-jar-carrying client over the router, as the admin SPA is (the one
/// `admin_users_api.rs` uses).
struct Client {
    router: Router,
    cookies: HashMap<String, String>,
}

impl Client {
    async fn send(&mut self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut builder = Request::builder().method(method).uri(path);
        if !self.cookies.is_empty() {
            let cookie_header = self
                .cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ");
            builder = builder.header(header::COOKIE, cookie_header);
        }
        if method != "GET"
            && let Some(csrf) = self.cookies.get(CSRF_COOKIE)
        {
            builder = builder.header(CSRF_HEADER, csrf);
        }
        let request = match body {
            Some(ref b) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(b).unwrap()))
                .unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        };
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        for raw in response.headers().get_all(header::SET_COOKIE) {
            if let Ok(text) = raw.to_str()
                && let Some((name, value)) = text.split(';').next().unwrap_or("").split_once('=')
            {
                if value.is_empty() {
                    self.cookies.remove(name);
                } else {
                    self.cookies.insert(name.to_owned(), value.to_owned());
                }
            }
        }
        let bytes = axum::body::to_bytes(response.into_body(), 256 * 1024)
            .await
            .unwrap();
        let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, value)
    }

    async fn get(&mut self, path: &str) -> Value {
        let (status, body) = self.send("GET", path, None).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        body
    }
}

/// The admin endpoints over a fresh catalog with the usage log installed, the
/// first (admin) user signed in.
async fn admin() -> sc_error::Result<(Client, Arc<Catalog>, sc_test_harness::TestDb)> {
    let TestServer { db, catalog, .. } = TestServer::builder().build().await?;
    sc_auth::bootstrap(&catalog).await?;
    sc_config::bootstrap(&catalog).await?;
    sc_llm::install_usage_log(&catalog).await?;
    let apps = Arc::new(AppMounts::new(catalog.clone()));
    let router = build_router_with_apps(
        &sc_api::admin_endpoints(),
        admin_handlers(catalog.clone(), apps.clone()),
        Arc::new(SessionStore::default()),
        &ServerConfig::default(),
        apps,
    )?;
    let mut client = Client {
        router,
        cookies: HashMap::new(),
    };
    client.send("GET", "/api/auth/status", None).await;
    let (status, _) = client
        .send(
            "POST",
            "/api/first-user",
            Some(json!({ "email": "admin@example.com", "password": "hunter2pass" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    Ok((client, catalog, db))
}

fn chat(model: &str, tokens: u64, cost: Option<f64>) -> UsageEntry {
    let usage = Usage {
        input_tokens: tokens,
        output_tokens: tokens / 10,
        ..Usage::default()
    };
    UsageEntry::of_chat("openai", model, usage, cost, 100, SourceKind::Agent)
}

#[tokio::test]
async fn list_llm_usage_totals_the_log_by_any_grouping() -> sc_error::Result<()> {
    let (mut client, catalog, _db) = admin().await?;
    let (shop, blog) = (Uuid::new_v4(), Uuid::new_v4());
    let user = Uuid::new_v4();
    let day = |d: u32| {
        chrono::NaiveDate::from_ymd_opt(2026, 11, d)
            .and_then(|day| day.and_hms_opt(12, 0, 0))
            .unwrap()
            .and_utc()
    };
    let at = |mut e: UsageEntry, d: u32| {
        e.at = day(d);
        e
    };
    let entries = [
        at(chat("gpt-5", 1000, Some(0.01)), 1)
            .application(Some(shop))
            .user(Some(user)),
        at(chat("gpt-5", 2000, Some(0.02)), 1).application(Some(shop)),
        at(chat("gpt-5-mini", 500, Some(0.001)), 2)
            .application(Some(blog))
            .charged(Some(Decimal::new(25, 1))),
        // A model with no price: the cost of its group is unknown.
        at(chat("local-llama", 800, None), 2).application(Some(blog)),
        // A failure: counted, but not in the cost.
        at(
            UsageEntry::failed(
                "openai",
                "gpt-5",
                ModelKind::Chat,
                30,
                &sc_error::Error::msg("overloaded"),
                SourceKind::Code,
            ),
            3,
        )
        .application(Some(shop)),
    ];
    for entry in entries {
        sc_llm::usage::record(&catalog, entry);
    }
    sc_llm::flush_usage(&catalog).await;

    // One total.
    let all = client.get("/api/llm-usage").await;
    assert_eq!(all.as_array().map(Vec::len), Some(1), "{all}");
    let total = &all[0];
    assert_eq!(total["key"], json!({}));
    assert_eq!(
        (total["calls"].clone(), total["failed"].clone()),
        (json!(5), json!(1))
    );
    assert_eq!(total["input_tokens"], json!(4300));
    assert_eq!(total["units"], json!(0));
    assert_eq!(total["cost"], Value::Null, "one call has no price: {total}");
    assert_eq!(total["unpriced"], json!(1));
    assert_eq!(total["credits_charged"], json!("2.5"));

    // By model: the priced groups have a cost, the unpriced one has none.
    let by_model = client.get("/api/llm-usage?group_by=model").await;
    let models: Vec<&str> = by_model
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["key"]["model"].as_str().unwrap())
        .collect();
    assert_eq!(models, ["gpt-5", "gpt-5-mini", "local-llama"]);
    let cost = |g: &Value| g["cost"].as_f64();
    assert!(
        (cost(&by_model[0]).unwrap() - 0.03).abs() < 1e-12,
        "{by_model}"
    );
    assert_eq!(by_model[0]["calls"], json!(3));
    assert_eq!(by_model[0]["failed"], json!(1));
    assert_eq!(cost(&by_model[2]), None);
    assert_eq!(by_model[2]["unpriced"], json!(1));

    // By day and application, in key order.
    let grouped = client.get("/api/llm-usage?group_by=day,application").await;
    let keys: Vec<Value> = grouped
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["key"].clone())
        .collect();
    assert_eq!(
        keys,
        [
            json!({ "day": "2026-11-01", "application": shop.to_string() }),
            json!({ "day": "2026-11-02", "application": blog.to_string() }),
            json!({ "day": "2026-11-03", "application": shop.to_string() }),
        ]
    );
    // Every other grouping is accepted; a user-less call is a `null` user.
    for group_by in ["provider", "user", "kind", "source_kind", "app"] {
        let groups = client
            .get(&format!("/api/llm-usage?group_by={group_by}"))
            .await;
        assert!(!groups.as_array().unwrap().is_empty(), "{group_by}");
    }
    let by_user = client.get("/api/llm-usage?group_by=user").await;
    assert_eq!(by_user[0]["key"]["user"], Value::Null);
    assert_eq!(by_user[1]["key"]["user"], json!(user.to_string()));
    assert_eq!(by_user[1]["calls"], json!(1));

    // The filters.
    let calls = |v: &Value| v[0]["calls"].as_u64().unwrap_or(0);
    let shop_only = client
        .get(&format!("/api/llm-usage?application={shop}"))
        .await;
    assert_eq!(calls(&shop_only), 3);
    let users = client.get(&format!("/api/llm-usage?user={user}")).await;
    assert_eq!(calls(&users), 1);
    let model = client.get("/api/llm-usage?model=gpt-5-mini").await;
    assert_eq!(calls(&model), 1);
    let code = client.get("/api/llm-usage?source_kind=code").await;
    assert_eq!(calls(&code), 1);
    let embeddings = client.get("/api/llm-usage?kind=embedding").await;
    assert_eq!(embeddings, json!([]), "nothing matches: no group");
    // `from` inclusive, `to` exclusive, a date or an instant.
    let window = client
        .get("/api/llm-usage?from=2026-11-02&to=2026-11-03T00:00:00Z")
        .await;
    assert_eq!(calls(&window), 2);

    // Nonsense is refused, naming what was wrong.
    for bad in ["group_by=month", "from=yesterday", "user=bob", "kind=video"] {
        let (status, body) = client
            .send("GET", &format!("/api/llm-usage?{bad}"), None)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
    }
    Ok(())
}

#[tokio::test]
async fn list_llm_usage_is_for_admins_only() -> sc_error::Result<()> {
    let (mut client, _catalog, _db) = admin().await?;
    let (status, _) = client
        .send(
            "POST",
            "/api/roles",
            Some(json!({ "role": 40, "name": "Staff", "description": "" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, body) = client
        .send(
            "POST",
            "/api/users",
            Some(json!({ "email": "staff@example.com", "password": "staffpass", "role": 40 })),
        )
        .await;
    let id = body["user"]["id"].as_str().unwrap().to_owned();
    let (status, _) = client
        .send("POST", &format!("/api/users/{id}/become"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = client.send("GET", "/api/llm-usage", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // And signed out, nobody.
    client.cookies.clear();
    let (status, _) = client.send("GET", "/api/llm-usage", None).await;
    assert!(
        matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN),
        "{status}"
    );
    Ok(())
}
