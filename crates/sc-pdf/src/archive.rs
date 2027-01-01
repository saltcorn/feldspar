//! `archival: true`: a rendered document made PDF/A-2a and PDF/UA-1
//! (TODO-pdf §8, PD4.1).
//!
//! Chromium tags what it prints, so most of the work is already done. What
//! veraPDF found missing, and what is done about it here:
//!
//! - content outside any tag (margin boxes, borders, an image with `alt=""`)
//!   is marked as an artifact, so a screen reader skips it (UA 7.1-3);
//! - a link annotation is described by its text, or failing that its address
//!   (UA 7.18.1-2, 7.18.5-2), printed, and pages with annotations say their
//!   tab order;
//! - what a list item holds besides its label goes in an `LBody` (UA 7.2-20);
//! - tags HTML has and PDF does not (`Strong`, `Em`) are mapped to standard
//!   ones (A-2a 6.7.3.4-1, UA 7.1-5);
//! - an sRGB output intent, its profile made by [`crate::icc`]
//!   (A-2 6.2.4.3-2);
//! - XMP metadata saying both conformances, with the extension schema PDF/A
//!   asks for to describe PDF/UA's property (A-2 6.6.2.1-1, 6.6.2.3.1; UA 7.1-8),
//!   and matching the information dictionary.
//!
//! Refused: a document with no tags, no title or no language, and one with an
//! image that has no `alt` — Chromium tags `<img>` without `alt` as a `Figure`
//! with no description, and `alt=""` not at all, so the two can be told apart.
//!
//! Run by [`finish`](crate::finish) before the file's `/ID` is worked out, and
//! safe to run on its own output again (a build is finished after merging, and
//! once more after stamping).

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, FixedOffset, SecondsFormat};
use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Encoding, Object, ObjectId, Stream};
use sc_error::{Error, Result};

use crate::finish::text_string;
use crate::icc;
use crate::repair::{deref, dict, get, name};

/// How deep a structure tree is followed.
const DEPTH: usize = 256;

/// The most bytes one page's content may decode to.
const CONTENT_LIMIT: usize = 64 << 20;

/// What identifies the output intent written here.
const CONDITION: &str = "sRGB IEC61966-2.1";

/// The structure types of ISO 32000-1 §14.8.4.
const STANDARD: &[&[u8]] = &[
    b"Document",
    b"Part",
    b"Art",
    b"Sect",
    b"Div",
    b"BlockQuote",
    b"Caption",
    b"TOC",
    b"TOCI",
    b"Index",
    b"NonStruct",
    b"Private",
    b"P",
    b"H",
    b"H1",
    b"H2",
    b"H3",
    b"H4",
    b"H5",
    b"H6",
    b"L",
    b"LI",
    b"Lbl",
    b"LBody",
    b"Table",
    b"TR",
    b"TH",
    b"TD",
    b"THead",
    b"TBody",
    b"TFoot",
    b"Span",
    b"Quote",
    b"Note",
    b"Reference",
    b"BibEntry",
    b"Code",
    b"Link",
    b"Annot",
    b"Ruby",
    b"RB",
    b"RT",
    b"RP",
    b"Warichu",
    b"WT",
    b"WP",
    b"Figure",
    b"Formula",
    b"Form",
];

/// The standard type a tag HTML has and PDF does not stands for.
fn standard_for(tag: &[u8]) -> &'static [u8] {
    match tag {
        b"Strong" | b"Em" | b"B" | b"I" | b"U" | b"S" | b"Small" | b"Sub" | b"Sup" | b"Mark"
        | b"Abbr" | b"Cite" | b"Dfn" | b"Kbd" | b"Samp" | b"Var" | b"Time" | b"Del" | b"Ins" => {
            b"Span"
        }
        b"Article" => b"Art",
        b"Section" | b"Aside" | b"Nav" | b"Header" | b"Footer" | b"Main" => b"Sect",
        _ => b"Div",
    }
}

