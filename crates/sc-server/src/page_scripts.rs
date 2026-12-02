//! **Module page scripts** in an application's pages (TODO-web-analytics
//! WA1.2, WA1.4).
//!
//! A module supplies a script ([`sc_module::page_scripts`]); an admin switches
//! it on for an application (its `page_scripts` attribute). From then on:
//!
//! - **The script is served** at `/_feldspar/s/<module segment>/<name>.<hash>.js`
//!   on every host ([`SCRIPT_ROUTE`]), from the set the last module reload read
//!   — no worker call — as `immutable`, because the hash is of the source. A
//!   stale hash is a 404, and so is a script no module supplies any more. The
//!   path is same-origin, so `script-src 'self'` already allows it.
//! - **Every HTML page** the application's framework answers — an SPA's
//!   `index.html` and fallback, an Astro page rendered, prerendered or
//!   refreshed, a 404 or 500 page, a Saltcorn UI page — gets a
//!   `<script defer src="…">` per enabled script before `</head>` (or, with no
//!   head, just inside `<body>`). It is done once, here, after the framework
//!   answered, so no framework knows about it and the render cache keeps the
//!   page as the framework made it. A **fragment** (HTML with neither a head
//!   nor a body) and anything that is not HTML are left alone.
//!
//! **What a tag carries.** Each cookie the script declared, when the request
//! has it, as `data-cookie-<name>`: a choice the server stored `HttpOnly` that
//! the script needs to read. And the visitor's country and region, as
//! `data-country` and `data-region`, when the server knows them
//! (TODO-web-analytics WA1.9, [`crate::location`]). A page whose tag carries
//! such a value is the visitor's own, so it is made `private`; one whose
//! scripts declare cookies at all varies by `Cookie`.
//!
//! **ETags.** A page with the tags is not the bytes the framework tagged, so
//! its `ETag` gets a suffix (`"…-ps<hash>"`), the hash being of the tags
//! themselves — switching a script on or off, a new version of one, or a
//! changed cookie value is a new tag. A revalidation carrying a suffix that is
//! still current has it removed before the framework sees `If-None-Match`, so
//! a page that has not changed is still a `304`.

use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use axum_extra::extract::CookieJar;
use sc_app::{AppRequest, AppResponse, Application};
use sha2::{Digest, Sha256};

use crate::router::{AppState, json_error};

/// The route a page script is served at.
pub const SCRIPT_ROUTE: &str = "/_feldspar/s/{module}/{file}";

/// What marks an entity tag as carrying page scripts: `"abc"` becomes
/// `"abc-ps<hash>"`.
const ETAG_MARK: &str = "-ps";

/// `GET /_feldspar/s/{module}/{file}`: one module's page script, at the
/// version its URL names.
pub(crate) async fn script(
    State(state): State<AppState>,
    AxumPath((module, file)): AxumPath<(String, String)>,
) -> Response {
    let found = state.apps.modules().and_then(|modules| {
        modules
            .page_scripts()
            .iter()
            .find(|s| s.is_at(&module, &file))
            .map(|s| s.source.clone())
    });
    let Some(source) = found else {
        return json_error(StatusCode::NOT_FOUND, "no such page script");
    };
    let mut response = Response::new(Body::from(source));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/javascript; charset=utf-8"),
    );
    // The URL changes with the source, so this one never does.
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

/// The page scripts one request to an application adds to its HTML pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PageScriptTags {
    /// The `<script>` elements, one per enabled script.
    html: String,
    /// The hash of [`html`](Self::html) the page's `ETag` is suffixed with.
    suffix: String,
    /// Whether a tag carries a value of this visitor's (a cookie's, their
    /// location).
    private: bool,
    /// Whether any enabled script declared cookies, so the page varies by them.
    vary_cookie: bool,
}

