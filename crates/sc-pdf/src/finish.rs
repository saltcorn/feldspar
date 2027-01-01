//! One rendered document, made repeatable and described (TODO-pdf §6).

use chrono::{DateTime, FixedOffset};
use lopdf::{Dictionary, Document, Object, ObjectId, StringFormat};
use sc_error::{Error, Result};
use sha2::{Digest, Sha256};

/// The most pages one document may have (§5.4).
pub const MAX_PAGES: usize = 5_000;

/// What [`finish`] writes into a document.
#[derive(Debug, Clone, Default)]
pub struct Finish<'a> {
    /// The document's title (`/Title`, and shown as the window's title).
    pub title: Option<&'a str>,
    /// Its language, a BCP 47 tag (`/Lang`).
    pub lang: Option<&'a str>,
    /// The creation date to record. `None`: the file carries no date, so the
    /// same content gives the same bytes.
    pub date: Option<DateTime<FixedOffset>>,
    /// Make it PDF/A-2a and PDF/UA-1 (PD4.1): see [`archive`](crate::archive).
    /// Refused for a document with no tags, title or language, or with an
    /// image that has no `alt`.
    pub archival: bool,
}

/// A finished document.
#[derive(Debug, Clone)]
pub struct Finished {
    /// Its bytes, as they are to be stored.
    pub bytes: Vec<u8>,
    /// How many pages it has.
    pub pages: usize,
    /// The SHA-256 of [`bytes`](Self::bytes), lower-case hex.
    pub sha256: String,
}

pub(crate) fn load(bytes: &[u8]) -> Result<Document> {
    if !bytes.starts_with(b"%PDF-") {
        return Err(Error::invalid(
            "this is not a PDF: it does not begin with `%PDF-`",
        ));
    }
    let mut doc = Document::load_mem(bytes)
        .map_err(|e| Error::invalid(format!("the PDF could not be read: {e}")))?;
    // A cross-reference stream read in stays as an object, and writing adds
    // another: dropped, so a file written twice is written the same.
    doc.objects.retain(|_, object| {
        !object
            .as_stream()
            .is_ok_and(|stream| stream.dict.has_type(b"XRef"))
    });
    doc.max_id = doc.objects.keys().map(|(id, _)| *id).max().unwrap_or(0);
    Ok(doc)
}

/// How many pages the PDF `bytes` has.
pub fn page_count(bytes: &[u8]) -> Result<usize> {
    Ok(load(bytes)?.get_pages().len())
}

/// `date` as PDF writes a date: `D:YYYYMMDDHHmmSS+HH'mm'`.
pub fn pdf_date(date: &DateTime<FixedOffset>) -> String {
    let offset = date.offset().local_minus_utc();
    let sign = if offset < 0 { '-' } else { '+' };
    let offset = offset.unsigned_abs();
    format!(
        "D:{}{sign}{:02}'{:02}'",
        date.format("%Y%m%d%H%M%S"),
        offset / 3600,
        (offset % 3600) / 60
    )
}

/// A PDF text string: printable ASCII as it is, anything else as UTF-16BE
/// with its byte order mark — the two encodings every reader knows.
pub(crate) fn text_string(text: &str) -> Object {
    if text.bytes().all(|b| (0x20..0x7f).contains(&b)) {
        return Object::String(text.as_bytes().to_vec(), StringFormat::Literal);
    }
    let mut bytes = vec![0xfe, 0xff];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_be_bytes());
    }
    Object::String(bytes, StringFormat::Hexadecimal)
}

/// The document's information dictionary, made if it has none.
fn info(doc: &mut Document) -> Result<&mut Dictionary> {
    let id: ObjectId = match doc.trailer.get(b"Info") {
        Ok(Object::Reference(id)) => *id,
        _ => {
            let id = doc.add_object(Dictionary::new());
            doc.trailer.set("Info", Object::Reference(id));
            id
        }
    };
    doc.get_object_mut(id)
        .and_then(Object::as_dict_mut)
        .map_err(|e| Error::invalid(format!("the PDF's information dictionary is broken: {e}")))
}

/// Write the document, and the SHA-256 of what was written.
fn save(doc: &mut Document) -> Result<(Vec<u8>, [u8; 32])> {
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes)
        .map_err(|e| Error::msg(format!("the PDF could not be written: {e}")))?;
    let digest: [u8; 32] = Sha256::digest(&bytes).into();
    Ok((bytes, digest))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

