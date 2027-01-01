//! Opening a PDF somebody else made, and mending what merging needs
//! (TODO-pdf §8, PD2.2).
//!
//! The prototype's failures over the pdf.js corpus were of four kinds, and each
//! is mended here rather than refused:
//!
//! - **a page with no `Resources`**: given an empty dictionary, after what it
//!   inherits from its page tree;
//! - **a reference to an object that is not there**: read as `null`, which is
//!   what the specification says a reference to a missing object is;
//! - **no pages found**: a page tree that is broken (a cycle, a `Kids` that is
//!   not an array, a root that is not a dictionary) is walked as far as it
//!   goes, and where that finds nothing, every object whose `Type` is `Page` is
//!   a page, in the order of their numbers;
//! - **a page that cannot be read** (a damaged dictionary, an object the
//!   cross-reference table does not have): a blank page in its place;
//! - **an object of the wrong type** where a page tree expects a dictionary,
//!   an array or a stream: skipped, or replaced by what a reader assumes.
//!
//! After [`mend`] the document has one flat page tree, every page carrying
//! its own `Resources`, `MediaBox` and, where it had them, `CropBox` and
//! `Rotate`, so that its pages can be moved into another document as they are.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, LoadOptions, Object, ObjectId};
use sc_error::{Error, Result};

use crate::sniff::{Kind, pdf_header, sniff};

/// What a reader assumes for a page with no usable `MediaBox`: US Letter.
const LETTER: [i64; 4] = [0, 0, 612, 792];

/// How deep a page tree is followed.
const TREE_DEPTH: usize = 256;

/// How many references are followed to reach one object.
const DEREF_LIMIT: usize = 32;

/// Why a file could not be opened as a PDF.
#[derive(Debug)]
pub(crate) enum Unopened {
    /// It is not a PDF.
    NotPdf(Kind),
    /// It is encrypted.
    Encrypted,
    /// It says it is a PDF and cannot be read as one.
    Damaged(String),
}

impl Unopened {
    /// The end of a sentence that names the file: why it cannot be used.
    pub(crate) fn reason(&self) -> String {
        match self {
            Unopened::NotPdf(kind) => kind.refusal(),
            Unopened::Encrypted => "it is protected with a password or permissions, so it cannot \
                 be merged; ask for a copy without them, or print it to a new PDF"
                .to_owned(),
            Unopened::Damaged(why) => format!("it is damaged and could not be read ({why})"),
        }
    }
}

/// Whether the file's trailer names an encryption dictionary.
fn says_encrypted(bytes: &[u8]) -> bool {
    bytes.windows(8).any(|w| w == b"/Encrypt")
}

/// Open `bytes` as a PDF, whatever it holds. An encrypted file opens if
/// `encrypted_ok` and it has no password to open it.
pub(crate) fn load(bytes: &[u8], encrypted_ok: bool) -> std::result::Result<Document, Unopened> {
    let kind = sniff(bytes);
    if kind != Kind::Pdf {
        return Err(Unopened::NotPdf(kind));
    }
    let loaded = Document::load_mem(bytes).or_else(|first| {
        // Bytes before the header: offsets may count from it.
        match pdf_header(bytes) {
            Some(at) if at > 0 => Document::load_mem(&bytes[at..]).map_err(|_| first),
            _ => Err(first),
        }
    });
    // A cross-reference table that is wrong — offsets that miss, objects it
    // leaves out — is rebuilt by scanning the file for its objects. Kept only
    // where it does better: it cannot tell an object an update replaced from
    // the update.
    let loaded = match loaded {
        Ok(doc) if dangling(&doc) == 0 => Ok(doc),
        first => match (reconstructed(bytes), first) {
            (Some(again), Ok(doc)) if dangling(&again) < dangling(&doc) => Ok(again),
            (Some(again), Err(_)) => Ok(again),
            (_, first) => first,
        },
    };
    let mut doc = match loaded {
        Ok(doc) => doc,
        Err(_) if says_encrypted(bytes) => return Err(Unopened::Encrypted),
        Err(e) => return Err(Unopened::Damaged(e.to_string())),
    };
    if (doc.was_encrypted() || doc.is_encrypted()) && !encrypted_ok {
        return Err(Unopened::Encrypted);
    }
    // Cross-reference and object streams are how the file was stored, not
    // what it holds; writing makes its own.
    doc.objects.retain(|_, object| {
        !object
            .as_stream()
            .is_ok_and(|stream| stream.dict.has_type(b"XRef") || stream.dict.has_type(b"ObjStm"))
    });
    Ok(doc)
}

