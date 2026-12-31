//! Stamps (TODO-pdf §5.2, §5.3, §8, PD3): HTML laid over each page.
//!
//! One overlay document is rendered for every stamped page of a document,
//! one section a page, each the size its page is seen at (Chromium mixes
//! sizes in one document through named `@page` rules), and [`sc_pdf::stamp`]
//! lays each of its pages over its page.
//!
//! The placeholders are filled by a generated stylesheet, so the host never
//! parses or rewrites the stamp's markup: each section sets `--fd-page` and
//! `--fd-part`, and
//!
//! - `<span data-page></span>` shows this page's number,
//! - `<span data-pages></span>` the document's pages,
//! - `<span data-part></span>` the title of the part the page is in (in
//!   `pdf.render`, the document's title),
//! - `<span data-page-of="id"></span>`, in a build, the page part `id` starts
//!   on.
//!
//! A section is `position: relative` and the page's size, so a stamp places
//! itself with `position: absolute` (`bottom: 1cm; right: 1cm`). The
//! overlay's background is transparent: what is not drawn shows the page.

use std::fmt::Write as _;
use std::time::Instant;

use sc_error::{Error, Result};
use sc_pdf::{Asset, Margins, PageBox, PageSetup, PdfRenderer, RenderJob, RenderSource, Viewer};

use super::render;

/// One page to stamp.
pub(super) struct StampPage<'a> {
    /// The stamp's markup.
    pub(super) html: &'a str,
    /// The page's number, from 1.
    pub(super) page: usize,
    /// The size it is seen at.
    pub(super) size: PageBox,
    /// The title of the part it is in.
    pub(super) part: Option<&'a str>,
}

/// Refused: a stamp that is a whole document. Its `<style>` is the place for
/// what a document's head would hold.
pub(super) fn check_stamp(call: &str, whose: &str, html: &str) -> Result<()> {
    let start = html
        .trim_start()
        .get(..9)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if start.starts_with("<!doctype") || start.starts_with("<html") {
        return Err(Error::invalid(format!(
            "{call}: {whose} is a whole document; a stamp is a fragment, laid over each page \
             (put its styles in a <style> inside it)"
        )));
    }
    Ok(())
}

/// `text` as a CSS string's content: quotes, backslashes and line ends
/// escaped, and `<` too, so it cannot end the `<style>` it is in.
fn css_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\a "),
            '\r' => {}
            '<' => out.push_str("\\3c "),
            c if c.is_control() => {
                let _ = write!(out, "\\{:x} ", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out
}

/// A length in points as CSS writes it, to a hundredth.
fn pt(n: f64) -> String {
    let s = format!("{n:.2}");
    format!("{}pt", s.trim_end_matches('0').trim_end_matches('.'))
}

/// The name of the `@page` rule for pages of `size`.
#[allow(
    clippy::cast_possible_truncation,
    reason = "a page's size in hundredths of a point, far within i64"
)]
fn page_name(size: PageBox) -> String {
    format!(
        "fd-{}x{}",
        (size.width * 100.0).round() as i64,
        (size.height * 100.0).round() as i64
    )
}

fn escape_attribute(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}

/// The overlay document for `pages` of a document of `total` pages: the
/// build's `css` first, then `extra` (the `data-page-of` stylesheet), then
/// the overlay's own rules.
pub(super) fn overlay_html(
    pages: &[StampPage<'_>],
    total: usize,
    css: Option<&str>,
    extra: &str,
    lang: Option<&str>,
) -> String {
    let mut sizes: Vec<String> = Vec::new();
    let mut style = String::new();
    for page in pages {
        let name = page_name(page.size);
        if !sizes.contains(&name) {
            let _ = writeln!(
                style,
                "@page {name} {{ size: {} {}; margin: 0; }}",
                pt(page.size.width),
                pt(page.size.height)
            );
            sizes.push(name);
        }
    }
    style.push_str(
        "html, body { margin: 0 !important; padding: 0 !important; \
         background: transparent !important; }\n\
         .fd-stamp { position: relative; overflow: hidden; box-sizing: border-box; \
         break-after: page; margin: 0; padding: 0; }\n\
         .fd-stamp:last-child { break-after: auto; }\n",
    );
    for (n, page) in pages.iter().enumerate() {
        let _ = writeln!(
            style,
            "#fd-s{n} {{ page: {}; width: {}; height: {}; --fd-page: \"{}\"; --fd-part: \"{}\"; }}",
            page_name(page.size),
            pt(page.size.width),
            pt(page.size.height),
            page.page,
            css_string(page.part.unwrap_or_default())
        );
    }
    let _ = writeln!(
        style,
        "[data-page]::after {{ content: var(--fd-page); }}\n\
         [data-pages]::after {{ content: \"{total}\"; }}\n\
         [data-part]::after {{ content: var(--fd-part); }}"
    );
    let mut html = String::from("<!DOCTYPE html><html");
    if let Some(lang) = lang {
        let _ = write!(html, " lang=\"{}\"", escape_attribute(lang));
    }
    html.push_str("><head><meta charset=\"utf-8\">");
    for sheet in [css.unwrap_or_default(), extra, &style] {
        if !sheet.is_empty() {
            let _ = write!(html, "<style>{}</style>", sheet.replace("</", "<\\/"));
        }
    }
    html.push_str("</head><body>");
    for (n, page) in pages.iter().enumerate() {
        let _ = write!(
            html,
            "<section class=\"fd-stamp\" id=\"fd-s{n}\">{}</section>",
            page.html
        );
    }
    html.push_str("</body></html>");
    html
}

/// What rendering an overlay needs, beside its pages.
pub(super) struct OverlayRender<'a> {
    pub(super) call: &'a str,
    pub(super) renderer: &'a PdfRenderer,
    pub(super) css: Option<&'a str>,
    pub(super) extra: &'a str,
    pub(super) assets: &'a [Asset],
    pub(super) lang: Option<&'a str>,
    pub(super) viewer: Viewer,
    pub(super) deadline: Instant,
    pub(super) run_timeout_ms: Option<u64>,
}

