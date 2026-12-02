//! **Page scripts a module supplies** (TODO-web-analytics WA1.1–WA1.4).
//!
//! A module that wants to run in the browser on every page of an application
//! (first-party analytics, a consent banner) declares the script:
//!
//! ```js
//! page_scripts: {
//!   collect: {
//!     description: "Counts page views",
//!     source: "(() => { … })();",
//!     cookies: ["vc_consent"],
//!   },
//! }
//! ```
//!
//! or a function of its configuration returning that object. Nothing changes
//! until an admin switches a script on for an application (`page_scripts` on
//! the application, by [`PageScript::key`]): installing a module is not a
//! decision about what every application's visitors run.
//!
//! A switched-on script is served by the server itself, from memory, at
//! [`PageScript::path`] — `/_feldspar/s/<module segment>/<name>.<hash>.js` on
//! every host, so it is same-origin and `script-src 'self'` already allows it —
//! and a `<script defer>` for it is added to every HTML page the application
//! serves. The hash is of the source, so the file is `immutable` and a new
//! version is a new URL.
//!
//! A declaration is checked here, and one that breaks a rule is an issue on the
//! module's card and is not offered: the name is an identifier (it is part of a
//! URL and of a key), the source is text of at most [`PAGE_SCRIPT_MAX_BYTES`]
//! (the host script has already checked that it parses as a classic script),
//! and each cookie it asks to see is a plain name outside the server's own
//! `sc_` ones.
//!
//! A declaration may also say what the instance should be set up with for the
//! script to work well — `needs: ["shared_visitor_cookie", "visitor_location"]`
//! ([`PAGE_SCRIPT_NEEDS`]) — and the module's card then warns when a script that
//! is switched on lacks one ([`setup_warnings`], TODO-web-analytics WA2.11).

use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

use crate::webhooks::hook_segment;

/// Where every page script is served, before `<module segment>/<file>`.
pub const PAGE_SCRIPTS_PREFIX: &str = "/_feldspar/s";

/// The largest page script a module may declare (32 KiB). A page script is
/// loaded by every page of an application, so it is meant to be small; this
/// is the bound that keeps a mistake (a bundled framework) off every page.
pub const PAGE_SCRIPT_MAX_BYTES: usize = 32 * 1024;

/// What a page script may say it `needs` of the instance:
/// - `shared_visitor_cookie`: one visitor id across applications (WA1.8), so
///   a script on in more than one application counts a visitor once;
/// - `visitor_location`: a location source (WA1.9), so the visitor's region is
///   the server's rather than guessed from the browser's time zone.
pub const PAGE_SCRIPT_NEEDS: &[&str] = &["shared_visitor_cookie", "visitor_location"];

/// The cookie names the server keeps for itself: a page script may not ask to
/// have them on its tag.
const RESERVED_COOKIE_PREFIX: &str = "sc_";

/// One script a module supplies for an application's pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageScript {
    /// The module supplying it.
    pub module: String,
    /// Its name within the module: an identifier.
    pub name: String,
    /// One line for the application's page.
    pub description: String,
    /// The JavaScript, served as it is.
    pub source: String,
    /// The first 16 hex digits of the source's SHA-256: what makes its URL
    /// change when it does.
    pub hash: String,
    /// The cookies whose values the server puts on the script's tag
    /// (`data-cookie-<name>`), so the script can read a choice the server
    /// stored `HttpOnly`.
    pub cookies: Vec<String>,
    /// What the instance should be set up with for it ([`PAGE_SCRIPT_NEEDS`]).
    pub needs: Vec<String>,
}

impl PageScript {
    /// What an application stores to switch it on: `<module>:<name>`.
    pub fn key(&self) -> String {
        format!("{}:{}", self.module, self.name)
    }

    /// The file it is served as: `<name>.<hash>.js`.
    pub fn file_name(&self) -> String {
        format!("{}.{}.js", self.name, self.hash)
    }

    /// The path it is served at, on every host.
    pub fn path(&self) -> String {
        format!(
            "{PAGE_SCRIPTS_PREFIX}/{}/{}",
            hook_segment(&self.module),
            self.file_name()
        )
    }

    /// Whether a request for `segment`/`file` is for this script, at this
    /// version. A stale hash is not.
    pub fn is_at(&self, segment: &str, file: &str) -> bool {
        hook_segment(&self.module) == segment && self.file_name() == file
    }

    /// As the module card lists it.
    pub fn to_json(&self) -> Json {
        json!({
            "key": self.key(),
            "name": self.name,
            "description": self.description,
            "path": self.path(),
            "size": self.source.len(),
            "cookies": self.cookies,
            "needs": self.needs,
        })
    }
}

