//! `finish` on documents made here with `lopdf`, carrying what Chromium writes:
//! dates in the information dictionary and no `/ID`.

// The helpers below are not `#[test]`s, which `allow-unwrap-in-tests` covers.
#![allow(clippy::unwrap_used)]

use chrono::{FixedOffset, TimeZone};
use lopdf::{Dictionary, Document, Object, StringFormat, dictionary};
use sc_pdf::{Finish, finish, page_count};

/// A document of `pages` empty pages, created at `when`.
fn rendered(pages: usize, when: &str) -> Vec<u8> {
    let mut doc = Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let kids: Vec<Object> = (0..pages)
        .map(|_| {
            doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            })
            .into()
        })
        .collect();
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => i64::try_from(pages).unwrap(),
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let date = Object::String(when.as_bytes().to_vec(), StringFormat::Literal);
    let info = doc.add_object(dictionary! {
        "Producer" => Object::string_literal("Skia/PDF"),
        "CreationDate" => date.clone(),
        "ModDate" => date,
    });
    doc.trailer.set("Info", info);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

fn info(doc: &Document) -> &Dictionary {
    let id = doc.trailer.get(b"Info").unwrap().as_reference().unwrap();
    doc.get_dictionary(id).unwrap()
}

#[test]
fn the_same_content_rendered_at_two_times_finishes_to_the_same_bytes() {
    let a = rendered(3, "D:20261231103438+00'00'");
    let b = rendered(3, "D:20270101090000+00'00'");
    assert_ne!(a, b);
    let a = finish(&a, &Finish::default()).unwrap();
    let b = finish(&b, &Finish::default()).unwrap();
    assert_eq!(a.bytes, b.bytes);
    assert_eq!(a.sha256, b.sha256);
    assert_eq!(a.pages, 3);
    assert_eq!(page_count(&a.bytes).unwrap(), 3);

    let doc = Document::load_mem(&a.bytes).unwrap();
    assert!(!info(&doc).has(b"CreationDate"));
    assert!(!info(&doc).has(b"ModDate"));
    // Producer is Chromium's, left as it is.
    assert!(info(&doc).has(b"Producer"));
    // The /ID: two equal halves, from the content.
    let id = doc.trailer.get(b"ID").unwrap().as_array().unwrap();
    assert_eq!(id.len(), 2);
    assert_eq!(id[0], id[1]);
    assert_eq!(id[0].as_str().unwrap().len(), 16);

    // A different document has a different ID.
    let other = finish(&rendered(4, "D:20261231103438+00'00'"), &Finish::default()).unwrap();
    let other = Document::load_mem(&other.bytes).unwrap();
    assert_ne!(
        other.trailer.get(b"ID").unwrap(),
        doc.trailer.get(b"ID").unwrap()
    );
}

#[test]
fn the_title_language_and_date_given_are_written() {
    let date = FixedOffset::east_opt(0)
        .unwrap()
        .with_ymd_and_hms(2026, 6, 1, 12, 0, 0)
        .unwrap();
    let done = finish(
        &rendered(1, "D:20261231103438+00'00'"),
        &Finish {
            title: Some("Minutes, Łódź"),
            lang: Some("pl"),
            date: Some(date),
            archival: false,
        },
    )
    .unwrap();
    let doc = Document::load_mem(&done.bytes).unwrap();
    let info = info(&doc);
    assert_eq!(
        info.get(b"CreationDate").unwrap().as_str().unwrap(),
        b"D:20260601120000+00'00'"
    );
    assert_eq!(
        info.get(b"ModDate").unwrap(),
        info.get(b"CreationDate").unwrap()
    );
    let title = info.get(b"Title").unwrap().as_str().unwrap();
    let units: Vec<u16> = title[2..]
        .chunks(2)
        .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
        .collect();
    assert_eq!(&title[..2], &[0xfe, 0xff]);
    assert_eq!(String::from_utf16(&units).unwrap(), "Minutes, Łódź");
    let catalog = doc.catalog().unwrap();
    assert_eq!(catalog.get(b"Lang").unwrap().as_str().unwrap(), b"pl");
    let prefs = catalog
        .get(b"ViewerPreferences")
        .unwrap()
        .as_dict()
        .unwrap();
    assert_eq!(
        prefs.get(b"DisplayDocTitle").unwrap(),
        &Object::Boolean(true)
    );
    // Finishing a finished file changes nothing: the ID is of the content.
    let again = finish(
        &done.bytes,
        &Finish {
            title: Some("Minutes, Łódź"),
            lang: Some("pl"),
            date: Some(date),
            archival: false,
        },
    )
    .unwrap();
    assert_eq!(again.bytes, done.bytes);
}
