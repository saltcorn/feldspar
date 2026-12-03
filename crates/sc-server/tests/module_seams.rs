//! What a module reaches beyond actions, for a payment provider's sake
//! (TODO-payments P1):
//!
//! - its **webhooks** over HTTP (P1.1, P1.2): a request from another service
//!   reaches the module's handler with its body and headers byte for byte, the
//!   handler writes to its own tables and nowhere else, and the status it
//!   answers is what the caller gets;
//! - the application tables it **reads** because its settings name them
//!   (P4.1): read, never written, and only the ones the settings name;
//! - the **content-security sources** it suggests (P1.4): listed on its card,
//!   and in an application's policy only once switched on for it.
//!
//! Needs `npm`, which is what installs the fixture modules, and skips without
//! it, as `modules_api.rs` does.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixture: starts the programs a test drives (the server binary, git, npm, a browser) directly"
)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use sc_api::auth::{CSRF_COOKIE, CSRF_HEADER};
use sc_app::{Application, AssetBundle, CodeFramework, FrameworkRef};
use sc_auth::SessionStore;
use sc_catalog::Catalog;
use sc_db::DatabaseDriver;
use sc_db_postgres::PgDriver;
use sc_server::{
    AppMounts, ModuleServices, MountedApp, ServerConfig, admin_handlers, build_router_with_apps,
    default_js_evaluator, install_agents, install_triggers,
};
use sc_test_harness::TestDb;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../sc-module/tests/fixtures")
        .join(name)
}

fn have_npm() -> bool {
    std::process::Command::new("npm")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// The admin's browser: cookies, CSRF and JSON.
struct Admin {
    router: Router,
    cookies: HashMap<String, String>,
}

impl Admin {
    async fn send(&mut self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut builder = Request::builder().method(method).uri(path);
        if !self.cookies.is_empty() {
            let jar = self
                .cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ");
            builder = builder.header(header::COOKIE, jar);
        }
        if method != "GET"
            && let Some(csrf) = self.cookies.get(CSRF_COOKIE)
        {
            builder = builder.header(CSRF_HEADER, csrf);
        }
        let request = match body {
            Some(b) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&b).unwrap()))
                .unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        };
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        for raw in response.headers().get_all(header::SET_COOKIE) {
            if let Some((name, value)) = raw
                .to_str()
                .ok()
                .and_then(|t| t.split(';').next())
                .and_then(|p| p.split_once('='))
            {
                self.cookies.insert(name.to_owned(), value.to_owned());
            }
        }
        let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
}

/// What a provider's server sends: bytes and headers, no cookie, no token.
struct Answer {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Vec<u8>,
}

