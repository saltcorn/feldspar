//! What a file brings that a pack must not carry (TODO-pdf §8, PD2.5):
//! scripts, actions that start programs or reach out, attachments, and form
//! fields, which are flattened to what they show.
//!
//! The document's catalog — where its document-level scripts, its open action,
//! its embedded files and its form live — is not copied into a pack at all.
//! What is left is on its pages: their own actions, and their annotations.

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use crate::repair::{deref, dict, get, name, numbers};

/// What [`clean`] took out of one document.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cleaned {
    /// Scripts and actions that run something, open something or send
    /// something.
    pub scripts: usize,
    /// Attached files, and media annotations.
    pub attachments: usize,
    /// Form fields drawn into their pages.
    pub fields: usize,
}

/// The actions a pack keeps: to a place in the document, to a web address,
/// and a viewer's own commands (next page, print).
fn action_allowed(doc: &Document, action: &Dictionary) -> bool {
    match action.get(b"S").ok().and_then(name) {
        Some(b"GoTo" | b"Named") => true,
        Some(b"URI") => get(doc, action, b"URI").is_some_and(|uri| match uri {
            Object::String(uri, _) => {
                let uri = String::from_utf8_lossy(uri).trim().to_ascii_lowercase();
                ["http:", "https:", "mailto:"]
                    .iter()
                    .any(|scheme| uri.starts_with(scheme))
            }
            _ => false,
        }),
        _ => false,
    }
}

/// Annotations that carry a file or play something.
const MEDIA: &[&[u8]] = &[
    b"FileAttachment",
    b"Sound",
    b"Movie",
    b"Screen",
    b"RichMedia",
    b"3D",
];

/// The dictionary `entry` (an annotation, as `Annots` lists it) is, mutably.
fn annotation_mut<'a>(doc: &'a mut Document, entry: &Object) -> Option<&'a mut Dictionary> {
    match entry {
        Object::Reference(id) => doc.objects.get_mut(id)?.as_dict_mut().ok(),
        _ => None,
    }
}

/// Take a disallowed `A`, and any `AA`, off `target`; answer how many.
fn strip_actions(doc: &mut Document, target: ObjectId) -> usize {
    let keep = match doc.objects.get(&target).and_then(|o| o.as_dict().ok()) {
        Some(d) => d
            .get(b"A")
            .ok()
            .and_then(|a| dict(doc, a))
            .map(|action| action_allowed(doc, action)),
        None => return 0,
    };
    let Some(Object::Dictionary(d)) = doc.objects.get_mut(&target) else {
        return 0;
    };
    let mut removed = 0;
    if d.remove(b"AA").is_some() {
        removed += 1;
    }
    match keep {
        Some(false) => {
            d.remove(b"A");
            removed += 1;
        }
        Some(true) => {
            // A chain of actions after an allowed one is not followed.
            if let Ok(Object::Dictionary(action)) = d.get_mut(b"A") {
                action.remove(b"Next");
            }
        }
        None => {}
    }
    removed
}

/// A widget's appearance placed on its page: the form to draw, and the
/// matrix that puts it at the widget's rectangle.
pub(crate) struct Draw {
    pub(crate) form: ObjectId,
    pub(crate) matrix: [f64; 6],
}

