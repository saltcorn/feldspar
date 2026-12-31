//! What a file is (TODO-pdf §5.1, PD2.3): `pdf.inspect`'s answer. It never
//! fails because a file is not a PDF: it says what the file is instead.

use lopdf::{Document, Object};
use serde::{Deserialize, Serialize};

use crate::clean::clean;
use crate::repair::{Unopened, count_pages, dict, load, mend};
use crate::sniff::Kind;

/// What a file is, as `pdf.inspect` answers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inspection {
    /// Whether it is a PDF that can be read.
    pub pdf: bool,
    /// What it is, in one word: `pdf`, `word`, `image`, `empty`, ….
    pub kind: String,
    /// What it is, in words: "a Word document".
    pub what: String,
    /// Why it cannot be used as a PDF, where it cannot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// How many pages it has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pages: Option<usize>,
    /// Whether it is encrypted (a password to open it, or permissions).
    pub encrypted: bool,
    /// Whether it carries scripts, or actions that run or send something.
    pub scripts: bool,
    /// How many files are attached to it.
    pub attachments: usize,
    /// Whether it has form fields.
    pub forms: bool,
    /// Its title, from its information dictionary.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Its PDF version, as its header says it: `1.7`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Its newest seal, where it has one (TODO-pdf PD4.5): who made it and
    /// when, whether it is intact, and whether bytes were added since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealed: Option<crate::seal::SealCheck>,
}

impl Inspection {
    fn not_pdf(kind: Kind, reason: Option<String>) -> Inspection {
        Inspection {
            pdf: false,
            kind: kind.name().to_owned(),
            what: kind.description(),
            reason,
            pages: None,
            encrypted: false,
            scripts: false,
            attachments: 0,
            forms: false,
            title: None,
            version: None,
            sealed: None,
        }
    }
}

/// A PDF text string as text: UTF-16BE with its byte order mark, UTF-8 with
/// its own, or PDFDocEncoding, read here as Latin-1.
pub(crate) fn text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(b"\xfe\xff") {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xef\xbb\xbf") {
        return String::from_utf8_lossy(rest).into_owned();
    }
    bytes.iter().map(|b| char::from(*b)).collect()
}

fn title(doc: &Document) -> Option<String> {
    let info = doc.trailer.get(b"Info").ok().and_then(|i| dict(doc, i))?;
    match crate::repair::get(doc, info, b"Title")? {
        Object::String(bytes, _) => {
            let title = text(bytes).trim().to_owned();
            (!title.is_empty()).then_some(title)
        }
        _ => None,
    }
}

fn has_form(doc: &Document) -> bool {
    doc.trailer
        .get(b"Root")
        .ok()
        .and_then(|r| dict(doc, r))
        .and_then(|c| crate::repair::get(doc, c, b"AcroForm"))
        .and_then(|f| dict(doc, f))
        .and_then(|f| crate::repair::get(doc, f, b"Fields"))
        .is_some_and(|fields| matches!(fields, Object::Array(f) if !f.is_empty()))
}

/// What `bytes` is.
pub fn inspect(bytes: &[u8]) -> Inspection {
    let mut doc = match load(bytes, true) {
        Ok(doc) => doc,
        Err(Unopened::NotPdf(kind)) => return Inspection::not_pdf(kind, Some(kind.refusal())),
        Err(Unopened::Encrypted) => {
            return Inspection {
                pdf: true,
                what: "an encrypted PDF".to_owned(),
                encrypted: true,
                reason: Some(Unopened::Encrypted.reason()),
                ..Inspection::not_pdf(Kind::Pdf, None)
            };
        }
        Err(damaged @ Unopened::Damaged(_)) => {
            return Inspection {
                what: "a damaged PDF".to_owned(),
                ..Inspection::not_pdf(Kind::Pdf, Some(damaged.reason()))
            };
        }
    };
    let encrypted = doc.was_encrypted() || doc.is_encrypted();
    let version = Some(doc.version.clone()).filter(|v| !v.is_empty());
    let title = title(&doc);
    let form = has_form(&doc);
    let pages = count_pages(&doc);
    let cleaned = match mend(&mut doc, "the file") {
        Ok(pages) => clean(&mut doc, &pages),
        Err(_) => Default::default(),
    };
    if encrypted {
        // Opened without a password, or not: either way it cannot be merged.
        return Inspection {
            pdf: true,
            what: "an encrypted PDF".to_owned(),
            encrypted,
            reason: Some(Unopened::Encrypted.reason()),
            pages: (pages > 0).then_some(pages),
            title,
            version,
            ..Inspection::not_pdf(Kind::Pdf, None)
        };
    }
    Inspection {
        pdf: pages > 0,
        kind: Kind::Pdf.name().to_owned(),
        what: if pages > 0 {
            Kind::Pdf.description()
        } else {
            "a PDF with no pages".to_owned()
        },
        reason: (pages == 0).then(|| "no pages were found in it".to_owned()),
        pages: Some(pages),
        encrypted,
        scripts: cleaned.scripts > 0,
        attachments: cleaned.attachments,
        forms: form || cleaned.fields > 0,
        title,
        version,
        sealed: crate::seal::seals(bytes).pop(),
    }
}
