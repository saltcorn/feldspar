//! The admin UI's branding: the name and icon at the top of its sidebar and on
//! its sign-in page (Settings → System).
//!
//! Both belong to the **installation**, not to an application: the admin UI sits
//! above every application, and its sign-in page is shown before anybody has
//! chosen one. So they live here, in `_fd_config`, and not in an application's
//! config (`site_name` is an application's own name) or a file store (which
//! belongs to an application, and whose files are not readable by somebody who
//! has not signed in).
//!
//! The icon is stored **in the row**, as base64, for the reason every other
//! setting is a row: every node against the same database serves the same
//! icon, and a backup carries it. That is only reasonable for a small file, so
//! an icon is capped at [`MAX_BRAND_ICON_BYTES`] — a sidebar mark is a few
//! kilobytes. Its type is read from its bytes ([`sniff_image`]), never taken
//! from the uploader, and only the image types a browser shows in an `<img>`
//! are accepted.
//!
//! The stored value carries a digest of the bytes, the icon's
//! [`version`](BrandIcon::version): the icon's URL names it, so a browser may
//! cache the icon for good and still sees a new one the moment it is replaced.
//!
//! Neither key is on a settings form ([`internal_defs`](crate::internal_defs)):
//! a `FormField` has no file control, and the System tab edits them with
//! [`set_brand_name`], [`set_brand_icon`] and [`clear_brand_icon`]. Unset, the
//! admin UI shows the Saltcorn Feldspar mark, as it did before either existed.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use sc_catalog::Catalog;
use sc_error::{Error, Result};
use sc_types::{BasicType, FormField};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

use crate::defs::ConfigDef;

/// The name shown in place of "Saltcorn Feldspar". Unset: that wordmark.
pub const ADMIN_BRAND_NAME: &str = "admin_brand_name";
/// The icon shown in place of the Saltcorn mark: `{mime, data, version}`, the
/// bytes base64 in `data`. Unset: the Saltcorn mark.
pub const ADMIN_BRAND_ICON: &str = "admin_brand_icon";

/// The longest name, in characters: it has to fit the sidebar's width.
pub const MAX_BRAND_NAME_CHARS: usize = 60;
/// The largest icon, in bytes. It is stored in a configuration row and read on
/// each request for it, so it is held to the size of a logo, not a photograph.
pub const MAX_BRAND_ICON_BYTES: usize = 256 * 1024;

/// The keys' declarations, for [`internal_defs`](crate::internal_defs).
pub(crate) fn branding_defs() -> Vec<ConfigDef> {
    vec![
        ConfigDef::new(FormField::new(ADMIN_BRAND_NAME, BasicType::Text).label("Admin UI name")),
        ConfigDef::new(FormField::new(ADMIN_BRAND_ICON, BasicType::Json).label("Admin UI icon")),
    ]
}

/// What the admin UI is branded with. `None` in either place is the default.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Branding {
    /// The name, trimmed and never empty.
    pub name: Option<String>,
    /// The icon's [`version`](BrandIcon::version), when there is one: enough to
    /// build its URL without reading its bytes.
    pub icon_version: Option<String>,
}

/// The uploaded icon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrandIcon {
    /// Its media type, as [`sniff_image`] read it from the bytes.
    pub mime: &'static str,
    /// The file.
    pub bytes: Vec<u8>,
    /// The first 16 hex digits of the bytes' SHA-256: changes when the icon does.
    pub version: String,
}

/// The installation's branding. A stored value that is not what this module
/// writes is an error naming the key, as any other mistyped setting is.
pub async fn branding(catalog: &Catalog) -> Result<Branding> {
    let name = match crate::store::stored_config(catalog, ADMIN_BRAND_NAME).await? {
        Some(Json::String(name)) if !name.trim().is_empty() => Some(name.trim().to_owned()),
        _ => None,
    };
    let icon_version = match crate::store::stored_config(catalog, ADMIN_BRAND_ICON).await? {
        Some(stored) => Some(
            stored
                .get("version")
                .and_then(Json::as_str)
                .ok_or_else(|| malformed("it has no version"))?
                .to_owned(),
        ),
        None => None,
    };
    Ok(Branding { name, icon_version })
}

/// The icon, with its bytes, or `None` when none was uploaded.
pub async fn brand_icon(catalog: &Catalog) -> Result<Option<BrandIcon>> {
    let Some(stored) = crate::store::stored_config(catalog, ADMIN_BRAND_ICON).await? else {
        return Ok(None);
    };
    let data = stored
        .get("data")
        .and_then(Json::as_str)
        .ok_or_else(|| malformed("it has no data"))?;
    let bytes = BASE64
        .decode(data)
        .map_err(|e| malformed(&format!("its data is not base64: {e}")))?;
    // The type is read again rather than trusted from the row, so what is
    // served is what the bytes are, whatever wrote the row.
    let mime = sniff_image(&bytes).ok_or_else(|| malformed("it is not an image"))?;
    let version = version_of(&bytes);
    Ok(Some(BrandIcon {
        mime,
        bytes,
        version,
    }))
}

/// Set the name, or with `None` or a blank one, go back to the default.
pub async fn set_brand_name(catalog: &Catalog, name: Option<&str>) -> Result<()> {
    let name = name.map(str::trim).filter(|n| !n.is_empty());
    let Some(name) = name else {
        return crate::store::set_config(catalog, ADMIN_BRAND_NAME, Json::Null).await;
    };
    if name.chars().count() > MAX_BRAND_NAME_CHARS {
        return Err(Error::invalid(format!(
            "the name is longer than {MAX_BRAND_NAME_CHARS} characters"
        )));
    }
    if name.chars().any(char::is_control) {
        return Err(Error::invalid(
            "the name may not contain control characters",
        ));
    }
    crate::store::set_config(catalog, ADMIN_BRAND_NAME, json!(name)).await
}

