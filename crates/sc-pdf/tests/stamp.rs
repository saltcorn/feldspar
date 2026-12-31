//! Stamps laid over pages (TODO-pdf PD3.1, PD3.2), over small files the test
//! makes: pages of mixed sizes, landscape, turned by `/Rotate`, cropped, and a
//! scanned paper whose page is one full-size image.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, content::Content};
use sc_pdf::{Finish, PageBox, page_boxes, stamp};

fn name(n: &str) -> Object {
    Object::Name(n.as_bytes().to_vec())
}

fn rect(r: [f64; 4]) -> Object {
    Object::Array(r.iter().map(|n| Object::Real(*n)).collect())
}

fn save(doc: &mut Document) -> Vec<u8> {
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

/// One page of a test document.
struct Spec {
    media: [f64; 4],
    crop: Option<[f64; 4]>,
    rotate: Option<i64>,
    /// A full-page image, as a scanner makes a page.
    scanned: bool,
}

fn spec(media: [f64; 4]) -> Spec {
    Spec {
        media,
        crop: None,
        rotate: None,
        scanned: false,
    }
}

fn document(specs: &[Spec]) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let tree = doc.new_object_id();
    let mut kids = Vec::new();
    for s in specs {
        let mut resources = Dictionary::new();
        let content = if s.scanned {
            // An opaque grey image: a reader would hide anything under it.
            let mut image = Dictionary::new();
            image.set("Type", name("XObject"));
            image.set("Subtype", name("Image"));
            image.set("Width", 2);
            image.set("Height", 2);
            image.set("ColorSpace", name("DeviceGray"));
            image.set("BitsPerComponent", 8);
            let image = doc.add_object(Stream::new(image, vec![128; 4]));
            let mut xobjects = Dictionary::new();
            xobjects.set("Scan", Object::Reference(image));
            resources.set("XObject", Object::Dictionary(xobjects));
            let (w, h) = (s.media[2] - s.media[0], s.media[3] - s.media[1]);
            format!("q {w} 0 0 {h} 0 0 cm /Scan Do Q")
        } else {
            "0 0 1 rg 50 50 100 100 re f".to_owned()
        };
        let contents = doc.add_object(Stream::new(Dictionary::new(), content.into_bytes()));
        let mut page = Dictionary::new();
        page.set("Type", name("Page"));
        page.set("Parent", Object::Reference(tree));
        page.set("Contents", Object::Reference(contents));
        page.set("Resources", Object::Dictionary(resources));
        page.set("MediaBox", rect(s.media));
        if let Some(c) = s.crop {
            page.set("CropBox", rect(c));
        }
        if let Some(r) = s.rotate {
            page.set("Rotate", r);
        }
        kids.push(Object::Reference(doc.add_object(page)));
    }
    let mut pages = Dictionary::new();
    pages.set("Type", name("Pages"));
    pages.set("Count", kids.len() as i64);
    pages.set("Kids", Object::Array(kids));
    doc.objects.insert(tree, Object::Dictionary(pages));
    let mut catalog = Dictionary::new();
    catalog.set("Type", name("Catalog"));
    catalog.set("Pages", Object::Reference(tree));
    let catalog = doc.add_object(catalog);
    doc.trailer.set("Root", Object::Reference(catalog));
    save(&mut doc)
}

/// An overlay as Chromium makes one: a page for each box, a little smaller
/// than asked (it rounds), each drawing a mark in its top left corner,
/// wrapped in marked content.
fn overlay(boxes: &[PageBox]) -> Vec<u8> {
    let specs: Vec<Spec> = boxes
        .iter()
        .map(|b| spec([0.0, 0.0, b.width - 0.3, b.height + 0.03]))
        .collect();
    let mut doc = Document::load_mem(&document(&specs)).unwrap();
    for (id, b) in doc.get_pages().into_values().zip(boxes).collect::<Vec<_>>() {
        let top = b.height + 0.03;
        let content = format!(
            "/NonStruct <</MCID 0>> BDC 1 0 0 rg 0 {} 10 10 re f EMC",
            top - 10.0
        );
        let contents = doc.add_object(Stream::new(Dictionary::new(), content.into_bytes()));
        if let Some(Object::Dictionary(page)) = doc.objects.get_mut(&id) {
            page.set("Contents", Object::Reference(contents));
        }
    }
    save(&mut doc)
}

