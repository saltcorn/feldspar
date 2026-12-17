//! `mail.send`, `mail.preview` and the `html` tag in a code body, against the
//! real V8 engine and a recording transport.
//!
//! What is pinned: a message built in code arrives as built (no template step,
//! so a subject with `&` in it is sent as it is, and markup is not escaped
//! twice); the `html` tag escapes every value it inserts and nests, lists and
//! conditions without escaping its own markup; `mail.send` refuses a plain
//! string as `html`, so markup nothing escaped has to say `html.raw`; an
//! unquoted attribute and a `javascript:` link are refused; attachments travel
//! from bytes and from a file handle; `mail.preview` sends nothing and shows
//! the whole message; and a context with no transport says where to set one up.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::sync::Arc;

use sc_action::{ActionContext, Event, EventKind};
use sc_action_builtins::builtin_actions;
use sc_catalog::{Catalog, bootstrap_file_stores};
use sc_db::DatabaseDriver;
use sc_db_postgres::PgDriver;
use sc_email::{Mailer, RecordingMailer};
use sc_error::Result;
use sc_expr::{DenoEvaluator, JsEvaluator};
use sc_files::LocalFileStore;
use sc_test_harness::TestDb;
use sc_types::{Attrs, Role};

use serde_json::{Value as Json, json};

/// A fresh directory that exists.
fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "sc-code-mail-{tag}-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A catalog with a `papers` file store, torn down with the database.
async fn setup(db: &TestDb, tag: &str) -> Result<(Arc<Catalog>, PathBuf)> {
    let driver = Arc::new(PgDriver::from_pool(db.pool().clone()));
    let catalog = Arc::new(Catalog::init(driver as Arc<dyn DatabaseDriver>).await?);
    db.on_teardown(catalog.teardown_hook());
    bootstrap_file_stores(&catalog).await?;
    let dir = temp_dir(tag);
    catalog.connect_file_store(Arc::new(LocalFileStore::new("papers", &dir)?))?;
    Ok((catalog, dir))
}

/// A directly-run trigger, by an admin, with the payload a governance app's
/// library would hand it — a name a user typed, with markup in it.
fn fired() -> Event {
    Event::new(EventKind::None)
        .payload(json!({
            "name": "Ada <script>alert(1)</script> & Co",
            "meeting": "Trustees' report & accounts",
            "items": ["Minutes", "Budget <draft>"],
        }))
        .caller(Role::ADMIN, Some(json!({ "email": "admin@example.com" })))
}

/// Run `run_js_code` with `mailer` as the context's transport (or none).
async fn run(catalog: &Catalog, code: &str, mailer: Option<&Arc<dyn Mailer>>) -> Result<Json> {
    let engine: Arc<dyn JsEvaluator> = Arc::new(DenoEvaluator::new());
    let registry = builtin_actions()?;
    let action = registry.require("run_js_code")?.clone();
    let cfg: Attrs = [("code".to_owned(), json!(code))].into_iter().collect();
    let event = fired();
    let mut ctx = ActionContext::new(catalog, &event, &cfg, "gov_mail").with_evaluator(&engine);
    if let Some(mailer) = mailer {
        ctx = ctx.with_mailer(mailer);
    }
    action.run(&mut ctx).await
}

fn recorder() -> (Arc<RecordingMailer>, Arc<dyn Mailer>) {
    let recorder = Arc::new(RecordingMailer::new());
    let mailer: Arc<dyn Mailer> = recorder.clone();
    (recorder, mailer)
}

#[tokio::test]
async fn a_message_built_in_code_arrives_as_built_with_its_values_escaped() -> Result<()> {
    let db = TestDb::new().await?;
    let (catalog, dir) = setup(&db, "send").await?;
    let (recorder, mailer) = recorder();

    let out = run(
        &catalog,
        r#"const url = "https://example.org/sign?m=4&who=ada";
           const late = true;
           return await mail.send({
             to: ["Ada Lovelace <ada@example.com>", "bob@example.com, cy@example.com"],
             subject: "Sign the minutes: " + payload.meeting,
             text: "Dear " + payload.name + ",\nPlease sign: " + url,
             html: html`<p>Dear ${payload.name}</p>
<ul>${payload.items.map((i) => html`<li>${i}</li>`)}</ul>
${late && html`<p class="late">Overdue</p>`}${false && html`<p>never</p>`}
<a href="${url}">Sign</a>`,
           });"#,
        Some(&mailer),
    )
    .await?;

    let sent = recorder.only()?;
    // No template step: the subject and the text body are sent exactly as the
    // body made them, `&` and `'` and all.
    assert_eq!(
        sent.subject,
        "Sign the minutes: Trustees' report & accounts"
    );
    assert_eq!(
        sent.text.as_deref(),
        Some(
            "Dear Ada <script>alert(1)</script> & Co,\nPlease sign: https://example.org/sign?m=4&who=ada"
        )
    );
    // The markup is the body's own, and each value in it is escaped once.
    assert_eq!(
        sent.html.as_deref(),
        Some(
            "<p>Dear Ada &lt;script&gt;alert(1)&lt;/script&gt; &amp; Co</p>\n\
             <ul><li>Minutes</li><li>Budget &lt;draft&gt;</li></ul>\n\
             <p class=\"late\">Overdue</p>\n\
             <a href=\"https://example.org/sign?m=4&amp;who=ada\">Sign</a>"
        )
    );
    // One item of `to` may itself be a list.
    let to: Vec<&str> = sent.to.iter().map(|m| m.address.as_str()).collect();
    assert_eq!(
        to,
        vec!["ada@example.com", "bob@example.com", "cy@example.com"]
    );
    // Sent as the installation's address, since the message names none.
    assert_eq!(sent.from.address, "recorder@example.invalid");
    assert_eq!(out["sent"], json!(true));
    assert_eq!(out["from"], json!("Saltcorn <recorder@example.invalid>"));
    assert_eq!(out["to"][0], json!("Ada Lovelace <ada@example.com>"));
    // A sent message's bodies are not echoed back.
    assert!(out.get("html").is_none(), "{out}");

    std::fs::remove_dir_all(&dir).ok();
    Ok(())
}

