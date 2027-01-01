//! Merging, cleaning and inspecting (TODO-pdf PD2.2, PD2.3, PD2.5), over small
//! files the tests make: one for each kind of failure the pdf.js corpus showed
//! the prototype, and some made the way Chromium makes them.
//!
//! "Compare rendered pages before and after": there is no rasteriser in the
//! workspace yet (hayro comes in PD6), so a page is compared by what decides
//! what it draws — its decoded content, its resources with every reference
//! followed, and its boxes and rotation. Two pages equal by that draw the same.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, StringFormat};
use sc_pdf::{Finish, Part, inspect, merge};

// ---------------------------------------------------------------------------
// Fixtures

fn name(n: &str) -> Object {
    Object::Name(n.as_bytes().to_vec())
}

fn string(s: &str) -> Object {
    Object::String(s.as_bytes().to_vec(), StringFormat::Literal)
}

fn rect(r: [i64; 4]) -> Object {
    Object::Array(r.iter().map(|n| Object::Integer(*n)).collect())
}

fn font(doc: &mut Document) -> ObjectId {
    let mut font = Dictionary::new();
    font.set("Type", name("Font"));
    font.set("Subtype", name("Type1"));
    font.set("BaseFont", name("Helvetica"));
    doc.add_object(font)
}

fn fonts(font: ObjectId) -> Dictionary {
    let mut f = Dictionary::new();
    f.set("F1", Object::Reference(font));
    let mut resources = Dictionary::new();
    resources.set("Font", Object::Dictionary(f));
    resources
}

fn text(doc: &mut Document, text: &str) -> ObjectId {
    let content = format!("BT /F1 24 Tf 72 700 Td ({text}) Tj ET");
    doc.add_object(Stream::new(Dictionary::new(), content.into_bytes()))
}

fn page(doc: &mut Document, parent: ObjectId, contents: ObjectId) -> Dictionary {
    let _ = doc;
    let mut page = Dictionary::new();
    page.set("Type", name("Page"));
    page.set("Parent", Object::Reference(parent));
    page.set("Contents", Object::Reference(contents));
    page
}

fn catalog(doc: &mut Document, pages: ObjectId) -> ObjectId {
    let mut catalog = Dictionary::new();
    catalog.set("Type", name("Catalog"));
    catalog.set("Pages", Object::Reference(pages));
    let id = doc.add_object(catalog);
    doc.trailer.set("Root", Object::Reference(id));
    id
}

fn save(doc: &mut Document) -> Vec<u8> {
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

/// `texts.len()` pages, each showing its text, their font and size inherited
/// from the page tree; `rotate` on the tree as well.
fn simple(texts: &[&str], rotate: Option<i64>) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let tree = doc.new_object_id();
    let font = font(&mut doc);
    let mut kids = Vec::new();
    for t in texts {
        let contents = text(&mut doc, t);
        let page = page(&mut doc, tree, contents);
        kids.push(Object::Reference(doc.add_object(page)));
    }
    let mut pages = Dictionary::new();
    pages.set("Type", name("Pages"));
    pages.set("Count", Object::Integer(kids.len() as i64));
    pages.set("Kids", Object::Array(kids));
    pages.set("Resources", Object::Dictionary(fonts(font)));
    pages.set("MediaBox", rect([0, 0, 595, 842]));
    if let Some(r) = rotate {
        pages.set("Rotate", Object::Integer(r));
    }
    doc.objects.insert(tree, Object::Dictionary(pages));
    catalog(&mut doc, tree);
    save(&mut doc)
}