/// The tags `app` adds to its pages for this request, or `None` when it has
/// switched on no script that is installed — which is every application that
/// never switched one on, and serves exactly the bytes it did before.
pub(crate) fn tags_for(
    state: &AppState,
    app: &Application,
    jar: &CookieJar,
    location: &crate::location::Location,
) -> Option<PageScriptTags> {
    let enabled = app.page_scripts();
    if enabled.is_empty() {
        return None;
    }
    let loaded = state.apps.modules()?.page_scripts();
    let mut html = String::new();
    // Where the visitor is, on every tag: each script reads its own.
    let mut place = String::new();
    for (name, value) in [("country", &location.country), ("region", &location.region)] {
        if let Some(value) = value {
            place.push_str(" data-");
            place.push_str(name);
            place.push_str("=\"");
            place.push_str(&escape_attribute(value));
            place.push('"');
        }
    }
    let mut private = !place.is_empty();
    let mut vary_cookie = false;
    for key in &enabled {
        // A key whose module is not installed (any more) adds nothing.
        let Some(script) = loaded.iter().find(|s| &s.key() == key) else {
            continue;
        };
        html.push_str("<script defer src=\"");
        html.push_str(&escape_attribute(&script.path()));
        html.push('"');
        html.push_str(&place);
        for name in &script.cookies {
            vary_cookie = true;
            if let Some(cookie) = jar.get(name) {
                private = true;
                html.push_str(" data-cookie-");
                html.push_str(name);
                html.push_str("=\"");
                html.push_str(&escape_attribute(cookie.value()));
                html.push('"');
            }
        }
        html.push_str("></script>");
    }
    if html.is_empty() {
        return None;
    }
    let digest = Sha256::digest(html.as_bytes());
    let suffix = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
    Some(PageScriptTags {
        html,
        suffix,
        private,
        vary_cookie,
    })
}

impl PageScriptTags {
    /// Take this request's suffix off the tags in its `If-None-Match`, so the
    /// framework compares the page it would serve with the one the browser
    /// has. Returns whether one was: a `304` then carries it back.
    pub(crate) fn unsuffix_request(&self, req: &mut AppRequest) -> bool {
        let Some(value) = req.headers.get("if-none-match") else {
            return false;
        };
        let ours = format!("{ETAG_MARK}{}\"", self.suffix);
        let mut stripped = false;
        let tags: Vec<String> = value
            .split(',')
            .map(|tag| {
                let tag = tag.trim();
                match tag.strip_suffix(&ours) {
                    Some(head) => {
                        stripped = true;
                        format!("{head}\"")
                    }
                    None => tag.to_owned(),
                }
            })
            .collect();
        if stripped {
            req.headers
                .insert("if-none-match".to_owned(), tags.join(", "));
        }
        stripped
    }

    /// Add the tags to `resp`, when it is an HTML page; `revalidated` is what
    /// [`unsuffix_request`](Self::unsuffix_request) answered.
    pub(crate) fn apply(&self, resp: &mut AppResponse, revalidated: bool) {
        if !is_html(&resp.content_type) {
            return;
        }
        let changed = if resp.status == 304 {
            // The page the browser has is one with the tags, when its tag
            // carried our suffix: keep it saying so.
            revalidated
        } else {
            match insert_tags(&resp.body, &self.html) {
                Some(body) => {
                    resp.body = body.into();
                    true
                }
                // A fragment, or an empty body (a `HEAD`).
                None => false,
            }
        };
        if !changed {
            return;
        }
        for (name, value) in &mut resp.headers {
            if name.eq_ignore_ascii_case("etag") {
                *value = suffixed_etag(value, &self.suffix);
            }
        }
        if self.private {
            make_private(&mut resp.headers);
        }
        if self.vary_cookie {
            resp.headers.push(("vary".to_owned(), "Cookie".to_owned()));
        }
    }
}

/// Whether a content type is an HTML document's.
fn is_html(content_type: &str) -> bool {
    content_type
        .split(';')
        .next()
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("text/html"))
}

