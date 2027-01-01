//! Stamps over the server's real browser (TODO-pdf PD3.1, PD3.2): one
//! overlay, rendered by Chromium for pages of mixed sizes — A4, landscape, US
//! Letter turned by `/Rotate`, and a scanned paper whose page is one
//! full-size image — laid over each page, its numbers and part titles filled
//! by the generated stylesheet.
//!
//! Skipped, saying so, where the machine has no headless Chromium.

use std::path::PathBuf;
use std::sync::Arc;

use lopdf::content::Content;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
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

async fn setup(executable: PathBuf, name: &str) -> Env {
    let dir = std::env::temp_dir().join(format!("sc-pdf-stamp-{name}-{}", std::process::id()));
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

async fn run(env: &Env, code: &str) -> std::result::Result<Json, String> {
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
        ActionContext::new(&env.catalog, &event, &cfg, "pdf_stamp").with_evaluator(&engine);
    action
        .run(&mut ctx)
        .await
        .map_err(|e| sc_error::format_chain(&e))
}

fn name(n: &str) -> Object {
    Object::Name(n.as_bytes().to_vec())
}

/// A scanned paper: two pages, each one opaque image the size of the page;
/// the second, US Letter, turned a quarter by `/Rotate`.
fn scanned() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let tree = doc.new_object_id();
    let mut kids = Vec::new();
    for (w, h, rotate) in [(595.0, 842.0, None), (612.0, 792.0, Some(90))] {
        let mut image = Dictionary::new();
        image.set("Type", name("XObject"));
        image.set("Subtype", name("Image"));
        image.set("Width", 2);
        image.set("Height", 2);
        image.set("ColorSpace", name("DeviceGray"));
        image.set("BitsPerComponent", 8);
        let image = doc.add_object(Stream::new(image, vec![200; 4]));
        let mut xobjects = Dictionary::new();
        xobjects.set("Scan", Object::Reference(image));
        let mut resources = Dictionary::new();
        resources.set("XObject", Object::Dictionary(xobjects));
        let content = format!("q {w} 0 0 {h} 0 0 cm /Scan Do Q");
        let contents = doc.add_object(Stream::new(Dictionary::new(), content.into_bytes()));
        let mut page = Dictionary::new();
        page.set("Type", name("Page"));
        page.set("Parent", Object::Reference(tree));
        page.set("Contents", Object::Reference(contents));
        page.set("Resources", Object::Dictionary(resources));
        page.set(
            "MediaBox",
            Object::Array(vec![0.into(), 0.into(), Object::Real(w), Object::Real(h)]),
        );
        if let Some(r) = rotate {
            page.set("Rotate", r);
        }
        kids.push(Object::Reference(doc.add_object(page)));
    }
    let mut pages = Dictionary::new();
    pages.set("Type", name("Pages"));
    pages.set("Count", kids.len() as i64);
    pages.set("Kids", Object::Array(kids));
    doc.objects.insert(tree, Object::Dictionary(pages));
    let mut catalog = Dictionary::new();
    catalog.set("Type", name("Catalog"));
    catalog.set("Pages", Object::Reference(tree));
    let catalog = doc.add_object(catalog);
    doc.trailer.set("Root", Object::Reference(catalog));
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

const BUILD: &str = r##"
  const records = fs("records");
  const pack = (name) => pdf.build({
    parts: [
      { title: "Cover", html: html`<h1>Board pack</h1>`, stamp: false },
      { id: "plan", title: "Site plan",
        html: html`<style>@page { size: A4 landscape }</style><h1>Site plan</h1>` },
      { id: "scan", title: "Signed lease", file: records.open("scan.pdf"),
        stamp: html`<div class="mark">Copy · page <span data-page></span></div>` },
    ],
    stamp: html`<div class="mark">Page <span data-page></span> of <span data-pages></span>
                · <span data-part></span> · lease on <span data-page-of="scan"></span></div>`,
    css: ".mark { position: absolute; bottom: 24pt; right: 24pt; font: 10pt sans-serif; }",
    to: records.open(name), title: "Board pack", lang: "en-GB",
  });
  const first = await pack("pack.pdf");
  const again = await pack("again.pdf");
  return { parts: first.parts, pages: first.pages, same: first.sha256 === again.sha256 };
"##;

fn page_text(doc: &Document, page: u32) -> String {
    doc.extract_text(&[page])
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The text of the stamp on `page`: lopdf reads only a page's own content,
/// so the stamp's form is read as a copy of the page whose content it is.
fn stamp_text(doc: &Document, page: u32) -> String {
    let id = doc.get_pages()[&page];
    let Some((_, form)) = stamp_of(doc, id) else {
        return String::new();
    };
    let form = doc.get_object(form).unwrap().as_stream().unwrap().clone();
    let mut copy = doc.clone();
    let content = form.decompressed_content().unwrap_or(form.content.clone());
    let contents = copy.add_object(Stream::new(Dictionary::new(), content));
    let Some(Object::Dictionary(dict)) = copy.objects.get_mut(&id) else {
        unreachable!()
    };
    dict.set("Contents", Object::Reference(contents));
    dict.set("Resources", form.dict.get(b"Resources").unwrap().clone());
    page_text(&copy, page)
}

/// The XObject the page draws under `key`.
fn xobject(doc: &Document, page: ObjectId, key: &[u8]) -> ObjectId {
    let page = doc.get_dictionary(page).unwrap();
    let resources = doc
        .dereference(page.get(b"Resources").unwrap())
        .unwrap()
        .1
        .as_dict()
        .unwrap();
    let xobjects = doc
        .dereference(resources.get(b"XObject").unwrap())
        .unwrap()
        .1
        .as_dict()
        .unwrap();
    xobjects.get(key).unwrap().as_reference().unwrap()
}

fn num(o: &Object) -> f64 {
    match o {
        Object::Integer(n) => *n as f64,
        Object::Real(n) => *n,
        other => panic!("not a number: {other:?}"),
    }
}

/// The stamp a page draws: its name among the page's XObjects, where it is
/// drawn among the page's operators, and the form.
fn stamp_of(doc: &Document, page: ObjectId) -> Option<(usize, ObjectId)> {
    let ops = Content::decode(&doc.get_page_content(page))
        .unwrap()
        .operations;
    let at = ops.iter().position(|op| {
        op.operator == "Do"
            && matches!(&op.operands[..], [Object::Name(n)] if n.starts_with(b"FdStamp"))
    })?;
    let Object::Name(key) = &ops[at].operands[0] else {
        unreachable!()
    };
    Some((at, xobject(doc, page, key)))
}

#[tokio::test]
async fn a_pack_of_mixed_sizes_is_stamped_once_a_page_over_its_content() {
    let Ok(executable) = detect_browser(None) else {
        eprintln!(
            "skipping a_pack_of_mixed_sizes_is_stamped_once_a_page_over_its_content: no headless \
             Chromium on this machine"
        );
        return;
    };
    let env = setup(executable, "build").await;
    std::fs::write(env.dir.join("scan.pdf"), scanned()).unwrap();
    let out = run(&env, BUILD).await.unwrap();
    assert_eq!(out["pages"], json!(4), "{out}");
    assert_eq!(
        out["same"],
        json!(true),
        "the same stamps make the same file"
    );

    let doc = Document::load_mem(&std::fs::read(env.dir.join("pack.pdf")).unwrap()).unwrap();
    let pages = doc.get_pages();

    // `stamp: false`: the cover is not stamped.
    assert!(stamp_of(&doc, pages[&1]).is_none());
    assert!(stamp_text(&doc, 1).is_empty());
    // The build's stamp, its numbers and the part's title filled.
    let plan = stamp_text(&doc, 2);
    assert!(
        plan.contains("Page 2 of 4") && plan.contains("Site plan") && plan.contains("lease on 3"),
        "{plan}"
    );
    // The scan's own stamp, on both its pages.
    for page in [3, 4] {
        let text = stamp_text(&doc, page);
        assert!(text.contains(&format!("Copy · page {page}")), "{text}");
        assert!(!text.contains("of 4"), "{text}");
    }

    // Each overlay page is the size its page is seen at: landscape A4, and
    // the turned Letter page wide.
    let seen = [(2, 841.89, 595.28), (3, 595.0, 842.0), (4, 792.0, 612.0)];
    for (page, w, h) in seen {
        let (_, form) = stamp_of(&doc, pages[&page]).unwrap();
        let form = doc.get_object(form).unwrap().as_stream().unwrap();
        let bbox: Vec<f64> = form
            .dict
            .get(b"BBox")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(num)
            .collect();
        let (bw, bh) = (bbox[2] - bbox[0], bbox[3] - bbox[1]);
        assert!(
            (bw - w).abs() < 1.5 && (bh - h).abs() < 1.5,
            "page {page}: the stamp is {bw}×{bh}, not {w}×{h}"
        );
        // PD3.2: the overlay paints no background, so nothing under the stamp
        // is hidden: no fill at all, only its text.
        let ops = Content::decode(&form.decompressed_content().unwrap_or(form.content.clone()))
            .unwrap()
            .operations;
        assert!(
            !ops.iter().any(|op| matches!(
                op.operator.as_str(),
                "f" | "F" | "f*" | "B" | "B*" | "b" | "b*"
            )),
            "page {page}: the stamp fills something: {:?}",
            ops.iter()
                .map(|op| op.operator.as_str())
                .collect::<Vec<_>>()
        );
    }

    // PD3.2: on the scanned pages, the stamp is drawn after the image that
    // covers the page — over it, not under it.
    for page in [3, 4] {
        let ops = Content::decode(&doc.get_page_content(pages[&page]))
            .unwrap()
            .operations;
        let scan = ops
            .iter()
            .position(|op| op.operator == "Do" && op.operands == vec![name("Scan")])
            .unwrap();
        let (stamp_at, _) = stamp_of(&doc, pages[&page]).unwrap();
        assert!(
            scan < stamp_at,
            "page {page}: the stamp is drawn over the scan"
        );
    }
}

#[tokio::test]
async fn pdf_render_stamps_every_page_with_the_title() {
    let Ok(executable) = detect_browser(None) else {
        eprintln!("skipping pdf_render_stamps_every_page_with_the_title: no headless Chromium");
        return;
    };
    let env = setup(executable, "render").await;
    let out = run(
        &env,
        r##"
        const made = await pdf.render(
          html`<h1>Minutes</h1><div style="break-after: page"></div><p>Actions</p>`,
          { to: fs("records").open("minutes.pdf"), title: "Minutes, December",
            stamp: html`<div style="position: absolute; top: 12pt; left: 12pt">DRAFT
                        <span data-part></span> <span data-page></span>/<span data-pages></span></div>` });
        return { pages: made.pages };
        "##,
    )
    .await
    .unwrap();
    assert_eq!(out["pages"], json!(2), "{out}");
    let doc = Document::load_mem(&std::fs::read(env.dir.join("minutes.pdf")).unwrap()).unwrap();
    for page in [1, 2] {
        let text = stamp_text(&doc, page);
        assert!(
            // Text extraction spaces the numbers apart.
            text.replace(' ', "")
                .contains(&format!("DRAFTMinutes,December{page}/2")),
            "{text}"
        );
    }
    // The document keeps its structure: the stamp is an artifact, not a tag.
    assert!(doc.catalog().unwrap().get(b"StructTreeRoot").is_ok());

    // A stamp is a fragment and html`…`, never a plain string.
    let err = run(
        &env,
        r#"return await pdf.render(html`x`, { to: fs("records").open("a.pdf"), stamp: "Draft" });"#,
    )
    .await
    .unwrap_err();
    assert!(err.contains("plain string"), "{err}");
    let err = run(
        &env,
        r#"return await pdf.render(html`x`, { to: fs("records").open("a.pdf"),
             stamp: html`<!DOCTYPE html><p>Draft</p>` });"#,
    )
    .await
    .unwrap_err();
    assert!(err.contains("whole document"), "{err}");
}

