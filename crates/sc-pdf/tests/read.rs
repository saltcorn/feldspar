//! Reading uploads (TODO-pdf PD6.2, PD6.3) over small files the test makes:
//! a table drawn as writers draw one, with no space glyph between cells; a
//! word drawn twice for bold; an OCR layer of invisible text over a scan; a
//! scan alone; and pages of other shapes and turns for thumbnails.
//!
//! Right-to-left text comes from Chromium, in `sc-server/tests/pdf_read.rs`:
//! its reordering is unit tested in `src/read.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use lopdf::{Dictionary, Document, Object, Stream};
use sc_pdf::{text, thumbnail};

fn name(n: &str) -> Object {
    Object::Name(n.as_bytes().to_vec())
}

fn rect(r: [f64; 4]) -> Object {
    Object::Array(r.iter().map(|n| Object::Real(*n)).collect())
}

/// One page: its media box, its turn, its content, and whether it has a
/// full-page image called `/Scan`.
struct Spec {
    media: [f64; 4],
    rotate: Option<i64>,
    content: String,
    scan: bool,
}

fn page(content: &str) -> Spec {
    Spec {
        media: [0.0, 0.0, 595.0, 842.0],
        rotate: None,
        content: content.to_owned(),
        scan: false,
    }
}

/// A document of `specs`, with Helvetica (not embedded, WinAnsi) as `/F1`.
fn document(specs: &[Spec]) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let tree = doc.new_object_id();
    let mut font = Dictionary::new();
    font.set("Type", name("Font"));
    font.set("Subtype", name("Type1"));
    font.set("BaseFont", name("Helvetica"));
    font.set("Encoding", name("WinAnsiEncoding"));
    let font = doc.add_object(font);
    let mut kids = Vec::new();
    for s in specs {
        let mut resources = Dictionary::new();
        let mut fonts = Dictionary::new();
        fonts.set("F1", Object::Reference(font));
        resources.set("Font", Object::Dictionary(fonts));
        if s.scan {
            let mut image = Dictionary::new();
            image.set("Type", name("XObject"));
            image.set("Subtype", name("Image"));
            image.set("Width", 2);
            image.set("Height", 2);
            image.set("ColorSpace", name("DeviceGray"));
            image.set("BitsPerComponent", 8);
            let image = doc.add_object(Stream::new(image, vec![200; 4]));
            let mut xobjects = Dictionary::new();
            xobjects.set("Scan", Object::Reference(image));
            resources.set("XObject", Object::Dictionary(xobjects));
        }
        let contents = doc.add_object(Stream::new(
            Dictionary::new(),
            s.content.clone().into_bytes(),
        ));
        let mut page = Dictionary::new();
        page.set("Type", name("Page"));
        page.set("Parent", Object::Reference(tree));
        page.set("Contents", Object::Reference(contents));
        page.set("Resources", Object::Dictionary(resources));
        page.set("MediaBox", rect(s.media));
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
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

/// `s` shown at (`x`, `y`) in 12 pt Helvetica.
fn at(x: f64, y: f64, s: &str) -> String {
    format!("BT /F1 12 Tf {x} {y} Td ({s}) Tj ET\n")
}

/// A register as a table: each cell positioned on its own, no space glyph
/// between them, rows drawn out of order (the second row first).
fn register() -> String {
    let mut c = String::new();
    c += &at(72.0, 750.0, "Trustees");
    c += &at(72.0, 700.0, "Ann Lee");
    c += &at(200.0, 700.0, "Treasurer");
    c += &at(320.0, 700.0, "2024");
    c += &at(72.0, 720.0, "Name");
    c += &at(200.0, 720.0, "Role");
    c += &at(320.0, 720.0, "Since");
    c
}

#[test]
fn the_cells_of_a_table_are_kept_apart_and_rows_read_top_to_bottom() {
    let pdf = document(&[page(&register())]);
    let pages = text(&pdf, None).unwrap();
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].page, 1);
    assert_eq!(
        pages[0].text,
        "Trustees\nName Role Since\nAnn Lee Treasurer 2024"
    );
}

#[test]
fn words_positioned_one_by_one_get_their_spaces() {
    // Each word its own Td, as Chromium draws justified text: no space glyph.
    let mut c = String::from(
        "BT /F1 12 Tf 72 700 Td (Minutes) Tj 52 0 Td (of) Tj 16 0 Td (the) Tj 22 0 Td (meeting) Tj ET\n",
    );
    // A kerned word: its letters placed apart by less than a space.
    c += "BT /F1 12 Tf 72 680 Td [(Wa) 80 (ter)] TJ ET\n";
    let pdf = document(&[page(&c)]);
    assert_eq!(
        text(&pdf, None).unwrap()[0].text,
        "Minutes of the meeting\nWater"
    );
}

#[test]
fn a_word_drawn_twice_for_bold_counts_once() {
    let mut c = at(72.0, 700.0, "Approved");
    c += &at(72.3, 700.0, "Approved");
    let pdf = document(&[page(&c)]);
    assert_eq!(text(&pdf, None).unwrap()[0].text, "Approved");
}

