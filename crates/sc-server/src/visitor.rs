//! **The visitor cookie**, host-only or shared (TODO-astro W3.1;
//! TODO-web-analytics WA1.7, WA1.8).
//!
//! A browser's anonymous visitor id — what an A/B test assigns its arm by,
//! what a module's webhook that asks is told (`req.visitor`), what a write
//! carries (`visitor` on an action's argument, `visitor()` in a default) — is
//! kept in one of two cookies:
//!
//! - **`sc_visitor`**, the host's own: what every application has had, and
//!   what it keeps while Settings → Authentication → "Share visitor ids between
//!   applications" is off.
//! - **`sc_visitor_shared`**, scoped to the base domain (`Domain=`, as the
//!   shared session cookie decides it) when the setting is on, so a visitor
//!   who lands on an Astro page from an ad and signs up in a React application
//!   under the same base domain is one visitor. A **different name**, because
//!   a host-only and a domain cookie of one name are both sent, in no reliable
//!   order.
//!
//! **Reading** prefers the shared cookie when the setting is on and the host is
//! under a base domain. A request that carries only a host-only id **adopts**
//! it: that id is the visitor's, and the next response that keeps the visitor
//! sets it as the shared cookie, so a running A/B test keeps its arm. A host
//! under no base domain (a custom domain) has only the host-only cookie.
//!
//! **Off**, the shared cookie is ignored, and expired by the next response
//! that sets a visitor cookie.
//!
//! Nothing is set unless a response keeps the visitor: a framework that read
//! the id ([`sc_app::AppResponse::keeps_visitor`]) or a webhook that answered
//! `visitor: "keep"`. **Forgetting** (`visitor: "forget"`) expires the cookie
//! in both scopes.

use axum::http::HeaderMap;
use axum::http::header;
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::{Cookie, SameSite};

use crate::router::AppState;
use crate::security::{VISITOR_COOKIE, VISITOR_COOKIE_DAYS, new_visitor_id};

/// The name of the visitor cookie scoped to the base domain.
pub const SHARED_VISITOR_COOKIE: &str = "sc_visitor_shared";

/// The visitor of one request: the id it carried, and where a kept id goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Visitor {
    /// The id the request carried, in the cookie that is read.
    carried: Option<String>,
    /// Whether [`carried`](Self::carried) came from the shared cookie.
    from_shared: bool,
    /// The base domain a kept id is scoped to: `Some` while sharing is on and
    /// the host is under one.
    shared_domain: Option<String>,
    /// The host's base domain, whatever the setting: where a shared cookie is
    /// expired from.
    base_domain: Option<String>,
    /// Whether the request carried a shared cookie that is ignored (sharing is
    /// off), which the next cookie set expires.
    stale_shared: bool,
}

