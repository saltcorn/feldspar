//! **PDF for Feldspar** (TODO-pdf.md): what is done to a PDF's bytes once a
//! renderer has made them, and the seam a renderer is reached through.
//!
//! Two halves (decision 1): Chromium *renders*, and Rust *finishes* — this
//! crate. It knows bytes, not catalogs or stores, so it can be used from the
//! server, the `pdf-worker` child (PD2) and a test alike.
//!
//! - [`finish`]: one rendered document made repeatable and described
//!   (§6) — its creation and modification dates removed or set to the one the
//!   caller gave, its `/ID` derived from its content, its title and language
//!   written, and its pages counted.
//! - [`page_count`]: how many pages a PDF has.
//! - [`merge`] (PD2.2): parts made one pack — pages, structure trees,
//!   outlines and `#part:` links — each part mended where the corpus showed
//!   files to be broken, and cleaned of scripts, attachments and form fields
//!   (PD2.5).
//! - [`stamp`] and [`page_boxes`] (PD3): HTML rendered once for every
//!   stamped page, laid over each page as an artifact, the size it is seen at.
//! - [`seal`] (PD4.4): a PAdES signature added as an incremental update, in
//!   two steps ([`prepare_seal`], [`fill_seal`]) so the key stays in the
//!   server while a stranger's file is prepared in the worker; [`seals`]
//!   reads them back. [`Signer`] is the key and its certificate.
//! - [`inspect`] and [`sniff`] (PD2.3): what a file is, PDF or not.
//! - [`text`] and [`thumbnail`] (PD6): the text on an upload's pages, in
//!   reading order, and a picture of one page, over `hayro`.
//! - [`PdfWorker`] and [`worker_main`] (PD2.1): the same work in the
//!   `feldspar pdf-worker` child, for files strangers sent (§9).
//! - [`PageSetup`]: the `page` option (`{ size, landscape, margin }`) read into
//!   inches, which is what Chromium's `printToPDF` takes.
//! - [`Renderer`] and [`RenderJob`]: the seam (PD1.2). `sc-server` implements it
//!   over its browser and puts it on the catalog as a [`PdfRenderer`]
//!   extension, where the code host's `pdf` handle finds it.

mod archive;
mod clean;
mod der;
mod finish;
mod icc;
mod inspect;
mod merge;
mod names;
mod page;
mod pkcs12;
mod read;
mod render;
mod repair;
mod seal;
mod sniff;
mod stamp;
mod worker;

pub use clean::Cleaned;
pub use finish::{Finish, Finished, MAX_PAGES, finish, page_count, pdf_date};
pub use inspect::{Inspection, inspect};
pub use merge::{Merged, PART_LINK, Part, Placed, merge, merge_reporting, part_pages};
pub use page::{Margins, PageSetup};
pub use read::{MAX_THUMBNAIL_WIDTH, MIN_THUMBNAIL_WIDTH, PageText, Thumbnail, text, thumbnail};
pub use render::{Asset, PdfRenderer, RenderJob, RenderSource, Renderer, Viewer};
pub use seal::{
    Certificate, SealCheck, SealSpace, Signer, fill as fill_seal, pem_certificates, pem_of,
    prepare as prepare_seal, seal, seals,
};
pub use sniff::{Kind, sniff};
pub use stamp::{PageBox, page_boxes, stamp};
pub use worker::{
    Describe, Input, Job, JobFile, JobPart, MEMORY_LIMIT, MergeAnswer, MergeInput, MergeOutput,
    PdfWorker, PlacedPart, SUBCOMMAND, StampAnswer, ThumbnailAnswer, run_job, worker_main,
};
