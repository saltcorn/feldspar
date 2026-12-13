//! The bundled **visits** module's beacons, on a running server (TODO-web-analytics WA2.4–WA2.6,
//! WA2.8–WA2.12), on Postgres and on SQLite.
//!
//! The page script's beacons reach `POST /_feldspar/hooks/visits/e` on the application's own host.
//! What this side shows, beyond the module's Node tests:
//! - the first page view of a new visitor is stored under the visitor id the answer's cookie sets
//!   (`req.newVisitor`), and the next, carrying that cookie, is in the same session — the module's
//!   timestamp comparisons hold on both databases;
//! - engagement and events land on the page view;
//! - an application that has not switched the page script on (`req.app.scripts`), and an `Origin`
//!   that is not the application's, are refused with `204` and nothing stored;
//! - an `opt_in` visitor is counted cookieless with no click id, and accepting sets the consent
//!   cookie and the visitor cookie and stores the landing page's click ids;
//! - the journey of WA2.12 ([`journeys_across_applications`]): the page scripts on the pages and
//!   served; the card's warnings; an ad click landing on one application and a sign-up in another
//!   under the base domain as one visitor and one session whose source is the campaign; the region
//!   from a trusted header, a GeoIP file, the time zone and the unknown-region default; an
//!   `opt_out` visitor with Global Privacy Control; a host the cookie does not reach joined by
//!   `_vs`; the banner's choice as a base-domain cookie; and the retention service's salts;
//! - conversions (WA3.1–WA3.4, [`conversions_from_an_order`]): an order inserted by a visitor who
//!   landed from a Google and a Meta ad, recorded by Record conversion from its insert trigger,
//!   attributed to both clicks and queued for each mapped destination, once; and a page's
//!   `track("purchase")` recorded from the browser;
//! - Meta (WA4, [`meta_takes_a_conversion`]): an order and a funnel event sent by the running
//!   service to a fake Graph endpoint, a test conversion, and the destinations page.
//! - Google (WA5, [`google_takes_a_conversion`]): an order sent to a fake Google, its result asked
//!   for later.
//!
//! The browser side of the page scripts (`v`, the banner) is tested in `plugins/visits/test/`
//! against a fake page whose beacons this same webhook answers. [`benchmark_page_views`] measures
//! sustained page views through one worker, and is run by hand (`--ignored`).
//!
//! Needs `npm`, which installs the module, and skips without it.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(
    clippy::disallowed_methods,
    reason = "test code: it drives its own servers and a Node helper; the replacements are for production paths"
)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::http::StatusCode;
use sc_action::TriggerDispatcher;
use sc_app::{Application, AssetBundle, CodeFramework, FrameworkRef};
use sc_auth::SessionStore;
use sc_catalog::{Authority, Catalog};
use sc_db::DatabaseDriver;
use sc_server::{
    AppMounts, ModuleServices, MountedApp, ServerConfig, admin_handlers, build_router_with_apps,
    default_js_evaluator, install_agents, install_triggers,
};
use sc_test_harness::{Teardown, TestDb};
use sc_types::Attrs;
use serde_json::{Value, json};

use crate::payments_module::{Answer, have_npm, keep, send};

const SHOP: &str = "shop.example.com";
const BLOG: &str = "blog.example.com";
const HOOK: &str = "/_feldspar/hooks/visits/e";
const UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) \
                  Chrome/131.0 Safari/537.36";

pub enum Backend {
    Postgres,
    Sqlite,
}

pub struct Server {
    router: Router,
    /// The admin's cookies.
    admin: HashMap<String, String>,
    pub catalog: Arc<Catalog>,
    dispatcher: Arc<TriggerDispatcher>,
    root: PathBuf,
    modules: Arc<ModuleServices>,
    apps: Arc<AppMounts>,
    _teardown: Teardown,
    _db: Option<TestDb>,
    _registries: tokio::sync::RwLockReadGuard<'static, ()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Server {
    /// A table's rows, read as the module's admin would.
    pub async fn rows(&self, table: &str) -> Vec<Value> {
        let rows = self
            .dispatcher
            .run_code(
                &self.catalog,
                "run_js_code",
                "read",
                &format!("return await db.{table}.orderBy(\"id\").rows();"),
                Attrs::new(),
                Authority::system("test"),
                None,
                None,
            )
            .await
            .unwrap_or_else(|e| panic!("reading {table}: {e}"));
        rows.as_array().cloned().unwrap_or_default()
    }

    /// Start the installed modules' services, as `serve` does.
    pub async fn start_services(&self) {
        self.modules.start_services().await;
    }

    /// Run a code body as the system, and answer what it returns.
    pub async fn code(&self, body: &str) -> Value {
        self.dispatcher
            .run_code(
                &self.catalog,
                "run_js_code",
                "test",
                body,
                Attrs::new(),
                Authority::system("test"),
                None,
                None,
            )
            .await
            .unwrap_or_else(|e| panic!("running {body}: {e}"))
    }

