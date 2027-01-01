//! `pdf.render` from a **workflow step** and from a **public custom query**
//! (TODO-pdf PD1.6): the two places a body runs that `sc-action-builtins`'
//! `code_pdf.rs` (a trigger) does not reach. Over SQLite, a real local store and
//! a stand-in renderer installed as the catalog's `PdfRenderer`, so what is
//! pinned is that each gets `pdf`, and whom each renders and writes as.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use chrono::Utc;
use lopdf::{Document, Object, dictionary};
use sc_action::{Event, EventKind, Trigger, TriggerBody, TriggerDispatcher, TriggerId};
use sc_agent::{RunState, bootstrap_runs, require_run};
use sc_api::{CustomQuery, Method, QueryLanguage};
use sc_app::{ApiConfig, Application, AssetBundle, CodeFramework, FrameworkRef};
use sc_auth::SessionStore;
use sc_catalog::{Catalog, FileStoreId};
use sc_db::DatabaseDriver;
use sc_db_sqlite::SqliteDriver;
use sc_error::Result;
use sc_expr::{DenoEvaluator, JsEvaluator};
use sc_files::LocalFileStore;
use sc_pdf::{PdfRenderer, RenderJob, RenderSource, Renderer};
use sc_server::{
    AppMounts, MountedApp, ServerConfig, admin_handlers, build_router_with_apps,
    default_js_evaluator, install_triggers,
};
use sc_test_harness::Teardown;
use sc_types::clock::ManualClock;
use sc_types::{Attrs, Role};
use sc_workflow::{
    Next, Step, StepKind, Workflow, bootstrap_run_traces, bootstrap_workflow_versions, run_state,
    save_workflow, start_run,
};
use serde_json::{Value as Json, json};
use tower::ServiceExt;

/// A one-page PDF, as a browser would hand it back.
fn one_page() -> Vec<u8> {
    let mut doc = Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let page = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1,
        }),
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", root);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

#[derive(Default)]
struct Recorder(Mutex<Vec<RenderJob>>);

#[async_trait::async_trait]
impl Renderer for Recorder {
    async fn render(&self, job: RenderJob) -> Result<Vec<u8>> {
        self.0.lock().unwrap().push(job);
        Ok(one_page())
    }
}

struct Env {
    catalog: Arc<Catalog>,
    dir: PathBuf,
    jobs: Arc<Recorder>,
    _teardown: Teardown,
}

impl Drop for Env {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

impl Env {
    fn files(&self) -> PathBuf {
        self.dir.join("files")
    }

    fn html_of(&self, nth: usize) -> String {
        match &self.jobs.0.lock().unwrap()[nth].source {
            RenderSource::Html { html, .. } => html.clone(),
            other => panic!("an HTML render: {other:?}"),
        }
    }