/// A one-page paper whose page says `text` in Helvetica.
fn paper(text: &str) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let tree = doc.new_object_id();
    let mut font = Dictionary::new();
    font.set("Type", name("Font"));
    font.set("Subtype", name("Type1"));
    font.set("BaseFont", name("Helvetica"));
    let font = doc.add_object(font);
    let mut fonts = Dictionary::new();
    fonts.set("F1", Object::Reference(font));
    let mut resources = Dictionary::new();
    resources.set("Font", Object::Dictionary(fonts));
    let content = format!("BT /F1 14 Tf 72 720 Td ({text}) Tj ET");
    let contents = doc.add_object(Stream::new(Dictionary::new(), content.into_bytes()));
    let mut page = Dictionary::new();
    page.set("Type", name("Page"));
    page.set("Parent", Object::Reference(tree));
    page.set("Contents", Object::Reference(contents));
    page.set("Resources", Object::Dictionary(resources));
    page.set(
        "MediaBox",
        Object::Array(vec![0.into(), 0.into(), 595.into(), 842.into()]),
    );
    let page = doc.add_object(page);
    let mut pages = Dictionary::new();
    pages.set("Type", name("Pages"));
    pages.set("Count", 1);
    pages.set("Kids", Object::Array(vec![Object::Reference(page)]));
    doc.objects.insert(tree, Object::Dictionary(pages));
    let mut info = Dictionary::new();
    info.set("Title", Object::string_literal(text));
    let info = doc.add_object(info);
    let mut catalog = Dictionary::new();
    catalog.set("Type", name("Catalog"));
    catalog.set("Pages", Object::Reference(tree));
    let catalog = doc.add_object(catalog);
    doc.trailer.set("Root", Object::Reference(catalog));
    doc.trailer.set("Info", Object::Reference(info));
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