/// What a page draws: its decoded content, its resources with every
/// reference followed, and its boxes and rotation, inherited where the page
/// does not say.
fn fingerprint(doc: &Document, page: ObjectId) -> String {
    fn resolve(doc: &Document, object: &Object, depth: usize) -> String {
        if depth > 32 {
            return "…".to_owned();
        }
        match object {
            Object::Reference(id) => match doc.objects.get(id) {
                Some(o) => resolve(doc, o, depth + 1),
                None => "null".to_owned(),
            },
            Object::Array(items) => format!(
                "[{}]",
                items
                    .iter()
                    .map(|i| resolve(doc, i, depth + 1))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            Object::Dictionary(d) => dict(doc, d, depth),
            Object::Stream(s) => {
                let content = s
                    .decompressed_content()
                    .unwrap_or_else(|_| s.content.clone());
                let mut d = s.dict.clone();
                for k in ["Length", "Filter", "DecodeParms"] {
                    d.remove(k.as_bytes());
                }
                format!(
                    "{}stream{:?}",
                    dict(doc, &d, depth),
                    String::from_utf8_lossy(&content)
                )
            }
            other => format!("{other:?}"),
        }
    }
    fn dict(doc: &Document, d: &Dictionary, depth: usize) -> String {
        let sorted: BTreeMap<String, String> = d
            .iter()
            .map(|(k, v)| {
                (
                    String::from_utf8_lossy(k).into_owned(),
                    resolve(doc, v, depth + 1),
                )
            })
            .collect();
        format!("{sorted:?}")
    }
    let inherited = |key: &[u8]| -> String {
        let mut at = Some(page);
        for _ in 0..32 {
            let Some(id) = at else { break };
            let Some(d) = doc.objects.get(&id).and_then(|o| o.as_dict().ok()) else {
                break;
            };
            if let Ok(v) = d.get(key) {
                return resolve(doc, v, 0);
            }
            at = d.get(b"Parent").ok().and_then(|p| p.as_reference().ok());
        }
        "none".to_owned()
    };
    let content = String::from_utf8_lossy(&doc.get_page_content(page)).into_owned();
    let rotate = inherited(b"Rotate");
    let rotate = if rotate == "0" {
        "none".to_owned()
    } else {
        rotate
    };
    format!(
        "content={content:?}\nresources={}\nmedia={}\ncrop={}\nrotate={rotate}",
        inherited(b"Resources"),
        inherited(b"MediaBox"),
        inherited(b"CropBox"),
    )
}

fn fingerprints(bytes: &[u8]) -> Vec<String> {
    let doc = Document::load_mem(bytes).unwrap();
    doc.get_pages()
        .values()
        .map(|p| fingerprint(&doc, *p))
        .collect()
}

fn part<'a>(id: &'a str, title: Option<&'a str>, bytes: &'a [u8]) -> Part<'a> {
    Part {
        id,
        title,
        label: id,
        bytes,
    }
}