    fn viewer_role(&self, nth: usize) -> Role {
        match &self.jobs.0.lock().unwrap()[nth].source {
            RenderSource::Html { viewer, .. } | RenderSource::App { viewer, .. } => viewer.role,
        }
    }
}

async fn setup(tag: &str) -> Result<Env> {
    let dir = std::env::temp_dir().join(format!(
        "sc-server-code-pdf-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(dir.join("files")).unwrap();
    let driver: Arc<dyn DatabaseDriver> = Arc::new(SqliteDriver::open(dir.join("pdf.db"))?);
    let catalog = Arc::new(Catalog::init(driver).await?);
    let teardown = Teardown::new();
    teardown.add(catalog.teardown_hook());
    sc_auth::bootstrap(&catalog).await?;
    sc_app::bootstrap(&catalog).await?;
    sc_catalog::bootstrap_table_meta(&catalog).await?;
    sc_catalog::bootstrap_field_meta(&catalog).await?;
    sc_catalog::bootstrap_file_stores(&catalog).await?;
    catalog.connect_file_store(Arc::new(LocalFileStore::new("files", dir.join("files"))?))?;
    let jobs = Arc::new(Recorder::default());
    let renderer: Arc<dyn Renderer> = jobs.clone();
    catalog.set_extension(Some(Arc::new(PdfRenderer(renderer))));
    Ok(Env {
        catalog,
        dir,
        jobs,
        _teardown: teardown,
    })
}

fn exists(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.len() > 0)
}

#[tokio::test]
async fn a_workflow_step_renders_with_pdf() -> Result<()> {
    let env = setup("step").await?;
    bootstrap_workflow_versions(&env.catalog).await?;
    bootstrap_run_traces(&env.catalog).await?;
    bootstrap_runs(&env.catalog).await?;
    let registry = sc_action_builtins::builtin_actions()?;
    let evaluator: Arc<dyn JsEvaluator> = Arc::new(DenoEvaluator::new());
    let dispatcher = Arc::new(TriggerDispatcher::new(Arc::new(registry)).with_evaluator(evaluator));

    let trigger = Trigger::with_body(
        TriggerId::new(),
        "minutes",
        EventKind::None,
        TriggerBody::Workflow,
    );
    let code = r#"const made = await pdf.render(html`<h1>Minutes of ${"Trustees <& friends>"}</h1>`, {
                    to: fs("files").open("minutes/12.pdf"), minRole: 40 });
                  return { pages: made.pages, sha256: made.sha256 };"#;
    let configuration: Attrs = [("code".to_owned(), json!(code))].into_iter().collect();
    let workflow = Workflow::of(
        trigger.id,
        1,
        vec![
            Step::new(
                "print",
                StepKind::Action {
                    action: "run_js_code".to_owned(),
                    configuration,
                },
            )
            .then(Next::End),
        ],
    );
    save_workflow(&env.catalog, &workflow, "v1", None).await?;
    let event = Event::new(EventKind::None).caller(
        Role::ADMIN,
        Some(json!({ "id": "admin", "email": "admin@example.com" })),
    );
    let clock = ManualClock::new(Utc::now());
    let run = start_run(
        &env.catalog,
        &dispatcher,
        &clock,
        &trigger,
        &event,
        vec!["minutes".to_owned()],
    )
    .await?;

    let stored = require_run(&env.catalog, run.id).await?;
    assert_eq!(stored.state, RunState::Done, "{:?}", stored.error);
    let state = run_state(&stored)?;
    assert_eq!(state.context()["print"]["pages"], json!(1));
    assert!(exists(&env.files().join("minutes/12.pdf")));
    assert_eq!(
        env.html_of(0),
        "<h1>Minutes of Trustees &lt;&amp; friends&gt;</h1>"
    );
    Ok(())
}

/// A public query that prints a receipt for whoever asks.
fn receipt_app() -> Application {
    let query = CustomQuery::new(
        "receipt",
        Method::Post,
        "/receipt",
        r#"const page = html`<p>Receipt for ${body.name}</p>`;
           // Written at the handle's authority: here the query's own, since what
           // a visitor may see of the store is not the query's rule.
           const to = fs("files").asAdmin().open("receipts/" + body.n + ".pdf");
           const made = await pdf.render(page, { to, minRole: 1 });
           return { pages: made.pages, sha256: made.sha256, meta: await to.meta() };"#,
    )
    .language(QueryLanguage::Javascript)
    .min_role(Role::PUBLIC);
    let mut api = ApiConfig::new("rest", "/api");
    sc_api::set_custom_queries(&mut api.config, &[query]).unwrap();
    Application::new("Shop", "shop", FrameworkRef::new("code"))
        .with_file_store(FileStoreId("files".to_owned()))
        .with_api(api)
}

#[tokio::test]
async fn a_public_query_renders_as_its_visitor_and_writes_at_its_handles_authority() -> Result<()> {
    let env = setup("query").await?;
    let catalog = env.catalog.clone();
    let evaluator = default_js_evaluator();
    let agents = sc_server::install_agents(&catalog).await?;
    let models = sc_server::install_models(&catalog, sc_model::DEFAULT_MAX_ROWS).await?;
    let dispatcher = install_triggers(&catalog, evaluator.clone(), &agents, &models).await?;
    let apps = Arc::new(
        AppMounts::new(catalog.clone())
            .with_evaluator(evaluator)
            .with_triggers(dispatcher),
    );
    let framework = Arc::new(CodeFramework::new(
        "code",
        AssetBundle::new().with("index.html", "<!doctype html>"),
    ));
    apps.mount(MountedApp::new_with(
        receipt_app(),
        framework,
        &catalog,
        apps.evaluator(),
        apps.triggers(),
    )?)?;
    let config = ServerConfig {
        base_domain: Some("example.com".to_owned()),
        ..ServerConfig::default()
    };
    let router = build_router_with_apps(
        &sc_api::admin_endpoints(),
        admin_handlers(catalog.clone(), apps.clone()),
        Arc::new(SessionStore::default()),
        &config,
        apps,
    )?;

    let response = router
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/receipt")
                .header(header::HOST, "shop.example.com")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::to_vec(&json!({ "n": 7, "name": "Ada <script>" })).unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body: Json = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap_or(Json::Null);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["pages"], json!(1));
    assert_eq!(body["meta"]["minRole"], json!(1));
    assert!(exists(&env.files().join("receipts/7.pdf")));
    assert_eq!(env.html_of(0), "<p>Receipt for Ada &lt;script&gt;</p>");
    // The page is printed as the visitor who asked.
    assert_eq!(env.viewer_role(0), Role::PUBLIC);
    Ok(())
}