/// One structure element, as the tree was walked.
struct Element {
    id: ObjectId,
    /// Its type.
    tag: Vec<u8>,
    /// The page its content is on, its own or inherited.
    page: Option<ObjectId>,
}

/// The kids of a structure element or of the tree's root, as a list.
fn kids_of(d: &Dictionary) -> Vec<Object> {
    match d.get(b"K").ok() {
        Some(Object::Array(items)) => items.clone(),
        Some(other) => vec![other.clone()],
        None => Vec::new(),
    }
}

/// Every structure element under `root`, depth first.
fn elements(doc: &Document, root: &Dictionary) -> Vec<Element> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut stack: Vec<(Object, Option<ObjectId>, usize)> = kids_of(root)
        .into_iter()
        .rev()
        .map(|k| (k, None, 0))
        .collect();
    while let Some((kid, page, depth)) = stack.pop() {
        let Object::Reference(id) = kid else { continue };
        if depth > DEPTH || !seen.insert(id) {
            continue;
        }
        let Some(element) = doc.objects.get(&id).and_then(|o| o.as_dict().ok()) else {
            continue;
        };
        let Some(tag) = element.get(b"S").ok().and_then(name) else {
            continue;
        };
        let page = element
            .get(b"Pg")
            .ok()
            .and_then(|p| p.as_reference().ok())
            .or(page);
        out.push(Element {
            id,
            tag: tag.to_vec(),
            page,
        });
        stack.extend(
            kids_of(element)
                .into_iter()
                .rev()
                .map(|k| (k, page, depth + 1)),
        );
    }
    out
}

/// Whether the element holds content of its own (a marked-content
/// sequence or an annotation), not only other elements.
fn holds_content(doc: &Document, element: &Dictionary) -> bool {
    kids_of(element).iter().any(|kid| match kid {
        Object::Integer(_) => true,
        Object::Dictionary(d) => d.has(b"MCID") || d.has(b"Obj"),
        Object::Reference(r) => doc
            .objects
            .get(r)
            .and_then(|o| o.as_dict().ok())
            .is_some_and(|d| !d.has(b"S")),
        _ => false,
    })
}

// ---------------------------------------------------------------------------
// Content

/// One page's content, with what is outside every tag marked as an artifact,
/// and the text of each of its marked-content sequences.
struct Scanned {
    /// The new content, if anything was outside a tag.
    content: Option<Vec<u8>>,
    /// The text of each marked-content id.
    texts: HashMap<i64, String>,
}

const PATH: &[&str] = &["m", "l", "c", "v", "y", "h", "re"];
/// What goes on building a path: its clip.
const CLIP: &[&str] = &["W", "W*"];
const PAINT: &[&str] = &["S", "s", "f", "F", "f*", "B", "B*", "b", "b*"];
const SHOW: &[&str] = &["Tj", "TJ", "'", "\""];

fn artifact_begin() -> Operation {
    Operation::new("BMC", vec![Object::Name(b"Artifact".to_vec())])
}

fn emc() -> Operation {
    Operation::new("EMC", Vec::new())
}

/// The text a text-showing operation shows, in `encoding`.
fn shown(op: &Operation, encoding: &Encoding<'_>, out: &mut String) {
    let decode = |bytes: &[u8], out: &mut String| {
        if let Ok(text) = Document::decode_text(encoding, bytes) {
            out.push_str(&text);
        }
    };
    match op.operator.as_str() {
        "Tj" | "'" => {
            if let Some(Object::String(s, _)) = op.operands.first() {
                decode(s, out);
            }
        }
        "\"" => {
            if let Some(Object::String(s, _)) = op.operands.get(2) {
                decode(s, out);
            }
        }
        "TJ" => {
            if let Some(Object::Array(items)) = op.operands.first() {
                for item in items {
                    match item {
                        Object::String(s, _) => decode(s, out),
                        // A wide gap is a space a renderer did not write.
                        Object::Integer(n) if *n < -250 => out.push(' '),
                        Object::Real(n) if *n < -250.0 => out.push(' '),
                        _ => {}
                    }
                }
            }
        }
        _ => {}
    }
}

