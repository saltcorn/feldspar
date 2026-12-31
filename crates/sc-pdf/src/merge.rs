//! Many documents made one (TODO-pdf §8, PD2.2): their pages, structure
//! trees, outlines and links, under a new catalog.
//!
//! Each part is opened and mended ([`repair`](crate::repair)), cleaned
//! ([`clean`](crate::clean)), its named destinations made explicit, and its
//! objects renumbered past the ones already taken. Then:
//!
//! - **pages** go into one flat page tree, in order;
//! - **structure**: each part's tree becomes a `Part` element under one
//!   `Document`, its `StructParents` and `StructParent` numbers moved past
//!   those of the parts before it, its `ParentTree` joined into one, its
//!   element `ID`s given the part's prefix;
//! - **outlines**: a part with a title is one closed item, its own outline
//!   nested under it; a part without one adds its own items to the top level;
//! - **links** to `https://part.invalid/<id>` go to the first page of part
//!   `<id>`.
//!
//! The catalog each part brought — its scripts, open action, form and
//! attachments — is not copied.

use std::collections::{BTreeMap, HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId, StringFormat};
use sc_error::{Error, Result};
use serde::Serialize;

use crate::clean::{Cleaned, clean, clean_outline_actions};
use crate::finish::{Finish, Finished, MAX_PAGES, finish_doc, text_string};
use crate::names::{flatten, flatten_numbers};
use crate::repair::{deref, dict, flat_pages, get, name, open};

/// The address an HTML part's `#part:<id>` link is written as before it is
/// rendered (§5.3).
pub const PART_LINK: &str = "https://part.invalid/";

/// How many outline items of one part are followed.
const OUTLINE_ITEMS: usize = 100_000;

/// How deep a structure tree or an outline is followed.
const DEPTH: usize = 256;

/// One document to merge.
#[derive(Debug, Clone, Copy)]
pub struct Part<'a> {
    /// What `#part:` links and the answer call it.
    pub id: &'a str,
    /// Its title: its bookmark, and its `Part` element's title.
    pub title: Option<&'a str>,
    /// How an error names it: ``part 4, "Accounts" (papers/accounts.pdf)``.
    pub label: &'a str,
    /// Its bytes.
    pub bytes: &'a [u8],
}

/// Where a part landed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Placed {
    /// Its id.
    pub id: String,
    /// Its title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The page it starts on, counting from 1.
    pub page: usize,
    /// How many pages it has.
    pub pages: usize,
}

/// A merged document.
#[derive(Debug, Clone)]
pub struct Merged {
    /// The document, finished.
    pub finished: Finished,
    /// Where each part landed, in order.
    pub parts: Vec<Placed>,
    /// What was taken out of the parts.
    pub cleaned: Cleaned,
    /// How each page is seen: the size a stamp for it is made at (PD3).
    pub boxes: Vec<crate::stamp::PageBox>,
}

/// The pages of each part of `parts` as a tolerant reading counts them: what
/// `data-page-of` is filled from.
pub fn part_pages(label: &str, bytes: &[u8]) -> Result<usize> {
    Ok(open(bytes, label)?.1.len())
}

// ---------------------------------------------------------------------------
// Named destinations

