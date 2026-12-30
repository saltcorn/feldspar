//! `view_app` against a real headless Chromium (TODO 6b.6–6b.9).
//!
//! A fixture application — a notes list read through its REST API under an
//! ownership formula, a field and a button, a button that throws, a link off the
//! site and a request that 404s — is built by `coding`'s `check`, mounted as the
//! run's preview, and looked at through the tool exactly as a run would: the
//! server's own driver, its loopback listener, and a session for the caller.
//!
//! **Skipped, saying so, where no Chromium is installed**: these tests need an
//! external browser, which `feldspar setup` installs on a server.

use sc_types::Role;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use sc_agent::{
    AppPreviewer, BrowserDriver, HostCapabilities, RunCaller, RunId, RunMode, TraitContext,
};
use sc_app::{ApiConfig, Application, FrameworkRef, bootstrap, save_application};
use sc_auth::{RoleDef, SessionStore, User, create_user, save_role};
use sc_catalog::{Catalog, FileStoreId, TableMeta, save_table_meta};
use sc_error::Result;
use sc_files::LocalFileStore;
use sc_server::{
    AppMounts, ChromiumDriver, ServerConfig, admin_handlers, default_js_evaluator, detect_browser,
    install_agents_on, serve_browser,
};
use sc_test_harness::{TestDb, TestServer};
use sc_types::Attrs;
use serde_json::{Value as Json, json};

/// Under `.app` on purpose: Chromium opens every name there over HTTPS only (its
/// built-in HSTS list), so plain HTTP to the server fails there and nowhere
/// else. A browser built more than ten weeks ago ignores that list.
const BASE_DOMAIN: &str = "example.app";
const ALICE: &str = "alice@example.com";
const BOB: &str = "bob@example.com";