/// The file read with its cross-reference table rebuilt by scanning.
fn reconstructed(bytes: &[u8]) -> Option<Document> {
    let options = LoadOptions {
        force_reconstruct: true,
        ..LoadOptions::default()
    };
    Document::load_mem_with_options(bytes, options).ok()
}

/// How many references in `doc` go to objects it does not have.
fn dangling(doc: &Document) -> usize {
    fn walk(object: &Object, doc: &Document, found: &mut usize) {
        match object {
            Object::Reference(id) if !doc.objects.contains_key(id) => *found += 1,
            Object::Array(items) => items.iter().for_each(|item| walk(item, doc, found)),
            Object::Dictionary(dict) => dict.iter().for_each(|(_, v)| walk(v, doc, found)),
            Object::Stream(stream) => stream.dict.iter().for_each(|(_, v)| walk(v, doc, found)),
            _ => {}
        }
    }
    let mut found = 0;
    for object in doc.objects.values() {
        walk(object, doc, &mut found);
    }
    for (_, value) in doc.trailer.iter() {
        walk(value, doc, &mut found);
    }
    found
}

/// A page's `Rotate`, where it is a whole number of quarter turns.
#[allow(
    clippy::cast_possible_truncation,
    reason = "checked: a whole number well within i64"
)]
fn quarter_turns(degrees: f64) -> Option<i64> {
    (degrees.fract() == 0.0 && degrees.abs() <= 1e9 && degrees % 90.0 == 0.0)
        .then_some(degrees as i64)
}

/// The object `object` is, following references.
pub(crate) fn deref<'a>(doc: &'a Document, mut object: &'a Object) -> Option<&'a Object> {
    for _ in 0..DEREF_LIMIT {
        match object {
            Object::Reference(id) => object = doc.objects.get(id)?,
            other => return Some(other),
        }
    }
    None
}

/// The dictionary `object` is or names: a stream's own dictionary included.
pub(crate) fn dict<'a>(doc: &'a Document, object: &'a Object) -> Option<&'a Dictionary> {
    match deref(doc, object)? {
        Object::Dictionary(dict) => Some(dict),
        Object::Stream(stream) => Some(&stream.dict),
        _ => None,
    }
}

/// `key` of `dict`, followed to what it names.
pub(crate) fn get<'a>(doc: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    deref(doc, dict.get(key).ok()?)
}

/// The name `object` is.
pub(crate) fn name(object: &Object) -> Option<&[u8]> {
    match object {
        Object::Name(name) => Some(name),
        _ => None,
    }
}

/// A number, integer or real.
pub(crate) fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Integer(n) => Some(*n as f64),
        Object::Real(n) => Some(*n),
        _ => None,
    }
}

/// `count` numbers, as an array names them.
pub(crate) fn numbers(doc: &Document, object: &Object, count: usize) -> Option<Vec<f64>> {
    match deref(doc, object)? {
        Object::Array(items) if items.len() == count => items
            .iter()
            .map(|item| deref(doc, item).and_then(number))
            .collect(),
        _ => None,
    }
}

/// Read every reference to an object that is not there as `null`. Answers how
/// many there were.
fn null_dangling(doc: &mut Document) -> usize {
    fn walk(object: &mut Object, ids: &HashSet<ObjectId>, found: &mut usize) {
        match object {
            Object::Reference(id) if !ids.contains(id) => {
                *object = Object::Null;
                *found += 1;
            }
            Object::Array(items) => items.iter_mut().for_each(|item| walk(item, ids, found)),
            Object::Dictionary(dict) => dict.iter_mut().for_each(|(_, v)| walk(v, ids, found)),
            Object::Stream(stream) => stream
                .dict
                .iter_mut()
                .for_each(|(_, v)| walk(v, ids, found)),
            _ => {}
        }
    }
    let ids: HashSet<ObjectId> = doc.objects.keys().copied().collect();
    let mut found = 0;
    for object in doc.objects.values_mut() {
        walk(object, &ids, &mut found);
    }
    for (_, value) in doc.trailer.iter_mut() {
        walk(value, &ids, &mut found);
    }
    found
}

/// What a page inherits from the nodes above it.
#[derive(Debug, Clone, Default)]
struct Inherited {
    resources: Option<Object>,
    media_box: Option<Object>,
    crop_box: Option<Object>,
    rotate: Option<Object>,
}

impl Inherited {
    fn from(&self, node: &Dictionary) -> Inherited {
        let take = |key: &[u8], had: &Option<Object>| node.get(key).ok().cloned().or(had.clone());
        Inherited {
            resources: take(b"Resources", &self.resources),
            media_box: take(b"MediaBox", &self.media_box),
            crop_box: take(b"CropBox", &self.crop_box),
            rotate: take(b"Rotate", &self.rotate),
        }
    }
}