fn pages(doc: &Document) -> Vec<ObjectId> {
    doc.get_pages().into_values().collect()
}

/// The operators a page draws, in order.
fn operations(doc: &Document, page: ObjectId) -> Vec<lopdf::content::Operation> {
    Content::decode(&doc.get_page_content(page))
        .unwrap()
        .operations
}

fn num(o: &Object) -> f64 {
    match o {
        Object::Integer(n) => *n as f64,
        Object::Real(n) => *n,
        other => panic!("not a number: {other:?}"),
    }
}

/// The matrix the stamp is drawn with, and its form.
fn stamp_draw(doc: &Document, page: ObjectId) -> ([f64; 6], ObjectId) {
    let ops = operations(doc, page);
    let at = ops
        .iter()
        .position(|op| {
            op.operator == "Do"
                && matches!(&op.operands[..], [Object::Name(n)] if n.starts_with(b"FdStamp"))
        })
        .expect("the page draws a stamp");
    let cm = &ops[at - 1];
    assert_eq!(cm.operator, "cm");
    let m: Vec<f64> = cm.operands.iter().map(num).collect();
    let Object::Name(key) = &ops[at].operands[0] else {
        unreachable!()
    };
    let page_dict = doc.get_dictionary(page).unwrap();
    let resources = doc
        .dereference(page_dict.get(b"Resources").unwrap())
        .unwrap()
        .1
        .as_dict()
        .unwrap();
    let xobjects = doc
        .dereference(resources.get(b"XObject").unwrap())
        .unwrap()
        .1
        .as_dict()
        .unwrap();
    let form = xobjects.get(key).unwrap().as_reference().unwrap();
    ([m[0], m[1], m[2], m[3], m[4], m[5]], form)
}

fn apply(m: [f64; 6], (x, y): (f64, f64)) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

fn close(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01
}

const A4: [f64; 4] = [0.0, 0.0, 595.28, 841.89];

fn mixed() -> Vec<u8> {
    document(&[
        spec(A4),
        // Landscape by its box.
        spec([0.0, 0.0, 841.89, 595.28]),
        // Letter, turned a quarter.
        Spec {
            rotate: Some(90),
            ..spec([0.0, 0.0, 612.0, 792.0])
        },
        // Cropped, its box away from the origin, turned three quarters.
        Spec {
            crop: Some([100.0, 50.0, 500.0, 350.0]),
            rotate: Some(-90),
            ..spec([0.0, 0.0, 595.28, 841.89])
        },
        Spec {
            rotate: Some(180),
            ..spec(A4)
        },
    ])
}

#[test]
fn page_boxes_are_the_sizes_pages_are_seen_at() {
    let boxes = page_boxes(&mixed()).unwrap();
    let sizes: Vec<(f64, f64)> = boxes.iter().map(|b| (b.width, b.height)).collect();
    let want = [
        (595.28, 841.89),
        (841.89, 595.28),
        (792.0, 612.0),
        (300.0, 400.0),
        (595.28, 841.89),
    ];
    for (got, want) in sizes.iter().zip(want) {
        assert!(close(*got, want), "{got:?} is not {want:?}");
    }
}