/// `body` with `tags` before its `</head>`, or just inside its `<body>` when it
/// has no head; `None` for HTML with neither — a fragment, or nothing.
fn insert_tags(body: &[u8], tags: &str) -> Option<Vec<u8>> {
    let at = find_ascii_ci(body, b"</head").or_else(|| {
        let open = find_ascii_ci(body, b"<body")?;
        // `<body` must be the tag's whole name, not `<bodyguard>`.
        let next = *body.get(open + 5)?;
        if !(next == b'>' || next == b'/' || next.is_ascii_whitespace()) {
            return None;
        }
        let close = body[open..].iter().position(|&b| b == b'>')?;
        Some(open + close + 1)
    })?;
    let mut out = Vec::with_capacity(body.len() + tags.len());
    out.extend_from_slice(&body[..at]);
    out.extend_from_slice(tags.as_bytes());
    out.extend_from_slice(&body[at..]);
    Some(out)
}

/// The first place `needle` (lower-case ASCII) is in `haystack`, case ignored.
fn find_ascii_ci(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle))
}

/// `"abc"` → `"abc-ps<suffix>"`, and `W/"abc"` → `W/"abc-ps<suffix>"`. A
/// value that is not a quoted tag is left as it is.
fn suffixed_etag(tag: &str, suffix: &str) -> String {
    match tag.strip_suffix('"') {
        Some(head) if head.contains('"') => format!("{head}{ETAG_MARK}{suffix}\""),
        _ => tag.to_owned(),
    }
}

/// Mark a response as this visitor's: `public` becomes `private`, and a
/// response that said neither says `private`.
fn make_private(headers: &mut Vec<(String, String)>) {
    let mut found = false;
    for (name, value) in headers.iter_mut() {
        if !name.eq_ignore_ascii_case("cache-control") {
            continue;
        }
        found = true;
        let directives: Vec<String> = value
            .split(',')
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(|d| {
                if d.eq_ignore_ascii_case("public") {
                    "private".to_owned()
                } else {
                    d.to_owned()
                }
            })
            .collect();
        let already = directives
            .iter()
            .any(|d| d.eq_ignore_ascii_case("private") || d.eq_ignore_ascii_case("no-store"));
        *value = if already {
            directives.join(", ")
        } else {
            std::iter::once("private".to_owned())
                .chain(directives)
                .collect::<Vec<_>>()
                .join(", ")
        };
    }
    if !found {
        headers.push(("cache-control".to_owned(), "private".to_owned()));
    }
}

