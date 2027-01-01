//! `pdf` — making a PDF from a code body (TODO-pdf §5, PD1.6).
//!
//! A body reaches the renderer through the `db` host, as `op: "pdf"`
//! requests, for `mail`'s reason: the same seam in every language, one call of
//! the run's budget each, and a body with no `db` has no `pdf`.
//!
//! ```json
//! { "op": "pdf", "what": "render", "html": "<h1>…</h1>",
//!   "to": { "store": "records", "path": "minutes/12.pdf", "authority": "default" },
//!   "title": "Minutes", "lang": "en-GB", "min_role": 60, "filename": null,
//!   "page": { "size": "A4", "margin": "2cm" }, "css": null,
//!   "assets": [{ "url": "logo.png", "file": { "store": "…", "path": "…", "authority": "…" } }],
//!   "app": null, "wait_for": null, "date": null,
//!   "timeout_ms": 4830, "run_timeout_ms": 5000 }
//! ```
//!
//! or, for an application's page, `"target": { "app": "board", "path": "/report", "as": "<uuid>" }`
//! in place of `html`. `timeout_ms` is not the guest's to choose: the runtime
//! writes what is left of the run's clock into the plan, as it does for `fetch`.
//!
//! # What is done here, and what is not
//!
//! The host reads every asset through the handle's own authority, asks the
//! catalog's [`PdfRenderer`] (the server's browser) for Chromium's bytes,
//! [`finish`]es them — dates, `/ID`, title, language, so the same content is the
//! same file (§6) — and writes the result to `to` at that handle's authority,
//! with `owner`, `minRole` and `filename` as `file.write` takes them. The
//! renderer never sees a handle, a store or a principal: it is given bytes and
//! whom an application's page is opened as.
//!
//! # Whom a page is opened as
//!
//! The run's user, or `as`: a named user, under the rule `db.asUser` follows
//! ([`Principal::narrowed`]) — only the system or an administrator may name
//! somebody else. A relative URL in an HTML part with `app` is fetched as the
//! same viewer.
//!
//! # Refused
//!
//! On a [`viewer_only`](super::TableHost::viewer_only) host (a page's own code,
//! at its viewer's authority), and while a `db.transaction()` is open: a render
//! takes seconds, and would hold the transaction's locks for all of them.

use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use sc_catalog::Principal;
use sc_error::{Error, Result};
use sc_pdf::{Asset, Finish, PageSetup, PdfRenderer, RenderJob, RenderSource, Viewer};
use serde_json::{Value as Json, json};

use super::TableHost;
use super::files::{FileStoreHost, HandleRead, read_handle};
use sc_expr::FileHost as _;

#[path = "pdf_build.rs"]
mod build;
#[path = "pdf_read.rs"]
mod read;
#[path = "pdf_stamp.rs"]
mod stamp;

/// What a server with no browser says, pointing at what installs one.
fn no_browser(call: &str) -> Error {
    Error::config(format!(
        "{call}: this server has no headless browser to render with. Install one with \
         `feldspar setup` (or install Chromium and pass `--browser <path>`), then restart the \
         server"
    ))
}

