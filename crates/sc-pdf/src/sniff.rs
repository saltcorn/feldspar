//! What a file is, from its first bytes (TODO-pdf §8, PD2.3): so that a file
//! which is not a PDF is refused, or described, as what it is.

/// What a file looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A PDF: `%PDF-` near the start.
    Pdf,
    /// No bytes at all.
    Empty,
    /// A Word document, `.docx` or the older `.doc`.
    Word,
    /// An Excel workbook.
    Excel,
    /// A PowerPoint presentation.
    PowerPoint,
    /// An OpenDocument file (LibreOffice's own).
    OpenDocument,
    /// An older Office file whose program cannot be told from its first bytes.
    Office,
    /// An RTF document.
    Rtf,
    /// An image, with its format.
    Image(&'static str),
    /// A zip archive that is none of the above.
    Zip,
    /// HTML.
    Html,
    /// Text.
    Text,
    /// Something else.
    Unknown,
}

impl Kind {
    /// One word for it, as `pdf.inspect` answers `kind`.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Pdf => "pdf",
            Kind::Empty => "empty",
            Kind::Word => "word",
            Kind::Excel => "excel",
            Kind::PowerPoint => "powerpoint",
            Kind::OpenDocument => "opendocument",
            Kind::Office => "office",
            Kind::Rtf => "rtf",
            Kind::Image(_) => "image",
            Kind::Zip => "zip",
            Kind::Html => "html",
            Kind::Text => "text",
            Kind::Unknown => "unknown",
        }
    }

    /// What it is, in words: "a Word document".
    pub fn description(self) -> String {
        match self {
            Kind::Pdf => "a PDF".to_owned(),
            Kind::Empty => "an empty file".to_owned(),
            Kind::Word => "a Word document".to_owned(),
            Kind::Excel => "an Excel workbook".to_owned(),
            Kind::PowerPoint => "a PowerPoint presentation".to_owned(),
            Kind::OpenDocument => "an OpenDocument file".to_owned(),
            Kind::Office => "an older Microsoft Office document".to_owned(),
            Kind::Rtf => "an RTF document".to_owned(),
            Kind::Image(format) => format!("a {format} image"),
            Kind::Zip => "a zip archive".to_owned(),
            Kind::Html => "an HTML page".to_owned(),
            Kind::Text => "a text file".to_owned(),
            Kind::Unknown => "a file of a kind this does not know".to_owned(),
        }
    }

    /// Why it cannot be a part of a pack, and what to do instead: the end of
    /// the refusal that names the part (decision 8).
    pub fn refusal(self) -> String {
        match self {
            Kind::Pdf => "it is a PDF".to_owned(),
            Kind::Empty => "the file is empty".to_owned(),
            Kind::Word | Kind::Excel | Kind::PowerPoint | Kind::OpenDocument | Kind::Office => {
                format!(
                    "this is {}; save it as a PDF and upload that",
                    self.description()
                )
            }
            Kind::Image(_) => format!(
                "this is {}, not a PDF; show it in an HTML part with <img>, naming it in `assets`",
                self.description()
            ),
            Kind::Html => {
                "this is an HTML page, not a PDF; give its markup as an HTML part".to_owned()
            }
            other => format!("this is not a PDF (it looks like {})", other.description()),
        }
    }
}

/// Where `%PDF-` is in `bytes`: within the first kilobyte, as readers allow.
pub(crate) fn pdf_header(bytes: &[u8]) -> Option<usize> {
    let head = &bytes[..bytes.len().min(1024)];
    head.windows(5).position(|w| w == b"%PDF-")
}

/// What `bytes` is.
pub fn sniff(bytes: &[u8]) -> Kind {
    if bytes.is_empty() {
        return Kind::Empty;
    }
    if pdf_header(bytes).is_some() {
        return Kind::Pdf;
    }
    let starts = |magic: &[u8]| bytes.starts_with(magic);
    if starts(b"PK\x03\x04") {
        // An Office Open XML file is a zip whose entries are named by program;
        // the names are in the clear, in the local headers and the directory.
        let has = |name: &[u8]| bytes.windows(name.len()).any(|w| w == name);
        return if has(b"word/") {
            Kind::Word
        } else if has(b"xl/") {
            Kind::Excel
        } else if has(b"ppt/") {
            Kind::PowerPoint
        } else if has(b"application/vnd.oasis.opendocument") {
            Kind::OpenDocument
        } else {
            Kind::Zip
        };
    }
    if starts(&[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]) {
        // A compound file: `.doc`, `.xls` or `.ppt`. Word's own stream is
        // named in UTF-16.
        let word: Vec<u8> = "WordDocument"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        return match bytes.windows(word.len()).any(|w| w == word.as_slice()) {
            true => Kind::Word,
            false => Kind::Office,
        };
    }
    if starts(b"{\\rtf") {
        return Kind::Rtf;
    }
    if starts(b"\x89PNG\r\n\x1a\n") {
        return Kind::Image("PNG");
    }
    if starts(&[0xff, 0xd8, 0xff]) {
        return Kind::Image("JPEG");
    }
    if starts(b"GIF87a") || starts(b"GIF89a") {
        return Kind::Image("GIF");
    }
    if starts(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return Kind::Image("WebP");
    }
    if starts(b"II*\0") || starts(b"MM\0*") {
        return Kind::Image("TIFF");
    }
    if bytes
        .get(4..12)
        .is_some_and(|b| b == b"ftypheic" || b == b"ftypheix" || b == b"ftypmif1")
    {
        return Kind::Image("HEIC");
    }
    let head = &bytes[..bytes.len().min(4096)];
    let text = match std::str::from_utf8(head) {
        Ok(text) => Some(text),
        // Cut in the middle of a character.
        Err(e) if e.error_len().is_none() => std::str::from_utf8(&head[..e.valid_up_to()]).ok(),
        Err(_) => None,
    };
    match text {
        Some(text) if !text.contains('\0') => {
            let lower = text.trim_start().to_ascii_lowercase();
            if lower.starts_with("<!doctype html") || lower.starts_with("<html") {
                Kind::Html
            } else if lower.starts_with("<svg")
                || lower.starts_with("<?xml") && lower.contains("<svg")
            {
                Kind::Image("SVG")
            } else {
                Kind::Text
            }
        }
        _ => Kind::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_told_apart() {
        assert_eq!(sniff(b""), Kind::Empty);
        assert_eq!(sniff(b"%PDF-1.7\n"), Kind::Pdf);
        assert_eq!(sniff(b"junk before\n%PDF-1.4\n"), Kind::Pdf);
        assert_eq!(sniff(b"PK\x03\x04....word/document.xml"), Kind::Word);
        assert_eq!(sniff(b"PK\x03\x04....xl/workbook.xml"), Kind::Excel);
        assert_eq!(sniff(b"PK\x03\x04....other"), Kind::Zip);
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n...."), Kind::Image("PNG"));
        assert_eq!(sniff(&[0xff, 0xd8, 0xff, 0xe0]), Kind::Image("JPEG"));
        assert_eq!(sniff(b"<!DOCTYPE html><p>"), Kind::Html);
        assert_eq!(sniff(b"minutes of the meeting"), Kind::Text);
        assert_eq!(sniff(&[0, 1, 2, 0xff, 0xfe]), Kind::Unknown);
        assert!(Kind::Word.refusal().contains("save it as a PDF"));
    }
}
