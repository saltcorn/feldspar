//! docs/tutorial-pdf.md part 5 (TODO-pdf PD5.3): notices of the AGM for 500
//! members, as the tutorial writes them.
//!
//! - Step 21, a workflow with no code but the line that loads the members: a
//!   `ForEach` whose body is a `make_pdf` step, one file per member, over a
//!   stand-in renderer, so what is pinned is the loop, the paths and the
//!   escaping, not the browser.
//! - Step 22, one file of every letter from a code body, over the server's real
//!   browser: 500 pages, each member's letter on their own page, and the
//!   address block at the millimetres the stylesheet gives it, measured in the
//!   PDF. Skipped, saying so, where the machine has no headless Chromium.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use lopdf::content::Content;
use lopdf::{Document, Object, dictionary};
use sc_action::{
    ActionContext, Event, EventKind, Trigger, TriggerBody, TriggerDispatcher, TriggerId,
};
use sc_action_builtins::builtin_actions;
use sc_agent::{RunState, bootstrap_runs, require_run};
use sc_auth::SessionStore;
use sc_catalog::{Catalog, DataField};
use sc_db::DatabaseDriver;
use sc_db_sqlite::SqliteDriver;
use sc_error::Result;
use sc_expr::{DenoEvaluator, JsEvaluator};
use sc_files::LocalFileStore;
use sc_pdf::{PdfRenderer, RenderJob, RenderSource, Renderer};
use sc_server::{AppMounts, ChromiumDriver, DriverConfig, detect_browser, install_pdf_renderer};
use sc_test_harness::Teardown;
use sc_types::clock::ManualClock;
use sc_types::{Attrs, BasicType, Role, TypeRef};
use sc_workflow::{
    Next, Step, StepKind, Workflow, bootstrap_run_traces, bootstrap_workflow_versions, run_state,
    save_workflow, start_run,
};
use serde_json::{Value as Json, json};

const MEMBERS: usize = 500;

/// Step 20's stylesheet, as the tutorial prints it.
const LETTER_CSS: &str = "@page { size: A4; margin: 0; }
body { margin: 0; font: 11pt 'Liberation Sans', sans-serif; }
.letter { position: relative; width: 210mm; height: 297mm; overflow: hidden;
          break-after: page; }
.letter:last-child { break-after: auto; }
.address { position: absolute; top: 45mm; left: 20mm; width: 90mm; height: 35mm;
           overflow: hidden; line-height: 1.25; }
.body { position: absolute; top: 100mm; left: 25mm; right: 20mm; }
.ref { position: absolute; top: 45mm; left: 130mm; font-size: 9pt; }";

/// Step 21's letter, a `make_pdf` template.
const LETTER_TEMPLATE: &str = r#"<div class="letter">
  <div class="address">{{ context.member.name }}<br>{{ context.member.address_1 }}<br>
    {{ context.member.address_2 }}<br>{{ context.member.town }}<br>{{ context.member.postcode }}</div>
  <div class="ref">Membership no. {{ context.member.number }}</div>
  <div class="body">
    <p>Dear {{ context.member.name }},</p>
    <p>Notice is given that the Annual General Meeting of the charity will be held on
       Saturday 6 March 2027 at 11:00, at the Friends Meeting House.</p>
    <p>Yours sincerely,<br>The Secretary</p>
  </div>
</div>"#;

/// Step 22's body, after the `CSS` constant the tutorial says it starts with.
const PRINT_RUN: &str = r#"const members = await db.members.orderBy("name").rows();
const letters = members.map((m) => html`<div class="letter">
  <div class="address">${m.name}<br>${m.address_1}<br>${m.address_2 ?? ""}<br>
    ${m.town}<br>${m.postcode}</div>
  <div class="ref">Membership no. ${m.number}</div>
  <div class="body">
    <p>Dear ${m.name},</p>
    <p>Notice is given that the Annual General Meeting of the charity will be held on
       Saturday 6 March 2027 at 11:00, at the Friends Meeting House.</p>
    <p>Yours sincerely,<br>The Secretary</p>
  </div>
</div>`);
const made = await pdf.render(html`${letters}`, {
  to: fs("records").open("agm/2027/print-run.pdf"),
  title: "Notices of the AGM, 2027",
  lang: "en-GB",
  minRole: 30,
  page: { size: "A4", margin: "0" },
  css: CSS, // step 20's CSS, as a string constant at the top of the body
});
if (made.pages !== members.length) {
  throw new Error(`${members.length} letters printed on ${made.pages} pages: one ran over`);
}
return { letters: members.length, pages: made.pages, sha256: made.sha256 };"#;

