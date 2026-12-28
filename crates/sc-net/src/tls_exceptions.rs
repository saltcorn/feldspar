//! Hosts whose TLS certificate is **not verified** (issue #82).
//!
//! An internal system with an expired or self-signed certificate — a
//! firewall's management API, a monitoring server — is reachable from a
//! Saltcorn 1 trigger (`https.Agent({ rejectUnauthorized: false })`) and was
//! not from a Feldspar one: every client verifies, and a code body cannot
//! change that. This is the way to change it, and it belongs to the
//! **operator**, not to the code: a list of hosts in the server's own
//! configuration (`insecure_tls_hosts` in `feldspar.toml`, or
//! `--insecure-tls-host`), so nothing a row, a model or a tenant writes can
//! turn verification off, and a host that is not on the list is verified as it
//! always was.
//!
//! An entry is one of:
//!
//! - a host name, `fw-bca.camdata.de` — that host only (case and a trailing
//!   dot ignored);
//! - a wildcard, `*.camdata.de` — every name **under** the domain, at any
//!   depth, but not `camdata.de` itself (list that too if it is meant);
//! - an address, `10.1.2.3` or `fd00::1`, or a network, `10.0.0.0/8` — matched
//!   against a URL that names an **address**. A name is not resolved to be
//!   matched against a network: what is excepted is what the URL says, so a
//!   DNS answer cannot move a name onto the list.
//!
//! The port is not part of an entry: a host with one bad certificate has it on
//! every port it serves.
//!
//! [`Outbound`] is the client pair a caller holds: the verifying client it
//! always had, and — built on first use, so a server with an empty list builds
//! nothing — one that skips verification, chosen only for a URL on the list.
//! A redirect that client follows must land on the list too; one that leaves
//! it is refused rather than followed unverified.
//!
//! The list is the operator's default. An administrator's own code may also
//! turn verification off for **one request** ([`Verify::Skip`], a code body's
//! `fetch(url, { rejectUnauthorized: false })`, the follow-up to #82): that
//! request goes out on a third client, built on first use like the second,
//! that skips verification for every host and follows the whole redirect chain
//! within the usual limit, because the administrator asked for the request and
//! not for a host.

use std::fmt;
use std::net::IpAddr;
use std::sync::{Arc, OnceLock, RwLock};

use reqwest::Url;
use sc_error::{Error, Result};

use crate::{Redirects, client_builder};

/// The setting's name, as `feldspar.toml` spells it: what an error tells an
/// administrator to change.
pub const SETTING: &str = "insecure_tls_hosts";

/// One entry of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    /// Exactly this name, lower-cased, without a trailing dot.
    Host(String),
    /// Any name ending in `.` + this.
    Under(String),
    /// An address literal within this network.
    Net(IpAddr, u8),
}

/// The hosts certificate verification is skipped for. Empty by default.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TlsExceptions {
    entries: Vec<Entry>,
    /// The entries as written, for the log line and for [`fmt::Display`].
    written: Vec<String>,
}

impl TlsExceptions {
    /// Parse the configured entries. Refuses one that is not a host name, a
    /// `*.` wildcard, an address or a network — and a bare `*`, which would
    /// turn verification off for every host and is not what a list is for.
    pub fn parse<S: AsRef<str>>(items: &[S]) -> Result<TlsExceptions> {
        let mut out = TlsExceptions::default();
        for item in items {
            let raw = item.as_ref().trim();
            if raw.is_empty() {
                continue;
            }
            let entry = parse_entry(raw)?;
            if !out.entries.contains(&entry) {
                out.entries.push(entry);
                out.written.push(raw.to_owned());
            }
        }
        Ok(out)
    }

    /// Whether the list is empty: every certificate is verified.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entries as they were written.
    pub fn entries(&self) -> &[String] {
        &self.written
    }

    /// Whether a request to `url` skips certificate verification.
    pub fn covers(&self, url: &Url) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        let address = crate::literal_ip(url);
        let name = match (address, url.host_str()) {
            (Some(_), _) | (None, None) => None,
            (None, Some(host)) => Some(host.trim_end_matches('.').to_ascii_lowercase()),
        };
        self.entries
            .iter()
            .any(|entry| match (entry, &name, address) {
                (Entry::Host(host), Some(name), _) => host == name,
                // `domain` keeps its leading dot, so `evilexample.com` is not
                // under `example.com`, and the apex is not under itself.
                (Entry::Under(domain), Some(name), _) => {
                    name.len() > domain.len() && name.ends_with(domain.as_str())
                }
                (Entry::Net(net, len), _, Some(ip)) => in_network(ip, *net, *len),
                _ => false,
            })
    }
}