/// The marked-content id a `BDC`'s properties name, inline or through the
/// page's `Properties`.
fn mcid(doc: &Document, op: &Operation, properties: Option<&Dictionary>) -> Option<i64> {
    let props = match op.operands.get(1)? {
        Object::Dictionary(d) => d,
        Object::Name(n) => dict(doc, properties?.get(n).ok()?)?,
        _ => return None,
    };
    props.get(b"MCID").ok()?.as_i64().ok()
}

fn scan_page(doc: &Document, page: ObjectId, number: usize) -> Result<Scanned> {
    let bytes = doc
        .get_page_content_with_limit(page, CONTENT_LIMIT)
        .map_err(|e| Error::invalid(format!("page {number}'s content could not be read: {e}")))?;
    let content = Content::decode(&bytes)
        .map_err(|e| Error::invalid(format!("page {number}'s content could not be read: {e}")))?;
    let resources = doc
        .objects
        .get(&page)
        .and_then(|p| p.as_dict().ok())
        .and_then(|p| get(doc, p, b"Resources"))
        .and_then(|r| r.as_dict().ok());
    let properties = resources
        .and_then(|r| get(doc, r, b"Properties"))
        .and_then(|p| p.as_dict().ok());
    let mut encodings: HashMap<Vec<u8>, Option<Encoding<'_>>> = HashMap::new();
    let fonts = doc.get_page_fonts(page).unwrap_or_default();

    let mut out: Vec<Operation> = Vec::with_capacity(content.operations.len() + 8);
    let mut texts: HashMap<i64, String> = HashMap::new();
    // The marked-content sequences open, and the id of each.
    let mut marks: Vec<Option<i64>> = Vec::new();
    let mut open = false;
    let mut open_in_text = false;
    let mut in_text = false;
    let mut changed = false;
    let mut font: Option<Vec<u8>> = None;
    // A path being built outside any tag, not yet painted.
    let mut path: Vec<Operation> = Vec::new();

    for op in content.operations {
        let operator = op.operator.as_str();
        if !path.is_empty() && !PATH.contains(&operator) && !CLIP.contains(&operator) {
            let painted = PAINT.contains(&operator);
            if painted && !open {
                out.push(artifact_begin());
                open = true;
                open_in_text = false;
                changed = true;
            }
            out.append(&mut path);
        }
        let outside = marks.is_empty();
        match operator {
            "BMC" | "BDC" => {
                if open {
                    out.push(emc());
                    open = false;
                }
                marks.push(if operator == "BDC" {
                    mcid(doc, &op, properties)
                } else {
                    None
                });
            }
            "EMC" => {
                if open {
                    out.push(emc());
                    open = false;
                }
                marks.pop();
            }
            "BT" => in_text = true,
            "ET" => {
                if open && open_in_text {
                    out.push(emc());
                    open = false;
                }
                in_text = false;
            }
            "Tf" => {
                font = op.operands.first().and_then(name).map(<[u8]>::to_vec);
            }
            _ => {}
        }
        if outside && !open {
            let draws = SHOW.contains(&operator)
                || PAINT.contains(&operator)
                || matches!(operator, "Do" | "sh" | "BI");
            if (PATH.contains(&operator) || (CLIP.contains(&operator) && !path.is_empty()))
                && !in_text
            {
                path.push(op);
                continue;
            }
            if draws {
                out.push(artifact_begin());
                open = true;
                open_in_text = in_text;
                changed = true;
            }
        }
        if SHOW.contains(&operator)
            && let Some(id) = marks.iter().rev().find_map(|m| *m)
            && let Some(font) = &font
        {
            let encoding = encodings
                .entry(font.clone())
                .or_insert_with(|| fonts.get(font).and_then(|f| f.get_font_encoding(doc).ok()));
            if let Some(encoding) = encoding {
                shown(&op, encoding, texts.entry(id).or_default());
            }
        }
        out.push(op);
    }
    out.append(&mut path);
    if open {
        out.push(emc());
    }
    let content = if changed {
        Some(Content { operations: out }.encode().map_err(|e| {
            Error::msg(format!("page {number}'s content could not be written: {e}"))
        })?)
    } else {
        None
    };
    Ok(Scanned { content, texts })
}

