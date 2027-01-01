//! `pdf.build` and `pdf.inspect` (TODO-pdf §5, §8, PD2).
//!
//! ```json
//! { "op": "pdf", "what": "build",
//!   "parts": [
//!     { "kind": "html", "id": "cover", "title": null, "html": "<h1>…</h1>", "app": null },
//!     { "kind": "contents", "id": null, "title": "Contents" },
//!     { "kind": "app", "id": null, "title": "Dashboard",
//!       "target": { "app": "board", "path": "/report", "as": null }, "wait_for": null },
//!     { "kind": "file", "id": "accounts", "title": "Accounts",
//!       "file": { "store": "papers", "path": "accounts.pdf", "authority": "default" } }
//!   ],
//!   "to": { … }, "title": "Board pack", "lang": "en-GB", "page": null, "css": null,
//!   "assets": [], "date": null, "timeout_ms": 29000, "run_timeout_ms": 30000 }
//! ```
//!
//! and `{ "op": "pdf", "what": "inspect", "file": { … } }`.
//!
//! # A build
//!
//! 1. Each part gets its id (`part-N` where none is given) and its label for
//!    an error: `part 4, "Accounts" (papers/accounts.pdf)`.
//! 2. File parts are read at their handles' authority and inspected in the
//!    PDF worker (§9), which counts their pages and refuses what is not a PDF
//!    it can merge, by the part's label.
//! 3. HTML, application and contents parts are rendered by the server's
//!    browser, `#part:id` written as `https://part.invalid/id` first. A
//!    generated stylesheet fills `data-page-of`: the parts that use it are
//!    rendered again once every part's pages are known, and once more if that
//!    moved a part; if it moves one again the build fails (§8).
//! 4. Everything is merged in the worker.
//! 5. Where a part has a stamp (its own, or the build's), one overlay is
//!    rendered for every stamped page, each the size its page is seen at, and
//!    laid over the pack in the worker (PD3, [`super::stamp`]).
//! 6. The result is written to `to` only once it is whole.
//!
//! A build of file parts alone, unstamped, needs no browser.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use sc_error::{Error, Result};
use sc_pdf::{
    Input, MergeInput, PART_LINK, PageSetup, PdfRenderer, PdfWorker, RenderJob, RenderSource,
};
use serde_json::{Value as Json, json};

use super::{
    AssetPlan, PageTarget, TableHost, Written, file_name, handle_label, no_browser, parse_date,
    present, read_assets, refuse_here, render, stamp, viewer,
};
use crate::code_host::files::{HandleRead, read_handle};

const BUILD: &str = "pdf.build()";
const INSPECT: &str = "pdf.inspect()";

/// The longest id a part may have.
const MAX_ID: usize = 64;

/// How many times the parts that show page numbers are rendered again.
const RENDERS_AGAIN: usize = 2;

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct BuildPlan {
    #[allow(dead_code)]
    op: String,
    #[allow(dead_code)]
    what: String,
    parts: Vec<PartPlan>,
    to: Json,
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
    date: Option<String>,
    /// HTML laid over every page (PD3), where a part has none of its own.
    #[serde(default)]
    stamp: Option<String>,
    /// PDF/A-2a and PDF/UA-1 (PD4.1): refused with a `file` part.
    #[serde(default)]
    archival: bool,
    /// Sealed with the instance's key (PD4.4, §10).
    #[serde(default)]
    seal: bool,
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default)]
    run_timeout_ms: Option<u64>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PartPlan {
    /// `html`, `app`, `file` or `contents`.
    kind: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    html: Option<String>,
    /// On an HTML part, the application its relative URLs belong to.
    #[serde(default)]
    app: Option<String>,
    #[serde(default)]
    target: Option<PageTarget>,
    #[serde(default)]
    wait_for: Option<String>,
    #[serde(default)]
    file: Option<Json>,
    /// The part's own stamp: markup, or `false` for none. Absent or `null`:
    /// the build's.
    #[serde(default)]
    stamp: Option<Json>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct InspectPlan {
    #[allow(dead_code)]
    op: String,
    #[allow(dead_code)]
    what: String,
    file: Json,
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default)]
    #[allow(dead_code)]
    run_timeout_ms: Option<u64>,
}

/// One part, ready to be rendered or merged.
struct Part {
    id: String,
    title: Option<String>,
    label: String,
    source: Source,
    /// Its PDF, once read or rendered.
    bytes: Vec<u8>,
    pages: usize,
    stamp: PartStamp,
}

