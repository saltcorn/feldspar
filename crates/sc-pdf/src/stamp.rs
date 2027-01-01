//! Stamps: HTML laid over a document's pages (TODO-pdf §8, PD3).
//!
//! The host renders one overlay document, one page per stamped page, each the
//! size the page is seen at ([`page_boxes`]). [`stamp`] makes each overlay
//! page a form XObject and draws it on its page, *after* the page's own
//! content — so a stamp shows on a scanned paper, whose page is one image —
//! marked as an artifact, so a screen reader skips it. The page's own content
//! is wrapped in `q … Q`, so its graphics state does not reach the stamp.
//!
//! A page turned by `/Rotate` is seen turned: the overlay is drawn turned the
//! other way, so the stamp reads upright on screen. A page whose crop box is
//! smaller than its media box is stamped within the crop box.

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, content::Content};
use sc_error::{Error, Result};
use serde::{Deserialize, Serialize};

use crate::clean::{Draw, draw_on_page};
use crate::finish::{Finish, Finished, finish_doc, load};
use crate::merge::renumber;
use crate::repair::{deref, dict, number, numbers};

/// The most bytes one overlay page's content may decode to.
const CONTENT_LIMIT: usize = 64 << 20;

/// How far up a page tree an inherited value is looked for.
const PARENT_LIMIT: usize = 64;

/// How a page is seen: its size once turned, in points.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PageBox {
    /// Its width as seen.
    pub width: f64,
    /// Its height as seen.
    pub height: f64,
}

/// Where a page is drawn: its crop box, and how far it is turned.
#[derive(Debug, Clone, Copy)]
struct Frame {
    x0: f64,
    y0: f64,
    width: f64,
    height: f64,
    /// Quarter turns clockwise, 0 to 3.
    turns: u8,
}

impl Frame {
    fn seen(self) -> PageBox {
        if self.turns % 2 == 1 {
            PageBox {
                width: self.height,
                height: self.width,
            }
        } else {
            PageBox {
                width: self.width,
                height: self.height,
            }
        }
    }

    /// The matrix that maps the seen page, `(0, 0)` at the bottom left of
    /// what the reader shows, onto the page's own space.
    fn upright(self) -> [f64; 6] {
        let Frame {
            x0,
            y0,
            width: w,
            height: h,
            turns,
        } = self;
        match turns {
            1 => [0.0, 1.0, -1.0, 0.0, x0 + w, y0],
            2 => [-1.0, 0.0, 0.0, -1.0, x0 + w, y0 + h],
            3 => [0.0, -1.0, 1.0, 0.0, x0, y0 + h],
            _ => [1.0, 0.0, 0.0, 1.0, x0, y0],
        }
    }
}

/// `key` of the page `id`, its own or inherited from the page tree.
fn inherited<'a>(doc: &'a Document, id: ObjectId, key: &[u8]) -> Option<&'a Object> {
    let mut node = doc.objects.get(&id).and_then(|o| o.as_dict().ok())?;
    for _ in 0..PARENT_LIMIT {
        if let Ok(value) = node.get(key) {
            return Some(value);
        }
        node = node.get(b"Parent").ok().and_then(|p| dict(doc, p))?;
    }
    None
}

/// A box (`MediaBox`, `CropBox`) of the page `id`, its corners in order.
fn page_rect(doc: &Document, id: ObjectId, key: &[u8]) -> Option<[f64; 4]> {
    let n = numbers(doc, inherited(doc, id, key)?, 4)?;
    let rect = [
        n[0].min(n[2]),
        n[1].min(n[3]),
        n[0].max(n[2]),
        n[1].max(n[3]),
    ];
    (rect.iter().all(|v| v.is_finite()) && rect[2] > rect[0] && rect[3] > rect[1]).then_some(rect)
}