/// `make_pdf` from a button (TODO-pdf PD5.2): a trigger run through an
/// application is handed no file routes, and finds them through the lookup
/// `AppMounts::new` installs — the stored application's, read when it runs —
/// so its `then: open` answers the URL the application serves the file at.
#[tokio::test]
async fn a_make_pdf_button_is_sent_to_the_file_where_its_application_serves_it() -> Result<()> {
    use sc_action::save_trigger;
    use sc_app::StaticDir;
    use sc_catalog::{AdminPrincipal, Authority, CallingApp, Origin};

    let env = setup("button").await?;
    let catalog = env.catalog.clone();
    let evaluator = default_js_evaluator();
    let agents = sc_server::install_agents(&catalog).await?;
    let models = sc_server::install_models(&catalog, sc_model::DEFAULT_MAX_ROWS).await?;
    let dispatcher = install_triggers(&catalog, evaluator.clone(), &agents, &models).await?;
    // What installs the lookup: the server's registry of applications.
    let _apps = AppMounts::new(catalog.clone());
    let mut app = Application::new(
        "Minutes",
        "minutes",
        FrameworkRef::new("code")
            .with("store", "files")
            .with("source", "web")
            .with("output", "web/dist")
            .with("command", "sh build.sh"),
    )
    .with_file_store(FileStoreId("files".to_owned()));
    app.static_dirs.push(StaticDir::new(
        "/papers",
        FileStoreId("files".to_owned()),
        "minutes",
    ));
    let app = sc_app::save_application(&catalog, &app).await?;

    let config: Attrs = [
        (
            "html",
            json!("<h1>Minutes of meeting {{ payload.id }}</h1>"),
        ),
        ("store", json!("files")),
        ("file", json!("minutes/{{ payload.id }}.pdf")),
        ("then", json!("open")),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    let trigger = Trigger::new("SaveAsPdf", EventKind::None, "make_pdf").with_configuration(config);
    save_trigger(&catalog, &dispatcher.registry(), &trigger).await?;
    dispatcher.reload(&catalog).await?;

    let through = |app: Option<uuid::Uuid>| Origin {
        app: app.map(|id| CallingApp {
            id,
            url: "https://minutes.example.com".to_owned(),
            scheme: None,
        }),
        ..Origin::default()
    };
    let admin = AdminPrincipal::vouched(Some(json!({ "id": "1" })), "a test presses the button")
        .from_origin(through(Some(app.id.0)));
    let answer = dispatcher
        .run_trigger(
            &catalog,
            "SaveAsPdf",
            json!({ "id": 3 }),
            Authority::caller(admin.principal()),
        )
        .await?;
    assert_eq!(answer["goto"], json!("/papers/3.pdf"), "{answer}");
    assert_eq!(answer["target"], json!("_blank"), "{answer}");
    assert_eq!(
        answer["file"],
        json!({ "store": "files", "path": "minutes/3.pdf" })
    );
    assert!(exists(&env.files().join("minutes/3.pdf")));
    assert_eq!(env.html_of(0), "<h1>Minutes of meeting 3</h1>");

    // Pressed from nowhere (the admin's Run), there is no URL: refused before
    // anything is printed.
    let nowhere = AdminPrincipal::vouched(Some(json!({ "id": "1" })), "a test runs it");
    let err = dispatcher
        .run_trigger(
            &catalog,
            "SaveAsPdf",
            json!({ "id": 4 }),
            Authority::caller(nowhere.principal()),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("`then`"), "{err}");
    assert!(!exists(&env.files().join("minutes/4.pdf")));
    assert_eq!(env.jobs.0.lock().unwrap().len(), 1);
    Ok(())
}