fn merged(parts: &[Part<'_>]) -> (sc_pdf::Merged, Document) {
    let merged = merge(parts, &Finish::default()).unwrap();
    let doc = Document::load_mem(&merged.finished.bytes).unwrap();
    (merged, doc)
}

fn catalog_of(doc: &Document) -> &Dictionary {
    doc.catalog().unwrap()
}

fn deref<'a>(doc: &'a Document, o: &'a Object) -> &'a Object {
    match o {
        Object::Reference(id) => doc.objects.get(id).unwrap(),
        o => o,
    }
}

fn get<'a>(doc: &'a Document, d: &'a Dictionary, key: &str) -> &'a Object {
    deref(doc, d.get(key.as_bytes()).unwrap())
}

// ---------------------------------------------------------------------------
// Pages

#[test]
fn merged_pages_draw_what_they_drew() {
    let a = simple(&["Alpha one", "Alpha two"], None);
    let b = simple(&["Beta"], Some(90));
    let before: Vec<String> = fingerprints(&a)
        .into_iter()
        .chain(fingerprints(&b))
        .collect();
    let (merged, doc) = merged(&[part("a", Some("A"), &a), part("b", None, &b)]);
    assert_eq!(merged.finished.pages, 3);
    assert_eq!(fingerprints(&merged.finished.bytes), before);
    assert!(before[2].contains("rotate=90"), "{}", before[2]);
    let placed: Vec<(String, usize, usize)> = merged
        .parts
        .iter()
        .map(|p| (p.id.clone(), p.page, p.pages))
        .collect();
    assert_eq!(placed, [("a".to_owned(), 1, 2), ("b".to_owned(), 3, 1)]);
    // One flat page tree under a catalog of its own.
    assert_eq!(doc.get_pages().len(), 3);
    assert!(catalog_of(&doc).get(b"AcroForm").is_err());
}

#[test]
fn the_same_parts_merge_to_the_same_bytes() {
    let a = simple(&["one"], None);
    let b = simple(&["two"], None);
    let first = merge(
        &[part("a", Some("A"), &a), part("b", Some("B"), &b)],
        &Finish::default(),
    )
    .unwrap();
    let again = merge(
        &[part("a", Some("A"), &a), part("b", Some("B"), &b)],
        &Finish::default(),
    )
    .unwrap();
    assert_eq!(first.finished.sha256, again.finished.sha256);
}

/// Missing `Resources` (11 of the corpus's 26 failures): a page with none,
/// on its own or from its tree, is given an empty dictionary and draws what
/// it drew.
#[test]
fn a_page_without_resources_is_merged() {
    let mut doc = Document::with_version("1.4");
    let tree = doc.new_object_id();
    let contents = doc.add_object(Stream::new(
        Dictionary::new(),
        b"0 0 m 100 100 l S".to_vec(),
    ));
    let p = page(&mut doc, tree, contents);
    let p = doc.add_object(p);
    let mut pages = Dictionary::new();
    pages.set("Type", name("Pages"));
    pages.set("Kids", Object::Array(vec![Object::Reference(p)]));
    pages.set("Count", Object::Integer(1));
    doc.objects.insert(tree, Object::Dictionary(pages));
    catalog(&mut doc, tree);
    let bytes = save(&mut doc);
    let good = simple(&["after"], None);
    let (merged, doc) = merged(&[part("broken", None, &bytes), part("good", None, &good)]);
    assert_eq!(merged.finished.pages, 2);
    let pages: Vec<ObjectId> = doc.get_pages().values().copied().collect();
    let first = fingerprint(&doc, pages[0]);
    assert!(first.starts_with("content=\"0 0 m 100 100 l S"), "{first}");
    assert!(first.contains("resources={}"), "{first}");
    // A reader's default size, where there was none.
    assert!(first.contains("media=[0 0 612 792]"), "{first}");
    assert_eq!(fingerprint(&doc, pages[1]), fingerprints(&good)[0]);
}

/// Missing objects (9 of 26): references to objects that are not there read
/// as `null`, as the specification says: a missing content stream draws
/// nothing, a missing font is not there, a missing annotation is dropped.
#[test]
fn references_to_missing_objects_are_merged() {
    let mut doc = Document::with_version("1.4");
    let tree = doc.new_object_id();
    let font = font(&mut doc);
    let shown = text(&mut doc, "kept");
    let gone = (900, 0);
    let mut p = page(&mut doc, tree, shown);
    p.set(
        "Contents",
        Object::Array(vec![Object::Reference(shown), Object::Reference(gone)]),
    );
    let mut res = fonts(font);
    if let Ok(Object::Dictionary(f)) = res.get_mut(b"Font") {
        f.set("F2", Object::Reference((901, 0)));
    }
    p.set("Resources", Object::Dictionary(res));
    p.set("Annots", Object::Array(vec![Object::Reference((902, 0))]));
    let p = doc.add_object(p);
    // A second page that is not there at all.
    let mut pages = Dictionary::new();
    pages.set("Type", name("Pages"));
    pages.set(
        "Kids",
        Object::Array(vec![Object::Reference(p), Object::Reference((903, 0))]),
    );
    pages.set("Count", Object::Integer(2));
    pages.set("MediaBox", rect([0, 0, 595, 842]));
    doc.objects.insert(tree, Object::Dictionary(pages));
    catalog(&mut doc, tree);
    let bytes = save(&mut doc);
    let (merged, doc) = merged(&[part("broken", None, &bytes)]);
    // The page that is not there keeps its place, blank, at the size the
    // tree gives it.
    assert_eq!(merged.finished.pages, 2);
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let print = fingerprint(&doc, pages[0]);
    assert!(
        print.starts_with("content=\"BT /F1 24 Tf 72 700 Td (kept) Tj ET\\n\""),
        "{print}"
    );
    assert!(print.contains(r#"F2\": \"Null"#), "{print}");
    assert!(print.contains("Helvetica"), "{print}");
    let blank = fingerprint(&doc, pages[1]);
    assert!(blank.starts_with("content=\"\""), "{blank}");
    assert!(blank.contains("595"), "{blank}");
}

/// A file written by hand, objects in order, with a classic cross-reference
/// table.
fn raw_pdf(objects: &[&str]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{object}\nendobj\n", i + 1).bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for at in offsets {
        out.extend(format!("{at:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .bytes(),
    );
    out
}

/// A page whose dictionary cannot be parsed (pdf.js issue 22011: a stray `)`
/// in it) is a blank page in its place, and the pages after it keep theirs.
#[test]
fn a_page_that_cannot_be_read_keeps_its_place() {
    let shown = |n: usize| {
        let content = format!("BT /F1 24 Tf 72 700 Td (page {n}) Tj ET");
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        )
    };
    let page = |contents: usize| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 9 0 R >> >> /Contents {contents} 0 R >>"
        )
    };
    let bytes = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R 5 0 R 7 0 R] /Count 3 >>",
        &page(4),
        &shown(1),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 6 0 R ) >>",
        &shown(2),
        &page(8),
        &shown(3),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ]);
    assert_eq!(inspect(&bytes).pages, Some(3));
    let (merged, doc) = merged(&[part("damaged", None, &bytes)]);
    assert_eq!(merged.finished.pages, 3);
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    assert!(fingerprint(&doc, pages[0]).contains("(page 1)"));
    assert!(fingerprint(&doc, pages[1]).starts_with("content=\"\""));
    assert!(fingerprint(&doc, pages[2]).contains("(page 3)"));
}

