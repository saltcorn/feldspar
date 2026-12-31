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
//! - [`PageSetup`]: the `page` option (`{ size, landscape, margin }`) read into
//!   inches, which is what Chromium's `printToPDF` takes.
//! - [`Renderer`] and [`RenderJob`]: the seam (PD1.2). `sc-server` implements it
//!   over its browser and puts it on the catalog as a [`PdfRenderer`]
//!   extension, where the code host's `pdf` handle finds it.

mod finish;
mod page;
mod render;

pub use finish::{Finish, Finished, MAX_PAGES, finish, page_count, pdf_date};
pub use page::{Margins, PageSetup};
pub use render::{Asset, PdfRenderer, RenderJob, RenderSource, Renderer, Viewer};