/// Where `widget` is to be drawn, if it is visible and has an appearance
/// (ISO 32000 §12.5.5): the transformed bounding box of its normal appearance
/// mapped onto its rectangle.
fn widget_draw(doc: &Document, widget: &Dictionary) -> Option<Draw> {
    let flags = widget
        .get(b"F")
        .ok()
        .and_then(|f| f.as_i64().ok())
        .unwrap_or(0);
    // Hidden, or not to be shown on screen.
    if flags & (2 | 32) != 0 {
        return None;
    }
    let rect = numbers(doc, widget.get(b"Rect").ok()?, 4)?;
    let (x0, x1) = (rect[0].min(rect[2]), rect[0].max(rect[2]));
    let (y0, y1) = (rect[1].min(rect[3]), rect[1].max(rect[3]));
    let normal = get(doc, dict(doc, widget.get(b"AP").ok()?)?, b"N")?;
    let form = match normal {
        Object::Stream(_) => widget
            .get(b"AP")
            .ok()
            .and_then(|ap| dict(doc, ap))
            .and_then(|ap| ap.get(b"N").ok())
            .and_then(|n| n.as_reference().ok())?,
        Object::Dictionary(states) => {
            let state = widget.get(b"AS").ok().and_then(name)?;
            states.get(state).ok()?.as_reference().ok()?
        }
        _ => return None,
    };
    let stream = doc.objects.get(&form)?.as_stream().ok()?;
    let bbox = numbers(doc, stream.dict.get(b"BBox").ok()?, 4)?;
    let m = stream
        .dict
        .get(b"Matrix")
        .ok()
        .and_then(|m| numbers(doc, m, 6))
        .unwrap_or_else(|| vec![1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    let corners = [
        (bbox[0], bbox[1]),
        (bbox[2], bbox[1]),
        (bbox[0], bbox[3]),
        (bbox[2], bbox[3]),
    ]
    .map(|(x, y)| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]));
    let tx0 = corners.iter().map(|c| c.0).fold(f64::INFINITY, f64::min);
    let tx1 = corners
        .iter()
        .map(|c| c.0)
        .fold(f64::NEG_INFINITY, f64::max);
    let ty0 = corners.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
    let ty1 = corners
        .iter()
        .map(|c| c.1)
        .fold(f64::NEG_INFINITY, f64::max);
    let (w, h) = (tx1 - tx0, ty1 - ty0);
    if !(w > 0.0 && h > 0.0) || !(x1 > x0 && y1 > y0) {
        return None;
    }
    let (sx, sy) = ((x1 - x0) / w, (y1 - y0) / h);
    let matrix = [sx, 0.0, 0.0, sy, x0 - tx0 * sx, y0 - ty0 * sy];
    matrix
        .iter()
        .all(|n| n.is_finite())
        .then_some(Draw { form, matrix })
}

/// A number as a content stream writes one.
pub(crate) fn num(n: f64) -> String {
    let s = format!("{n:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".to_owned()
    } else {
        s.to_owned()
    }
}

/// Draw `draws` on the page `page`, over its content and marked as
/// artifacts, the page's own content wrapped so that its graphics state does
/// not reach them.
pub(crate) fn draw_on_page(doc: &mut Document, page: ObjectId, draws: &[Draw], prefix: &str) {
    let Some(page_dict) = doc.objects.get(&page).and_then(|o| o.as_dict().ok()) else {
        return;
    };
    let mut resources = page_dict
        .get(b"Resources")
        .ok()
        .and_then(|r| dict(doc, r))
        .cloned()
        .unwrap_or_default();
    let mut xobjects = resources
        .get(b"XObject")
        .ok()
        .and_then(|x| dict(doc, x))
        .cloned()
        .unwrap_or_default();
    let mut contents: Vec<Object> = match page_dict.get(b"Contents").ok() {
        Some(Object::Array(items)) => items.clone(),
        Some(single @ Object::Reference(_)) => vec![single.clone()],
        _ => Vec::new(),
    };
    let mut after = String::from("Q\n");
    let mut n = 0usize;
    for draw in draws {
        let key = loop {
            n += 1;
            let key = format!("{prefix}{n}");
            if !xobjects.has(key.as_bytes()) {
                break key;
            }
        };
        xobjects.set(key.clone(), Object::Reference(draw.form));
        let m = draw.matrix.map(num);
        after.push_str(&format!(
            "/Artifact BMC q {} {} {} {} {} {} cm /{key} Do Q EMC\n",
            m[0], m[1], m[2], m[3], m[4], m[5]
        ));
    }
    resources.set("XObject", Object::Dictionary(xobjects));
    let before = doc.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
    let after = doc.add_object(Stream::new(Dictionary::new(), after.into_bytes()));
    contents.insert(0, Object::Reference(before));
    contents.push(Object::Reference(after));
    for draw in draws {
        // An appearance stream is a form XObject, whether or not it says so.
        if let Some(Object::Stream(stream)) = doc.objects.get_mut(&draw.form) {
            stream.dict.set("Type", Object::Name(b"XObject".to_vec()));
            stream.dict.set("Subtype", Object::Name(b"Form".to_vec()));
        }
    }
    if let Some(Object::Dictionary(page)) = doc.objects.get_mut(&page) {
        page.set("Resources", Object::Dictionary(resources));
        page.set("Contents", Object::Array(contents));
    }
}