/// No pages found (some of the 6 others): a page tree whose root is missing,
/// or not a dictionary, or a cycle. The page objects are found by their type.
#[test]
fn a_document_whose_page_tree_is_broken_is_merged() {
    for broken in ["missing", "not a dictionary", "cycle"] {
        let mut doc = Document::with_version("1.4");
        let tree = doc.new_object_id();
        let font = font(&mut doc);
        let mut ids = Vec::new();
        for t in ["first", "second"] {
            let c = text(&mut doc, t);
            let mut p = page(&mut doc, tree, c);
            p.set("Resources", Object::Dictionary(fonts(font)));
            p.set("MediaBox", rect([0, 0, 400, 400]));
            ids.push(doc.add_object(p));
        }
        match broken {
            "missing" => {}
            "not a dictionary" => {
                doc.objects.insert(tree, Object::Integer(7));
            }
            _ => {
                let mut pages = Dictionary::new();
                pages.set("Type", name("Pages"));
                pages.set("Kids", Object::Array(vec![Object::Reference(tree)]));
                doc.objects.insert(tree, Object::Dictionary(pages));
            }
        }
        catalog(&mut doc, tree);
        let bytes = save(&mut doc);
        let (merged, doc) = merged(&[part("broken", None, &bytes)]);
        assert_eq!(merged.finished.pages, 2, "{broken}");
        let prints: Vec<String> = doc
            .get_pages()
            .values()
            .map(|p| fingerprint(&doc, *p))
            .collect();
        assert!(prints[0].contains("(first)"), "{broken}: {}", prints[0]);
        assert!(prints[1].contains("(second)"), "{broken}: {}", prints[1]);
    }
}

/// Objects of the wrong type: a kid that is a number, `Resources` that is a
/// number, `Contents` that is a dictionary, a `MediaBox` that is a string,
/// `Annots` that is a name.
#[test]
fn objects_of_the_wrong_type_are_merged() {
    let mut doc = Document::with_version("1.4");
    let tree = doc.new_object_id();
    let font = font(&mut doc);
    let good = text(&mut doc, "good");
    let mut a = page(&mut doc, tree, good);
    a.set("Resources", Object::Integer(3));
    a.set("MediaBox", string("A4"));
    a.set("Annots", name("None"));
    let a = doc.add_object(a);
    let not_stream = doc.add_object(Dictionary::new());
    let mut b = page(&mut doc, tree, not_stream);
    b.set("Resources", Object::Dictionary(fonts(font)));
    let b = doc.add_object(b);
    let mut pages = Dictionary::new();
    pages.set("Type", name("Pages"));
    pages.set(
        "Kids",
        Object::Array(vec![
            Object::Reference(a),
            Object::Integer(5),
            Object::Reference(b),
        ]),
    );
    pages.set("Count", Object::Integer(3));
    pages.set("Resources", Object::Dictionary(fonts(font)));
    pages.set("MediaBox", rect([0, 0, 300, 300]));
    doc.objects.insert(tree, Object::Dictionary(pages));
    catalog(&mut doc, tree);
    let bytes = save(&mut doc);
    let (merged, doc) = merged(&[part("broken", None, &bytes)]);
    assert_eq!(merged.finished.pages, 2);
    let pages: Vec<ObjectId> = doc.get_pages().values().copied().collect();
    let a = fingerprint(&doc, pages[0]);
    // Its own wrong `Resources` and `MediaBox` give way to the tree's.
    assert!(a.contains("Helvetica"), "{a}");
    assert!(a.contains("media=[0 0 300 300]"), "{a}");
    let b = fingerprint(&doc, pages[1]);
    assert!(b.starts_with("content=\"\""), "{b}");
}

// ---------------------------------------------------------------------------
// Structure, outlines and links