/// The text of the element `id` and everything under it.
fn element_text(
    doc: &Document,
    id: ObjectId,
    page: Option<ObjectId>,
    texts: &HashMap<(ObjectId, i64), String>,
    depth: usize,
    out: &mut String,
) {
    let Some(element) = doc.objects.get(&id).and_then(|o| o.as_dict().ok()) else {
        return;
    };
    if depth > DEPTH {
        return;
    }
    let page = element
        .get(b"Pg")
        .ok()
        .and_then(|p| p.as_reference().ok())
        .or(page);
    for kid in kids_of(element) {
        match kid {
            Object::Integer(n) => {
                if let Some(text) = page.and_then(|p| texts.get(&(p, n))) {
                    out.push_str(text);
                }
            }
            Object::Dictionary(d) if d.has(b"MCID") => {
                let pg = d
                    .get(b"Pg")
                    .ok()
                    .and_then(|p| p.as_reference().ok())
                    .or(page);
                if let (Some(pg), Ok(n)) = (pg, d.get(b"MCID").and_then(Object::as_i64))
                    && let Some(text) = texts.get(&(pg, n))
                {
                    out.push_str(text);
                }
            }
            Object::Reference(r) => element_text(doc, r, page, texts, depth + 1, out),
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// Metadata

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // What XML 1.0 cannot carry at all.
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

fn info_text(doc: &Document, info: Option<&Dictionary>, key: &[u8]) -> Option<String> {
    let value = deref(doc, info?.get(key).ok()?)?;
    lopdf::decode_text_string(value)
        .ok()
        .filter(|s| !s.is_empty())
}

/// The XMP packet for a document whose information dictionary is `info`.
fn xmp(doc: &Document, info: Option<&Dictionary>, date: Option<&DateTime<FixedOffset>>) -> String {
    let text = |key: &[u8]| info_text(doc, info, key).map(|t| escape(&t));
    let mut dc = String::from("<dc:format>application/pdf</dc:format>");
    if let Some(title) = text(b"Title") {
        dc.push_str(&format!(
            "<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{title}</rdf:li></rdf:Alt></dc:title>"
        ));
    }
    if let Some(author) = text(b"Author") {
        dc.push_str(&format!(
            "<dc:creator><rdf:Seq><rdf:li>{author}</rdf:li></rdf:Seq></dc:creator>"
        ));
    }
    if let Some(subject) = text(b"Subject") {
        dc.push_str(&format!(
            "<dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">{subject}</rdf:li></rdf:Alt></dc:description>"
        ));
    }
    let mut pdf = String::new();
    if let Some(producer) = text(b"Producer") {
        pdf.push_str(&format!("<pdf:Producer>{producer}</pdf:Producer>"));
    }
    if let Some(keywords) = text(b"Keywords") {
        pdf.push_str(&format!("<pdf:Keywords>{keywords}</pdf:Keywords>"));
    }
    let mut xmp = String::new();
    if let Some(creator) = text(b"Creator") {
        xmp.push_str(&format!("<xmp:CreatorTool>{creator}</xmp:CreatorTool>"));
    }
    if let Some(date) = date {
        let date = date.to_rfc3339_opts(SecondsFormat::Secs, false);
        xmp.push_str(&format!(
            "<xmp:CreateDate>{date}</xmp:CreateDate><xmp:ModifyDate>{date}</xmp:ModifyDate>"
        ));
    }
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
<rdf:Description rdf:about=\"\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\">\
<pdfaid:part>2</pdfaid:part><pdfaid:conformance>A</pdfaid:conformance></rdf:Description>\n\
<rdf:Description rdf:about=\"\" xmlns:pdfuaid=\"http://www.aiim.org/pdfua/ns/id/\">\
<pdfuaid:part>1</pdfuaid:part></rdf:Description>\n\
<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">{dc}</rdf:Description>\n\
<rdf:Description rdf:about=\"\" xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\">{pdf}</rdf:Description>\n\
<rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\">{xmp}</rdf:Description>\n\
<rdf:Description rdf:about=\"\" xmlns:pdfaExtension=\"http://www.aiim.org/pdfa/ns/extension/\" \
xmlns:pdfaSchema=\"http://www.aiim.org/pdfa/ns/schema#\" xmlns:pdfaProperty=\"http://www.aiim.org/pdfa/ns/property#\">\
<pdfaExtension:schemas><rdf:Bag><rdf:li rdf:parseType=\"Resource\">\
<pdfaSchema:schema>PDF/UA Universal Accessibility Schema</pdfaSchema:schema>\
<pdfaSchema:namespaceURI>http://www.aiim.org/pdfua/ns/id/</pdfaSchema:namespaceURI>\
<pdfaSchema:prefix>pdfuaid</pdfaSchema:prefix>\
<pdfaSchema:property><rdf:Seq><rdf:li rdf:parseType=\"Resource\">\
<pdfaProperty:name>part</pdfaProperty:name><pdfaProperty:valueType>Integer</pdfaProperty:valueType>\
<pdfaProperty:category>internal</pdfaProperty:category>\
<pdfaProperty:description>Indicates, which part of ISO 14289 standard is followed</pdfaProperty:description>\
</rdf:li></rdf:Seq></pdfaSchema:property></rdf:li></rdf:Bag></pdfaExtension:schemas></rdf:Description>\n\
</rdf:RDF>\n\
</x:xmpmeta>\n\
<?xpacket end=\"w\"?>"
    )
}

// ---------------------------------------------------------------------------
// The whole

fn catalog_id(doc: &Document) -> Result<ObjectId> {
    doc.trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .map_err(|e| Error::invalid(format!("the PDF's catalog is broken: {e}")))
}

fn catalog_mut(doc: &mut Document) -> Result<&mut Dictionary> {
    doc.catalog_mut()
        .map_err(|e| Error::invalid(format!("the PDF's catalog is broken: {e}")))
}

/// The text of each piece of marked content, by its page and id.
type Texts = HashMap<(ObjectId, i64), String>;

/// Images: described, decoration, or refused.
fn describe_figures(doc: &mut Document, all: &[Element]) -> Result<()> {
    let mut undescribed = 0usize;
    let mut regroup = Vec::new();
    for e in all.iter().filter(|e| e.tag == b"Figure") {
        let Some(d) = doc.objects.get(&e.id).and_then(|o| o.as_dict().ok()) else {
            continue;
        };
        if d.has(b"Alt") || d.has(b"ActualText") {
            continue;
        }
        if holds_content(doc, d) {
            undescribed += 1;
        } else {
            // `<figure>` around an image and its caption: only a group.
            regroup.push(e.id);
        }
    }
    if undescribed > 0 {
        return Err(Error::invalid(format!(
            "`archival` needs alt text on every image, and {undescribed} {} none: give each \
             <img> an `alt` that says what it shows, or alt=\"\" where it is only decoration",
            if undescribed == 1 {
                "image has"
            } else {
                "images have"
            }
        )));
    }
    for id in regroup {
        if let Some(Object::Dictionary(d)) = doc.objects.get_mut(&id) {
            d.set("S", Object::Name(b"Div".to_vec()));
        }
    }
    Ok(())
}

/// A list item holds a label and a body, nothing else.
fn give_items_bodies(doc: &mut Document, all: &[Element]) {
    for e in all.iter().filter(|e| e.tag == b"LI") {
        let Some(item) = doc.objects.get(&e.id).and_then(|o| o.as_dict().ok()) else {
            continue;
        };
        let kids = kids_of(item);
        let is_part = |kid: &Object| {
            matches!(kid, Object::Reference(r) if doc
                .objects
                .get(r)
                .and_then(|o| o.as_dict().ok())
                .and_then(|d| d.get(b"S").ok())
                .and_then(name)
                .is_some_and(|s| s == b"Lbl" || s == b"LBody"))
        };
        if kids.iter().all(is_part) {
            continue;
        }
        // Runs of what is not a label, each to be a body; one holding content
        // directly (which Chromium never writes) is left as it is.
        let mut runs: Vec<Result<Object, Vec<Object>>> = Vec::new();
        for kid in kids {
            if is_part(&kid) {
                runs.push(Ok(kid));
            } else if let Some(Err(run)) = runs.last_mut() {
                run.push(kid);
            } else {
                runs.push(Err(vec![kid]));
            }
        }
        let mut new_kids = Vec::new();
        for run in runs {
            match run {
                Ok(kid) => new_kids.push(kid),
                Err(run) if run.iter().all(|k| matches!(k, Object::Reference(_))) => {
                    let mut body = Dictionary::new();
                    body.set("Type", Object::Name(b"StructElem".to_vec()));
                    body.set("S", Object::Name(b"LBody".to_vec()));
                    body.set("P", Object::Reference(e.id));
                    body.set("K", Object::Array(run.clone()));
                    let body = doc.add_object(body);
                    for kid in &run {
                        if let Object::Reference(r) = kid
                            && let Some(Object::Dictionary(d)) = doc.objects.get_mut(r)
                        {
                            d.set("P", Object::Reference(body));
                        }
                    }
                    new_kids.push(Object::Reference(body));
                }
                Err(run) => new_kids.extend(run),
            }
        }
        if let Some(Object::Dictionary(item)) = doc.objects.get_mut(&e.id) {
            item.set("K", Object::Array(new_kids));
        }
    }
}

/// Tags PDF does not know, mapped to ones it does.
fn map_roles(doc: &mut Document, root_id: ObjectId, root: &Dictionary, all: &[Element]) {
    let mut role_map = get(doc, root, b"RoleMap")
        .and_then(|m| m.as_dict().ok())
        .cloned()
        .unwrap_or_default();
    let before = role_map.len();
    for e in all {
        if !STANDARD.contains(&e.tag.as_slice()) && !role_map.has(&e.tag) {
            role_map.set(e.tag.clone(), Object::Name(standard_for(&e.tag).to_vec()));
        }
    }
    if role_map.len() != before
        && let Some(Object::Dictionary(root)) = doc.objects.get_mut(&root_id)
    {
        root.set("RoleMap", Object::Dictionary(role_map));
    }
}

/// Pages: what is outside every tag made an artifact, and the text of what is
/// inside, by page and marked-content id.
fn mark_pages(doc: &mut Document) -> Result<(Vec<ObjectId>, Texts)> {
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let mut texts: HashMap<(ObjectId, i64), String> = HashMap::new();
    let mut contents = Vec::new();
    for (n, page) in pages.iter().enumerate() {
        let scanned = scan_page(doc, *page, n + 1)?;
        for (mcid, text) in scanned.texts {
            texts.insert((*page, mcid), text);
        }
        if let Some(content) = scanned.content {
            contents.push((*page, content));
        }
    }
    for (page, content) in contents {
        let mut stream = Stream::new(Dictionary::new(), content);
        let _ = stream.compress();
        let stream = doc.add_object(stream);
        if let Some(Object::Dictionary(page)) = doc.objects.get_mut(&page) {
            page.set("Contents", Object::Reference(stream));
        }
    }
    Ok((pages, texts))
}

/// Annotations: printed, described, and in the order of the structure.
fn describe_annotations(doc: &mut Document, all: &[Element], pages: &[ObjectId], texts: &Texts) {
    let mut tagged: HashMap<ObjectId, (ObjectId, Option<ObjectId>)> = HashMap::new();
    for e in all {
        if let Some(d) = doc.objects.get(&e.id).and_then(|o| o.as_dict().ok()) {
            for kid in kids_of(d) {
                if let Object::Dictionary(r) = kid
                    && let Ok(annot) = r.get(b"Obj").and_then(Object::as_reference)
                {
                    tagged.insert(annot, (e.id, e.page));
                }
            }
        }
    }
    for page in pages {
        let annots: Vec<ObjectId> = doc
            .objects
            .get(page)
            .and_then(|p| p.as_dict().ok())
            .and_then(|p| get(doc, p, b"Annots"))
            .and_then(|a| a.as_array().ok())
            .map(|a| a.iter().filter_map(|r| r.as_reference().ok()).collect())
            .unwrap_or_default();
        if annots.is_empty() {
            continue;
        }
        if let Some(Object::Dictionary(p)) = doc.objects.get_mut(page) {
            p.set("Tabs", Object::Name(b"S".to_vec()));
        }
        for id in annots {
            let Some(annot) = doc.objects.get(&id).and_then(|o| o.as_dict().ok()) else {
                continue;
            };
            let link = annot.get(b"Subtype").ok().and_then(name) == Some(b"Link");
            let description = if link && !annot.has(b"Contents") {
                let mut text = String::new();
                if let Some((element, pg)) = tagged.get(&id) {
                    element_text(doc, *element, *pg, texts, 0, &mut text);
                }
                let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                let text = if text.is_empty() {
                    get(doc, annot, b"A")
                        .and_then(|a| a.as_dict().ok())
                        .and_then(|a| get(doc, a, b"URI"))
                        .and_then(|u| u.as_str().ok())
                        .map(|u| String::from_utf8_lossy(u).into_owned())
                        .unwrap_or_else(|| "Link".to_owned())
                } else {
                    text
                };
                Some(text)
            } else {
                None
            };
            let flags = annot
                .get(b"F")
                .ok()
                .and_then(|f| f.as_i64().ok())
                .unwrap_or(0);
            // Printed; never invisible, hidden or kept off the screen.
            let flags = (flags | 4) & !(1 | 2 | 32 | 256);
            if let Some(Object::Dictionary(annot)) = doc.objects.get_mut(&id) {
                annot.set("F", Object::Integer(flags));
                if let Some(text) = description {
                    annot.set("Contents", text_string(&text));
                }
            }
        }
    }
}

/// The output intent, kept where an earlier pass wrote one.
fn add_intent(doc: &mut Document, catalog: &Dictionary) -> Result<()> {
    let has_intent = get(doc, catalog, b"OutputIntents")
        .and_then(|o| o.as_array().ok())
        .is_some_and(|a| {
            a.iter().any(|i| {
                dict(doc, i).and_then(|i| i.get(b"S").ok()).and_then(name) == Some(b"GTS_PDFA1")
            })
        });
    if !has_intent {
        let mut profile = Dictionary::new();
        profile.set("N", Object::Integer(3));
        let mut profile = Stream::new(profile, icc::srgb_profile());
        let _ = profile.compress();
        let profile = doc.add_object(profile);
        let mut intent = Dictionary::new();
        intent.set("Type", Object::Name(b"OutputIntent".to_vec()));
        intent.set("S", Object::Name(b"GTS_PDFA1".to_vec()));
        intent.set("OutputConditionIdentifier", text_string(CONDITION));
        intent.set("Info", text_string(icc::DESCRIPTION));
        intent.set("DestOutputProfile", Object::Reference(profile));
        let intent = doc.add_object(intent);
        catalog_mut(doc)?.set(
            "OutputIntents",
            Object::Array(vec![Object::Reference(intent)]),
        );
    }
    Ok(())
}

/// Make `doc` PDF/A-2a and PDF/UA-1, as the module says; `date` is the one
/// its information dictionary carries.
pub(crate) fn archive(
    doc: &mut Document,
    lang: Option<&str>,
    date: Option<&DateTime<FixedOffset>>,
) -> Result<()> {
    let catalog_id = catalog_id(doc)?;
    let catalog = doc
        .objects
        .get(&catalog_id)
        .and_then(|c| c.as_dict().ok())
        .ok_or_else(|| Error::invalid("the PDF's catalog is broken"))?
        .clone();
    let info = doc
        .trailer
        .get(b"Info")
        .ok()
        .and_then(|i| dict(doc, i))
        .cloned();
    if info_text(doc, info.as_ref(), b"Title").is_none() {
        return Err(Error::invalid(
            "`archival` needs a `title`: PDF/UA asks every document to have one",
        ));
    }
    // The caller's word, not the catalog's: Chromium writes /Lang (en-US) for
    // a page that never said its language, which would vouch for a guess.
    if !lang.is_some_and(|l| !l.trim().is_empty()) {
        return Err(Error::invalid(
            "`archival` needs a `lang` (such as \"en-GB\"): PDF/UA asks every document \
             to say its language, and a browser's default is only a guess",
        ));
    }
    let Some(root_id) = catalog
        .get(b"StructTreeRoot")
        .ok()
        .and_then(|r| r.as_reference().ok())
    else {
        return Err(Error::invalid(
            "`archival` needs a tagged document, and this one has no tags",
        ));
    };
    let root = doc
        .objects
        .get(&root_id)
        .and_then(|r| r.as_dict().ok())
        .cloned()
        .ok_or_else(|| Error::invalid("the document's structure tree is broken"))?;

    let all = elements(doc, &root);

    describe_figures(doc, &all)?;

    give_items_bodies(doc, &all);

    map_roles(doc, root_id, &root, &all);

    let (pages, texts) = mark_pages(doc)?;

    describe_annotations(doc, &all, &pages, &texts);

    add_intent(doc, &catalog)?;

    // Metadata, matching the information dictionary; written uncompressed so
    // that anything can read it.
    let packet = xmp(doc, info.as_ref(), date);
    let mut meta = Dictionary::new();
    meta.set("Type", Object::Name(b"Metadata".to_vec()));
    meta.set("Subtype", Object::Name(b"XML".to_vec()));
    let mut meta = Stream::new(meta, packet.into_bytes());
    meta.allows_compression = false;
    // The packet takes the place of the one there, under its number, so
    // archiving an archived file (a stamped pack) writes the same bytes.
    let earlier = catalog_mut(doc)?
        .get(b"Metadata")
        .ok()
        .and_then(|m| m.as_reference().ok())
        .filter(|id| doc.objects.get(id).is_some_and(|o| o.as_stream().is_ok()));
    let meta = match earlier {
        Some(id) => {
            doc.objects.insert(id, Object::Stream(meta));
            id
        }
        None => doc.add_object(meta),
    };
    {
        let catalog = catalog_mut(doc)?;
        catalog.set("Metadata", Object::Reference(meta));
        let mut mark = Dictionary::new();
        mark.set("Marked", true);
        catalog.set("MarkInfo", Object::Dictionary(mark));
    }
    // The comment after the header, of bytes above 127, that says the file is
    // binary.
    if doc.binary_mark.len() < 4 || doc.binary_mark.iter().any(|b| *b < 128) {
        doc.binary_mark = vec![0xe2, 0xe3, 0xcf, 0xd3];
    }
    // What the content, metadata and intent replaced.
    doc.prune_objects();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_is_escaped() {
        assert_eq!(
            escape("a < b & \"c\" >"),
            "a &lt; b &amp; &quot;c&quot; &gt;"
        );
        assert_eq!(escape("bell\u{7}"), "bell");
    }

    #[test]
    fn an_html_tag_is_mapped_to_a_standard_one() {
        assert_eq!(standard_for(b"Strong"), b"Span");
        assert_eq!(standard_for(b"Aside"), b"Sect");
        assert_eq!(standard_for(b"Whatever"), b"Div");
        for tag in [b"Span".as_slice(), b"Sect", b"Div", b"Art"] {
            assert!(STANDARD.contains(&tag));
        }
    }
}