impl fmt::Display for TlsExceptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.written.join(", "))
    }
}

fn parse_entry(raw: &str) -> Result<Entry> {
    let refuse = |why: &str| {
        Err(Error::config(format!(
            "`{raw}` in {SETTING}: {why}; an entry is a host name (`fw.example.com`), a \
             wildcard (`*.example.com`), an address (`10.1.2.3`) or a network (`10.0.0.0/8`)"
        )))
    };
    if raw == "*" || raw == "*." {
        return refuse("that would skip certificate verification for every host");
    }
    if let Some((addr, len)) = raw.split_once('/') {
        let Ok(addr) = addr.trim_matches(['[', ']']).parse::<IpAddr>() else {
            return refuse("the part before `/` is not an address");
        };
        let max = if addr.is_ipv4() { 32 } else { 128 };
        return match len.parse::<u8>() {
            Ok(len) if len <= max => Ok(Entry::Net(addr, len)),
            _ => refuse(&format!("the prefix length must be 0–{max}")),
        };
    }
    if let Ok(addr) = raw.trim_matches(['[', ']']).parse::<IpAddr>() {
        let len = if addr.is_ipv4() { 32 } else { 128 };
        return Ok(Entry::Net(addr, len));
    }
    let lower = raw.trim_end_matches('.').to_ascii_lowercase();
    let (wildcard, name) = match lower.strip_prefix("*.") {
        Some(rest) => (true, rest.to_owned()),
        None => (false, lower),
    };
    let valid_label = |label: &str| {
        !label.is_empty()
            && label.len() <= 63
            && label
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    if name.is_empty() || !name.split('.').all(valid_label) {
        return refuse("it is not a host name (a port, a scheme or a path does not belong in it)");
    }
    Ok(match wildcard {
        true => Entry::Under(format!(".{name}")),
        false => Entry::Host(name),
    })
}

fn in_network(ip: IpAddr, net: IpAddr, len: u8) -> bool {
    // An IPv4-mapped IPv6 literal is the IPv4 address it carries.
    let ip = match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    };
    match (ip, net) {
        (IpAddr::V4(ip), IpAddr::V4(net)) => {
            let mask = u32::MAX.checked_shl(32 - u32::from(len)).unwrap_or(0);
            u32::from(ip) & mask == u32::from(net) & mask
        }
        (IpAddr::V6(ip), IpAddr::V6(net)) => {
            let mask = u128::MAX.checked_shl(128 - u32::from(len)).unwrap_or(0);
            u128::from(ip) & mask == u128::from(net) & mask
        }
        _ => false,
    }
}

/// The process's list, set once by the server from its configuration.
static CONFIGURED: RwLock<Option<Arc<TlsExceptions>>> = RwLock::new(None);

/// Install the configured list for every [`Outbound`] in this process that was
/// not given one of its own. The server calls it at start, from
/// `insecure_tls_hosts`.
pub fn set_tls_exceptions(exceptions: TlsExceptions) {
    let mut slot = CONFIGURED.write().unwrap_or_else(|e| e.into_inner());
    *slot = Some(Arc::new(exceptions));
}

/// The process's list: empty until [`set_tls_exceptions`].
pub fn tls_exceptions() -> Arc<TlsExceptions> {
    CONFIGURED
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default()
}

/// Whether `e` failed because a server's certificate was refused, and if so
/// the verifier's reason (`invalid peer certificate: Expired`).
pub fn certificate_refused(e: &(dyn std::error::Error + 'static)) -> Option<String> {
    let mut source = Some(e);
    let mut found = None;
    while let Some(cause) = source {
        let text = cause.to_string();
        if text.to_ascii_lowercase().contains("certificate") {
            // The innermost one that says so is the verifier's own words.
            found = Some(text);
        }
        source = cause.source();
    }
    found
}

/// The sentence an error carries when a certificate was refused: what was
/// wrong, and the one setting that changes it.
pub fn certificate_hint(url: &Url, reason: &str) -> String {
    let host = url.host_str().unwrap_or("the server");
    format!(
        "the TLS certificate of {host} was not accepted ({reason}). If this is an internal \
         host with a self-signed or expired certificate, the server's operator can list it \
         in `{SETTING}` (feldspar.toml) or with `--insecure-tls-host` to skip the check for it"
    )
}

/// What a request that failed in transport says about why: the whole chain
/// of causes (`error sending request` alone names none), or, when a
/// certificate was refused, which one and the setting that changes it.
pub fn transport_failure(url: &Url, e: &reqwest::Error) -> String {
    match certificate_refused(e) {
        Some(reason) => certificate_hint(url, &reason),
        None => sc_error::format_causes(e),
    }
}

/// Where an [`Outbound`]'s list comes from.
#[derive(Clone)]
enum Source {
    /// The process's ([`tls_exceptions`]), read at every request, so a client
    /// built before the server installed it still sees it.
    Process,
    /// Its own (a test, or a caller with a list of its own).
    Fixed(Arc<TlsExceptions>),
}

impl Source {
    fn get(&self) -> Arc<TlsExceptions> {
        match self {
            Source::Process => tls_exceptions(),
            Source::Fixed(list) => Arc::clone(list),
        }
    }
}

/// How a client is made from a builder: what the caller sets on top of
/// [`client_builder`], then built.
type Make = dyn Fn(reqwest::ClientBuilder) -> Result<reqwest::Client> + Send + Sync;

/// Whether one request verifies the server's certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Verify {
    /// Verify, unless the operator's list covers the URL: what every request
    /// does unless its caller says otherwise.
    #[default]
    Listed,
    /// Do not verify, whatever the list says, and on every redirect hop. Only
    /// for a request an administrator wrote (a code body's `fetch()` with
    /// `rejectUnauthorized: false`).
    Skip,
}