async fn deliver(router: &Router, path: &str, headers: &[(&str, &str)], body: Vec<u8>) -> Answer {
    let mut builder = Request::builder().method("POST").uri(path);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let response = router
        .clone()
        .oneshot(builder.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    Answer {
        status,
        headers,
        body,
    }
}

struct Server {
    admin: Admin,
    router: Router,
    catalog: Arc<Catalog>,
    apps: Arc<AppMounts>,
    root: PathBuf,
    _modules: Arc<ModuleServices>,
    _db: TestDb,
    _registries: tokio::sync::RwLockReadGuard<'static, ()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

async fn setup(tag: &str) -> sc_error::Result<Server> {
    setup_with(tag, None).await
}

/// The built Saltcorn UI bundle's directory, if there is one.
fn saltcorn_ui_bundle() -> Option<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(sc_viewpattern::BUNDLE_DIR_IN_CHECKOUT);
    dir.join(sc_viewpattern::VIEW_RUNTIME_FILE)
        .is_file()
        .then_some(dir)
}

/// [`setup`], serving Saltcorn UI applications from `saltcorn_ui` when given.
async fn setup_with(tag: &str, saltcorn_ui: Option<PathBuf>) -> sc_error::Result<Server> {
    let db = TestDb::new().await?;
    let driver = Arc::new(PgDriver::from_pool(db.pool().clone()));
    let catalog = Arc::new(Catalog::init(driver as Arc<dyn DatabaseDriver>).await?);
    db.on_teardown(catalog.teardown_hook());
    sc_auth::bootstrap(&catalog).await?;
    sc_app::bootstrap(&catalog).await?;
    sc_catalog::bootstrap_file_stores(&catalog).await?;
    sc_config::bootstrap(&catalog).await?;
    let agents = install_agents(&catalog).await?;
    let models = sc_server::install_models(&catalog, sc_model::DEFAULT_MAX_ROWS).await?;
    let dispatcher = install_triggers(&catalog, default_js_evaluator(), &agents, &models).await?;
    let root = std::env::temp_dir().join(format!("sc-module-seams-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let registries = crate::module_registries().read().await;
    let modules = ModuleServices::install(
        &catalog,
        &dispatcher,
        &agents,
        &models,
        Some(root.clone()),
        None,
        1,
        sc_server::default_python_adapter(),
        saltcorn_ui.clone(),
    )
    .await?;
    let apps = Arc::new(
        AppMounts::new(catalog.clone())
            .with_evaluator(default_js_evaluator())
            .with_triggers(dispatcher.clone())
            .with_agents(agents)
            .with_modules(modules.clone())
            .with_saltcorn_ui_dir(saltcorn_ui),
    );
    // A base domain, so an application can be served beside the admin; a
    // request with no `Host` is the admin's.
    // A trusted proxy on the loopback address, which a test request is from
    // only when it says so (WA1.9).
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
    let mut admin = Admin {
        router: router.clone(),
        cookies: HashMap::new(),
    };
    admin.send("GET", "/api/auth/status", None).await;
    let (status, _) = admin
        .send(
            "POST",
            "/api/first-user",
            Some(json!({ "email": "admin@example.com", "password": "hunter2pass" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    Ok(Server {
        admin,
        router,
        catalog,
        apps,
        root,
        _modules: modules,
        _db: db,
        _registries: registries,
    })
}

async fn deliveries(catalog: &Catalog) -> Vec<Value> {
    let table = catalog
        .get("hook_deliveries")
        .unwrap()
        .expect("declared table");
    let rows = sc_access::rows::list_rows(catalog, &table, sc_catalog::Unchecked::system("test"))
        .await
        .unwrap();
    let mut rows = rows.as_array().cloned().unwrap_or_default();
    rows.sort_by_key(|r| r["id"].as_i64());
    rows
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn a_webhook_receives_the_bytes_writes_its_own_table_and_answers() -> sc_error::Result<()> {
    if !have_npm() {
        eprintln!("skipping: npm is not on the PATH");
        return Ok(());
    }
    let mut server = setup("webhooks").await?;
    let (status, installed) = server
        .admin
        .send(
            "POST",
            "/api/modules",
            Some(json!({
                "source": "local",
                "location": fixture("webhook-module").display().to_string(),
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{installed}");
    assert_eq!(installed["loaded"], json!(true), "{installed}");

    // P1.2: the installed card lists each webhook with the path it is served
    // at — the package's name without its scope.
    let webhooks = installed["webhooks"].as_array().unwrap();
    assert_eq!(webhooks.len(), 4, "{installed}");
    let deliver_card = webhooks
        .iter()
        .find(|w| w["name"] == json!("deliver"))
        .unwrap();
    assert_eq!(
        deliver_card["path"],
        json!("/_feldspar/hooks/webhook/deliver")
    );
    assert_eq!(deliver_card["description"], json!("Records a delivery"));

    // Bytes a parse-and-reserialise would not survive: CRLF, a byte that is not
    // UTF-8, JSON with spacing a serialiser would change.
    let mut body = b"{ \"id\" :  \"evt_1\",\r\n  \"amount\": 1200 }".to_vec();
    body.push(0xff);
    let sha = hex(&Sha256::digest(&body));
    let answer = deliver(
        &server.router,
        "/_feldspar/hooks/webhook/deliver/acct_42",
        &[
            ("content-type", "application/json; charset=utf-8"),
            ("x-signature", "t=1,v1=abc"),
            ("x-answer-status", "201"),
        ],
        body.clone(),
    )
    .await;
    // No session and no CSRF token, and still served: the status the handler
    // chose reaches the caller.
    assert_eq!(
        answer.status,
        StatusCode::CREATED,
        "{:?}",
        String::from_utf8_lossy(&answer.body)
    );
    let reply: Value = serde_json::from_slice(&answer.body).unwrap();
    assert_eq!(reply["received"], json!(body.len()));
    assert_eq!(reply["sha256"], json!(sha));
    assert_eq!(reply["method"], json!("POST"));

    let rows = deliveries(&server.catalog).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["body_sha256"], json!(sha));
    assert_eq!(rows[0]["body_length"], json!(body.len()));
    assert_eq!(rows[0]["signature"], json!("t=1,v1=abc"));
    assert_eq!(
        rows[0]["content_type"],
        json!("application/json; charset=utf-8")
    );
    assert_eq!(rows[0]["rest"], json!("acct_42"));

    // It cannot reach a table it did not declare, nor run its own SQL — and
    // the handler goes on to write its own row.
    let answer = deliver(
        &server.router,
        "/_feldspar/hooks/webhook/deliver",
        &[("x-trespass", "1")],
        b"{}".to_vec(),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    let rows = deliveries(&server.catalog).await;
    let trespass = rows[1]["trespass"].as_str().unwrap();
    assert!(!trespass.contains("allowed"), "{trespass}");
    assert!(
        trespass.contains("a webhook of `@saltcorn-test/webhook` may reach only the tables"),
        "{trespass}"
    );
    assert!(trespass.contains("cannot run its own SQL"), "{trespass}");
    assert_eq!(rows[1]["rest"], json!(""));
    let users = server.catalog.get("users").unwrap().unwrap();
    let all = sc_access::rows::list_rows(
        &server.catalog,
        &users,
        sc_catalog::Unchecked::system("test"),
    )
    .await?;
    assert!(
        !all.to_string().contains("intruder@example.com"),
        "the module wrote a table it did not declare"
    );

    // A text answer with its own header, and a status of the handler's.
    let answer = deliver(
        &server.router,
        "/_feldspar/hooks/webhook/ping",
        &[],
        b"hello".to_vec(),
    )
    .await;
    assert_eq!(answer.status, StatusCode::ACCEPTED);
    assert_eq!(answer.body, b"pong hello");
    assert_eq!(answer.headers["x-pong"], "1");
    assert!(
        answer.headers[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/plain")
    );

    // A handler that throws is a 500, so the provider retries.
    let answer = deliver(
        &server.router,
        "/_feldspar/hooks/webhook/broken",
        &[],
        Vec::new(),
    )
    .await;
    assert_eq!(answer.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(
        String::from_utf8_lossy(&answer.body).contains("could not be processed"),
        "{}",
        String::from_utf8_lossy(&answer.body)
    );

    // Nothing there: an unknown webhook, an unknown module.
    for path in [
        "/_feldspar/hooks/webhook/nope",
        "/_feldspar/hooks/nobody/deliver",
    ] {
        let answer = deliver(&server.router, path, &[], Vec::new()).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
    }

    // The body cap: a megabyte, and not a byte more.
    let answer = deliver(
        &server.router,
        "/_feldspar/hooks/webhook/deliver",
        &[],
        vec![b'x'; sc_module::WEBHOOK_MAX_BODY + 1],
    )
    .await;
    assert_eq!(answer.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(deliveries(&server.catalog).await.len(), 2);

    // P4.1: a module reads an application table only once its settings name
    // it. Unconfigured, it asks for `users` alone, and is refused it by name.
    assert_eq!(installed["reads"], json!([]), "{installed}");
    let issues = installed["issues"].to_string();
    assert!(
        issues.contains("asks to read the table `users`, which its settings do not name"),
        "{issues}"
    );
    sc_api::schema_edit::apply(
        &server.catalog,
        &[sc_api::schema_edit::Operation::CreateTable {
            name: "notes".into(),
            database: String::new(),
            settings: sc_api::schema_edit::TableSettings::default(),
            fields: vec![sc_api::schema_edit::FieldSpec {
                name: "note".into(),
                type_name: "text".into(),
                ..sc_api::schema_edit::FieldSpec::default()
            }],
        }],
        &sc_api::schema_edit::ApplyOptions::default(),
    )
    .await?;
    let notes = server.catalog.require("notes")?;
    sc_access::rows::create_row(
        &server.catalog,
        &notes,
        &json!({ "note": "kept" }),
        sc_catalog::Unchecked::system("test"),
    )
    .await?;
    let id = installed["id"].as_str().unwrap().to_owned();
    let (status, configured) = server
        .admin
        .send(
            "PUT",
            &format!("/api/modules/{id}"),
            Some(json!({ "configuration": { "lookup_table": "notes" } })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{configured}");
    assert_eq!(configured["reads"], json!(["notes"]), "{configured}");
    let answer = deliver(
        &server.router,
        "/_feldspar/hooks/webhook/lookup",
        &[],
        Vec::new(),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    let looked: Value = serde_json::from_slice(&answer.body).unwrap();
    assert_eq!(looked["read"], json!({ "ok": 1 }), "{looked}");
    let write = looked["write"]["refused"].as_str().unwrap_or_default();
    assert!(
        write.contains("may read `notes`, which its settings name, but not write it"),
        "{looked}"
    );
    let users = looked["users"]["refused"].as_str().unwrap_or_default();
    assert!(users.contains("may reach only the tables"), "{looked}");
    assert_eq!(
        sc_access::rows::list_rows(
            &server.catalog,
            &notes,
            sc_catalog::Unchecked::system("test")
        )
        .await?
        .as_array()
        .map(Vec::len),
        Some(1),
        "the webhook wrote a table it may only read"
    );
    Ok(())
}

#[tokio::test]
async fn a_modules_suggested_sources_reach_an_apps_policy_only_once_switched_on()
-> sc_error::Result<()> {
    if !have_npm() {
        eprintln!("skipping: npm is not on the PATH");
        return Ok(());
    }
    let mut server = setup("csp").await?;
    let (status, installed) = server
        .admin
        .send(
            "POST",
            "/api/modules",
            Some(json!({
                "source": "local",
                "location": fixture("csp-module").display().to_string(),
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{installed}");
    // The card lists what it suggests, by the key an application switches it on
    // with; the suggestion that is not a host is an issue, and not offered.
    let suggested = installed["csp_sources"].as_array().unwrap();
    assert_eq!(suggested.len(), 1, "{installed}");
    let key = "@saltcorn-test/csp:elements";
    assert_eq!(suggested[0]["key"], json!(key));
    assert_eq!(
        suggested[0]["sources"]["script-src"],
        json!(["https://js.provider.example"])
    );
    let issues = installed["issues"].to_string();
    assert!(issues.contains("`sloppy` is not offered"), "{issues}");

    let framework = Arc::new(CodeFramework::new(
        "code",
        AssetBundle::new().with("index.html", "<!doctype html>"),
    ));
    let shop = |sources: Value| {
        Application::new("Shop", "shop", FrameworkRef::new("code"))
            .attribute(sc_app::CSP_SOURCES_ATTRIBUTE, sources)
    };
    let policy = |router: Router| async move {
        let request = Request::builder()
            .uri("/")
            .header(header::HOST, "shop.example.com")
            .body(Body::empty())
            .unwrap();
        let response = router.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .to_owned()
    };

    // Installed, and suggested, and not switched on: the policy is the
    // application's own.
    server.apps.mount(MountedApp::new_with(
        shop(json!([])),
        framework.clone(),
        &server.catalog,
        server.apps.evaluator(),
        server.apps.triggers(),
    )?)?;
    let before = policy(server.router.clone()).await;
    assert!(!before.contains("provider.example"), "{before}");

    // Switched on: each directive gains the hosts, beside what it allowed.
    server.apps.remount(MountedApp::new_with(
        shop(json!([key, "@nobody/gone:elements"])),
        framework,
        &server.catalog,
        server.apps.evaluator(),
        server.apps.triggers(),
    )?);
    let after = policy(server.router.clone()).await;
    assert!(
        after.contains("script-src 'self' https://js.provider.example"),
        "{after}"
    );
    assert!(
        after.contains("frame-src 'self' https://js.provider.example"),
        "{after}"
    );
    assert!(
        after.contains("connect-src 'self' https://api.provider.example"),
        "{after}"
    );
    assert!(after.contains("default-src 'self'"), "{after}");
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A browser's `GET`: a host, a path and cookies, and the whole answer back.
async fn browse(router: &Router, host: &str, path: &str, cookie: Option<&str>) -> Answer {
    let mut builder = Request::builder().uri(path).header(header::HOST, host);
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    let response = router
        .clone()
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    Answer {
        status,
        headers,
        body,
    }
}

/// Whether an answer says it varies by the request's cookies.
fn varies_by_cookie(answer: &Answer) -> bool {
    answer
        .headers
        .get_all(header::VARY)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|v| v.trim().eq_ignore_ascii_case("cookie"))
}

/// TODO-web-analytics WA1.1–WA1.5: a module's page script is listed on its
/// card, served from memory at a hashed URL on every host, added to the HTML
/// pages of an application that switched it on — and only those, and only
/// their HTML — with the cookies it declared on its tag; a key no module
/// supplies is refused on save; and the module's webhook is told the
/// application, the instance's hosts and the address. Uninstalled, the script
/// and its tags are gone.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn a_modules_page_script_reaches_an_apps_pages_only_once_switched_on() -> sc_error::Result<()>
{
    if !have_npm() {
        eprintln!("skipping: npm is not on the PATH");
        return Ok(());
    }
    let mut server = setup("page-scripts").await?;
    let (status, installed) = server
        .admin
        .send(
            "POST",
            "/api/modules",
            Some(json!({
                "source": "local",
                "location": fixture("page-script-module").display().to_string(),
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{installed}");
    let module_id = installed["id"].as_str().unwrap().to_owned();

    // WA1.1: the card lists the script by its key, with the path it is served
    // at; the one that does not parse as a classic script is an issue.
    let key = "@saltcorn-test/pagescript:collect";
    let scripts = installed["page_scripts"].as_array().unwrap();
    assert_eq!(scripts.len(), 1, "{installed}");
    assert_eq!(scripts[0]["key"], json!(key));
    assert_eq!(scripts[0]["cookies"], json!(["pv_consent"]));
    let path = scripts[0]["path"].as_str().unwrap().to_owned();
    assert!(
        path.starts_with("/_feldspar/s/pagescript/collect."),
        "{path}"
    );
    let issues = installed["issues"].to_string();
    assert!(
        issues.contains("page script `broken` is not offered"),
        "{issues}"
    );
    assert!(issues.contains("does not parse"), "{issues}");

    // WA1.2: served on any host, as JavaScript, for good; a stale hash is not.
    for host in ["example.com", "shop.example.com", "elsewhere.example.com"] {
        let served = browse(&server.router, host, &path, None).await;
        assert_eq!(served.status, StatusCode::OK, "{host}");
        assert_eq!(
            served.headers[header::CONTENT_TYPE],
            "text/javascript; charset=utf-8"
        );
        assert_eq!(
            served.headers[header::CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        assert_eq!(
            served.body,
            b"window.__counted = (window.__counted || 0) + 1;"
        );
    }
    let stale = browse(
        &server.router,
        "shop.example.com",
        "/_feldspar/s/pagescript/collect.0000000000000000.js",
        None,
    )
    .await;
    assert_eq!(stale.status, StatusCode::NOT_FOUND);

    // WA1.4: an application that switched it on gets the tag in its pages,
    // before `</head>`; its other files and other applications do not.
    let index = "<!doctype html><html><head><title>Shop</title></head><body><div id=root></div></body></html>";
    let framework = Arc::new(CodeFramework::new(
        "code",
        AssetBundle::new()
            .with("index.html", index)
            .with("assets/app.js", "console.log('app')"),
    ));
    let mount = |name: &str, subdomain: &str, scripts: Value| {
        MountedApp::new_with(
            Application::new(name, subdomain, FrameworkRef::new("code"))
                .attribute(sc_app::PAGE_SCRIPTS_ATTRIBUTE, scripts),
            framework.clone(),
            &server.catalog,
            server.apps.evaluator(),
            server.apps.triggers(),
        )
    };
    server
        .apps
        .mount(mount("Shop", "shop", json!([key, "@nobody/gone:collect"]))?)?;
    server.apps.mount(mount("Blog", "blog", json!([]))?)?;

    let tag = format!("<script defer src=\"{path}\"></script>");
    let page = browse(&server.router, "shop.example.com", "/", None).await;
    assert_eq!(page.status, StatusCode::OK);
    let html = String::from_utf8(page.body.clone()).unwrap();
    assert_eq!(
        html,
        index.replace("</head>", &format!("{tag}</head>")),
        "one tag, for the installed script only"
    );
    // The page varies by the cookie the script reads, and without it is
    // nobody's in particular.
    assert!(varies_by_cookie(&page), "{:?}", page.headers);
    assert_eq!(page.headers[header::CACHE_CONTROL], "private, no-cache");

    // With the cookie, its value is on the tag, and the page is the visitor's.
    let theirs = browse(
        &server.router,
        "shop.example.com",
        "/",
        Some("pv_consent=a\"b; other=1"),
    )
    .await;
    let html = String::from_utf8(theirs.body).unwrap();
    assert!(
        html.contains(&format!(
            "<script defer src=\"{path}\" data-cookie-pv_consent=\"a&quot;b\"></script></head>"
        )),
        "{html}"
    );
    assert!(
        !html.contains("other"),
        "only the cookies it declared: {html}"
    );
    assert_eq!(theirs.headers[header::CACHE_CONTROL], "private, no-cache");

    // A kept page is current only for the same tags: revalidating one kept
    // without the cookie is a `304` without it, and the whole page with it.
    let kept = page.headers[header::ETAG].to_str().unwrap();
    assert_ne!(theirs.headers[header::ETAG], page.headers[header::ETAG]);
    for (cookie, expected) in [
        (None, StatusCode::NOT_MODIFIED),
        (Some("pv_consent=yes"), StatusCode::OK),
    ] {
        let mut request = Request::builder()
            .uri("/")
            .header(header::HOST, "shop.example.com")
            .header(header::IF_NONE_MATCH, kept);
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie);
        }
        let again = server
            .router
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(again.status(), expected, "{cookie:?}");
    }

    let asset = browse(&server.router, "shop.example.com", "/assets/app.js", None).await;
    assert_eq!(asset.body, b"console.log('app')");
    let blog = browse(&server.router, "blog.example.com", "/", None).await;
    assert_eq!(blog.body, index.as_bytes(), "not switched on, not changed");
    assert!(!varies_by_cookie(&blog), "{:?}", blog.headers);

    // WA1.5: the webhook is told the application whose host it came to, the
    // instance's hosts and (with no trusted proxy, in-process) no address.
    let echo = browse(
        &server.router,
        "shop.example.com",
        "/_feldspar/hooks/pagescript/echo",
        Some("pv_consent=yes"),
    )
    .await;
    assert_eq!(echo.status, StatusCode::OK);
    let told: Value = serde_json::from_slice(&echo.body).unwrap();
    assert_eq!(told["app"]["name"], json!("Shop"), "{told}");
    assert_eq!(
        told["app"]["url"],
        json!("http://shop.example.com"),
        "{told}"
    );
    assert!(told["app"]["id"].as_str().is_some_and(|id| !id.is_empty()));
    assert_eq!(
        told["hosts"],
        json!(["blog.example.com", "example.com", "shop.example.com"]),
        "{told}"
    );
    assert_eq!(told["ip"], Value::Null);
    assert_eq!(told["country"], Value::Null);
    assert_eq!(told["cookie"], Value::Null, "the cookie is still withheld");
    let on_admin = browse(
        &server.router,
        "example.com",
        "/_feldspar/hooks/pagescript/echo",
        None,
    )
    .await;
    let told: Value = serde_json::from_slice(&on_admin.body).unwrap();
    assert_eq!(told["app"], Value::Null, "{told}");

    // WA1.3: saving an application with a script no module supplies is
    // refused; with an installed one it is kept.
    let site = server.root.join("site");
    std::fs::create_dir_all(site.join("public")).unwrap();
    server
        .catalog
        .connect_file_store(Arc::new(sc_files::LocalFileStore::new("site", &site)?))?;
    let body = |scripts: Value| {
        json!({
            "name": "Notes",
            "description": "",
            "subdomain": "notes",
            "framework": { "name": "none", "config": { "store": "site", "source": "public" } },
            "extra_frameworks": [],
            "tables": [],
            "file_stores": ["site"],
            "apis": [],
            "static_dirs": [],
            "attributes": { "page_scripts": scripts },
        })
    };
    let (status, refused) = server
        .admin
        .send(
            "POST",
            "/api/applications",
            Some(body(json!(["@nobody/gone:collect"]))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(
        refused.to_string().contains("no installed module supplies"),
        "{refused}"
    );
    let (status, refused) = server
        .admin
        .send("POST", "/api/applications", Some(body(json!(["collect"]))))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    let (status, created) = server
        .admin
        .send("POST", "/api/applications", Some(body(json!([key]))))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["attributes"]["page_scripts"], json!([key]));

    // Uninstalled: the script is gone, and so is the tag; the application
    // that kept the key can still be saved.
    let (status, _) = server
        .admin
        .send("DELETE", &format!("/api/modules/{module_id}"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let gone = browse(&server.router, "shop.example.com", &path, None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    let page = browse(&server.router, "shop.example.com", "/", None).await;
    assert_eq!(page.body, index.as_bytes());
    let app_id = created["id"].as_str().unwrap();
    let mut again = body(json!([key]));
    again["description"] = json!("kept");
    let (status, saved) = server
        .admin
        .send("PUT", &format!("/api/applications/{app_id}"), Some(again))
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    Ok(())
}

/// A MaxMind DB file in the format GeoLite2 City is (an IPv4 tree, 24-bit
/// records), written here so the test needs no download: each network maps to
/// `{ country: { iso_code }, subdivisions: [{ iso_code }] }`.
pub(crate) mod mmdb {
    fn control(out: &mut Vec<u8>, kind: u8, size: usize) {
        assert!(size < 29, "small values only");
        let size = u8::try_from(size).unwrap();
        if kind <= 7 {
            out.push((kind << 5) | size);
        } else {
            out.push(size);
            out.push(kind - 7);
        }
    }

    fn string(out: &mut Vec<u8>, text: &str) {
        control(out, 2, text.len());
        out.extend_from_slice(text.as_bytes());
    }

    fn uint(out: &mut Vec<u8>, kind: u8, value: u64) {
        let bytes: Vec<u8> = value
            .to_be_bytes()
            .into_iter()
            .skip_while(|b| *b == 0)
            .collect();
        control(out, kind, bytes.len());
        out.extend_from_slice(&bytes);
    }

    fn iso(out: &mut Vec<u8>, code: &str) {
        control(out, 7, 1);
        string(out, "iso_code");
        string(out, code);
    }

    fn record(out: &mut Vec<u8>, country: &str, subdivision: Option<&str>) {
        control(out, 7, if subdivision.is_some() { 2 } else { 1 });
        string(out, "country");
        iso(out, country);
        if let Some(sub) = subdivision {
            string(out, "subdivisions");
            control(out, 11, 1);
            iso(out, sub);
        }
    }

    #[derive(Clone, Copy)]
    enum Rec {
        Empty,
        Node(usize),
        Data(usize),
    }

    /// The file's bytes, for `(network, prefix length, country, subdivision)`.
    pub(crate) fn build(networks: &[([u8; 4], u8, &str, Option<&str>)]) -> Vec<u8> {
        let mut data = Vec::new();
        let mut nodes: Vec<[Rec; 2]> = vec![[Rec::Empty, Rec::Empty]];
        for (net, len, country, sub) in networks {
            let offset = data.len();
            record(&mut data, country, *sub);
            let bits = u32::from_be_bytes(*net);
            let mut node = 0;
            for depth in 0..*len {
                let bit = usize::from((bits >> (31 - depth)) & 1 == 1);
                if depth + 1 == *len {
                    nodes[node][bit] = Rec::Data(offset);
                } else {
                    node = match nodes[node][bit] {
                        Rec::Node(next) => next,
                        _ => {
                            nodes.push([Rec::Empty, Rec::Empty]);
                            let next = nodes.len() - 1;
                            nodes[node][bit] = Rec::Node(next);
                            next
                        }
                    };
                }
            }
        }
        let count = nodes.len();
        let mut out = Vec::new();
        for node in &nodes {
            for rec in node {
                let value = match rec {
                    Rec::Empty => count,
                    Rec::Node(next) => *next,
                    Rec::Data(offset) => count + 16 + offset,
                };
                out.extend_from_slice(&u32::try_from(value).unwrap().to_be_bytes()[1..]);
            }
        }
        out.extend_from_slice(&[0; 16]);
        out.extend_from_slice(&data);
        out.extend_from_slice(b"\xab\xcd\xefMaxMind.com");
        control(&mut out, 7, 9);
        string(&mut out, "binary_format_major_version");
        uint(&mut out, 5, 2);
        string(&mut out, "binary_format_minor_version");
        uint(&mut out, 5, 0);
        string(&mut out, "build_epoch");
        uint(&mut out, 9, 1_700_000_000);
        string(&mut out, "database_type");
        string(&mut out, "Test-City");
        string(&mut out, "description");
        control(&mut out, 7, 1);
        string(&mut out, "en");
        string(&mut out, "test");
        string(&mut out, "ip_version");
        uint(&mut out, 5, 4);
        string(&mut out, "languages");
        control(&mut out, 11, 1);
        string(&mut out, "en");
        string(&mut out, "node_count");
        uint(&mut out, 6, u64::try_from(count).unwrap());
        string(&mut out, "record_size");
        uint(&mut out, 5, 24);
        out
    }
}

/// A request from a browser behind `peer` (a trusted proxy is `127.0.0.1`),
/// with a host, cookies and extra headers.
async fn visit(
    router: &Router,
    host: &str,
    path: &str,
    cookie: Option<&str>,
    headers: &[(&str, &str)],
    peer: Option<&str>,
) -> Answer {
    let mut builder = Request::builder().uri(path).header(header::HOST, host);
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let mut request = builder.body(Body::empty()).unwrap();
    if let Some(peer) = peer {
        let addr: std::net::SocketAddr = format!("{peer}:4711").parse().unwrap();
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(addr));
    }
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    Answer {
        status,
        headers,
        body,
    }
}

/// The `Set-Cookie` lines of an answer.
fn set_cookies(answer: &Answer) -> Vec<String> {
    answer
        .headers
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap().to_owned())
        .collect()
}

/// The `Set-Cookie` line for `name`, if there is one.
fn set_cookie(answer: &Answer, name: &str) -> Option<String> {
    set_cookies(answer)
        .into_iter()
        .find(|line| line.starts_with(&format!("{name}=")))
}

/// The value a `Set-Cookie` line sets.
fn cookie_value(line: &str) -> String {
    line.split(';')
        .next()
        .and_then(|pair| pair.split_once('='))
        .map(|(_, v)| v.to_owned())
        .unwrap()
}

fn told(answer: &Answer) -> Value {
    assert_eq!(
        answer.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&answer.body)
    );
    serde_json::from_slice(&answer.body).unwrap()
}

/// TODO-web-analytics WA1.7–WA1.9: a webhook that declared `visitor: true` is
/// told the visitor id and may keep or forget it; one that declared its
/// module's cookies reads only those and sets them, `HttpOnly`, and never one
/// of the server's; with visitor ids shared the id is one across two
/// applications under the base domain, a host-only id is adopted, and turning
/// sharing off ignores and expires the shared cookie; the visitor's location
/// comes from a trusted proxy's headers (not an untrusted caller's) or a GeoIP
/// file, and reaches the webhook and a page script's tag.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn a_webhook_knows_the_visitor_and_where_they_are() -> sc_error::Result<()> {
    if !have_npm() {
        eprintln!("skipping: npm is not on the PATH");
        return Ok(());
    }
    let mut server = setup("visitor").await?;
    let (status, installed) = server
        .admin
        .send(
            "POST",
            "/api/modules",
            Some(json!({
                "source": "local",
                "location": fixture("page-script-module").display().to_string(),
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{installed}");
    // WA1.7a: a cookie without the module's prefix is not its to use.
    let issues = installed["issues"].to_string();
    assert!(issues.contains("`other_cookie`"), "{issues}");
    assert!(issues.contains("`pagescript_…`"), "{issues}");

    let framework = Arc::new(CodeFramework::new(
        "code",
        AssetBundle::new().with(
            "index.html",
            "<!doctype html><html><head></head><body></body></html>",
        ),
    ));
    let key = "@saltcorn-test/pagescript:collect";
    for (name, subdomain) in [("Shop", "shop"), ("Blog", "blog")] {
        server.apps.mount(MountedApp::new_with(
            Application::new(name, subdomain, FrameworkRef::new("code"))
                .attribute(sc_app::PAGE_SCRIPTS_ATTRIBUTE, json!([key])),
            framework.clone(),
            &server.catalog,
            server.apps.evaluator(),
            server.apps.triggers(),
        )?)?;
    }
    let router = server.router.clone();
    let hook = "/_feldspar/hooks/pagescript/visit";
    let shop = "shop.example.com";

    // WA1.7: no cookie, no visitor; and nothing is set unless it says so.
    let first = visit(&router, shop, hook, None, &[], None).await;
    assert_eq!(told(&first)["visitor"], Value::Null);
    assert!(
        set_cookie(&first, "sc_visitor").is_none()
            && set_cookie(&first, "pagescript_consent").is_none(),
        "{:?}",
        set_cookies(&first)
    );

    // "keep": a new id, host-only, `HttpOnly`, `SameSite=Lax`, a year; the
    // module's cookie as it asked; the forged session cookie dropped.
    let kept = visit(&router, shop, &format!("{hook}?do=keep"), None, &[], None).await;
    told(&kept);
    let line = set_cookie(&kept, "sc_visitor").expect("the visitor cookie");
    for attribute in ["HttpOnly", "SameSite=Lax", "Max-Age=31536000", "Path=/"] {
        assert!(line.contains(attribute), "{line}");
    }
    assert!(!line.contains("Domain"), "host-only: {line}");
    let id = cookie_value(&line);
    assert_eq!(id.len(), 32);
    // WA2.5: the webhook was told the id it was about to keep, and which of its module's page
    // scripts the application has on.
    let kept_told = told(&kept);
    assert_eq!(kept_told["newVisitor"], json!(id), "{kept_told}");
    assert_eq!(kept_told["scripts"], json!(["collect"]), "{kept_told}");
    let consent = set_cookie(&kept, "pagescript_consent").expect("its own cookie");
    assert!(
        consent.starts_with("pagescript_consent=granted"),
        "{consent}"
    );
    assert!(
        consent.contains("HttpOnly") && consent.contains("Max-Age=60"),
        "{consent}"
    );
    assert!(
        set_cookie(&kept, "sc_session").is_none(),
        "{:?}",
        set_cookies(&kept)
    );

    // The browser comes back: the id, and of its cookies only the module's own.
    let jar = format!("sc_visitor={id}; pagescript_consent=granted; theme=dark; sc_session=s");
    let back = told(&visit(&router, shop, hook, Some(&jar), &[], None).await);
    assert_eq!(back["visitor"], json!(id));
    assert_eq!(
        back["newVisitor"],
        Value::Null,
        "an id it carried is not new"
    );
    assert_eq!(back["cookies"], json!({ "pagescript_consent": "granted" }));
    // A webhook that declared neither is told neither.
    let echo = told(
        &visit(
            &router,
            shop,
            "/_feldspar/hooks/pagescript/echo",
            Some(&jar),
            &[],
            None,
        )
        .await,
    );
    assert_eq!(echo["visitor"], Value::Null, "{echo}");
    assert_eq!(echo["cookies"], json!({}), "{echo}");

    // "forget": the visitor cookie expired in both scopes, the module's
    // cookie expired, and still nothing of the server's set.
    let forgot = visit(
        &router,
        shop,
        &format!("{hook}?do=forget"),
        Some(&jar),
        &[],
        None,
    )
    .await;
    told(&forgot);
    let lines = set_cookies(&forgot);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("sc_visitor=;") && !l.contains("Domain")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("sc_visitor_shared=;") && l.contains("Domain=example.com")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.starts_with("pagescript_consent=;")),
        "{lines:?}"
    );
    assert!(
        !lines.iter().any(|l| l.starts_with("sc_session")),
        "{lines:?}"
    );

    // WA1.8: shared. A request with only the host-only id adopts it: "keep"
    // sets that id as the base domain's cookie, and the module's cookie goes
    // there too.
    server.apps.set_shared_visitor_cookie(true);
    let adopted = visit(
        &router,
        shop,
        &format!("{hook}?do=keep"),
        Some(&format!("sc_visitor={id}")),
        &[],
        None,
    )
    .await;
    assert_eq!(told(&adopted)["visitor"], json!(id));
    let shared = set_cookie(&adopted, "sc_visitor_shared").expect("adopted");
    assert_eq!(cookie_value(&shared), id);
    assert!(shared.contains("Domain=example.com"), "{shared}");
    assert!(set_cookie(&adopted, "sc_visitor").is_none());
    assert!(
        set_cookie(&adopted, "pagescript_consent")
            .is_some_and(|l| l.contains("Domain=example.com")),
        "{:?}",
        set_cookies(&adopted)
    );
    // One visitor on both applications: the shared cookie wins over another
    // host-only id the blog had given the same browser.
    let other = "fedcba9876543210fedcba9876543210";
    let both = format!("sc_visitor_shared={id}; sc_visitor={other}");
    for host in [shop, "blog.example.com"] {
        let seen = told(&visit(&router, host, hook, Some(&both), &[], None).await);
        assert_eq!(seen["visitor"], json!(id), "{host}");
    }
    // A page that keeps the visitor (here: none does) sets nothing it has.
    let kept_again = visit(
        &router,
        shop,
        &format!("{hook}?do=keep"),
        Some(&both),
        &[],
        None,
    )
    .await;
    assert!(
        set_cookie(&kept_again, "sc_visitor_shared").is_none()
            && set_cookie(&kept_again, "sc_visitor").is_none(),
        "{:?}",
        set_cookies(&kept_again)
    );

    // Off: the shared cookie is ignored, and expired when a new id is set.
    server.apps.set_shared_visitor_cookie(false);
    let only_shared = format!("sc_visitor_shared={id}");
    let ignored = visit(&router, shop, hook, Some(&only_shared), &[], None).await;
    assert_eq!(told(&ignored)["visitor"], Value::Null);
    let renewed = visit(
        &router,
        shop,
        &format!("{hook}?do=keep"),
        Some(&only_shared),
        &[],
        None,
    )
    .await;
    told(&renewed);
    let fresh = set_cookie(&renewed, "sc_visitor").expect("a host-only id");
    assert_ne!(cookie_value(&fresh), id);
    assert!(
        set_cookies(&renewed)
            .iter()
            .any(|l| l.starts_with("sc_visitor_shared=;") && l.contains("Domain=example.com")),
        "{:?}",
        set_cookies(&renewed)
    );

    // WA1.9: from headers, believed from a trusted proxy only.
    let (status, saved) = server
        .admin
        .send(
            "POST",
            "/api/settings",
            Some(json!({ "values": { "visitor_location": "header" } })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let cdn = [
        ("cf-ipcountry", "us"),
        ("cf-region-code", "CA"),
        ("x-forwarded-for", "198.51.100.7"),
    ];
    let trusted = told(&visit(&router, shop, hook, None, &cdn, Some("127.0.0.1")).await);
    assert_eq!(trusted["country"], json!("US"), "{trusted}");
    assert_eq!(trusted["region"], json!("US-CA"), "{trusted}");
    assert_eq!(trusted["ip"], json!("198.51.100.7"), "{trusted}");
    for peer in [Some("203.0.113.50"), None] {
        let stranger = told(&visit(&router, shop, hook, None, &cdn, peer).await);
        assert_eq!(stranger["country"], Value::Null, "{peer:?}: {stranger}");
        assert_eq!(stranger["region"], Value::Null, "{peer:?}: {stranger}");
    }

    // From a GeoIP file: a path that is not one is refused on save.
    let (status, refused) = server
        .admin
        .send(
            "POST",
            "/api/settings",
            Some(json!({ "values": {
                "visitor_location": "geoip",
                "visitor_geoip_file": server.root.join("nothing.mmdb").display().to_string(),
            } })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(refused.to_string().contains("GeoIP"), "{refused}");
    let geoip = server.root.join("city.mmdb");
    std::fs::write(
        &geoip,
        mmdb::build(&[
            ([198, 51, 100, 0], 24, "DE", Some("BE")),
            ([192, 0, 2, 0], 24, "FR", None),
        ]),
    )?;
    let (status, saved) = server
        .admin
        .send(
            "POST",
            "/api/settings",
            Some(json!({ "values": {
                "visitor_location": "geoip",
                "visitor_geoip_file": geoip.display().to_string(),
            } })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let berlin = [("x-forwarded-for", "198.51.100.7")];
    let found = told(&visit(&router, shop, hook, None, &berlin, Some("127.0.0.1")).await);
    assert_eq!(found["country"], json!("DE"), "{found}");
    assert_eq!(found["region"], json!("DE-BE"), "{found}");
    let paris = told(
        &visit(
            &router,
            shop,
            hook,
            None,
            &[("x-forwarded-for", "192.0.2.9")],
            Some("127.0.0.1"),
        )
        .await,
    );
    assert_eq!(paris["country"], json!("FR"), "{paris}");
    assert_eq!(paris["region"], Value::Null, "{paris}");
    let nowhere = told(&visit(&router, shop, hook, None, &[], Some("10.9.9.9")).await);
    assert_eq!(nowhere["country"], Value::Null, "{nowhere}");

    // Replaced on disk: read again, no restart.
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(
        &geoip,
        mmdb::build(&[([198, 51, 100, 0], 24, "AT", Some("9"))]),
    )?;
    let filetime = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    std::fs::File::options()
        .write(true)
        .open(&geoip)?
        .set_modified(filetime)?;
    let moved = told(&visit(&router, shop, hook, None, &berlin, Some("127.0.0.1")).await);
    assert_eq!(moved["country"], json!("AT"), "{moved}");
    assert_eq!(moved["region"], json!("AT-9"), "{moved}");

    // The page script's tag carries where the visitor is, and the page is
    // then theirs.
    let page = visit(&router, shop, "/", None, &berlin, Some("127.0.0.1")).await;
    let html = String::from_utf8(page.body.clone()).unwrap();
    assert!(
        html.contains("data-country=\"AT\" data-region=\"AT-9\"></script></head>"),
        "{html}"
    );
    assert_eq!(page.headers[header::CACHE_CONTROL], "private, no-cache");
    // Unknown, it is not on the tag.
    let page = visit(&router, shop, "/", None, &[], None).await;
    let html = String::from_utf8(page.body).unwrap();
    assert!(!html.contains("data-country"), "{html}");
    Ok(())
}

/// TODO-web-analytics WA1.10: the visitor of a write. A REST insert from a
/// browser carrying the visitor cookie fills a `visitor()` default with its id,
/// and the module action its insert trigger runs is given it as `visitor`; an
/// insert with no cookie, and a run with no request, carry `null`.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn a_write_carries_the_visitor_of_its_request() -> sc_error::Result<()> {
    use sc_api::schema_edit::{self, ApplyOptions, FieldSpec, Operation, TableSettings};
    if !have_npm() {
        eprintln!("skipping: npm is not on the PATH");
        return Ok(());
    }
    let mut server = setup("write-visitor").await?;
    let (status, installed) = server
        .admin
        .send(
            "POST",
            "/api/modules",
            Some(json!({
                "source": "local",
                "location": fixture("page-script-module").display().to_string(),
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{installed}");
    sc_catalog::bootstrap_table_meta(&server.catalog).await?;
    sc_catalog::bootstrap_field_meta(&server.catalog).await?;
    let field = |name: &str, type_name: &str| FieldSpec {
        name: name.into(),
        type_name: type_name.into(),
        ..FieldSpec::default()
    };
    schema_edit::apply(
        &server.catalog,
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
                field("item", "text"),
                FieldSpec {
                    default_expression: Some("visitor()".into()),
                    ..field("visitor", "text")
                },
            ],
        }],
        &ApplyOptions::default(),
    )
    .await?;
    let dispatcher = server.apps.triggers().expect("triggers").clone();
    let mut trigger = sc_action::Trigger::new(
        "record the visitor",
        sc_action::EventKind::Insert,
        "record_visitor",
    );
    trigger.channel = Some("orders".into());
    sc_action::save_trigger(&server.catalog, &dispatcher.registry(), &trigger).await?;
    dispatcher.reload(&server.catalog).await?;

    let framework = Arc::new(CodeFramework::new(
        "code",
        AssetBundle::new().with("index.html", "<!doctype html><h1>Shop</h1>"),
    ));
    server.apps.mount(MountedApp::new_with(
        Application::new("Shop", "shop", FrameworkRef::new("code"))
            .with_table("orders".to_owned())
            .with_api(sc_app::ApiConfig::new("rest", "/api")),
        framework,
        &server.catalog,
        server.apps.evaluator(),
        server.apps.triggers(),
    )?)?;

    // A browser's insert, with its CSRF pair and, or not, a visitor cookie.
    let order = |item: &str, visitor: Option<&str>| {
        let mut cookie = format!("{CSRF_COOKIE}=tok");
        if let Some(id) = visitor {
            cookie.push_str(&format!("; sc_visitor={id}"));
        }
        Request::builder()
            .method("POST")
            .uri("/api/orders")
            .header(header::HOST, "shop.example.com")
            .header(header::COOKIE, cookie)
            .header(CSRF_HEADER, "tok")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "item": item }).to_string()))
            .unwrap()
    };
    let id = "0123456789abcdef0123456789abcdef";
    for (item, visitor) in [("book", Some(id)), ("pen", None)] {
        let response = server
            .router
            .clone()
            .oneshot(order(item, visitor))
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        assert!(
            status.is_success(),
            "{status}: {}",
            String::from_utf8_lossy(&bytes)
        );
        let row: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            row["visitor"],
            visitor.map_or(Value::Null, |v| json!(v)),
            "{row}"
        );
    }
    // A run no browser request caused: no visitor.
    dispatcher
        .run_trigger(
            &server.catalog,
            "record the visitor",
            json!({}),
            sc_catalog::Authority::system("test"),
        )
        .await?;

    let table = server.catalog.get("pagescript_seen")?.expect("declared");
    let mut seen = Vec::new();
    for _ in 0..100 {
        let rows = sc_access::rows::list_rows(
            &server.catalog,
            &table,
            sc_catalog::Unchecked::system("test"),
        )
        .await?;
        seen = rows.as_array().cloned().unwrap_or_default();
        if seen.len() >= 3 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let mut pairs: Vec<(Value, Value)> = seen
        .iter()
        .map(|r| (r["item"].clone(), r["visitor"].clone()))
        .collect();
    pairs.sort_by_key(|(item, _)| item.to_string());
    assert_eq!(
        pairs,
        [
            (json!("book"), json!(id)),
            (json!("pen"), Value::Null),
            (Value::Null, Value::Null),
        ],
        "{seen:?}"
    );
    Ok(())
}

/// TODO-web-analytics WA1.11: a server-rendered site (the Astro module's
/// framework, its body written by hand in the shape its build writes) gets the
/// page script's tag on a page it renders, on a prerendered page served as a
/// file, and on its 404 page; a fragment it answers does not, and a revalidated
/// page with the tags is still a `304`.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn a_page_script_reaches_a_server_rendered_sites_pages() -> sc_error::Result<()> {
    if !have_npm() {
        eprintln!("skipping: npm is not on the PATH");
        return Ok(());
    }
    let mut server = setup("rendered").await?;
    let (status, installed) = server
        .admin
        .send(
            "POST",
            "/api/modules",
            Some(json!({
                "source": "local",
                "location": fixture("page-script-module").display().to_string(),
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{installed}");
    let path = installed["page_scripts"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    let entry = r#"
const page = (title, status = 200) => ({
  status, cache: true, headers: [["content-type", "text/html; charset=utf-8"]],
  body: "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>" + title +
        "</title></head><body><h1>" + title + "</h1></body></html>",
});
if (request.mode === "prerender-list") return { paths: [], refresh: [] };
if (request.path === "/") return page("Home");
if (request.path === "/fragment") {
  return { status: 200, cache: true, headers: [["content-type", "text/html"]], body: "<li>one</li>" };
}
return page("Not found", 404);
"#;
    let prerendered =
        "<!DOCTYPE html><html><head><title>About</title></head><body>about</body></html>";
    let bundle = AssetBundle::new()
        .with("about/index.html", prerendered)
        .with("_server/entry.js", entry);
    let spec = sc_app::BuildSpec {
        command: "npm".to_owned(),
        args: vec!["run".to_owned(), "build".to_owned()],
        source_dir: "site".to_owned(),
        output_dir: "site/dist".to_owned(),
        install: None,
        server_entry: Some("_server/entry.js".to_owned()),
    };
    let app = Application::new("Site", "site", FrameworkRef::new("astro")).attribute(
        sc_app::PAGE_SCRIPTS_ATTRIBUTE,
        json!(["@saltcorn-test/pagescript:collect"]),
    );
    let framework =
        sc_app::mount_code_framework(&app, bundle, spec, server.apps.triggers().cloned())?;
    server.apps.mount(MountedApp::new_with(
        app,
        framework,
        &server.catalog,
        server.apps.evaluator(),
        server.apps.triggers(),
    )?)?;
    let host = "site.example.com";
    let tag = format!("<script defer src=\"{path}\"></script></head>");

    let rendered = browse(&server.router, host, "/", None).await;
    assert_eq!(rendered.status, StatusCode::OK);
    let html = String::from_utf8(rendered.body.clone()).unwrap();
    assert!(
        html.contains(&format!("<title>Home</title>{tag}")),
        "{html}"
    );
    assert_eq!(html.matches("<script").count(), 1, "{html}");

    let about = browse(&server.router, host, "/about/", None).await;
    assert_eq!(about.status, StatusCode::OK);
    let html = String::from_utf8(about.body.clone()).unwrap();
    assert!(
        html.contains(&format!("<title>About</title>{tag}")),
        "{html}"
    );
    // Revalidated with the tagged ETag it was given: still unchanged.
    let etag = about.headers[header::ETAG].to_str().unwrap().to_owned();
    assert!(etag.contains("-ps"), "{etag}");
    let again = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/about/")
                .header(header::HOST, host)
                .header(header::IF_NONE_MATCH, &etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(again.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(again.headers()[header::ETAG], etag.as_str());

    let missing = browse(&server.router, host, "/nowhere", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let html = String::from_utf8(missing.body).unwrap();
    assert!(html.contains(&tag), "{html}");

    let fragment = browse(&server.router, host, "/fragment", None).await;
    assert_eq!(fragment.body, b"<li>one</li>");
    Ok(())
}

/// TODO-web-analytics WA9.1, WA9.4: a page asks what may be done with its
/// visitor, and announces what they did, to the modules whose page script the
/// application has switched on. A check that fails, does not answer in time or
/// answers half is a no; a module with nothing to say, and an application that
/// switched nothing on, leave the page to itself. The list of crawlers is the
/// server's (WA9.3).
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn a_page_asks_the_modules_about_its_visitor() -> sc_error::Result<()> {
    if !have_npm() {
        eprintln!("skipping: npm is not on the PATH");
        return Ok(());
    }
    let mut server = setup("visitors").await?;
    let (status, installed) = server
        .admin
        .send(
            "POST",
            "/api/modules",
            Some(json!({
                "source": "local",
                "location": fixture("visitors-module").display().to_string(),
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{installed}");
    // Its own cookie it may read; the server's it may not, and is told so.
    assert!(
        installed["issues"]
            .to_string()
            .contains("`visitors` may not use the cookie `sc_session`"),
        "{installed}"
    );
    let entry = r#"
if (request.mode === "prerender-list") return { paths: [], refresh: [] };
const said = request.path.startsWith("/event/")
  ? await db.__scSend({ op: "visitor", what: "event", name: request.path.slice(7),
                        path: "/offer", props: { order: 7 }, browser: false })
  : await db.__scSend({ op: "visitor", what: "check", path: request.path });
return { status: 200, cache: true, headers: [["content-type", "application/json"]],
         body: JSON.stringify({ said, crawler: request.crawler }) };
"#;
    for (name, scripts) in [
        ("site", json!(["@saltcorn-test/visitors:s"])),
        ("plain", json!([])),
        ("gone", json!(["@saltcorn-test/uninstalled:s"])),
    ] {
        let spec = sc_app::BuildSpec {
            command: "npm".to_owned(),
            args: vec!["run".to_owned(), "build".to_owned()],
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
            server.apps.triggers().cloned(),
        )?;
        server.apps.mount(MountedApp::new_with(
            app,
            framework,
            &server.catalog,
            server.apps.evaluator(),
            server.apps.triggers(),
        )?)?;
    }
    let router = server.router.clone();
    let ask = async |host: &str, path: &str, cookie: Option<&str>, ua: &str| -> Value {
        let mut builder = Request::builder()
            .uri(path)
            .header(header::HOST, host)
            .header(header::USER_AGENT, ua);
        if let Some(cookie) = cookie {
            builder = builder.header(header::COOKIE, cookie);
        }
        let response = router
            .clone()
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert!(response.headers().get("x-render-cache").is_none());
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    };
    let ua = "Mozilla/5.0 Chrome/131.0";
    let visitor = "c".repeat(32);
    let cookie = format!("sc_visitor={visitor}; say_choice=yes; other=1");
    let no = json!({ "count": false, "identify": false });

    let fresh = ask("site.example.com", "/", None, ua).await;
    assert_eq!(fresh["said"], json!({ "count": true, "identify": false }));
    assert_eq!(fresh["crawler"], json!(false));
    // Asked again for the next visitor: no page that asked is kept.
    let known = ask("site.example.com", "/", Some(&cookie), ua).await;
    assert_eq!(known["said"], json!({ "count": true, "identify": true }));
    let robot = ask("site.example.com", "/", Some(&cookie), "Googlebot/2.1").await;
    assert_eq!(robot["crawler"], json!(true));
    assert_eq!(robot["said"]["count"], json!(false), "told as req.crawler");
    let half = ask("site.example.com", "/half", Some(&cookie), ua).await;
    assert_eq!(half["said"], json!({ "count": true, "identify": false }));
    for path in ["/throw", "/slow"] {
        let said = ask("site.example.com", path, Some(&cookie), ua).await;
        assert_eq!(said["said"], no, "{path}");
    }
    for (host, path) in [
        ("site.example.com", "/null"),
        ("plain.example.com", "/"),
        ("gone.example.com", "/"),
    ] {
        let said = ask(host, path, Some(&cookie), ua).await;
        assert_eq!(said["said"], Value::Null, "{host}{path}");
    }

    let told = ask("site.example.com", "/event/signup", Some(&cookie), ua).await;
    assert_eq!(told["said"], json!(true));
    // A module that fails to record it does not fail the page.
    ask("site.example.com", "/event/bad", Some(&cookie), ua).await;
    let nobody = ask("plain.example.com", "/event/signup", Some(&cookie), ua).await;
    assert_eq!(nobody["said"], json!(false));
    let table = server.catalog.get("say_events").unwrap().unwrap();
    let rows = sc_access::rows::list_rows(
        &server.catalog,
        &table,
        sc_catalog::Unchecked::system("test"),
    )
    .await?;
    let rows = rows.as_array().cloned().unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["name"], json!("signup"));
    assert_eq!(
        rows[0]["told"],
        json!({ "path": "/offer", "props": { "order": 7 }, "browser": false,
                "visitor": visitor, "cookies": { "say_choice": "yes" } })
    );
    Ok(())
}

/// TODO-web-analytics WA1.11: a Saltcorn UI application's page gets the page
/// script's tag too. Needs the built Saltcorn UI bundle, and skips without it.
#[tokio::test]
async fn a_page_script_reaches_a_saltcorn_ui_page() -> sc_error::Result<()> {
    if !have_npm() {
        eprintln!("skipping: npm is not on the PATH");
        return Ok(());
    }
    let Some(bundle) = saltcorn_ui_bundle() else {
        eprintln!("skipping: the Saltcorn UI bundle is not built");
        return Ok(());
    };
    let mut server = setup_with("saltcorn-ui", Some(bundle)).await?;
    sc_catalog::bootstrap_table_meta(&server.catalog).await?;
    sc_catalog::bootstrap_field_meta(&server.catalog).await?;
    sc_viewpattern::bootstrap(&server.catalog).await?;
    let (status, installed) = server
        .admin
        .send(
            "POST",
            "/api/modules",
            Some(json!({
                "source": "local",
                "location": fixture("page-script-module").display().to_string(),
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{installed}");
    let path = installed["page_scripts"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    let app = Application::new("Books", "books", FrameworkRef::new("saltcorn-ui")).attribute(
        sc_app::PAGE_SCRIPTS_ATTRIBUTE,
        json!(["@saltcorn-test/pagescript:collect"]),
    );
    sc_server::build_and_mount(&server.apps, app).await?;
    let page = browse(&server.router, "books.example.com", "/", None).await;
    let html = String::from_utf8(page.body).unwrap();
    assert!(
        html.contains(&format!("<script defer src=\"{path}\"></script></head>")),
        "{}: {html}",
        page.status
    );
    Ok(())
}