/// Every string, name and (decompressed) stream in a file, and the file's
/// own bytes: wherever a trace of a paper could be.
fn everything_in(bytes: &[u8]) -> Vec<Vec<u8>> {
    fn walk(o: &Object, out: &mut Vec<Vec<u8>>) {
        match o {
            Object::String(s, _) | Object::Name(s) => out.push(s.clone()),
            Object::Array(items) => items.iter().for_each(|i| walk(i, out)),
            Object::Dictionary(d) => d.iter().for_each(|(k, v)| {
                out.push(k.clone());
                walk(v, out);
            }),
            Object::Stream(s) => {
                s.dict.iter().for_each(|(_, v)| walk(v, out));
                out.push(s.decompressed_content().unwrap_or(s.content.clone()));
            }
            _ => {}
        }
    }
    let doc = Document::load_mem(bytes).unwrap();
    let mut out = vec![bytes.to_vec()];
    for o in doc.objects.values() {
        walk(o, &mut out);
    }
    walk(&Object::Dictionary(doc.trailer.clone()), &mut out);
    out
}

/// Whether `needle` is anywhere in the file, as bytes or as UTF-16 (how a
/// title or bookmark that is not plain ASCII is written).
fn traces(bytes: &[u8], needle: &str) -> bool {
    let utf16: Vec<u8> = needle.encode_utf16().flat_map(u16::to_be_bytes).collect();
    everything_in(bytes).iter().any(|hay| {
        [needle.as_bytes(), &utf16[..]]
            .iter()
            .any(|n| hay.windows(n.len()).any(|w| w == *n))
    })
}