/// A part's stamp.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PartStamp {
    /// The build's.
    Inherit,
    /// None, whatever the build's.
    Off,
    /// Its own.
    Own(String),
}

impl PartStamp {
    /// The stamp this part's pages get, under the build's `stamp`.
    fn resolve<'a>(&'a self, build: Option<&'a str>) -> Option<&'a str> {
        match self {
            PartStamp::Inherit => build,
            PartStamp::Off => None,
            PartStamp::Own(html) => Some(html),
        }
    }
}

enum Source {
    /// Markup (an HTML or contents part), `#part:` already rewritten.
    Html {
        html: String,
        app: Option<String>,
    },
    App(PageTarget, Option<String>),
    File,
}

impl Source {
    /// Whether rendering it again can change it: markup that shows a page
    /// number.
    fn uses_page_numbers(&self) -> bool {
        matches!(self, Source::Html { html, .. } if html.contains("data-page-of"))
    }
}

/// The worker this server reads uploads in, or the same work in process.
pub(super) fn worker(host: &TableHost<'_>) -> PdfWorker {
    host.catalog
        .extension::<PdfWorker>()
        .map_or_else(PdfWorker::in_process, |w| (*w).clone())
}

pub(super) fn deadline(timeout_ms: Option<u64>) -> Instant {
    Instant::now() + Duration::from_millis(timeout_ms.unwrap_or(5_000))
}

/// `pdf.inspect(file)`: what the file is. Never an error because it is not
/// a PDF.
pub(super) async fn inspect(host: &TableHost<'_>, request: Json) -> Result<Json> {
    let plan: InspectPlan = serde_json::from_value(request).map_err(|e| {
        Error::invalid(format!(
            "this pdf.inspect request is not one the server understands: {e}"
        ))
    })?;
    let deadline = deadline(plan.timeout_ms);
    let limits = super::super::files::current_limits();
    let (bytes, _) = read_handle(
        host,
        plan.file.clone(),
        usize::try_from(limits.max_copy_bytes).unwrap_or(usize::MAX),
        HandleRead {
            setting: "pdf.inspect()'s file",
            call: INSPECT,
            verb: "inspect",
            bounded: "a file pdf.inspect() reads is",
        },
    )
    .await?;
    let mut answers = worker(host)
        .inspect(
            vec![Input {
                label: handle_label(&plan.file),
                bytes,
            }],
            deadline,
        )
        .await?;
    let answer = answers
        .pop()
        .ok_or_else(|| Error::msg("pdf.inspect(): the worker gave no answer"))?;
    serde_json::to_value(answer).map_err(|e| Error::msg(format!("pdf.inspect(): {e}")))
}