/// Render the overlay for `pages`, of a document of `total` pages.
pub(super) async fn render_overlay(
    how: OverlayRender<'_>,
    pages: &[StampPage<'_>],
    total: usize,
) -> Result<Vec<u8>> {
    let Some(first) = pages.first() else {
        return Err(Error::msg("there are no pages to stamp"));
    };
    let html = overlay_html(pages, total, how.css, how.extra, how.lang);
    let job = RenderJob {
        source: RenderSource::Html {
            html,
            css: None,
            assets: how.assets.to_vec(),
            app: None,
            viewer: how.viewer,
        },
        // The named pages set each page's size; this is the first's.
        page: PageSetup {
            width: first.size.width / 72.0,
            height: first.size.height / 72.0,
            landscape: false,
            margins: Margins::all(0.0),
        },
        title: None,
        lang: how.lang.map(str::to_owned),
        deadline: how.deadline,
    };
    render(how.renderer, job, how.run_timeout_ms)
        .await
        .map_err(|e| {
            Error::invalid(format!(
                "{}: the stamp: {}",
                how.call,
                sc_error::format_chain(&e)
            ))
        })
}

/// One document, every page stamped with `markup` and `part` as its
/// `data-part` (`pdf.render`'s stamp), then finished.
pub(super) async fn stamp_every_page(
    how: OverlayRender<'_>,
    markup: &str,
    part: Option<&str>,
    bytes: &[u8],
    finish: &sc_pdf::Finish<'_>,
) -> Result<sc_pdf::Finished> {
    let boxes = sc_pdf::page_boxes(bytes)?;
    let pages: Vec<StampPage<'_>> = boxes
        .iter()
        .enumerate()
        .map(|(n, size)| StampPage {
            html: markup,
            page: n + 1,
            size: *size,
            part,
        })
        .collect();
    let overlay = render_overlay(how, &pages, boxes.len()).await?;
    let onto: Vec<usize> = (0..boxes.len()).collect();
    sc_pdf::stamp(bytes, &overlay, &onto, finish)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_overlay_has_a_section_a_page_each_its_size() {
        let a4 = PageBox {
            width: 595.28,
            height: 841.89,
        };
        let wide = PageBox {
            width: 841.89,
            height: 595.28,
        };
        let stamp =
            "<div class=\"n\">Page <span data-page></span> of <span data-pages></span></div>";
        let pages = [
            StampPage {
                html: stamp,
                page: 1,
                size: a4,
                part: Some("Cover"),
            },
            StampPage {
                html: stamp,
                page: 2,
                size: wide,
                part: Some("Say \"hi\"\n</style>"),
            },
            StampPage {
                html: stamp,
                page: 3,
                size: a4,
                part: None,
            },
        ];
        let html = overlay_html(&pages, 3, Some(".n { color: red }"), "", Some("en-GB"));
        assert!(
            html.starts_with("<!DOCTYPE html><html lang=\"en-GB\">"),
            "{html}"
        );
        // One rule a size, not a page.
        assert_eq!(html.matches("@page fd-59528x84189 {").count(), 1, "{html}");
        assert!(html.contains("@page fd-84189x59528 { size: 841.89pt 595.28pt; margin: 0; }"));
        assert!(html.contains(
            "#fd-s1 { page: fd-84189x59528; width: 841.89pt; height: 595.28pt; --fd-page: \"2\"; \
             --fd-part: \"Say \\\"hi\\\"\\a \\3c /style>\"; }"
        ), "{html}");
        assert!(html.contains("[data-pages]::after { content: \"3\"; }"));
        assert_eq!(html.matches("<section class=\"fd-stamp\"").count(), 3);
        // The build's css comes first, so the overlay's own rules win.
        assert!(html.find(".n { color: red }").unwrap() < html.find("@page").unwrap());
        assert!(!html.contains("</style>\"")); // the title cannot end the sheet
    }

    #[test]
    fn a_stamp_that_is_a_whole_document_is_refused() {
        assert!(check_stamp("pdf.build()", "the stamp", "<p>Draft</p>").is_ok());
        let err = check_stamp("pdf.build()", "part 2's stamp", "  <!DOCTYPE html><p>")
            .unwrap_err()
            .to_string();
        assert!(err.contains("part 2's stamp is a whole document"), "{err}");
        assert!(check_stamp("x", "y", "<HTML><body>").is_err());
    }
}