/// The hash a page script's URL carries.
pub fn source_hash(source: &str) -> String {
    let digest = Sha256::digest(source.as_bytes());
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// Read a module's `page_scripts` declarations, each `{ name, description,
/// source, cookies, issue? }` as the host script passes them on: the valid
/// ones, and a sentence for each one that is not.
pub fn read_page_scripts(module: &str, declared: &[Json]) -> (Vec<PageScript>, Vec<String>) {
    let mut out: Vec<PageScript> = Vec::new();
    let mut issues = Vec::new();
    for raw in declared {
        let name = raw.get("name").and_then(Json::as_str).unwrap_or_default();
        match read_one(module, raw) {
            Ok(script) if out.iter().any(|s| s.name == script.name) => issues.push(format!(
                "its page script `{name}` is not offered: it is declared twice"
            )),
            Ok(script) => out.push(script),
            Err(why) => issues.push(format!("its page script `{name}` is not offered: {why}")),
        }
    }
    (out, issues)
}

/// Whether `name` is an identifier: a letter or `_`, then letters, digits and
/// `_`.
fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn read_one(module: &str, raw: &Json) -> Result<PageScript, String> {
    let name = raw
        .get("name")
        .and_then(Json::as_str)
        .filter(|n| !n.is_empty())
        .ok_or("it has no name")?;
    if !is_identifier(name) {
        return Err(
            "its name is part of its URL, so it is an identifier: letters, digits and `_`, \
             not starting with a digit"
                .to_owned(),
        );
    }
    // What the host script found wrong with the source (it would not parse).
    if let Some(issue) = raw.get("issue").and_then(Json::as_str) {
        return Err(issue.to_owned());
    }
    let source = raw
        .get("source")
        .and_then(Json::as_str)
        .ok_or("it has no `source` (the JavaScript, as text)")?;
    if source.trim().is_empty() {
        return Err("its `source` is empty".to_owned());
    }
    if source.len() > PAGE_SCRIPT_MAX_BYTES {
        return Err(format!(
            "its source is {} bytes, and a page script is at most {PAGE_SCRIPT_MAX_BYTES} \
             (it is loaded by every page)",
            source.len()
        ));
    }
    let description = raw
        .get("description")
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut cookies = Vec::new();
    match raw.get("cookies") {
        None | Some(Json::Null) => {}
        Some(Json::Array(list)) => {
            for cookie in list {
                let cookie = cookie
                    .as_str()
                    .ok_or("its `cookies` lists something that is not a name")?;
                if !is_identifier(cookie) {
                    return Err(format!(
                        "`{cookie}` in its `cookies` is not a cookie name: letters, digits \
                         and `_`"
                    ));
                }
                if cookie.starts_with(RESERVED_COOKIE_PREFIX) {
                    return Err(format!(
                        "`{cookie}` in its `cookies` is one of the server's own \
                         (`{RESERVED_COOKIE_PREFIX}*`), which a module may not read"
                    ));
                }
                if !cookies.iter().any(|c| c == cookie) {
                    cookies.push(cookie.to_owned());
                }
            }
        }
        Some(_) => return Err("its `cookies` is not a list of names".to_owned()),
    }
    let mut needs = Vec::new();
    match raw.get("needs") {
        None | Some(Json::Null) => {}
        Some(Json::Array(list)) => {
            for need in list {
                match need.as_str() {
                    Some(need) if PAGE_SCRIPT_NEEDS.contains(&need) => {
                        if !needs.iter().any(|n| n == need) {
                            needs.push(need.to_owned());
                        }
                    }
                    _ => {
                        return Err(format!(
                            "{need} in its `needs` is not one of {}",
                            PAGE_SCRIPT_NEEDS.join(", ")
                        ));
                    }
                }
            }
        }
        Some(_) => return Err("its `needs` is not a list".to_owned()),
    }
    Ok(PageScript {
        module: module.to_owned(),
        name: name.to_owned(),
        description,
        hash: source_hash(source),
        source: source.to_owned(),
        cookies,
        needs,
    })
}

/// How the instance is set up, as far as a page script's `needs` go.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstanceSetup {
    /// Whether the visitor cookie is shared between applications (WA1.8).
    pub shared_visitor_cookie: bool,
    /// Whether a location source is configured (WA1.9).
    pub visitor_location: bool,
}

/// The warnings a module's card shows for `script` (TODO-web-analytics
/// WA2.11): `apps` are the names of the applications that switched it on.
/// A script nobody switched on warns of nothing.
pub fn setup_warnings(script: &PageScript, apps: &[String], setup: &InstanceSetup) -> Vec<String> {
    let mut out = Vec::new();
    if apps.is_empty() {
        return out;
    }
    let needs = |n: &str| script.needs.iter().any(|x| x == n);
    if needs("shared_visitor_cookie") && !setup.shared_visitor_cookie && apps.len() > 1 {
        out.push(format!(
            "the page script `{}` is on in {} applications ({}) and the shared visitor cookie is \
             off, so a visitor is a different visitor in each, and an A/B test on one does not see a sale in \
             another: switch on Settings → \
             Authentication → Shared visitor cookie",
            script.name,
            apps.len(),
            apps.join(", ")
        ));
    }
    if needs("visitor_location") && !setup.visitor_location {
        out.push(format!(
            "the page script `{}` is on and no location source is configured, so a visitor's \
             region is guessed from the browser's time zone (one time zone can be several US \
             states): set one in Settings → Visitors",
            script.name
        ));
    }
    out
}

