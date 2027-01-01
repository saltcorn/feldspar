//! docs/tutorial-pdf.md part 6 (TODO-pdf PD6.4): a library of papers, each
//! read by an Insert trigger as it arrives. The trigger's body and the search
//! are the tutorial's own code blocks, read from the document, so the test
//! fails when they drift apart.
//!
//! Over SQLite, with no browser: reading needs none.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::sync::Arc;

use lopdf::{Document, Object, Stream, dictionary};
use sc_action::{
    ActionContext, Event, EventKind, Trigger, TriggerBody, TriggerDispatcher, TriggerId,
    bootstrap_triggers, save_trigger,
};
use sc_action_builtins::builtin_actions;
use sc_catalog::{Catalog, DataField};
use sc_db::DatabaseDriver;
use sc_db_sqlite::SqliteDriver;
use sc_error::Result;
use sc_expr::{DenoEvaluator, JsEvaluator};
use sc_files::LocalFileStore;
use sc_test_harness::Teardown;
use sc_types::{Attrs, BasicType, Role, TypeRef};
use serde_json::{Value as Json, json};

const TUTORIAL: &str = include_str!("../../../docs/tutorial-pdf.md");

/// The first ```js block after `heading` in the tutorial.
fn code_after(heading: &str) -> String {
    let from = TUTORIAL.find(heading).expect("the tutorial has the step");
    let rest = &TUTORIAL[from..];
    let start = rest.find("```js\n").expect("the step has code") + "```js\n".len();
    let end = rest[start..].find("```").unwrap();
    rest[start..start + end].to_owned()
}

/// A PDF whose pages each show `lines`, in Helvetica, one under another; a
/// page of no lines is a scan with no text layer.
fn paper(pages: &[&[&str]]) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let kids: Vec<Object> = pages
        .iter()
        .map(|lines| {
            let content: String = lines
                .iter()
                .enumerate()
                .map(|(i, line)| format!("BT /F1 12 Tf 72 {} Td ({line}) Tj ET ", 750 - 20 * i))
                .collect();
            let contents = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
            doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Contents" => contents,
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
            })
            .into()
        })
        .collect();
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => kids,
            "Count" => i64::try_from(pages.len()).unwrap(),
        }),
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", root);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

struct Env {
    catalog: Arc<Catalog>,
    dir: PathBuf,
    engine: Arc<dyn JsEvaluator>,
    _teardown: Teardown,
}

impl Drop for Env {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

impl Env {
    async fn run_code(&self, code: &str) -> Result<Json> {
        let registry = builtin_actions()?;
        let action = registry.require("run_js_code")?.clone();
        let cfg: Attrs = [("code".to_owned(), json!(code))].into_iter().collect();
        let event = Event::new(EventKind::None).caller(Role::ADMIN, None);
        let mut ctx =
            ActionContext::new(&self.catalog, &event, &cfg, "library").with_evaluator(&self.engine);
        action.run(&mut ctx).await
    }
}

#[tokio::test]
async fn each_upload_is_read_and_found_by_what_it_says() -> Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "sc-server-library-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(dir.join("records/papers")).unwrap();
    let driver: Arc<dyn DatabaseDriver> = Arc::new(SqliteDriver::open_in_memory()?);
    let catalog = Arc::new(Catalog::init(driver).await?);
    let teardown = Teardown::new();
    teardown.add(catalog.teardown_hook());
    sc_auth::bootstrap(&catalog).await?;
    sc_catalog::bootstrap_table_meta(&catalog).await?;
    sc_catalog::bootstrap_field_meta(&catalog).await?;
    sc_catalog::bootstrap_file_stores(&catalog).await?;
    bootstrap_triggers(&catalog).await?;
    catalog.connect_file_store(Arc::new(LocalFileStore::new(
        "records",
        dir.join("records"),
    )?))?;
    let text = || TypeRef::Basic(BasicType::Text);
    catalog
        .create_table(
            "papers",
            &[
                DataField::plain("id", TypeRef::Basic(BasicType::Int))
                    .required()
                    .primary_key(),
                DataField::plain("title", text()),
                DataField::plain("document", text()),
                DataField::plain("pages", TypeRef::Basic(BasicType::Int)),
                DataField::plain("text", text()),
                DataField::plain("thumbnail", text()),
                DataField::plain("problem", text()),
            ],
        )
        .await?;
    let env = Env {
        catalog,
        dir,
        engine: Arc::new(DenoEvaluator::new()),
        _teardown: teardown,
    };

