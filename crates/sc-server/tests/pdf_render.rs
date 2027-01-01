//! `pdf.render`'s HTML over the server's browser (TODO-pdf PD1.2–PD1.4): a
//! server with no base domain still renders, with JavaScript off and every
//! request answered by interception, and the same content gives the same file.
//!
//! Skipped, saying so, where the machine has no headless Chromium.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use sc_auth::SessionStore;
use sc_catalog::Catalog;
use sc_db::DatabaseDriver;
use sc_db_sqlite::SqliteDriver;
use sc_pdf::{Asset, Finish, PageSetup, PdfRenderer, RenderJob, RenderSource, Viewer};
use sc_server::{AppMounts, ChromiumDriver, DriverConfig, detect_browser, install_pdf_renderer};
use sc_test_harness::Teardown;
use sc_types::Role;

/// A 1×1 PNG.
const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

fn browser(test: &str) -> Option<PathBuf> {
    match detect_browser(None) {
        Ok(path) => Some(path),
        Err(reason) => {
            eprintln!("skipping {test}: no headless Chromium on this machine ({reason})");
            None
        }
    }
}

struct Env {
    catalog: Arc<Catalog>,
    driver: Arc<ChromiumDriver>,
    _teardown: Teardown,
}

/// A driver as `serve_browser` makes one for a server without a base domain,
/// installed on a catalog over SQLite.
async fn setup(executable: PathBuf) -> Env {
    let database = Arc::new(SqliteDriver::open_in_memory().unwrap());
    let catalog = Arc::new(
        Catalog::init(database as Arc<dyn DatabaseDriver>)
            .await
            .unwrap(),
    );
    let teardown = Teardown::new();
    teardown.add(catalog.teardown_hook());
    sc_auth::bootstrap(&catalog).await.unwrap();
    let apps = Arc::new(AppMounts::new(catalog.clone()));
    let sessions = Arc::new(SessionStore::database(catalog.clone()));
    let driver = Arc::new(ChromiumDriver::new(
        DriverConfig {
            executable,
            // As the other browser tests: CI runners block the user namespaces
            // Chromium's sandbox needs.
            sandbox: false,
            contexts: 1,
            pdf_renders: 2,
            base_domain: None,
            port: 0,
            certificate_pin: String::new(),
        },
        sessions,
        apps,
    ));
    install_pdf_renderer(&catalog, &driver);
    Env {
        catalog,
        driver,
        _teardown: teardown,
    }
}

fn job(html: &str, assets: Vec<Asset>) -> RenderJob {
    RenderJob {
        source: RenderSource::Html {
            html: html.to_owned(),
            css: None,
            assets,
            app: None,
            viewer: Viewer {
                role: Role::PUBLIC,
                user: None,
            },
        },
        page: PageSetup::default(),
        title: Some("A test".to_owned()),
        lang: Some("en-GB".to_owned()),
        deadline: Instant::now() + Duration::from_secs(30),
    }
}

async fn render(env: &Env, html: &str, assets: Vec<Asset>) -> sc_error::Result<Vec<u8>> {
    let renderer = env
        .catalog
        .extension::<PdfRenderer>()
        .expect("the renderer is on the catalog");
    renderer.0.render(job(html, assets)).await
}

fn images(bytes: &[u8]) -> usize {
    let doc = lopdf::Document::load_mem(bytes).unwrap();
    doc.objects
        .values()
        .filter(|object| {
            object.as_stream().is_ok_and(|stream| {
                stream
                    .dict
                    .get(b"Subtype")
                    .and_then(lopdf::Object::as_name)
                    .is_ok_and(|name| name == b"Image")
            })
        })
        .count()
}

fn pixel() -> Vec<u8> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(PIXEL)
        .unwrap()
}