/// `pdf.build({ parts, … })`.
pub(super) async fn build(host: &TableHost<'_>, request: Json) -> Result<Json> {
    let plan: BuildPlan = serde_json::from_value(request).map_err(|e| {
        Error::invalid(format!(
            "this pdf.build request is not one the server understands: {e}"
        ))
    })?;
    refuse_here(host, BUILD)?;
    if plan.parts.is_empty() {
        return Err(Error::invalid("pdf.build() needs `parts`, at least one"));
    }
    let deadline = deadline(plan.timeout_ms);
    let limits = super::super::files::current_limits();
    let page = PageSetup::from_option(plan.page.as_ref())?;
    let date = parse_date(BUILD, plan.date.as_deref())?;
    let title = plan
        .title
        .clone()
        .or_else(|| plan.filename.clone())
        .or_else(|| file_name(&plan.to));

    let (mut parts, handles) = plan_parts(plan.parts)?;
    if plan.archival {
        refuse_file_parts(&parts)?;
    }
    check_markup(&parts, plan.stamp.as_deref())?;
    let stamped = parts
        .iter()
        .any(|p| p.stamp.resolve(plan.stamp.as_deref()).is_some());

    let worker = worker(host);
    let read = read_files(
        host,
        &worker,
        &mut parts,
        &handles,
        limits.max_copy_bytes,
        deadline,
    )
    .await?;

    // The parts the browser makes, and the stamps.
    let rendered = parts.iter().any(|p| !matches!(p.source, Source::File));
    let mut browser = None;
    let mut assets = Vec::new();
    let mut numbers = String::new();
    if rendered || stamped {
        let Some(renderer) = host.catalog.extension::<PdfRenderer>() else {
            return Err(no_browser(BUILD));
        };
        browser = Some(renderer);
        assets = read_assets(
            host,
            BUILD,
            plan.assets,
            limits.max_copy_bytes.saturating_sub(read),
        )
        .await?;
    }
    if let (true, Some(renderer)) = (rendered, &browser) {
        let mut renders = Renders {
            host,
            renderer,
            page: &page,
            css: plan.css.as_deref(),
            assets: &assets,
            lang: plan.lang.as_deref(),
            title: title.as_deref(),
            deadline,
            run_timeout_ms: plan.run_timeout_ms,
        };
        for part in &mut parts {
            if !matches!(part.source, Source::File) {
                renders.render(part, "").await?;
            }
        }
        number_pages(&mut renders, &mut parts).await?;
    }
    if stamped {
        numbers = page_of_css(&start_pages(&parts));
    }
    let part_stamps = stamps_by_id(&parts, plan.stamp.as_deref());
    let describe = sc_pdf::Describe {
        title,
        lang: plan.lang.clone(),
        date,
        archival: plan.archival,
    };
    let merged = worker
        .merge(merge_inputs(parts), describe.clone(), deadline)
        .await?;
    let merged = match browser {
        Some(renderer) if stamped => {
            let how = stamp::OverlayRender {
                call: BUILD,
                renderer: &renderer,
                css: plan.css.as_deref(),
                extra: &numbers,
                assets: &assets,
                lang: plan.lang.as_deref(),
                viewer: viewer(host, BUILD, None).await?,
                deadline,
                run_timeout_ms: plan.run_timeout_ms,
            };
            stamp_pack(how, &worker, merged, &part_stamps, describe).await?
        }
        _ => merged,
    };
    let sealed = super::store(
        host,
        BUILD,
        super::Store {
            to: &plan.to,
            bytes: &merged.bytes,
            seal: plan.seal.then_some(worker),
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
    let answer = merged.answer;
    let mut out = json!({
        "pages": answer.pages,
        "sha256": answer.sha256,
        "parts": answer.parts,
        "removed": { "scripts": answer.scripts, "attachments": answer.attachments, "fields": answer.fields },
    });
    if let Some(sealed) = &sealed {
        super::record_seal(&mut out, sealed);
    }
    Ok(out)
}

/// Refuse, before anything is read or printed, a `data-page-of` or `#part:`
/// that names no part, and a stamp that is not a fragment.
/// What each part's pages are stamped with, and its title, kept by id: the
/// merge answers where each part landed.
fn stamps_by_id(
    parts: &[Part],
    build_stamp: Option<&str>,
) -> HashMap<String, (Option<String>, Option<String>)> {
    parts
        .iter()
        .map(|p| {
            let stamp = p.stamp.resolve(build_stamp).map(str::to_owned);
            (p.id.clone(), (stamp, p.title.clone()))
        })
        .collect()
}

/// The parts, in order, as the worker merges them.
fn merge_inputs(parts: Vec<Part>) -> Vec<MergeInput> {
    parts
        .into_iter()
        .map(|p| MergeInput {
            input: Input {
                label: p.label,
                bytes: p.bytes,
            },
            id: p.id,
            title: p.title,
        })
        .collect()
}

/// `archival` vouches only for what the server renders: a `file` part is
/// refused, by name.
fn refuse_file_parts(parts: &[Part]) -> Result<()> {
    match parts.iter().find(|p| matches!(p.source, Source::File)) {
        Some(file) => Err(Error::invalid(format!(
            "{BUILD}: {} is a file, and `archival` vouches only for what the server renders \
             (§10 of the PDF design: nobody can promise PDF/A for somebody else's file). Build \
             without `archival`, or make the part from HTML",
            file.label
        ))),
        None => Ok(()),
    }
}

fn check_markup(parts: &[Part], build_stamp: Option<&str>) -> Result<()> {
    let ids: HashSet<&str> = parts.iter().map(|p| p.id.as_str()).collect();
    for part in parts {
        if let Source::Html { html, .. } = &part.source {
            check_page_of(&part.label, html, &ids)?;
            check_part_links(&part.label, html, &ids)?;
        }
        if let PartStamp::Own(html) = &part.stamp {
            check_page_of(&format!("{}'s stamp", part.label), html, &ids)?;
        }
    }
    if let Some(html) = build_stamp {
        stamp::check_stamp(BUILD, "the stamp", html)?;
        check_page_of("the stamp", html, &ids)?;
    }
    Ok(())
}

/// The files, read at their handles' authority within one budget of
/// `max_copy_bytes`, then inspected in the worker, which counts their pages.
/// Answers how much of the budget they used, which the assets share.
async fn read_files(
    host: &TableHost<'_>,
    worker: &PdfWorker,
    parts: &mut [Part],
    handles: &FileHandles,
    max_copy_bytes: u64,
    deadline: Instant,
) -> Result<u64> {
    let mut read = 0u64;
    let mut inputs = Vec::new();
    for (index, handle) in handles {
        let left = max_copy_bytes.saturating_sub(read);
        let (bytes, _) = read_handle(
            host,
            handle.clone(),
            usize::try_from(left).unwrap_or(usize::MAX),
            HandleRead {
                setting: &format!("{BUILD}'s {}", parts[*index].label),
                call: BUILD,
                verb: "merge",
                bounded: "the files one build reads are",
            },
        )
        .await?;
        read += bytes.len() as u64;
        inputs.push(Input {
            label: parts[*index].label.clone(),
            bytes,
        });
    }
    if !inputs.is_empty() {
        let answers = worker.inspect(inputs.clone(), deadline).await?;
        for (((index, _), input), answer) in handles.iter().zip(inputs).zip(answers) {
            let part = &mut parts[*index];
            match answer.pages {
                Some(pages) if answer.pdf && !answer.encrypted && pages > 0 => {
                    part.pages = pages;
                    part.bytes = input.bytes;
                }
                _ => {
                    let why = answer.reason.unwrap_or_else(|| {
                        format!("this is {}, which cannot be merged", answer.what)
                    });
                    return Err(Error::invalid(format!("{BUILD}: {}: {why}", part.label)));
                }
            }
        }
    }
    Ok(read)
}

/// Lay the stamps over the merged pack: one overlay, a page for each stamped
/// page at its seen size, rendered once and laid on in the worker.
async fn stamp_pack(
    how: stamp::OverlayRender<'_>,
    worker: &PdfWorker,
    merged: sc_pdf::MergeOutput,
    part_stamps: &HashMap<String, (Option<String>, Option<String>)>,
    describe: sc_pdf::Describe,
) -> Result<sc_pdf::MergeOutput> {
    let deadline = how.deadline;
    let pages = stamp_pages(&merged.answer, part_stamps);
    let overlay = stamp::render_overlay(how, &pages, merged.answer.pages).await?;
    let onto = pages.iter().map(|p| p.page - 1).collect();
    let (bytes, stamped) = worker
        .stamp(merged.bytes, overlay, onto, describe, deadline)
        .await?;
    Ok(sc_pdf::MergeOutput {
        bytes,
        answer: sc_pdf::MergeAnswer {
            pages: stamped.pages,
            sha256: stamped.sha256,
            ..merged.answer
        },
    })
}

/// The pages to stamp, in order: each page of a part that has a stamp, with
/// that stamp and the part's title.
fn stamp_pages<'a>(
    answer: &sc_pdf::MergeAnswer,
    stamps: &'a HashMap<String, (Option<String>, Option<String>)>,
) -> Vec<stamp::StampPage<'a>> {
    let mut pages = Vec::new();
    for placed in &answer.parts {
        let Some((Some(html), title)) = stamps.get(&placed.id) else {
            continue;
        };
        for page in placed.page..placed.page + placed.pages {
            let Some(size) = answer.boxes.get(page - 1) else {
                continue;
            };
            pages.push(stamp::StampPage {
                html,
                page,
                size: *size,
                part: title.as_deref(),
            });
        }
    }
    pages
}

