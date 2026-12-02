//! The Visitors settings: where the server learns a visitor's **country and
//! region** (TODO-web-analytics WA1.9).
//!
//! A facility shipped to many instances has to decide some things per visitor
//! by where they are (a consent regime, WA2.3), and the server is the only
//! place that can know it without asking the browser. It has three ways:
//!
//! - **`none`** (the default): it does not know, and says `null`.
//! - **`header`**: a CDN or proxy in front of it says, in a header it adds —
//!   Cloudflare's `CF-IPCountry` and `CF-Region-Code`, CloudFront's
//!   `CloudFront-Viewer-Country` and `CloudFront-Viewer-Country-Region`. The
//!   two header names are settings. A header is believed only from an address
//!   in `trusted_proxies`, because anybody can send one.
//! - **`geoip`**: a MaxMind DB file the admin provides (GeoLite2 or DB-IP
//!   Lite, Country or City), looked up by the client's address. Nothing is
//!   downloaded; the file is read again when it changes on disk.
//!
//! What it knows is ISO 3166-1 (`DE`) for the country and ISO 3166-2
//! (`US-CA`) for the region. Reading the settings checks their shape; that a
//! `geoip` file opens is the server's to check, on save, because the reader is
//! the server's.

use sc_catalog::Catalog;
use sc_error::{Error, Result};
use sc_types::{Attrs, BasicType, FormField};
use serde_json::Value as Json;

use crate::defs::{ConfigDef, ConfigSection};

/// The section's name.
pub const VISITORS_SECTION: &str = "visitors";
/// Where a visitor's location comes from: `none`, `header` or `geoip`.
pub const VISITOR_LOCATION: &str = "visitor_location";
/// With `header`: the header carrying the country.
pub const VISITOR_COUNTRY_HEADER: &str = "visitor_country_header";
/// With `header`: the header carrying the region (empty: none does).
pub const VISITOR_REGION_HEADER: &str = "visitor_region_header";
/// With `geoip`: the MaxMind DB file's path on the server.
pub const VISITOR_GEOIP_FILE: &str = "visitor_geoip_file";

/// The country header when none is named: Cloudflare's.
pub const DEFAULT_COUNTRY_HEADER: &str = "cf-ipcountry";
/// The region header when none is named: Cloudflare's (with its "Add visitor
/// location headers" managed transform on).
pub const DEFAULT_REGION_HEADER: &str = "cf-region-code";

/// Where the server learns a visitor's location.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LocationSource {
    /// It does not.
    #[default]
    None,
    /// From headers a trusted proxy adds: their names, lower-cased.
    Header {
        /// The header with the country.
        country: String,
        /// The header with the region, if any.
        region: Option<String>,
    },
    /// From a MaxMind DB file.
    GeoIp {
        /// Its path.
        path: String,
    },
}

/// The visitors settings, as one section of the settings screen.
pub fn visitors_section() -> ConfigSection {
    ConfigSection {
        name: VISITORS_SECTION,
        label: "Visitors",
        description: "Where the server learns which country and region a visitor is in",
        // This instance's own: which proxy it sits behind, and a file on its disk.
        portable: false,
        fields: vec![
            ConfigDef::help(
                FormField::new(VISITOR_LOCATION, BasicType::Text)
                    .label("Visitor location")
                    .labelled_options([
                        ("none", "Not known"),
                        ("header", "From a proxy or CDN header"),
                        ("geoip", "From a GeoIP database file"),
                    ])
                    .default_value("none"),
                "Used by modules that decide per visitor, such as a consent banner. Headers are \
                 believed only from the trusted proxies.",
            ),
            ConfigDef::help(
                FormField::new(VISITOR_COUNTRY_HEADER, BasicType::Text)
                    .label("Country header")
                    .default_value(DEFAULT_COUNTRY_HEADER),
                "Cloudflare: cf-ipcountry. CloudFront: cloudfront-viewer-country.",
            ),
            ConfigDef::help(
                FormField::new(VISITOR_REGION_HEADER, BasicType::Text)
                    .label("Region header")
                    .default_value(DEFAULT_REGION_HEADER),
                "Cloudflare: cf-region-code. CloudFront: cloudfront-viewer-country-region. Empty: \
                 no region.",
            ),
            ConfigDef::help(
                FormField::new(VISITOR_GEOIP_FILE, BasicType::Text)
                    .label("GeoIP database file")
                    .default_value(""),
                "Path of a .mmdb file on the server (GeoLite2 or DB-IP Lite, Country or City). \
                 Read again when it changes.",
            ),
        ],
    }
}