/// One `pdf` request, as the prelude builds it.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PdfPlan {
    /// Always `pdf`; read before the plan is.
    #[allow(dead_code)]
    op: String,
    /// `render`.
    what: String,
    #[serde(default)]
    html: Option<String>,
    #[serde(default)]
    target: Option<PageTarget>,
    to: Json,
    /// Absent and `null` differ: `null` is nobody.
    #[serde(default, deserialize_with = "present")]
    owner: Option<Json>,
    #[serde(default)]
    min_role: Option<i64>,
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    lang: Option<String>,
    #[serde(default)]
    page: Option<Json>,
    #[serde(default)]
    css: Option<String>,
    #[serde(default)]
    assets: Vec<AssetPlan>,
    #[serde(default)]
    app: Option<String>,
    #[serde(default)]
    wait_for: Option<String>,
    #[serde(default)]
    date: Option<String>,
    /// HTML laid over every page (PD3).
    #[serde(default)]
    stamp: Option<String>,
    /// PDF/A-2a and PDF/UA-1 (PD4.1).
    #[serde(default)]
    archival: bool,
    /// Sealed with the instance's key (PD4.4, §10).
    #[serde(default)]
    seal: bool,
    /// What is left of the run's clock, written by the runtime.
    #[serde(default)]
    timeout_ms: Option<u64>,
    /// The run's whole timeout, for the error that says to raise it.
    #[serde(default)]
    run_timeout_ms: Option<u64>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PageTarget {
    app: String,
    path: String,
    #[serde(default, rename = "as")]
    as_user: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AssetPlan {
    url: String,
    file: Json,
}

fn present<'de, D: serde::Deserializer<'de>>(de: D) -> std::result::Result<Option<Json>, D::Error> {
    <Json as serde::Deserialize>::deserialize(de).map(Some)
}

/// Answer one `pdf` request of `host`'s run.
pub(super) async fn answer(host: &TableHost<'_>, request: Json) -> Result<Json> {
    match request.get("what").and_then(Json::as_str) {
        Some("build") => return build::build(host, request).await,
        Some("inspect") => return build::inspect(host, request).await,
        Some("text") => return read::text(host, request).await,
        Some("thumbnail") => return read::thumbnail(host, request).await,
        _ => {}
    }
    let plan: PdfPlan = serde_json::from_value(request).map_err(|e| {
        Error::invalid(format!(
            "this pdf request is not one the server understands: {e}"
        ))
    })?;
    if plan.what != "render" {
        return Err(Error::invalid(format!(
            "`pdf` has no `{}`; it has render, build, inspect, text and thumbnail",
            plan.what
        )));
    }
    refuse_here(host, "pdf.render()")?;
    let Some(renderer) = host.catalog.extension::<PdfRenderer>() else {
        return Err(no_browser("pdf.render()"));
    };
    let deadline = Instant::now() + Duration::from_millis(plan.timeout_ms.unwrap_or(5_000));
    let page = PageSetup::from_option(plan.page.as_ref())?;
    let limits = super::files::current_limits();
    if let Some(markup) = &plan.stamp {
        stamp::check_stamp("pdf.render()", "the stamp", markup)?;
    }
    let mut stamp_assets = Vec::new();

    let viewer = viewer(
        host,
        "pdf.render()",
        plan.target.as_ref().and_then(|t| t.as_user.as_deref()),
    )
    .await?;
    let source = match (plan.html, plan.target) {
        (Some(_), Some(_)) => {
            return Err(Error::invalid(
                "pdf.render() prints HTML or an application's page, not both",
            ));
        }
        (None, None) => {
            return Err(Error::invalid(
                "pdf.render() prints html`…` or an application's page, { app, path, as }",
            ));
        }
        (Some(html), None) => {
            if html.len() as u64 > limits.max_bytes {
                return Err(Error::invalid(format!(
                    "pdf.render()'s HTML is {} MB, and one call takes at most {} MB \
                     (`--code-max-file-bytes`); put images in `assets` rather than in data: URLs",
                    html.len() / (1024 * 1024),
                    limits.max_bytes / (1024 * 1024)
                )));
            }
            if plan.wait_for.is_some() {
                return Err(Error::invalid(
                    "pdf.render()'s `waitFor` is for an application's page; HTML runs no \
                     JavaScript, so there is nothing to wait for",
                ));
            }
            let assets =
                read_assets(host, "pdf.render()", plan.assets, limits.max_copy_bytes).await?;
            if plan.stamp.is_some() {
                stamp_assets.clone_from(&assets);
            }
            RenderSource::Html {
                html,
                css: plan.css.clone(),
                assets,
                app: plan.app,
                viewer,
            }
        }
        (None, Some(target)) => {
            if !plan.assets.is_empty() || plan.css.is_some() || plan.app.is_some() {
                return Err(Error::invalid(
                    "pdf.render()'s `assets`, `css` and `app` are for HTML; an application's \
                     page brings its own",
                ));
            }
            RenderSource::App {
                app: target.app,
                path: target.path,
                viewer,
                wait_for: plan.wait_for,
            }
        }
    };

    let title = plan
        .title
        .or_else(|| plan.filename.clone())
        .or_else(|| file_name(&plan.to));
    let date = parse_date("pdf.render()", plan.date.as_deref())?;
    let job = RenderJob {
        source,
        page,
        title: title.clone(),
        lang: plan.lang.clone(),
        deadline,
    };
    let bytes = render(&renderer, job, plan.run_timeout_ms).await?;
    let finish = Finish {
        title: title.as_deref(),
        lang: plan.lang.as_deref(),
        date,
        archival: plan.archival,
    };
    let finished = match &plan.stamp {
        None => sc_pdf::finish(&bytes, &finish)?,
        Some(markup) => {
            let how = stamp::OverlayRender {
                call: "pdf.render()",
                renderer: &renderer,
                css: plan.css.as_deref(),
                extra: "",
                assets: &stamp_assets,
                lang: plan.lang.as_deref(),
                viewer: self::viewer(host, "pdf.render()", None).await?,
                deadline,
                run_timeout_ms: plan.run_timeout_ms,
            };
            stamp::stamp_every_page(how, markup, title.as_deref(), &bytes, &finish).await?
        }
    };
    let sealed = store(
        host,
        "pdf.render()",
        Store {
            to: &plan.to,
            bytes: &finished.bytes,
            seal: plan.seal.then(|| build::worker(host)),
            written: Written {
                owner: plan.owner,
                min_role: plan.min_role,
                filename: plan.filename,
            },
            max_copy_bytes: limits.max_copy_bytes,
            date,
            deadline,
        },
    )
    .await?;
    let mut answer = json!({ "pages": finished.pages, "sha256": finished.sha256 });
    if let Some(sealed) = &sealed {
        record_seal(&mut answer, sealed);
    }
    Ok(answer)
}

/// Where and how [`store`] writes a finished file.
pub(super) struct Store<'a> {
    pub to: &'a Json,
    pub bytes: &'a [u8],
    /// Seal first, with this worker.
    pub seal: Option<sc_pdf::PdfWorker>,
    pub written: Written,
    pub max_copy_bytes: u64,
    pub date: Option<chrono::DateTime<chrono::FixedOffset>>,
    pub deadline: Instant,
}

