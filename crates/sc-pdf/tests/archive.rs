//! `archival: true` on a tagged document made here with `lopdf`, in the shape
//! Chromium writes: `/NonStruct` marked content, untagged drawing, a list item
//! with no `LBody`, `Strong` with no role map, and a link with no `Contents`.
//! veraPDF over real renders is `sc-server`'s `pdf_archival`.

// The helpers below are not `#[test]`s, which `allow-unwrap-in-tests` covers.
#![allow(clippy::unwrap_used)]

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};
use sc_pdf::{Finish, finish};

/// What the document is to hold, so each refusal can be made by leaving one
/// thing out.
#[derive(Clone, Copy)]
struct Shape {
    tags: bool,
    /// A Figure that draws an image and has no `Alt`.
    figure_without_alt: bool,
}

const FULL: Shape = Shape {
    tags: true,
    figure_without_alt: false,
};

fn text(mcid: i64, s: &str, y: i64) -> Vec<Operation> {
    vec![
        Operation::new(
            "BDC",
            vec!["NonStruct".into(), dictionary! { "MCID" => mcid }.into()],
        ),
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec!["F1".into(), 12.into()]),
        Operation::new("Td", vec![72.into(), y.into()]),
        Operation::new("Tj", vec![Object::string_literal(s)]),
        Operation::new("ET", vec![]),
        Operation::new("EMC", vec![]),
    ]
}

fn element(doc: &mut Document, s: &str, parent: ObjectId, kids: Vec<Object>) -> ObjectId {
    doc.add_object(dictionary! { "Type" => "StructElem", "S" => s, "P" => parent, "K" => kids })
}

fn made(shape: Shape) -> Vec<u8> {
    let mut doc = Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let page_id = doc.new_object_id();
    let root_id = doc.new_object_id();
    let doc_el = doc.new_object_id();

    // Page content: a background rectangle outside every tag, then text.
    let mut ops = vec![
        Operation::new("re", vec![0.into(), 0.into(), 595.into(), 842.into()]),
        Operation::new("f", vec![]),
    ];
    ops.extend(text(0, "Minutes", 780));
    ops.extend(text(1, "approved", 760));
    ops.extend(text(2, "1.", 740));
    ops.extend(text(3, "Close the old account", 740));
    if shape.figure_without_alt {
        ops.push(Operation::new(
            "BDC",
            vec!["NonStruct".into(), dictionary! { "MCID" => 4 }.into()],
        ));
        ops.push(Operation::new(
            "re",
            vec![72.into(), 600.into(), 20.into(), 20.into()],
        ));
        ops.push(Operation::new("f", vec![]));
        ops.push(Operation::new("EMC", vec![]));
    }
    let content = Content { operations: ops }.encode().unwrap();
    let contents = doc.add_object(Stream::new(Dictionary::new(), content));
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });

    // The link, and the struct tree that points at its annotation.
    let link = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Link",
        "Rect" => vec![72.into(), 735.into(), 200.into(), 750.into()],
        "A" => dictionary! { "S" => "URI", "URI" => Object::string_literal("https://example.org/a/1") },
        "StructParent" => 1,
    });
    let mut page = dictionary! {
        "Type" => "Page", "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        "Contents" => contents,
        "Annots" => vec![link.into()],
    };
    if shape.tags {
        page.set("StructParents", 0);
    }
    doc.objects.insert(page_id, Object::Dictionary(page));
    doc.objects.insert(
        pages_id,
        Object::Dictionary(
            dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 },
        ),
    );
    let mcr = |mcid: i64| -> Object {
        dictionary! { "Type" => "MCR", "Pg" => page_id, "MCID" => mcid }.into()
    };

    let h1 = element(&mut doc, "H1", doc_el, vec![mcr(0)]);
    let p = doc.new_object_id();
    let strong = element(&mut doc, "Strong", p, vec![mcr(1)]);
    doc.objects.insert(
        p,
        Object::Dictionary(dictionary! { "Type" => "StructElem", "S" => "P", "P" => doc_el, "K" => vec![strong.into()] }),
    );
    let l = doc.new_object_id();
    let li = doc.new_object_id();
    let lbl = element(&mut doc, "Lbl", li, vec![mcr(2)]);
    let a = element(
        &mut doc,
        "Link",
        li,
        vec![
            mcr(3),
            dictionary! { "Type" => "OBJR", "Obj" => link, "Pg" => page_id }.into(),
        ],
    );
    doc.objects.insert(
        li,
        Object::Dictionary(dictionary! {
            "Type" => "StructElem", "S" => "LI", "P" => l, "K" => vec![lbl.into(), a.into()],
        }),
    );
    doc.objects.insert(
        l,
        Object::Dictionary(dictionary! { "Type" => "StructElem", "S" => "L", "P" => doc_el, "K" => vec![li.into()] }),
    );
    // A <figure> wrapper: no Alt and nothing drawn of its own.
    let figure = doc.new_object_id();
    let inner = element(&mut doc, "Caption", figure, vec![]);
    let mut figure_kids: Vec<Object> = vec![inner.into()];
    let mut nums: Vec<Object> = vec![
        0.into(),
        vec![h1.into(), strong.into(), lbl.into(), a.into()].into(),
        1.into(),
        a.into(),
    ];
    if shape.figure_without_alt {
        let img = element(&mut doc, "Figure", figure, vec![mcr(4)]);
        figure_kids.push(img.into());
        if let Object::Array(arr) = &mut nums[1] {
            arr.push(img.into());
        }
    }
    doc.objects.insert(
        figure,
        Object::Dictionary(dictionary! {
            "Type" => "StructElem", "S" => "Figure", "P" => doc_el, "K" => figure_kids,
        }),
    );
    doc.objects.insert(
        doc_el,
        Object::Dictionary(dictionary! {
            "Type" => "StructElem", "S" => "Document", "P" => root_id,
            "K" => vec![h1.into(), p.into(), l.into(), figure.into()],
        }),
    );
    let tree = doc.add_object(dictionary! { "Nums" => nums });
    doc.objects.insert(
        root_id,
        Object::Dictionary(dictionary! {
            "Type" => "StructTreeRoot", "K" => doc_el, "ParentTree" => tree, "ParentTreeNextKey" => 2,
        }),
    );
    let mut catalog = dictionary! { "Type" => "Catalog", "Pages" => pages_id };
    if shape.tags {
        catalog.set("StructTreeRoot", root_id);
        catalog.set("MarkInfo", dictionary! { "Marked" => true });
    }
    let catalog = doc.add_object(catalog);
    doc.trailer.set("Root", catalog);
    let info = doc.add_object(dictionary! { "Producer" => Object::string_literal("Skia/PDF") });
    doc.trailer.set("Info", info);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

