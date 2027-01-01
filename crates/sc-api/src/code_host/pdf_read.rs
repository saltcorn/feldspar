//! `pdf.text` and `pdf.thumbnail` (TODO-pdf §5.1, PD6): reading an upload.
//!
//! ```json
//! { "op": "pdf", "what": "text", "file": { … }, "pages": [1, 2] }
//! { "op": "pdf", "what": "thumbnail", "file": { … }, "page": 1, "width": 300,
//!   "to": { "store": "papers", "path": "thumbs/12.png", "authority": "default" },
//!   "owner": …, "min_role": null, "filename": null }
//! ```
//!
//! The file is read at its handle's authority and handed to the PDF worker
//! (§9), which parses it in a child process: it is a stranger's. A thumbnail
//! is written to `to` as `file.write` writes, at that handle's authority.
//!
//! `pdf.text` only reads, so it is allowed wherever `pdf.inspect` is.
//! `pdf.thumbnail` writes a file, so it is refused where `pdf.render` is: on
//! a viewer's host, and inside `db.transaction()`.

use sc_error::{Error, Result};
use sc_pdf::{Input, MAX_THUMBNAIL_WIDTH, MIN_THUMBNAIL_WIDTH};
use serde_json::{Value as Json, json};

use super::build::{deadline, worker};
use super::{TableHost, Written, handle_label, present, refuse_here, write_to};
use crate::code_host::files::{HandleRead, read_handle};

const TEXT: &str = "pdf.text()";
const THUMBNAIL: &str = "pdf.thumbnail()";

/// The width a thumbnail is drawn at when none is given.
const DEFAULT_WIDTH: u32 = 300;

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TextPlan {
    #[allow(dead_code)]
    op: String,
    #[allow(dead_code)]
    what: String,
    file: Json,
    #[serde(default)]
    pages: Option<Vec<usize>>,
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default)]
    #[allow(dead_code)]
    run_timeout_ms: Option<u64>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ThumbnailPlan {
    #[allow(dead_code)]
    op: String,
    #[allow(dead_code)]
    what: String,
    file: Json,
    #[serde(default)]
    page: Option<usize>,
    #[serde(default)]
    width: Option<u32>,
    to: Json,
    #[serde(default, deserialize_with = "present")]
    owner: Option<Json>,
    #[serde(default)]
    min_role: Option<i64>,
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default)]
    #[allow(dead_code)]
    run_timeout_ms: Option<u64>,
}

/// The upload's bytes, read at its handle's authority.
async fn read(host: &TableHost<'_>, call: &str, file: &Json, verb: &str) -> Result<Input> {
    let limits = super::super::files::current_limits();
    let (bytes, _) = read_handle(
        host,
        file.clone(),
        usize::try_from(limits.max_copy_bytes).unwrap_or(usize::MAX),
        HandleRead {
            setting: &format!("{call}'s file"),
            call,
            verb,
            bounded: &format!("a file {call} reads is"),
        },
    )
    .await?;
    Ok(Input {
        label: handle_label(file),
        bytes,
    })
}

/// `pdf.text(file, { pages })`: `[{ page, text }]`.
pub(super) async fn text(host: &TableHost<'_>, request: Json) -> Result<Json> {
    let plan: TextPlan = serde_json::from_value(request).map_err(|e| {
        Error::invalid(format!(
            "this pdf.text request is not one the server understands: {e}"
        ))
    })?;
    let deadline = deadline(plan.timeout_ms);
    let input = read(host, TEXT, &plan.file, "read").await?;
    let pages = worker(host).text(input, plan.pages, deadline).await?;
    serde_json::to_value(pages).map_err(|e| Error::msg(format!("{TEXT}: {e}")))
}

/// `pdf.thumbnail(file, { to, page, width })`: `{ width, height }`, the PNG
/// written to `to`.
pub(super) async fn thumbnail(host: &TableHost<'_>, request: Json) -> Result<Json> {
    let plan: ThumbnailPlan = serde_json::from_value(request).map_err(|e| {
        Error::invalid(format!(
            "this pdf.thumbnail request is not one the server understands: {e}"
        ))
    })?;
    refuse_here(host, THUMBNAIL)?;
    let png_path = plan
        .to
        .get("path")
        .and_then(Json::as_str)
        .is_some_and(|p| p.to_ascii_lowercase().ends_with(".png"));
    if !png_path {
        return Err(Error::invalid(format!(
            "{THUMBNAIL}'s `to` is a .png file, as in fs(\"papers\").open(\"thumbs/12.png\"): \
             the thumbnail is a PNG, and a file is served as what its name says it is"
        )));
    }
    let page = plan.page.unwrap_or(1);
    let width = plan.width.unwrap_or(DEFAULT_WIDTH);
    if !(MIN_THUMBNAIL_WIDTH..=MAX_THUMBNAIL_WIDTH).contains(&width) {
        return Err(Error::invalid(format!(
            "{THUMBNAIL}'s `width` is {MIN_THUMBNAIL_WIDTH} to {MAX_THUMBNAIL_WIDTH} pixels, \
             not {width}"
        )));
    }
    let deadline = deadline(plan.timeout_ms);
    let input = read(host, THUMBNAIL, &plan.file, "draw").await?;
    let (png, answer) = worker(host).thumbnail(input, page, width, deadline).await?;
    let limits = super::super::files::current_limits();
    write_to(
        host,
        THUMBNAIL,
        &plan.to,
        &png,
        Written {
            owner: plan.owner,
            min_role: plan.min_role,
            filename: plan.filename,
        },
        limits.max_copy_bytes,
    )
    .await?;
    Ok(json!({ "width": answer.width, "height": answer.height }))
}