/// `value` as a double-quoted attribute's text.
fn escape_attribute(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(private: bool, vary_cookie: bool) -> PageScriptTags {
        PageScriptTags {
            html: "<script defer src=\"/_feldspar/s/visits/collect.1.js\"></script>".to_owned(),
            suffix: "0a0b0c0d".to_owned(),
            private,
            vary_cookie,
        }
    }

    fn header<'a>(resp: &'a AppResponse, name: &str) -> Vec<&'a str> {
        resp.headers
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }

    #[test]
    fn the_tags_go_before_the_head_closes_or_just_inside_the_body() {
        let t = "<s>";
        assert_eq!(
            insert_tags(b"<html><HEAD><title>x</title></Head><body>", t).unwrap(),
            b"<html><HEAD><title>x</title><s></Head><body>"
        );
        assert_eq!(
            insert_tags(b"<!doctype html><body class=\"a\"><p>", t).unwrap(),
            b"<!doctype html><body class=\"a\"><s><p>"
        );
        assert_eq!(insert_tags(b"<BODY><p>", t).unwrap(), b"<BODY><s><p>");
        // A fragment, or something that only looks like a body.
        assert!(insert_tags(b"<li data-key=\"1\">One</li>", t).is_none());
        assert!(insert_tags(b"<bodyguard>", t).is_none());
        assert!(insert_tags(b"", t).is_none());
    }

    #[test]
    fn a_page_gets_the_tags_and_a_suffixed_etag_and_a_fragment_nothing() {
        let mut page = AppResponse::html(200, "<html><head></head><body></body></html>")
            .header("ETag", "\"abc\"")
            .header("cache-control", "public, max-age=0, must-revalidate");
        tags(false, false).apply(&mut page, false);
        assert_eq!(
            page.body.as_ref(),
            b"<html><head><script defer src=\"/_feldspar/s/visits/collect.1.js\"></script>\
              </head><body></body></html>"
        );
        assert_eq!(header(&page, "etag"), ["\"abc-ps0a0b0c0d\""]);
        assert_eq!(
            header(&page, "cache-control"),
            ["public, max-age=0, must-revalidate"]
        );
        assert!(header(&page, "vary").is_empty());

        let mut fragment = AppResponse::html(200, "<li>One</li>").header("etag", "\"f\"");
        tags(true, true).apply(&mut fragment, false);
        assert_eq!(fragment.body.as_ref(), b"<li>One</li>");
        assert_eq!(header(&fragment, "etag"), ["\"f\""]);
        assert!(header(&fragment, "cache-control").is_empty());

        let mut json = AppResponse::ok("application/json", "{}".into());
        tags(true, true).apply(&mut json, false);
        assert_eq!(json.body.as_ref(), b"{}");
        assert!(json.headers.is_empty());
    }

    #[test]
    fn a_visitors_values_make_the_page_private_and_vary_by_cookie() {
        let mut page = AppResponse::html(200, "<head></head>")
            .header("cache-control", "public, max-age=0, must-revalidate");
        tags(true, true).apply(&mut page, false);
        assert_eq!(
            header(&page, "cache-control"),
            ["private, max-age=0, must-revalidate"]
        );
        assert_eq!(header(&page, "vary"), ["Cookie"]);
        let mut bare = AppResponse::html(200, "<head></head>");
        tags(true, false).apply(&mut bare, false);
        assert_eq!(header(&bare, "cache-control"), ["private"]);
        let mut stored =
            AppResponse::html(200, "<head></head>").header("Cache-Control", "no-store");
        tags(true, false).apply(&mut stored, false);
        assert_eq!(header(&stored, "cache-control"), ["no-store"]);
    }

    #[test]
    fn a_revalidation_with_the_current_suffix_reaches_the_framework_without_it() {
        let t = tags(false, false);
        let mut req = AppRequest::get("/");
        req.headers.insert(
            "if-none-match".to_owned(),
            "\"abc-ps0a0b0c0d\", W/\"w-ps0a0b0c0d\", \"old-psffffffff\"".to_owned(),
        );
        assert!(t.unsuffix_request(&mut req));
        assert_eq!(
            req.headers["if-none-match"],
            "\"abc\", W/\"w\", \"old-psffffffff\""
        );
        // The framework's `304` goes back with the suffix it was asked with.
        let mut not_modified = AppResponse::with_status(304, "text/html", bytes::Bytes::new())
            .header("etag", "\"abc\"");
        t.apply(&mut not_modified, true);
        assert_eq!(header(&not_modified, "etag"), ["\"abc-ps0a0b0c0d\""]);

        // A tag from before the script was switched on is not ours: the
        // framework sees it as it was, and does not match it.
        let mut before = AppRequest::get("/");
        before
            .headers
            .insert("if-none-match".to_owned(), "\"abc\"".to_owned());
        assert!(!t.unsuffix_request(&mut before));
        assert_eq!(before.headers["if-none-match"], "\"abc\"");
        let mut plain = AppResponse::with_status(304, "text/html", bytes::Bytes::new())
            .header("etag", "\"abc\"");
        t.apply(&mut plain, false);
        assert_eq!(header(&plain, "etag"), ["\"abc\""]);
    }

    #[test]
    fn a_weak_tag_keeps_its_weakness_and_an_attribute_is_escaped() {
        assert_eq!(suffixed_etag("W/\"a\"", "1"), "W/\"a-ps1\"");
        assert_eq!(suffixed_etag("bare", "1"), "bare");
        assert_eq!(escape_attribute("a\"<b>&"), "a&quot;&lt;b&gt;&amp;");
    }
}