/// A destination as an explicit array, from what a name maps to: an array,
/// or a dictionary whose `D` is one.
fn explicit(doc: &Document, dest: &Object) -> Option<Object> {
    match deref(doc, dest)? {
        array @ Object::Array(_) => Some(array.clone()),
        Object::Dictionary(d) => match get(doc, d, b"D")? {
            array @ Object::Array(_) => Some(array.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// Every named destination of `doc`: the catalog's `Dests` (PDF 1.1) and its
/// `Names` `Dests` tree.
fn named_dests(doc: &Document) -> HashMap<Vec<u8>, Object> {
    let mut out = HashMap::new();
    let Some(catalog) = doc.trailer.get(b"Root").ok().and_then(|r| dict(doc, r)) else {
        return out;
    };
    if let Some(tree) = get(doc, catalog, b"Names")
        .and_then(|n| dict(doc, n))
        .and_then(|n| get(doc, n, b"Dests"))
        .and_then(|t| dict(doc, t))
    {
        for (key, dest) in flatten(doc, tree) {
            if let Some(dest) = explicit(doc, &dest) {
                out.entry(key).or_insert(dest);
            }
        }
    }
    if let Some(dests) = get(doc, catalog, b"Dests").and_then(|d| dict(doc, d)) {
        for (key, dest) in dests.iter() {
            if let Some(dest) = explicit(doc, dest) {
                out.entry(key.clone()).or_insert(dest);
            }
        }
    }
    out
}

/// A name or string a destination may be given as.
fn dest_name(object: &Object) -> Option<&[u8]> {
    match object {
        Object::Name(n) | Object::String(n, _) => Some(n),
        _ => None,
    }
}

/// Make the destinations of `target` (a link or an outline item) explicit:
/// its `Dest`, or its `GoTo` action's `D`. One that names nothing is removed.
fn resolve_in(target: &mut Dictionary, names: &HashMap<Vec<u8>, Object>) {
    if let Some(n) = target.get(b"Dest").ok().and_then(dest_name) {
        match names.get(n) {
            Some(dest) => target.set("Dest", dest.clone()),
            None => {
                target.remove(b"Dest");
            }
        }
    }
    if let Ok(Object::Dictionary(action)) = target.get_mut(b"A")
        && action.get(b"S").ok().and_then(name) == Some(b"GoTo")
    {
        let missing = match action.get(b"D").ok().and_then(dest_name) {
            Some(n) => match names.get(n) {
                Some(dest) => {
                    action.set("D", dest.clone());
                    false
                }
                None => true,
            },
            None => false,
        };
        if missing {
            target.remove(b"A");
        }
    }
}

/// Inline an action held elsewhere, so that [`resolve_in`] can change it
/// without changing another holder's copy.
fn inline_action(doc: &mut Document, id: ObjectId) {
    let action = doc
        .objects
        .get(&id)
        .and_then(|o| o.as_dict().ok())
        .and_then(|d| d.get(b"A").ok())
        .and_then(|a| a.as_reference().ok())
        .and_then(|r| doc.objects.get(&r))
        .cloned();
    if let (Some(action @ Object::Dictionary(_)), Some(Object::Dictionary(d))) =
        (action, doc.objects.get_mut(&id))
    {
        d.set("A", action);
    }
}

/// The ids of every annotation on `pages`, and of every outline item.
fn link_holders(doc: &Document, pages: &[ObjectId]) -> Vec<ObjectId> {
    let mut out = Vec::new();
    for page in pages {
        if let Some(Object::Array(annots)) = doc
            .objects
            .get(page)
            .and_then(|o| o.as_dict().ok())
            .and_then(|p| get(doc, p, b"Annots"))
        {
            out.extend(annots.iter().filter_map(|a| a.as_reference().ok()));
        }
    }
    out
}

/// Make every named destination on `pages` and in `outline` explicit.
fn resolve_names(doc: &mut Document, pages: &[ObjectId], outline: &[ObjectId]) {
    let names = named_dests(doc);
    let mut holders = link_holders(doc, pages);
    holders.extend_from_slice(outline);
    for id in holders {
        inline_action(doc, id);
        if let Some(Object::Dictionary(d)) = doc.objects.get_mut(&id) {
            resolve_in(d, &names);
        }
    }
}

// ---------------------------------------------------------------------------
// Outlines

/// The outline root's dictionary id, from the catalog.
fn outline_root(doc: &Document) -> Option<ObjectId> {
    let catalog = doc.trailer.get(b"Root").ok().and_then(|r| dict(doc, r))?;
    catalog.get(b"Outlines").ok()?.as_reference().ok()
}

/// The items `first` begins, as a chain of `Next`.
fn siblings(doc: &Document, first: Option<&Object>, seen: &mut HashSet<ObjectId>) -> Vec<ObjectId> {
    let mut out = Vec::new();
    let mut at = first.and_then(|f| f.as_reference().ok());
    while let Some(id) = at {
        if seen.len() >= OUTLINE_ITEMS || !seen.insert(id) {
            break;
        }
        let Some(item) = doc.objects.get(&id).and_then(|o| o.as_dict().ok()) else {
            break;
        };
        out.push(id);
        at = item.get(b"Next").ok().and_then(|n| n.as_reference().ok());
    }
    out
}

/// The top-level outline items of `doc`, and every item under them.
fn outline_items(doc: &Document) -> (Vec<ObjectId>, Vec<ObjectId>) {
    let Some(root) = outline_root(doc).and_then(|r| doc.objects.get(&r)?.as_dict().ok()) else {
        return (Vec::new(), Vec::new());
    };
    let mut seen = HashSet::new();
    let top = siblings(doc, root.get(b"First").ok(), &mut seen);
    let mut all = top.clone();
    let mut level = top.clone();
    for _ in 0..DEPTH {
        let mut next = Vec::new();
        for id in &level {
            let first = doc
                .objects
                .get(id)
                .and_then(|o| o.as_dict().ok())
                .and_then(|d| d.get(b"First").ok());
            next.extend(siblings(doc, first, &mut seen));
        }
        if next.is_empty() {
            break;
        }
        all.extend_from_slice(&next);
        level = next;
    }
    // An item whose children were not all reached keeps none of them.
    (top, all)
}

/// Give every item of `items` its `Parent`, `Prev`, `Next`, and the parent
/// its `First` and `Last`.
fn chain(doc: &mut Document, parent: ObjectId, items: &[ObjectId]) {
    for (i, id) in items.iter().enumerate() {
        if let Some(Object::Dictionary(item)) = doc.objects.get_mut(id) {
            item.set("Parent", Object::Reference(parent));
            match i.checked_sub(1).map(|p| items[p]) {
                Some(prev) => item.set("Prev", Object::Reference(prev)),
                None => {
                    item.remove(b"Prev");
                }
            }
            match items.get(i + 1) {
                Some(next) => item.set("Next", Object::Reference(*next)),
                None => {
                    item.remove(b"Next");
                }
            }
        }
    }
    if let Some(Object::Dictionary(p)) = doc.objects.get_mut(&parent) {
        match (items.first(), items.last()) {
            (Some(first), Some(last)) => {
                p.set("First", Object::Reference(*first));
                p.set("Last", Object::Reference(*last));
            }
            _ => {
                p.remove(b"First");
                p.remove(b"Last");
            }
        }
    }
}

/// An item's `Count` where it is open: how many items it shows.
fn open_count(doc: &Document, id: ObjectId) -> i64 {
    doc.objects
        .get(&id)
        .and_then(|o| o.as_dict().ok())
        .and_then(|d| d.get(b"Count").ok())
        .and_then(|c| c.as_i64().ok())
        .unwrap_or(0)
        .max(0)
}

// ---------------------------------------------------------------------------
// Structure

/// What one part brings to the structure tree, once renumbered.
#[derive(Debug, Default)]
struct Structure {
    /// The elements to put under the part's `Part` element.
    kids: Vec<ObjectId>,
    /// Its `ParentTree`, flattened.
    parents: Vec<(i64, Object)>,
    /// The first number the next part may use.
    next_key: i64,
    role_map: Dictionary,
    class_map: Dictionary,
}

/// The structure elements under `kids`, depth first.
fn elements(doc: &Document, kids: &[ObjectId]) -> Vec<ObjectId> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut stack: Vec<(ObjectId, usize)> = kids.iter().rev().map(|k| (*k, 0)).collect();
    while let Some((id, depth)) = stack.pop() {
        if depth > DEPTH || !seen.insert(id) {
            continue;
        }
        let Some(element) = doc.objects.get(&id).and_then(|o| o.as_dict().ok()) else {
            continue;
        };
        if !element.has(b"S") {
            continue;
        }
        out.push(id);
        let children: Vec<ObjectId> = match element.get(b"K").ok() {
            Some(Object::Reference(r)) => vec![*r],
            Some(Object::Array(items)) => {
                items.iter().filter_map(|i| i.as_reference().ok()).collect()
            }
            _ => Vec::new(),
        };
        stack.extend(children.into_iter().rev().map(|c| (c, depth + 1)));
    }
    out
}

/// The kids of the structure tree root `root`, a lone `Document` element
/// opened up.
fn root_kids(doc: &Document, root: &Dictionary) -> Vec<ObjectId> {
    let kids: Vec<ObjectId> = match root.get(b"K").ok() {
        Some(Object::Reference(r)) => vec![*r],
        Some(Object::Array(items)) => items.iter().filter_map(|i| i.as_reference().ok()).collect(),
        _ => Vec::new(),
    };
    if let [only] = kids.as_slice()
        && let Some(element) = doc.objects.get(only).and_then(|o| o.as_dict().ok())
        && element.get(b"S").ok().and_then(name) == Some(b"Document")
    {
        return match element.get(b"K").ok() {
            Some(Object::Reference(r)) => vec![*r],
            Some(Object::Array(items)) => {
                items.iter().filter_map(|i| i.as_reference().ok()).collect()
            }
            _ => Vec::new(),
        };
    }
    kids
}

/// Read one part's structure, its numbers moved up by `offset`, and its
/// element `ID`s given `prefix`.
fn take_structure(doc: &mut Document, pages: &[ObjectId], offset: i64, prefix: &str) -> Structure {
    let mut s = Structure {
        next_key: offset,
        ..Structure::default()
    };
    let root = doc
        .trailer
        .get(b"Root")
        .ok()
        .and_then(|r| dict(doc, r))
        .and_then(|c| get(doc, c, b"StructTreeRoot"))
        .and_then(|r| dict(doc, r))
        .cloned();
    let mut highest = -1i64;
    if let Some(root) = &root {
        s.kids = root_kids(doc, root);
        if let Some(tree) = get(doc, root, b"ParentTree").and_then(|t| dict(doc, t)) {
            s.parents = flatten_numbers(doc, tree)
                .into_iter()
                .filter(|(k, _)| *k >= 0)
                .map(|(k, v)| (k + offset, v))
                .collect();
        }
        highest = s
            .parents
            .iter()
            .map(|(k, _)| *k - offset)
            .max()
            .unwrap_or(-1);
        if let Some(next) = get(doc, root, b"ParentTreeNextKey").and_then(|n| n.as_i64().ok()) {
            highest = highest.max(next - 1);
        }
        for (key, into) in [
            (b"RoleMap".as_slice(), &mut s.role_map),
            (b"ClassMap", &mut s.class_map),
        ] {
            if let Some(map) = get(doc, root, key).and_then(|m| dict(doc, m)) {
                *into = map.clone();
            }
        }
    }
    // Numbers on pages and annotations, moved up; and the highest of them.
    let shift = |d: &mut Dictionary, key: &[u8], highest: &mut i64| {
        if let Some(n) = d.get(key).ok().and_then(|n| n.as_i64().ok()) {
            if root.is_some() {
                *highest = (*highest).max(n);
                d.set(key.to_vec(), Object::Integer(n + offset));
            } else {
                d.remove(key);
            }
        }
    };
    let annots = link_holders(doc, pages);
    for page in pages {
        if let Some(Object::Dictionary(d)) = doc.objects.get_mut(page) {
            shift(d, b"StructParents", &mut highest);
        }
    }
    for annot in annots {
        if let Some(Object::Dictionary(d)) = doc.objects.get_mut(&annot) {
            shift(d, b"StructParent", &mut highest);
        }
    }
    s.next_key = offset + highest + 1;
    // IDs, and the table headers that name them.
    let prefixed = |id: &[u8]| {
        let mut out = prefix.as_bytes().to_vec();
        out.extend_from_slice(id);
        out
    };
    for id in elements(doc, &s.kids) {
        if let Some(Object::Dictionary(element)) = doc.objects.get_mut(&id) {
            if let Ok(Object::String(own, _)) = element.get(b"ID") {
                let own = prefixed(own);
                element.set("ID", Object::String(own, StringFormat::Literal));
            }
            if let Ok(Object::Dictionary(attrs)) = element.get_mut(b"A")
                && let Ok(Object::Array(headers)) = attrs.get_mut(b"Headers")
            {
                for header in headers.iter_mut() {
                    if let Object::String(h, _) = header {
                        *h = prefixed(h);
                    }
                }
            }
        }
    }
    s
}

// ---------------------------------------------------------------------------
// Renumbering

/// Give every object of `doc` a new number from `start`, in the order of the
/// old ones, and every reference the new number. Answers the next free one.
pub(crate) fn renumber(doc: &mut Document, start: u32) -> Result<u32> {
    fn walk(object: &mut Object, map: &BTreeMap<ObjectId, ObjectId>) {
        match object {
            Object::Reference(id) => {
                *object = map
                    .get(id)
                    .map_or(Object::Null, |id| Object::Reference(*id));
            }
            Object::Array(items) => items.iter_mut().for_each(|i| walk(i, map)),
            Object::Dictionary(d) => d.iter_mut().for_each(|(_, v)| walk(v, map)),
            Object::Stream(s) => s.dict.iter_mut().for_each(|(_, v)| walk(v, map)),
            _ => {}
        }
    }
    let mut next = start;
    let mut map = BTreeMap::new();
    for id in doc.objects.keys() {
        map.insert(*id, (next, 0));
        next = next
            .checked_add(1)
            .ok_or_else(|| Error::invalid("the pack has too many objects"))?;
    }
    let objects = std::mem::take(&mut doc.objects);
    for (id, mut object) in objects {
        walk(&mut object, &map);
        if let Some(new) = map.get(&id) {
            doc.objects.insert(*new, object);
        }
    }
    for (_, value) in doc.trailer.iter_mut() {
        walk(value, &map);
    }
    doc.max_id = next.saturating_sub(1);
    Ok(next)
}

// ---------------------------------------------------------------------------
// Parts

/// One part, opened and made ready to join, its objects numbered from the
/// number given.
struct Opened {
    doc: Document,
    pages: Vec<ObjectId>,
    outline_top: Vec<ObjectId>,
    structure: Structure,
    lang: Option<Object>,
}

fn prepare(
    part: &Part<'_>,
    index: usize,
    first_id: u32,
    offset: i64,
    cleaned: &mut Cleaned,
) -> Result<(Opened, u32)> {
    let (mut doc, pages) = open(part.bytes, part.label)?;
    let c = clean(&mut doc, &pages);
    let (_, items) = outline_items(&doc);
    let outline_scripts = clean_outline_actions(&mut doc, &items);
    cleaned.scripts += c.scripts + outline_scripts;
    cleaned.attachments += c.attachments;
    cleaned.fields += c.fields;
    resolve_names(&mut doc, &pages, &items);
    let next = renumber(&mut doc, first_id)?;
    let pages = flat_pages(&doc);
    let (outline_top, _) = outline_items(&doc);
    let structure = take_structure(&mut doc, &pages, offset, &format!("p{}-", index + 1));
    let lang = doc
        .trailer
        .get(b"Root")
        .ok()
        .and_then(|r| dict(&doc, r))
        .and_then(|c| get(&doc, c, b"Lang"))
        .cloned();
    Ok((
        Opened {
            doc,
            pages,
            outline_top,
            structure,
            lang,
        },
        next,
    ))
}

/// A destination: the top of `page`.
fn top_of(page: ObjectId) -> Object {
    Object::Array(vec![
        Object::Reference(page),
        Object::Name(b"XYZ".to_vec()),
        Object::Null,
        Object::Null,
        Object::Null,
    ])
}

/// Point every link to `https://part.invalid/<id>` on `pages` at that part's
/// first page.
fn link_parts(
    doc: &mut Document,
    pages: &[ObjectId],
    firsts: &HashMap<&str, ObjectId>,
    label_of: &dyn Fn(ObjectId) -> String,
) -> Result<()> {
    for page in pages {
        for annot in link_holders(doc, std::slice::from_ref(page)) {
            let Some(Object::Dictionary(d)) = doc.objects.get_mut(&annot) else {
                continue;
            };
            let uri = match d.get(b"A") {
                Ok(Object::Dictionary(a)) if a.get(b"S").ok().and_then(name) == Some(b"URI") => {
                    match a.get(b"URI") {
                        Ok(Object::String(uri, _)) => String::from_utf8_lossy(uri).into_owned(),
                        _ => continue,
                    }
                }
                _ => continue,
            };
            let Some(id) = uri.strip_prefix(PART_LINK) else {
                continue;
            };
            let id = id.trim_end_matches('/');
            match firsts.get(id) {
                Some(first) => {
                    d.remove(b"A");
                    d.set("Dest", top_of(*first));
                }
                None => {
                    return Err(Error::invalid(format!(
                        "{}: a link goes to `#part:{id}`, and no part has that id",
                        label_of(*page)
                    )));
                }
            }
        }
    }
    Ok(())
}

/// Merge `parts`, in order, into one document, finished with `options`.
///
/// Refused, naming the part, when one is not a PDF, is encrypted, cannot be
/// read or has no pages; and when a link names a part that is not there, or
/// the whole has more than [`MAX_PAGES`] pages.
pub fn merge(parts: &[Part<'_>], options: &Finish<'_>) -> Result<Merged> {
    merge_reporting(parts, options, &mut |_| {})
}

/// The pack's structure tree, joined from its parts': one `Part` element each
/// under a `Document`.
#[derive(Default)]
struct Joined {
    part_elements: Vec<Object>,
    parents: Vec<(i64, Object)>,
    role_map: Dictionary,
    class_map: Dictionary,
}

impl Joined {
    /// Put one part's elements under a `Part` element of their own.
    fn add(
        &mut self,
        merged: &mut Document,
        document_element: ObjectId,
        title: Option<&str>,
        structure: Structure,
    ) {
        let mut element = Dictionary::new();
        element.set("Type", Object::Name(b"StructElem".to_vec()));
        element.set("S", Object::Name(b"Part".to_vec()));
        element.set("P", Object::Reference(document_element));
        if let Some(title) = title {
            element.set("T", text_string(title));
        }
        element.set(
            "K",
            Object::Array(
                structure
                    .kids
                    .iter()
                    .map(|k| Object::Reference(*k))
                    .collect(),
            ),
        );
        let element = merged.add_object(element);
        for kid in &structure.kids {
            if let Some(Object::Dictionary(k)) = merged.objects.get_mut(kid) {
                k.set("P", Object::Reference(element));
            }
        }
        self.part_elements.push(Object::Reference(element));
        self.parents.extend(structure.parents);
        for (k, v) in structure.role_map {
            if !self.role_map.has(&k) {
                self.role_map.set(k, v);
            }
        }
        for (k, v) in structure.class_map {
            if !self.class_map.has(&k) {
                self.class_map.set(k, v);
            }
        }
    }

    /// Write the `Document` element and the `StructTreeRoot` at `struct_root`.
    fn finish(
        mut self,
        merged: &mut Document,
        struct_root: ObjectId,
        document_element: ObjectId,
        offset: i64,
    ) {
        let mut document = Dictionary::new();
        document.set("Type", Object::Name(b"StructElem".to_vec()));
        document.set("S", Object::Name(b"Document".to_vec()));
        document.set("P", Object::Reference(struct_root));
        document.set("K", Object::Array(self.part_elements));
        merged
            .objects
            .insert(document_element, Object::Dictionary(document));
        self.parents.sort_by_key(|(k, _)| *k);
        let next_key = self
            .parents
            .last()
            .map_or(offset, |(k, _)| (k + 1).max(offset));
        let mut nums = Vec::with_capacity(self.parents.len() * 2);
        for (k, v) in self.parents {
            nums.push(Object::Integer(k));
            nums.push(v);
        }
        let mut parent_tree = Dictionary::new();
        parent_tree.set("Nums", Object::Array(nums));
        let parent_tree = merged.add_object(parent_tree);
        let mut root = Dictionary::new();
        root.set("Type", Object::Name(b"StructTreeRoot".to_vec()));
        root.set("K", Object::Reference(document_element));
        root.set("ParentTree", Object::Reference(parent_tree));
        root.set("ParentTreeNextKey", Object::Integer(next_key));
        if !self.role_map.is_empty() {
            root.set("RoleMap", Object::Dictionary(self.role_map));
        }
        if !self.class_map.is_empty() {
            root.set("ClassMap", Object::Dictionary(self.class_map));
        }
        if let Some(ids) = id_tree(merged, document_element) {
            let ids = merged.add_object(ids);
            root.set("IDTree", Object::Reference(ids));
        }
        merged.objects.insert(struct_root, Object::Dictionary(root));
    }
}

/// [`merge`], saying on `progress` the label of each part as it is opened:
/// the worker prints it, so that if a part crashes the parser the host can
/// say which one.
pub fn merge_reporting(
    parts: &[Part<'_>],
    options: &Finish<'_>,
    progress: &mut dyn FnMut(&str),
) -> Result<Merged> {
    if parts.is_empty() {
        return Err(Error::invalid("a pack needs at least one part"));
    }
    let mut cleaned = Cleaned::default();
    let mut merged = Document::with_version("1.7");
    let mut next_id = 1u32;
    let mut offset = 0i64;
    let mut opened = Vec::with_capacity(parts.len());
    let mut total = 0usize;
    for (index, part) in parts.iter().enumerate() {
        progress(part.label);
        let (o, next) = prepare(part, index, next_id, offset, &mut cleaned)?;
        total += o.pages.len();
        if total > MAX_PAGES {
            return Err(Error::invalid(format!(
                "{}: with it the pack has more than the {MAX_PAGES} pages one PDF may have",
                part.label
            )));
        }
        next_id = next;
        offset = o.structure.next_key;
        opened.push(o);
    }
    // The new objects, numbered after every part's.
    merged.max_id = next_id.saturating_sub(1);
    let tree = merged.new_object_id();
    let outlines = merged.new_object_id();
    let tagged = opened.iter().any(|o| !o.structure.kids.is_empty());
    let struct_root = merged.new_object_id();
    let document_element = merged.new_object_id();

    let mut kids = Vec::with_capacity(total);
    let mut placed = Vec::with_capacity(parts.len());
    let mut firsts: HashMap<&str, ObjectId> = HashMap::new();
    let mut part_of_page: HashMap<ObjectId, usize> = HashMap::new();
    let mut top_items = Vec::new();
    let mut visible = 0i64;
    let mut joined = Joined::default();
    let mut lang = None;
    for (index, (part, o)) in parts.iter().zip(opened).enumerate() {
        let Opened {
            doc,
            pages,
            outline_top,
            structure,
            lang: part_lang,
        } = o;
        lang = lang.or(part_lang);
        placed.push(Placed {
            id: part.id.to_owned(),
            title: part.title.map(str::to_owned),
            page: kids.len() + 1,
            pages: pages.len(),
        });
        let first = pages[0];
        firsts.insert(part.id, first);
        for page in &pages {
            part_of_page.insert(*page, index);
        }
        kids.extend(pages.iter().map(|p| Object::Reference(*p)));
        merged.objects.extend(doc.objects);
        for page in &pages {
            if let Some(Object::Dictionary(p)) = merged.objects.get_mut(page) {
                p.set("Parent", Object::Reference(tree));
            }
        }
        // Outline.
        match part.title {
            Some(title) => {
                let mut item = Dictionary::new();
                item.set("Title", text_string(title));
                item.set("Dest", top_of(first));
                let item = merged.add_object(item);
                let n = outline_top.len() as i64;
                chain(&mut merged, item, &outline_top);
                if n > 0
                    && let Some(Object::Dictionary(d)) = merged.objects.get_mut(&item)
                {
                    d.set("Count", Object::Integer(-n));
                }
                top_items.push(item);
                visible += 1;
            }
            None => {
                for item in &outline_top {
                    visible += 1 + open_count(&merged, *item);
                }
                top_items.extend(outline_top);
            }
        }
        if tagged {
            joined.add(&mut merged, document_element, part.title, structure);
        }
    }
    let label_of = |page: ObjectId| {
        part_of_page
            .get(&page)
            .map_or_else(|| "the pack".to_owned(), |i| parts[*i].label.to_owned())
    };
    let pages: Vec<ObjectId> = kids.iter().filter_map(|k| k.as_reference().ok()).collect();
    link_parts(&mut merged, &pages, &firsts, &label_of)?;

    let mut tree_dict = Dictionary::new();
    tree_dict.set("Type", Object::Name(b"Pages".to_vec()));
    tree_dict.set("Kids", Object::Array(kids));
    tree_dict.set("Count", Object::Integer(total as i64));
    merged.objects.insert(tree, Object::Dictionary(tree_dict));

    let mut catalog = Dictionary::new();
    catalog.set("Type", Object::Name(b"Catalog".to_vec()));
    catalog.set("Pages", Object::Reference(tree));
    if !top_items.is_empty() {
        let mut root = Dictionary::new();
        root.set("Type", Object::Name(b"Outlines".to_vec()));
        root.set("Count", Object::Integer(visible));
        merged.objects.insert(outlines, Object::Dictionary(root));
        chain(&mut merged, outlines, &top_items);
        catalog.set("Outlines", Object::Reference(outlines));
        catalog.set("PageMode", Object::Name(b"UseOutlines".to_vec()));
    }
    if tagged {
        joined.finish(&mut merged, struct_root, document_element, offset);
        catalog.set("StructTreeRoot", Object::Reference(struct_root));
        let mut mark = Dictionary::new();
        mark.set("Marked", Object::Boolean(true));
        catalog.set("MarkInfo", Object::Dictionary(mark));
    }
    if let Some(lang) = lang {
        catalog.set("Lang", lang);
    }
    let catalog = merged.add_object(catalog);
    merged.trailer = Dictionary::new();
    merged.trailer.set("Root", Object::Reference(catalog));
    merged.prune_objects();
    merged.max_id = merged.objects.keys().map(|(id, _)| *id).max().unwrap_or(0);
    let boxes = crate::stamp::doc_page_boxes(&merged);
    let finished = finish_doc(merged, options)?;
    Ok(Merged {
        finished,
        parts: placed,
        cleaned,
        boxes,
    })
}

/// The `IDTree` of the elements under `top`: a name tree of one node, its
/// names in order.
fn id_tree(doc: &Document, top: ObjectId) -> Option<Dictionary> {
    let mut ids: Vec<(Vec<u8>, ObjectId)> = elements(doc, &[top])
        .into_iter()
        .filter_map(
            |id| match doc.objects.get(&id)?.as_dict().ok()?.get(b"ID") {
                Ok(Object::String(s, _)) => Some((s.clone(), id)),
                _ => None,
            },
        )
        .collect();
    if ids.is_empty() {
        return None;
    }
    ids.sort();
    ids.dedup_by(|a, b| a.0 == b.0);
    let mut names = Vec::with_capacity(ids.len() * 2);
    for (k, id) in ids {
        names.push(Object::String(k, StringFormat::Literal));
        names.push(Object::Reference(id));
    }
    let mut tree = Dictionary::new();
    tree.set("Names", Object::Array(names));
    Some(tree)
}