/// Whether `value` is an id this server could have minted: 32 lower-case hex
/// digits. Anything else is treated as no cookie, so nobody sees a value a
/// visitor made up the shape of.
fn well_formed(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn carried(jar: &CookieJar, name: &str) -> Option<String> {
    jar.get(name)
        .map(Cookie::value)
        .filter(|v| well_formed(v))
        .map(str::to_owned)
}

impl Visitor {
    /// The visitor of a request to `headers`' host, from `jar`.
    pub(crate) fn of(state: &AppState, headers: &HeaderMap, jar: &CookieJar) -> Visitor {
        let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
        let base_domain = crate::router::base_domain_of(state, host);
        let sharing = state.apps.shared_visitor_cookie();
        let shared_domain = base_domain.clone().filter(|_| sharing);
        let shared = carried(jar, SHARED_VISITOR_COOKIE);
        let own = carried(jar, VISITOR_COOKIE);
        let (carried, from_shared) = match (&shared_domain, shared) {
            (Some(_), Some(id)) => (Some(id), true),
            _ => (own, false),
        };
        let stale_shared = shared_domain.is_none() && jar.get(SHARED_VISITOR_COOKIE).is_some();
        Visitor {
            carried,
            from_shared,
            shared_domain,
            base_domain,
            stale_shared,
        }
    }

    /// The base domain a module's own cookies are scoped to (WA1.7a): the
    /// visitor cookie's, so they reach the same applications it does.
    pub(crate) fn shared_domain(&self) -> Option<&str> {
        self.shared_domain.as_deref()
    }

    /// The id the request carried, if any.
    pub(crate) fn id(&self) -> Option<&str> {
        self.carried.as_deref()
    }

    /// The id the request carried, or a new one: what a framework is handed.
    /// [`keep`](Self::keep) sets the new one only if the answer used it.
    pub(crate) fn id_or_new(&self) -> String {
        self.carried.clone().unwrap_or_else(new_visitor_id)
    }

    /// The cookies that keep `id` as this visitor's: none when the request
    /// already carried it where it is read from; otherwise the cookie it is
    /// read from next time (the shared one when sharing is on, so an adopted
    /// host-only id becomes the shared one), and the expiry of an ignored
    /// shared cookie.
    pub(crate) fn keep(&self, id: &str, secure: bool) -> Vec<Cookie<'static>> {
        let mut out = Vec::new();
        let already = self.carried.as_deref() == Some(id);
        match &self.shared_domain {
            Some(domain) => {
                if !(already && self.from_shared) {
                    out.push(visitor_cookie(
                        SHARED_VISITOR_COOKIE,
                        id,
                        Some(domain),
                        secure,
                    ));
                }
            }
            None => {
                if !already {
                    out.push(visitor_cookie(VISITOR_COOKIE, id, None, secure));
                    if self.stale_shared {
                        out.push(removal(SHARED_VISITOR_COOKIE, self.base_domain.as_deref()));
                    }
                }
            }
        }
        out
    }

    /// The cookies that forget the visitor: both, in both scopes.
    pub(crate) fn forget(&self) -> Vec<Cookie<'static>> {
        let mut out = vec![removal(VISITOR_COOKIE, None)];
        if let Some(domain) = &self.base_domain {
            out.push(removal(SHARED_VISITOR_COOKIE, Some(domain)));
        }
        out
    }
}

/// One of a module's own cookies, as a webhook answered it (WA1.7a): set to
/// `value` for `max_age` seconds (`None`: until the browser closes), or
/// expired for `None` — `HttpOnly`, `SameSite=Lax`, `Secure` on HTTPS, scoped
/// to `domain` (host-only for `None`).
pub(crate) fn module_cookie(
    name: &str,
    set: Option<(String, Option<i64>)>,
    domain: Option<&str>,
    secure: bool,
) -> Cookie<'static> {
    let mut cookie = Cookie::build((name.to_owned(), String::new()))
        .path("/")
        .same_site(SameSite::Lax)
        .http_only(true)
        .secure(secure)
        .build();
    if let Some(domain) = domain {
        cookie.set_domain(domain.to_owned());
    }
    match set {
        Some((value, max_age)) => {
            cookie.set_value(value);
            if let Some(age) = max_age {
                cookie.set_max_age(time::Duration::seconds(age));
            }
        }
        None => cookie.make_removal(),
    }
    cookie
}

/// A visitor cookie: `HttpOnly` (Safari deletes what a script writes after a
/// week without a visit), a year long, and `SameSite=Lax` — a visitor arriving
/// from a search result or an advert is exactly the one to recognise.
fn visitor_cookie(
    name: &'static str,
    id: &str,
    domain: Option<&str>,
    secure: bool,
) -> Cookie<'static> {
    let mut cookie = Cookie::build((name, id.to_owned()))
        .path("/")
        .same_site(SameSite::Lax)
        .http_only(true)
        .secure(secure)
        .build();
    if let Some(domain) = domain {
        cookie.set_domain(domain.to_owned());
    }
    cookie.set_max_age(time::Duration::days(VISITOR_COOKIE_DAYS));
    cookie
}