/// A header name as a setting gives it: trimmed, lower-cased, and a token.
fn header_name(key: &str, raw: &str) -> Result<Option<String>> {
    let name = raw.trim().to_ascii_lowercase();
    if name.is_empty() {
        return Ok(None);
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(Error::invalid(format!(
            "`{key}`: `{raw}` is not a header name (letters, digits and `-`)"
        )));
    }
    Ok(Some(name))
}

fn text<'a>(config: &'a Attrs, key: &str) -> Option<&'a str> {
    config.get(key).and_then(Json::as_str)
}

/// Read where a visitor's location comes from out of a settings bag (stored
/// values over the declared defaults).
pub fn location_source_from(config: &Attrs) -> Result<LocationSource> {
    match text(config, VISITOR_LOCATION).map_or("none", str::trim) {
        "" | "none" => Ok(LocationSource::None),
        "header" => {
            let country = header_name(
                VISITOR_COUNTRY_HEADER,
                text(config, VISITOR_COUNTRY_HEADER).unwrap_or(DEFAULT_COUNTRY_HEADER),
            )?
            .ok_or_else(|| {
                Error::invalid(format!(
                    "`{VISITOR_LOCATION}` is `header`, so `{VISITOR_COUNTRY_HEADER}` names the \
                     header the country comes in"
                ))
            })?;
            let region = header_name(
                VISITOR_REGION_HEADER,
                text(config, VISITOR_REGION_HEADER).unwrap_or(DEFAULT_REGION_HEADER),
            )?;
            Ok(LocationSource::Header { country, region })
        }
        "geoip" => {
            let path = text(config, VISITOR_GEOIP_FILE).unwrap_or("").trim();
            if path.is_empty() {
                return Err(Error::invalid(format!(
                    "`{VISITOR_LOCATION}` is `geoip`, so `{VISITOR_GEOIP_FILE}` names the .mmdb \
                     file on the server"
                )));
            }
            Ok(LocationSource::GeoIp {
                path: path.to_owned(),
            })
        }
        other => Err(Error::invalid(format!(
            "`{VISITOR_LOCATION}` is `none`, `header` or `geoip`, not `{other}`"
        ))),
    }
}

/// Read where a visitor's location comes from out of `_fd_config`.
pub async fn location_source(catalog: &Catalog) -> Result<LocationSource> {
    location_source_from(&crate::store::all_config(catalog).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn attrs(value: Json) -> Attrs {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn nothing_stored_is_no_location() {
        assert_eq!(
            location_source_from(&Attrs::new()).unwrap(),
            LocationSource::None
        );
    }

    #[test]
    fn headers_default_to_cloudflares_and_are_checked() {
        assert_eq!(
            location_source_from(&attrs(json!({ VISITOR_LOCATION: "header" }))).unwrap(),
            LocationSource::Header {
                country: "cf-ipcountry".into(),
                region: Some("cf-region-code".into()),
            }
        );
        assert_eq!(
            location_source_from(&attrs(json!({
                VISITOR_LOCATION: "header",
                VISITOR_COUNTRY_HEADER: " CloudFront-Viewer-Country ",
                VISITOR_REGION_HEADER: "",
            })))
            .unwrap(),
            LocationSource::Header {
                country: "cloudfront-viewer-country".into(),
                region: None,
            }
        );
        assert!(
            location_source_from(&attrs(json!({
                VISITOR_LOCATION: "header",
                VISITOR_COUNTRY_HEADER: "x country",
            })))
            .is_err()
        );
    }

    #[test]
    fn geoip_needs_a_file_and_an_unknown_source_is_refused() {
        assert!(location_source_from(&attrs(json!({ VISITOR_LOCATION: "geoip" }))).is_err());
        assert_eq!(
            location_source_from(&attrs(json!({
                VISITOR_LOCATION: "geoip",
                VISITOR_GEOIP_FILE: "/var/lib/geo/country.mmdb",
            })))
            .unwrap(),
            LocationSource::GeoIp {
                path: "/var/lib/geo/country.mmdb".into()
            }
        );
        assert!(location_source_from(&attrs(json!({ VISITOR_LOCATION: "gps" }))).is_err());
    }

    #[test]
    fn the_section_lists_its_four_keys() {
        let section = visitors_section();
        let keys: Vec<&str> = section.fields.iter().map(|d| d.key()).collect();
        assert_eq!(
            keys,
            [
                VISITOR_LOCATION,
                VISITOR_COUNTRY_HEADER,
                VISITOR_REGION_HEADER,
                VISITOR_GEOIP_FILE
            ]
        );
    }
}
