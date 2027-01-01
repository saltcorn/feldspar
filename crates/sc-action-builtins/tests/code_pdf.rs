//! `pdf.render` in a code body (TODO-pdf PD1.6), against the real V8 engine, a
//! real SQLite catalog and a real local store — with a stand-in renderer, so
//! what is pinned is the host's side: the plan the guest builds, the bytes
//! written where `to` says at the handle's authority with its `owner` and
//! `minRole`, the result, the file attached to `mail.send`, and every refusal.
//! Chromium's side is `sc-server`'s `pdf_render.rs`.
//!
//! The renderer is a typed catalog extension, so a catalog with none installed
//! is a server with no browser, and the error says how to install one.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use lopdf::{Document, Object, dictionary};
use sc_action::{ActionContext, Event, EventKind};
use sc_action_builtins::builtin_actions;
use sc_catalog::{Catalog, bootstrap_file_stores};
use sc_db::DatabaseDriver;
use sc_db_sqlite::SqliteDriver;
use sc_email::{Mailer, RecordingMailer};
use sc_error::Result;
use sc_expr::{DenoEvaluator, JsEvaluator};
use sc_files::LocalFileStore;
use sc_pdf::{PdfRenderer, RenderJob, RenderSource, Renderer};
use sc_test_harness::Teardown;
use sc_types::{Attrs, Role};
use serde_json::{Value as Json, json};

/// A one-page PDF, as a browser would hand it back (dates and all).
fn one_page() -> Vec<u8> {
    pages(1)
}

/// A PDF of `n` empty pages.
fn pages(n: usize) -> Vec<u8> {
    let mut doc = Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let kids: Vec<Object> = (0..n)
        .map(|_| {
            doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            })
            .into()
        })
        .collect();
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => kids, "Count" => i64::try_from(n).unwrap(),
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

impl Env {
    fn jobs(&self) -> Vec<RenderJob> {
        self.jobs.0.lock().unwrap().clone()
    }
}