/// Tutorial part 3's `pack` step (docs/tutorial-pdf.md step 13), for one
/// recipient. The papers, conflicts and recipient are the payload here, where
/// the tutorial reads them from its tables and the `ForEach`.
const PACK: &str = r##"
  const { recipient: r, papers, conflicts } = payload;
  const conflicted = new Set(conflicts.filter((c) => c.trustee === r.id).map((c) => c.paper));
  const mine = papers.filter((p) => p.part === "A" || (!r.observer && !conflicted.has(p.id)));
  const confidential = html`<div class="mark">Confidential – copy for ${r.name}
    · page <span data-page></span> of <span data-pages></span></div>`;
  const made = await pdf.build({
    parts: [
      { html: html`<h1>Board meeting, 14 January 2027</h1><p>Papers for ${r.name}</p>`, stamp: false },
      { contents: true, stamp: false },
      ...mine.map((p) => ({
        id: `paper-${p.id}`,
        title: p.part === "B" ? `Part B: ${p.title}` : p.title,
        file: fs("records").open(p.file),
        stamp: p.part === "B" ? confidential : null,
      })),
    ],
    stamp: html`<div class="mark">Page <span data-page></span> of <span data-pages></span></div>`,
    css: ".mark { position: absolute; bottom: 20pt; right: 24pt; font: 9pt sans-serif; }",
    to: fs("records").open(`packs/${r.id}.pdf`),
    title: "Board pack, 14 January 2027", lang: "en-GB",
  });
  return { pages: made.pages, parts: made.parts.map((p) => p.title) };
