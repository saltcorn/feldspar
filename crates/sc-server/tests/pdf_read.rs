//! `pdf.text` over what the server's own browser prints (TODO-pdf PD6.2, the
//! §4 prototype's finding): Chromium draws no space between table cells and
//! draws right-to-left text glyph by glyph in visual order, and the text
//! read back has its cells apart and its Arabic in reading order.
//!
//! Skipped, saying so, where the machine has no headless Chromium.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sc_auth::SessionStore;
use sc_catalog::Catalog;
use sc_db::DatabaseDriver;
use sc_db_sqlite::SqliteDriver;
use sc_pdf::{PageSetup, PdfRenderer, RenderJob, RenderSource, Viewer};
use sc_server::{AppMounts, ChromiumDriver, DriverConfig, detect_browser, install_pdf_renderer};
use sc_test_harness::Teardown;
use sc_types::Role;

fn browser(test: &str) -> Option<PathBuf> {
    match detect_browser(None) {
        Ok(path) => Some(path),
        Err(reason) => {
            eprintln!("skipping {test}: no headless Chromium on this machine ({reason})");
            None
        }
    }
}

/// `html` printed by a driver as `serve_browser` makes one.
async fn print(executable: PathBuf, html: &str) -> Vec<u8> {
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
            sandbox: false,
            contexts: 1,
            pdf_renders: 1,
            base_domain: None,
            port: 0,
            certificate_pin: String::new(),
        },
        sessions,
        apps,
    ));
    install_pdf_renderer(&catalog, &driver);
    let renderer = catalog.extension::<PdfRenderer>().unwrap();
    let job = RenderJob {
        source: RenderSource::Html {
            html: html.to_owned(),
            css: None,
            assets: Vec::new(),
            app: None,
            viewer: Viewer {
                role: Role::PUBLIC,
                user: None,
            },
        },
        page: PageSetup::default(),
        title: Some("Reading".to_owned()),
        lang: Some("en-GB".to_owned()),
        deadline: Instant::now() + Duration::from_secs(30),
    };
    let bytes = renderer.0.render(job).await.unwrap();
    drop(driver);
    bytes
}

#[tokio::test]
async fn a_printed_table_and_arabic_read_back_in_order() {
    let Some(executable) = browser("a_printed_table_and_arabic_read_back_in_order") else {
        return;
    };
    let bytes = print(
        executable,
        r#"<div style="font-family: 'DejaVu Sans'">
             <h1>Annual report</h1>
             <table style="border-collapse: collapse">
               <tr><td>Name</td><td>Role</td><td>Since</td></tr>
               <tr><td>Ann Lee</td><td>Treasurer</td><td>2024</td></tr>
             </table>
             <p dir="rtl" lang="ar">التقرير السنوي 2026</p>
             <p>The word <span lang="ar">سنة</span> means year.</p>
           </div>"#,
    )
    .await;
    let pages = sc_pdf::text(&bytes, None).unwrap();
    assert_eq!(pages.len(), 1);
    let lines: Vec<&str> = pages[0].text.lines().collect();
    assert_eq!(
        lines,
        [
            "Annual report",
            "Name Role Since",
            "Ann Lee Treasurer 2024",
            "التقرير السنوي 2026",
            "The word سنة means year.",
        ],
        "{}",
        pages[0].text
    );
    // And it draws: an A4 page, 300 pixels wide.
    let thumbnail = sc_pdf::thumbnail(&bytes, 1, 300).unwrap();
    assert_eq!((thumbnail.width, thumbnail.height), (300, 424));
    assert!(thumbnail.png.starts_with(b"\x89PNG\r\n\x1a\n"));
    if let Some(path) = std::env::var_os("SC_PDF_READ_THUMBNAIL") {
        std::fs::write(path, &thumbnail.png).unwrap();
    }
}