/// Fill `data-page-of`: render again the parts that show a page number,
/// until no part moves — at most [`RENDERS_AGAIN`] times (§8).
async fn number_pages(renders: &mut Renders<'_, '_>, parts: &mut [Part]) -> Result<()> {
    if !parts.iter().any(|p| p.source.uses_page_numbers()) {
        return Ok(());
    }
    let mut starts = start_pages(parts);
    for _ in 0..RENDERS_AGAIN {
        let css = page_of_css(&starts);
        for part in parts.iter_mut() {
            if part.source.uses_page_numbers() {
                renders.render(part, &css).await?;
            }
        }
        let now = start_pages(parts);
        if now == starts {
            return Ok(());
        }
        starts = now;
    }
    Err(Error::invalid(format!(
        "{BUILD}: the page numbers did not settle: filling `data-page-of` changed how many pages \
         a part has, twice. Leave room for the numbers (a fixed width, or fewer per page)"
    )))
}

/// The page each part starts on, by id.
fn start_pages(parts: &[Part]) -> Vec<(String, usize)> {
    let mut page = 1;
    parts
        .iter()
        .map(|p| {
            let start = page;
            page += p.pages;
            (p.id.clone(), start)
        })
        .collect()
}

/// The stylesheet that writes each part's first page into `data-page-of`.
/// The ids are letters, digits, `-` and `_`, so they need no escaping.
fn page_of_css(starts: &[(String, usize)]) -> String {
    let mut css = String::new();
    for (id, page) in starts {
        let _ = writeln!(
            css,
            "[data-page-of=\"{id}\"]::after {{ content: \"{page}\"; }}"
        );
    }
    css
}