/// The pages under `id`, in order, with what each inherits.
fn walk_tree(
    doc: &Document,
    id: ObjectId,
    inherited: &Inherited,
    depth: usize,
    seen: &mut HashSet<ObjectId>,
    pages: &mut Vec<(ObjectId, Inherited)>,
) {
    if depth > TREE_DEPTH || !seen.insert(id) {
        return;
    }
    let node = match doc.objects.get(&id) {
        Some(Object::Dictionary(node)) => node,
        // A kid that could not be read (its dictionary is damaged) still
        // takes its place: a blank page, so the pages after it keep their
        // numbers.
        None if depth > 0 => {
            pages.push((id, inherited.clone()));
            return;
        }
        _ => return,
    };
    let kids = get(doc, node, b"Kids");
    let is_page = node
        .get(b"Type")
        .ok()
        .and_then(name)
        .is_some_and(|t| t == b"Page");
    match kids {
        Some(Object::Array(kids)) if !is_page => {
            let inherited = inherited.from(node);
            for kid in kids {
                if let Object::Reference(kid) = kid {
                    walk_tree(doc, *kid, &inherited, depth + 1, seen, pages);
                }
            }
        }
        _ => {
            let is_pages = node
                .get(b"Type")
                .ok()
                .and_then(name)
                .is_some_and(|t| t == b"Pages");
            if !is_pages {
                pages.push((id, inherited.clone()));
            }
        }
    }
}

/// The document's pages, in order, with what each inherits: its page tree
/// walked as far as it goes, or, where that finds none, every page object.
fn find_pages(doc: &Document) -> Vec<(ObjectId, Inherited)> {
    let mut pages = Vec::new();
    let root = doc
        .trailer
        .get(b"Root")
        .ok()
        .and_then(|root| dict(doc, root))
        .and_then(|catalog| catalog.get(b"Pages").ok());
    if let Some(Object::Reference(id)) = root {
        walk_tree(
            doc,
            *id,
            &Inherited::default(),
            0,
            &mut HashSet::new(),
            &mut pages,
        );
    }
    if pages.is_empty() {
        pages = doc
            .objects
            .iter()
            .filter(|(_, object)| {
                object
                    .as_dict()
                    .is_ok_and(|d| d.get(b"Type").ok().and_then(name) == Some(b"Page"))
            })
            .map(|(id, _)| (*id, Inherited::default()))
            .collect();
    }
    pages
}

/// How many pages a tolerant reading finds.
pub(crate) fn count_pages(doc: &Document) -> usize {
    find_pages(doc).len()
}

/// Give the page `id` everything it inherits, and what a reader assumes where
/// it has none or has the wrong kind of object.
fn mend_page(doc: &mut Document, id: ObjectId, inherited: Inherited) {
    let resources_ok = |doc: &Document, object: &Object| dict(doc, object).is_some();
    let box_ok = |doc: &Document, object: &Object| numbers(doc, object, 4).is_some();
    let contents = {
        let Some(Object::Dictionary(page)) = doc.objects.get(&id) else {
            return;
        };
        // Only references to streams, alone or in an array, are contents.
        match page.get(b"Contents").ok() {
            None => None,
            Some(Object::Reference(r)) => Some(match doc.objects.get(r) {
                Some(Object::Stream(_)) => Object::Reference(*r),
                Some(Object::Array(items)) => Object::Array(stream_refs(doc, items)),
                _ => Object::Array(Vec::new()),
            }),
            Some(Object::Array(items)) => Some(Object::Array(stream_refs(doc, items))),
            Some(_) => Some(Object::Array(Vec::new())),
        }
    };
    // A page's own value of the wrong type gives way to the one it inherits.
    let take = |doc: &Document,
                own: Option<&Object>,
                had: Option<Object>,
                ok: &dyn Fn(&Document, &Object) -> bool| {
        own.cloned()
            .filter(|o| ok(doc, o))
            .or(had.filter(|o| ok(doc, o)))
    };
    let (resources, media_box, crop_box, rotate, annots_ok) = {
        let Some(Object::Dictionary(page)) = doc.objects.get(&id) else {
            return;
        };
        (
            take(
                doc,
                page.get(b"Resources").ok(),
                inherited.resources,
                &resources_ok,
            ),
            take(
                doc,
                page.get(b"MediaBox").ok(),
                inherited.media_box,
                &box_ok,
            ),
            take(doc, page.get(b"CropBox").ok(), inherited.crop_box, &box_ok),
            page.get(b"Rotate")
                .ok()
                .cloned()
                .or(inherited.rotate)
                .and_then(|r| deref(doc, &r).and_then(number))
                .and_then(quarter_turns),
            page.get(b"Annots")
                .ok()
                .is_none_or(|a| matches!(deref(doc, a), Some(Object::Array(_)))),
        )
    };
    let Some(Object::Dictionary(page)) = doc.objects.get_mut(&id) else {
        return;
    };
    page.set("Type", Object::Name(b"Page".to_vec()));
    page.set(
        "Resources",
        resources.unwrap_or_else(|| Object::Dictionary(Dictionary::new())),
    );
    page.set(
        "MediaBox",
        media_box
            .unwrap_or_else(|| Object::Array(LETTER.iter().map(|n| Object::Integer(*n)).collect())),
    );
    match crop_box {
        Some(crop) => page.set("CropBox", crop),
        None => {
            page.remove(b"CropBox");
        }
    }
    match rotate {
        Some(r) if r.rem_euclid(360) != 0 => page.set("Rotate", Object::Integer(r.rem_euclid(360))),
        _ => {
            page.remove(b"Rotate");
        }
    }
    match contents {
        Some(contents) => page.set("Contents", contents),
        None => {
            page.remove(b"Contents");
        }
    }
    if !annots_ok {
        page.remove(b"Annots");
    }
}