fn archival<'a>(title: Option<&'a str>, lang: Option<&'a str>) -> Finish<'a> {
    Finish {
        title,
        lang,
        date: None,
        archival: true,
    }
}

fn element_of<'a>(doc: &'a Document, s: &[u8]) -> Vec<&'a Dictionary> {
    doc.objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .filter(|d| d.get(b"Type").ok().and_then(|t| t.as_name().ok()) == Some(b"StructElem"))
        .filter(|d| d.get(b"S").ok().and_then(|t| t.as_name().ok()) == Some(s))
        .collect()
}

#[test]
fn a_tagged_document_is_made_pdf_a_and_pdf_ua() {
    let done = finish(&made(FULL), &archival(Some("Minutes"), Some("en-GB"))).unwrap();
    let doc = Document::load_mem(&done.bytes).unwrap();
    let catalog = doc.catalog().unwrap();

    // One output intent, with an sRGB profile.
    let intents = catalog.get(b"OutputIntents").unwrap().as_array().unwrap();
    assert_eq!(intents.len(), 1);
    let intent = doc
        .get_dictionary(intents[0].as_reference().unwrap())
        .unwrap();
    assert_eq!(intent.get(b"S").unwrap().as_name().unwrap(), b"GTS_PDFA1");
    let profile = doc
        .get_object(
            intent
                .get(b"DestOutputProfile")
                .unwrap()
                .as_reference()
                .unwrap(),
        )
        .unwrap()
        .as_stream()
        .unwrap();
    let icc = profile
        .decompressed_content()
        .unwrap_or(profile.content.clone());
    assert_eq!(&icc[36..40], b"acsp");

    // XMP that claims both standards, uncompressed so a reader finds it.
    let xmp = doc
        .get_object(catalog.get(b"Metadata").unwrap().as_reference().unwrap())
        .unwrap()
        .as_stream()
        .unwrap();
    assert!(!xmp.dict.has(b"Filter"));
    let xmp = String::from_utf8(xmp.content.clone()).unwrap();
    assert!(xmp.contains("<pdfaid:part>2</pdfaid:part>"), "{xmp}");
    assert!(
        xmp.contains("<pdfaid:conformance>A</pdfaid:conformance>"),
        "{xmp}"
    );
    assert!(xmp.contains("<pdfuaid:part>1</pdfuaid:part>"), "{xmp}");
    assert!(xmp.contains(">Minutes</rdf:li>"), "{xmp}");

    // Strong is mapped; the <figure> wrapper is a Div; the list item has a body.
    let root = doc
        .get_dictionary(
            catalog
                .get(b"StructTreeRoot")
                .unwrap()
                .as_reference()
                .unwrap(),
        )
        .unwrap();
    let roles = root.get(b"RoleMap").unwrap().as_dict().unwrap();
    assert_eq!(roles.get(b"Strong").unwrap().as_name().unwrap(), b"Span");
    assert!(element_of(&doc, b"Figure").is_empty());
    assert_eq!(element_of(&doc, b"Div").len(), 1);
    let bodies: Vec<ObjectId> = doc
        .objects
        .iter()
        .filter(|(_, o)| {
            o.as_dict()
                .ok()
                .is_some_and(|d| d.get(b"S").ok().and_then(|s| s.as_name().ok()) == Some(b"LBody"))
        })
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(bodies.len(), 1);
    let link = element_of(&doc, b"Link")[0];
    assert_eq!(link.get(b"P").unwrap().as_reference().unwrap(), bodies[0]);

    // The link is described by its text, printable, and tab order follows tags.
    let (page_id, page) = doc
        .get_pages()
        .into_iter()
        .next()
        .map(|(_, id)| (id, doc.get_dictionary(id).unwrap()))
        .unwrap();
    assert_eq!(page.get(b"Tabs").unwrap().as_name().unwrap(), b"S");
    let annot = doc
        .get_dictionary(
            page.get(b"Annots").unwrap().as_array().unwrap()[0]
                .as_reference()
                .unwrap(),
        )
        .unwrap();
    assert_eq!(
        annot.get(b"Contents").unwrap().as_str().unwrap(),
        b"Close the old account"
    );
    assert_eq!(annot.get(b"F").unwrap().as_i64().unwrap() & 4, 4);

    // The background is an artifact; the tagged text is untouched.
    let content = Content::decode(&doc.get_page_content(page_id)).unwrap();
    let names: Vec<&str> = content
        .operations
        .iter()
        .map(|o| o.operator.as_str())
        .collect();
    assert_eq!(&names[..4], ["BMC", "re", "f", "EMC"], "{names:?}");
    assert_eq!(
        content.operations[0].operands[0].as_name().unwrap(),
        b"Artifact"
    );

    // Archiving an archived file changes nothing, so a stamped archival pack
    // is archived once more without growing.
    let again = finish(&done.bytes, &archival(Some("Minutes"), Some("en-GB"))).unwrap();
    assert_eq!(again.bytes, done.bytes);
}

#[test]
fn what_cannot_be_vouched_for_is_refused() {
    let err = finish(&made(FULL), &archival(None, Some("en-GB")))
        .unwrap_err()
        .to_string();
    assert!(err.contains("needs a `title`"), "{err}");
    let err = finish(&made(FULL), &archival(Some("Minutes"), None))
        .unwrap_err()
        .to_string();
    assert!(err.contains("needs a `lang`"), "{err}");
    let untagged = Shape {
        tags: false,
        ..FULL
    };
    let err = finish(&made(untagged), &archival(Some("Minutes"), Some("en-GB")))
        .unwrap_err()
        .to_string();
    assert!(err.contains("no tags"), "{err}");
    let no_alt = Shape {
        figure_without_alt: true,
        ..FULL
    };
    let err = finish(&made(no_alt), &archival(Some("Minutes"), Some("en-GB")))
        .unwrap_err()
        .to_string();
    assert!(err.contains("1 image has none"), "{err}");
}