/// The browser, or `None` after saying why the test is skipped.
fn browser(test: &str) -> Option<PathBuf> {
    match detect_browser(None) {
        Ok(path) => Some(path),
        Err(reason) => {
            eprintln!("skipping {test}: no headless Chromium on this machine ({reason})");
            None
        }
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!(
            "sc-server-view-app-{}-{tag}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

const INDEX_HTML: &str = r#"<!doctype html>
<html><head><title>Notes</title></head><body>
<h1>Notes</h1>
<ul id="notes"></ul>
<input id="new" aria-label="New note">
<button id="add">Add</button>
<ul id="added"></ul>
<button id="boom">Break</button>
<label>Kind <select id="kind"><option value="">Choose</option><option value="number">A number</option><option value="text">Some text</option></select></label>
<p id="picked"></p>
<details><summary>More</summary><p>Hidden until opened</p></details>
<p style="text-transform: uppercase">Estimate, before</p>
<div id="list"><button>Row one</button></div>
<button id="rerender">Render again</button>
<a href="https://example.org/away">Away</a>
<script src="/app.js"></script>
</body></html>
"#;

const APP_JS: &str = r#"
document.getElementById('add').addEventListener('click', () => {
  const li = document.createElement('li');
  li.textContent = 'added ' + document.getElementById('new').value;
  document.getElementById('added').appendChild(li);
});
document.getElementById('kind').addEventListener('change', (e) => {
  document.getElementById('picked').textContent = 'picked ' + e.target.value;
});
document.getElementById('rerender').addEventListener('click', () => {
  document.getElementById('list').innerHTML = '<button>Row one</button>';
});
document.getElementById('boom').addEventListener('click', () => {
  throw new Error('kaboom');
});
fetch('/api/missing');
fetch('/api/notes').then((r) => r.json()).then((rows) => {
  for (const row of rows) {
    const li = document.createElement('li');
    li.textContent = row.title;
    document.getElementById('notes').appendChild(li);
  }
  const done = document.createElement('p');
  done.textContent = 'loaded';
  document.body.appendChild(done);
});
"#;

/// A page worked by keys: a field, a rich text, a grid that handles its own keys
/// and pastes, and two kinds of drag.
const KEYS_HTML: &str = r#"<!doctype html>
<html><head><title>Keys</title></head><body>
<label>Amount <input id="amount" value="7"></label>
<div id="rich" contenteditable="true" role="textbox" aria-label="Rich"></div>
<div id="grid" role="grid" tabindex="0" aria-label="Sheet">
  <div role="row"><div role="gridcell">A1</div><div role="gridcell">B1</div></div>
</div>
<div id="card" draggable="true" role="button">Card</div>
<div id="bin" role="button">Bin</div>
<div id="knob" role="button">Knob</div>
<button id="unsaved">Edit</button>
<div id="log"></div>
<script src="/keys.js"></script>
</body></html>
"#;

const KEYS_JS: &str = r#"
const at = (id) => document.getElementById(id);
const log = (text) => {
  // One element each: a snapshot cuts a long text short.
  const line = document.createElement('p');
  line.textContent = '[' + text + ']';
  at('log').appendChild(line);
};
at('amount').addEventListener('keydown', (e) => {
  if (e.key === 'Enter') log('saved ' + e.target.value);
});
at('grid').addEventListener('click', (e) => log('cell ' + e.target.textContent));
at('grid').addEventListener('keydown', (e) => {
  const held = [e.ctrlKey && 'ctrl', e.shiftKey && 'shift'].filter(Boolean).join('+');
  if (!['Control', 'Shift'].includes(e.key)) log('key ' + held + ' ' + e.key);
});
document.addEventListener('paste', (e) => {
  if (e.target.id !== 'amount') {
    log('paste ' + e.isTrusted + ' ' + JSON.stringify(e.clipboardData.getData('text/plain')));
  }
});
at('card').addEventListener('dragstart', (e) => e.dataTransfer.setData('text/plain', 'the card'));
at('bin').addEventListener('dragover', (e) => e.preventDefault());
at('bin').addEventListener('drop', (e) => {
  e.preventDefault();
  log('dropped ' + e.dataTransfer.getData('text/plain'));
});
at('unsaved').addEventListener('click', () => {
  log('sure ' + confirm('Sure?'));
  window.addEventListener('beforeunload', (e) => e.preventDefault());
});
let held = false;
at('knob').addEventListener('pointerdown', () => { held = true; });
document.addEventListener('pointerup', (e) => {
  if (held) log('knob on ' + document.elementFromPoint(e.clientX, e.clientY).id);
  held = false;
});
"#;

fn write_source(root: &Path) {
    let web = root.join("web");
    std::fs::create_dir_all(web.join("src")).unwrap();
    std::fs::write(web.join("index.html"), INDEX_HTML).unwrap();
    std::fs::write(web.join("app.js"), APP_JS).unwrap();
    std::fs::write(web.join("keys.html"), KEYS_HTML).unwrap();
    std::fs::write(web.join("keys.js"), KEYS_JS).unwrap();
    std::fs::write(
        web.join("build.sh"),
        "#!/bin/sh\nset -e\nmkdir -p dist\ncp index.html app.js keys.html keys.js dist/\n",
    )
    .unwrap();
}

fn notes_app() -> Application {
    let framework = FrameworkRef::new("code")
        .with("store", "apps")
        .with("source", "web")
        .with("output", "web/dist")
        .with("command", "sh build.sh")
        .with("client", "web/src/client.ts");
    Application::new("Notes", "notes", framework)
        .with_table("notes".to_owned())
        .with_file_store(FileStoreId("apps".to_owned()))
        .with_api(ApiConfig::new("rest", "/api"))
}

struct Env {
    catalog: Arc<Catalog>,
    agents: sc_server::AgentServices,
    apps: Arc<AppMounts>,
    driver: Arc<ChromiumDriver>,
    alice: User,
    bob: User,
    _tmp: TempDir,
    db: TestDb,
}

async fn setup(tag: &str, executable: PathBuf) -> Result<Env> {
    let tmp = TempDir::new(tag);
    let TestServer { db, catalog, .. } = TestServer::builder()
        .sql(
            "CREATE TABLE notes (\
               id bigint generated by default as identity primary key, \
               title text not null, \
               owner text); \
             INSERT INTO notes (title, owner) VALUES \
               ('alice note', 'alice@example.com'), ('bob note', 'bob@example.com');",
        )
        .build()
        .await?;
    sc_auth::bootstrap(&catalog).await?;
    sc_catalog::bootstrap_table_meta(&catalog).await?;
    sc_catalog::bootstrap_field_meta(&catalog).await?;
    sc_catalog::bootstrap_file_stores(&catalog).await?;
    bootstrap(&catalog).await?;
    write_source(&tmp.0);
    catalog.connect_file_store(Arc::new(LocalFileStore::new("apps", &tmp.0)?))?;

    save_role(&catalog, &RoleDef::new(Role::of(80), "Member")).await?;
    create_user(&catalog, "admin@example.com", "admin-pw", Role::ADMIN).await?;
    let alice = create_user(&catalog, ALICE, "alice-pw", Role::of(80)).await?;
    let bob = create_user(&catalog, BOB, "bob-pw", Role::of(80)).await?;
    let mut meta = TableMeta::new("notes").access(Role::ADMIN, Role::ADMIN);
    // Admin-only floors: the formula is the only way a member reads a row.
    meta.set_ownership_formula(Some("owner === user.email"));
    save_table_meta(&catalog, &meta).await?;
    save_application(&catalog, &notes_app()).await?;

    let agents = install_agents_on(
        &catalog,
        HostCapabilities {
            browser: Ok(executable),
        },
    )
    .await?;
    let apps = Arc::new(
        AppMounts::new(catalog.clone())
            .with_evaluator(default_js_evaluator())
            .with_agents(agents.clone())
            .with_base_domain(Some(BASE_DOMAIN.to_owned())),
    );
    let sessions = Arc::new(SessionStore::database(catalog.clone()));
    let config = ServerConfig {
        base_domain: Some(BASE_DOMAIN.to_owned()),
        browser_contexts: 2,
        // As the other browser tests: CI runners (Ubuntu 24.04) block the
        // user namespaces Chromium's sandbox needs.
        browser_sandbox: false,
        ..ServerConfig::default()
    };
    let driver = serve_browser(
        &config,
        &sc_api::admin_endpoints(),
        &admin_handlers(catalog.clone(), apps.clone()),
        &sessions,
        &apps,
    )
    .await?
    .expect("a browser was found, so the driver starts");
    Ok(Env {
        catalog,
        agents,
        apps,
        driver,
        alice,
        bob,
        _tmp: tmp,
        db,
    })
}

fn config(extra: &[(&str, Json)]) -> Attrs {
    let mut config: Attrs = [
        ("store", json!("apps")),
        ("root", json!("web")),
        ("may_check", json!(true)),
        ("checks", json!([])),
        ("application", json!("notes")),
        ("may_view_app", json!(true)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    for (k, v) in extra {
        config.insert((*k).to_owned(), v.clone());
    }
    config
}

/// One run's calls on `coding`, with the server's previews and browser.
struct Run<'e> {
    env: &'e Env,
    id: RunId,
    caller: RunCaller,
    config: Attrs,
    state: Json,
    mode: RunMode,
}

impl<'e> Run<'e> {
    fn new(env: &'e Env, caller: RunCaller, config: Attrs) -> Run<'e> {
        Run {
            env,
            id: RunId::new(),
            caller,
            config,
            state: Json::Null,
            mode: RunMode::Act,
        }
    }

    /// Call `tool_apps_web` and return its text and images.
    async fn call(&mut self, tool: &str, args: Json) -> (Result<String>, usize) {
        let registry = sc_agent_builtins::builtin_traits().unwrap();
        let coding = registry.require("coding").unwrap().clone();
        let previews: &dyn AppPreviewer = self.env.apps.as_ref();
        let browser: &dyn BrowserDriver = self.env.driver.as_ref();
        let mut ctx = TraitContext {
            catalog: &self.env.catalog,
            caller: &self.caller,
            agent: "builder",
            run: self.id,
            mode: self.mode,
            trait_state: &mut self.state,
            evaluator: None,
            triggers: None,
            delegate: None,
            previews: Some(previews),
            browser: Some(browser),
            requests: None,
            modules: None,
            signals: Vec::new(),
            images: Vec::new(),
            extras: Default::default(),
        };
        let result = coding
            .call(&self.config, &format!("{tool}_apps_web"), &args, &mut ctx)
            .await
            .map(|j| j.as_str().unwrap_or_default().to_owned());
        (result, ctx.images.len())
    }

    /// `check` in this run, as the admin: a build runs the project's own code
    /// on the server, so only an admin's run may build. The preview it mounts
    /// is the run's, and the run's own caller looks at it afterwards.
    async fn check_as_admin(&mut self) -> Result<String> {
        let admin = sc_auth::load_user_by_email(&self.env.catalog, "admin@example.com")
            .await?
            .expect("the admin");
        let caller = std::mem::replace(&mut self.caller, console(admin));
        let report = self.call("check", json!({})).await.0;
        self.caller = caller;
        report
    }

    async fn view(&mut self, args: Json) -> String {
        match self.call("view_app", args.clone()).await.0 {
            Ok(text) => text,
            Err(e) => panic!("view_app {args}: {e}"),
        }
    }

    /// The run ends: what the driver's drop guard does.
    fn end(&self) {
        AppPreviewer::unmount_previews(self.env.apps.as_ref(), self.id);
        BrowserDriver::close(self.env.driver.as_ref(), self.id.0);
    }
}

/// The ref a snapshot gives the line containing `needle`.
fn reference(snapshot: &str, needle: &str) -> String {
    let line = snapshot
        .lines()
        .find(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("no `{needle}` in:\n{snapshot}"));
    line.split_whitespace()
        .find(|w| w.starts_with("@e"))
        .unwrap_or_else(|| panic!("no ref on `{line}`"))
        .to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_user_run_builds_looks_clicks_fills_and_hears_about_errors() -> Result<()> {
    let Some(executable) = browser("a_user_run_builds_looks_clicks_fills_and_hears_about_errors")
    else {
        return Ok(());
    };
    let env = setup("user", executable).await?;
    let mut run = Run::new(&env, RunCaller::user(env.alice.clone()), config(&[]));

    // Before a green check there is nothing Alice may look at: below admin
    // the build output on disk is not previewed (security review #16), and
    // the tool says who can build it.
    let err = run.call("view_app", json!({"action": "snapshot"})).await.0;
    let err = err.unwrap_err().to_string();
    assert!(err.contains("an administrator can build"), "{err}");

    // Alice may not build: that runs the project's code on the server.
    let err = run
        .call("check", json!({}))
        .await
        .0
        .unwrap_err()
        .to_string();
    assert!(err.contains("administrator"), "{err}");
    let report = run.check_as_admin().await?;
    assert!(
        report.contains("preview: this build of `notes` is mounted"),
        "{report}"
    );

    // goto: the page, as Alice. Her note, not Bob's, and the 404 reported.
    let opened = run.view(json!({"action": "goto", "path": "/"})).await;
    assert!(
        opened.starts_with("view_app goto /\nurl: https://"),
        "{opened}"
    );
    assert!(
        opened.contains("--notes.example.app/ (status 200)"),
        "{opened}"
    );
    let page = run
        .view(json!({"action": "wait_for", "text": "loaded", "timeout": 10}))
        .await;
    assert!(page.contains("heading \"Notes\" [level=1]"), "{page}");
    assert!(page.contains("alice note"), "{page}");
    assert!(!page.contains("bob note"), "{page}");
    // What went wrong while the page loaded is reported once, with the call
    // it happened in.
    let both = format!("{opened}\n{page}");
    assert_eq!(both.matches("/api/missing").count(), 1, "{both}");
    assert!(
        both.contains("failed requests:\n- 404 /api/missing"),
        "{both}"
    );

    // An unchanged page keeps its refs.
    let again = run.view(json!({"action": "snapshot"})).await;
    let snapshot = |text: &str| text.split_once("\nsnapshot:\n").map(|(_, s)| s.to_owned());
    assert_eq!(snapshot(&page), snapshot(&again));

    // fill and click, by ref.
    let field = reference(&again, "textbox \"New note\"");
    let add = reference(&again, "button \"Add\"");
    run.view(json!({"action": "fill", "ref": field, "text": "from the agent"}))
        .await;
    let page = run.view(json!({"action": "click", "ref": add})).await;
    assert!(page.contains("added from the agent"), "{page}");

    // A thrown error is a line of text.
    let boom = reference(&page, "button \"Break\"");
    let page = run.view(json!({"action": "click", "ref": boom})).await;
    assert!(page.contains("console errors:"), "{page}");
    assert!(page.contains("kaboom"), "{page}");

    // Leaving the preview is refused, by path and by link.
    let err = run
        .call(
            "view_app",
            json!({"action": "goto", "path": "https://example.org/"}),
        )
        .await
        .0
        .unwrap_err()
        .to_string();
    assert!(err.contains("starting with `/`"), "{err}");
    let away = reference(&page, "link \"Away\"");
    let page = run.view(json!({"action": "click", "ref": away})).await;
    assert!(page.contains("tried to leave"), "{page}");
    assert!(
        page.contains("--notes.example.app/ ("),
        "taken back: {page}"
    );

    // A stale ref says to look again.
    let err = run
        .call("view_app", json!({"action": "click", "ref": "@e99"}))
        .await
        .0
        .unwrap_err()
        .to_string();
    assert!(err.contains("take a snapshot"), "{err}");

    // A screenshot is an attached JPEG.
    let (shot, images) = run.call("view_app", json!({"action": "screenshot"})).await;
    assert!(shot?.contains("screenshot: attached"));
    assert_eq!(images, 1);

    run.end();
    env.driver.shutdown();
    Ok(())
}

/// What building an application with the tool ran into: a select, a `<details>`,
/// text styled into capitals, elements rendered again, a long page.
#[tokio::test(flavor = "multi_thread")]
async fn controls_are_named_by_what_they_say_and_refs_outlive_a_snapshot() -> Result<()> {
    let Some(executable) =
        browser("controls_are_named_by_what_they_say_and_refs_outlive_a_snapshot")
    else {
        return Ok(());
    };
    let env = setup("controls", executable).await?;
    let mut run = Run::new(&env, RunCaller::user(env.alice.clone()), config(&[]));
    run.check_as_admin().await?;

    // The rows are fetched after `load`, and `goto` waits for them.
    let page = run.view(json!({"action": "goto", "path": "/"})).await;
    assert!(page.contains("alice note"), "{page}");

    // A select: by option value, by its text, through `fill`, and not silently.
    let kind = reference(&page, "combobox \"Kind");
    let page = run
        .view(json!({"action": "select", "ref": kind, "option": "number"}))
        .await;
    assert!(page.contains("picked number"), "{page}");
    let page = run
        .view(json!({"action": "select", "element": "label=Kind", "option": "some text"}))
        .await;
    assert!(page.contains("picked text"), "{page}");
    let page = run
        .view(json!({"action": "fill", "ref": kind, "text": "number"}))
        .await;
    assert!(page.contains("picked number"), "{page}");
    let refused = async |run: &mut Run<'_>, args: Json| {
        run.call("view_app", args).await.0.unwrap_err().to_string()
    };
    let err = refused(
        &mut run,
        json!({"action": "fill", "ref": kind, "text": "date"}),
    )
    .await;
    assert!(err.contains("it has no option \"date\""), "{err}");

    // A summary has a ref, and opens.
    let more = reference(&page, "\"More\"");
    assert!(!page.contains("Hidden until opened"), "{page}");
    let page = run.view(json!({"action": "click", "ref": more})).await;
    assert!(page.contains("Hidden until opened"), "{page}");

    // Text is waited for whatever case CSS shows it in, and so is an element.
    let waited = run
        .view(json!({"action": "wait_for", "text": "Estimate, before", "timeout": 3}))
        .await;
    assert!(!waited.contains("timed out"), "{waited}");
    let waited = run
        .view(json!({"action": "wait_for", "element": "button \"Row one\"", "timeout": 3}))
        .await;
    assert!(!waited.contains("timed out"), "{waited}");

    // A ref survives other elements changing; one rendered again is said to be
    // old, and its name still finds the new one.
    let row = reference(&page, "button \"Row one\"");
    let add = reference(&page, "button \"Add\"");
    let page = run
        .view(json!({"action": "click", "element": "button \"Render again\""}))
        .await;
    assert_eq!(reference(&page, "button \"Add\""), add);
    assert_ne!(reference(&page, "button \"Row one\""), row);
    let err = refused(&mut run, json!({"action": "click", "ref": row})).await;
    assert!(err.contains("older snapshot"), "{err}");
    run.view(json!({"action": "click", "element": "text=\"Row one\""}))
        .await;

    // Only a part of the page.
    let part = run
        .view(json!({"action": "snapshot", "within": "css=#list"}))
        .await;
    assert!(part.contains("Row one") && !part.contains("Add"), "{part}");
    let whole = run
        .view(json!({"action": "snapshot", "within": "main"}))
        .await;
    assert!(whole.contains("nothing on the page matches"), "{whole}");
    assert!(whole.contains("Row one"), "{whole}");

    run.end();
    env.driver.shutdown();
    Ok(())
}

/// Keys type, chords reach the page and the browser's own editing, a paste is
/// one the browser made, and an element is dragged to another.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_is_worked_by_keys_pastes_and_drags() -> Result<()> {
    let Some(executable) = browser("a_page_is_worked_by_keys_pastes_and_drags") else {
        return Ok(());
    };
    let env = setup("keys", executable).await?;
    let mut run = Run::new(&env, RunCaller::user(env.alice.clone()), config(&[]));
    run.check_as_admin().await?;
    let page = run
        .view(json!({"action": "goto", "path": "/keys.html"}))
        .await;

    // Select all, type over it, a key at a time.
    let amount = reference(&page, "textbox \"Amount");
    run.view(json!({"action": "press", "ref": amount, "key": "Control+a"}))
        .await;
    let page = run.view(json!({"action": "type", "text": "50\n"})).await;
    assert!(page.contains("[saved 50]"), "{page}");
    run.view(json!({"action": "press", "key": "5"})).await;
    let page = run.view(json!({"action": "press", "key": "Enter"})).await;
    assert!(page.contains("[saved 505]"), "{page}");
    // The browser's own undo, and its paste into a field.
    run.view(json!({"action": "press", "ref": amount, "key": "Control+a"}))
        .await;
    run.view(json!({"action": "paste", "text": "12 \"é\""}))
        .await;
    let page = run.view(json!({"action": "press", "key": "Enter"})).await;
    assert!(page.contains("[saved 12 \\\"é\\\"]"), "{page}");
    run.view(json!({"action": "press", "key": "Control+z"}))
        .await;
    let page = run.view(json!({"action": "press", "key": "Enter"})).await;
    assert_eq!(page.matches("[saved 505]").count(), 2, "{page}");

    let page = run
        .view(json!({"action": "type", "element": "label=Rich", "text": "Hé, you!"}))
        .await;
    assert!(page.contains("Hé, you!"), "{page}");

    // A grid: a cell by ref, chords, and a paste where nothing is editable.
    let cell = reference(&page, "gridcell \"B1\"");
    let page = run.view(json!({"action": "click", "ref": cell})).await;
    assert!(page.contains("[cell B1]"), "{page}");
    run.view(json!({"action": "press", "key": "Shift+ArrowDown"}))
        .await;
    let page = run
        .view(json!({"action": "press", "key": "Control+z"}))
        .await;
    assert!(page.contains("[key shift ArrowDown]"), "{page}");
    assert!(page.contains("[key ctrl z]"), "{page}");
    let page = run
        .view(json!({"action": "paste", "text": "1\t2\n3\t4"}))
        .await;
    assert!(page.contains(r#"[paste true \"1\\t2\\n3\\t4\"]"#), "{page}");

    // A `draggable` element, and one dragged by pointer events.
    let (knob, bin) = (
        reference(&page, "button \"Knob\""),
        reference(&page, "button \"Bin\""),
    );
    let page = run
        .view(json!({"action": "drag", "element": "button \"Card\"", "to": "button \"Bin\""}))
        .await;
    assert!(page.contains("[dropped the card]"), "{page}");
    let page = run
        .view(json!({"action": "drag", "ref": knob, "to": bin}))
        .await;
    assert!(page.contains("[knob on bin]"), "{page}");

    let bad = json!({"action": "press", "key": "Hyper+z"});
    let err = run.call("view_app", bad).await.0.unwrap_err().to_string();
    assert!(err.contains("not a key name"), "{err}");

    // A dialog is answered and told of, rather than left to hang the page.
    let page = run
        .view(json!({"action": "click", "element": "button \"Edit\""}))
        .await;
    assert!(page.contains("[sure false]"), "{page}");
    assert!(page.contains("answered Cancel"), "{page}");
    let page = run.view(json!({"action": "goto", "path": "/"})).await;
    assert!(page.contains("button \"Add\""), "{page}");
    assert!(page.contains("beforeunload"), "{page}");

    run.end();
    env.driver.shutdown();
    Ok(())
}

/// A run that has built nothing looks at what is live — in `plan`, where it may
/// only look — and a green check then shows it its own build instead. An
/// admin's run: below admin the build output on disk is not previewed (security
/// review #16; the user run above is refused it).
#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_has_built_nothing_looks_at_the_live_build() -> Result<()> {
    let Some(executable) = browser("a_run_that_has_built_nothing_looks_at_the_live_build") else {
        return Ok(());
    };
    let env = setup("live", executable).await?;
    // What the last build left on disk, told apart from the source by its
    // heading.
    let dist = env._tmp.0.join("web/dist");
    std::fs::create_dir_all(&dist).unwrap();
    std::fs::write(
        dist.join("index.html"),
        INDEX_HTML.replace("<h1>Notes</h1>", "<h1>Live notes</h1>"),
    )
    .unwrap();
    std::fs::write(dist.join("app.js"), APP_JS).unwrap();

    let admin = sc_auth::load_user_by_email(&env.catalog, "admin@example.com")
        .await?
        .expect("the admin");
    let mut run = Run::new(&env, console(admin), config(&[]));
    run.mode = RunMode::Plan;
    let opened = run.view(json!({"action": "goto", "path": "/"})).await;
    assert!(
        opened.contains("no green check yet, so this is the live build of `notes`"),
        "{opened}"
    );
    let page = run
        .view(json!({"action": "wait_for", "text": "loaded", "timeout": 10}))
        .await;
    assert!(page.contains("heading \"Live notes\""), "{page}");
    let (shot, images) = run.call("view_app", json!({"action": "screenshot"})).await;
    assert!(shot?.contains("screenshot: attached"));
    assert_eq!(images, 1);

    // A plan only looks.
    let add = reference(&page, "button \"Add\"");
    let err = run
        .call("view_app", json!({"action": "click", "ref": add}))
        .await
        .0
        .unwrap_err()
        .to_string();
    assert!(err.contains("only looks"), "{err}");

    // A green check re-mounts the preview with the run's own build.
    run.mode = RunMode::Act;
    let report = run.check_as_admin().await?;
    assert!(report.contains("preview: this build of `notes` is mounted"));
    run.view(json!({"action": "goto", "path": "/"})).await;
    let page = run
        .view(json!({"action": "wait_for", "text": "loaded", "timeout": 10}))
        .await;
    assert!(page.contains("heading \"Notes\""), "{page}");
    assert!(!page.contains("live build"), "{page}");

    run.end();
    env.driver.shutdown();
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_triggered_run_needs_its_user_and_its_session_goes_with_the_run() -> Result<()> {
    let Some(executable) =
        browser("a_triggered_run_needs_its_user_and_its_session_goes_with_the_run")
    else {
        return Ok(());
    };
    let env = setup("system", executable).await?;

    // Nobody is chatting and no `view_app_user`: refused by name.
    let mut run = Run::new(&env, RunCaller::system(), config(&[]));
    run.call("check", json!({})).await.0?;
    let err = run
        .call("view_app", json!({"action": "snapshot"}))
        .await
        .0
        .unwrap_err()
        .to_string();
    assert!(err.contains("`view_app_user`"), "{err}");
    run.end();

    // With one, the run looks as that user: Bob's note, not Alice's.
    let mut run = Run::new(
        &env,
        RunCaller::system(),
        config(&[("view_app_user", json!(BOB))]),
    );
    run.call("check", json!({})).await.0?;
    run.view(json!({"action": "goto", "path": "/"})).await;
    let page = run
        .view(json!({"action": "wait_for", "text": "loaded", "timeout": 10}))
        .await;
    assert!(page.contains("bob note"), "{page}");
    assert!(!page.contains("alice note"), "{page}");

    let sessions = || async {
        let client = env.db.client().await.unwrap();
        let row = client
            .query_one(
                &format!(
                    "SELECT count(*) FROM {} WHERE user_id::text = $1",
                    sc_auth::SESSIONS_TABLE
                ),
                &[&env.bob.id().to_string()],
            )
            .await
            .unwrap();
        row.get::<_, i64>(0)
    };
    assert_eq!(sessions().await, 1, "one session for the run");
    assert_eq!(env.driver.open_contexts(), 1);

    run.end();
    let mut left = -1;
    for _ in 0..50 {
        left = sessions().await;
        if left == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(left, 0, "the session row is gone after the run");
    assert_eq!(env.driver.open_contexts(), 0);
    assert_eq!(env.apps.preview_count(), 0);
    env.driver.shutdown();
    Ok(())
}

/// A planner's feature that lists pages gets them looked at, after its
/// independent check, on the preview that check mounted **for the planner run**
/// — which outlives the feature's session — as the person chatting. A feature
/// without pages gets none, nothing is mounted live, and the preview goes with
/// the planner run (TODO 9.3a).
#[tokio::test(flavor = "multi_thread")]
async fn a_planned_features_pages_are_looked_at_on_the_planners_preview() -> Result<()> {
    use sc_agent::testing::{FakeModels, FakeProvider, Reply};
    use sc_agent::{Agent, EnabledTrait, ModelRef, ModelRole, ProviderConnector, Runner};

    let Some(executable) =
        browser("a_planned_features_pages_are_looked_at_on_the_planners_preview")
    else {
        return Ok(());
    };
    let env = setup("planned", executable).await?;
    sc_llm::bootstrap_llm_providers(&env.catalog).await?;
    sc_llm::save_llm_provider(
        &env.catalog,
        &sc_llm::LlmProviderDef::new("main", sc_llm::ANTHROPIC_BACKEND)
            .with(sc_llm::CFG_API_KEY, "sk-ant-not-a-real-key"),
    )
    .await?;
    let provider = sc_llm::require_llm_provider(&env.catalog, "main").await?;
    sc_llm::save_llm_model(
        &env.catalog,
        &sc_llm::LlmModelDef::new(provider.id, "claude-sonnet-4-5").default_model(),
    )
    .await?;
    let agent = Agent::new("builder", "main")
        .with_trait(EnabledTrait::new("coding").configuration(config(&[
            ("workflow", json!("planned")),
            ("may_edit", json!(true)),
        ])))
        .role(ModelRole::Strong, ModelRef::new("main", None))
        .min_role(Role::of(80));
    sc_agent::save_agent(&env.catalog, &env.agents.registry(), &agent).await?;
    // What `feldspar serve` installs at startup, so every run reaches them.
    env.agents
        .registry()
        .view_services()
        .set_previews(env.apps.clone());

    let executor = Arc::new(FakeProvider::new([
        Reply::says("The notes page already shows the notes."),
        Reply::says("Nothing to change."),
    ]));
    let strong = Arc::new(FakeProvider::new([
        Reply::calls(
            "save_plan_apps_web",
            json!({"features": [
                {"id": "notes", "title": "Show the notes", "pages": ["/"]},
                {"id": "inner", "title": "Tidy the internals"},
            ]}),
        ),
        Reply::calls("implement_feature_apps_web", json!({"id": "notes"})),
        Reply::calls("implement_feature_apps_web", json!({"id": "inner"})),
        Reply::says("Both done."),
    ]));
    let models: Arc<dyn ProviderConnector> = Arc::new(
        FakeModels::new()
            .role(ModelRole::Executor, executor.clone())
            .role(ModelRole::Strong, strong.clone()),
    );
    // The admin chats with it: each feature's session builds the application
    // to look at it, and a build runs the project's code on the server, which
    // only an admin's run may do.
    let admin = sc_auth::load_user_by_email(&env.catalog, "admin@example.com")
        .await?
        .expect("the admin");
    let registry = env.agents.registry();
    let runner = Runner::new(
        &env.catalog,
        &registry,
        &agent,
        sc_llm::ConnectedModel::unconfigured(executor.clone()),
        console(admin),
    )
    .with_connector(&models);
    let (_, conclusion) = runner.start("show the notes").await?;
    assert_eq!(conclusion.answer(), Some("Both done."));

    let review = |n: usize| {
        strong.requests()[n]
            .messages
            .iter()
            .rev()
            .find_map(|m| match m {
                sc_llm::LlmMessage::ToolResult { content, .. } => Some(content.clone()),
                _ => None,
            })
            .unwrap_or_default()
    };
    let notes = review(2);
    assert!(notes.starts_with("feature `notes`: done"), "{notes}");
    assert!(
        notes.contains("preview: this build of `notes` is mounted"),
        "{notes}"
    );
    assert!(
        notes.contains("\npages:\nview_app goto /\nurl: https://"),
        "{notes}"
    );
    assert!(notes.contains("heading \"Notes\" [level=1]"), "{notes}");
    let inner = review(3);
    assert!(inner.starts_with("feature `inner`: done"), "{inner}");
    assert!(!inner.contains("pages:"), "{inner}");

    // Nothing was published, and the planner's preview went with its run.
    assert!(env.apps.get("notes").is_none());
    assert_eq!(env.apps.preview_count(), 0);
    env.driver.shutdown();
    Ok(())
}

/// `signed_out` looks as an anonymous visitor: no session reaches the
/// application, though the preview is still the run's. A call without it signs
/// the same page back in, and a triggered run with no `view_app_user` may look
/// signed out.
#[tokio::test(flavor = "multi_thread")]
async fn signed_out_looks_as_a_visitor_and_signs_back_in() -> Result<()> {
    let Some(executable) = browser("signed_out_looks_as_a_visitor_and_signs_back_in") else {
        return Ok(());
    };
    let env = setup("signed_out", executable).await?;

    let mut run = Run::new(&env, RunCaller::user(env.alice.clone()), config(&[]));
    run.check_as_admin().await?;
    run.view(json!({"action": "goto", "path": "/"})).await;
    let page = run
        .view(json!({"action": "wait_for", "text": "loaded", "timeout": 10}))
        .await;
    assert!(page.contains("alice note"), "{page}");

    run.view(json!({"action": "goto", "path": "/", "signed_out": true}))
        .await;
    // The page loads, and the API shows a visitor none of Alice's notes.
    let page = run
        .view(json!({"action": "wait_for", "text": "loaded", "timeout": 10, "signed_out": true}))
        .await;
    assert!(page.contains("view_app wait_for (signed out)"), "{page}");
    assert!(
        page.contains("heading \"Notes\""),
        "the preview is reached: {page}"
    );
    assert!(!page.contains("alice note"), "{page}");
    let (shot, images) = run
        .call(
            "view_app",
            json!({"action": "screenshot", "signed_out": true}),
        )
        .await;
    assert!(shot?.contains("screenshot: attached"));
    assert_eq!(images, 1);

    // Without it, the same page is loaded again as Alice.
    run.view(json!({"action": "snapshot"})).await;
    let page = run
        .view(json!({"action": "wait_for", "text": "loaded", "timeout": 10}))
        .await;
    assert!(page.contains("alice note"), "{page}");

    // A call for somebody else signs the same page in as them, and back again:
    // what the terminal's `user` asks for.
    for (user, theirs, not) in [
        (BOB, "bob note", "alice note"),
        (ALICE, "alice note", "bob note"),
    ] {
        let user = sc_auth::load_user_by_email(&env.catalog, user).await?;
        run.caller = RunCaller::user(user.expect("the user"));
        run.view(json!({"action": "snapshot"})).await;
        let page = run
            .view(json!({"action": "wait_for", "text": "loaded", "timeout": 10}))
            .await;
        assert!(page.contains(theirs) && !page.contains(not), "{page}");
    }
    run.end();

    // Nobody chatting and no `view_app_user`: signed out still looks.
    let mut run = Run::new(&env, RunCaller::system(), config(&[]));
    run.call("check", json!({})).await.0?;
    let page = run
        .view(json!({"action": "goto", "path": "/", "signed_out": true}))
        .await;
    assert!(page.contains("heading \"Notes\""), "{page}");
    run.end();

    env.driver.shutdown();
    Ok(())
}

/// The coding agent's verification (TODO-checklists C2.6): a green `check`
/// mounts the preview and runs the application's checklists against it, and
/// the report names each, a failing step marked new or pre-existing.
#[tokio::test(flavor = "multi_thread")]
async fn check_runs_the_applications_checklists_against_its_preview() -> Result<()> {
    let Some(executable) = browser("check_runs_the_applications_checklists_against_its_preview")
    else {
        return Ok(());
    };
    let env = setup("checklists", executable).await?;
    sc_check::bootstrap_checklists(&env.catalog).await?;
    let app = sc_app::load_application_by_subdomain(&env.catalog, "notes")
        .await?
        .expect("the notes application");
    let admin = sc_auth::load_user_by_email(&env.catalog, "admin@example.com")
        .await?
        .expect("the admin");
    let registry = sc_check::StepRegistry::builtin();
    let editor = sc_check::Editor::Human(admin.id());
    let checklist = |name: &str, steps: Vec<sc_check::StepDraft>| {
        let mut input = sc_check::ChecklistInput::new(name);
        input.application = Some(app.id.0);
        input.run_as = Some(env.alice.id());
        // The page asks for /api/missing on purpose: not a clean page.
        input.attributes = json!({"implicit_clean": false, "timeout": 5})
            .as_object()
            .cloned()
            .unwrap_or_default();
        sc_check::edit::create_checklist(&env.catalog, &registry, &editor, input, steps)
    };
    let notes = checklist(
        "Alice sees her notes",
        vec![
            sc_check::StepDraft::new("browser.open").param("path", "/"),
            sc_check::StepDraft::new("browser.expect_text").param("text", "alice note"),
            sc_check::StepDraft::new("browser.expect_no_text").param("text", "bob note"),
        ],
    )
    .await?;
    let stale = checklist(
        "An old promise",
        vec![
            sc_check::StepDraft::new("browser.open").param("path", "/"),
            // Not a browser step, so its failure takes no screenshot into the
            // data directory, which this test does not own.
            sc_check::StepDraft::new("data.expect_rows")
                .param("table", "notes")
                .param("count", 5)
                .label("Five notes"),
        ],
    )
    .await?;

    let mut run = Run::new(&env, RunCaller::user(env.alice.clone()), config(&[]));
    let report = run.check_as_admin().await?;
    assert!(
        report.contains("checklists of `notes` against this run's preview"),
        "{report}"
    );
    assert!(
        report.contains("checklist:Alice sees her notes: passed against the preview"),
        "{report}"
    );
    // Failing before the run changed anything: pre-existing, so `check` is
    // still green, and the report says which step and why.
    assert!(
        report.contains("checklist:An old promise: failed against the preview"),
        "{report}"
    );
    assert!(
        report.contains("- step 2: Five notes (data.expect_rows) fail: "),
        "{report}"
    );
    assert!(report.contains("(pre-existing)"), "{report}");
    assert!(report.starts_with("check: green"), "{report}");

    // Both runs are recorded, against the preview, triggered by the agent.
    let preview = AppPreviewer::preview(env.apps.as_ref(), run.id, "notes").expect("a preview");
    for id in [notes.id, stale.id] {
        let last = sc_check::store::last_run(&env.catalog, id)
            .await?
            .expect("a run");
        assert_eq!(last.target, preview.label);
        assert_eq!(last.trigger, format!("agent:{}", run.id));
    }
    run.end();
    env.driver.shutdown();
    Ok(())
}

/// An administrator's chat at the console, with the session's proof
/// (TODO-type-hardening H3.3): what the console's chat socket makes.
fn console(admin: sc_auth::User) -> RunCaller {
    let proof =
        sc_catalog::ConsoleAdmin::at_console(Some(admin.fields_json()), "test: an admin session");
    RunCaller::console(admin, proof)
}

/// One call on the driver itself, as `alice`, with a time limit of the test's.
async fn drive(
    env: &Env,
    context: uuid::Uuid,
    action: sc_agent::BrowserAction,
    seconds: u64,
) -> Result<sc_agent::BrowserReport> {
    let target = sc_agent::BrowserTarget::live("notes");
    env.driver
        .act(sc_agent::BrowserRequest {
            context,
            target: &target,
            user: Some(&env.alice),
            action,
            within: None,
            timeout: Duration::from_secs(seconds),
        })
        .await
}

fn goto(path: &str) -> sc_agent::BrowserAction {
    sc_agent::BrowserAction::Goto {
        path: path.to_owned(),
    }
}

/// A page's image never arrives, so its `load` never comes. The call says which
/// request it waited for, and the page opened next is not held up by it — nor is
/// another run's.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_that_never_finishes_loading_does_not_block_the_next() -> Result<()> {
    let Some(executable) = browser("a_page_that_never_finishes_loading_does_not_block_the_next")
    else {
        return Ok(());
    };
    let env = setup("stuck", executable).await?;
    // Beside the build's own files before it is mounted: mounting reads the
    // output into memory, and a file written later is never served.
    let dist = env._tmp.0.join("web/dist");
    std::fs::create_dir_all(&dist).unwrap();
    for (name, text) in [
        ("quick.html", "<h1>Quick</h1>"),
        ("stuck.html", "<h1>Stuck</h1><img src=\"/api/notes\">"),
        (
            "held.html",
            "<script src=\"/api/notes\"></script><h1>Held</h1>",
        ),
    ] {
        std::fs::write(dist.join(name), text).unwrap();
    }
    // Served live, which is what a call with no preview looks at.
    sc_server::build_and_mount(&env.apps, notes_app()).await?;

    let (run, other) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    drive(&env, run, goto("/quick.html"), 60).await?;

    // Every read of `notes` waits for this lock.
    let mut client = env.db.client().await?;
    let lock = client
        .transaction()
        .await
        .map_err(|e| sc_error::Error::database(e.to_string()))?;
    lock.batch_execute("LOCK TABLE notes IN ACCESS EXCLUSIVE MODE")
        .await
        .map_err(|e| sc_error::Error::database(e.to_string()))?;

    for path in ["/stuck.html", "/held.html"] {
        let began = std::time::Instant::now();
        let said = match drive(&env, run, goto(path), 6).await {
            Ok(report) => format!("{:?} {:?}", report.note, report.in_flight),
            Err(e) => e.to_string(),
        };
        eprintln!("{path}: {said} ({:?})", began.elapsed());
        assert!(said.contains("GET /api/notes"), "{path}: {said}");

        let began = std::time::Instant::now();
        let quick = drive(&env, run, goto("/quick.html"), 25).await?;
        assert!(quick.snapshot.unwrap().contains("Quick"));
        assert_eq!(quick.status, Some(200));
        assert_eq!(quick.note, None);
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "after {path} the next page took {:?}",
            began.elapsed()
        );
    }

    // While one run waits on its page, another opens its own.
    let (stuck, quick) = tokio::join!(drive(&env, run, goto("/stuck.html"), 8), async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let began = std::time::Instant::now();
        let report = drive(&env, other, goto("/quick.html"), 8).await;
        (report, began.elapsed())
    });
    drop(stuck);
    assert!(quick.0?.snapshot.unwrap().contains("Quick"));
    assert!(quick.1 < Duration::from_secs(6), "{:?}", quick.1);

    // A third has no context to have, and is told so.
    let busy = drive(&env, uuid::Uuid::new_v4(), goto("/quick.html"), 2)
        .await
        .unwrap_err()
        .to_string();
    assert!(busy.contains("in use by other runs"), "{busy}");

    drop(lock);
    for context in [run, other] {
        BrowserDriver::close(env.driver.as_ref(), context);
    }
    env.driver.shutdown();
    Ok(())
}

/// A checklist's browser steps and `view_app` at the same time, each in its own
/// context: neither changes what the other sees, and both finish.
#[tokio::test(flavor = "multi_thread")]
async fn a_checklist_and_view_app_use_the_browser_together() -> Result<()> {
    let Some(executable) = browser("a_checklist_and_view_app_use_the_browser_together") else {
        return Ok(());
    };
    let env = setup("together", executable).await?;
    sc_check::bootstrap_checklists(&env.catalog).await?;
    sc_server::build_and_mount(&env.apps, notes_app()).await?;
    let app = sc_app::load_application_by_subdomain(&env.catalog, "notes")
        .await?
        .expect("the notes application");
    let registry = sc_check::StepRegistry::builtin();
    let mut input = sc_check::ChecklistInput::new("Bob sees his notes");
    input.application = Some(app.id.0);
    input.run_as = Some(env.bob.id());
    input.attributes = json!({"implicit_clean": false, "timeout": 10})
        .as_object()
        .cloned()
        .unwrap_or_default();
    let mut steps = Vec::new();
    for _ in 0..4 {
        steps.push(sc_check::StepDraft::new("browser.open").param("path", "/"));
        steps.push(sc_check::StepDraft::new("browser.expect_text").param("text", "bob note"));
        steps.push(sc_check::StepDraft::new("browser.expect_no_text").param("text", "alice note"));
    }
    let admin = sc_auth::load_user_by_email(&env.catalog, "admin@example.com")
        .await?
        .expect("the admin");
    let checklist = sc_check::edit::create_checklist(
        &env.catalog,
        &registry,
        &sc_check::Editor::Human(admin.id()),
        input,
        steps,
    )
    .await?;
    let check =
        sc_check::CheckEnv::new(&env.catalog, &registry).with_browser(Some(env.driver.as_ref()));

    let terminal = uuid::Uuid::new_v4();
    let looks = async {
        let mut slowest = Duration::ZERO;
        for _ in 0..6 {
            let began = std::time::Instant::now();
            let seen = drive(&env, terminal, goto("/"), 30).await?;
            slowest = slowest.max(began.elapsed());
            let snapshot = seen.snapshot.unwrap_or_default();
            assert!(snapshot.contains("alice note"), "{snapshot}");
            assert!(!snapshot.contains("bob note"), "{snapshot}");
        }
        Ok::<_, sc_error::Error>(slowest)
    };
    let (run, slowest) = tokio::join!(sc_check::run_checklist(&check, &checklist, "manual"), looks);
    let run = run?;
    assert_eq!(run.status, sc_check::RunStatus::Passed, "{run:?}");
    let slowest = slowest?;
    assert!(slowest < Duration::from_secs(15), "{slowest:?}");

    BrowserDriver::close(env.driver.as_ref(), terminal);
    env.driver.shutdown();
    Ok(())
}