/// Where the page `id` is drawn. A page with no usable media box is taken to
/// be US Letter, as a reader takes it.
fn frame(doc: &Document, id: ObjectId) -> Frame {
    let media = page_rect(doc, id, b"MediaBox").unwrap_or([0.0, 0.0, 612.0, 792.0]);
    // A crop box is clipped to the media box; one outside it is ignored.
    let rect = page_rect(doc, id, b"CropBox")
        .map(|c| {
            [
                c[0].max(media[0]),
                c[1].max(media[1]),
                c[2].min(media[2]),
                c[3].min(media[3]),
            ]
        })
        .filter(|c| c[2] > c[0] && c[3] > c[1])
        .unwrap_or(media);
    let degrees = inherited(doc, id, b"Rotate")
        .and_then(|r| deref(doc, r))
        .and_then(number)
        .filter(|d| d.fract() == 0.0 && d.abs() <= 1e9)
        .unwrap_or(0.0);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a whole number of degrees, reduced to 0..4"
    )]
    let turns = ((degrees / 90.0).floor().rem_euclid(4.0)) as u8;
    // Only quarter turns are allowed; any other angle is read as none.
    let turns = if degrees % 90.0 == 0.0 { turns } else { 0 };
    Frame {
        x0: rect[0],
        y0: rect[1],
        width: rect[2] - rect[0],
        height: rect[3] - rect[1],
        turns,
    }
}

/// How each page of `doc` is seen, in order.
pub(crate) fn doc_page_boxes(doc: &Document) -> Vec<PageBox> {
    doc.get_pages()
        .values()
        .map(|id| frame(doc, *id).seen())
        .collect()
}

/// How each page of the PDF `bytes` is seen, in order: the size a stamp for
/// it is to be made at.
pub fn page_boxes(bytes: &[u8]) -> Result<Vec<PageBox>> {
    Ok(doc_page_boxes(&load(bytes)?))
}

/// `a` then `b`: the matrix that maps a point by `a`, and the result by `b`.
fn then(a: [f64; 6], b: [f64; 6]) -> [f64; 6] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

/// The matrix that puts an overlay page of box `overlay` on a page drawn in
/// `frame`: scaled to the size the page is seen at, then turned with it.
fn placement(overlay: [f64; 4], frame: Frame) -> [f64; 6] {
    let seen = frame.seen();
    let sx = seen.width / (overlay[2] - overlay[0]);
    let sy = seen.height / (overlay[3] - overlay[1]);
    let fit = [sx, 0.0, 0.0, sy, -overlay[0] * sx, -overlay[1] * sy];
    then(fit, frame.upright())
}

/// One overlay page, made ready to draw.
struct OverlayPage {
    content: Vec<u8>,
    resources: Dictionary,
    group: Option<Object>,
    rect: [f64; 4],
}

/// The overlay's page `id`: its content without marked-content operators (its
/// structure is not carried; the whole stamp is marked an artifact), its
/// resources and its box.
fn overlay_page(doc: &Document, id: ObjectId, n: usize) -> Result<OverlayPage> {
    let raw = doc
        .get_page_content_with_limit(id, CONTENT_LIMIT)
        .map_err(|e| Error::msg(format!("stamp {n}: its content could not be read: {e}")))?;
    let mut content = Content::decode(&raw)
        .map_err(|e| Error::msg(format!("stamp {n}: its content could not be read: {e}")))?;
    content
        .operations
        .retain(|op| !matches!(op.operator.as_str(), "BDC" | "BMC" | "EMC" | "MP" | "DP"));
    let content = content
        .encode()
        .map_err(|e| Error::msg(format!("stamp {n}: its content could not be written: {e}")))?;
    let resources = inherited(doc, id, b"Resources")
        .and_then(|r| dict(doc, r))
        .cloned()
        .unwrap_or_default();
    let group = doc
        .objects
        .get(&id)
        .and_then(|o| o.as_dict().ok())
        .and_then(|p| p.get(b"Group").ok())
        .cloned();
    let rect = page_rect(doc, id, b"MediaBox")
        .ok_or_else(|| Error::msg(format!("stamp {n}: it has no size")))?;
    Ok(OverlayPage {
        content,
        resources,
        group,
        rect,
    })
}