struct Inner {
    verified: reqwest::Client,
    unverified: OnceLock<std::result::Result<reqwest::Client, String>>,
    /// The client for [`Verify::Skip`]: no verification and no list check on a
    /// redirect. Built on first use.
    forced: OnceLock<std::result::Result<reqwest::Client, String>>,
    make: Box<Make>,
    redirects: Redirects,
    source: Source,
}

/// A verifying HTTP client, and the one that does not for the hosts on the
/// list. Cheap to clone.
#[derive(Clone)]
pub struct Outbound {
    inner: Arc<Inner>,
}

impl Outbound {
    /// Build the verifying client now (a TLS stack that cannot be initialised
    /// fails here, at boot), and the other on first use, reading the process's
    /// list ([`tls_exceptions`]) at every request.
    ///
    /// `make` sets what the caller needs on [`client_builder`]'s builder and
    /// builds it; it must not set a redirect policy, which is `redirects`
    /// here, because the unverified client's must refuse a hop off the list.
    pub fn new<F>(make: F, redirects: Redirects) -> Result<Outbound>
    where
        F: Fn(reqwest::ClientBuilder) -> Result<reqwest::Client> + Send + Sync + 'static,
    {
        Outbound::build(Box::new(make), redirects, Source::Process)
    }

    /// [`new`](Self::new), with a list of its own rather than the process's.
    pub fn with_exceptions<F>(
        make: F,
        redirects: Redirects,
        exceptions: TlsExceptions,
    ) -> Result<Outbound>
    where
        F: Fn(reqwest::ClientBuilder) -> Result<reqwest::Client> + Send + Sync + 'static,
    {
        Outbound::build(
            Box::new(make),
            redirects,
            Source::Fixed(Arc::new(exceptions)),
        )
    }

    fn build(make: Box<Make>, redirects: Redirects, source: Source) -> Result<Outbound> {
        let verified = make(client_builder().redirect(match redirects {
            Redirects::None => reqwest::redirect::Policy::none(),
            Redirects::Follow(max) => reqwest::redirect::Policy::limited(max),
        }))?;
        Ok(Outbound {
            inner: Arc::new(Inner {
                verified,
                unverified: OnceLock::new(),
                forced: OnceLock::new(),
                make,
                redirects,
                source,
            }),
        })
    }

    /// The client a request to `url` is sent with: the unverified one when the
    /// list covers it, the verifying one otherwise.
    pub fn client_for(&self, url: &Url) -> Result<reqwest::Client> {
        if !self.inner.source.get().covers(url) {
            return Ok(self.inner.verified.clone());
        }
        self.unverified()
    }

    /// Whether a request to `url` skips verification.
    pub fn skips_verification(&self, url: &Url) -> bool {
        self.inner.source.get().covers(url)
    }

    /// A request to `url`, on the client [`client_for`](Self::client_for)
    /// chooses.
    pub fn request(&self, method: reqwest::Method, url: Url) -> Result<reqwest::RequestBuilder> {
        let client = self.client_for(&url)?;
        crate::count(&url);
        Ok(client.request(method, url))
    }

    /// A request to `url` with verification chosen by `verify`:
    /// [`Verify::Listed`] is [`request`](Self::request), and [`Verify::Skip`]
    /// goes out unverified, to this host and to every host a redirect leads to.
    ///
    /// The client for `Skip` is built by the same `make` as the others, so
    /// whatever `make` sets (a resolver, a timeout) is set on it too.
    pub fn request_with(
        &self,
        method: reqwest::Method,
        url: Url,
        verify: Verify,
    ) -> Result<reqwest::RequestBuilder> {
        match verify {
            Verify::Listed => self.request(method, url),
            Verify::Skip => {
                let client = self.forced()?;
                crate::count(&url);
                Ok(client.request(method, url))
            }
        }
    }