/// Seal finished bytes if asked, check their size, and write them to the
/// file; answers the sealed bytes, where they were sealed.
pub(super) async fn store(
    host: &TableHost<'_>,
    call: &str,
    how: Store<'_>,
) -> Result<Option<Vec<u8>>> {
    let sealed = match &how.seal {
        Some(worker) => {
            Some(seal_bytes(host, worker, how.bytes.to_vec(), how.date, how.deadline).await?)
        }
        None => None,
    };
    let stored = sealed.as_deref().unwrap_or(how.bytes);
    if stored.len() as u64 > how.max_copy_bytes {
        return Err(Error::invalid(format!(
            "{call} made a file of {} MB, and the most one call may write is {} MB \
             (`--code-max-copy-bytes`)",
            stored.len() / (1024 * 1024),
            how.max_copy_bytes / (1024 * 1024)
        )));
    }
    write_to(host, call, how.to, stored, how.written, how.max_copy_bytes).await?;
    Ok(sealed)
}

/// Seal finished bytes (§10): the worker parses them and leaves room, and
/// the server signs and fills it in, so the key never meets a parser of
/// uploads. Dated `date`, or now.
async fn seal_bytes(
    host: &TableHost<'_>,
    worker: &sc_pdf::PdfWorker,
    bytes: Vec<u8>,
    date: Option<chrono::DateTime<chrono::FixedOffset>>,
    deadline: Instant,
) -> Result<Vec<u8>> {
    let signer = crate::pdf_seal_keys::sealing_signer(host.catalog).await?;
    let at = date.unwrap_or_else(|| chrono::Utc::now().fixed_offset());
    let (prepared, space) = worker
        .prepare_seal(bytes, signer.reserve(), at, deadline)
        .await?;
    sc_pdf::fill_seal(prepared, space, &signer)
}

/// A sealed answer: `sha256` becomes the stored file's, and
/// `content_sha256` keeps the hash before sealing (§6).
fn record_seal(answer: &mut Json, sealed: &[u8]) {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(sealed);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let before = answer["sha256"].take();
    answer["content_sha256"] = before;
    answer["sha256"] = json!(hex);
}

/// Refused on a viewer's host, and inside a transaction.
fn refuse_here(host: &TableHost<'_>, call: &str) -> Result<()> {
    if host.viewer_only {
        return Err(Error::invalid(format!(
            "{call} is not available here: this code runs at its viewer's authority, \
             and writing a file of the installation's is not its to do (use it in a trigger, \
             a workflow step or a custom query)"
        )));
    }
    if host.transaction.current().is_some() {
        return Err(Error::invalid(format!(
            "{call} is not available inside db.transaction(): a render takes seconds, \
             and the transaction's locks would be held for all of them. Render before the \
             transaction begins, or after it commits"
        )));
    }
    Ok(())
}

/// `date`, as the prelude sends it (an ISO string).
fn parse_date(
    call: &str,
    date: Option<&str>,
) -> Result<Option<chrono::DateTime<chrono::FixedOffset>>> {
    date.map(|d| {
        chrono::DateTime::parse_from_rfc3339(d)
            .map_err(|e| Error::invalid(format!("{call}'s `date` {d:?}: {e}")))
    })
    .transpose()
}

/// Chromium's bytes for `job`; a render cut short by the body's clock says
/// to raise it.
async fn render(
    renderer: &PdfRenderer,
    job: RenderJob,
    run_timeout_ms: Option<u64>,
) -> Result<Vec<u8>> {
    let deadline = job.deadline;
    renderer
        .0
        .render(job)
        .await
        .map_err(|e| match (Instant::now() >= deadline, run_timeout_ms) {
            (true, Some(ms)) => Error::invalid(format!(
                "{} (this body's `timeout_ms` is {ms}; a PDF takes seconds, so set it higher \
                 on the trigger, step or query)",
                sc_error::format_chain(&e)
            )),
            _ => e,
        })
}