/// A fragment prints, with its images from `assets` and a `data:` URL, and a
/// script in it never runs: it would have added three pages.
#[tokio::test]
async fn html_prints_without_a_base_domain_with_its_assets_and_no_javascript() {
    let Some(executable) = browser("html_prints_without_a_base_domain") else {
        return;
    };
    let env = setup(executable).await;
    let html = format!(
        "<h1>Minutes</h1><p>Present: all.</p>\
         <img src=\"logo.png\" width=\"40\"> <img src=\"data:image/png;base64,{PIXEL}\" width=\"40\">\
         <link rel=\"stylesheet\" href=\"/print.css\">\
         <script>for (let i = 0; i < 3; i++) {{ const d = document.createElement('div'); \
         d.style.breakBefore = 'page'; d.textContent = 'added'; document.body.append(d); }}</script>"
    );
    let assets = vec![
        Asset {
            url: "logo.png".to_owned(),
            source: "files/logo.png".to_owned(),
            bytes: pixel(),
        },
        Asset {
            url: "/print.css".to_owned(),
            source: "files/print.css".to_owned(),
            bytes: b"h1 { color: navy }".to_vec(),
        },
    ];
    let bytes = render(&env, &html, assets).await.unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    assert_eq!(
        sc_pdf::page_count(&bytes).unwrap(),
        1,
        "the script did not run"
    );
    assert!(images(&bytes) >= 1, "the logo was printed");
    env.driver.shutdown();
}

/// Each request the HTML may not make fails the render, naming its URL.
#[tokio::test]
async fn an_outside_url_a_missing_asset_and_a_frame_each_fail_by_name() {
    let Some(executable) = browser("an_outside_url_a_missing_asset_and_a_frame") else {
        return;
    };
    let env = setup(executable).await;
    for (html, named) in [
        (
            "<img src=\"https://example.com/tracker.png\">",
            "https://example.com/tracker.png",
        ),
        ("<p>Signed</p><img src=\"signature.png\">", "signature.png"),
        (
            "<iframe src=\"https://example.com/page\"></iframe>",
            "https://example.com/page",
        ),
        ("<iframe src=\"inner.html\"></iframe>", "inner.html"),
    ] {
        let error = render(&env, html, Vec::new())
            .await
            .expect_err(html)
            .to_string();
        assert!(error.contains(named), "{html}: {error}");
    }
    let error = render(&env, "<iframe src=\"inner.html\"></iframe>", Vec::new())
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("frame"), "{error}");
    env.driver.shutdown();
}

/// Nothing an HTML part names reaches the network, even an address the
/// browser would not have to resolve.
#[tokio::test]
async fn nothing_reaches_the_network() {
    let Some(executable) = browser("nothing_reaches_the_network") else {
        return;
    };
    let env = setup(executable).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let connections = Arc::new(AtomicUsize::new(0));
    let counted = connections.clone();
    let accepting = sc_catalog::spawn_scoped(async move {
        while listener.accept().await.is_ok() {
            counted.fetch_add(1, Ordering::SeqCst);
        }
    });
    let html = format!(
        "<img src=\"http://127.0.0.1:{port}/a.png\">\
         <link rel=\"stylesheet\" href=\"http://localhost:{port}/b.css\">\
         <iframe src=\"http://127.0.0.1:{port}/c\"></iframe>"
    );
    let error = render(&env, &html, Vec::new())
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains(&format!("127.0.0.1:{port}/a.png")),
        "{error}"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(connections.load(Ordering::SeqCst), 0);
    accepting.abort();
    env.driver.shutdown();
}