    fn forced(&self) -> Result<reqwest::Client> {
        let built = self.inner.forced.get_or_init(|| {
            let builder = client_builder()
                .tls_danger_accept_invalid_certs(true)
                .redirect(match self.inner.redirects {
                    Redirects::None => reqwest::redirect::Policy::none(),
                    Redirects::Follow(max) => reqwest::redirect::Policy::limited(max),
                });
            (self.inner.make)(builder).map_err(|e| e.to_string())
        });
        built.clone().map_err(Error::config)
    }

    fn unverified(&self) -> Result<reqwest::Client> {
        let built = self.inner.unverified.get_or_init(|| {
            let builder = client_builder()
                .tls_danger_accept_invalid_certs(true)
                .redirect(unverified_redirects(
                    self.inner.redirects,
                    self.inner.source.clone(),
                ));
            (self.inner.make)(builder).map_err(|e| e.to_string())
        });
        built.clone().map_err(Error::config)
    }
}

/// The redirect rule of a client that skips verification: a hop must land on
/// the list too, or the request fails — following it would send the request,
/// and whatever credentials it carries, to a host nobody excepted, unverified.
fn unverified_redirects(redirects: Redirects, source: Source) -> reqwest::redirect::Policy {
    match redirects {
        Redirects::None => reqwest::redirect::Policy::none(),
        Redirects::Follow(max) => reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= max {
                return attempt.error(format!("more than {max} redirects"));
            }
            if !source.get().covers(attempt.url()) {
                let to = attempt.url().to_string();
                return attempt.error(format!(
                    "a redirect to {to}, which is not in {SETTING}: a request whose \
                     certificate was not verified is not followed to a host that is"
                ));
            }
            attempt.follow()
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn names_wildcards_addresses_and_networks_are_matched_as_written() {
        let list = TlsExceptions::parse(&[
            "fw-bca.camdata.de",
            "*.intra.example.com",
            "10.0.0.0/8",
            "192.168.1.7",
            "fd00::/8",
        ])
        .unwrap();
        for covered in [
            "https://fw-bca.camdata.de:8081/prod/check_mk/api/1.0/version",
            "https://FW-BCA.camdata.de./x",
            "https://a.intra.example.com/",
            "https://a.b.intra.example.com/",
            "https://10.20.30.40/",
            "https://192.168.1.7:8443/",
            "https://[fd12::1]/",
            "https://[::ffff:10.1.1.1]/",
        ] {
            assert!(list.covers(&url(covered)), "{covered}");
        }
        for verified in [
            "https://fw-bcb.camdata.de/",
            "https://camdata.de/",
            "https://intra.example.com/",
            "https://evilintra.example.com/",
            "https://11.0.0.1/",
            "https://192.168.1.8/",
            "https://[fe80::1]/",
            // A name is not resolved to be matched against a network.
            "https://10.0.0.1.nip.io/",
        ] {
            assert!(!list.covers(&url(verified)), "{verified}");
        }
        assert!(!TlsExceptions::default().covers(&url("https://10.0.0.1/")));
    }

    #[test]
    fn an_entry_that_is_not_a_host_is_refused_by_name() {
        for bad in [
            "*",
            "https://fw.example.com",
            "fw.example.com:8081",
            "fw.example.com/path",
            "10.0.0.0/33",
            "nonsense/8",
            "*.",
        ] {
            let err = TlsExceptions::parse(&[bad]).unwrap_err().to_string();
            assert!(err.contains(SETTING), "{bad}: {err}");
        }
        let list = TlsExceptions::parse(&["a.example", " a.example ", "", "A.EXAMPLE."]).unwrap();
        assert_eq!(list.entries(), ["a.example"]);
    }

    #[test]
    fn a_certificate_failure_is_found_in_the_chain_of_causes() {
        #[derive(Debug)]
        struct E(&'static str, Option<Box<E>>);
        impl fmt::Display for E {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.0)
            }
        }
        impl std::error::Error for E {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                self.1.as_deref().map(|e| e as _)
            }
        }
        let e = E(
            "error sending request for url",
            Some(Box::new(E(
                "client error (Connect)",
                Some(Box::new(E("invalid peer certificate: Expired", None))),
            ))),
        );
        assert_eq!(
            certificate_refused(&e).as_deref(),
            Some("invalid peer certificate: Expired")
        );
        assert_eq!(certificate_refused(&E("connection refused", None)), None);
    }
}