/// A tagged one-page document as Chromium makes one: a `Document` element
/// with a paragraph and a link, a `ParentTree`, an outline item to a named
/// destination, and a link to `https://part.invalid/<to>`.
fn tagged(text_shown: &str, to: &str) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let tree = doc.new_object_id();
    let page_id = doc.new_object_id();
    let font = font(&mut doc);
    let contents = doc.add_object(Stream::new(
        Dictionary::new(),
        format!("/P <</MCID 0>> BDC BT /F1 24 Tf 72 700 Td ({text_shown}) Tj ET EMC").into_bytes(),
    ));
    let mut action = Dictionary::new();
    action.set("S", name("URI"));
    action.set("URI", string(&format!("https://part.invalid/{to}")));
    let mut link = Dictionary::new();
    link.set("Type", name("Annot"));
    link.set("Subtype", name("Link"));
    link.set("Rect", rect([72, 690, 200, 720]));
    link.set("A", Object::Dictionary(action));
    link.set("StructParent", Object::Integer(1));
    link.set("P", Object::Reference(page_id));
    let link = doc.add_object(link);
    let mut p = page(&mut doc, tree, contents);
    p.set("Resources", Object::Dictionary(fonts(font)));
    p.set("MediaBox", rect([0, 0, 595, 842]));
    p.set("StructParents", Object::Integer(0));
    p.set("Annots", Object::Array(vec![Object::Reference(link)]));
    doc.objects.insert(page_id, Object::Dictionary(p));
    let mut pages = Dictionary::new();
    pages.set("Type", name("Pages"));
    pages.set("Kids", Object::Array(vec![Object::Reference(page_id)]));
    pages.set("Count", Object::Integer(1));
    doc.objects.insert(tree, Object::Dictionary(pages));

    let root = doc.new_object_id();
    let document = doc.new_object_id();
    let mut para = Dictionary::new();
    para.set("Type", name("StructElem"));
    para.set("S", name("P"));
    para.set("P", Object::Reference(document));
    para.set("Pg", Object::Reference(page_id));
    para.set("K", Object::Integer(0));
    para.set("ID", string("node1"));
    let para = doc.add_object(para);
    let mut objr = Dictionary::new();
    objr.set("Type", name("OBJR"));
    objr.set("Obj", Object::Reference(link));
    let mut link_el = Dictionary::new();
    link_el.set("Type", name("StructElem"));
    link_el.set("S", name("Link"));
    link_el.set("P", Object::Reference(document));
    link_el.set("K", Object::Dictionary(objr));
    let link_el = doc.add_object(link_el);
    let mut d = Dictionary::new();
    d.set("Type", name("StructElem"));
    d.set("S", name("Document"));
    d.set("P", Object::Reference(root));
    d.set(
        "K",
        Object::Array(vec![Object::Reference(para), Object::Reference(link_el)]),
    );
    doc.objects.insert(document, Object::Dictionary(d));
    let mut parent_tree = Dictionary::new();
    parent_tree.set(
        "Nums",
        Object::Array(vec![
            Object::Integer(0),
            Object::Array(vec![Object::Reference(para)]),
            Object::Integer(1),
            Object::Reference(link_el),
        ]),
    );
    let mut r = Dictionary::new();
    r.set("Type", name("StructTreeRoot"));
    r.set("K", Object::Reference(document));
    r.set("ParentTree", Object::Dictionary(parent_tree));
    r.set("ParentTreeNextKey", Object::Integer(2));
    doc.objects.insert(root, Object::Dictionary(r));

    let outlines = doc.new_object_id();
    let mut item = Dictionary::new();
    item.set("Title", string(&format!("Heading {text_shown}")));
    item.set("Parent", Object::Reference(outlines));
    item.set("Dest", string("intro"));
    let item = doc.add_object(item);
    let mut o = Dictionary::new();
    o.set("Type", name("Outlines"));
    o.set("First", Object::Reference(item));
    o.set("Last", Object::Reference(item));
    o.set("Count", Object::Integer(1));
    doc.objects.insert(outlines, Object::Dictionary(o));
    let mut dests = Dictionary::new();
    dests.set(
        "Names",
        Object::Array(vec![
            string("intro"),
            Object::Array(vec![
                Object::Reference(page_id),
                name("XYZ"),
                Object::Integer(0),
                Object::Integer(800),
                Object::Null,
            ]),
        ]),
    );
    let mut names = Dictionary::new();
    names.set("Dests", Object::Dictionary(dests));

    let c = catalog(&mut doc, tree);
    if let Some(Object::Dictionary(c)) = doc.objects.get_mut(&c) {
        c.set("StructTreeRoot", Object::Reference(root));
        c.set("Outlines", Object::Reference(outlines));
        c.set("Names", Object::Dictionary(names));
        c.set("Lang", string("en"));
    }
    save(&mut doc)
}

fn struct_kids<'a>(doc: &'a Document, element: &'a Dictionary) -> Vec<&'a Dictionary> {
    match element.get(b"K").unwrap() {
        Object::Array(items) => items
            .iter()
            .map(|i| deref(doc, i).as_dict().unwrap())
            .collect(),
        one => vec![deref(doc, one).as_dict().unwrap()],
    }
}