/// Clean one page: its own actions, then each annotation.
fn clean_page(doc: &mut Document, page: ObjectId, cleaned: &mut Cleaned) {
    cleaned.scripts += strip_actions(doc, page);
    let annots: Vec<Object> = match doc
        .objects
        .get(&page)
        .and_then(|o| o.as_dict().ok())
        .and_then(|p| p.get(b"Annots").ok())
        .and_then(|a| deref(doc, a))
    {
        Some(Object::Array(items)) => items.clone(),
        _ => return,
    };
    let mut kept = Vec::with_capacity(annots.len());
    let mut draws = Vec::new();
    for entry in annots {
        let Some(annot) = dict(doc, &entry) else {
            continue;
        };
        let subtype = annot
            .get(b"Subtype")
            .ok()
            .and_then(name)
            .map(<[u8]>::to_vec);
        match subtype.as_deref() {
            Some(s) if MEDIA.contains(&s) => cleaned.attachments += 1,
            Some(b"Widget") => {
                cleaned.fields += 1;
                draws.extend(widget_draw(doc, annot));
            }
            _ => {
                if let Object::Reference(id) = entry {
                    cleaned.scripts += strip_actions(doc, id);
                } else if let Some(d) = annotation_mut(doc, &entry) {
                    d.remove(b"AA");
                }
                kept.push(entry);
            }
        }
    }
    if !draws.is_empty() {
        draw_on_page(doc, page, &draws, "FdFlat");
    }
    if let Some(Object::Dictionary(p)) = doc.objects.get_mut(&page) {
        if kept.is_empty() {
            p.remove(b"Annots");
        } else {
            p.set("Annots", Object::Array(kept));
        }
    }
}

/// Count what the catalog carries that a pack leaves behind: document-level
/// scripts, an open action that runs something, and embedded files.
fn count_catalog(doc: &Document, cleaned: &mut Cleaned) {
    let Some(catalog) = doc.trailer.get(b"Root").ok().and_then(|r| dict(doc, r)) else {
        return;
    };
    if let Some(open) = catalog.get(b"OpenAction").ok().and_then(|a| dict(doc, a))
        && !action_allowed(doc, open)
    {
        cleaned.scripts += 1;
    }
    if catalog.has(b"AA") {
        cleaned.scripts += 1;
    }
    if let Some(names) = catalog.get(b"Names").ok().and_then(|n| dict(doc, n)) {
        if let Some(js) = names.get(b"JavaScript").ok().and_then(|t| dict(doc, t)) {
            cleaned.scripts += crate::names::flatten(doc, js).len().max(1);
        }
        if let Some(files) = names.get(b"EmbeddedFiles").ok().and_then(|t| dict(doc, t)) {
            cleaned.attachments += crate::names::flatten(doc, files).len();
        }
    }
}

/// Clean `pages` of `doc` for a pack: take off every action that is not a
/// link to a place or a web address, every attachment and media annotation,
/// and draw every visible form field into its page as an artifact.
pub(crate) fn clean(doc: &mut Document, pages: &[ObjectId]) -> Cleaned {
    let mut cleaned = Cleaned::default();
    count_catalog(doc, &mut cleaned);
    for page in pages {
        clean_page(doc, *page, &mut cleaned);
    }
    cleaned
}

/// Take a disallowed action off each outline item under `first`, as a link's
/// is taken off. Answers how many.
pub(crate) fn clean_outline_actions(doc: &mut Document, items: &[ObjectId]) -> usize {
    items.iter().map(|item| strip_actions(doc, *item)).sum()
}