/// The same content, rendered twice in one browser and again after the
/// browser restarts, finishes to the same bytes (§6).
#[tokio::test]
async fn the_same_content_gives_the_same_file_in_one_browser_and_after_a_restart() {
    let Some(executable) = browser("the_same_content_gives_the_same_file") else {
        return;
    };
    let env = setup(executable).await;
    let html = "<h1>Board minutes</h1><h2>Apologies</h2><ul><li>None</li></ul>\
                <h2>Accounts</h2><table><tr><th>Item</th><th>£</th></tr>\
                <tr><td>Rent</td><td>1,200</td></tr></table>\
                <p>Zażółć gęślą jaźń · 会议记录</p>";
    let finish = Finish {
        title: Some("Board minutes"),
        lang: Some("en-GB"),
        date: None,
        archival: false,
    };
    // Between the first two, another document in the same browser. Chromium
    // writes structure IDs (`node00000016`) from DOM node numbers; a context
    // per render keeps them the same, which this checks (§6, PD1.4).
    let other: String = (0..200)
        .map(|i| format!("<h2>Item {i}</h2><p>Text <b>{i}</b> <a href=\"#x{i}\">link</a></p>"))
        .collect();
    let mut files = Vec::new();
    for (i, restart) in [false, false, true].into_iter().enumerate() {
        if restart {
            env.driver.shutdown();
        }
        if i == 1 {
            render(&env, &other, Vec::new()).await.unwrap();
        }
        let bytes = render(&env, html, Vec::new()).await.unwrap();
        files.push(sc_pdf::finish(&bytes, &finish).unwrap());
    }
    assert_eq!(files[0].pages, 1);
    assert_eq!(files[0].sha256, files[1].sha256, "twice in one browser");
    assert_eq!(files[0].sha256, files[2].sha256, "after a restart");
    assert!(files[0].bytes == files[2].bytes);
    env.driver.shutdown();
}

// ---- Application pages (§7.2, PD1.5) -------------------------------------

const BASE_DOMAIN: &str = "example.app";
const ALICE: &str = "alice@example.com";
const BOB: &str = "bob@example.com";

/// The notes application's last build, as `view_app`'s tests have it: a list
/// read through the REST API, under an ownership formula, then `loaded`.
const INDEX_HTML: &str = r#"<!doctype html>
<html><head><title>Notes</title></head><body>
<h1>Notes</h1>
<ul id="notes"></ul>
<script src="/app.js"></script>
</body></html>
"#;

const APP_JS: &str = r#"
setTimeout(() => fetch('/api/notes').then((r) => r.json()).then((rows) => {
  for (const row of rows) {
    const li = document.createElement('li');
    li.textContent = row.title;
    document.getElementById('notes').appendChild(li);
  }
  const done = document.createElement('p');
  done.id = 'loaded';
  done.textContent = 'all loaded';
  document.body.appendChild(done);
}), 200);
"#;

/// A page whose script sends a visitor to the sign-in page (from a file: the
/// application's policy runs no inline script).
const PRIVATE_HTML: &str = r#"<!doctype html>
<html><head><title>Private</title></head><body>
<script src="/private.js"></script>
</body></html>
"#;

struct AppEnv {
    catalog: Arc<Catalog>,
    driver: Arc<ChromiumDriver>,
    _teardown: Teardown,
}