/// Whether `key` has the shape of a page script's key: `<module>:<name>`,
/// the name an identifier.
pub fn is_page_script_key(key: &str) -> bool {
    key.rsplit_once(':')
        .is_some_and(|(module, name)| !module.trim().is_empty() && is_identifier(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_is_offered_and_a_broken_one_is_an_issue() {
        let (ok, issues) = read_page_scripts(
            "@feldspar/visits",
            &[
                json!({
                    "name": "collect",
                    "description": "Counts page views",
                    "source": "console.log(1)",
                    "cookies": ["vc_consent", "vc_consent"],
                }),
                json!({ "name": "has-dash", "source": "1" }),
                json!({ "name": "empty", "source": "  " }),
                json!({ "name": "huge", "source": "x".repeat(PAGE_SCRIPT_MAX_BYTES + 1) }),
                json!({ "name": "nosy", "source": "1", "cookies": ["sc_session"] }),
                json!({ "name": "broken", "issue": "it does not parse: Unexpected token" }),
                json!({ "name": "collect", "source": "2" }),
            ],
        );
        assert_eq!(ok.len(), 1, "{issues:?}");
        let script = &ok[0];
        assert_eq!(script.key(), "@feldspar/visits:collect");
        assert_eq!(script.cookies, ["vc_consent"]);
        assert_eq!(script.hash.len(), 16);
        assert_eq!(script.hash, source_hash("console.log(1)"));
        assert_eq!(
            script.path(),
            format!("/_feldspar/s/visits/collect.{}.js", script.hash)
        );
        assert!(script.is_at("visits", &format!("collect.{}.js", script.hash)));
        assert!(!script.is_at("visits", "collect.0000000000000000.js"));
        assert_eq!(issues.len(), 6, "{issues:?}");
        assert!(issues[0].contains("identifier"), "{}", issues[0]);
        assert!(issues[2].contains("at most 32768"), "{}", issues[2]);
        assert!(issues[3].contains("server's own"), "{}", issues[3]);
        assert!(issues[4].contains("Unexpected token"), "{}", issues[4]);
        assert!(issues[5].contains("declared twice"), "{}", issues[5]);
    }

    #[test]
    fn what_a_script_needs_is_warned_of_where_it_is_on() {
        let (ok, issues) = read_page_scripts(
            "@feldspar/visits",
            &[
                json!({ "name": "v", "source": "1", "needs": ["shared_visitor_cookie", "visitor_location"] }),
                json!({ "name": "plain", "source": "1" }),
                json!({ "name": "odd", "source": "1", "needs": ["a_database"] }),
            ],
        );
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert!(issues[0].contains("a_database"), "{}", issues[0]);
        let (v, plain) = (&ok[0], &ok[1]);
        assert_eq!(v.needs, ["shared_visitor_cookie", "visitor_location"]);
        assert_eq!(
            v.to_json()["needs"],
            json!(["shared_visitor_cookie", "visitor_location"])
        );
        let bare = InstanceSetup::default();
        let two = vec!["shop".to_owned(), "blog".to_owned()];
        let one = vec!["shop".to_owned()];
        // Switched on nowhere: nothing to warn of.
        assert!(setup_warnings(v, &[], &bare).is_empty());
        // In two applications without the shared cookie, and with no location source.
        let warned = setup_warnings(v, &two, &bare);
        assert_eq!(warned.len(), 2, "{warned:?}");
        assert!(
            warned[0].contains("2 applications (shop, blog)"),
            "{}",
            warned[0]
        );
        assert!(warned[1].contains("time zone"), "{}", warned[1]);
        // One application does not need the shared cookie.
        assert_eq!(setup_warnings(v, &one, &bare).len(), 1);
        let set_up = InstanceSetup {
            shared_visitor_cookie: true,
            visitor_location: true,
        };
        assert!(setup_warnings(v, &two, &set_up).is_empty());
        // A script that needs nothing warns of nothing.
        assert!(setup_warnings(plain, &two, &bare).is_empty());
    }

    #[test]
    fn a_key_is_a_module_and_an_identifier() {
        assert!(is_page_script_key("@feldspar/visits:collect"));
        assert!(is_page_script_key("plain:consent"));
        assert!(!is_page_script_key("collect"));
        assert!(!is_page_script_key(":collect"));
        assert!(!is_page_script_key("@feldspar/visits:has-dash"));
    }
}