/// Lay the pages of `overlay` over the pages `onto` of `pack` (from 0, in
/// the overlay's order), and finish the result as [`finish`](crate::finish)
/// does. The overlay must have one page for each of `onto`.
pub fn stamp(
    pack: &[u8],
    overlay: &[u8],
    onto: &[usize],
    options: &Finish<'_>,
) -> Result<Finished> {
    let mut doc = load(pack)?;
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    if let Some(bad) = onto.iter().find(|n| **n >= pages.len()) {
        return Err(Error::invalid(format!(
            "page {} cannot be stamped: the document has {} pages",
            bad + 1,
            pages.len()
        )));
    }
    let mut over = load(overlay)?;
    renumber(&mut over, doc.max_id.saturating_add(1))?;
    let over_pages: Vec<ObjectId> = over.get_pages().into_values().collect();
    if over_pages.len() != onto.len() {
        return Err(Error::msg(format!(
            "the stamps rendered as {} pages, not the {} pages to stamp; a stamp must fit on one \
             page",
            over_pages.len(),
            onto.len()
        )));
    }
    let prepared = over_pages
        .iter()
        .enumerate()
        .map(|(n, id)| overlay_page(&over, *id, n + 1))
        .collect::<Result<Vec<_>>>()?;
    // The overlay's objects come along; what the stamps do not use (its
    // catalog, page tree and structure) is pruned below.
    doc.max_id = doc.max_id.max(over.max_id);
    doc.objects.append(&mut over.objects);
    for (page, prepared) in onto.iter().zip(prepared) {
        let id = pages[*page];
        let frame = frame(&doc, id);
        let mut dict = Dictionary::new();
        dict.set("Type", Object::Name(b"XObject".to_vec()));
        dict.set("Subtype", Object::Name(b"Form".to_vec()));
        dict.set(
            "BBox",
            Object::Array(prepared.rect.iter().map(|n| Object::Real(*n)).collect()),
        );
        dict.set("Resources", Object::Dictionary(prepared.resources));
        if let Some(group) = prepared.group {
            dict.set("Group", group);
        }
        let mut stream = Stream::new(dict, prepared.content);
        // Left as it is where it does not shrink.
        let _ = stream.compress();
        let form = doc.add_object(stream);
        let matrix = placement(prepared.rect, frame);
        // Resources a page inherits are its own once it is drawn on.
        let resources = inherited(&doc, id, b"Resources").cloned();
        if let (Some(resources), Some(Object::Dictionary(page))) =
            (resources, doc.objects.get_mut(&id))
            && !page.has(b"Resources")
        {
            page.set("Resources", resources);
        }
        draw_on_page(&mut doc, id, &[Draw { form, matrix }], "FdStamp");
    }
    doc.prune_objects();
    finish_doc(doc, options)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn apply(m: [f64; 6], (x, y): (f64, f64)) -> (f64, f64) {
        (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
    }

    fn near(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
    }

    /// The seen page's top left corner lands where a reader shows the top
    /// left, whatever the turn.
    #[test]
    fn the_seen_top_left_lands_where_a_reader_shows_it() {
        let f = |turns| Frame {
            x0: 10.0,
            y0: 20.0,
            width: 600.0,
            height: 800.0,
            turns,
        };
        // Unturned: top left is (x0, y0 + h).
        let m = f(0).upright();
        assert!(near(apply(m, (0.0, 800.0)), (10.0, 820.0)));
        // A quarter turn clockwise shows the page's left edge at the top, its
        // bottom left corner at the top left.
        let m = f(1).upright();
        assert_eq!(f(1).seen().width, 800.0);
        assert!(near(apply(m, (0.0, 600.0)), (10.0, 20.0)));
        assert!(near(apply(m, (800.0, 0.0)), (610.0, 820.0)));
        // Half a turn: the top left shown is the page's bottom right.
        let m = f(2).upright();
        assert!(near(apply(m, (0.0, 800.0)), (610.0, 20.0)));
        // Three quarters: the top left shown is the page's top right.
        let m = f(3).upright();
        assert!(near(apply(m, (0.0, 600.0)), (610.0, 820.0)));
    }

    #[test]
    fn an_overlay_is_scaled_to_the_page_it_is_laid_on() {
        // Chromium rounds the size a little: 594.96 for 595.28.
        let frame = Frame {
            x0: 0.0,
            y0: 0.0,
            width: 595.28,
            height: 841.89,
            turns: 0,
        };
        let m = placement([0.0, 0.0, 594.96, 841.92], frame);
        assert!(near(apply(m, (594.96, 841.92)), (595.28, 841.89)));
        assert!(near(apply(m, (0.0, 0.0)), (0.0, 0.0)));
    }
}