/// A catalog with a `records` store and, when `browser`, a renderer.
async fn setup(tag: &str, browser: bool) -> Result<Env> {
    let dir = std::env::temp_dir().join(format!(
        "sc-code-pdf-{tag}-{}-{:?}",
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
    std::fs::write(dir.join("logo.png"), b"not really a png").unwrap();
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

/// Run `code` as `run_js_code` does for a trigger, by `role`.
async fn run(env: &Env, code: &str, role: Role, mailer: Option<&Arc<dyn Mailer>>) -> Result<Json> {
    let engine: Arc<dyn JsEvaluator> = Arc::new(DenoEvaluator::new());
    let registry = builtin_actions()?;
    let action = registry.require("run_js_code")?.clone();
    let cfg: Attrs = [("code".to_owned(), json!(code))].into_iter().collect();
    let event = Event::new(EventKind::None)
        .payload(json!({ "name": "Ada <b>& Co</b>" }))
        .caller(
            role,
            Some(json!({ "id": "user-a", "email": "a@example.com" })),
        );
    let mut ctx =
        ActionContext::new(&env.catalog, &event, &cfg, "pdf_test").with_evaluator(&engine);
    if let Some(mailer) = mailer {
        ctx = ctx.with_mailer(mailer);
    }
    action.run(&mut ctx).await
}

#[tokio::test]
async fn a_trigger_renders_html_to_the_file_with_its_owner_and_role() -> Result<()> {
    let env = setup("trigger", true).await?;
    let out = run(
        &env,
        r#"const to = fs("records").open("minutes/12.pdf");
           const made = await pdf.render(html`<h1>${payload.name}</h1><img src="logo.png">`, {
             to, minRole: 40, owner: "user-b", lang: "en-GB",
             page: { size: "Letter", landscape: true },
             assets: { "logo.png": fs("records").open("logo.png") },
             date: "2026-12-31T10:00:00Z",
           });
           const meta = await to.meta();
           return { pages: made.pages, sha256: made.sha256, same: made.file === to,
                    hex: await to.sha256(), meta };"#,
        Role::ADMIN,
        None,
    )
    .await?;
    assert_eq!(out["pages"], json!(1));
    assert_eq!(
        out["same"],
        json!(true),
        "`file` is the handle passed as `to`"
    );
    assert_eq!(
        out["sha256"], out["hex"],
        "the digest is the written file's"
    );
    assert_eq!(out["meta"]["minRole"], json!(40));
    assert_eq!(out["meta"]["owner"], json!("user-b"));
    let written = std::fs::read(env.dir.join("minutes/12.pdf")).unwrap();
    assert!(written.starts_with(b"%PDF"));

    let jobs = env.jobs();
    assert_eq!(jobs.len(), 1);
    let job = &jobs[0];
    // The title defaults to the file's name; the paper is as asked.
    assert_eq!(job.title.as_deref(), Some("12.pdf"));
    assert_eq!(job.lang.as_deref(), Some("en-GB"));
    assert!(job.page.landscape);
    let RenderSource::Html {
        html,
        assets,
        viewer,
        ..
    } = &job.source
    else {
        panic!("an HTML render: {:?}", job.source);
    };
    assert_eq!(
        html,
        "<h1>Ada &lt;b&gt;&amp; Co&lt;/b&gt;</h1><img src=\"logo.png\">"
    );
    assert_eq!(assets.len(), 1);
    assert_eq!(assets[0].url, "logo.png");
    assert_eq!(assets[0].bytes, b"not really a png");
    assert_eq!(viewer.role, Role::ADMIN);
    Ok(())
}

#[tokio::test]
async fn the_same_content_is_the_same_file_and_it_can_be_mailed() -> Result<()> {
    let env = setup("mail", true).await?;
    let recorder = Arc::new(RecordingMailer::new());
    let mailer: Arc<dyn Mailer> = recorder.clone();
    let out = run(
        &env,
        r#"const a = await pdf.render(html`<p>x</p>`, { to: fs("records").open("a.pdf"), title: "Receipt" });
           const b = await pdf.render(html`<p>x</p>`, { to: fs("records").open("b.pdf"), title: "Receipt" });
           await mail.send({ to: "ada@example.com", subject: "Your receipt", text: "Attached.",
                             attachments: [a.file] });
           return { a: a.sha256, b: b.sha256 };"#,
        Role::ADMIN,
        Some(&mailer),
    )
    .await?;
    assert_eq!(out["a"], out["b"], "{out}");
    let sent = recorder.only()?;
    assert_eq!(sent.attachments.len(), 1);
    assert_eq!(sent.attachments[0].filename, "a.pdf");
    assert_eq!(sent.attachments[0].content_type, "application/pdf");
    assert_eq!(
        sent.attachments[0].bytes,
        std::fs::read(env.dir.join("a.pdf")).unwrap()
    );
    Ok(())
}

#[tokio::test]
async fn a_body_with_its_own_pdf_keeps_it() -> Result<()> {
    let env = setup("own", true).await?;
    let out = run(
        &env,
        r#"const pdf = { render: () => "mine" };
           return pdf.render();"#,
        Role::ADMIN,
        None,
    )
    .await?;
    assert_eq!(out, json!("mine"));
    assert!(env.jobs().is_empty());
    Ok(())
}

#[tokio::test]
async fn what_pdf_render_refuses_it_names() -> Result<()> {
    let env = setup("refused", true).await?;
    let cases = [
        (
            r#"await pdf.render("<h1>x</h1>", { to: fs("records").open("x.pdf") });"#,
            "plain string",
        ),
        (
            r#"await pdf.render(html`x`, { to: fs("records").open("x.pdf"), archival: "pdf/a-2b" });"#,
            "`archival` is true or false",
        ),
        (
            r#"await pdf.render(html`x`, { to: fs("records").open("x.pdf"), stamp: {} });"#,
            "`stamp` is html`…`",
        ),
        (
            r#"await pdf.render(html`x`, { to: fs("records").open("x.pdf"), seal: {} });"#,
            "`seal` is true or false",
        ),
        (
            r#"await pdf.render(html`x`, { to: fs("records").open("x.pdf"), colour: "red" });"#,
            "`colour` is not an option",
        ),
        (r#"await pdf.render(html`x`, {});"#, "needs `to`"),
        (
            r##"await pdf.render(html`x`, { to: fs("records").open("x.pdf"), waitFor: "#ready" });"##,
            "`waitFor` is for an application's page",
        ),
        (
            r#"await pdf.render(html`x`, { to: fs("records").open("x.pdf"), page: { size: "Napkin" } });"#,
            "Napkin",
        ),
        (
            r#"await db.transaction(async (tx) => {
                 await pdf.render(html`x`, { to: fs("records").open("x.pdf") });
               });"#,
            "inside db.transaction()",
        ),
    ];
    for (code, expected) in cases {
        let err = run(&env, code, Role::ADMIN, None)
            .await
            .expect_err(code)
            .to_string();
        assert!(err.contains(expected), "{code}\n→ {err}");
    }
    assert!(
        env.jobs().is_empty(),
        "nothing refused reached the renderer"
    );
    assert!(!env.dir.join("x.pdf").exists());
    Ok(())
}

#[tokio::test]
async fn a_server_with_no_browser_says_how_to_install_one() -> Result<()> {
    let env = setup("nobrowser", false).await?;
    let err = run(
        &env,
        r#"await pdf.render(html`x`, { to: fs("records").open("x.pdf") });"#,
        Role::ADMIN,
        None,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("feldspar setup"), "{err}");
    assert!(err.contains("--browser"), "{err}");
    Ok(())
}

/// The titles of a PDF's top-level bookmarks.
fn bookmarks(bytes: &[u8]) -> Vec<String> {
    let doc = Document::load_mem(bytes).unwrap();
    let root = doc.catalog().unwrap();
    let outlines = doc
        .get_dictionary(root.get(b"Outlines").unwrap().as_reference().unwrap())
        .unwrap();
    let mut next = outlines
        .get(b"First")
        .ok()
        .and_then(|o| o.as_reference().ok());
    let mut titles = Vec::new();
    while let Some(id) = next {
        let item = doc.get_dictionary(id).unwrap();
        titles.push(
            String::from_utf8_lossy(item.get(b"Title").unwrap().as_str().unwrap()).into_owned(),
        );
        next = item.get(b"Next").ok().and_then(|o| o.as_reference().ok());
    }
    titles
}

#[tokio::test]
async fn files_are_merged_into_a_pack_with_no_browser() -> Result<()> {
    let env = setup("build-files", false).await?;
    std::fs::write(env.dir.join("agenda.pdf"), one_page()).unwrap();
    std::fs::write(env.dir.join("accounts.pdf"), pages(2)).unwrap();
    let out = run(
        &env,
        r#"const records = fs("records");
           const made = await pdf.build({
             parts: [
               { id: "agenda", title: "Agenda", file: records.open("agenda.pdf") },
               { title: "Accounts", file: records.open("accounts.pdf") },
             ],
             to: records.open("packs/board.pdf"), title: "Board pack", minRole: 40,
           });
           return { pages: made.pages, parts: made.parts, removed: made.removed,
                    same: made.sha256 === await records.open("packs/board.pdf").sha256() };"#,
        Role::ADMIN,
        None,
    )
    .await?;
    assert_eq!(out["pages"], json!(3));
    assert_eq!(
        out["parts"],
        json!([
            { "id": "agenda", "title": "Agenda", "page": 1, "pages": 1 },
            { "id": "part-2", "title": "Accounts", "page": 2, "pages": 2 },
        ])
    );
    assert_eq!(
        out["removed"],
        json!({ "scripts": 0, "attachments": 0, "fields": 0 })
    );
    assert_eq!(out["same"], json!(true), "the digest is the written file's");
    let written = std::fs::read(env.dir.join("packs/board.pdf")).unwrap();
    assert_eq!(bookmarks(&written), ["Agenda", "Accounts"]);
    assert!(env.jobs().is_empty());
    Ok(())
}

#[tokio::test]
async fn html_parts_are_rendered_with_their_page_numbers_and_links() -> Result<()> {
    let env = setup("build-html", true).await?;
    std::fs::write(env.dir.join("accounts.pdf"), pages(2)).unwrap();
    let out = run(
        &env,
        r##"const records = fs("records");
           const made = await pdf.build({
             parts: [
               { html: html`<h1>Board pack</h1>` },
               { contents: true },
               { id: "agenda", title: "Agenda",
                 html: html`<p>See <a href="#part:accounts">the accounts</a>, page
                            <span data-page-of="accounts"></span>.</p>` },
               { id: "accounts", title: "Accounts", file: records.open("accounts.pdf") },
             ],
             to: records.open("pack.pdf"), css: "h1 { color: navy }",
           });
           return made.parts;"##,
        Role::ADMIN,
        None,
    )
    .await?;
    assert_eq!(
        out,
        json!([
            { "id": "part-1", "page": 1, "pages": 1 },
            { "id": "part-2", "title": "Contents", "page": 2, "pages": 1 },
            { "id": "agenda", "title": "Agenda", "page": 3, "pages": 1 },
            { "id": "accounts", "title": "Accounts", "page": 4, "pages": 2 },
        ])
    );
    let html: Vec<(String, Option<String>)> = env
        .jobs()
        .into_iter()
        .map(|job| match job.source {
            RenderSource::Html { html, css, .. } => (html, css),
            other @ RenderSource::App { .. } => panic!("{other:?}"),
        })
        .collect();
    // Each HTML part once; then the two that show a page number, again,
    // with the numbers filled in. Nothing moved, so that is all.
    assert_eq!(html.len(), 5, "{html:#?}");
    assert_eq!(
        html[0],
        (
            "<h1>Board pack</h1>".to_owned(),
            Some("h1 { color: navy }".to_owned())
        )
    );
    let link = format!("href=\"{}accounts\"", sc_pdf::PART_LINK);
    assert!(
        html[1].0.contains("<h1>Contents</h1>") && html[1].0.contains(&link),
        "{:?}",
        html[1]
    );
    assert!(
        html[2].0.contains(&link),
        "#part: is the merge's link: {:?}",
        html[2]
    );
    for again in &html[3..] {
        let css = again.1.as_deref().unwrap();
        assert!(css.starts_with("h1 { color: navy }"), "{css}");
        assert!(
            css.contains("[data-page-of=\"accounts\"]::after { content: \"4\"; }"),
            "{css}"
        );
    }
    let written = std::fs::read(env.dir.join("pack.pdf")).unwrap();
    assert_eq!(bookmarks(&written), ["Contents", "Agenda", "Accounts"]);
    Ok(())
}

#[tokio::test]
async fn what_pdf_build_refuses_names_the_part() -> Result<()> {
    let env = setup("build-refused", true).await?;
    std::fs::write(
        env.dir.join("accounts.docx"),
        b"PK\x03\x04....word/document.xml....",
    )
    .unwrap();
    std::fs::write(env.dir.join("ok.pdf"), one_page()).unwrap();
    let cases = [
        (
            r#"await pdf.build({ parts: [{ file: fs("records").open("ok.pdf") },
                 { title: "Accounts", file: fs("records").open("accounts.docx") }],
                 to: fs("records").open("x.pdf") });"#,
            r#"part 2, "Accounts" (records/accounts.docx): this is a Word document; save it as a PDF"#,
        ),
        (
            r##"await pdf.build({ parts: [{ html: html`<a href="#part:nowhere">x</a>` }],
                 to: fs("records").open("x.pdf") });"##,
            "a link goes to `#part:nowhere`, and no part has that id",
        ),
        (
            r#"await pdf.build({ parts: [{ html: html`<span data-page-of="b"></span>` }],
                 to: fs("records").open("x.pdf") });"#,
            r#"part 1: data-page-of="b" names no part"#,
        ),
        (
            r#"await pdf.build({ parts: [{ id: "a", file: fs("records").open("ok.pdf") },
                 { id: "a", file: fs("records").open("ok.pdf") }], to: fs("records").open("x.pdf") });"#,
            r#"part 1 has the id "a" too"#,
        ),
        (
            r#"await pdf.build({ parts: [{ html: "<p>" }], to: fs("records").open("x.pdf") });"#,
            "plain string",
        ),
        (
            r#"await pdf.build({ parts: [{ file: fs("records").open("ok.pdf"), stamp: true }],
                 to: fs("records").open("x.pdf") });"#,
            "or false for none",
        ),
        (
            r#"await pdf.build({ parts: [], to: fs("records").open("x.pdf") });"#,
            "at least one part",
        ),
        (
            r#"await pdf.render(html`x`, { to: fs("records").open("x.pdf"), parts: [] });"#,
            "pdf.build({ parts, to, … })",
        ),
    ];
    for (code, expected) in cases {
        let err = run(&env, code, Role::ADMIN, None)
            .await
            .expect_err(code)
            .to_string();
        assert!(err.contains(expected), "{code}\n→ {err}");
    }
    assert!(
        !env.dir.join("x.pdf").exists(),
        "nothing refused was written"
    );
    Ok(())
}

