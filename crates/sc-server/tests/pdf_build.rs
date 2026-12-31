//! `pdf.build` over the server's real browser (TODO-pdf PD2.4): a code body
//! builds a pack of HTML parts, a contents page and a PDF it rendered
//! earlier. What Chromium writes — tags, links, page counts — is merged: the
//! numbers `data-page-of` shows are the parts' first pages, a `#part:` link
//! goes there, each part is a bookmark and a `Part` of one structure tree,
//! and the same pack is the same file.
//!
//! Skipped, saying so, where the machine has no headless Chromium.

use std::path::PathBuf;
use std::sync::Arc;

use lopdf::{Document, Object, ObjectId};
use sc_action::{ActionContext, Event, EventKind};
use sc_action_builtins::builtin_actions;
use sc_auth::SessionStore;
use sc_catalog::{Catalog, bootstrap_file_stores};
use sc_db::DatabaseDriver;
use sc_db_sqlite::SqliteDriver;
use sc_expr::{DenoEvaluator, JsEvaluator};
use sc_files::LocalFileStore;
use sc_server::{AppMounts, ChromiumDriver, DriverConfig, detect_browser, install_pdf_renderer};
use sc_test_harness::Teardown;
use sc_types::{Attrs, Role};
use serde_json::{Value as Json, json};

struct Env {
    catalog: Arc<Catalog>,
    dir: PathBuf,
    _driver: Arc<ChromiumDriver>,
    _teardown: Teardown,
}