#[test]
fn structure_trees_are_joined_one_part_each() {
    let a = tagged("A", "b");
    let b = tagged("B", "a");
    let (merged, doc) = merged(&[part("a", Some("First"), &a), part("b", Some("Second"), &b)]);
    let root = get(&doc, catalog_of(&doc), "StructTreeRoot")
        .as_dict()
        .unwrap();
    let document = get(&doc, root, "K").as_dict().unwrap();
    assert_eq!(document.get(b"S").unwrap().as_name().unwrap(), b"Document");
    let parts = struct_kids(&doc, document);
    assert_eq!(parts.len(), 2);
    for (p, title) in parts.iter().zip(["First", "Second"]) {
        assert_eq!(p.get(b"S").unwrap().as_name().unwrap(), b"Part");
        assert_eq!(p.get(b"T").unwrap().as_str().unwrap(), title.as_bytes());
        // The part's own `Document` element is opened up: a paragraph and a link.
        let kids = struct_kids(&doc, p);
        let kinds: Vec<&[u8]> = kids
            .iter()
            .map(|k| k.get(b"S").unwrap().as_name().unwrap())
            .collect();
        assert_eq!(kinds, [b"P".as_slice(), b"Link"]);
    }
    // The second part's numbers come after the first's.
    let pages: Vec<ObjectId> = doc.get_pages().values().copied().collect();
    let numbers: Vec<i64> = pages
        .iter()
        .map(|p| {
            doc.get_dictionary(*p)
                .unwrap()
                .get(b"StructParents")
                .unwrap()
                .as_i64()
                .unwrap()
        })
        .collect();
    assert_eq!(numbers, [0, 2]);
    let tree = get(&doc, root, "ParentTree").as_dict().unwrap();
    let nums = tree.get(b"Nums").unwrap().as_array().unwrap();
    let keys: Vec<i64> = nums
        .iter()
        .step_by(2)
        .map(|k| k.as_i64().unwrap())
        .collect();
    assert_eq!(keys, [0, 1, 2, 3]);
    assert_eq!(root.get(b"ParentTreeNextKey").unwrap().as_i64().unwrap(), 4);
    // Page 2's marked content belongs to the second part's paragraph.
    let entry = deref(&doc, &nums[5]).as_array().unwrap();
    let para = deref(&doc, &entry[0]).as_dict().unwrap();
    let part = deref(&doc, para.get(b"P").unwrap()).as_dict().unwrap();
    assert_eq!(part.get(b"T").unwrap().as_str().unwrap(), b"Second");
    // IDs are told apart by part, and the IDTree lists both.
    assert_eq!(para.get(b"ID").unwrap().as_str().unwrap(), b"p2-node1");
    let ids = get(&doc, root, "IDTree").as_dict().unwrap();
    assert_eq!(ids.get(b"Names").unwrap().as_array().unwrap().len(), 4);
    assert!(catalog_of(&doc).get(b"MarkInfo").is_ok());
    assert_eq!(
        catalog_of(&doc).get(b"Lang").unwrap().as_str().unwrap(),
        b"en"
    );
    assert_eq!(merged.finished.pages, 2);
}

#[test]
fn outlines_nest_under_a_part_title_and_named_destinations_are_explicit() {
    let a = tagged("A", "b");
    let b = tagged("B", "a");
    let (_, doc) = merged(&[part("a", Some("First"), &a), part("b", None, &b)]);
    let pages: Vec<ObjectId> = doc.get_pages().values().copied().collect();
    let outlines = get(&doc, catalog_of(&doc), "Outlines").as_dict().unwrap();
    let first = get(&doc, outlines, "First").as_dict().unwrap();
    assert_eq!(first.get(b"Title").unwrap().as_str().unwrap(), b"First");
    // Closed, with one item under it: the part's own heading.
    assert_eq!(first.get(b"Count").unwrap().as_i64().unwrap(), -1);
    let child = get(&doc, first, "First").as_dict().unwrap();
    assert_eq!(child.get(b"Title").unwrap().as_str().unwrap(), b"Heading A");
    let dest = child.get(b"Dest").unwrap().as_array().unwrap();
    assert_eq!(dest[0].as_reference().unwrap(), pages[0]);
    // The untitled part's heading is at the top level, after the first part.
    let second = get(&doc, first, "Next").as_dict().unwrap();
    assert_eq!(
        second.get(b"Title").unwrap().as_str().unwrap(),
        b"Heading B"
    );
    let dest = second.get(b"Dest").unwrap().as_array().unwrap();
    assert_eq!(dest[0].as_reference().unwrap(), pages[1]);
    assert!(second.get(b"Next").is_err());
    assert_eq!(
        catalog_of(&doc)
            .get(b"PageMode")
            .unwrap()
            .as_name()
            .unwrap(),
        b"UseOutlines"
    );
}

#[test]
fn links_to_a_part_go_to_its_first_page() {
    let a = tagged("A", "b");
    let b = tagged("B", "a");
    let (_, doc) = merged(&[part("a", None, &a), part("b", None, &b)]);
    let pages: Vec<ObjectId> = doc.get_pages().values().copied().collect();
    for (page, to) in [(pages[0], pages[1]), (pages[1], pages[0])] {
        let annots = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap();
        let link = deref(&doc, &annots[0]).as_dict().unwrap();
        assert!(link.get(b"A").is_err());
        let dest = link.get(b"Dest").unwrap().as_array().unwrap();
        assert_eq!(dest[0].as_reference().unwrap(), to);
    }
    let alone = tagged("A", "nowhere");
    let e = merge(&[part("a", None, &alone)], &Finish::default())
        .unwrap_err()
        .to_string();
    assert!(e.contains("#part:nowhere"), "{e}");
}

// ---------------------------------------------------------------------------
// Refusals