#[tokio::test]
async fn inspect_says_what_an_upload_is() -> Result<()> {
    let env = setup("inspect", false).await?;
    std::fs::write(
        env.dir.join("letter.docx"),
        b"PK\x03\x04....word/document.xml....",
    )
    .unwrap();
    std::fs::write(env.dir.join("photo.png"), b"\x89PNG\r\n\x1a\n....").unwrap();
    std::fs::write(env.dir.join("empty.pdf"), b"").unwrap();
    std::fs::write(env.dir.join("report.pdf"), pages(3)).unwrap();
    let out = run(
        &env,
        r#"const records = fs("records");
           const out = {};
           for (const name of ["letter.docx", "photo.png", "empty.pdf", "report.pdf"]) {
             out[name] = await pdf.inspect(records.open(name));
           }
           return out;"#,
        Role::ADMIN,
        None,
    )
    .await?;
    for (name, kind, what) in [
        ("letter.docx", "word", "a Word document"),
        ("photo.png", "image", "a PNG image"),
        ("empty.pdf", "empty", "an empty file"),
    ] {
        assert_eq!(out[name]["pdf"], json!(false), "{name}: {}", out[name]);
        assert_eq!(out[name]["kind"], json!(kind), "{name}: {}", out[name]);
        assert_eq!(out[name]["what"], json!(what), "{name}: {}", out[name]);
        assert!(out[name]["reason"].is_string(), "{name}: {}", out[name]);
    }
    let report = &out["report.pdf"];
    assert_eq!(report["pdf"], json!(true), "{report}");
    assert_eq!(report["pages"], json!(3));
    assert_eq!(report["encrypted"], json!(false));
    assert_eq!(report["scripts"], json!(false));
    Ok(())
}

