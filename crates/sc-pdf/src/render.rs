//! The seam a renderer is reached through (TODO-pdf PD1.2).
//!
//! The code host's `pdf` handle (in `sc-api`) builds a [`RenderJob`] — the
//! HTML with every asset it names already read, or the application page and
//! whom it is opened as — and asks the catalog's [`PdfRenderer`] for the
//! PDF's bytes. `sc-server` supplies the renderer, over its headless browser,
//! so neither `sc-api` nor this crate knows Chromium.

use std::sync::Arc;
use std::time::Instant;

use sc_error::Result;
use sc_types::Role;
use serde_json::Value as Json;

use crate::page::PageSetup;

/// One file the HTML names by URL, read by the host from its file handle.
#[derive(Debug, Clone)]
pub struct Asset {
    /// The URL the HTML uses for it, as the `assets` option names it
    /// (`logo.png`, or an absolute URL).
    pub url: String,
    /// Where it came from, for an error (`store/path`).
    pub source: String,
    /// Its bytes.
    pub bytes: Vec<u8>,
}

/// Whom a request to an application is made as: the role the policies read,
/// and the user's fields, `None` for a visitor who is not logged in.
#[derive(Debug, Clone)]
pub struct Viewer {
    pub role: Role,
    pub user: Option<Json>,
}

/// What is rendered.
#[derive(Debug, Clone)]
pub enum RenderSource {
    /// Markup, with JavaScript off and every request answered by the host
    /// (§7.1).
    Html {
        /// The markup: a fragment, or a whole document.
        html: String,
        /// A stylesheet added after the document's own.
        css: Option<String>,
        /// The files the markup names, by URL.
        assets: Vec<Asset>,
        /// The subdomain of the application the markup's relative URLs belong
        /// to, fetched through this server's own router as `viewer`.
        app: Option<String>,
        viewer: Viewer,
    },
    /// An application's page, opened as a user with JavaScript on (§7.2).
    App {
        /// The application's subdomain.
        app: String,
        /// The path, with any query string.
        path: String,
        viewer: Viewer,
        /// A selector to wait for, as well as the page's own loading.
        wait_for: Option<String>,
    },
}

/// One render.
#[derive(Debug, Clone)]
pub struct RenderJob {
    pub source: RenderSource,
    pub page: PageSetup,
    /// The document's title and language, for a fragment's `<title>` and
    /// `lang`.
    pub title: Option<String>,
    pub lang: Option<String>,
    /// When the calling code body's time is up. A render that has not finished
    /// by then fails, and one waiting for a turn waits no longer.
    pub deadline: Instant,
}

/// Something that turns a [`RenderJob`] into a PDF's bytes — the server's
/// browser. The bytes are Chromium's own: [`finish`](crate::finish) is the
/// caller's.
#[async_trait::async_trait]
pub trait Renderer: Send + Sync {
    async fn render(&self, job: RenderJob) -> Result<Vec<u8>>;
}

/// The renderer this server has, as the catalog holds it
/// (`catalog.extension::<PdfRenderer>()`). A server with no browser puts none
/// there, and a render then says how to install one.
#[derive(Clone)]
pub struct PdfRenderer(pub Arc<dyn Renderer>);

impl std::fmt::Debug for PdfRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PdfRenderer")
    }
}