/// What every render of one build shares.
struct Renders<'h, 'a> {
    host: &'a TableHost<'h>,
    renderer: &'a PdfRenderer,
    page: &'a PageSetup,
    css: Option<&'a str>,
    assets: &'a [sc_pdf::Asset],
    lang: Option<&'a str>,
    title: Option<&'a str>,
    deadline: Instant,
    run_timeout_ms: Option<u64>,
}

impl Renders<'_, '_> {
    /// Render `part`, with `numbers` (the `data-page-of` stylesheet) after
    /// the build's own.
    async fn render(&mut self, part: &mut Part, numbers: &str) -> Result<()> {
        let css = match (self.css, numbers.is_empty()) {
            (None, true) => None,
            (Some(css), true) => Some(css.to_owned()),
            (css, false) => Some(format!("{}\n{numbers}", css.unwrap_or_default())),
        };
        let source = match &part.source {
            Source::File => return Ok(()),
            Source::Html { html, app } => RenderSource::Html {
                html: html.clone(),
                css,
                assets: self.assets.to_vec(),
                app: app.clone(),
                viewer: viewer(self.host, BUILD, None).await?,
            },
            Source::App(target, wait_for) => RenderSource::App {
                app: target.app.clone(),
                path: target.path.clone(),
                viewer: viewer(self.host, BUILD, target.as_user.as_deref()).await?,
                wait_for: wait_for.clone(),
            },
        };
        let job = RenderJob {
            source,
            page: *self.page,
            title: part.title.clone().or_else(|| self.title.map(str::to_owned)),
            lang: self.lang.map(str::to_owned),
            deadline: self.deadline,
        };
        let bytes = render(self.renderer, job, self.run_timeout_ms)
            .await
            .map_err(|e| {
                Error::invalid(format!(
                    "{BUILD}: {}: {}",
                    part.label,
                    sc_error::format_chain(&e)
                ))
            })?;
        part.pages = sc_pdf::page_count(&bytes)?;
        part.bytes = bytes;
        Ok(())
    }
}

/// The file parts' handles, each beside the index of its part.
type FileHandles = Vec<(usize, Json)>;