#[test]
fn a_part_that_cannot_be_merged_is_refused_by_name() {
    let good = simple(&["ok"], None);
    let label = r#"part 2, "Accounts" (papers/accounts.docx)"#;
    let docx = b"PK\x03\x04\x14\x00\x00\x00word/document.xml".to_vec();
    for (bytes, says) in [
        (docx, "this is a Word document; save it as a PDF"),
        (Vec::new(), "the file is empty"),
        (b"\x89PNG\r\n\x1a\n....".to_vec(), "this is a PNG image"),
        (b"%PDF-1.4\ngarbage".to_vec(), "damaged"),
        (encrypted(), "protected with a password"),
    ] {
        let parts = [
            part("a", None, &good),
            Part {
                id: "b",
                title: Some("Accounts"),
                label,
                bytes: &bytes,
            },
        ];
        let e = merge(&parts, &Finish::default()).unwrap_err().to_string();
        assert!(e.contains(label), "{e}");
        assert!(e.contains(says), "{says}: {e}");
    }
}

/// A file with an encryption dictionary whose password is not empty.
fn encrypted() -> Vec<u8> {
    let mut doc = Document::load_mem(&simple(&["secret"], None)).unwrap();
    let mut enc = Dictionary::new();
    enc.set("Filter", name("Standard"));
    enc.set("V", Object::Integer(1));
    enc.set("R", Object::Integer(2));
    enc.set("O", Object::String(vec![7; 32], StringFormat::Hexadecimal));
    enc.set("U", Object::String(vec![9; 32], StringFormat::Hexadecimal));
    enc.set("P", Object::Integer(-4));
    let enc = doc.add_object(enc);
    doc.trailer.set("Encrypt", Object::Reference(enc));
    doc.trailer.set(
        "ID",
        Object::Array(vec![
            Object::String(vec![1; 16], StringFormat::Hexadecimal),
            Object::String(vec![1; 16], StringFormat::Hexadecimal),
        ]),
    );
    save(&mut doc)
}

// ---------------------------------------------------------------------------
// Cleaning (PD2.5)

/// A page with a form field, a file attachment, a link that launches a
/// program and one to a web page, a document script and an open action that
/// runs one, an embedded file and an `/AA` on the page.
fn risky() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let tree = doc.new_object_id();
    let page_id = doc.new_object_id();
    let font = font(&mut doc);
    let contents = text(&mut doc, "form");
    let mut ap_dict = Dictionary::new();
    ap_dict.set("Type", name("XObject"));
    ap_dict.set("Subtype", name("Form"));
    ap_dict.set("BBox", rect([0, 0, 100, 20]));
    ap_dict.set("Resources", Object::Dictionary(fonts(font)));
    let appearance = doc.add_object(Stream::new(
        ap_dict,
        b"BT /F1 12 Tf 2 5 Td (Jane Doe) Tj ET".to_vec(),
    ));
    let mut ap = Dictionary::new();
    ap.set("N", Object::Reference(appearance));
    let mut widget = Dictionary::new();
    widget.set("Type", name("Annot"));
    widget.set("Subtype", name("Widget"));
    widget.set("FT", name("Tx"));
    widget.set("T", string("name"));
    widget.set("Rect", rect([100, 500, 300, 540]));
    widget.set("AP", Object::Dictionary(ap));
    let widget = doc.add_object(widget);
    let mut hidden = doc.get_dictionary(widget).unwrap().clone();
    hidden.set("F", Object::Integer(2));
    let hidden = doc.add_object(hidden);
    let mut attach = Dictionary::new();
    attach.set("Type", name("Annot"));
    attach.set("Subtype", name("FileAttachment"));
    attach.set("Rect", rect([0, 0, 10, 10]));
    let attach = doc.add_object(attach);
    let link = |doc: &mut Document, action: Dictionary| {
        let mut l = Dictionary::new();
        l.set("Type", name("Annot"));
        l.set("Subtype", name("Link"));
        l.set("Rect", rect([0, 0, 10, 10]));
        l.set("A", Object::Dictionary(action));
        doc.add_object(l)
    };
    let mut launch = Dictionary::new();
    launch.set("S", name("Launch"));
    launch.set("F", string("calc.exe"));
    let launch = link(&mut doc, launch);
    let mut web = Dictionary::new();
    web.set("S", name("URI"));
    web.set("URI", string("https://example.com/"));
    let web = link(&mut doc, web);
    let mut js = Dictionary::new();
    js.set("S", name("JavaScript"));
    js.set("JS", string("app.alert(1)"));
    let mut aa = Dictionary::new();
    aa.set("O", Object::Dictionary(js.clone()));
    let mut p = page(&mut doc, tree, contents);
    p.set("Resources", Object::Dictionary(fonts(font)));
    p.set("MediaBox", rect([0, 0, 595, 842]));
    p.set("AA", Object::Dictionary(aa));
    p.set(
        "Annots",
        Object::Array(
            [widget, hidden, attach, launch, web]
                .map(Object::Reference)
                .to_vec(),
        ),
    );
    doc.objects.insert(page_id, Object::Dictionary(p));
    let mut pages = Dictionary::new();
    pages.set("Type", name("Pages"));
    pages.set("Kids", Object::Array(vec![Object::Reference(page_id)]));
    pages.set("Count", Object::Integer(1));
    doc.objects.insert(tree, Object::Dictionary(pages));
    let js_id = doc.add_object(js.clone());
    let mut js_tree = Dictionary::new();
    js_tree.set(
        "Names",
        Object::Array(vec![string("hello"), Object::Reference(js_id)]),
    );
    let file = doc.add_object(Stream::new(Dictionary::new(), b"attached".to_vec()));
    let mut files = Dictionary::new();
    files.set(
        "Names",
        Object::Array(vec![string("a.txt"), Object::Reference(file)]),
    );
    let mut names = Dictionary::new();
    names.set("JavaScript", Object::Dictionary(js_tree));
    names.set("EmbeddedFiles", Object::Dictionary(files));
    let mut form = Dictionary::new();
    form.set("Fields", Object::Array(vec![Object::Reference(widget)]));
    let c = catalog(&mut doc, tree);
    if let Some(Object::Dictionary(c)) = doc.objects.get_mut(&c) {
        c.set("Names", Object::Dictionary(names));
        c.set("OpenAction", Object::Dictionary(js));
        c.set("AcroForm", Object::Dictionary(form));
    }
    save(&mut doc)
}