/// `seal: true` (TODO-pdf PD4.4) as a code body sees it: `sha256` is the
/// stored file's, `content_sha256` the document's before sealing, and the
/// file holds one intact seal by the key made at first use.
#[tokio::test]
async fn a_sealed_render_answers_both_hashes() -> Result<()> {
    let env = setup("sealed", true).await?;
    env.catalog
        .set_secret_key(sc_catalog::SecretKey::generate()?);
    let out = run(
        &env,
        r#"const to = fs("records").open("sealed.pdf");
           const made = await pdf.render(html`<h1>Approved</h1>`, {
             to, title: "Minutes", date: "2026-12-31T10:00:00Z", seal: true,
           });
           const plain = await pdf.render(html`<h1>Approved</h1>`, {
             to: fs("records").open("plain.pdf"), title: "Minutes", date: "2026-12-31T10:00:00Z",
           });
           return { made, plain, hex: await to.sha256() };"#,
        Role::ADMIN,
        None,
    )
    .await?;
    assert_eq!(out["made"]["sha256"], out["hex"], "{out}");
    assert_eq!(
        out["made"]["content_sha256"], out["plain"]["sha256"],
        "{out}"
    );
    assert!(out["plain"].get("content_sha256").is_none(), "{out}");
    let bytes = std::fs::read(env.dir.join("sealed.pdf")).unwrap();
    let seals = sc_pdf::seals(&bytes);
    assert_eq!(seals.len(), 1);
    assert!(seals[0].intact && !seals[0].changed_since, "{:?}", seals[0]);
    assert_eq!(seals[0].at.as_deref(), Some("D:20261231100000+00'00'"));

    // PD4.5: pdf.inspect says whether a file is sealed, and whether it has
    // changed since: bytes added after the seal, or bytes it covers.
    let mut later = bytes.clone();
    later.extend_from_slice(b"% a later update\n%%EOF\n");
    std::fs::write(env.dir.join("later.pdf"), later).unwrap();
    let mut broken = bytes.clone();
    // "Minutes" made "Minutez", inside what the seal covers.
    let at = broken.windows(7).position(|w| w == b"Minutes").unwrap();
    broken[at + 6] = b'z';
    std::fs::write(env.dir.join("broken.pdf"), broken).unwrap();
    let seen = run(
        &env,
        r#"const records = fs("records");
           const out = {};
           for (const name of ["plain", "sealed", "later", "broken"]) {
             out[name] = await pdf.inspect(records.open(name + ".pdf"));
           }
           return out;"#,
        Role::ADMIN,
        None,
    )
    .await?;
    assert!(seen["plain"].get("sealed").is_none(), "{seen}");
    let sealed = &seen["sealed"]["sealed"];
    assert_eq!(sealed["by"], json!("Feldspar document seal"), "{seen}");
    assert_eq!(sealed["intact"], json!(true), "{seen}");
    assert_eq!(sealed["changed_since"], json!(false), "{seen}");
    assert!(sealed["certificate"]["sha256"].is_string(), "{seen}");
    assert_eq!(seen["later"]["sealed"]["intact"], json!(true), "{seen}");
    assert_eq!(
        seen["later"]["sealed"]["changed_since"],
        json!(true),
        "{seen}"
    );
    assert_eq!(seen["broken"]["sealed"]["intact"], json!(false), "{seen}");
    assert!(seen["broken"]["sealed"]["problem"].is_string(), "{seen}");
    Ok(())
}

