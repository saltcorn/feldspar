//! `make_pdf` (TODO-pdf PD5.1): a PDF with no code, against a real SQLite
//! catalog and a real local store, with a stand-in renderer — what is pinned is
//! what the action hands `pdf.render` and what it answers. Chromium's side is
//! `sc-server`'s `pdf_render.rs`; the same request from code is `code_pdf.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use lopdf::{Document, Object, dictionary};
use sc_action::{
    ActionContext, AppFileRoutes, AppFiles, Event, EventKind, FileUrls, Trigger, validate_trigger,
};
use sc_action_builtins::builtin_actions;
use sc_catalog::{CallingApp, Catalog, Origin, bootstrap_file_stores};
use sc_db::DatabaseDriver;
use sc_db_sqlite::SqliteDriver;
use sc_error::Result;
use sc_expr::{DenoEvaluator, JsEvaluator};
use sc_files::LocalFileStore;
use sc_pdf::{PdfRenderer, RenderJob, RenderSource, Renderer};
use sc_test_harness::Teardown;
use sc_types::{Attrs, Role};
use serde_json::{Value as Json, json};

/// A PDF of one empty A4 page, as a browser would hand it back.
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

/// The stand-in browser: keeps every job it is given.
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

/// A catalog with a `records` store and, when `browser`, a renderer.
async fn setup(tag: &str, browser: bool) -> Result<Env> {
    let dir = std::env::temp_dir().join(format!(
        "sc-make-pdf-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let driver: Arc<dyn DatabaseDriver> = Arc::new(SqliteDriver::open_in_memory()?);
    let catalog = Arc::new(Catalog::init(driver).await?);
    let teardown = Teardown::new();
    teardown.add(catalog.teardown_hook());
    bootstrap_file_stores(&catalog).await?;
    catalog.connect_file_store(Arc::new(LocalFileStore::new("records", &dir)?))?;
    let jobs = Arc::new(Recorder::default());
    if browser {
        let renderer: Arc<dyn Renderer> = jobs.clone();
        catalog.set_extension(Some(Arc::new(PdfRenderer(renderer))));
    }
    Ok(Env {
        catalog,
        dir,
        jobs,
        _teardown: teardown,
    })
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn config(entries: &[(&str, Json)]) -> Attrs {
    entries
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect()
}

/// Run `make_pdf` with `cfg`, as a directly-run trigger by an admin, with
/// `context` as a workflow step's run context when given.
async fn run(env: &Env, cfg: &Attrs, context: Option<Attrs>) -> Result<Json> {
    run_in(env, cfg, context, None).await
}

/// An application's file routes, as `sc-app`'s are for a Saltcorn UI
/// application: every store at `/files/serve/<store>/<path>`.
struct SaltcornUiFiles;

impl FileUrls for SaltcornUiFiles {
    fn file_url(&self, store: &str, path: &str) -> Option<String> {
        Some(format!("/files/serve/{store}/{path}"))
    }
}

/// The server's lookup of an application's routes: the one application
/// [`APP`] is a Saltcorn UI one, and there is no other.
struct OneApp;

const APP: uuid::Uuid = uuid::Uuid::from_u128(0x5a17_c0de);

#[async_trait::async_trait]
impl AppFiles for OneApp {
    async fn file_urls(&self, _: &Catalog, app: uuid::Uuid) -> Result<Option<Arc<dyn FileUrls>>> {
        Ok((app == APP).then(|| Arc::new(SaltcornUiFiles) as _))
    }
}

/// [`run`], from inside an application whose file routes are `urls`.
async fn run_in(
    env: &Env,
    cfg: &Attrs,
    context: Option<Attrs>,
    urls: Option<Arc<dyn FileUrls>>,
) -> Result<Json> {
    run_as(env, cfg, context, urls, None).await
}

/// [`run_in`], with the event raised through the application `app`.
async fn run_as(
    env: &Env,
    cfg: &Attrs,
    context: Option<Attrs>,
    urls: Option<Arc<dyn FileUrls>>,
    app: Option<uuid::Uuid>,
) -> Result<Json> {
    let registry = builtin_actions()?;
    let action = registry.require("make_pdf")?.clone();
    let event = Event::new(EventKind::None)
        .payload(json!({ "id": 12, "name": "Ada <b>& Co</b>" }))
        .caller(
            Role::ADMIN,
            Some(json!({ "id": "user-a", "email": "a@example.com" })),
        )
        .from_origin(Origin {
            app: app.map(|id| CallingApp {
                id,
                url: "https://minutes.example.com".to_owned(),
                scheme: None,
            }),
            ..Origin::default()
        });
    let engine: Arc<dyn JsEvaluator> = Arc::new(DenoEvaluator::new());
    let mut ctx =
        ActionContext::new(&env.catalog, &event, cfg, "print_minutes").with_evaluator(&engine);
    if let Some(context) = context {
        ctx = ctx.with_run_context(context);
    }
    ctx = ctx.with_file_urls(urls);
    action.run(&mut ctx).await
}

#[tokio::test]
async fn a_template_is_printed_escaped_to_the_path_it_names() -> Result<()> {
    let env = setup("html", true).await?;
    let out = run(
        &env,
        &config(&[
            ("source", json!("html")),
            ("html", json!("<h1>Minutes for {{ payload.name }}</h1>")),
            ("store", json!("records")),
            ("file", json!("minutes/{{ payload.id }}.pdf")),
            ("owner", json!("user-b")),
            ("min_role", json!(40)),
            ("title", json!("Minutes {{ payload.id }}")),
            ("lang", json!("en-GB")),
            ("paper", json!("Letter")),
            ("landscape", json!(true)),
            ("margin", json!("15mm")),
            (
                "stamp",
                json!("<p>{{ payload.name }}, page <span data-page></span></p>"),
            ),
        ]),
        None,
    )
    .await?;
    assert_eq!(
        out["file"],
        json!({ "store": "records", "path": "minutes/12.pdf" })
    );
    assert_eq!(out["pages"], json!(1));
    assert!(out.get("content_sha256").is_none(), "{out}");
    let written = std::fs::read(env.dir.join("minutes/12.pdf")).unwrap();
    assert!(written.starts_with(b"%PDF"));
    let hex = sha256_hex(&written);
    assert_eq!(out["sha256"], json!(hex), "the digest is the stored file's");

    let jobs = env.jobs.0.lock().unwrap().clone();
    // The document, then the stamp's overlay.
    assert_eq!(jobs.len(), 2, "{jobs:?}");
    let job = &jobs[0];
    assert_eq!(job.title.as_deref(), Some("Minutes 12"));
    assert_eq!(job.lang.as_deref(), Some("en-GB"));
    assert!(job.page.landscape);
    assert!((job.page.width - 8.5).abs() < 0.01, "{:?}", job.page);
    assert!(
        (job.page.margins.top - 15.0 / 25.4).abs() < 0.001,
        "{:?}",
        job.page
    );
    let RenderSource::Html { html, viewer, .. } = &job.source else {
        panic!("an HTML render: {:?}", job.source);
    };
    // `{{ }}` escapes, as send_email's `html` does.
    assert_eq!(html, "<h1>Minutes for Ada &lt;b&gt;&amp; Co&lt;/b&gt;</h1>");
    assert_eq!(viewer.role, Role::ADMIN);
    let RenderSource::Html { html: overlay, .. } = &jobs[1].source else {
        panic!("the stamp's overlay: {:?}", jobs[1].source);
    };
    assert!(
        overlay.contains("Ada &lt;b&gt;&amp; Co&lt;/b&gt;, page"),
        "{overlay}"
    );

    // Written at the trigger's authority, with the owner and role asked for.
    let meta = env
        .catalog
        .require_file_store(
            "records",
            sc_catalog::Unchecked::system("a test reads back"),
        )?
        .get_meta(&sc_files::StorePath::parse("minutes/12.pdf")?)
        .await?;
    assert_eq!(meta.min_role, Some(Role::of(40)), "{meta:?}");
    assert_eq!(meta.owner.as_deref(), Some("user-b"), "{meta:?}");
    Ok(())
}

#[tokio::test]
async fn an_applications_page_is_opened_with_the_path_rendered() -> Result<()> {
    let env = setup("app", true).await?;
    let out = run(
        &env,
        &config(&[
            ("source", json!("app")),
            // Left over from before the switch: kept, and ignored.
            ("html", json!("<p>not this</p>")),
            ("app", json!("board")),
            ("page", json!("/meetings/{{ payload.id }}?print=1")),
            ("wait_for", json!("#minutes")),
            ("store", json!("records")),
            ("file", json!("pages/{{ payload.id }}.pdf")),
        ]),
        None,
    )
    .await?;
    assert_eq!(out["file"]["path"], json!("pages/12.pdf"));
    let jobs = env.jobs.0.lock().unwrap().clone();
    let RenderSource::App {
        app,
        path,
        viewer,
        wait_for,
    } = &jobs[0].source
    else {
        panic!("an application's page: {:?}", jobs[0].source);
    };
    assert_eq!(app, "board");
    assert_eq!(path, "/meetings/12?print=1");
    assert_eq!(wait_for.as_deref(), Some("#minutes"));
    // Nobody named: the event's user.
    assert_eq!(viewer.user.as_ref().unwrap()["id"], json!("user-a"));
    // The default paper.
    assert!((jobs[0].page.width - 210.0 / 25.4).abs() < 0.01);
    Ok(())
}

#[tokio::test]
async fn a_workflow_step_reads_its_context_and_a_seal_answers_both_hashes() -> Result<()> {
    let env = setup("sealed", true).await?;
    env.catalog
        .set_secret_key(sc_catalog::SecretKey::generate()?);
    let context: Attrs = [(
        "member".to_owned(),
        json!({ "id": 7, "name": "Grace", "address": "1 High St" }),
    )]
    .into_iter()
    .collect();
    let out = run(
        &env,
        &config(&[
            (
                "html",
                json!("<p>Dear {{ context.member.name }}</p><address>{{ context.member.address }}</address>"),
            ),
            ("store", json!("records")),
            ("file", json!("agm/{{ context.member.id }}.pdf")),
            ("seal", json!(true)),
        ]),
        Some(context),
    )
    .await?;
    assert_eq!(out["file"]["path"], json!("agm/7.pdf"));
    let bytes = std::fs::read(env.dir.join("agm/7.pdf")).unwrap();
    assert_eq!(out["sha256"], json!(sha256_hex(&bytes)));
    assert!(out["content_sha256"].is_string(), "{out}");
    assert_ne!(out["content_sha256"], out["sha256"]);
    let seals = sc_pdf::seals(&bytes);
    assert_eq!(seals.len(), 1);
    assert!(seals[0].intact, "{:?}", seals[0]);
    let jobs = env.jobs.0.lock().unwrap().clone();
    let RenderSource::Html { html, .. } = &jobs[0].source else {
        panic!("{:?}", jobs[0].source);
    };
    assert_eq!(html, "<p>Dear Grace</p><address>1 High St</address>");
    Ok(())
}

#[tokio::test]
async fn a_server_with_no_browser_says_how_to_install_one() -> Result<()> {
    let env = setup("nobrowser", false).await?;
    let err = run(
        &env,
        &config(&[
            ("html", json!("<p>x</p>")),
            ("store", json!("records")),
            ("file", json!("x.pdf")),
        ]),
        None,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("print_minutes"), "the trigger is named: {err}");
    assert!(err.contains("feldspar setup"), "{err}");
    assert!(!env.dir.join("x.pdf").exists());
    Ok(())
}

#[tokio::test]
async fn the_ways_a_configuration_can_be_wrong_are_refused_on_save() -> Result<()> {
    let env = setup("validate", true).await?;
    let registry = builtin_actions()?;
    let base = [
        ("html", json!("<p>{{ payload.name }}</p>")),
        ("store", json!("records")),
        ("file", json!("x.pdf")),
    ];
    let with = |extra: &[(&str, Json)], drop: &[&str]| {
        let mut entries: Vec<(&str, Json)> = base
            .iter()
            .filter(|(k, _)| !drop.contains(k))
            .cloned()
            .collect();
        entries.extend(extra.iter().cloned());
        Trigger::new("print_minutes", EventKind::None, "make_pdf")
            .with_configuration(config(&entries))
    };
    let cases: Vec<(Trigger, &[&str])> = vec![
        (with(&[], &["html"]), &["`html` is required"]),
        (with(&[], &["file"]), &["`file`", "required"]),
        (with(&[], &["store"]), &["store"]),
        (
            with(&[("source", json!("view"))], &[]),
            &["source", "\"html\", \"app\""],
        ),
        (
            with(&[("source", json!("app")), ("app", json!("board"))], &[]),
            &["`page` is required"],
        ),
        (
            with(
                &[
                    ("source", json!("app")),
                    ("app", json!("board")),
                    ("page", json!("report")),
                ],
                &[],
            ),
            &["starting with /"],
        ),
        (with(&[("archival", json!(true))], &[]), &["`lang`"]),
        (with(&[("margin", json!("2 furlongs"))], &[]), &["margin"]),
        (with(&[("paper", json!("B5"))], &[]), &["paper"]),
        (
            with(&[("title", json!("{{ nosuch.thing }}"))], &[]),
            &["`title`", "nosuch"],
        ),
    ];
    for (trigger, expected) in cases {
        let msg = validate_trigger(&env.catalog, &registry, &trigger)
            .await
            .unwrap_err()
            .to_string();
        for fragment in expected {
            assert!(msg.contains(fragment), "expected `{fragment}` in: {msg}");
        }
    }
    let ok = with(
        &[
            ("archival", json!(true)),
            ("lang", json!("en-GB")),
            ("margin", json!("2cm")),
            ("paper", json!("A5")),
        ],
        &[],
    );
    validate_trigger(&env.catalog, &registry, &ok).await?;
    Ok(())
}

#[tokio::test]
async fn a_button_is_sent_to_the_file_it_made_and_nothing_is_printed_without_a_route() -> Result<()>
{
    let env = setup("then", true).await?;
    let cfg = |then: &str| {
        config(&[
            ("html", json!("<p>{{ payload.name }}</p>")),
            ("store", json!("records")),
            ("file", json!("minutes/{{ payload.id }}.pdf")),
            ("then", json!(then)),
        ])
    };
    let urls: Arc<dyn FileUrls> = Arc::new(SaltcornUiFiles);

    // `open`: a new tab on the file, as v1's common_done reads `goto` and `target`.
    let opened = run_in(&env, &cfg("open"), None, Some(urls.clone())).await?;
    assert_eq!(opened["goto"], json!("/files/serve/records/minutes/12.pdf"));
    assert_eq!(opened["target"], json!("_blank"));
    assert_eq!(opened["pages"], json!(1));

    // `download`: the same URL, served as an attachment.
    let saved = run_in(&env, &cfg("download"), None, Some(urls)).await?;
    assert_eq!(
        saved["goto"],
        json!("/files/serve/records/minutes/12.pdf?download=1")
    );
    assert!(saved.get("target").is_none(), "{saved}");

    // `nothing` answers no `goto`.
    let quiet = run(&env, &cfg("nothing"), None).await?;
    assert!(quiet.get("goto").is_none(), "{quiet}");

    // A trigger run by a view's button is handed no routes: they are the
    // application's its event came through, asked of the server's lookup.
    env.catalog
        .set_extension(Some(Arc::new(AppFileRoutes(Arc::new(OneApp)))));
    let pressed = run_as(&env, &cfg("open"), None, None, Some(APP)).await?;
    assert_eq!(
        pressed["goto"],
        json!("/files/serve/records/minutes/12.pdf")
    );
    let elsewhere = run_as(&env, &cfg("open"), None, None, Some(uuid::Uuid::nil())).await;
    assert!(
        elsewhere.is_err(),
        "an application the lookup does not know has no routes"
    );

    // Outside an application there is no URL to send a browser to: refused
    // before a render, so no file is written for a button that cannot open it.
    std::fs::remove_file(env.dir.join("minutes/12.pdf"))?;
    let before = env.jobs.0.lock().unwrap().len();
    let err = run(&env, &cfg("open"), None).await.unwrap_err().to_string();
    assert!(err.contains("`then`") && err.contains("records"), "{err}");
    assert_eq!(env.jobs.0.lock().unwrap().len(), before);
    assert!(!env.dir.join("minutes/12.pdf").exists());
    Ok(())
}