/// Each part's id, label and source, and the handles of the file parts by
/// their index. Refused, naming the part, where one is not well formed.
fn plan_parts(plans: Vec<PartPlan>) -> Result<(Vec<Part>, FileHandles)> {
    let mut parts = Vec::with_capacity(plans.len());
    let mut handles = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut contents = Vec::new();
    for (index, plan) in plans.into_iter().enumerate() {
        let n = index + 1;
        let mut label = format!("part {n}");
        if let Some(title) = &plan.title {
            let _ = write!(label, ", {title:?}");
        }
        if let Some(file) = &plan.file {
            let _ = write!(label, " ({})", handle_label(file));
        }
        let id = match plan.id {
            Some(id) => {
                if id.is_empty()
                    || id.len() > MAX_ID
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                {
                    return Err(Error::invalid(format!(
                        "{BUILD}: {label}: the id {id:?} is not one: an id is letters, digits, \
                         `-` and `_`, at most {MAX_ID} of them"
                    )));
                }
                id
            }
            None => format!("part-{n}"),
        };
        if let Some(other) = seen.insert(id.clone(), n) {
            return Err(Error::invalid(format!(
                "{BUILD}: {label}: part {other} has the id {id:?} too; each part's id is its own"
            )));
        }
        let only = |what: &str, allowed: &[&str]| -> Result<()> {
            let given = [
                ("html", plan.html.is_some()),
                ("app", plan.app.is_some()),
                ("page", plan.target.is_some()),
                ("waitFor", plan.wait_for.is_some()),
                ("file", plan.file.is_some()),
            ];
            match given.iter().find(|(k, set)| *set && !allowed.contains(k)) {
                Some((k, _)) => Err(Error::invalid(format!(
                    "{BUILD}: {label}: `{k}` is not part of {what}"
                ))),
                None => Ok(()),
            }
        };
        let source = match plan.kind.as_str() {
            "html" => {
                only("an HTML part", &["html", "app"])?;
                let html = plan.html.clone().unwrap_or_default();
                Source::Html {
                    html: part_links(&html),
                    app: plan.app.clone(),
                }
            }
            "contents" => {
                only("a contents part", &[])?;
                contents.push(index);
                Source::Html {
                    html: String::new(),
                    app: None,
                }
            }
            "app" => {
                only("an application's page", &["page", "waitFor"])?;
                let Some(target) = plan.target else {
                    return Err(Error::invalid(format!(
                        "{BUILD}: {label}: an application's page needs `app` and `path`"
                    )));
                };
                Source::App(target, plan.wait_for)
            }
            "file" => {
                only("a file part", &["file"])?;
                let Some(file) = plan.file.clone() else {
                    return Err(Error::invalid(format!(
                        "{BUILD}: {label}: a file part needs `file`"
                    )));
                };
                handles.push((index, file));
                Source::File
            }
            other => {
                return Err(Error::invalid(format!(
                    "{BUILD}: {label}: a part is HTML, an application's page, a file or the \
                     contents, not {other:?}"
                )));
            }
        };
        let stamp = match plan.stamp {
            None | Some(Json::Null) => PartStamp::Inherit,
            Some(Json::Bool(false)) => PartStamp::Off,
            Some(Json::String(html)) => {
                stamp::check_stamp(BUILD, &format!("{label}'s stamp"), &html)?;
                PartStamp::Own(html)
            }
            Some(_) => {
                return Err(Error::invalid(format!(
                    "{BUILD}: {label}: a part's `stamp` is html`…`, or false for none"
                )));
            }
        };
        let title = match (&source, plan.kind.as_str()) {
            (_, "contents") => Some(plan.title.unwrap_or_else(|| "Contents".to_owned())),
            _ => plan.title,
        };
        parts.push(Part {
            id,
            title,
            label,
            source,
            bytes: Vec::new(),
            pages: 0,
            stamp,
        });
    }
    for index in contents {
        let html = contents_html(&parts, index);
        parts[index].source = Source::Html { html, app: None };
    }
    Ok((parts, handles))
}