impl Drop for Env {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

async fn setup(executable: PathBuf) -> Env {
    let dir = std::env::temp_dir().join(format!("sc-pdf-build-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let database = Arc::new(SqliteDriver::open_in_memory().unwrap());
    let catalog = Arc::new(
        Catalog::init(database as Arc<dyn DatabaseDriver>)
            .await
            .unwrap(),
    );
    let teardown = Teardown::new();
    teardown.add(catalog.teardown_hook());
    sc_auth::bootstrap(&catalog).await.unwrap();
    bootstrap_file_stores(&catalog).await.unwrap();
    catalog
        .connect_file_store(Arc::new(LocalFileStore::new("records", &dir).unwrap()))
        .unwrap();
    let apps = Arc::new(AppMounts::new(catalog.clone()));
    let sessions = Arc::new(SessionStore::database(catalog.clone()));
    let driver = Arc::new(ChromiumDriver::new(
        DriverConfig {
            executable,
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
        dir,
        _driver: driver,
        _teardown: teardown,
    }
}

async fn run(env: &Env, code: &str) -> Json {
    let engine: Arc<dyn JsEvaluator> = Arc::new(DenoEvaluator::new());
    let registry = builtin_actions().unwrap();
    let action = registry.require("run_js_code").unwrap().clone();
    let cfg: Attrs = [
        ("code".to_owned(), json!(code)),
        ("timeout_ms".to_owned(), json!(60_000)),
    ]
    .into_iter()
    .collect();
    let event = Event::new(EventKind::None).caller(Role::ADMIN, None);
    let mut ctx =
        ActionContext::new(&env.catalog, &event, &cfg, "pdf_build").with_evaluator(&engine);
    action.run(&mut ctx).await.unwrap()
}

const BUILD: &str = r##"
  const records = fs("records");
  await pdf.render(html`<h1>Accounts</h1><p>Income and spending.</p>`,
                   { to: records.open("accounts.pdf"), title: "Accounts" });
  const pack = (name) => pdf.build({
    parts: [
      { html: html`<h1>Board pack</h1><div style="break-after: page"></div><p>Second page</p>` },
      { contents: true },
      { id: "agenda", title: "Agenda",
        html: html`<h1>Agenda</h1>
                   <p>Read <a href="#part:accounts">the accounts</a> on page
                   <span data-page-of="accounts"></span>.</p>` },
      { id: "accounts", title: "Accounts", file: records.open("accounts.pdf") },
    ],
    to: records.open(name), title: "Board pack", lang: "en-GB",
  });
  const first = await pack("pack.pdf");
  const again = await pack("again.pdf");
  return { parts: first.parts, pages: first.pages, same: first.sha256 === again.sha256 };
"##;

fn page_text(doc: &Document, page: u32) -> String {
    doc.extract_text(&[page]).unwrap_or_default()
}

fn reference(object: &Object) -> Option<ObjectId> {
    object.as_reference().ok()
}

#[tokio::test]
async fn a_pack_of_html_contents_and_a_file_is_numbered_linked_and_tagged() {
    let Ok(executable) = detect_browser(None) else {
        eprintln!(
            "skipping a_pack_of_html_contents_and_a_file_is_numbered_linked_and_tagged: no headless Chromium on this machine"
        );
        return;
    };
    let env = setup(executable).await;
    let out = run(&env, BUILD).await;
    assert_eq!(out["pages"], json!(5), "{out}");
    assert_eq!(
        out["parts"],
        json!([
            { "id": "part-1", "page": 1, "pages": 2 },
            { "id": "part-2", "title": "Contents", "page": 3, "pages": 1 },
            { "id": "agenda", "title": "Agenda", "page": 4, "pages": 1 },
            { "id": "accounts", "title": "Accounts", "page": 5, "pages": 1 },
        ])
    );
    assert_eq!(out["same"], json!(true), "the same pack is the same file");

    let doc = Document::load_mem(&std::fs::read(env.dir.join("pack.pdf")).unwrap()).unwrap();
    let pages = doc.get_pages();
    let accounts_page = pages[&5];

    // The numbers are the parts' first pages.
    let contents = page_text(&doc, 3);
    assert!(
        contents.contains("Agenda") && contents.contains('4'),
        "{contents}"
    );
    assert!(
        contents.contains("Accounts") && contents.contains('5'),
        "{contents}"
    );
    let agenda = page_text(&doc, 4);
    assert!(
        agenda.contains("on page") && agenda.contains('5'),
        "{agenda}"
    );

    // A `#part:` link, on the agenda and on the contents page, goes to the
    // accounts' first page.
    for page in [3, 4] {
        let page_dict = doc.get_dictionary(pages[&page]).unwrap();
        let annots = page_dict.get(b"Annots").unwrap().as_array().unwrap();
        let to_accounts = annots.iter().filter_map(reference).any(|id| {
            let annot = doc.get_dictionary(id).unwrap();
            annot
                .get(b"Dest")
                .ok()
                .and_then(|d| d.as_array().ok())
                .and_then(|d| d.first())
                .and_then(reference)
                == Some(accounts_page)
        });
        assert!(to_accounts, "page {page} links to the accounts");
    }

    // Each titled part is a bookmark, its own headings under it; an untitled
    // part's headings (Chromium's outline of the cover) stand at the top.
    let root = doc.catalog().unwrap();
    let outlines = doc
        .get_dictionary(reference(root.get(b"Outlines").unwrap()).unwrap())
        .unwrap();
    let mut next = outlines.get(b"First").ok().and_then(reference);
    let mut titles = Vec::new();
    while let Some(id) = next {
        let item = doc.get_dictionary(id).unwrap();
        titles.push(
            String::from_utf8_lossy(item.get(b"Title").unwrap().as_str().unwrap()).into_owned(),
        );
        next = item.get(b"Next").ok().and_then(reference);
    }
    assert_eq!(titles, ["Board pack", "Contents", "Agenda", "Accounts"]);

    // One structure tree: a Document of four Parts, Chromium's tags in each.
    let tree = doc
        .get_dictionary(reference(root.get(b"StructTreeRoot").unwrap()).unwrap())
        .unwrap();
    let top = tree.get(b"K").unwrap();
    let top = match top {
        Object::Array(kids) => doc.get_dictionary(reference(&kids[0]).unwrap()).unwrap(),
        other => doc.get_dictionary(reference(other).unwrap()).unwrap(),
    };
    assert_eq!(top.get(b"S").unwrap().as_name().unwrap(), b"Document");
    let parts = top.get(b"K").unwrap().as_array().unwrap();
    assert_eq!(parts.len(), 4);
    for part in parts {
        let part = doc.get_dictionary(reference(part).unwrap()).unwrap();
        assert_eq!(part.get(b"S").unwrap().as_name().unwrap(), b"Part");
        assert!(part.get(b"K").is_ok(), "each part keeps its tags");
    }
}