/// A PDF of one page for each of `lines`, each line in Helvetica, with a
/// table row of two cells below it drawn with no space between them.
fn lettered(lines: &[&str]) -> Vec<u8> {
    use lopdf::Stream;
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let kids: Vec<Object> = lines
        .iter()
        .map(|line| {
            let content = format!(
                "BT /F1 12 Tf 72 750 Td ({line}) Tj ET \
                 BT /F1 12 Tf 72 700 Td (Accounts) Tj ET BT /F1 12 Tf 200 700 Td (24) Tj ET"
            );
            let contents = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
            doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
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
            "Count" => i64::try_from(lines.len()).unwrap(),
        }),
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", root);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

/// `pdf.text` and `pdf.thumbnail` (TODO-pdf PD6.2, PD6.3) as a body sees
/// them: the text of every page or the pages named, and a PNG written where
/// `to` says, at the width asked, with no browser on the server.
#[tokio::test]
async fn text_and_a_thumbnail_are_read_from_an_upload() -> Result<()> {
    let env = setup("read", false).await?;
    std::fs::write(
        env.dir.join("paper.pdf"),
        lettered(&["Finance report", "Risk register"]),
    )
    .unwrap();
    let out = run(
        &env,
        r#"const paper = fs("records").open("paper.pdf");
           const all = await pdf.text(paper);
           const second = await pdf.text(paper, { pages: [2] });
           const thumb = await pdf.thumbnail(paper, {
             to: fs("records").open("thumbs/paper.png"), width: 120, minRole: 40,
           });
           return { all, second, width: thumb.width, height: thumb.height,
                    same: thumb.file !== undefined };"#,
        Role::ADMIN,
        None,
    )
    .await?;
    assert_eq!(
        out["all"],
        json!([
            { "page": 1, "text": "Finance report\nAccounts 24" },
            { "page": 2, "text": "Risk register\nAccounts 24" },
        ]),
        "{out}"
    );
    assert_eq!(
        out["second"],
        json!([{ "page": 2, "text": "Risk register\nAccounts 24" }])
    );
    assert_eq!((&out["width"], &out["height"]), (&json!(120), &json!(170)));
    assert_eq!(out["same"], json!(true));
    let png = std::fs::read(env.dir.join("thumbs/paper.png")).unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "a PNG was written");
    Ok(())
}