#[tokio::test]
async fn markup_nothing_escaped_has_to_say_so() -> Result<()> {
    let db = TestDb::new().await?;
    let (catalog, dir) = setup(&db, "raw").await?;
    let (recorder, mailer) = recorder();

    // A plain string is refused, naming both ways out.
    let err = run(
        &catalog,
        r#"await mail.send({ to: "ada@example.com", subject: "Hi",
                              html: "<p>Dear " + payload.name + "</p>" });"#,
        Some(&mailer),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("html is a plain string"), "{err}");
    assert!(err.contains("html.raw(string)"), "{err}");
    // So is something that merely looks like an Html value.
    let err = run(
        &catalog,
        r#"await mail.send({ to: "ada@example.com", subject: "Hi",
                              html: { markup: "<p>x</p>" } });"#,
        Some(&mailer),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("built with html`"), "{err}");
    assert!(recorder.sent().is_empty());

    // `html.raw` says it, and is inserted as it stands — also inside a tag.
    run(
        &catalog,
        r#"const footer = html.raw("<hr><small>Registered charity 123</small>");
           await mail.send({ to: "ada@example.com", subject: "Hi", from: "Clerk <clerk@example.org>",
                             html: html`<p>${payload.meeting}</p>${footer}` });"#,
        Some(&mailer),
    )
    .await?;
    let sent = recorder.only()?;
    assert_eq!(
        sent.html.as_deref(),
        Some("<p>Trustees&#39; report &amp; accounts</p><hr><small>Registered charity 123</small>")
    );
    assert_eq!(sent.from.address, "clerk@example.org");
    assert_eq!(sent.text, None);

    std::fs::remove_dir_all(&dir).ok();
    Ok(())
}

