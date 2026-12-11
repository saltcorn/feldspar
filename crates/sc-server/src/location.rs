//! **A visitor's country and region** (TODO-web-analytics WA1.9).
//!
//! Settings → Visitors says where it comes from ([`sc_config::LocationSource`]):
//! nowhere, a header a trusted proxy or CDN adds, or a MaxMind DB file the
//! admin provides. What is found is handed to a module's webhook
//! (`req.country`, `req.region`), to an Astro page (`Astro.request.country`)
//! and to a page script's tag (`data-country`, `data-region`).
//!
//! - **A header is believed only from a trusted proxy**: the socket's peer is
//!   in `trusted_proxies`. Anybody can send `CF-IPCountry: FR`, and a consent
//!   regime decided by it would be the visitor's to pick.
//! - **A GeoIP file is read again when it changes**: each lookup compares the
//!   file's modification time with the one it was read at, which is one `stat`
//!   per lookup, so an admin who replaces the file (a monthly GeoLite2
//!   download) needs no restart. A file that cannot be read keeps the last
//!   one that could, and logs why once per change.
//!
//! A country is ISO 3166-1 alpha-2 (`DE`); `XX` (Cloudflare's "unknown") and
//! anything that is not two letters is no country. A region is ISO 3166-2
//! (`US-CA`): a proxy that sends only the subdivision (`CA`, as both Cloudflare
//! and CloudFront do) has the country put in front of it.

use std::net::IpAddr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::SystemTime;

use axum::http::HeaderMap;
use sc_config::LocationSource;
use serde::Deserialize;

/// Where a visitor is, as far as the server knows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Location {
    /// ISO 3166-1 alpha-2, upper-case.
    pub country: Option<String>,
    /// ISO 3166-2, upper-case: `US-CA`.
    pub region: Option<String>,
}

impl Location {
    /// Whether nothing is known.
    #[cfg(test)]
    pub(crate) fn is_unknown(&self) -> bool {
        self.country.is_none() && self.region.is_none()
    }
}

/// A read MaxMind DB, and the modification time of the file it was read from.
type Loaded = (Option<SystemTime>, Arc<maxminddb::Reader<Vec<u8>>>);

/// A MaxMind DB file and what was last read from it.
struct GeoIp {
    path: String,
    /// The reader, and the modification time of the file it read.
    loaded: Mutex<Option<Loaded>>,
    /// The modification time whose failure was last logged, so a broken file
    /// is reported once, not once per request.
    reported: Mutex<Option<Option<SystemTime>>>,
}

impl GeoIp {
    fn new(path: String) -> GeoIp {
        GeoIp {
            path,
            loaded: Mutex::new(None),
            reported: Mutex::new(None),
        }
    }

    /// The reader for the file as it is now on disk.
    fn reader(&self) -> Option<Arc<maxminddb::Reader<Vec<u8>>>> {
        let modified = std::fs::metadata(&self.path)
            .and_then(|m| m.modified())
            .ok();
        let mut loaded = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, reader)) = loaded.as_ref()
            && *at == modified
        {
            return Some(reader.clone());
        }
        match maxminddb::Reader::open_readfile(&self.path) {
            Ok(reader) => {
                let reader = Arc::new(reader);
                *loaded = Some((modified, reader.clone()));
                Some(reader)
            }
            Err(e) => {
                let mut reported = self.reported.lock().unwrap_or_else(|e| e.into_inner());
                if *reported != Some(modified) {
                    *reported = Some(modified);
                    sc_log::log_error!(
                        "feldspar: the GeoIP file `{}` could not be read: {e}",
                        self.path
                    );
                }
                // The last file that could be read, if any.
                loaded.as_ref().map(|(_, reader)| reader.clone())
            }
        }
    }

    fn locate(&self, ip: IpAddr) -> Location {
        let Some(reader) = self.reader() else {
            return Location::default();
        };
        let Ok(found) = reader.lookup(ip) else {
            return Location::default();
        };
        let Ok(Some(record)) = found.decode::<Record>() else {
            return Location::default();
        };
        let country = record
            .country
            .and_then(|c| c.iso_code)
            .and_then(|c| country_code(&c));
        let region = record
            .subdivisions
            .unwrap_or_default()
            .into_iter()
            .next()
            .and_then(|s| s.iso_code)
            .and_then(|s| region_code(country.as_deref(), &s));
        Location { country, region }
    }
}

/// The part of a GeoLite2 / DB-IP record read here: the country's code and the
/// first (largest) subdivision's.
#[derive(Deserialize)]
struct Record {
    country: Option<Iso>,
    subdivisions: Option<Vec<Iso>>,
}

#[derive(Deserialize)]
struct Iso {
    iso_code: Option<String>,
}

enum Source {
    None,
    Header {
        country: String,
        region: Option<String>,
    },
    GeoIp(GeoIp),
}