#[test]
fn scripts_and_attachments_are_taken_out_and_forms_flattened() {
    let bytes = risky();
    let (merged, doc) = merged(&[part("risky", None, &bytes)]);
    // Document script, open action, page `AA`, the launch link's action.
    assert_eq!(merged.cleaned.scripts, 4);
    // The attachment annotation and the embedded file.
    assert_eq!(merged.cleaned.attachments, 2);
    assert_eq!(merged.cleaned.fields, 2);
    let catalog = catalog_of(&doc);
    for gone in ["Names", "OpenAction", "AcroForm", "AA"] {
        assert!(catalog.get(gone.as_bytes()).is_err(), "{gone}");
    }
    let page_id = *doc.get_pages().values().next().unwrap();
    let page = doc.get_dictionary(page_id).unwrap();
    assert!(page.get(b"AA").is_err());
    // What is left: the launch link without its action, and the web link.
    let annots = page.get(b"Annots").unwrap().as_array().unwrap();
    assert_eq!(annots.len(), 2);
    let launch = deref(&doc, &annots[0]).as_dict().unwrap();
    assert!(launch.get(b"A").is_err());
    let web = deref(&doc, &annots[1]).as_dict().unwrap();
    assert!(web.get(b"A").is_ok());
    // The visible field is drawn into the page, as an artifact, at its
    // rectangle: its 100 × 20 box scaled to 200 × 40 at (100, 500).
    let content = String::from_utf8(doc.get_page_content(page_id)).unwrap();
    assert!(content.starts_with("q\n"), "{content}");
    assert!(
        content.contains("/Artifact BMC q 2 0 0 2 100 500 cm /FdFlat1 Do Q EMC"),
        "{content}"
    );
    assert!(
        !content.contains("FdFlat2"),
        "the hidden field is not drawn: {content}"
    );
    let print = fingerprint(&doc, page_id);
    assert!(print.contains("Jane Doe"), "{print}");
    // No embedded file is left in the file at all.
    assert!(!merged.finished.bytes.windows(8).any(|w| w == b"attached"));
    assert!(!merged.finished.bytes.windows(9).any(|w| w == b"app.alert"));
}

// ---------------------------------------------------------------------------
// Inspecting (PD2.3)

#[test]
fn inspect_says_what_a_file_is() {
    let word = inspect(b"PK\x03\x04\x14\x00\x00\x00word/document.xml");
    assert!(!word.pdf);
    assert_eq!(word.kind, "word");
    assert_eq!(word.what, "a Word document");
    let image = inspect(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
    assert!(!image.pdf);
    assert_eq!(
        (image.kind.as_str(), image.what.as_str()),
        ("image", "a PNG image")
    );
    let empty = inspect(b"");
    assert!(!empty.pdf);
    assert_eq!(
        (empty.kind.as_str(), empty.what.as_str()),
        ("empty", "an empty file")
    );
    let damaged = inspect(b"%PDF-1.4\nnothing here");
    assert!(!damaged.pdf);
    assert_eq!(damaged.kind, "pdf");

    let plain = inspect(&simple(&["a", "b"], None));
    assert!(plain.pdf);
    assert_eq!(plain.pages, Some(2));
    assert!(!plain.scripts && !plain.forms && !plain.encrypted);
    assert_eq!(plain.version.as_deref(), Some("1.5"));

    let risky = inspect(&risky());
    assert!(risky.pdf && risky.scripts && risky.forms);
    assert_eq!(risky.attachments, 2);

    let locked = inspect(&encrypted());
    assert!(locked.pdf && locked.encrypted, "{locked:?}");

    let json = serde_json::to_value(&plain).unwrap();
    assert_eq!(json["pdf"], true);
    assert_eq!(json["pages"], 2);
}
