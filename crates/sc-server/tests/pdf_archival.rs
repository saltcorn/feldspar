//! Archival PDFs over the server's real browser (TODO-pdf PD4.1, PD4.2), and
//! sealed ones (PD4.4).
//!
//! `archival: true` makes PDF/A-2a and PDF/UA-1. These tests render what an
//! application keeps for years: minutes, a register table, nested lists with
//! links, images, and right-to-left text.
//!
//! - The structural checks run wherever there is a headless Chromium.
//! - The checks against **veraPDF** run where it is installed: `verapdf` on
//!   the `PATH`, or the path in `SC_VERAPDF`. Elsewhere they say they were
//!   skipped, and pass.
//!
//! `SC_PDF_KEEP=<dir>` keeps the files made, to open by hand.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixture: runs openssl and verapdf, which know nothing of this code, to check its files"
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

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
    let dir = std::env::temp_dir().join(format!("sc-pdf-archival-{name}-{}", std::process::id()));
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
    // A key of its own, so no test writes one into the data directory.
    catalog.set_secret_key(sc_catalog::SecretKey::generate().unwrap());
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
        ActionContext::new(&env.catalog, &event, &cfg, "pdf_archival").with_evaluator(&engine);
    action
        .run(&mut ctx)
        .await
        .map_err(|e| sc_error::format_chain(&e))
}

/// The documents PD4.2 names, each a JavaScript expression of an Html value.
const SAMPLES: &str = r##"
const red = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";
const samples = {
  minutes: html`
    <h1>Minutes of the board meeting, 12 March 2026</h1>
    <p>Present: Ada Lovelace (chair), Grace Hopper, Alan Turing.</p>
    <h2>1. Apologies</h2>
    <p>Apologies were received from <a href="https://example.org/people/kj">Katherine Johnson</a>.</p>
    <h2>2. Accounts</h2>
    <p>The board <strong>approved</strong> the accounts for the year ended 31 December 2025.</p>
    <h3>2.1 Reserves</h3>
    <p>The reserves policy was noted. See <a href="https://example.org/reserves">the policy</a>.</p>`,
  register: html`
    <h1>Register of interests</h1>
    <table>
      <caption>Interests declared, 2026</caption>
      <thead><tr><th scope="col">Trustee</th><th scope="col">Interest</th><th scope="col">Declared</th></tr></thead>
      <tbody>
        <tr><td>Ada Lovelace</td><td>Director, Analytical Engines Ltd</td><td>2 Jan 2026</td></tr>
        <tr><td>Grace Hopper</td><td>None</td><td>3 Jan 2026</td></tr>
        <tr><td>Alan Turing</td><td>Trustee, Bletchley Trust</td><td>9 Feb 2026</td></tr>
      </tbody>
    </table>`,
  lists: html`
    <h1>Actions</h1>
    <ul>
      <li>Finance
        <ol>
          <li><a href="https://example.org/a/1">Close the old account</a></li>
          <li>Move the reserves</li>
        </ol>
      </li>
      <li><a href="https://example.org/a/2">Renew the insurance</a></li>
      <li>Governance
        <ul><li>Review the policy</li><li><a href="https://example.org/a/3">Book the AGM</a></li></ul>
      </li>
    </ul>`,
  images: html`
    <h1>Site visit</h1>
    <p>The photograph below shows the roof.</p>
    <figure><img src="${red}" alt="The roof, from the north" width="200" height="120">
      <figcaption>The roof in March</figcaption></figure>
    <p><img src="${red}" alt="" width="20" height="20"> A decorative mark.</p>`,
  rtl: html`
    <h1>Notice to members</h1>
    <p>The notice is also given in Arabic and Hebrew.</p>
    <h2 lang="ar" dir="rtl">إشعار إلى الأعضاء</h2>
    <p lang="ar" dir="rtl">يعقد الاجتماع السنوي العام في الثاني عشر من مارس.</p>
    <h2 lang="he" dir="rtl">הודעה לחברים</h2>
    <p lang="he" dir="rtl">האסיפה הכללית השנתית תתקיים ב־12 במרץ.</p>`,
};
"##;