/// Read each asset at its handle's authority, all of them together within
/// `--code-max-copy-bytes`.
async fn read_assets(
    host: &TableHost<'_>,
    call: &str,
    plan_assets: Vec<AssetPlan>,
    max_copy_bytes: u64,
) -> Result<Vec<Asset>> {
    let mut assets = Vec::with_capacity(plan_assets.len());
    let mut read = 0u64;
    for asset in plan_assets {
        let left = max_copy_bytes.saturating_sub(read);
        let (bytes, _) = read_handle(
            host,
            asset.file.clone(),
            usize::try_from(left).unwrap_or(usize::MAX),
            HandleRead {
                setting: &format!("{call}'s `assets`"),
                call,
                verb: "print",
                bounded: "the files one render reads are",
            },
        )
        .await?;
        read += bytes.len() as u64;
        assets.push(Asset {
            source: handle_label(&asset.file),
            url: asset.url,
            bytes,
        });
    }
    Ok(assets)
}

/// What a render sets on the file it writes, beside its bytes.
pub(super) struct Written {
    pub owner: Option<Json>,
    pub min_role: Option<i64>,
    pub filename: Option<String>,
}

/// Write the finished bytes to `to` as `file.write` writes, overwriting.
pub(super) async fn write_to(
    host: &TableHost<'_>,
    call: &str,
    to: &Json,
    bytes: &[u8],
    written: Written,
    max_copy_bytes: u64,
) -> Result<()> {
    // Written as `file.write` writes, at the handle's authority.
    let Json::Object(mut write) = to.clone() else {
        return Err(Error::invalid(format!(
            "{call}'s `to` is a file handle, as in fs(\"records\").open(\"minutes.pdf\")"
        )));
    };
    write.insert("op".to_owned(), json!("write"));
    write.insert("overwrite".to_owned(), json!(true));
    write.insert("base64".to_owned(), json!(BASE64.encode(bytes)));
    if let Some(owner) = written.owner {
        write.insert("owner".to_owned(), owner);
    }
    if let Some(role) = written.min_role {
        write.insert("minRole".to_owned(), json!(role));
    }
    if let Some(filename) = &written.filename {
        write.insert("filename".to_owned(), json!(filename));
    }
    let files = FileStoreHost::new(host.catalog)
        .for_caller(&host.caller)
        .defaulting_to(host.default_authority.clone())
        .with_limits(max_copy_bytes, max_copy_bytes);
    let files = match &host.admin {
        Some(admin) => files.acting_as(admin.clone()),
        None => files,
    };
    files.files(Json::Object(write)).await?;
    Ok(())
}

/// Whom the page is opened as: the run's user, or the named one under
/// `db.asUser`'s rule.
async fn viewer(host: &TableHost<'_>, call: &str, named: Option<&str>) -> Result<Viewer> {
    let Some(id) = named else {
        return Ok(Viewer {
            role: host.caller.role(),
            user: host.caller.user().cloned(),
        });
    };
    let user = super::load_named_user(
        host.catalog,
        host.executor.shared(),
        &Json::String(id.to_owned()),
    )
    .await?;
    let principal = Principal::narrowed(&host.caller, user.role(), Some(user.fields_json()))
        .map_err(|e| Error::auth(format!("{call}'s `as`: {}", sc_error::format_chain(&e))))?;
    Ok(Viewer {
        role: principal.role(),
        user: principal.user().cloned(),
    })
}

/// `store/path`, for an error naming an asset.
fn handle_label(handle: &Json) -> String {
    let field = |k: &str| handle.get(k).and_then(Json::as_str).unwrap_or_default();
    format!("{}/{}", field("store"), field("path"))
}

/// The last segment of a handle's path: the default title.
fn file_name(handle: &Json) -> Option<String> {
    handle
        .get("path")
        .and_then(Json::as_str)
        .and_then(|p| p.rsplit('/').next())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_defaults_to_the_files_name() {
        let handle =
            json!({ "store": "records", "path": "minutes/2026-12.pdf", "authority": "default" });
        assert_eq!(file_name(&handle).as_deref(), Some("2026-12.pdf"));
        assert_eq!(handle_label(&handle), "records/minutes/2026-12.pdf");
    }

    #[test]
    fn an_unknown_field_is_refused() {
        let plan = json!({ "op": "pdf", "what": "render", "to": {}, "sealed": true });
        let err = serde_json::from_value::<PdfPlan>(plan)
            .unwrap_err()
            .to_string();
        assert!(err.contains("sealed"), "{err}");
        let plan = json!({ "op": "pdf", "what": "render", "to": {}, "archival": true });
        assert!(serde_json::from_value::<PdfPlan>(plan).unwrap().archival);
    }
}