/// Where the server finds a visitor's location: Settings → Visitors, live.
pub struct VisitorLocator {
    source: RwLock<Arc<Source>>,
}

impl Default for VisitorLocator {
    fn default() -> Self {
        VisitorLocator {
            source: RwLock::new(Arc::new(Source::None)),
        }
    }
}

impl std::fmt::Debug for VisitorLocator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VisitorLocator")
    }
}

impl VisitorLocator {
    /// Look visitors up from `source` from the next request on.
    pub fn set(&self, source: LocationSource) {
        let source = match source {
            LocationSource::None => Source::None,
            LocationSource::Header { country, region } => Source::Header { country, region },
            LocationSource::GeoIp { path } => Source::GeoIp(GeoIp::new(path)),
        };
        *self.source.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(source);
    }

    /// Where the visitor of one request is: `peer_trusted` says whether the
    /// socket's peer is a trusted proxy (whose headers are believed), and
    /// `client` is the client's address through the trusted proxies.
    pub(crate) fn locate(
        &self,
        headers: &HeaderMap,
        peer_trusted: bool,
        client: Option<IpAddr>,
    ) -> Location {
        let source = self
            .source
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        match &*source {
            Source::None => Location::default(),
            Source::Header { country, region } => {
                if !peer_trusted {
                    return Location::default();
                }
                let header = |name: &str| {
                    headers
                        .get(name)
                        .and_then(|v| v.to_str().ok())
                        .map(str::trim)
                };
                let country = header(country).and_then(country_code);
                let region = region
                    .as_deref()
                    .and_then(header)
                    .and_then(|r| region_code(country.as_deref(), r));
                Location { country, region }
            }
            Source::GeoIp(geoip) => client.map(|ip| geoip.locate(ip)).unwrap_or_default(),
        }
    }
}

/// Check that `path` is a MaxMind DB file the server can read: what a save of
/// Settings → Visitors with `geoip` asks before it is stored.
pub(crate) fn check_geoip_file(path: &str) -> sc_error::Result<()> {
    maxminddb::Reader::open_readfile(path)
        .map(|_| ())
        .map_err(|e| {
            sc_error::Error::invalid(format!(
                "`{path}` is not a GeoIP database this server can read: {e}"
            ))
        })
}

/// `raw` as an ISO 3166-1 alpha-2 code, or `None` for anything else and for
/// `XX`, the "unknown" a CDN sends.
fn country_code(raw: &str) -> Option<String> {
    let code = raw.trim().to_ascii_uppercase();
    (code.len() == 2 && code.bytes().all(|b| b.is_ascii_uppercase()) && code != "XX")
        .then_some(code)
}

/// `raw` as an ISO 3166-2 code: `US-CA` as it is, `CA` with the country put in
/// front. `None` when it is neither, or a bare subdivision with no country.
fn region_code(country: Option<&str>, raw: &str) -> Option<String> {
    let code = raw.trim().to_ascii_uppercase();
    let subdivision_ok =
        |s: &str| (1..=3).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric());
    match code.split_once('-') {
        Some((prefix, sub)) => (country_code(prefix).is_some()
            && country.is_none_or(|c| c == prefix)
            && subdivision_ok(sub))
        .then_some(code.clone()),
        None => {
            let country = country?;
            subdivision_ok(&code).then(|| format!("{country}-{code}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn codes_are_iso_and_a_bare_subdivision_gets_its_country() {
        assert_eq!(country_code(" de "), Some("DE".into()));
        assert_eq!(country_code("XX"), None);
        assert_eq!(country_code("T1"), None);
        assert_eq!(country_code("DEU"), None);
        assert_eq!(region_code(Some("US"), "ca"), Some("US-CA".into()));
        assert_eq!(region_code(Some("US"), "US-CA"), Some("US-CA".into()));
        assert_eq!(region_code(Some("US"), "GB-ENG"), None);
        assert_eq!(region_code(None, "GB-ENG"), Some("GB-ENG".into()));
        assert_eq!(region_code(None, "CA"), None);
        assert_eq!(region_code(Some("US"), "not a region"), None);
    }

    #[test]
    fn a_header_is_believed_only_from_a_trusted_proxy() {
        let locator = VisitorLocator::default();
        let mut headers = HeaderMap::new();
        headers.insert("cf-ipcountry", HeaderValue::from_static("us"));
        headers.insert("cf-region-code", HeaderValue::from_static("CA"));
        assert!(locator.locate(&headers, true, None).is_unknown());
        locator.set(LocationSource::Header {
            country: "cf-ipcountry".into(),
            region: Some("cf-region-code".into()),
        });
        assert_eq!(
            locator.locate(&headers, true, None),
            Location {
                country: Some("US".into()),
                region: Some("US-CA".into()),
            }
        );
        assert!(locator.locate(&headers, false, None).is_unknown());
    }
}