"##;

#[tokio::test]
async fn a_conflicted_trustees_pack_holds_no_trace_of_the_part_b_paper() {
    let Ok(executable) = detect_browser(None) else {
        eprintln!(
            "skipping a_conflicted_trustees_pack_holds_no_trace_of_the_part_b_paper: no headless \
             Chromium"
        );
        return;
    };
    let env = setup(executable, "recipients").await;
    std::fs::create_dir_all(env.dir.join("papers")).unwrap();
    std::fs::write(env.dir.join("papers/accounts.pdf"), paper("ACCOUNTS-TEXT")).unwrap();
    std::fs::write(env.dir.join("papers/farm.pdf"), paper("HOMEFARM-SECRET")).unwrap();
    let papers = json!([
        { "id": 1, "title": "Management accounts", "part": "A", "file": "papers/accounts.pdf" },
        { "id": 2, "title": "Sale of Home Farm", "part": "B", "file": "papers/farm.pdf" },
    ]);
    let conflicts = json!([{ "paper": 2, "trustee": 7 }]);
    let pack_for = |recipient: Json| {
        let code = format!(
            "const payload = {};\n{PACK}",
            json!({ "recipient": recipient, "papers": papers, "conflicts": conflicts })
        );
        let env = &env;
        async move { run(env, &code).await.unwrap() }
    };

    let ann = pack_for(json!({ "id": 7, "name": "Ann Ashby", "observer": false })).await;
    let ben = pack_for(json!({ "id": 8, "name": "Ben Ortiz", "observer": false })).await;
    let ola = pack_for(json!({ "id": 9, "name": "Ola Observer", "observer": true })).await;
    assert_eq!(
        ann["parts"],
        json!([null, "Contents", "Management accounts"]),
        "{ann}"
    );
    assert_eq!(ola["parts"], ann["parts"]);
    assert_eq!(
        ben["parts"],
        json!([
            null,
            "Contents",
            "Management accounts",
            "Part B: Sale of Home Farm"
        ])
    );

    let read = |id: u32| std::fs::read(env.dir.join(format!("packs/{id}.pdf"))).unwrap();
    // What Chromium printed is glyph ids of a subset font, so it is read by
    // extraction: every page, and every page's stamp.
    let printed = |bytes: &[u8]| {
        let doc = Document::load_mem(bytes).unwrap();
        let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
        pages
            .iter()
            .map(|&n| format!("{} {}", page_text(&doc, n), stamp_text(&doc, n)))
            .collect::<Vec<_>>()
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    // Ben's pack has the paper (its text and its own title as bytes), its
    // title in the bookmarks and the contents, and his name stamped on it: the
    // needles are the right ones to look for.
    let bens = read(8);
    for needle in ["HOMEFARM-SECRET", "Part B: Sale of Home Farm"] {
        assert!(traces(&bens, needle), "Ben's pack has no {needle:?}");
    }
    let text = printed(&bens);
    assert!(
        text.contains("Part B: Sale of Home Farm")
            && text.contains("Confidential – copy for Ben Ortiz"),
        "{text}"
    );
    // Ann's and Ola's have none of it: not in a string, a stream or a bookmark
    // anywhere in the file, and not on any page.
    for (who, id) in [("Ann", 7), ("Ola", 9)] {
        let pack = read(id);
        for needle in ["HOMEFARM-SECRET", "Home Farm", "Part B"] {
            assert!(!traces(&pack, needle), "{who}'s pack holds {needle:?}");
        }
        let text = printed(&pack);
        for needle in ["Home Farm", "Part B", "Confidential"] {
            assert!(
                !text.contains(needle),
                "{who}'s pack shows {needle:?}: {text}"
            );
        }
        assert!(traces(&pack, "ACCOUNTS-TEXT") && text.contains("Management accounts"));
    }
}

/// A paper of `pages` pages, each a full-page photograph that does not
/// compress (`bytes` of noise) under a line of text: what a scanned report
/// weighs.
fn heavy_paper(seed: u64, pages: usize, side: usize) -> Vec<u8> {
    let mut state = seed | 1;
    let mut noise = |n: usize| {
        (0..n)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state.to_be_bytes()[4]
            })
            .collect::<Vec<u8>>()
    };
    let mut doc = Document::with_version("1.7");
    let tree = doc.new_object_id();
    let mut font = Dictionary::new();
    font.set("Type", name("Font"));
    font.set("Subtype", name("Type1"));
    font.set("BaseFont", name("Helvetica"));
    let font = doc.add_object(font);
    let mut kids = Vec::new();
    for n in 0..pages {
        let mut image = Dictionary::new();
        image.set("Type", name("XObject"));
        image.set("Subtype", name("Image"));
        image.set("Width", side as i64);
        image.set("Height", side as i64);
        image.set("ColorSpace", name("DeviceRGB"));
        image.set("BitsPerComponent", 8);
        let image =
            doc.add_object(Stream::new(image, noise(side * side * 3)).with_compression(false));
        let mut xobjects = Dictionary::new();
        xobjects.set("Photo", Object::Reference(image));
        let mut fonts = Dictionary::new();
        fonts.set("F1", Object::Reference(font));
        let mut resources = Dictionary::new();
        resources.set("XObject", Object::Dictionary(xobjects));
        resources.set("Font", Object::Dictionary(fonts));
        let content = format!(
            "q 595 0 0 842 0 0 cm /Photo Do Q BT /F1 14 Tf 72 790 Td (Paper {seed}, page {}) Tj ET",
            n + 1
        );
        let contents = doc.add_object(Stream::new(Dictionary::new(), content.into_bytes()));
        let mut page = Dictionary::new();
        page.set("Type", name("Page"));
        page.set("Parent", Object::Reference(tree));
        page.set("Contents", Object::Reference(contents));
        page.set("Resources", Object::Dictionary(resources));
        page.set(
            "MediaBox",
            Object::Array(vec![0.into(), 0.into(), 595.into(), 842.into()]),
        );
        kids.push(Object::Reference(doc.add_object(page)));
    }
    let mut tree_dict = Dictionary::new();
    tree_dict.set("Type", name("Pages"));
    tree_dict.set("Count", kids.len() as i64);
    tree_dict.set("Kids", Object::Array(kids));
    doc.objects.insert(tree, Object::Dictionary(tree_dict));
    let mut catalog = Dictionary::new();
    catalog.set("Type", name("Catalog"));
    catalog.set("Pages", Object::Reference(tree));
    let catalog = doc.add_object(catalog);
    doc.trailer.set("Root", Object::Reference(catalog));
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