/// Store `bytes` as the icon, and return it. Refused, with nothing written, when
/// it is larger than [`MAX_BRAND_ICON_BYTES`] or is not a PNG, JPEG, GIF, WebP
/// or SVG image.
pub async fn set_brand_icon(catalog: &Catalog, bytes: Vec<u8>) -> Result<BrandIcon> {
    let icon = brand_icon_from(bytes)?;
    crate::store::set_config(
        catalog,
        ADMIN_BRAND_ICON,
        json!({
            "mime": icon.mime,
            "data": BASE64.encode(&icon.bytes),
            "version": icon.version,
        }),
    )
    .await?;
    Ok(icon)
}

/// Remove the icon: the admin UI shows the Saltcorn mark again.
pub async fn clear_brand_icon(catalog: &Catalog) -> Result<()> {
    crate::store::set_config(catalog, ADMIN_BRAND_ICON, Json::Null).await
}

/// `bytes` checked as an icon: the size cap and the type, read from the bytes.
pub fn brand_icon_from(bytes: Vec<u8>) -> Result<BrandIcon> {
    if bytes.is_empty() {
        return Err(Error::invalid("the icon is empty"));
    }
    if bytes.len() > MAX_BRAND_ICON_BYTES {
        return Err(Error::invalid(format!(
            "the icon is {} KiB; the most an icon may be is {} KiB",
            bytes.len().div_ceil(1024),
            MAX_BRAND_ICON_BYTES / 1024
        )));
    }
    let mime = sniff_image(&bytes)
        .ok_or_else(|| Error::invalid("the icon is not a PNG, JPEG, GIF, WebP or SVG image"))?;
    let version = version_of(&bytes);
    Ok(BrandIcon {
        mime,
        bytes,
        version,
    })
}

/// The media type of an image a browser shows in an `<img>`, read from its
/// first bytes; `None` for anything else.
///
/// SVG has no magic number, so it is recognised as UTF-8 text whose first
/// element is `<svg` (after an XML declaration, a doctype or comments). It is
/// served with a policy that keeps it from running anything when opened on
/// its own (see the route in `sc-server`); in an `<img>` a browser never runs
/// an SVG's scripts.
pub fn sniff_image(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    let text = std::str::from_utf8(bytes).ok()?;
    is_svg(text.strip_prefix('\u{feff}').unwrap_or(text)).then_some("image/svg+xml")
}

/// Whether the first element of `text` is an `<svg>`, skipping what may come
/// before one: whitespace, an XML declaration, a doctype, comments.
fn is_svg(mut text: &str) -> bool {
    loop {
        text = text.trim_start();
        let skipped = if text.starts_with("<?") {
            text.find("?>").map(|end| &text[end + 2..])
        } else if text.starts_with("<!--") {
            text.find("-->").map(|end| &text[end + 3..])
        } else if text.starts_with("<!") {
            text.find('>').map(|end| &text[end + 1..])
        } else {
            let Some(rest) = text.strip_prefix("<svg") else {
                return false;
            };
            return rest.starts_with(|c: char| c.is_whitespace() || c == '>' || c == '/');
        };
        match skipped {
            Some(rest) => text = rest,
            None => return false,
        }
    }
}

fn version_of(bytes: &[u8]) -> String {
    let digest = format!("{:x}", Sha256::digest(bytes));
    digest[..16].to_owned()
}

fn malformed(why: &str) -> Error {
    Error::invalid(format!(
        "the stored `{ADMIN_BRAND_ICON}` is not an icon: {why}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_are_recognised_by_their_bytes() {
        assert_eq!(sniff_image(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(sniff_image(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(sniff_image(b"GIF89a...."), Some("image/gif"));
        assert_eq!(sniff_image(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(
            sniff_image(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"),
            Some("image/svg+xml")
        );
        assert_eq!(
            sniff_image(
                "\u{feff}<?xml version=\"1.0\"?>\n<!-- logo -->\n<!DOCTYPE svg>\n<svg>\n</svg>"
                    .as_bytes()
            ),
            Some("image/svg+xml")
        );
    }

    #[test]
    fn what_is_not_an_image_is_refused() {
        assert_eq!(sniff_image(b"<html><svg></svg></html>"), None);
        assert_eq!(sniff_image(b"<svgfoo>"), None);
        assert_eq!(sniff_image(b"plain text"), None);
        assert_eq!(sniff_image(&[0, 159, 146, 150]), None);
        assert!(brand_icon_from(Vec::new()).is_err());
        assert!(brand_icon_from(b"not an image".to_vec()).is_err());
        let mut big = b"\x89PNG\r\n\x1a\n".to_vec();
        big.resize(MAX_BRAND_ICON_BYTES + 1, 0);
        assert!(brand_icon_from(big).is_err());
    }

    #[test]
    fn the_version_follows_the_bytes() {
        let a = brand_icon_from(b"GIF89a-a".to_vec()).unwrap();
        let b = brand_icon_from(b"GIF89a-b".to_vec()).unwrap();
        assert_eq!(a.version.len(), 16);
        assert_ne!(a.version, b.version);
        assert_eq!(
            a.version,
            brand_icon_from(b"GIF89a-a".to_vec()).unwrap().version
        );
    }
}