/// Where the stamp's top left corner lands on each page: the top left of the
/// page as a reader shows it.
#[test]
fn a_stamp_is_laid_upright_on_pages_of_every_size_and_turn() {
    let pack = mixed();
    let boxes = page_boxes(&pack).unwrap();
    let over = overlay(&boxes);
    let onto: Vec<usize> = (0..boxes.len()).collect();
    let out = stamp(&pack, &over, &onto, &Finish::default()).unwrap();
    assert_eq!(out.pages, 5);
    let doc = Document::load_mem(&out.bytes).unwrap();
    // The top left of each page as shown, in the page's own space.
    let top_left = [
        (0.0, 841.89),
        (0.0, 595.28),
        // A quarter turn clockwise shows the bottom left at the top left.
        (0.0, 0.0),
        // Three quarters: the crop box's top right.
        (500.0, 350.0),
        // Half: the bottom right.
        (595.28, 0.0),
    ];
    // And the bottom right as shown.
    let bottom_right = [
        (595.28, 0.0),
        (841.89, 0.0),
        (612.0, 792.0),
        (100.0, 50.0),
        (0.0, 841.89),
    ];
    for (n, page) in pages(&doc).into_iter().enumerate() {
        let (m, form) = stamp_draw(&doc, page);
        let stream = doc.get_object(form).unwrap().as_stream().unwrap();
        let bbox: Vec<f64> = stream
            .dict
            .get(b"BBox")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(num)
            .collect();
        let (w, h) = (bbox[2], bbox[3]);
        assert!(
            close(apply(m, (0.0, h)), top_left[n]),
            "page {}: the stamp's top left is at {:?}",
            n + 1,
            apply(m, (0.0, h))
        );
        assert!(
            close(apply(m, (w, 0.0)), bottom_right[n]),
            "page {}: the stamp's bottom right is at {:?}",
            n + 1,
            apply(m, (w, 0.0))
        );
        // The overlay's own structure is not carried: the stamp is one
        // artifact.
        let form_ops = Content::decode(&stream.decompressed_content().unwrap())
            .unwrap()
            .operations;
        assert!(
            form_ops
                .iter()
                .all(|op| !matches!(op.operator.as_str(), "BDC" | "EMC"))
        );
        let ops = operations(&doc, page);
        let artifact = ops
            .iter()
            .rposition(|op| op.operator == "BMC")
            .expect("marked as an artifact");
        assert_eq!(ops[artifact].operands, vec![name("Artifact")]);
    }
}

/// PD3.2: a stamp is drawn over the page's own content — on a scanned paper,
/// after the image that covers the whole page — never under it, and outside
/// the graphics state the page leaves behind.
#[test]
fn a_stamp_is_drawn_over_a_scanned_page() {
    let pack = document(&[
        spec(A4),
        Spec {
            scanned: true,
            ..spec(A4)
        },
    ]);
    let boxes = page_boxes(&pack).unwrap();
    // Only the scanned page is stamped.
    let over = overlay(&boxes[1..]);
    let out = stamp(&pack, &over, &[1], &Finish::default()).unwrap();
    let doc = Document::load_mem(&out.bytes).unwrap();
    let ids = pages(&doc);
    let ops = operations(&doc, ids[1]);
    let scan = ops
        .iter()
        .position(|op| op.operator == "Do" && op.operands == vec![name("Scan")])
        .unwrap();
    let stamp_at = ops
        .iter()
        .position(|op| {
            op.operator == "Do"
                && matches!(&op.operands[..], [Object::Name(n)] if n.starts_with(b"FdStamp"))
        })
        .unwrap();
    assert!(scan < stamp_at, "the stamp is drawn after the scan");
    // The page's content is wrapped: its first operator saves the state, and
    // the state is restored before the stamp.
    assert_eq!(ops[0].operator, "q");
    let restored = ops[..stamp_at].iter().rposition(|op| op.operator == "Q");
    assert!(restored.is_some_and(|q| q > scan));
    // The page not stamped draws what it drew.
    assert_eq!(
        operations(&doc, ids[0])
            .iter()
            .map(|op| op.operator.as_str())
            .collect::<Vec<_>>(),
        ["rg", "re", "f"]
    );
}

#[test]
fn an_overlay_of_the_wrong_length_is_refused() {
    let pack = mixed();
    let boxes = page_boxes(&pack).unwrap();
    let over = overlay(&boxes[..2]);
    let err = stamp(&pack, &over, &[0, 1, 2], &Finish::default())
        .unwrap_err()
        .to_string();
    assert!(err.contains("not the 3 pages to stamp"), "{err}");
    let err = stamp(&pack, &over, &[0, 9], &Finish::default())
        .unwrap_err()
        .to_string();
    assert!(err.contains("page 10 cannot be stamped"), "{err}");
}

#[test]
fn stamping_the_same_pages_gives_the_same_bytes() {
    let pack = mixed();
    let boxes = page_boxes(&pack).unwrap();
    let over = overlay(&boxes);
    let onto: Vec<usize> = (0..boxes.len()).collect();
    let a = stamp(&pack, &over, &onto, &Finish::default()).unwrap();
    let b = stamp(&pack, &over, &onto, &Finish::default()).unwrap();
    assert_eq!(a.sha256, b.sha256);
}