#[test]
fn a_scan_has_no_text_and_its_ocr_layer_does() {
    let scan = "q 595 0 0 842 0 0 cm /Scan Do Q\n";
    // Render mode 3: invisible text, as OCR lays over the image.
    let ocr = format!("{scan}BT 3 Tr /F1 12 Tf 72 700 Td (Signed by the chair) Tj ET\n");
    let pdf = document(&[
        Spec {
            scan: true,
            ..page(scan)
        },
        Spec {
            scan: true,
            ..page(&ocr)
        },
    ]);
    let pages = text(&pdf, None).unwrap();
    assert_eq!(pages[0].text, "", "a scan answers empty text");
    assert_eq!(pages[1].text, "Signed by the chair");
}

#[test]
fn pages_can_be_chosen_and_a_missing_one_is_named() {
    let pdf = document(&[page(&at(72.0, 700.0, "one")), page(&at(72.0, 700.0, "two"))]);
    let pages = text(&pdf, Some(&[2])).unwrap();
    assert_eq!(pages.len(), 1);
    assert_eq!((pages[0].page, pages[0].text.as_str()), (2, "two"));
    let e = text(&pdf, Some(&[3])).unwrap_err().to_string();
    assert!(e.contains("there is no page 3: the PDF has 2 pages"), "{e}");
    let e = text(&pdf, Some(&[0])).unwrap_err().to_string();
    assert!(e.contains("no page 0"), "{e}");
}

#[test]
fn a_turned_page_reads_as_it_is_seen() {
    // Drawn on a portrait page turned a quarter: seen landscape, and read as
    // it reads upright.
    let pdf = document(&[Spec {
        rotate: Some(90),
        ..page(&register())
    }]);
    assert_eq!(
        text(&pdf, None).unwrap()[0].text,
        "Trustees\nName Role Since\nAnn Lee Treasurer 2024"
    );
    // Content drawn sideways on an upright page reads the same: each glyph
    // is measured along its own baseline.
    let sideways = format!("q 0 1 -1 0 595 0 cm {} Q", register());
    let pdf = document(&[page(&sideways)]);
    assert_eq!(
        text(&pdf, None).unwrap()[0].text,
        "Trustees\nName Role Since\nAnn Lee Treasurer 2024"
    );
}

#[test]
fn a_word_document_and_damaged_bytes_are_refused_by_name() {
    let mut docx = b"PK\x03\x04".to_vec();
    docx.extend_from_slice(b"....word/document.xml....");
    let e = text(&docx, None).unwrap_err().to_string();
    assert!(e.contains("Word document; save it as a PDF"), "{e}");
    let e = thumbnail(b"%PDF-1.7\nnot really", 1, 300)
        .unwrap_err()
        .to_string();
    assert!(e.contains("too damaged to read"), "{e}");
}

/// The RGB of pixel (`x`, `y`).
fn pixel(png: &[u8], x: u32, y: u32) -> [u8; 3] {
    let image = image::load_from_memory(png).unwrap().to_rgb8();
    image.get_pixel(x, y).0
}

#[test]
fn a_thumbnail_is_the_width_asked_and_the_page_s_shape() {
    // A black square in the top left quarter of an A4 page.
    let pdf = document(&[page("0 g 0 421 297.5 421 re f")]);
    let t = thumbnail(&pdf, 1, 300).unwrap();
    assert_eq!((t.width, t.height), (300, 425));
    let image = image::load_from_memory(&t.png).unwrap();
    assert_eq!((image.width(), image.height()), (300, 425));
    assert_eq!(pixel(&t.png, 50, 50), [0, 0, 0], "the square, top left");
    assert_eq!(pixel(&t.png, 250, 50), [255, 255, 255], "white beside it");
    assert_eq!(pixel(&t.png, 50, 400), [255, 255, 255], "white below it");
}

#[test]
fn a_thumbnail_of_a_turned_page_is_landscape_and_upright() {
    // The square at the page's top left; turned 90° clockwise, it is seen
    // at the top right.
    let pdf = document(&[Spec {
        rotate: Some(90),
        ..page("0 g 0 421 297.5 421 re f")
    }]);
    let t = thumbnail(&pdf, 1, 300).unwrap();
    assert_eq!((t.width, t.height), (300, 212));
    assert_eq!(pixel(&t.png, 250, 50), [0, 0, 0], "top right");
    assert_eq!(pixel(&t.png, 50, 50), [255, 255, 255], "top left");
}

#[test]
fn a_thumbnail_s_width_and_page_are_checked() {
    let pdf = document(&[page("")]);
    let e = thumbnail(&pdf, 1, 5000).unwrap_err().to_string();
    assert!(e.contains("16 to 2000 pixels wide"), "{e}");
    let e = thumbnail(&pdf, 2, 300).unwrap_err().to_string();
    assert!(e.contains("there is no page 2: the PDF has 1 page"), "{e}");
    // A till roll is drawn narrower, not 40,000 pixels high.
    let roll = document(&[Spec {
        media: [0.0, 0.0, 100.0, 4000.0],
        ..page("")
    }]);
    let t = thumbnail(&roll, 1, 300).unwrap();
    assert_eq!((t.width, t.height), (30, 1200));
}