    /// A table's rows once there are at least `n`, or as they are after ten seconds: what a
    /// trigger run after the write that raised it has done.
    async fn rows_eventually(&self, table: &str, n: usize) -> Vec<Value> {
        let mut rows = Vec::new();
        for _ in 0..200 {
            rows = self.rows(table).await;
            if rows.len() >= n {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        rows
    }

    /// A REST call to the shop's API from a browser, with its CSRF pair and, or not, a visitor
    /// cookie.
    async fn rest(&self, method: &str, path: &str, visitor: Option<&str>, body: Value) -> Answer {
        use sc_api::auth::{CSRF_COOKIE, CSRF_HEADER};
        let mut cookies = HashMap::from([(CSRF_COOKIE.to_owned(), "tok".to_owned())]);
        if let Some(id) = visitor {
            cookies.insert("sc_visitor".to_owned(), id.to_owned());
        }
        self.from(
            method,
            SHOP,
            path,
            &cookies,
            &[(CSRF_HEADER, "tok"), ("content-type", "application/json")],
            serde_json::to_vec(&body).unwrap(),
            None,
        )
        .await
    }

    /// An admin API call.
    pub async fn admin(&self, method: &str, path: &str, body: Option<Value>) -> Answer {
        send(
            &self.router,
            method,
            None,
            path,
            &self.admin,
            &[("content-type", "application/json")],
            body.map(|b| serde_json::to_vec(&b).unwrap())
                .unwrap_or_default(),
        )
        .await
    }

    /// Save settings, as Settings does.
    async fn settings(&self, values: Value) {
        let saved = self
            .admin("POST", "/api/settings", Some(json!({ "values": values })))
            .await;
        assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
    }

    /// The visits module's card on the Modules tab.
    async fn card(&self) -> Value {
        let listed = self.admin("GET", "/api/modules", None).await;
        assert_eq!(listed.status, StatusCode::OK, "{}", listed.text);
        listed.json()["modules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == "@feldspar/visits")
            .cloned()
            .expect("the visits card")
    }

    /// One request from a browser behind `peer` (the trusted proxy is `127.0.0.1`).
    #[allow(clippy::too_many_arguments)]
    async fn from(
        &self,
        method: &str,
        host: &str,
        path: &str,
        cookies: &HashMap<String, String>,
        headers: &[(&str, &str)],
        body: Vec<u8>,
        peer: Option<&str>,
    ) -> Answer {
        use tower::ServiceExt;
        let mut builder = axum::http::Request::builder()
            .method(method)
            .uri(path)
            .header(axum::http::header::HOST, host);
        if !cookies.is_empty() {
            let jar = cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ");
            builder = builder.header(axum::http::header::COOKIE, jar);
        }
        for (k, v) in headers {
            builder = builder.header(*k, *v);
        }
        let mut request = builder.body(axum::body::Body::from(body)).unwrap();
        if let Some(peer) = peer {
            let addr: std::net::SocketAddr = format!("{peer}:4711").parse().unwrap();
            request
                .extensions_mut()
                .insert(axum::extract::ConnectInfo(addr));
        }
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
            .await
            .unwrap();
        Answer {
            status,
            headers,
            text: String::from_utf8_lossy(&bytes).into_owned(),
        }
    }

    /// A beacon from a browser on `host` behind `peer`, with extra headers (a CDN's location,
    /// `Sec-GPC`).
    async fn beacon_from(
        &self,
        host: &str,
        cookies: &HashMap<String, String>,
        headers: &[(&str, &str)],
        peer: Option<&str>,
        body: Value,
    ) -> Answer {
        let origin = format!("http://{host}");
        let mut all = vec![
            ("content-type", "text/plain;charset=UTF-8"),
            ("origin", origin.as_str()),
            ("user-agent", UA),
        ];
        all.extend_from_slice(headers);
        self.from(
            "POST",
            host,
            HOOK,
            cookies,
            &all,
            serde_json::to_vec(&body).unwrap(),
            peer,
        )
        .await
    }

    /// One beacon, as the page script on `host` sends it.
    async fn beacon(
        &self,
        host: &str,
        origin: &str,
        cookies: &HashMap<String, String>,
        body: Value,
    ) -> Answer {
        send(
            &self.router,
            "POST",
            Some(host),
            HOOK,
            cookies,
            &[
                ("content-type", "text/plain;charset=UTF-8"),
                ("origin", origin),
                ("user-agent", UA),
            ],
            serde_json::to_vec(&body).unwrap(),
        )
        .await
    }
}

/// A server with the module installed and `apps` saved and mounted, each with the page scripts
/// it names switched on (`v`, `consent`). The loopback address is a trusted proxy.
pub async fn setup(
    backend: Backend,
    tag: &str,
    apps_with: &[(&str, &[&str])],
) -> sc_error::Result<Server> {
    setup_with(backend, tag, apps_with, false).await
}

/// [`setup`], and with `orders`, the shop's `orders` table (WA3.7: a `visitor` field with default
/// `visitor()`), which anyone may write and every application serves over REST at `/api`.
#[allow(clippy::too_many_lines)]
async fn setup_with(
    backend: Backend,
    tag: &str,
    apps_with: &[(&str, &[&str])],
    orders: bool,
) -> sc_error::Result<Server> {
    let root = std::env::temp_dir().join(format!("sc-visits-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let teardown = Teardown::new();
    let (catalog, db) = match backend {
        Backend::Postgres => {
            let db = TestDb::new().await?;
            let driver = Arc::new(sc_db_postgres::PgDriver::from_pool(db.pool().clone()));
            let catalog = Arc::new(Catalog::init(driver as Arc<dyn DatabaseDriver>).await?);
            db.on_teardown(catalog.teardown_hook());
            (catalog, Some(db))
        }
        Backend::Sqlite => {
            let driver = Arc::new(sc_db_sqlite::SqliteDriver::open(root.join("visits.db"))?);
            let catalog = Arc::new(Catalog::init(driver as Arc<dyn DatabaseDriver>).await?);
            teardown.add(catalog.teardown_hook());
            (catalog, None)
        }
    };
    sc_auth::bootstrap(&catalog).await?;
    sc_app::bootstrap(&catalog).await?;
    sc_catalog::bootstrap_table_meta(&catalog).await?;
    sc_catalog::bootstrap_field_meta(&catalog).await?;
    sc_catalog::bootstrap_file_stores(&catalog).await?;
    sc_config::bootstrap(&catalog).await?;
    let agents = install_agents(&catalog).await?;
    let models = sc_server::install_models(&catalog, sc_model::DEFAULT_MAX_ROWS).await?;
    let evaluator = default_js_evaluator();
    let dispatcher = install_triggers(&catalog, evaluator.clone(), &agents, &models).await?;
    let registries = crate::module_registries().read().await;
    let modules = ModuleServices::install(
        &catalog,
        &dispatcher,
        &agents,
        &models,
        Some(root.join("modules")),
        None,
        1,
        sc_server::default_python_adapter(),
        None,
    )
    .await?;
    let apps = Arc::new(
        AppMounts::new(catalog.clone())
            .with_evaluator(evaluator)
            .with_triggers(dispatcher.clone())
            .with_agents(agents)
            .with_modules(modules.clone()),
    );
    let config = ServerConfig {
        base_domain: Some("example.com".to_owned()),
        trusted_proxies: sc_ratelimit::TrustedProxies::parse("127.0.0.1").unwrap(),
        ..ServerConfig::default()
    };
    let router = build_router_with_apps(
        &sc_api::admin_endpoints(),
        admin_handlers(catalog.clone(), apps.clone()),
        Arc::new(SessionStore::default()),
        &config,
        apps.clone(),
    )?;

    // The admin installs the bundled module from the Modules tab.
    let mut admin = HashMap::new();
    let primed = send(
        &router,
        "GET",
        None,
        "/api/auth/status",
        &admin,
        &[],
        Vec::new(),
    )
    .await;
    keep(&mut admin, &primed);
    let first = send(
        &router,
        "POST",
        None,
        "/api/first-user",
        &admin,
        &[("content-type", "application/json")],
        serde_json::to_vec(&json!({ "email": "admin@example.com", "password": "hunter2pass" }))
            .unwrap(),
    )
    .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.text);
    keep(&mut admin, &first);
    let installed = send(
        &router,
        "POST",
        None,
        "/api/modules",
        &admin,
        &[("content-type", "application/json")],
        serde_json::to_vec(&json!({ "source": "bundled", "location": "visits" })).unwrap(),
    )
    .await;
    assert_eq!(installed.status, StatusCode::CREATED, "{}", installed.text);

    if orders {
        use sc_api::schema_edit::{self, ApplyOptions, FieldSpec, Operation, TableSettings};
        let field = |name: &str, type_name: &str| FieldSpec {
            name: name.into(),
            type_name: type_name.into(),
            ..FieldSpec::default()
        };
        schema_edit::apply(
            &catalog,
            &[Operation::CreateTable {
                name: "orders".into(),
                database: String::new(),
                settings: TableSettings {
                    min_role_read: Some(sc_types::Role::PUBLIC),
                    min_role_write: Some(sc_types::Role::PUBLIC),
                    ..TableSettings::default()
                },
                fields: vec![
                    FieldSpec {
                        primary_key: true,
                        ..field("id", "int")
                    },
                    field("total", "float"),
                    field("currency", "text"),
                    field("email", "text"),
                    field("customer", "text"),
                    field("status", "text"),
                    FieldSpec {
                        default_expression: Some("visitor()".into()),
                        ..field("visitor", "text")
                    },
                ],
            }],
            &ApplyOptions::default(),
        )
        .await?;
    }

    // Saved, so the module's card sees which applications switched a script on, and mounted.
    for (name, scripts) in apps_with {
        let keys: Vec<String> = scripts
            .iter()
            .map(|s| format!("@feldspar/visits:{s}"))
            .collect();
        // The settings a saved `code` application's framework needs; its files are mounted below.
        let framework = FrameworkRef::new("code")
            .with("store", "site")
            .with("output", "dist")
            .with("command", "npm run build");
        let mut app = Application::new(*name, *name, framework)
            .attribute(sc_app::PAGE_SCRIPTS_ATTRIBUTE, json!(keys));
        if orders {
            app = app
                .with_table("orders".to_owned())
                .with_api(sc_app::ApiConfig::new("rest", "/api"));
        }
        let app = sc_app::save_application(&catalog, &app).await?;
        apps.mount(MountedApp::new_with(
            app,
            Arc::new(CodeFramework::new(
                "code",
                AssetBundle::new().with(
                    "index.html",
                    "<!doctype html><html><head><title>Hi</title></head><body><h1>Hi</h1></body></html>",
                ),
            )),
            &catalog,
            apps.evaluator(),
            apps.triggers(),
        )?)?;
    }
    Ok(Server {
        router,
        admin,
        catalog,
        dispatcher,
        root,
        modules,
        apps,
        _teardown: teardown,
        _db: db,
        _registries: registries,
    })
}

/// TODO-web-analytics WA9.1–WA9.4: a server-rendered site, whose body asks in the words of the Astro
/// module's runtime, with the visits module's answers:
/// - a visitor the server cannot locate may not be identified on their first page, nor may one who
///   refused; one who accepted may, and so may one whose last page view said where they were;
/// - a crawler and an excluded path are not counted;
/// - a goal is an event of the visitor's, and a conversion once, whether the page or the order's row
///   came first;
/// - with the page script off, the module has no say.
async fn a_page_obeys_the_visitors_choice(backend: Backend, tag: &str) {
    let server = setup(backend, tag, &[]).await.unwrap();
    let id = server.card().await["id"].as_str().unwrap().to_owned();
    let saved = server
        .admin(
            "PUT",
            &format!("/api/modules/{id}"),
            Some(json!({ "configuration": { "exclude_paths": "/admin/*" } })),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
    let entry = r#"
if (request.mode === "prerender-list") return { paths: [], refresh: [] };
const ask = (what, more) => db.__scSend({ op: "visitor", what, path: request.path, ...more });
const said = request.path === "/buy"
  ? await ask("event", { name: "purchase", props: { order: 41, value: 30, currency: "EUR" }, browser: false })
  : await ask("check");
return { status: 200, cache: false, visitor: Boolean(said && said.identify),
         headers: [["content-type", "application/json"]], body: JSON.stringify(said) };
"#;
    for (name, scripts) in [("land", json!(["@feldspar/visits:v"])), ("off", json!([]))] {
        let spec = sc_app::BuildSpec {
            command: "npm".to_owned(),
            args: Vec::new(),
            source_dir: "site".to_owned(),
            output_dir: "site/dist".to_owned(),
            install: None,
            server_entry: Some("_server/entry.js".to_owned()),
        };
        let app = Application::new(name, name, FrameworkRef::new("astro"))
            .attribute(sc_app::PAGE_SCRIPTS_ATTRIBUTE, scripts);
        let framework = sc_app::mount_code_framework(
            &app,
            AssetBundle::new().with("_server/entry.js", entry),
            spec,
            Some(server.dispatcher.clone()),
        )
        .unwrap();
        server
            .apps
            .mount(
                MountedApp::new_with(
                    app,
                    framework,
                    &server.catalog,
                    server.apps.evaluator(),
                    server.apps.triggers(),
                )
                .unwrap(),
            )
            .unwrap();
    }
    let land = "land.example.com";
    let ask = async |host: &str, path: &str, cookies: &HashMap<String, String>, ua: &str| {
        let answer = server
            .from(
                "GET",
                host,
                path,
                cookies,
                &[("user-agent", ua)],
                Vec::new(),
                None,
            )
            .await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
        answer
    };
    let jar = |pairs: &[(&str, &str)]| -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    };
    let counted = json!({ "count": true, "identify": false });
    let yes = json!({ "count": true, "identify": true });
    let no = json!({ "count": false, "identify": false });

    let first = ask(land, "/", &HashMap::new(), UA).await;
    assert_eq!(first.json(), counted, "nobody knows where they are");
    assert_eq!(set_cookie(&first, "sc_visitor"), None);
    let refused = ask(land, "/", &jar(&[("vc_consent", "a0d0")]), UA).await;
    assert_eq!(refused.json(), counted);
    assert_eq!(set_cookie(&refused, "sc_visitor"), None);
    let accepted = ask(land, "/", &jar(&[("vc_consent", "a1d0")]), UA).await;
    assert_eq!(accepted.json(), yes);
    assert!(set_cookie(&accepted, "sc_visitor").is_some());
    let robot = ask(
        land,
        "/",
        &jar(&[("vc_consent", "a1d1")]),
        "Mozilla/5.0 (compatible; Googlebot/2.1)",
    )
    .await;
    assert_eq!(robot.json(), no);
    let excluded = ask(land, "/admin/x", &jar(&[("vc_consent", "a1d1")]), UA).await;
    assert_eq!(excluded.json(), no);
    let off = ask("off.example.com", "/", &HashMap::new(), UA).await;
    assert_eq!(off.json(), Value::Null, "the page script is off");

    // The browser's time zone, with the first beacon, says where they are.
    let origin = format!("http://{land}");
    let beacon = server
        .beacon(
            land,
            &origin,
            &HashMap::new(),
            view(
                "pv-wa9-0001",
                &format!("{origin}/"),
                json!({ "tz": "Asia/Tokyo" }),
            ),
        )
        .await;
    assert_eq!(beacon.status, StatusCode::OK, "{}", beacon.text);
    let id = set_cookie(&beacon, "sc_visitor").expect("a visitor cookie");
    let known = jar(&[("sc_visitor", id.as_str())]);
    assert_eq!(ask(land, "/", &known, UA).await.json(), yes);

    // A goal with its order, then the order's row: one conversion.
    assert_eq!(ask(land, "/buy", &known, UA).await.json(), json!(true));
    let events = server.rows("vc_events").await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["name"], "purchase");
    assert_eq!(events[0]["visitor"], json!(id));
    assert_eq!(events[0]["pageview"], "pv-wa9-0001");
    ask(land, "/buy", &known, UA).await;
    let conversions = server.rows("vc_conversions").await;
    assert_eq!(conversions.len(), 1, "{conversions:?}");
    assert_eq!(conversions[0]["order_ref"], "41");
    assert_eq!(conversions[0]["via"], "server");
    assert_eq!(conversions[0]["visitor"], json!(id));

    // Off: nothing is announced to anybody.
    ask("off.example.com", "/buy", &known, UA).await;
    assert_eq!(server.rows("vc_events").await.len(), 2);
}

#[tokio::test]
async fn a_page_obeys_the_visitors_choice_on_postgres() {
    if !have_npm() {
        eprintln!("skipped: npm is not on the PATH");
        return;
    }
    a_page_obeys_the_visitors_choice(Backend::Postgres, "page-pg").await;
}

#[tokio::test]
async fn a_page_obeys_the_visitors_choice_on_sqlite() {
    if !have_npm() {
        eprintln!("skipped: npm is not on the PATH");
        return;
    }
    a_page_obeys_the_visitors_choice(Backend::Sqlite, "page-sqlite").await;
}

/// TODO-web-analytics WA9.5–WA9.9: an A/B test on an Astro site whose goal is a conversion.
/// - an order in the shop, another application, counts for the variant its visitor saw;
/// - a sale before the exposure, outside the window, retracted, of another name or a funnel event
///   does not, and several by one visitor count once;
/// - visitors who have not settled are left out;
/// - a goal of the site's own wins over a conversion of that name, unless `conversion:` was written;
/// - counts are kept for a minute; a site without the page script, or an unknown name, gets none;
/// - the Astro module's time limit is off, and deletes old exposures once set.
#[allow(clippy::too_many_lines)]
async fn a_sale_is_a_tests_goal(backend: Backend, tag: &str) {
    let server = setup_with(backend, tag, &[("shop", &["v"])], true)
        .await
        .unwrap();
    server.modules.start_services().await;
    let installed = server
        .admin(
            "POST",
            "/api/modules",
            Some(json!({ "source": "bundled", "location": "astro" })),
        )
        .await;
    assert_eq!(installed.status, StatusCode::CREATED, "{}", installed.text);
    let entry = r#"
if (request.mode === "prerender-list") return { paths: [], refresh: [] };
const [, experiment, goal, window, settle] = request.path.split("/");
const DAY = 86400000;
const said = await db.__scSend({ op: "visitor", what: "conversions", experiment,
  goal: goal.replace("conversion.", ""), explicit: goal.startsWith("conversion."),
  window_ms: Number(window) * DAY, settle_ms: Number(settle) * DAY });
return { status: 200, cache: false, headers: [["content-type", "application/json"]],
         body: JSON.stringify(said) };
"#;
    for (name, scripts) in [("land", json!(["@feldspar/visits:v"])), ("off", json!([]))] {
        let spec = sc_app::BuildSpec {
            command: "npm".to_owned(),
            args: Vec::new(),
            source_dir: "site".to_owned(),
            output_dir: "site/dist".to_owned(),
            install: None,
            server_entry: Some("_server/entry.js".to_owned()),
        };
        let app = Application::new(name, name, FrameworkRef::new("astro"))
            .attribute(sc_app::PAGE_SCRIPTS_ATTRIBUTE, scripts);
        let framework = sc_app::mount_code_framework(
            &app,
            AssetBundle::new().with("_server/entry.js", entry),
            spec,
            Some(server.dispatcher.clone()),
        )
        .unwrap();
        server
            .apps
            .mount(
                MountedApp::new_with(
                    app,
                    framework,
                    &server.catalog,
                    server.apps.evaluator(),
                    server.apps.triggers(),
                )
                .unwrap(),
            )
            .unwrap();
    }
    let counts = async |host: &str, path: &str| -> Value {
        let answer = server
            .from(
                "GET",
                host,
                path,
                &HashMap::new(),
                &[("user-agent", UA)],
                Vec::new(),
                None,
            )
            .await;
        assert_eq!(answer.status, StatusCode::OK, "{path}: {}", answer.text);
        answer.json()
    };
    let land = "land.example.com";

    // Nothing of that name yet: the page is left to its own goals.
    assert_eq!(counts(land, "/hero/purchase/7/0").await, Value::Null);

    // A visitor the shop knows, who saw variant `b` on the Astro site ten days ago, orders.
    let origin = format!("http://{SHOP}");
    let landed = server
        .beacon(
            SHOP,
            &origin,
            &HashMap::new(),
            view(
                "pv-wa95-001",
                &format!("{origin}/"),
                json!({ "tz": "Asia/Tokyo" }),
            ),
        )
        .await;
    let visitor = set_cookie(&landed, "sc_visitor").expect("the visitor cookie");
    let trigger = sc_action::Trigger::new(
        "a purchase",
        sc_action::EventKind::Insert,
        "record_conversion",
    )
    .on("orders")
    .config("name", "purchase")
    .config("value", "total")
    .config("currency", "currency")
    .config("order_ref", "id");
    sc_action::save_trigger(&server.catalog, &server.dispatcher.registry(), &trigger)
        .await
        .unwrap();
    server.dispatcher.reload(&server.catalog).await.unwrap();
    let ordered = server
        .rest(
            "POST",
            "/api/orders",
            Some(&visitor),
            json!({ "total": 49.9, "currency": "EUR" }),
        )
        .await;
    assert!(ordered.status.is_success(), "{}", ordered.text);
    assert_eq!(server.rows_eventually("vc_conversions", 1).await.len(), 1);

    server
        .code(&format!(
            r#"
const ago = (days) => new Date(Date.now() - days * 86400000).toISOString();
const see = (variant, visitor, days, experiment = "hero", site = "land") =>
  db.astro_exposures.insert({{ site, experiment, variant, visitor, path: "/", converted: 0, created_at: ago(days) }});
const buy = (visitor, days, more = {{}}) =>
  db.vc_conversions.insert({{ name: "purchase", visitor, order_ref: visitor + days, created_at: ago(days), ...more }});
await see("b", {visitor:?}, 10);
await see("a", "before", 10);      await buy("before", 11);
await see("a", "retracted", 10);   await buy("retracted", 9, {{ retracted_at: ago(1) }});
await see("a", "funnel", 10);      await buy("funnel", 9, {{ kind: "event" }});
await see("a", "other", 10);       await buy("other", 9, {{ name: "lead" }});
await see("a", "nobody", 10);
await see("b", "late", 10);        await buy("late", 2);
await see("b", "twice", 10);       await buy("twice", 9); await buy("twice", 8);
await see("b", "fresh", 1);        await buy("fresh", 0.5);
await see("b", "elsewhere", 10, "other-test"); await buy("elsewhere", 9);
await see("b", "elsewhere", 10, "hero", "another-site");
return null;"#
        ))
        .await;

    // Asked a minute ago, it was not a conversion, and that is kept; with other periods it is.
    assert_eq!(counts(land, "/hero/purchase/7/0").await, Value::Null);
    let arms = |a: (i64, i64), b: (i64, i64)| {
        json!({ "a": { "exposures": a.0, "conversions": a.1 },
                "b": { "exposures": b.0, "conversions": b.1 } })
    };
    // Within 30 days: the shop's order, `late`, `twice` (once) and `fresh`.
    assert_eq!(
        counts(land, "/hero/purchase/30/0").await,
        arms((5, 0), (4, 4))
    );
    // Within 9 days `late` (8 days after) counts; the order (10 days after) does not.
    assert_eq!(
        counts(land, "/hero/purchase/9/0").await,
        arms((5, 0), (4, 3))
    );
    assert_eq!(
        counts(land, "/hero/purchase/5/0").await,
        arms((5, 0), (4, 2))
    );
    // Settled for 7 days: `fresh` is neither shown nor sold to.
    assert_eq!(
        counts(land, "/hero/purchase/5/7").await,
        arms((5, 0), (3, 1))
    );
    assert_eq!(counts(land, "/hero/purchase/5/60").await, json!({}));
    assert_eq!(counts(land, "/hero/nothing/5/7").await, Value::Null);
    assert_eq!(
        counts("off.example.com", "/hero/conversion.purchase/5/7").await,
        Value::Null,
        "the page script is off"
    );

    // The sale is refunded: kept for the minute, gone from counts made after it.
    server
        .code(r#"await db.vc_conversions.where({ visitor: "twice" }).update({ retracted_at: new Date().toISOString() }); return null;"#)
        .await;
    assert_eq!(
        counts(land, "/hero/purchase/5/7").await,
        arms((5, 0), (3, 1)),
        "kept"
    );
    assert_eq!(
        counts(land, "/hero/purchase/5/8").await,
        arms((5, 0), (3, 0))
    );

    // The site gets a goal called purchase.
    server
        .code(r#"await db.astro_conversions.insert({ site: "land", goal: "purchase", visitor: "late", created_at: new Date().toISOString() }); return null;"#)
        .await;
    assert_eq!(counts(land, "/hero/purchase/29/0").await, Value::Null);
    assert_eq!(
        counts(land, "/hero/conversion.purchase/29/0").await,
        arms((5, 0), (4, 3))
    );

    // The time limit: off until it is set, then the old go, with nothing else of the test.
    let module = installed.json()["id"].as_str().unwrap().to_owned();
    server
        .code(
            r#"
const ago = (days) => new Date(Date.now() - days * 86400000).toISOString();
await db.astro_exposures.insert({ site: "land", experiment: "hero", variant: "a", visitor: "ancient", path: "/", converted: 1, created_at: ago(50) });
await db.astro_conversions.insert({ site: "land", experiment: "hero", variant: "a", goal: "signup", visitor: "ancient", created_at: ago(5) });
return null;"#,
        )
        .await;
    let before = server.rows("astro_exposures").await.len();
    let saved = server
        .admin(
            "PUT",
            &format!("/api/modules/{module}"),
            Some(json!({ "configuration": { "test_days": 40 } })),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
    let mut left = Vec::new();
    for _ in 0..200 {
        left = server.rows("astro_exposures").await;
        if left.len() < before {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(left.len(), before - 1, "{left:?}");
    assert!(left.iter().all(|e| e["visitor"] != "ancient"));
    let goals = server.rows("astro_conversions").await;
    assert_eq!(goals.len(), 1, "{goals:?}");
}

#[tokio::test]
async fn a_sale_is_a_tests_goal_on_postgres() {
    if !have_npm() {
        eprintln!("skipped: npm is not on the PATH");
        return;
    }
    a_sale_is_a_tests_goal(Backend::Postgres, "sale-pg").await;
}

#[tokio::test]
async fn a_sale_is_a_tests_goal_on_sqlite() {
    if !have_npm() {
        eprintln!("skipped: npm is not on the PATH");
        return;
    }
    a_sale_is_a_tests_goal(Backend::Sqlite, "sale-sqlite").await;
}

/// The value a `Set-Cookie` of the answer gives `name`, if it sets it.
fn set_cookie(answer: &Answer, name: &str) -> Option<String> {
    answer
        .headers
        .get_all(axum::http::header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|line| line.split(';').next())
        .filter_map(|pair| pair.split_once('='))
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v.to_owned())
}

async fn beacons_are_stored_with_sessions_and_consent(backend: Backend, tag: &str) {
    let server = setup(backend, tag, &[("shop", &["v"]), ("blog", &[])])
        .await
        .unwrap();
    let origin = format!("http://{SHOP}");
    let none = HashMap::new();
    let landing = format!(
        "http://{SHOP}/offer?utm_source=google&utm_medium=cpc&utm_campaign=spring&gclid=Cj0KCQabc"
    );

    // A new visitor in a "none" country: stored under the id the answer's cookie sets.
    let first = server
        .beacon(
            SHOP,
            &origin,
            &none,
            json!({ "kind": "pageview", "id": "pv-000001", "url": landing,
                    "referrer": "https://www.google.com/", "title": "Offer", "tz": "Asia/Tokyo",
                    "width": 1280 }),
        )
        .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.text);
    let answer = first.json();
    assert_eq!(answer["regime"], "none", "{answer}");
    let session = answer["session"].as_str().expect("a session").to_owned();
    let visitor = set_cookie(&first, "sc_visitor").expect("the visitor cookie is set");
    let views = server.rows("vc_pageviews").await;
    assert_eq!(views.len(), 1);
    assert_eq!(
        views[0]["visitor"],
        json!(visitor),
        "the id the cookie holds"
    );
    assert_eq!(views[0]["site"], "shop");
    assert_eq!(views[0]["utm_campaign"], "spring");
    assert_eq!(views[0]["entry"], true);
    let clicks = server.rows("vc_clicks").await;
    assert_eq!(clicks.len(), 1);
    assert_eq!(clicks[0]["click_id"], "Cj0KCQabc");
    assert_eq!(clicks[0]["visitor"], json!(visitor));
    let visitors = server.rows("vc_visitors").await;
    assert_eq!(visitors[0]["first_source"]["campaign"], "spring");

    // The next page with the cookie: the same session, found by the visitor's last page view.
    let with_cookie = HashMap::from([("sc_visitor".to_owned(), visitor.clone())]);
    let second = server
        .beacon(
            SHOP,
            &origin,
            &with_cookie,
            json!({ "kind": "pageview", "id": "pv-000002", "url": format!("http://{SHOP}/cart"),
                    "referrer": format!("http://{SHOP}/offer"), "tz": "Asia/Tokyo" }),
        )
        .await;
    assert_eq!(second.status, StatusCode::OK, "{}", second.text);
    assert_eq!(second.json()["session"], json!(session));
    assert!(set_cookie(&second, "sc_visitor").is_none(), "already kept");
    let views = server.rows("vc_pageviews").await;
    assert_eq!(views[1]["entry"], false);
    assert_eq!(views[1]["referrer_host"], Value::Null, "internal");

    // Engagement and an event, on the first page view.
    let left = server
        .beacon(
            SHOP,
            &origin,
            &with_cookie,
            json!({ "kind": "leave", "id": "pv-000001", "engaged_ms": 5400, "scroll": 80 }),
        )
        .await;
    assert_eq!(left.status, StatusCode::NO_CONTENT);
    let tracked = server
        .beacon(
            SHOP,
            &origin,
            &with_cookie,
            json!({ "kind": "event", "page": "pv-000001", "name": "signup", "value": 10,
                    "currency": "EUR", "props": { "plan": "pro" } }),
        )
        .await;
    assert_eq!(tracked.status, StatusCode::NO_CONTENT);
    let views = server.rows("vc_pageviews").await;
    assert_eq!(views[0]["engaged_ms"], 5400);
    assert_eq!(views[0]["scroll_pct"], 80);
    let events = server.rows("vc_events").await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["session"], json!(session));
    assert_eq!(events[0]["props"]["plan"], "pro");

    // Refused: an application without the script, and an origin that is not the application's.
    let blog = server
        .beacon(
            BLOG,
            &format!("http://{BLOG}"),
            &none,
            json!({ "kind": "pageview", "id": "pv-000003", "url": format!("http://{BLOG}/"),
                    "tz": "Asia/Tokyo" }),
        )
        .await;
    assert_eq!(blog.status, StatusCode::NO_CONTENT);
    assert!(set_cookie(&blog, "sc_visitor").is_none());
    let forged = server
        .beacon(
            SHOP,
            "http://evil.example.net",
            &none,
            json!({ "kind": "pageview", "id": "pv-000004", "url": format!("http://{SHOP}/"),
                    "tz": "Asia/Tokyo" }),
        )
        .await;
    assert_eq!(forged.status, StatusCode::NO_CONTENT);
    assert_eq!(server.rows("vc_pageviews").await.len(), 2);

    // An opt_in visitor: cookieless, no click id, until they accept.
    let eu = server
        .beacon(
            SHOP,
            &origin,
            &none,
            json!({ "kind": "pageview", "id": "pv-000005", "url": landing,
                    "tz": "Europe/Berlin" }),
        )
        .await;
    assert_eq!(eu.status, StatusCode::OK, "{}", eu.text);
    assert_eq!(eu.json()["banner"], "full");
    assert!(
        set_cookie(&eu, "sc_visitor").is_none(),
        "no cookie before a choice"
    );
    let views = server.rows("vc_pageviews").await;
    assert_eq!(views[2]["visitor"], Value::Null);
    assert_eq!(views[2]["regime"], "opt_in");
    assert_eq!(server.rows("vc_clicks").await.len(), 1);

    let accepted = server
        .beacon(
            SHOP,
            &origin,
            &none,
            json!({ "kind": "consent", "analytics": true, "advertising": true,
                    "method": "banner", "url": landing, "tz": "Europe/Berlin" }),
        )
        .await;
    assert_eq!(accepted.status, StatusCode::OK, "{}", accepted.text);
    assert_eq!(set_cookie(&accepted, "vc_consent").as_deref(), Some("a1d1"));
    let kept = set_cookie(&accepted, "sc_visitor").expect("the visitor cookie, now allowed");
    assert_ne!(kept, visitor);
    let consents = server.rows("vc_consents").await;
    assert_eq!(consents.len(), 1);
    assert_eq!(consents[0]["visitor"], json!(kept));
    assert_eq!(consents[0]["regime"], "opt_in");
    let clicks = server.rows("vc_clicks").await;
    assert_eq!(
        clicks.len(),
        2,
        "the landing page's click id, kept for the new visitor"
    );
    assert_eq!(clicks[1]["visitor"], json!(kept));

    // The salts: the permanent key and the day's, kept secret.
    let salts = server.rows("vc_salts").await;
    assert!(salts.iter().any(|s| s["day"] == "key"), "{salts:?}");
}

#[tokio::test]
async fn beacons_on_postgres() {
    if !have_npm() {
        eprintln!("skipped: npm is not on the PATH");
        return;
    }
    beacons_are_stored_with_sessions_and_consent(Backend::Postgres, "pg").await;
}

#[tokio::test]
async fn beacons_on_sqlite() {
    if !have_npm() {
        eprintln!("skipped: npm is not on the PATH");
        return;
    }
    beacons_are_stored_with_sessions_and_consent(Backend::Sqlite, "sqlite").await;
}

/// TODO-web-analytics WA3.1–WA3.8, on a running server:
/// - a visitor lands from an ad carrying a `gclid` and an `fbclid`, and orders through the shop's
///   REST API: the `orders.visitor` default (`visitor()`) keeps their visitor id (WA3.7), and the
///   insert trigger's Record conversion records one conversion attributed to both clicks, links
///   the visitor to the order's customer, and queues one delivery per mapped destination;
/// - the update that confirms the order runs it again, and the repeat is ignored;
/// - a renewal recorded later for the customer alone is found through them (WA3.3);
/// - an `opt_in` visitor who allowed analytics and not advertising converts, with no click and
///   no delivery;
/// - a page's `track("purchase")` is a conversion from the browser (WA3.4);
/// - the delivery service runs, and says why it cannot send yet (its destinations are not set up);
/// - Retract conversion drops the deliveries not yet sent.
#[allow(clippy::too_many_lines)]
async fn conversions_from_an_order(backend: Backend, tag: &str) {
    let server = setup_with(backend, tag, &[("shop", &["v"])], true)
        .await
        .unwrap();
    server.modules.start_services().await;
    let origin = format!("http://{SHOP}");
    let landing = format!(
        "http://{SHOP}/offer?utm_source=google&utm_medium=cpc&utm_campaign=spring\
         &gclid=Cj0KCQabc&fbclid=IwAR2xyz"
    );
    let landed = server
        .beacon(
            SHOP,
            &origin,
            &HashMap::new(),
            view("pv-conv01", &landing, json!({ "tz": "Asia/Tokyo" })),
        )
        .await;
    assert_eq!(landed.status, StatusCode::OK, "{}", landed.text);
    let session = landed.json()["session"].as_str().unwrap().to_owned();
    let visitor = set_cookie(&landed, "sc_visitor").expect("the visitor cookie");
    let visitors = server.rows("vc_visitors").await;
    assert_eq!(
        visitors[0]["last_user_agent"], UA,
        "kept for a later conversion"
    );

    // A Meta and a Google destination, `purchase` mapped to both.
    server
        .code(
            r#"const meta = await db.vc_destinations.insert({ name: "meta", platform: "meta", enabled: true });
               const google = await db.vc_destinations.insert({ name: "google", platform: "google", enabled: true });
               await db.vc_mappings.insert({ event: "purchase", destination: meta.id, platform_event: "Purchase", send_value: true });
               await db.vc_mappings.insert({ event: "purchase", destination: google.id, platform_event: "123", send_value: true });
               return null;"#,
        )
        .await;

    // The pattern for any table (WA3.7): Record conversion on the insert, and on the update
    // that makes a row a conversion; a renewal recorded from code; a refund retracting.
    let record = |name: &str, event: sc_action::EventKind| {
        sc_action::Trigger::new(name, event, "record_conversion")
            .on("orders")
            .config("name", "purchase")
            .config("value", "total")
            .config("currency", "currency")
            .config("order_ref", "id")
            .config("email", "email")
            .config("user", "customer")
    };
    let triggers = [
        record("a purchase", sc_action::EventKind::Insert),
        record("a purchase confirmed", sc_action::EventKind::Update)
            .only_if("row.status === \"paid\""),
        sc_action::Trigger::new("a renewal", sc_action::EventKind::None, "record_conversion")
            .config("name", "renewal"),
        sc_action::Trigger::new("a refund", sc_action::EventKind::None, "retract_conversion"),
    ];
    for trigger in &triggers {
        sc_action::save_trigger(&server.catalog, &server.dispatcher.registry(), trigger)
            .await
            .unwrap();
    }
    server.dispatcher.reload(&server.catalog).await.unwrap();

    // The order, through the shop's REST API, from the browser with the visitor cookie; its
    // customer is a user (the admin, here).
    let customer = server
        .code(r#"return (await db.users.where({ email: "admin@example.com" }).first()).id;"#)
        .await;
    let ordered = server
        .rest(
            "POST",
            "/api/orders",
            Some(&visitor),
            json!({ "total": 49.9, "currency": "eur", "email": " Jane@Example.com", "customer": customer }),
        )
        .await;
    assert!(ordered.status.is_success(), "{}", ordered.text);
    let order = ordered.json();
    assert_eq!(order["visitor"], json!(visitor), "the visitor() default");
    let conversions = server.rows_eventually("vc_conversions", 1).await;
    assert_eq!(conversions.len(), 1, "{conversions:?}");
    let conversion = &conversions[0];
    assert_eq!(conversion["name"], "purchase");
    assert_eq!(conversion["value"], json!(49.9));
    assert_eq!(conversion["currency"], "EUR");
    assert_eq!(conversion["order_ref"], json!(order["id"].to_string()));
    assert_eq!(conversion["visitor"], json!(visitor));
    assert_eq!(conversion["user_id"], customer);
    assert_eq!(conversion["session"], json!(session));
    assert_eq!(conversion["site"], "shop");
    assert_eq!(conversion["via"], "server");
    assert_eq!(
        conversion["consent"],
        json!({ "regime": "none", "analytics": true, "advertising": true })
    );
    assert_eq!(
        conversion["source"]["clicks"]["google"]["click_id"],
        "Cj0KCQabc"
    );
    assert_eq!(conversion["source"]["clicks"]["meta"]["kind"], "fbclid");
    assert_eq!(conversion["source"]["session"]["campaign"], "spring");
    assert!(
        conversion["hashed"]["meta"]["em"]
            .as_str()
            .is_some_and(|h| h.len() == 64),
        "{conversion}"
    );
    let deliveries = server.rows("vc_deliveries").await;
    assert_eq!(deliveries.len(), 2, "{deliveries:?}");
    assert!(
        deliveries
            .iter()
            .all(|d| d["status"] == "pending" && d["conversion"] == conversion["id"])
    );
    // Linked: the customer's visitor is the one who landed from the ads.
    assert_eq!(server.rows("vc_visitors").await[0]["user_id"], customer);

    // The order confirmed: its update trigger records it again, and the repeat is ignored.
    let confirmed = server
        .rest(
            "PUT",
            &format!("/api/orders/{}", order["id"]),
            Some(&visitor),
            json!({ "status": "paid" }),
        )
        .await;
    assert!(confirmed.status.is_success(), "{}", confirmed.text);
    let repeat = server
        .dispatcher
        .run_trigger(
            &server.catalog,
            "a renewal",
            json!({ "name": "purchase", "order_ref": order["id"] }),
            sc_catalog::Authority::system("test"),
        )
        .await
        .unwrap();
    assert_eq!(repeat["duplicate"], json!(true), "{repeat}");

    // A renewal, recorded with no request and no visitor: found through the customer.
    let renewal = server
        .dispatcher
        .run_trigger(
            &server.catalog,
            "a renewal",
            json!({ "order_ref": "renewal-1", "value": 9, "user": customer }),
            sc_catalog::Authority::system("test"),
        )
        .await
        .unwrap();
    assert_eq!(renewal["visitor"], json!(true), "{renewal}");
    let mut attributed: Vec<&str> = renewal["attributed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect();
    attributed.sort_unstable();
    assert_eq!(attributed, ["google", "meta"]);

    // An opt_in visitor who allows analytics and not advertising: counted, and converts with no
    // click and nothing sent.
    let berlin = format!("http://{SHOP}/offer?gclid=EUclick");
    let none = HashMap::new();
    server
        .beacon(
            SHOP,
            &origin,
            &none,
            view("pv-conv02", &berlin, json!({ "tz": "Europe/Berlin" })),
        )
        .await;
    let chose = server
        .beacon(
            SHOP,
            &origin,
            &none,
            json!({ "kind": "consent", "analytics": true, "advertising": false,
                    "method": "banner", "url": berlin, "tz": "Europe/Berlin" }),
        )
        .await;
    assert_eq!(set_cookie(&chose, "vc_consent").as_deref(), Some("a1d0"));
    let eu = set_cookie(&chose, "sc_visitor").expect("analytics allows the cookie");
    let ordered = server
        .rest(
            "POST",
            "/api/orders",
            Some(&eu),
            json!({ "total": 20, "currency": "EUR" }),
        )
        .await;
    assert!(ordered.status.is_success(), "{}", ordered.text);
    let conversions = server.rows_eventually("vc_conversions", 3).await;
    let unconsented = conversions
        .iter()
        .find(|c| c["visitor"] == json!(eu))
        .expect("recorded, for reporting");
    assert_eq!(unconsented["consent"]["regime"], "opt_in");
    assert_eq!(unconsented["consent"]["advertising"], json!(false));
    assert_eq!(unconsented["source"]["clicks"], json!({}));
    assert_eq!(unconsented["hashed"], Value::Null);
    assert_eq!(server.rows("vc_deliveries").await.len(), 2, "none for it");

    // A page's track("purchase"): a conversion from the browser, with the request's address.
    let with_cookie = HashMap::from([("sc_visitor".to_owned(), visitor.clone())]);
    let tracked = server
        .beacon(
            SHOP,
            &origin,
            &with_cookie,
            json!({ "kind": "event", "page": "pv-conv01", "name": "purchase",
                    "props": { "value": 12, "currency": "USD", "order": "web-1" },
                    "value": 12, "currency": "USD" }),
        )
        .await;
    assert_eq!(tracked.status, StatusCode::NO_CONTENT);
    let conversions = server.rows("vc_conversions").await;
    assert_eq!(conversions.len(), 4, "{conversions:?}");
    let browser = conversions.iter().find(|c| c["via"] == "browser").unwrap();
    assert_eq!(browser["order_ref"], "web-1");
    assert_eq!(server.rows("vc_deliveries").await.len(), 4);

    // The delivery service has looked at them: Meta's destination has no dataset yet (WA4.1) and
    // Google's no account (WA5.1), so they wait, saying so.
    let mut waiting = Vec::new();
    for _ in 0..200 {
        waiting = server.rows("vc_deliveries").await;
        if waiting.iter().all(|d| !d["last_error"].is_null()) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let waits = |says: &str| {
        waiting
            .iter()
            .filter(|d| {
                d["status"] == "pending"
                    && d["last_error"].as_str().is_some_and(|e| e.contains(says))
            })
            .count()
    };
    assert_eq!(waits("no dataset_id"), 2, "{waiting:?}");
    assert_eq!(waits("no customer_id"), 2, "{waiting:?}");
    let destinations = server.rows("vc_destinations").await;
    assert!(
        destinations[0]["problem"]
            .as_str()
            .is_some_and(|p| p.contains("no dataset_id")),
        "{destinations:?}"
    );

    // The order refunded: what was not sent is dropped, and its matching data with it.
    let retracted = server
        .dispatcher
        .run_trigger(
            &server.catalog,
            "a refund",
            json!({ "order_ref": order["id"] }),
            sc_catalog::Authority::system("test"),
        )
        .await
        .unwrap();
    assert_eq!(retracted["retracted"], json!(1), "{retracted}");
    let conversions = server.rows("vc_conversions").await;
    let first = conversions
        .iter()
        .find(|c| c["id"] == conversion["id"])
        .unwrap();
    assert!(!first["retracted_at"].is_null());
    assert_eq!(first["hashed"], Value::Null);
    let dropped: Vec<Value> = server
        .rows("vc_deliveries")
        .await
        .into_iter()
        .filter(|d| d["conversion"] == conversion["id"])
        .collect();
    assert!(
        dropped.iter().all(|d| d["status"] == "skipped"),
        "{dropped:?}"
    );

    meta_takes_a_conversion(&server, &visitor).await;
    google_takes_a_conversion(&server, &visitor).await;
}

/// What a fake Graph endpoint was sent: the path, the token and the body.
type Received = Arc<std::sync::Mutex<Vec<(String, String, Value)>>>;

/// A fake Graph endpoint: its address, and what it was sent.
async fn fake_meta() -> (std::net::SocketAddr, Received) {
    let received = Received::default();
    let store = received.clone();
    let app = Router::new().fallback(
        move |uri: axum::http::Uri,
              headers: axum::http::HeaderMap,
              axum::Json(body): axum::Json<Value>| async move {
            let token = headers["authorization"].to_str().unwrap().to_owned();
            let events = body["data"].as_array().unwrap().len();
            store
                .lock()
                .unwrap()
                .push((uri.path().to_owned(), token, body));
            axum::Json(json!({ "events_received": events, "messages": [], "fbtrace_id": "t" }))
        },
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (address, received)
}

/// WA4: Meta's destination set up with a fake Graph endpoint, an order sent to it by the running
/// service from the module's sandbox, a page view sent as a funnel event, a test conversion, and
/// the destinations page.
async fn meta_takes_a_conversion(server: &Server, visitor: &str) {
    let (address, received) = fake_meta().await;
    let id = server.card().await["id"].clone();
    let id = id.as_str().map_or_else(|| id.to_string(), str::to_owned);
    let allowed = server
        .admin(
            "PUT",
            &format!("/api/modules/{id}"),
            Some(json!({ "permissions": { "net": [address.to_string()] } })),
        )
        .await;
    assert_eq!(allowed.status, StatusCode::OK, "{}", allowed.text);
    server
        .code(&format!(
            r#"const meta = await db.vc_destinations.where({{ name: "meta" }}).first();
               await db.vc_destinations.where({{ id: meta.id }}).update({{
                 settings: {{ dataset_id: "1234567890", test_event_code: "TEST1" }},
                 credentials: "EAAtoken", base_url: "http://{address}", send_test: true }});
               await db.vc_mappings.insert({{ event: "/pricing*", destination: meta.id,
                 platform_event: "ViewContent", applies_to: "page", send_value: true }});
               return null;"#
        ))
        .await;
    let cookie = HashMap::from([("sc_visitor".to_owned(), visitor.to_owned())]);
    let origin = format!("http://{SHOP}");
    let viewed = server
        .beacon(
            SHOP,
            &origin,
            &cookie,
            view(
                "pv-meta01",
                &format!("http://{SHOP}/pricing?coupon=SECRET"),
                json!({ "tz": "Asia/Tokyo" }),
            ),
        )
        .await;
    assert_eq!(viewed.status, StatusCode::OK, "{}", viewed.text);
    let ordered = server
        .rest(
            "POST",
            "/api/orders",
            Some(visitor),
            json!({ "total": 30, "currency": "EUR", "email": "jane@example.com" }),
        )
        .await;
    assert!(ordered.status.is_success(), "{}", ordered.text);
    for _ in 0..300 {
        if received
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.2["data"].as_array().unwrap().len())
            .sum::<usize>()
            >= 3
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let received = received.lock().unwrap().clone();
    assert!(
        received.iter().all(
            |(path, token, _)| path == "/v27.0/1234567890/events" && token == "Bearer EAAtoken"
        ),
        "{received:?}"
    );
    let events: Vec<&Value> = received
        .iter()
        .filter(|r| r.2["test_event_code"].is_null())
        .flat_map(|r| r.2["data"].as_array().unwrap())
        .collect();
    assert_eq!(
        received.len()
            - received
                .iter()
                .filter(|r| r.2["test_event_code"].is_null())
                .count(),
        1,
        "one test conversion: {received:?}"
    );
    let named = |name: &str| {
        *events
            .iter()
            .find(|e| e["event_name"] == name)
            .unwrap_or_else(|| panic!("{name}: {events:?}"))
    };
    let purchase = named("Purchase");
    assert_eq!(
        purchase["event_source_url"],
        format!("http://{SHOP}/pricing")
    );
    assert_eq!(purchase["user_data"]["client_user_agent"], UA);
    assert!(
        purchase["user_data"]["fbc"]
            .as_str()
            .is_some_and(|f| f.ends_with(".IwAR2xyz")),
        "{purchase}"
    );
    assert_eq!(purchase["custom_data"]["value"], json!(30));
    assert_eq!(
        named("ViewContent")["event_source_url"],
        format!("http://{SHOP}/pricing")
    );

    // What the service wrote, and the page that shows it.
    let mut destination = Value::Null;
    for _ in 0..200 {
        destination = server.rows("vc_destinations").await[0].clone();
        if !destination["test_result"].is_null() && destination["problem"].is_null() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        destination["test_result"]
            .as_str()
            .is_some_and(|r| r.contains("Meta received 1 test")),
        "{destination}"
    );
    assert_eq!(destination["problem"], Value::Null);
    // The fake Graph endpoint has answered before the service has written what it answered.
    let mut sent: Vec<Value> = Vec::new();
    for _ in 0..200 {
        sent = server.rows("vc_deliveries").await;
        sent.retain(|d| d["status"] == "sent");
        if sent.len() >= 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(sent.len(), 2, "{sent:?}");
    let page = server
        .admin("GET", "/_feldspar/routes/visits/destinations", None)
        .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.text);
    assert!(page.text.contains("Meta received 1 test"), "{}", page.text);
    assert!(!page.text.contains("EAAtoken"));
    let public = send(
        &server.router,
        "GET",
        None,
        "/_feldspar/routes/visits/destinations",
        &HashMap::new(),
        &[],
        Vec::new(),
    )
    .await;
    assert_eq!(public.status, StatusCode::FORBIDDEN, "{}", public.text);
}

/// A fake Google: a token for any assertion of three parts, a request id for an ingest, and
/// success for its status. Keeps each ingest's token and body, with the assertion it came by.
async fn fake_google() -> (std::net::SocketAddr, Received) {
    let received = Received::default();
    let store = received.clone();
    let app = Router::new().fallback(
        move |uri: axum::http::Uri, headers: axum::http::HeaderMap, body: String| async move {
            let token = headers
                .get("authorization")
                .map_or(String::new(), |t| t.to_str().unwrap().to_owned());
            let json = serde_json::from_str(&body).unwrap_or(Value::String(body));
            store
                .lock()
                .unwrap()
                .push((uri.path().to_owned(), token, json));
            axum::Json(match uri.path() {
                "/token" => json!({ "access_token": "GTOKEN", "expires_in": 3600 }),
                "/v1/events:ingest" => json!({ "requestId": "req-1" }),
                _ => json!({ "requestStatusPerDestination": [{ "requestStatus": "SUCCESS" }] }),
            })
        },
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (address, received)
}

/// WA5: an order sent to a fake Google by the running service, from the module's sandbox: the
/// token request signed there, the event accepted, its matching data kept, and its result asked
/// for later.
async fn google_takes_a_conversion(server: &Server, visitor: &str) {
    let key = std::process::Command::new("node")
        .args([
            "-e",
            "process.stdout.write(require('crypto').generateKeyPairSync('rsa', { modulusLength: \
             2048 }).privateKey.export({ type: 'pkcs8', format: 'pem' }))",
        ])
        .output()
        .unwrap();
    assert!(key.status.success());
    let credentials = json!({ "client_email": "ads@p.iam.gserviceaccount.com",
        "private_key": String::from_utf8(key.stdout).unwrap() })
    .to_string();
    let (address, received) = fake_google().await;
    let id = server.card().await["id"].clone();
    let id = id.as_str().map_or_else(|| id.to_string(), str::to_owned);
    let allowed = server
        .admin(
            "PUT",
            &format!("/api/modules/{id}"),
            Some(json!({ "permissions": { "net": [address.to_string()] } })),
        )
        .await;
    assert_eq!(allowed.status, StatusCode::OK, "{}", allowed.text);
    server
        .code(&format!(
            r#"await db.vc_destinations.where({{ name: "google" }}).update({{
                 settings: {{ customer_id: "123-456-7890" }},
                 credentials: {}, base_url: "http://{address}" }});
               await db.vc_destinations.where({{ name: "meta" }}).update({{ enabled: false }});
               return null;"#,
            json!(credentials)
        ))
        .await;
    let ordered = server
        .rest(
            "POST",
            "/api/orders",
            Some(visitor),
            json!({ "total": 31, "currency": "EUR", "email": "jane+x@gmail.com" }),
        )
        .await;
    assert!(ordered.status.is_success(), "{}", ordered.text);
    let of_status = async |status: &str| {
        for _ in 0..300 {
            let found = server.rows("vc_deliveries").await.into_iter().find(|d| {
                d["request_id"] == "req-1" && d["status"] == status && d["request_index"] == 0
            });
            if let Some(found) = found {
                return found;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!(
            "none {status}: {:?} {:?}",
            server.rows("vc_deliveries").await,
            server.rows("vc_destinations").await
        );
    };
    let accepted = of_status("accepted").await;
    let calls = received.lock().unwrap().clone();
    assert!(
        calls[0].0 == "/token"
            && calls[0]
                .2
                .as_str()
                .is_some_and(|form| form.matches('.').count() >= 2),
        "{calls:?}"
    );
    let ingest = calls.iter().find(|c| c.0 == "/v1/events:ingest").unwrap();
    assert_eq!(ingest.1, "Bearer GTOKEN");
    let event = &ingest.2["events"][0];
    assert_eq!(event["adIdentifiers"]["gclid"], "Cj0KCQabc", "{event}");
    assert_eq!(event["conversionValue"], json!(31));
    let kept = |conversions: Vec<Value>| {
        let row = conversions
            .into_iter()
            .find(|c| c["id"] == accepted["conversion"])
            .unwrap();
        !row["hashed"].is_null()
    };
    assert!(
        kept(server.rows("vc_conversions").await),
        "until the result is known"
    );

    // Half an hour later; another order wakes the service.
    server
        .code(
            r#"await db.vc_deliveries.where({ request_id: "req-1", status: "accepted" })
                 .update({ next_check: "2026-01-01T00:00:00Z" });
               return null;"#,
        )
        .await;
    let woken = server
        .rest(
            "POST",
            "/api/orders",
            Some(visitor),
            json!({ "total": 32, "currency": "EUR" }),
        )
        .await;
    assert!(woken.status.is_success(), "{}", woken.text);
    let sent = of_status("sent").await;
    assert_eq!(sent["id"], accepted["id"]);
    assert_eq!(sent["response"]["matched"], json!(["click", "email"]));
    for _ in 0..100 {
        if !kept(server.rows("vc_conversions").await) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the matching data was not cleared");
}

#[tokio::test]
async fn conversions_on_postgres() {
    if !have_npm() {
        eprintln!("skipped: npm is not on the PATH");
        return;
    }
    conversions_from_an_order(Backend::Postgres, "conv-pg").await;
}

#[tokio::test]
async fn conversions_on_sqlite() {
    if !have_npm() {
        eprintln!("skipped: npm is not on the PATH");
        return;
    }
    conversions_from_an_order(Backend::Sqlite, "conv-sqlite").await;
}

const WWW: &str = "www.example.com";

/// A page view beacon's body.
fn view(id: &str, url: &str, extra: Value) -> Value {
    let mut body = json!({ "kind": "pageview", "id": id, "url": url, "title": "A page" });
    for (k, v) in extra.as_object().unwrap() {
        body[k] = v.clone();
    }
    body
}

/// The issues on the visits card that are about the instance's setup (WA2.11).
fn setup_warnings(card: &Value) -> Vec<String> {
    card["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .filter(|i| i.contains("page script `v`"))
        .map(str::to_owned)
        .collect()
}

/// The journey of TODO-web-analytics WA2.12: one story, told in order.
#[allow(clippy::too_many_lines)]
async fn journeys_across_applications(backend: Backend, tag: &str) {
    let server = setup(
        backend,
        tag,
        &[("www", &["v", "consent"]), ("shop", &["v"]), ("blog", &[])],
    )
    .await
    .unwrap();
    let none = HashMap::new();

    // The page scripts are on the pages of the applications that switched them on, and served.
    let page = server
        .from("GET", WWW, "/", &none, &[], Vec::new(), None)
        .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.text);
    let srcs: Vec<&str> = page
        .text
        .split("<script defer src=\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .collect();
    assert_eq!(srcs.len(), 2, "{}", page.text);
    assert!(srcs[0].starts_with("/_feldspar/s/visits/v."), "{srcs:?}");
    assert!(
        srcs[1].starts_with("/_feldspar/s/visits/consent."),
        "{srcs:?}"
    );
    let script = server
        .from("GET", WWW, srcs[0], &none, &[], Vec::new(), None)
        .await;
    assert_eq!(script.status, StatusCode::OK);
    assert!(
        script.text.contains(HOOK),
        "the script beacons to the webhook"
    );
    assert!(
        script.headers[axum::http::header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    let blog = server
        .from("GET", BLOG, "/", &none, &[], Vec::new(), None)
        .await;
    assert!(!blog.text.contains("/_feldspar/s/visits/"), "{}", blog.text);

    // WA2.11: `v` on in two applications with the shared visitor cookie off, and no location
    // source: the card says both; each goes once it is set.
    let warned = setup_warnings(&server.card().await);
    assert_eq!(warned.len(), 2, "{warned:?}");
    assert!(
        warned[0].contains("2 applications (shop, www)")
            || warned[0].contains("2 applications (www, shop)"),
        "{}",
        warned[0]
    );
    assert!(warned[1].contains("time zone"), "{}", warned[1]);
    server
        .settings(json!({ "shared_visitor_cookie": true, "visitor_location": "header" }))
        .await;
    assert_eq!(setup_warnings(&server.card().await), Vec::<String>::new());

    // An ad click with utm_* and a gclid lands on www (a visitor in Japan, by the CDN's header),
    // then signs up in the shop under the same base domain: one visitor, one session, whose
    // source is the campaign.
    let japan = [("cf-ipcountry", "JP"), ("x-forwarded-for", "198.51.100.20")];
    let landing = format!(
        "http://{WWW}/?utm_source=google&utm_medium=cpc&utm_campaign=winter&utm_id=123&gclid=Cj0KCQwin"
    );
    let landed = server
        .beacon_from(
            WWW,
            &none,
            &japan,
            Some("127.0.0.1"),
            view(
                "pv-journey-1",
                &landing,
                json!({ "referrer": "https://www.google.com/" }),
            ),
        )
        .await;
    assert_eq!(landed.status, StatusCode::OK, "{}", landed.text);
    let answer = landed.json();
    assert_eq!(answer["regime"], "none", "{answer}");
    let session = answer["session"].as_str().unwrap().to_owned();
    // The other hosts, for `_vs`.
    let hosts: Vec<&str> = answer["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(hosts.contains(&SHOP) && !hosts.contains(&WWW), "{hosts:?}");
    let visitor = set_cookie(&landed, "sc_visitor_shared").expect("the shared visitor cookie");
    let shared = HashMap::from([("sc_visitor_shared".to_owned(), visitor.clone())]);
    let signup = server
        .beacon_from(
            SHOP,
            &shared,
            &japan,
            Some("127.0.0.1"),
            view(
                "pv-journey-2",
                &format!("http://{SHOP}/signup"),
                json!({ "referrer": format!("http://{WWW}/") }),
            ),
        )
        .await;
    assert_eq!(signup.json()["session"], json!(session), "{}", signup.text);
    let signed = server
        .beacon_from(
            SHOP,
            &shared,
            &japan,
            Some("127.0.0.1"),
            json!({ "kind": "event", "page": "pv-journey-2", "name": "signup" }),
        )
        .await;
    assert_eq!(signed.status, StatusCode::NO_CONTENT);
    let views = server.rows("vc_pageviews").await;
    assert_eq!(views.len(), 2);
    assert_eq!(
        (views[0]["site"].as_str(), views[1]["site"].as_str()),
        (Some("www"), Some("shop"))
    );
    assert!(
        views
            .iter()
            .all(|v| v["visitor"] == json!(visitor) && v["session"] == json!(session))
    );
    assert_eq!(views[0]["entry"], true);
    assert_eq!(views[0]["utm_campaign"], "winter");
    assert_eq!(views[0]["country"], "JP");
    assert_eq!(views[0]["browser"], "Chrome", "WA2.7");
    assert_eq!(views[0]["device"], "desktop");
    assert_eq!(views[1]["entry"], false);
    assert_eq!(
        views[1]["referrer_host"],
        Value::Null,
        "www is the instance's own"
    );
    let visitors = server.rows("vc_visitors").await;
    assert_eq!(visitors.len(), 1);
    assert_eq!(visitors[0]["first_source"]["campaign"], "winter");
    let events = server.rows("vc_events").await;
    assert_eq!(events[0]["session"], json!(session));
    assert_eq!(server.rows("vc_clicks").await[0]["click_id"], "Cj0KCQwin");

    // The banner's choice: the consent cookie on the base domain, with the shared cookie on.
    let chose = server
        .beacon_from(
            WWW,
            &shared,
            &japan,
            Some("127.0.0.1"),
            json!({ "kind": "consent", "analytics": true, "advertising": false, "method": "banner",
                    "url": landing }),
        )
        .await;
    assert_eq!(chose.status, StatusCode::OK, "{}", chose.text);
    let line = chose
        .headers
        .get_all(axum::http::header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|l| l.starts_with("vc_consent="))
        .expect("the consent cookie")
        .to_owned();
    assert!(line.starts_with("vc_consent=a1d0;"), "{line}");
    assert!(
        line.contains("Domain=example.com") && line.contains("HttpOnly"),
        "{line}"
    );
    let consents = server.rows("vc_consents").await;
    assert_eq!(consents[0]["method"], "banner");
    assert_eq!(consents[0]["visitor"], json!(visitor));

    // Regions. From a trusted CDN header: Germany asks first.
    let germany = [("cf-ipcountry", "DE"), ("x-forwarded-for", "198.51.100.21")];
    let de = server
        .beacon_from(
            WWW,
            &none,
            &germany,
            Some("127.0.0.1"),
            view("pv-region-de", &landing, json!({ "tz": "Asia/Tokyo" })),
        )
        .await;
    assert_eq!(de.json()["regime"], "opt_in", "{}", de.text);
    assert_eq!(de.json()["banner"], "full");
    // The same header from an address that is no proxy is not believed: the time zone decides.
    let forged = server
        .beacon_from(
            WWW,
            &none,
            &germany,
            Some("203.0.113.40"),
            view("pv-region-tz", &landing, json!({ "tz": "Asia/Tokyo" })),
        )
        .await;
    assert_eq!(forged.json()["regime"], "none", "{}", forged.text);
    let by_tz = server
        .beacon_from(
            WWW,
            &none,
            &[],
            None,
            view("pv-region-tz2", &landing, json!({ "tz": "Europe/Paris" })),
        )
        .await;
    assert_eq!(by_tz.json()["regime"], "opt_in", "{}", by_tz.text);
    // Nothing to go by: the unknown-region default, opt_in.
    let unknown = server
        .beacon_from(
            WWW,
            &none,
            &[],
            None,
            view("pv-region-unknown", &landing, json!({})),
        )
        .await;
    assert_eq!(unknown.json()["regime"], "opt_in", "{}", unknown.text);
    // The opt_in page views kept no click id: the one from Japan, and the one of the visitor
    // whose forged header was set aside for their (Tokyo, none) time zone.
    let clicks = server.rows("vc_clicks").await;
    assert_eq!(clicks.len(), 2, "{clicks:?}");

    // opt_out with Global Privacy Control (California, from the header's region): counted with
    // the cookie, the click id not kept, and the opt-out recorded.
    let california = [
        ("cf-ipcountry", "US"),
        ("cf-region-code", "CA"),
        ("x-forwarded-for", "198.51.100.22"),
        ("sec-gpc", "1"),
    ];
    let ca = server
        .beacon_from(
            WWW,
            &none,
            &california,
            Some("127.0.0.1"),
            view(
                "pv-region-ca",
                &format!("http://{WWW}/?gclid=Cj0KCQgpc"),
                json!({}),
            ),
        )
        .await;
    assert_eq!(ca.json()["regime"], "opt_out", "{}", ca.text);
    assert_eq!(ca.json()["banner"], "link");
    assert_eq!(set_cookie(&ca, "vc_consent").as_deref(), Some("a1d0"));
    assert!(set_cookie(&ca, "sc_visitor_shared").is_some());
    assert_eq!(
        server.rows("vc_clicks").await.len(),
        2,
        "no click id with GPC"
    );
    let gpc = server.rows("vc_consents").await;
    assert_eq!(gpc.last().unwrap()["method"], "gpc");
    assert_eq!(gpc.last().unwrap()["region"], "US-CA");

    // From a GeoIP file.
    let geoip = server.root.join("city.mmdb");
    std::fs::write(
        &geoip,
        crate::module_seams::mmdb::build(&[([198, 51, 100, 0], 24, "FR", None)]),
    )
    .unwrap();
    server
        .settings(json!({ "visitor_location": "geoip",
                          "visitor_geoip_file": geoip.display().to_string() }))
        .await;
    let france = server
        .beacon_from(
            WWW,
            &none,
            &[("x-forwarded-for", "198.51.100.23")],
            Some("127.0.0.1"),
            view("pv-region-fr", &landing, json!({ "tz": "Asia/Tokyo" })),
        )
        .await;
    assert_eq!(france.json()["regime"], "opt_in", "{}", france.text);
    let fr = server.rows("vc_pageviews").await;
    assert_eq!(fr.last().unwrap()["country"], "FR");

    // A host the visitor cookie does not reach (the shared cookie off: each host its own), joined
    // by the `_vs` the script adds to a link to it.
    server
        .settings(json!({ "shared_visitor_cookie": false, "visitor_location": "none" }))
        .await;
    let on_shop = server
        .beacon_from(
            SHOP,
            &none,
            &[],
            None,
            view(
                "pv-vs-0001",
                &format!("http://{SHOP}/"),
                json!({ "tz": "Asia/Tokyo" }),
            ),
        )
        .await;
    let shop_session = on_shop.json()["session"]
        .as_str()
        .unwrap_or_else(|| panic!("{} {}", on_shop.status, on_shop.text))
        .to_owned();
    assert!(set_cookie(&on_shop, "sc_visitor").is_some(), "host-only");
    let joined = server
        .beacon_from(
            WWW,
            &none,
            &[],
            None,
            view(
                "pv-vs-0002",
                &format!("http://{WWW}/pricing?_vs={shop_session}"),
                json!({ "tz": "Asia/Tokyo" }),
            ),
        )
        .await;
    assert_eq!(
        joined.json()["session"],
        json!(shop_session),
        "{}",
        joined.text
    );
    assert_ne!(
        set_cookie(&joined, "sc_visitor"),
        set_cookie(&on_shop, "sc_visitor"),
        "two visitor ids, one session"
    );

    // The retention service, started as `serve` starts the modules' services, makes today's and
    // tomorrow's salts as it starts.
    server.modules.start_services().await;
    let tomorrow = (chrono::Utc::now() + chrono::Duration::days(1))
        .format("%Y-%m-%d")
        .to_string();
    let mut salts = Vec::new();
    for _ in 0..100 {
        salts = server.rows("vc_salts").await;
        if salts.iter().any(|s| s["day"] == json!(tomorrow)) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        salts.iter().any(|s| s["day"] == json!(tomorrow)),
        "{salts:?}"
    );
    let services = server.card().await["services"].clone();
    assert_eq!(services[0]["name"], "retention", "{services}");
}

#[tokio::test]
async fn journeys_on_postgres() {
    if !have_npm() {
        eprintln!("skipped: npm is not on the PATH");
        return;
    }
    journeys_across_applications(Backend::Postgres, "journey-pg").await;
}

#[tokio::test]
async fn journeys_on_sqlite() {
    if !have_npm() {
        eprintln!("skipped: npm is not on the PATH");
        return;
    }
    journeys_across_applications(Backend::Sqlite, "journey-sqlite").await;
}

/// Sustained page views per second through the module's one worker (WA2.12): `TOTAL` beacons
/// from new visitors, `IN_FLIGHT` at a time, each a page view the webhook decides the regime,
/// identity, session and source of and stores. Run by hand:
/// `cargo test -p sc-server --test it visits_module::benchmark -- --ignored --nocapture`.
async fn benchmark(backend: Backend, tag: &str) {
    const TOTAL: usize = 2000;
    const IN_FLIGHT: usize = 16;
    let server = Arc::new(setup(backend, tag, &[("shop", &["v"])]).await.unwrap());
    let none = HashMap::new();
    // Warm: the worker, the key and the day's salt.
    server
        .beacon(
            SHOP,
            &format!("http://{SHOP}"),
            &none,
            view(
                "pv-warm-000",
                &format!("http://{SHOP}/"),
                json!({ "tz": "Asia/Tokyo" }),
            ),
        )
        .await;
    let started = std::time::Instant::now();
    let mut tasks = tokio::task::JoinSet::new();
    let next = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    for _ in 0..IN_FLIGHT {
        let server = server.clone();
        let next = next.clone();
        tasks.spawn(async move {
            let none = HashMap::new();
            loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if i >= TOTAL {
                    break;
                }
                let url = format!("http://{SHOP}/p/{}?utm_source=s{}", i % 50, i % 7);
                let answer = server
                    .beacon(
                        SHOP,
                        &format!("http://{SHOP}"),
                        &none,
                        view(
                            &format!("pv-bench-{i:06}"),
                            &url,
                            json!({ "tz": "Asia/Tokyo", "referrer": "https://www.google.com/" }),
                        ),
                    )
                    .await;
                assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
            }
        });
    }
    while let Some(done) = tasks.join_next().await {
        done.unwrap();
    }
    let elapsed = started.elapsed();
    let stored = server
        .dispatcher
        .run_code(
            &server.catalog,
            "run_js_code",
            "count",
            "return await db.vc_pageviews.count();",
            Attrs::new(),
            Authority::system("test"),
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(stored, json!(TOTAL + 1), "every page view stored");
    #[allow(clippy::cast_precision_loss)]
    let rate = TOTAL as f64 / elapsed.as_secs_f64();
    eprintln!(
        "visits benchmark ({tag}): {TOTAL} page views in {elapsed:.2?}, {rate:.0}/s, {IN_FLIGHT} in flight"
    );
}

#[tokio::test]
#[ignore = "a benchmark, run by hand"]
async fn benchmark_page_views_postgres() {
    if have_npm() {
        benchmark(Backend::Postgres, "bench-pg").await;
    }
}

#[tokio::test]
#[ignore = "a benchmark, run by hand"]
async fn benchmark_page_views_sqlite() {
    if have_npm() {
        benchmark(Backend::Sqlite, "bench-sqlite").await;
    }
}