    // Step 25's trigger, as the tutorial writes it.
    let registry = Arc::new(builtin_actions()?);
    let dispatcher = TriggerDispatcher::new(registry.clone()).with_evaluator(env.engine.clone());
    let mut trigger = Trigger::with_body(
        TriggerId::new(),
        "read_paper",
        EventKind::Insert,
        TriggerBody::Action {
            action: "run_js_code".to_owned(),
            configuration: [
                ("code".to_owned(), json!(code_after("## Step 25"))),
                ("timeout_ms".to_owned(), json!(30_000)),
            ]
            .into_iter()
            .collect(),
        },
    );
    trigger.channel = Some("papers".to_owned());
    save_trigger(&env.catalog, &registry, &trigger).await?;
    dispatcher.reload(&env.catalog).await?;

    let uploads: [(i64, &str, &str, Vec<u8>); 3] = [
        (
            1,
            "Estates report",
            "papers/estates.pdf",
            paper(&[
                &["Roof repairs to the hall", "Contractor", "Cost"],
                &[], // a scanned invoice
            ]),
        ),
        (
            2,
            "Tender",
            "papers/tender.pdf",
            paper(&[&["Roof quote from Smith and Sons"]]),
        ),
        (
            3,
            "Letter",
            "papers/letter.pdf",
            b"PK\x03\x04....word/document.xml....".to_vec(),
        ),
    ];
    for (id, title, path, bytes) in uploads {
        std::fs::write(env.dir.join("records").join(path), bytes).unwrap();
        let row = json!({ "id": id, "title": title, "document": path });
        env.run_code(&format!("await db.papers.insert({row}); return null;"))
            .await?;
        let event = Event::new(EventKind::Insert)
            .on("papers")
            .row(row)
            .caller(Role::ADMIN, None);
        for run in dispatcher.dispatch(&env.catalog, &event).await {
            run.outcome.unwrap_or_else(|e| panic!("{title}: {e}"));
        }
    }

    let rows = env
        .run_code(r#"return await db.papers.orderBy("id").rows();"#)
        .await?;
    let estates = &rows[0];
    assert_eq!(estates["pages"], json!(2), "{estates}");
    assert_eq!(
        estates["text"],
        json!("Roof repairs to the hall\nContractor\nCost\n\n")
    );
    assert_eq!(estates["thumbnail"], json!("thumbs/1.png"));
    assert_eq!(
        estates["problem"],
        json!("scanned, with no text for a search to find: page 2")
    );
    let png = std::fs::read(env.dir.join("records/thumbs/1.png")).unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(&png[16..24], &[0, 0, 1, 44, 0, 0, 1, 169], "300 × 425");

    let tender = &rows[1];
    assert_eq!(tender["text"], json!("Roof quote from Smith and Sons"));
    assert_eq!(tender["problem"], Json::Null);

    let letter = &rows[2];
    assert_eq!(letter["pages"], Json::Null);
    assert_eq!(letter["thumbnail"], Json::Null);
    assert_eq!(
        letter["problem"],
        json!("this is a Word document; save it as a PDF and upload that")
    );
    assert!(!env.dir.join("records/thumbs/3.png").exists());

    // Step 26's search: the roof, but not the quote.
    let found = env.run_code(&code_after("## Step 26")).await?;
    let titles: Vec<&Json> = found
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["title"])
        .collect();
    assert_eq!(titles, [&json!("Estates report")], "{found}");
    Ok(())
}