/// The cgroup's peak memory so far: the test process, its PDF worker children
/// and Chromium together, where the test runs in a scope of its own.
fn cgroup_peak() -> Option<u64> {
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    let path = cgroup.lines().find_map(|l| l.strip_prefix("0::"))?;
    std::fs::read_to_string(format!("/sys/fs/cgroup{path}/memory.peak"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// TODO-pdf PD3.5: a 300-page, 50 MB pack, built and then stamped, timed. Run
/// on a small server's budget with the real worker child:
///
/// ```text
/// SC_PDF_WORKER_EXE=target/debug/feldspar TMPDIR=target/pdf-measure \
///   systemd-run --user --scope -q -p MemoryMax=4G -p MemorySwapMax=0 \
///   taskset -c 0,1 target/debug/deps/it-… pdf_stamp::a_300_page_pack --ignored --nocapture
/// ```
#[tokio::test]
#[ignore = "a measurement, not a check: see TODO-pdf PD3.5"]
async fn a_300_page_pack_of_50_mb_is_built_and_stamped() {
    let Ok(executable) = detect_browser(None) else {
        eprintln!("skipping a_300_page_pack_of_50_mb_is_built_and_stamped: no headless Chromium");
        return;
    };
    let env = setup(executable, "measure").await;
    if let Some(exe) = std::env::var_os("SC_PDF_WORKER_EXE") {
        env.catalog
            .set_extension(Some(Arc::new(sc_pdf::PdfWorker::child(PathBuf::from(exe)))));
    }
    std::fs::create_dir_all(env.dir.join("papers")).unwrap();
    let mut total = 0;
    for n in 1..=10u64 {
        let bytes = heavy_paper(n, 30, 240);
        total += bytes.len();
        std::fs::write(env.dir.join(format!("papers/{n}.pdf")), bytes).unwrap();
    }
    eprintln!("inputs: 10 papers, 300 pages, {:.1} MB", total as f64 / 1e6);
    for stamped in [false, true] {
        let code = format!(
            r##"
            const parts = [
              {{ html: html`<h1>Board pack</h1>`, stamp: false }},
              {{ contents: true, stamp: false }},
            ];
            for (let n = 1; n <= 10; n++) {{
              parts.push({{ title: `Paper ${{n}}`, file: fs("records").open(`papers/${{n}}.pdf`) }});
            }}
            const made = await pdf.build({{
              parts, to: fs("records").open("pack-{stamped}.pdf"), title: "Board pack",
              {stamp}
              css: ".mark {{ position: absolute; bottom: 20pt; right: 24pt; font: 9pt sans-serif; }}",
            }});
            return {{ pages: made.pages }};
            "##,
            stamp = if stamped {
                r#"stamp: html`<div class="mark">Confidential – copy for Ann Ashby · <span data-part></span> · page <span data-page></span> of <span data-pages></span></div>`,"#
            } else {
                ""
            }
        );
        let started = std::time::Instant::now();
        let out = run(&env, &code).await.unwrap();
        let took = started.elapsed();
        let size = std::fs::metadata(env.dir.join(format!("pack-{stamped}.pdf")))
            .unwrap()
            .len();
        eprintln!(
            "stamped {stamped}: {} pages, {:.1} MB, {:.1} s, cgroup peak so far {:?} MB",
            out["pages"],
            size as f64 / 1e6,
            took.as_secs_f64(),
            cgroup_peak().map(|b| b / 1_000_000)
        );
        assert_eq!(out["pages"], json!(302));
    }
}