/// A server with a base domain: `serve_browser` starts the driver with its
/// loopback listener and installs the renderer.
async fn app_setup(tag: &str, executable: PathBuf) -> AppEnv {
    use sc_app::{ApiConfig, Application, FrameworkRef};
    use sc_catalog::{FileStoreId, TableMeta};

    let teardown = Teardown::new();
    let dir = std::env::temp_dir().join(format!(
        "sc-pdf-render-{}-{tag}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let web = dir.join("web");
    std::fs::create_dir_all(web.join("dist")).unwrap();
    std::fs::write(web.join("dist/index.html"), INDEX_HTML).unwrap();
    std::fs::write(web.join("dist/app.js"), APP_JS).unwrap();
    std::fs::write(web.join("dist/private.html"), PRIVATE_HTML).unwrap();
    std::fs::write(web.join("dist/private.js"), "location.replace('/login');\n").unwrap();
    let removed = dir.clone();
    teardown.add(move || {
        std::fs::remove_dir_all(&removed).ok();
    });

    let database = Arc::new(SqliteDriver::open(dir.join("notes.db")).unwrap());
    for sql in [
        "CREATE TABLE notes (id integer primary key autoincrement, title text not null, owner text)",
        "INSERT INTO notes (title, owner) VALUES ('alice note', 'alice@example.com'), \
         ('bob note', 'bob@example.com')",
    ] {
        database
            .query(&sc_query::Statement::raw(
                sc_query::TrustedSql::composed(sql),
                Vec::new(),
            ))
            .await
            .unwrap()
            .try_collect()
            .await
            .unwrap();
    }
    let catalog = Arc::new(
        Catalog::init(database as Arc<dyn DatabaseDriver>)
            .await
            .unwrap(),
    );
    teardown.add(catalog.teardown_hook());
    sc_auth::bootstrap(&catalog).await.unwrap();
    sc_catalog::bootstrap_table_meta(&catalog).await.unwrap();
    sc_catalog::bootstrap_field_meta(&catalog).await.unwrap();
    sc_catalog::bootstrap_file_stores(&catalog).await.unwrap();
    sc_app::bootstrap(&catalog).await.unwrap();
    catalog
        .connect_file_store(Arc::new(
            sc_files::LocalFileStore::new("apps", &dir).unwrap(),
        ))
        .unwrap();
    sc_auth::save_role(&catalog, &sc_auth::RoleDef::new(Role::of(80), "Member"))
        .await
        .unwrap();
    for email in [ALICE, BOB] {
        sc_auth::create_user(&catalog, email, "a-password", Role::of(80))
            .await
            .unwrap();
    }
    let mut meta = TableMeta::new("notes").access(Role::ADMIN, Role::ADMIN);
    meta.set_ownership_formula(Some("owner === user.email"));
    sc_catalog::save_table_meta(&catalog, &meta).await.unwrap();
    let framework = FrameworkRef::new("code")
        .with("store", "apps")
        .with("source", "web")
        .with("output", "web/dist")
        .with("command", "true");
    let app = Application::new("Notes", "notes", framework)
        .with_table("notes".to_owned())
        .with_file_store(FileStoreId("apps".to_owned()))
        .with_api(ApiConfig::new("rest", "/api"));
    sc_app::save_application(&catalog, &app).await.unwrap();

    let apps = Arc::new(
        AppMounts::new(catalog.clone())
            .with_evaluator(sc_server::default_js_evaluator())
            .with_base_domain(Some(BASE_DOMAIN.to_owned())),
    );
    sc_server::mount_all(&apps).await;
    let sessions = Arc::new(SessionStore::database(catalog.clone()));
    let config = sc_server::ServerConfig {
        base_domain: Some(BASE_DOMAIN.to_owned()),
        browser: Some(executable),
        browser_sandbox: false,
        ..sc_server::ServerConfig::default()
    };
    let driver = sc_server::serve_browser(
        &config,
        &sc_api::admin_endpoints(),
        &sc_server::admin_handlers(catalog.clone(), apps.clone()),
        &sessions,
        &apps,
    )
    .await
    .unwrap()
    .expect("a browser was found, so the driver starts");
    assert!(
        catalog.extension::<PdfRenderer>().is_some(),
        "serve_browser installs the renderer"
    );
    AppEnv {
        catalog,
        driver,
        _teardown: teardown,
    }
}

async fn user_viewer(catalog: &Catalog, email: &str) -> Viewer {
    let user = sc_auth::load_user_by_email(catalog, email)
        .await
        .unwrap()
        .expect("the user");
    Viewer {
        role: user.role(),
        user: Some(user.fields_json()),
    }
}

async fn render_page(
    env: &AppEnv,
    path: &str,
    viewer: Viewer,
    wait_for: Option<&str>,
) -> sc_error::Result<Vec<u8>> {
    let renderer = env.catalog.extension::<PdfRenderer>().unwrap();
    renderer
        .0
        .render(RenderJob {
            source: RenderSource::App {
                app: "notes".to_owned(),
                path: path.to_owned(),
                viewer,
                wait_for: wait_for.map(str::to_owned),
            },
            page: PageSetup::default(),
            title: None,
            lang: None,
            deadline: Instant::now() + Duration::from_secs(30),
        })
        .await
}

fn text_of(bytes: &[u8]) -> String {
    let doc = lopdf::Document::load_mem(bytes).unwrap();
    let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
    doc.extract_text(&pages).unwrap_or_default()
}

async fn sessions_of(catalog: &Catalog, email: &str) -> usize {
    let user = sc_auth::load_user_by_email(catalog, email)
        .await
        .unwrap()
        .unwrap();
    let rows = catalog
        .primary(sc_catalog::Unchecked::system("test"))
        .query(&sc_query::Statement::raw(
            sc_query::TrustedSql::composed(format!(
                "SELECT user_id FROM {}",
                sc_auth::SESSIONS_TABLE
            )),
            Vec::new(),
        ))
        .await
        .unwrap()
        .try_collect()
        .await
        .unwrap();
    rows.iter()
        .filter(|row| match row.get("user_id") {
            Some(sc_query::Value::Uuid(id)) => *id == user.id(),
            Some(sc_query::Value::Text(id)) => *id == user.id().to_string(),
            _ => false,
        })
        .count()
}

/// The page is printed as the user it is opened as, once its script has
/// fetched their rows — Bob's note, not Alice's — and the session it was
/// opened with is gone afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn an_application_page_prints_as_its_user_and_the_session_goes_after() {
    let Some(executable) = browser("an_application_page_prints_as_its_user") else {
        return;
    };
    let env = app_setup("user", executable).await;
    let bytes = render_page(
        &env,
        "/",
        user_viewer(&env.catalog, BOB).await,
        Some("#loaded"),
    )
    .await
    .unwrap();
    let text = text_of(&bytes);
    assert!(text.contains("bob note"), "{text}");
    assert!(text.contains("all loaded"), "{text}");
    assert!(!text.contains("alice note"), "{text}");

    let mut left = usize::MAX;
    for _ in 0..50 {
        left = sessions_of(&env.catalog, BOB).await;
        if left == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(left, 0, "the render's session is gone");
    assert_eq!(env.driver.open_contexts(), 0);

    // Alice sees hers.
    let bytes = render_page(
        &env,
        "/",
        user_viewer(&env.catalog, ALICE).await,
        Some("#loaded"),
    )
    .await
    .unwrap();
    let text = text_of(&bytes);
    assert!(
        text.contains("alice note") && !text.contains("bob note"),
        "{text}"
    );
    env.driver.shutdown();
}

/// A page that lands on the login page, a path that is not one, and a
/// selector that never appears are each an error, not a PDF.
#[tokio::test(flavor = "multi_thread")]
async fn a_login_page_a_bad_path_and_a_missing_selector_are_errors() {
    let Some(executable) = browser("a_login_page_a_bad_path") else {
        return;
    };
    let env = app_setup("login", executable).await;
    let visitor = Viewer {
        role: Role::PUBLIC,
        user: None,
    };
    let error = render_page(&env, "/private.html", visitor.clone(), None)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("login page"), "{error}");
    assert!(error.contains("visitor"), "{error}");

    let error = render_page(&env, "https://example.com/", visitor.clone(), None)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("`path`"), "{error}");

    let renderer = env.catalog.extension::<PdfRenderer>().unwrap();
    let error = renderer
        .0
        .render(RenderJob {
            source: RenderSource::App {
                app: "notes".to_owned(),
                path: "/".to_owned(),
                viewer: visitor,
                wait_for: Some("#never".to_owned()),
            },
            page: PageSetup::default(),
            title: None,
            lang: None,
            deadline: Instant::now() + Duration::from_secs(3),
        })
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("`#never`"), "{error}");
    assert!(error.contains("timeout_ms"), "{error}");
    env.driver.shutdown();
}

/// Without a base domain, HTML renders (above) but an application page is
/// refused, saying why.
#[tokio::test]
async fn an_application_page_needs_a_base_domain() {
    let Some(executable) = browser("an_application_page_needs_a_base_domain") else {
        return;
    };
    let env = setup(executable).await;
    let error = env
        .catalog
        .extension::<PdfRenderer>()
        .unwrap()
        .0
        .render(RenderJob {
            source: RenderSource::App {
                app: "notes".to_owned(),
                path: "/".to_owned(),
                viewer: Viewer {
                    role: Role::PUBLIC,
                    user: None,
                },
                wait_for: None,
            },
            page: PageSetup::default(),
            title: None,
            lang: None,
            deadline: Instant::now() + Duration::from_secs(5),
        })
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("--base-domain"), "{error}");
}