/// The cookie that expires `name` in `domain`'s scope (host-only for `None`).
fn removal(name: &'static str, domain: Option<&str>) -> Cookie<'static> {
    let mut cookie = Cookie::build((name, "")).path("/").build();
    if let Some(domain) = domain {
        cookie.set_domain(domain.to_owned());
    }
    cookie.make_removal();
    cookie
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0123456789abcdef0123456789abcdef";
    const B: &str = "fedcba9876543210fedcba9876543210";

    fn visitor(carried: Option<&str>, from_shared: bool, shared: bool, stale: bool) -> Visitor {
        Visitor {
            carried: carried.map(str::to_owned),
            from_shared,
            shared_domain: shared.then(|| "example.com".to_owned()),
            base_domain: Some("example.com".to_owned()),
            stale_shared: stale,
        }
    }

    fn names(cookies: &[Cookie<'_>]) -> Vec<String> {
        cookies
            .iter()
            .map(|c| {
                format!(
                    "{}{}{}",
                    c.name(),
                    c.domain().map(|d| format!("@{d}")).unwrap_or_default(),
                    if c.value().is_empty() {
                        " (expired)"
                    } else {
                        ""
                    }
                )
            })
            .collect()
    }

    #[test]
    fn only_a_well_formed_id_is_read() {
        assert!(well_formed(A));
        assert!(!well_formed("0123"));
        assert!(!well_formed(&A.to_uppercase()));
    }

    #[test]
    fn a_carried_id_sets_nothing_and_a_new_one_is_set_where_it_is_read() {
        // Host-only: nothing to set for the id it carried; a new one is set.
        let host = visitor(Some(A), false, false, false);
        assert!(host.keep(A, true).is_empty());
        assert_eq!(
            names(&visitor(None, false, false, false).keep(B, true)),
            ["sc_visitor"]
        );
        // Shared: the shared id is read and needs nothing.
        assert!(visitor(Some(A), true, true, false).keep(A, true).is_empty());
        let new = visitor(None, false, true, false).keep(B, false);
        assert_eq!(names(&new), ["sc_visitor_shared@example.com"]);
        assert!(new[0].http_only().unwrap_or(false));
        assert_eq!(new[0].same_site(), Some(SameSite::Lax));
    }

    #[test]
    fn a_host_only_id_is_adopted_and_an_ignored_shared_one_expired() {
        // Sharing on, the request carried only a host-only id: kept, it is set
        // as the shared cookie, so the visitor keeps their id.
        let adopting = visitor(Some(A), false, true, false);
        assert_eq!(adopting.id(), Some(A));
        assert_eq!(
            names(&adopting.keep(A, true)),
            ["sc_visitor_shared@example.com"]
        );
        // Sharing off, a shared cookie came too: ignored, and expired when a
        // new host-only id is set.
        let stale = visitor(None, false, false, true);
        assert_eq!(
            names(&stale.keep(B, true)),
            ["sc_visitor", "sc_visitor_shared@example.com (expired)"]
        );
    }

    #[test]
    fn a_host_under_no_base_domain_keeps_its_own_cookie_even_when_sharing() {
        // A custom domain: no base domain, so nothing to share across, and
        // nothing shared to expire.
        let custom = Visitor {
            carried: None,
            from_shared: false,
            shared_domain: None,
            base_domain: None,
            stale_shared: false,
        };
        assert_eq!(names(&custom.keep(A, true)), ["sc_visitor"]);
        assert_eq!(names(&custom.forget()), ["sc_visitor (expired)"]);
    }

    #[test]
    fn forgetting_expires_both_scopes() {
        assert_eq!(
            names(&visitor(Some(A), true, true, false).forget()),
            [
                "sc_visitor (expired)",
                "sc_visitor_shared@example.com (expired)"
            ]
        );
    }
}