#[tokio::test]
async fn the_tag_refuses_what_escaping_cannot_make_safe() -> Result<()> {
    let db = TestDb::new().await?;
    let (catalog, dir) = setup(&db, "refuse").await?;

    let refused = [
        // An unquoted attribute: a space in the value would start another.
        (
            r#"html`<a href=${"x onmouseover=alert(1)"}>x</a>`"#,
            "must be quoted",
        ),
        // Also when the tag opened in an earlier literal.
        (
            r#"html`<a class="${"c"}" title=${"t"}>x</a>`"#,
            "must be quoted",
        ),
        // A script URL in a link, whatever its case and whitespace.
        (
            r#"html`<a href="${" Java\tScript:alert(1)"}">x</a>`"#,
            "javascript: URL",
        ),
        (r#"html`<img src='${"data:text/html,<b>"}'>`"#, "data: URL"),
        // A plain object, which would read [object Object].
        (r#"html`<p>${payload}</p>`"#, "cannot insert an object"),
        // Called as a function rather than a tag.
        (r#"html("<p>x</p>")"#, "html is a tag"),
    ];
    for (expr, needle) in refused {
        let err = run(&catalog, &format!("return String({expr});"), None)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains(needle), "{expr}: {err}");
    }
    // What is fine stays fine: an image as a data URL, a relative link, a
    // mailto, and `=` in text content.
    let out = run(
        &catalog,
        r#"return String(html`<img src="${"data:image/png;base64,AAAA"}"><a href="${"/m/4"}">a</a><a href="${"mailto:a@b.c"}">m</a><p>x = ${1 + 1}</p>`);"#,
        None,
    )
    .await?;
    assert_eq!(
        out,
        json!(
            "<img src=\"data:image/png;base64,AAAA\"><a href=\"/m/4\">a</a><a href=\"mailto:a@b.c\">m</a><p>x = 2</p>"
        )
    );
    // `html.escape` is the escaping alone, as a string.
    let out = run(&catalog, r#"return html.escape(`<"'&>`);"#, None).await?;
    assert_eq!(out, json!("&lt;&quot;&#39;&amp;&gt;"));

    std::fs::remove_dir_all(&dir).ok();
    Ok(())
}

#[tokio::test]
async fn attachments_travel_from_bytes_and_from_a_file_handle() -> Result<()> {
    let db = TestDb::new().await?;
    let (catalog, dir) = setup(&db, "attach").await?;
    std::fs::create_dir_all(dir.join("2026")).unwrap();
    std::fs::write(dir.join("2026/minutes.pdf"), b"%PDF-1.4 minutes").unwrap();
    let (recorder, mailer) = recorder();

    let out = run(
        &catalog,
        r#"return await mail.send({
             to: "ada@example.com", subject: "Papers", text: "Attached.",
             attachments: [
               { filename: "agenda.txt", content: "1. Apologies" },
               { filename: "data.bin", content: new Uint8Array([1, 2, 3]), contentType: "application/x-test" },
               fs("papers").open("2026/minutes.pdf"),
               { filename: "renamed.pdf", content: fs("papers").open("2026/minutes.pdf") },
             ],
           });"#,
        Some(&mailer),
    )
    .await?;

    let sent = recorder.only()?;
    let got: Vec<(&str, &str, &[u8])> = sent
        .attachments
        .iter()
        .map(|a| {
            (
                a.filename.as_str(),
                a.content_type.as_str(),
                a.bytes.as_slice(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            ("agenda.txt", "text/plain", &b"1. Apologies"[..]),
            ("data.bin", "application/x-test", &[1u8, 2, 3][..]),
            ("minutes.pdf", "application/pdf", &b"%PDF-1.4 minutes"[..]),
            ("renamed.pdf", "application/pdf", &b"%PDF-1.4 minutes"[..]),
        ]
    );
    assert_eq!(out["attachments"][2]["filename"], json!("minutes.pdf"));
    assert_eq!(out["attachments"][2]["bytes"], json!(16));

    // A handle to nothing is named.
    let err = run(
        &catalog,
        r#"await mail.send({ to: "ada@example.com", subject: "x", text: "x",
                              attachments: [fs("papers").open("nope.pdf")] });"#,
        Some(&mailer),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("no file \"nope.pdf\" to attach"), "{err}");

    std::fs::remove_dir_all(&dir).ok();
    Ok(())
}

#[tokio::test]
async fn a_preview_sends_nothing_and_shows_the_whole_message() -> Result<()> {
    let db = TestDb::new().await?;
    let (catalog, dir) = setup(&db, "preview").await?;
    let (recorder, mailer) = recorder();

    let out = run(
        &catalog,
        r#"return await mail.preview({ to: "ada@example.com", subject: "A & B",
                                       text: "t", html: html`<p>${payload.name}</p>` });"#,
        Some(&mailer),
    )
    .await?;
    assert!(recorder.sent().is_empty(), "a preview sends nothing");
    assert_eq!(out["sent"], json!(false));
    assert_eq!(out["subject"], json!("A & B"));
    assert_eq!(out["text"], json!("t"));
    assert_eq!(
        out["html"],
        json!("<p>Ada &lt;script&gt;alert(1)&lt;/script&gt; &amp; Co</p>")
    );
    assert_eq!(out["from"], json!("Saltcorn <recorder@example.invalid>"));

    // It needs no transport: the from-address is then the message's own, or
    // nothing.
    let out = run(
        &catalog,
        r#"return await mail.preview({ to: "ada@example.com", subject: "s", text: "t" });"#,
        None,
    )
    .await?;
    assert_eq!(out["from"], Json::Null);
    // And it makes the same checks a send does.
    let err = run(
        &catalog,
        r#"await mail.preview({ to: "not an address", subject: "s", text: "t" });"#,
        None,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("mail.preview()'s to"), "{err}");
    let err = run(
        &catalog,
        r#"await mail.preview({ to: "ada@example.com", subject: "s" });"#,
        None,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("needs a body"), "{err}");

    std::fs::remove_dir_all(&dir).ok();
    Ok(())
}

#[tokio::test]
async fn without_a_transport_a_send_says_where_to_set_one_up() -> Result<()> {
    let db = TestDb::new().await?;
    let (catalog, dir) = setup(&db, "none").await?;

    let err = run(
        &catalog,
        r#"await mail.send({ to: "ada@example.com", subject: "s", text: "t" });"#,
        None,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("Settings → Email"), "{err}");
    // A misspelt part of a message is named, with the parts there are.
    let err = run(
        &catalog,
        r#"await mail.send({ to: "ada@example.com", subject: "s", body: "t" });"#,
        None,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("`body` is not part of a message"), "{err}");

    std::fs::remove_dir_all(&dir).ok();
    Ok(())
}