/// Member `n`'s name. They sort as they are numbered, so the `n`th page is
/// theirs; the seventh has a name that must be escaped, and every third has
/// no second address line.
fn name_of(n: usize) -> String {
    match n {
        7 => "Member 007 Smith & Sons <Ltd>".to_owned(),
        _ => format!("Member {n:03}"),
    }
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
    fn records(&self) -> PathBuf {
        self.dir.join("records")
    }

    /// A `run_js_code` body, run as the chair.
    async fn run_code(&self, code: &str) -> std::result::Result<Json, String> {
        let registry = builtin_actions().unwrap();
        let action = registry.require("run_js_code").unwrap().clone();
        let cfg: Attrs = [
            ("code".to_owned(), json!(code)),
            ("timeout_ms".to_owned(), json!(60_000)),
        ]
        .into_iter()
        .collect();
        let event = Event::new(EventKind::None).caller(Role::of(30), None);
        let mut ctx =
            ActionContext::new(&self.catalog, &event, &cfg, "agm").with_evaluator(&self.engine);
        action
            .run(&mut ctx)
            .await
            .map_err(|e| sc_error::format_chain(&e))
    }
}

/// Step 19's `members`, filled with [`MEMBERS`] of them, and part 1's
/// `records` store, over SQLite.
async fn setup(tag: &str) -> Result<Env> {
    let dir = std::env::temp_dir().join(format!(
        "sc-server-agm-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(dir.join("records")).unwrap();
    let driver: Arc<dyn DatabaseDriver> = Arc::new(SqliteDriver::open(dir.join("agm.db"))?);
    let catalog = Arc::new(Catalog::init(driver).await?);
    let teardown = Teardown::new();
    teardown.add(catalog.teardown_hook());
    sc_auth::bootstrap(&catalog).await?;
    sc_app::bootstrap(&catalog).await?;
    sc_catalog::bootstrap_table_meta(&catalog).await?;
    sc_catalog::bootstrap_field_meta(&catalog).await?;
    sc_catalog::bootstrap_file_stores(&catalog).await?;
    catalog.connect_file_store(Arc::new(LocalFileStore::new(
        "records",
        dir.join("records"),
    )?))?;
    let text = || TypeRef::Basic(BasicType::Text);
    catalog
        .create_table(
            "members",
            &[
                DataField::plain("id", TypeRef::Basic(BasicType::Int))
                    .required()
                    .primary_key(),
                DataField::plain("name", text()),
                DataField::plain("address_1", text()),
                DataField::plain("address_2", text()),
                DataField::plain("town", text()),
                DataField::plain("postcode", text()),
                DataField::plain("number", TypeRef::Basic(BasicType::Int)),
            ],
        )
        .await?;
    let env = Env {
        catalog,
        dir,
        engine: Arc::new(DenoEvaluator::new()),
        _teardown: teardown,
    };
    let members: Vec<Json> = (1..=MEMBERS)
        .map(|n| {
            json!({
                "id": n,
                "name": name_of(n),
                "address_1": format!("{n} High Street"),
                "address_2": if n % 3 == 0 { Json::Null } else { json!("Upper Flat") },
                "town": "Exeter",
                "postcode": format!("EX{} 1AB", n % 10),
                "number": 10_000 + n,
            })
        })
        .collect();
    let seed = format!(
        "await db.members.insert({}); return null;",
        Json::Array(members)
    );
    env.run_code(&seed).await.unwrap();
    Ok(env)
}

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

fn action_step(name: &str, action: &str, configuration: Json) -> Step {
    let Json::Object(configuration) = configuration else {
        unreachable!()
    };
    Step::new(
        name,
        StepKind::Action {
            action: action.to_owned(),
            configuration: configuration.into_iter().collect(),
        },
    )
}

/// Step 21: `load`, `each` over it as `member`, and `notice`, a `make_pdf`
/// per member. Every member gets their own file, at the path the template
/// names, with their own letter escaped.
#[tokio::test]
async fn a_for_each_prints_a_notice_per_member_with_make_pdf() -> Result<()> {
    let env = setup("each").await?;
    let jobs = Arc::new(Recorder::default());
    let renderer: Arc<dyn Renderer> = jobs.clone();
    env.catalog
        .set_extension(Some(Arc::new(PdfRenderer(renderer))));
    bootstrap_workflow_versions(&env.catalog).await?;
    bootstrap_run_traces(&env.catalog).await?;
    bootstrap_runs(&env.catalog).await?;
    let registry = builtin_actions()?;
    let dispatcher =
        Arc::new(TriggerDispatcher::new(Arc::new(registry)).with_evaluator(env.engine.clone()));

    let trigger = Trigger::with_body(
        TriggerId::new(),
        "agm_notices",
        EventKind::None,
        TriggerBody::Workflow,
    );
    let mut workflow = Workflow::of(
        trigger.id,
        1,
        vec![
            action_step(
                "load",
                "run_js_code",
                json!({ "code": r#"return await db.members.orderBy("name").rows();"# }),
            )
            .then(Next::step("each")),
            Step::new(
                "each",
                StepKind::ForEach {
                    over: "context.load".to_owned(),
                    var: "member".to_owned(),
                    body: "notice".to_owned(),
                },
            )
            .then(Next::End),
            action_step(
                "notice",
                "make_pdf",
                json!({
                    "source": "html",
                    "html": format!("<style>{LETTER_CSS}</style>\n{LETTER_TEMPLATE}"),
                    "store": "records",
                    "file": "agm/2027/{{ context.member.number }}.pdf",
                    "title": "Notice of the AGM, {{ context.member.name }}",
                    "lang": "en-GB",
                    "margin": "0",
                    "then": "nothing",
                }),
            )
            .then(Next::End),
        ],
    );
    // Two steps a member, `each` and `notice`: the default budget of 1000
    // stops at the 499th, as the tutorial says.
    workflow.max_steps = 1100;
    save_workflow(&env.catalog, &workflow, "v1", None).await?;
    let event = Event::new(EventKind::None).caller(Role::of(30), None);
    let clock = ManualClock::new(Utc::now());
    let run = start_run(
        &env.catalog,
        &dispatcher,
        &clock,
        &trigger,
        &event,
        vec!["agm_notices".to_owned()],
    )
    .await?;

    let stored = require_run(&env.catalog, run.id).await?;
    assert_eq!(stored.state, RunState::Done, "{:?}", stored.error);
    let jobs = jobs.0.lock().unwrap();
    assert_eq!(jobs.len(), MEMBERS, "one render per member");
    for n in 1..=MEMBERS {
        let file = env.records().join(format!("agm/2027/{}.pdf", 10_000 + n));
        assert!(
            std::fs::metadata(&file).is_ok_and(|m| m.len() > 0),
            "{}",
            file.display()
        );
    }
    let html_of = |nth: usize| match &jobs[nth].source {
        RenderSource::Html { html, .. } => html.clone(),
        other => panic!("an HTML render: {other:?}"),
    };
    // In the order the members were loaded, each with their own address.
    let first = html_of(0);
    assert!(first.contains("Member 001<br>1 High Street<br>"), "{first}");
    assert!(first.contains("Membership no. 10001"), "{first}");
    assert!(first.contains("top: 45mm; left: 20mm"), "{first}");
    let seventh = html_of(6);
    assert!(
        seventh.contains("Member 007 Smith &amp; Sons &lt;Ltd&gt;"),
        "the name is escaped: {seventh}"
    );
    assert!(!seventh.contains("<Ltd>"), "{seventh}");
    // A member with no second line gets an empty one, not `null`.
    let third = html_of(2);
    assert!(third.contains("3 High Street<br>"), "{third}");
    assert!(!third.contains("null"), "{third}");
    assert_eq!(jobs[0].page.margins, sc_pdf::Margins::all(0.0));
    assert_eq!(
        jobs[499].title.as_deref(),
        Some("Notice of the AGM, Member 500")
    );
    // The last iteration's answer is in the context under the step's name.
    let state = run_state(&stored)?;
    assert_eq!(state.context()["notice"]["pages"], json!(1));
    assert_eq!(
        state.context()["notice"]["file"],
        json!({ "store": "records", "path": "agm/2027/10500.pdf" })
    );
    Ok(())
}

fn browser(test: &str) -> Option<PathBuf> {
    match detect_browser(None) {
        Ok(path) => Some(path),
        Err(reason) => {
            eprintln!("skipping {test}: no headless Chromium on this machine ({reason})");
            None
        }
    }
}

const MM_PER_PT: f64 = 25.4 / 72.0;

/// Where each piece of text on `page` starts, in millimetres from the
/// paper's top-left corner. Follows `cm`, `q`/`Q`, `Tm` and
/// `Td`, which is all a browser's PDF uses to place a run of glyphs.
fn text_origins(doc: &Document, page: u32) -> Vec<(f64, f64)> {
    type Matrix = [f64; 6];
    fn mul(a: Matrix, b: Matrix) -> Matrix {
        [
            a[0] * b[0] + a[1] * b[2],
            a[0] * b[1] + a[1] * b[3],
            a[2] * b[0] + a[3] * b[2],
            a[2] * b[1] + a[3] * b[3],
            a[4] * b[0] + a[5] * b[2] + b[4],
            a[4] * b[1] + a[5] * b[3] + b[5],
        ]
    }
    fn numbers(operands: &[Object]) -> Option<Vec<f64>> {
        operands
            .iter()
            .map(|o| o.as_float().ok().map(f64::from))
            .collect()
    }
    let id = doc.get_pages()[&page];
    let content = Content::decode(&doc.get_page_content(id)).unwrap();
    let height = 842.0_f64;
    let identity = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut ctm = identity;
    let mut saved = Vec::new();
    let (mut tm, mut line) = (identity, identity);
    let mut found = Vec::new();
    for op in content.operations {
        match op.operator.as_str() {
            "q" => saved.push(ctm),
            "Q" => ctm = saved.pop().unwrap_or(identity),
            "cm" => {
                if let Some(n) = numbers(&op.operands) {
                    ctm = mul([n[0], n[1], n[2], n[3], n[4], n[5]], ctm);
                }
            }
            "BT" => (tm, line) = (identity, identity),
            "Tm" => {
                if let Some(n) = numbers(&op.operands) {
                    tm = [n[0], n[1], n[2], n[3], n[4], n[5]];
                    line = tm;
                }
            }
            "Td" | "TD" => {
                if let Some(n) = numbers(&op.operands) {
                    line = mul([1.0, 0.0, 0.0, 1.0, n[0], n[1]], line);
                    tm = line;
                }
            }
            "Tj" | "TJ" => {
                let at = mul(tm, ctm);
                found.push((at[4] * MM_PER_PT, (height - at[5]) * MM_PER_PT));
            }
            _ => {}
        }
    }
    found
}

/// Step 22: one render of every letter, a page each, with the address block
/// where the window of a DL envelope is.
#[tokio::test]
async fn one_file_of_500_letters_puts_each_address_in_the_window() -> Result<()> {
    let Some(executable) = browser("one_file_of_500_letters") else {
        return Ok(());
    };
    let env = setup("print-run").await?;
    let apps = Arc::new(AppMounts::new(env.catalog.clone()));
    let sessions = Arc::new(SessionStore::database(env.catalog.clone()));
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
    install_pdf_renderer(&env.catalog, &driver);

    let code = format!("const CSS = {};\n{PRINT_RUN}", json!(LETTER_CSS));
    let answer = env.run_code(&code).await.unwrap();
    assert_eq!(answer["letters"], json!(MEMBERS));
    assert_eq!(answer["pages"], json!(MEMBERS), "a page per letter");

    let bytes = std::fs::read(env.records().join("agm/2027/print-run.pdf")).unwrap();
    let doc = Document::load_mem(&bytes).unwrap();
    assert_eq!(doc.get_pages().len(), MEMBERS);
    for n in [1, 7, 250, MEMBERS] {
        let text = doc.extract_text(&[u32::try_from(n).unwrap()]).unwrap();
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            text.contains(&name_of(n)),
            "page {n} is {}: {text}",
            name_of(n)
        );
        assert!(
            text.contains(&format!("Membership no. {}", 10_000 + n)),
            "{text}"
        );
    }
    // The first line of the address starts at 45 mm down and 20 mm in, on
    // every page: no letter ran over and moved the ones after it. The text's
    // origin is its baseline, one line below the box's top.
    for n in [1, 250, MEMBERS] {
        let origins = text_origins(&doc, u32::try_from(n).unwrap());
        let (x, y) = origins
            .iter()
            .copied()
            .filter(|(x, _)| *x < 100.0)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .expect("text on the left of the page");
        assert!(
            (x - 20.0).abs() < 1.0,
            "page {n}: the address is {x:.1} mm in"
        );
        assert!(
            (45.0..52.0).contains(&y),
            "page {n}: the address's first baseline is {y:.1} mm down"
        );
    }
    driver.shutdown();
    Ok(())
}