/// Make the rendered PDF `bytes` repeatable and describe it (§6):
///
/// - its creation and modification dates are removed, or both set to
///   `date`;
/// - its title and language are written where given, and a reader is asked to
///   show the title rather than the file name (`DisplayDocTitle`, which
///   PDF/UA asks for);
/// - its `/ID` is derived from its content: the first 16 bytes of the SHA-256
///   of the file written with an all-zero `/ID`, as both halves.
///
/// Refused when it is not a PDF, or has more than [`MAX_PAGES`] pages.
pub fn finish(bytes: &[u8], options: &Finish<'_>) -> Result<Finished> {
    finish_doc(load(bytes)?, options)
}

/// [`finish`], for a document already read.
pub(crate) fn finish_doc(mut doc: Document, options: &Finish<'_>) -> Result<Finished> {
    let pages = doc.get_pages().len();
    if pages > MAX_PAGES {
        return Err(Error::invalid(format!(
            "the document has {pages} pages, more than the {MAX_PAGES} one PDF may have"
        )));
    }
    {
        let info = info(&mut doc)?;
        // Removed and written again last, in this order, so the dictionary's
        // keys are in the same order whatever the renderer wrote.
        info.remove(b"CreationDate");
        info.remove(b"ModDate");
        let title = info.remove(b"Title");
        if let Some(title) = options.title.map(text_string).or(title) {
            info.set("Title", title);
        }
        if let Some(date) = &options.date {
            let date = Object::String(pdf_date(date).into_bytes(), StringFormat::Literal);
            info.set("CreationDate", date.clone());
            info.set("ModDate", date);
        }
    }
    {
        let catalog = doc
            .catalog_mut()
            .map_err(|e| Error::invalid(format!("the PDF's catalog is broken: {e}")))?;
        if let Some(lang) = options.lang {
            catalog.set("Lang", text_string(lang));
        }
        if options.title.is_some() {
            match catalog.get_mut(b"ViewerPreferences") {
                Ok(Object::Dictionary(prefs)) => prefs.set("DisplayDocTitle", true),
                // One held elsewhere is left as it is: Chromium writes none.
                Ok(_) => {}
                Err(_) => {
                    let mut prefs = Dictionary::new();
                    prefs.set("DisplayDocTitle", true);
                    catalog.set("ViewerPreferences", prefs);
                }
            }
        }
    }
    if options.archival {
        crate::archive::archive(&mut doc, options.lang, options.date.as_ref())?;
    }
    let placeholder = || Object::String(vec![0; 16], StringFormat::Hexadecimal);
    doc.trailer
        .set("ID", Object::Array(vec![placeholder(), placeholder()]));
    let (_, digest) = save(&mut doc)?;
    let id = || Object::String(digest[..16].to_vec(), StringFormat::Hexadecimal);
    doc.trailer.set("ID", Object::Array(vec![id(), id()]));
    let (bytes, digest) = save(&mut doc)?;
    Ok(Finished {
        bytes,
        pages,
        sha256: hex(&digest),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn a_date_is_written_as_pdf_writes_dates() {
        let date = FixedOffset::east_opt(5 * 3600 + 30 * 60)
            .unwrap()
            .with_ymd_and_hms(2026, 3, 4, 5, 6, 7)
            .unwrap();
        assert_eq!(pdf_date(&date), "D:20260304050607+05'30'");
        let date = FixedOffset::west_opt(3600)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 31, 23, 0, 0)
            .unwrap();
        assert_eq!(pdf_date(&date), "D:20261231230000-01'00'");
    }

    #[test]
    fn a_title_beyond_ascii_is_utf16() {
        assert_eq!(
            text_string("Minutes"),
            Object::String(b"Minutes".to_vec(), StringFormat::Literal)
        );
        assert_eq!(
            text_string("£"),
            Object::String(vec![0xfe, 0xff, 0x00, 0xa3], StringFormat::Hexadecimal)
        );
    }

    #[test]
    fn what_is_not_a_pdf_is_refused() {
        let e = page_count(b"PK\x03\x04 a zip").unwrap_err();
        assert!(e.to_string().contains("not a PDF"), "{e}");
    }
}