/// `{ contents: true }`: the titled parts after the contents, each a link to
/// its part and the page it starts on (§5.3).
fn contents_html(parts: &[Part], at: usize) -> String {
    let heading = parts[at].title.as_deref().unwrap_or("Contents");
    let mut html = format!(
        "<style>.fd-contents ol {{ list-style: none; padding: 0; }} \
         .fd-contents li {{ display: flex; justify-content: space-between; gap: 1em; margin: 0.3em 0; }} \
         .fd-contents a {{ color: inherit; text-decoration: none; }}</style>\
         <nav class=\"fd-contents\"><h1>{}</h1><ol>",
        escape(heading)
    );
    for part in parts.iter().skip(at + 1) {
        if let Some(title) = &part.title {
            let _ = write!(
                html,
                "<li><a href=\"{PART_LINK}{id}\">{}</a><span data-page-of=\"{id}\"></span></li>",
                escape(title),
                id = part.id
            );
        }
    }
    html.push_str("</ol></nav>");
    html
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `href="#part:id"` as the link the merge turns into one to that part.
fn part_links(html: &str) -> String {
    html.replace("\"#part:", &format!("\"{PART_LINK}"))
        .replace("'#part:", &format!("'{PART_LINK}"))
}

/// The parts' ids, for an error that names one that is not among them.
fn known_ids(ids: &HashSet<&str>) -> String {
    let mut known: Vec<&str> = ids.iter().copied().collect();
    known.sort_unstable();
    known.join(", ")
}

/// Every `#part:` link in `html` (already written as [`PART_LINK`]) goes to
/// a part. The merge checks the links Chromium wrote too; this says so before
/// anything is rendered.
fn check_part_links(label: &str, html: &str, ids: &HashSet<&str>) -> Result<()> {
    for (at, _) in html.match_indices(PART_LINK) {
        let rest = &html[at + PART_LINK.len()..];
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(rest.len());
        let id = &rest[..end];
        if !ids.contains(id) {
            return Err(Error::invalid(format!(
                "{BUILD}: {label}: a link goes to `#part:{id}`, and no part has that id; the \
                 parts' ids are {}",
                known_ids(ids)
            )));
        }
    }
    Ok(())
}

/// Every `data-page-of` in `html` names a part.
fn check_page_of(label: &str, html: &str, ids: &HashSet<&str>) -> Result<()> {
    for (at, _) in html.match_indices("data-page-of=") {
        let rest = &html[at + "data-page-of=".len()..];
        let Some(quote) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            continue;
        };
        let value = rest[1..].split(quote).next().unwrap_or_default();
        if !ids.contains(value) {
            return Err(Error::invalid(format!(
                "{BUILD}: {label}: data-page-of=\"{value}\" names no part; the parts' ids are {}",
                known_ids(ids)
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn plans(parts: Json) -> Vec<PartPlan> {
        serde_json::from_value(parts).unwrap()
    }

    #[test]
    fn parts_get_ids_and_labels_that_name_them() {
        let (parts, handles) = plan_parts(plans(json!([
            { "kind": "html", "html": "<p>cover</p>" },
            { "kind": "contents" },
            { "kind": "file", "id": "accounts", "title": "Accounts",
              "file": { "store": "papers", "path": "accounts.pdf" } },
        ])))
        .unwrap();
        let ids: Vec<&str> = parts.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["part-1", "part-2", "accounts"]);
        assert_eq!(parts[2].label, "part 3, \"Accounts\" (papers/accounts.pdf)");
        assert_eq!(handles.len(), 1);
        let Source::Html { html, .. } = &parts[1].source else {
            panic!()
        };
        assert!(html.contains("<h1>Contents</h1>"), "{html}");
        assert!(
            html.contains(&format!(
                "href=\"{PART_LINK}accounts\">Accounts</a><span data-page-of=\"accounts\">"
            )),
            "{html}"
        );
    }

    #[test]
    fn a_bad_or_repeated_id_is_refused_by_the_part() {
        let err = plan_parts(plans(json!([{ "kind": "html", "id": "a b" }])))
            .err()
            .unwrap();
        assert!(
            err.to_string()
                .contains("part 1: the id \"a b\" is not one"),
            "{err}"
        );
        let err = plan_parts(plans(json!([
            { "kind": "html", "id": "x" }, { "kind": "html", "id": "x", "title": "Again" },
        ])))
        .err()
        .unwrap();
        assert!(
            err.to_string()
                .contains("part 2, \"Again\": part 1 has the id \"x\" too"),
            "{err}"
        );
        let err = plan_parts(plans(json!([{ "kind": "file", "html": "<p>" }])))
            .err()
            .unwrap();
        assert!(
            err.to_string()
                .contains("`html` is not part of a file part"),
            "{err}"
        );
    }

    #[test]
    fn part_links_and_page_numbers_are_written_for_the_merge() {
        assert_eq!(
            part_links("<a href=\"#part:accounts\">x</a> <a href='#part:b'>"),
            format!("<a href=\"{PART_LINK}accounts\">x</a> <a href='{PART_LINK}b'>")
        );
        let css = page_of_css(&[("cover".to_owned(), 1), ("accounts".to_owned(), 7)]);
        assert!(
            css.contains("[data-page-of=\"accounts\"]::after { content: \"7\"; }"),
            "{css}"
        );
        let ids: HashSet<&str> = ["a", "b"].into_iter().collect();
        assert!(check_page_of("part 1", "<span data-page-of=\"b\">", &ids).is_ok());
        let err = check_page_of("part 1", "<span data-page-of='c'>", &ids).unwrap_err();
        assert!(
            err.to_string()
                .contains("part 1: data-page-of=\"c\" names no part; the parts' ids are a, b"),
            "{err}"
        );
    }
}