/// The references to streams among `items`.
fn stream_refs(doc: &Document, items: &[Object]) -> Vec<Object> {
    items
        .iter()
        .filter(|item| match item {
            Object::Reference(r) => matches!(doc.objects.get(r), Some(Object::Stream(_))),
            _ => false,
        })
        .cloned()
        .collect()
}

/// Mend `doc` for merging (see the module's documentation) and answer its
/// pages in order. `label` names the file in an error.
pub(crate) fn mend(doc: &mut Document, label: &str) -> Result<Vec<ObjectId>> {
    let pages = find_pages(doc);
    for (id, _) in &pages {
        if !doc.objects.contains_key(id) {
            let mut blank = Dictionary::new();
            blank.set("Type", Object::Name(b"Page".to_vec()));
            doc.objects.insert(*id, Object::Dictionary(blank));
        }
    }
    null_dangling(doc);
    if pages.is_empty() {
        return Err(Error::invalid(format!(
            "{label}: no pages were found in it"
        )));
    }
    let ids: Vec<ObjectId> = pages.iter().map(|(id, _)| *id).collect();
    for (id, inherited) in pages {
        mend_page(doc, id, inherited);
    }
    // One flat page tree, under a catalog that is surely a dictionary.
    let mut tree = Dictionary::new();
    tree.set("Type", Object::Name(b"Pages".to_vec()));
    tree.set(
        "Kids",
        Object::Array(ids.iter().map(|id| Object::Reference(*id)).collect()),
    );
    tree.set("Count", Object::Integer(ids.len() as i64));
    let tree = doc.add_object(tree);
    for id in &ids {
        if let Some(Object::Dictionary(page)) = doc.objects.get_mut(id) {
            page.set("Parent", Object::Reference(tree));
        }
    }
    let catalog = match doc.trailer.get(b"Root") {
        Ok(Object::Reference(id)) if matches!(doc.objects.get(id), Some(Object::Dictionary(_))) => {
            *id
        }
        _ => {
            let mut catalog = Dictionary::new();
            catalog.set("Type", Object::Name(b"Catalog".to_vec()));
            let id = doc.add_object(catalog);
            doc.trailer.set("Root", Object::Reference(id));
            id
        }
    };
    if let Some(Object::Dictionary(catalog)) = doc.objects.get_mut(&catalog) {
        catalog.set("Pages", Object::Reference(tree));
    }
    Ok(ids)
}

/// The pages of a document [`mend`] has flattened, in order, read again (its
/// objects may have been renumbered since).
pub(crate) fn flat_pages(doc: &Document) -> Vec<ObjectId> {
    let kids = doc
        .trailer
        .get(b"Root")
        .ok()
        .and_then(|root| dict(doc, root))
        .and_then(|catalog| get(doc, catalog, b"Pages"))
        .and_then(|tree| tree.as_dict().ok())
        .and_then(|tree| tree.get(b"Kids").ok());
    match kids {
        Some(Object::Array(kids)) => kids.iter().filter_map(|k| k.as_reference().ok()).collect(),
        _ => Vec::new(),
    }
}

/// Open the file `bytes` named `label` for merging: refused, by name, when it
/// is not a PDF, is encrypted, or cannot be read; mended otherwise. Answers
/// the document and its pages.
pub(crate) fn open(bytes: &[u8], label: &str) -> Result<(Document, Vec<ObjectId>)> {
    let mut doc =
        load(bytes, false).map_err(|why| Error::invalid(format!("{label}: {}", why.reason())))?;
    let pages = mend(&mut doc, label)?;
    Ok((doc, pages))
}