/// The veraPDF command, where it is installed.
fn verapdf() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("SC_VERAPDF") {
        return Some(PathBuf::from(path));
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join("verapdf"))
            .find(|p| p.is_file())
    })
}

/// The rules `file` fails under veraPDF's `flavour`, one line each.
fn verapdf_failures(verapdf: &Path, flavour: &str, file: &Path) -> Vec<String> {
    let out = std::process::Command::new(verapdf)
        .args(["--flavour", flavour, "--format", "text", "-v"])
        .arg(file)
        .output()
        .expect("verapdf runs");
    let text = String::from_utf8_lossy(&out.stdout);
    let passed = text.lines().any(|l| l.starts_with("PASS "));
    if passed {
        return Vec::new();
    }
    let failed: Vec<String> = text
        .lines()
        .filter(|l| l.contains("FAILED") || l.trim_start().starts_with("FAIL"))
        .map(str::to_owned)
        .collect();
    if failed.is_empty() {
        vec![format!(
            "veraPDF said neither PASS nor FAIL: {text}{}",
            String::from_utf8_lossy(&out.stderr)
        )]
    } else {
        failed
    }
}

fn keep(file: &Path) {
    if let Some(dir) = std::env::var_os("SC_PDF_KEEP") {
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(file, dir.join(file.file_name().unwrap())).unwrap();
    }
}