#[tokio::test]
async fn what_pdf_text_and_thumbnail_refuse_they_name() -> Result<()> {
    let env = setup("read-refused", false).await?;
    std::fs::write(env.dir.join("paper.pdf"), lettered(&["One page"])).unwrap();
    std::fs::write(
        env.dir.join("letter.docx"),
        b"PK\x03\x04....word/document.xml....",
    )
    .unwrap();
    let thumb =
        |opts: &str| format!(r#"await pdf.thumbnail(fs("records").open("paper.pdf"), {opts});"#);
    let cases = [
        (
            r#"await pdf.text(fs("records").open("letter.docx"));"#.to_owned(),
            "this is a Word document; save it as a PDF",
        ),
        (
            r#"await pdf.text(fs("records").open("paper.pdf"), { pages: [2] });"#.to_owned(),
            "there is no page 2: the PDF has 1 page",
        ),
        (
            r#"await pdf.text(fs("records").open("paper.pdf"), { pages: [0] });"#.to_owned(),
            "pages[0] is a page number, from 1",
        ),
        (
            r#"await pdf.text(fs("records").open("paper.pdf"), { page: 1 });"#.to_owned(),
            "`page` is not an option of pdf.text(); it takes pages",
        ),
        (
            r#"await pdf.text("paper.pdf");"#.to_owned(),
            "pdf.text()'s file is a file handle",
        ),
        (
            r#"await pdf.text(fs("records").open("missing.pdf"));"#.to_owned(),
            "missing.pdf",
        ),
        (thumb("{}"), "needs `to`, the PNG to write"),
        (
            thumb(r#"{ to: fs("records").open("thumb.jpg") }"#),
            "`to` is a .png file",
        ),
        (
            thumb(r#"{ to: fs("records").open("t.png"), width: 5000 }"#),
            "`width` is 16 to 2000 pixels",
        ),
        (
            thumb(r#"{ to: fs("records").open("t.png"), width: 1.5 }"#),
            "`width` is a whole number of pixels",
        ),
        (
            thumb(r#"{ to: fs("records").open("t.png"), page: 3 }"#),
            "there is no page 3",
        ),
        (
            thumb(r#"{ to: fs("records").open("t.png"), colour: "red" }"#),
            "`colour` is not an option of pdf.thumbnail()",
        ),
        (
            format!(
                "await db.transaction(async (tx) => {{ {} }});",
                thumb(r#"{ to: fs("records").open("t.png") }"#)
            ),
            "inside db.transaction()",
        ),
    ];
    for (code, expected) in cases {
        let err = run(&env, &code, Role::ADMIN, None)
            .await
            .expect_err(&code)
            .to_string();
        assert!(err.contains(expected), "{code}\n→ {err}");
    }
    assert!(!env.dir.join("t.png").exists());
    assert!(!env.dir.join("thumb.jpg").exists());
    Ok(())
}