#[tokio::test]
async fn archival_documents_pass_verapdf() {
    let Ok(executable) = detect_browser(None) else {
        eprintln!("skipping archival_documents_pass_verapdf: no headless Chromium");
        return;
    };
    let env = setup(executable, "samples").await;
    let code = format!(
        r#"{SAMPLES}
        const out = {{}};
        for (const [name, body] of Object.entries(samples)) {{
          const made = await pdf.render(body, {{
            to: fs("records").open(name + ".pdf"), title: "Sample: " + name, lang: "en-GB",
            archival: true,
          }});
          out[name] = made.pages;
        }}
        // A pack of rendered parts, with contents and page numbers stamped.
        const pack = await pdf.build({{
          parts: [
            {{ html: html`<h1>Board pack</h1><p>12 March 2026</p>`, title: "Cover", stamp: false }},
            {{ contents: true, title: "Contents" }},
            {{ html: samples.minutes, title: "Minutes" }},
            {{ html: samples.register, title: "Register" }},
            {{ html: samples.lists, title: "Actions" }},
          ],
          stamp: html`<div style="position:absolute;bottom:1cm;right:1cm">Page <span data-page></span> of <span data-pages></span></div>`,
          to: fs("records").open("pack.pdf"), title: "Board pack", lang: "en-GB", archival: true,
        }});
        out.pack = pack.pages;
        return out;"#
    );
    let out = run(&env, &code).await.unwrap();
    let names = ["minutes", "register", "lists", "images", "rtl", "pack"];
    for name in names {
        assert!(out[name].as_u64().unwrap() >= 1, "{out}");
        keep(&env.dir.join(format!("{name}.pdf")));
    }
    let Some(verapdf) = verapdf() else {
        eprintln!(
            "skipping the veraPDF half of archival_documents_pass_verapdf: veraPDF is not \
             installed (put `verapdf` on the PATH, or its path in SC_VERAPDF)"
        );
        return;
    };
    let mut failures = Vec::new();
    for name in names {
        let file = env.dir.join(format!("{name}.pdf"));
        for flavour in ["2a", "ua1"] {
            for line in verapdf_failures(&verapdf, flavour, &file) {
                failures.push(format!("{name} ({flavour}): {line}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// What `archival` cannot vouch for is refused, by name: an image with no
/// `alt`, a document with no language, and a pack holding a file.
#[tokio::test]
async fn what_archival_cannot_vouch_for_is_refused() {
    let Ok(executable) = detect_browser(None) else {
        eprintln!("skipping what_archival_cannot_vouch_for_is_refused: no headless Chromium");
        return;
    };
    let env = setup(executable, "refused").await;
    let red = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";
    let err = run(
        &env,
        &format!(
            r#"await pdf.render(html`<h1>Visit</h1><p><img src="{red}" width="20" height="20"> No alt.</p>`, {{
                 to: fs("records").open("no-alt.pdf"), title: "Visit", lang: "en-GB", archival: true }});"#
        ),
    )
    .await
    .unwrap_err();
    assert!(err.contains("1 image has none"), "{err}");
    assert!(!env.dir.join("no-alt.pdf").exists());

    let err = run(
        &env,
        r#"await pdf.render(html`<h1>Visit</h1>`, {
             to: fs("records").open("no-lang.pdf"), title: "Visit", archival: true });"#,
    )
    .await
    .unwrap_err();
    assert!(err.contains("needs a `lang`"), "{err}");

    let err = run(
        &env,
        r#"const paper = fs("records").open("paper.pdf");
           await pdf.render(html`<h1>Paper</h1>`, { to: paper, title: "Paper", lang: "en-GB" });
           await pdf.build({ parts: [{ html: html`<h1>Cover</h1>` }, { file: paper, title: "Paper" }],
             to: fs("records").open("pack.pdf"), title: "Pack", lang: "en-GB", archival: true });"#,
    )
    .await
    .unwrap_err();
    assert!(err.contains("part 2, \"Paper\""), "{err}");
    assert!(
        err.contains("`archival` vouches only for what the server renders"),
        "{err}"
    );

    let err = run(
        &env,
        r#"await pdf.render(html`<h1>x</h1>`, { to: fs("records").open("x.pdf"), archival: "yes" });"#,
    )
    .await
    .unwrap_err();
    assert!(err.contains("`archival` is true or false"), "{err}");
}

/// Whether OpenSSL says the file's last seal is a valid CMS signature by the
/// certificate `pem` over what its byte range covers.
fn openssl_verifies(dir: &Path, bytes: &[u8], pem: &str) -> bool {
    let key = b"/ByteRange[";
    let at = bytes.windows(key.len()).rposition(|w| w == key).unwrap() + key.len();
    let end = bytes[at..].iter().position(|b| *b == b']').unwrap() + at;
    let n: Vec<usize> = std::str::from_utf8(&bytes[at..end])
        .unwrap()
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    let hex = std::str::from_utf8(&bytes[n[1] + 1..n[2] - 1]).unwrap();
    let mut der: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    // The room is zero-padded past the DER.
    let len = match der[1] {
        l if l < 0x80 => 2 + l as usize,
        l => {
            let k = (l & 0x7f) as usize;
            2 + k
                + der[2..2 + k]
                    .iter()
                    .fold(0usize, |acc, b| (acc << 8) | *b as usize)
        }
    };
    der.truncate(len);
    let mut signed = bytes[..n[1]].to_vec();
    signed.extend_from_slice(&bytes[n[2]..n[2] + n[3]]);
    std::fs::write(dir.join("signed.bin"), signed).unwrap();
    std::fs::write(dir.join("sig.der"), der).unwrap();
    std::fs::write(dir.join("cert.pem"), pem).unwrap();
    let out = std::process::Command::new("openssl")
        .args([
            "cms",
            "-verify",
            "-binary",
            "-inform",
            "DER",
            "-purpose",
            "any",
            "-partial_chain",
        ])
        .arg("-in")
        .arg(dir.join("sig.der"))
        .arg("-content")
        .arg(dir.join("signed.bin"))
        .arg("-CAfile")
        .arg(dir.join("cert.pem"))
        .args(["-out", "/dev/null"])
        .output();
    match out {
        Ok(out) if out.status.success() => true,
        Ok(out) => {
            eprintln!("{}", String::from_utf8_lossy(&out.stderr));
            false
        }
        Err(_) => {
            eprintln!("openssl is not installed: its half of the check is skipped");
            true
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `seal: true` (PD4.4): the stored file carries a seal by the instance's
/// key that OpenSSL verifies; `sha256` is the stored file's and
/// `content_sha256` the same document's before sealing, which a render
/// without the seal answers; a changed byte breaks it; and sealed archival
/// files are still PDF/A-2a and PDF/UA-1.
#[tokio::test]
async fn a_sealed_document_verifies_and_stays_archival() {
    let Ok(executable) = detect_browser(None) else {
        eprintln!("skipping a_sealed_document_verifies_and_stays_archival: no headless Chromium");
        return;
    };
    let env = setup(executable, "sealed").await;
    let code = format!(
        r#"{SAMPLES}
        const date = new Date("2026-03-12T18:00:00Z");
        const options = (name, seal) => ({{
          to: fs("records").open(name + ".pdf"), title: "Minutes", lang: "en-GB",
          archival: true, date, seal,
        }});
        const plain = await pdf.render(samples.minutes, options("plain", false));
        const sealed = await pdf.render(samples.minutes, options("sealed", true));
        const pack = await pdf.build({{
          parts: [
            {{ html: samples.minutes, title: "Minutes" }},
            {{ html: html`<h1>Signatures</h1><p>Approved by the chair.</p>`, title: "Signatures" }},
          ],
          stamp: html`<div style="position:absolute;bottom:1cm;right:1cm">Page <span data-page></span></div>`,
          to: fs("records").open("sealed-pack.pdf"), title: "Signed minutes", lang: "en-GB",
          archival: true, date, seal: true,
        }});
        return {{ plain, sealed, pack }};"#
    );
    let out = run(&env, &code).await.unwrap();
    assert!(out["plain"].get("content_sha256").is_none(), "{out}");

    let keys = sc_api::pdf_seal_keys::list_seal_keys(&env.catalog)
        .await
        .unwrap();
    assert_eq!(keys.len(), 1, "made at first use, and used again");
    let pem = keys[0].pem.clone();
    let scratch = env.dir.join("openssl");
    std::fs::create_dir_all(&scratch).unwrap();

    for (name, answer) in [("sealed", &out["sealed"]), ("sealed-pack", &out["pack"])] {
        let file = env.dir.join(format!("{name}.pdf"));
        keep(&file);
        let bytes = std::fs::read(&file).unwrap();
        assert_eq!(answer["sha256"], sha256_hex(&bytes), "{name}: {answer}");
        assert_ne!(answer["sha256"], answer["content_sha256"], "{name}");
        let seals = sc_pdf::seals(&bytes);
        assert_eq!(seals.len(), 1, "{name}");
        assert!(
            seals[0].intact && !seals[0].changed_since,
            "{name}: {:?}",
            seals[0]
        );
        assert_eq!(seals[0].certificate.as_ref().unwrap().sha256, keys[0].id);
        assert!(openssl_verifies(&scratch, &bytes, &pem), "{name}");

        // One byte changed inside what the seal covers: it no longer verifies.
        let mut changed = bytes.clone();
        let at = changed.len() / 3;
        changed[at] ^= 0x20;
        assert!(
            !sc_pdf::seals(&changed).first().is_some_and(|s| s.intact),
            "{name}"
        );
    }
    // What was sealed is the document a render without the seal makes.
    assert_eq!(
        out["sealed"]["content_sha256"], out["plain"]["sha256"],
        "{out}"
    );
    let plain = std::fs::read(env.dir.join("plain.pdf")).unwrap();
    let sealed = std::fs::read(env.dir.join("sealed.pdf")).unwrap();
    assert!(
        sealed.starts_with(&plain),
        "the seal is an incremental update"
    );

    let err = run(
        &env,
        r#"await pdf.render(html`<h1>x</h1>`, { to: fs("records").open("x.pdf"), seal: "yes" });"#,
    )
    .await
    .unwrap_err();
    assert!(err.contains("`seal` is true or false"), "{err}");

    let Some(verapdf) = verapdf() else {
        eprintln!("skipping the veraPDF half: veraPDF is not installed");
        return;
    };
    let mut failures = Vec::new();
    for name in ["sealed", "sealed-pack"] {
        let file = env.dir.join(format!("{name}.pdf"));
        for flavour in ["2a", "ua1"] {
            for line in verapdf_failures(&verapdf, flavour, &file) {
                failures.push(format!("{name} ({flavour}): {line}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Tutorial part 1 (docs/tutorial-pdf.md steps 3 and 5, TODO-pdf PD4.6): the
/// chair's approval with the tutorial's options, `archival` and `seal`
/// included, then step 5's check with `pdf.inspect`. The file passes
/// veraPDF, footer page numbers and all.
#[tokio::test]
async fn the_tutorials_minutes_are_approved_archived_and_sealed() {
    let Ok(executable) = detect_browser(None) else {
        eprintln!(
            "skipping the_tutorials_minutes_are_approved_archived_and_sealed: no headless Chromium"
        );
        return;
    };
    let env = setup(executable, "tutorial").await;
    let code = r#"
        const meeting = { id: 1, title: "Trustees, December", held_on: "2026-12-10" };
        const user = { email: "chair@example.org" };
        const body = html`<h2>Present</h2><ul><li>The chair</li><li>The treasurer</li></ul>
          <h2>Accounts</h2><p>The accounts for the year were approved.</p>`;
        const hex = (buf) => [...new Uint8Array(buf)].map((b) => b.toString(16).padStart(2, "0")).join("");
        const version = hex(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(String(body))));
        const approvedAt = new Date("2026-12-31T10:00:00Z");
        const made = await pdf.render(
          html`<h1>${meeting.title}</h1>
            <p class="held">Held on ${meeting.held_on}</p>
            ${body}
            <section class="signature">
              <h2>Approval</h2>
              <p>These minutes were approved as a true record by ${user.email}
                 on ${approvedAt.toISOString()}.</p>
              <p>By approving them the chair confirmed that they had read them in full, and agreed that
                 this file is the board's record of the meeting.</p>
              <p>Version: <code>${version}</code></p>
            </section>`,
          {
            to: fs("records").open(`minutes/${meeting.id}.pdf`),
            title: `Minutes, ${meeting.title}`,
            lang: "en-GB",
            minRole: 40,
            filename: `Minutes ${meeting.held_on}.pdf`,
            date: approvedAt,
            archival: true,
            seal: true,
            css: `
              body { font-family: "Liberation Serif", "Noto Serif", serif; font-size: 11pt; }
              .signature { break-before: page; }
              @page { @bottom-center { content: "Page " counter(page) " of " counter(pages); } }
            `,
          },
        );
        const now = await fs("records").open("minutes/1.pdf").sha256();
        const seen = await pdf.inspect(fs("records").open("minutes/1.pdf"));
        return {
          pages: made.pages, unchanged: now === made.sha256, content: made.content_sha256,
          sealed: seen.sealed?.intact === true, untouched: seen.sealed?.changed_since === false,
          by: seen.sealed?.by,
        };"#;
    let out = run(&env, code).await.unwrap();
    assert_eq!(out["pages"], json!(2), "{out}");
    assert_eq!(out["unchanged"], json!(true), "{out}");
    assert!(out["content"].is_string(), "{out}");
    assert_eq!(out["sealed"], json!(true), "{out}");
    assert_eq!(out["untouched"], json!(true), "{out}");
    assert_eq!(out["by"], json!("Feldspar document seal"), "{out}");

    let file = env.dir.join("minutes/1.pdf");
    keep(&file);
    let Some(verapdf) = verapdf() else {
        eprintln!("skipping the veraPDF half: veraPDF is not installed");
        return;
    };
    let mut failures = Vec::new();
    for flavour in ["2a", "ua1"] {
        failures.extend(verapdf_failures(&verapdf, flavour, &file));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
