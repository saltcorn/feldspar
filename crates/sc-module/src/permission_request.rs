//! What a module **asks** to be allowed to reach, and the admin's answer.
//!
//! `_fd_modules.permissions` is the server's record of what an admin granted,
//! never the package's (§15.1a): a package that granted itself would be no
//! permission model at all. But a module that needs a host to do anything
//! should be able to *say so*, rather than leave the admin to find out from a
//! denial in a log and type the host in by hand. So a package may carry the
//! same manifest a bundled module has, `feldspar-module.json`, and its
//! `permissions` key is read on install as a **request**:
//!
//! - stored on the row (`attributes.requested_permissions`) and granted
//!   **nothing** by itself;
//! - shown on the Modules tab as a dialog, in the words the permission screen
//!   uses, with Approve and Reject;
//! - approved, it is added to what the module already has
//!   ([`ModulePermissions::union`]); rejected, the module keeps what it has.
//!
//! Either answer is remembered (`attributes.answered_permissions`), so a
//! reinstall that asks for the same thing again is not asked about again — an
//! admin who rejected a host, or narrowed one after approving, is not undone by
//! an upgrade. A request that is already covered by the grant needs no answer.
//! An upgrade that asks for *more* is asked about.
//!
//! JavaScript only: a Python module has no permission model to grant into.

use std::path::Path;

use sc_error::{Error, Result};
use serde_json::Value as Json;

use crate::bundled::MANIFEST_FILE;
use crate::module::Module;
use crate::permissions::ModulePermissions;

/// The row attribute holding a request nobody has answered yet.
pub const REQUESTED_PERMISSIONS: &str = "requested_permissions";
/// The row attribute holding the last request an admin answered.
pub const ANSWERED_PERMISSIONS: &str = "answered_permissions";

/// The permissions an installed package's `feldspar-module.json` asks for, or
/// `None` when it has no manifest or the manifest asks for nothing.
///
/// Only `permissions` is read: the rest of the manifest is the catalog card's,
/// and a package installed from npm or a checkout has no card.
pub fn read_requested(package_dir: &Path) -> Result<Option<ModulePermissions>> {
    let path = package_dir.join(MANIFEST_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(Error::invalid(format!(
                "{}: could not be read ({e})",
                path.display()
            )));
        }
    };
    let json: Json = serde_json::from_str(&text)
        .map_err(|e| Error::invalid(format!("{}: is not valid JSON ({e})", path.display())))?;
    let Some(value) = json.get("permissions") else {
        return Ok(None);
    };
    let requested = ModulePermissions::from_json(value).map_err(|e| {
        Error::invalid(format!(
            "{}: its `permissions` {}",
            path.display(),
            sc_error::format_chain(&e)
        ))
    })?;
    Ok((!requested.is_closed()).then_some(requested))
}

/// The request waiting for an answer on `module`, if there is one.
pub fn pending(module: &Module) -> Option<ModulePermissions> {
    stored(module, REQUESTED_PERMISSIONS)
}

fn stored(module: &Module, key: &str) -> Option<ModulePermissions> {
    module
        .attributes
        .get(key)
        .and_then(|value| ModulePermissions::from_json(value).ok())
}

/// Record what a fresh install of `module` asks for: a pending request when it
/// asks for something it is not granted and that an admin has not already
/// answered, and nothing otherwise.
pub fn record(module: &mut Module, requested: Option<&ModulePermissions>) {
    module.attributes.remove(REQUESTED_PERMISSIONS);
    let Some(requested) = requested else {
        return;
    };
    if module.permissions.covers(requested) {
        return;
    }
    if stored(module, ANSWERED_PERMISSIONS).as_ref() == Some(requested) {
        return;
    }
    module.attributes.insert(
        REQUESTED_PERMISSIONS.to_owned(),
        Json::Object(requested.to_json()),
    );
}

/// Answer the pending request on `module`: approving adds it to the grant,
/// rejecting leaves the grant as it is. Either way the request is remembered
/// as answered and is no longer pending.
pub fn answer(module: &mut Module, approve: bool) -> Result<()> {
    let Some(requested) = pending(module) else {
        return Err(Error::invalid(format!(
            "{} has no permission request waiting for an answer",
            module.name
        )));
    };
    if approve {
        module.permissions = module.permissions.union(&requested);
    }
    module.attributes.remove(REQUESTED_PERMISSIONS);
    module.attributes.insert(
        ANSWERED_PERMISSIONS.to_owned(),
        Json::Object(requested.to_json()),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::ModuleSource;
    use serde_json::json;

    /// A directory removed when the test is done.
    struct TempDir(std::path::PathBuf);
    impl TempDir {
        fn new() -> TempDir {
            let dir =
                std::env::temp_dir().join(format!("sc-perm-request-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn perms(value: Json) -> ModulePermissions {
        ModulePermissions::from_json(&value).unwrap()
    }

    fn module() -> Module {
        Module::new(
            "@saltcorn/feldspar-marketing",
            ModuleSource::Local,
            "/src/m",
        )
    }

    #[test]
    fn a_manifest_is_read_as_a_request_and_none_when_absent_or_empty() {
        let dir = TempDir::new();
        assert_eq!(read_requested(dir.path()).unwrap(), None);
        std::fs::write(
            dir.path().join(MANIFEST_FILE),
            r#"{"permissions":{"net":[]}}"#,
        )
        .unwrap();
        assert_eq!(read_requested(dir.path()).unwrap(), None);
        std::fs::write(
            dir.path().join(MANIFEST_FILE),
            r#"{"name":"x","permissions":{"net":["*"],"apps":["build"]}}"#,
        )
        .unwrap();
        let requested = read_requested(dir.path()).unwrap().unwrap();
        assert!(requested.any_host());
        assert_eq!(requested.apps, Some(crate::AppsGrant::Build));
        std::fs::write(
            dir.path().join(MANIFEST_FILE),
            r#"{"permissions":{"run":["ls"]}}"#,
        )
        .unwrap();
        assert!(read_requested(dir.path()).is_err());
    }

    #[test]
    fn a_request_grants_nothing_until_approved() {
        let mut m = module();
        let requested = perms(json!({ "net": ["graph.facebook.com", "*.fbcdn.net"] }));
        record(&mut m, Some(&requested));
        assert!(m.permissions.is_closed());
        assert_eq!(pending(&m), Some(requested.clone()));
        answer(&mut m, true).unwrap();
        assert_eq!(m.permissions, requested);
        assert_eq!(pending(&m), None);
        assert!(answer(&mut m, true).is_err(), "nothing left to answer");
    }

    #[test]
    fn approving_keeps_what_was_already_granted() {
        let mut m = module();
        m.permissions = perms(json!({ "net": ["mail.example"], "env": ["TZ"] }));
        record(&mut m, Some(&perms(json!({ "net": ["*"] }))));
        answer(&mut m, true).unwrap();
        assert_eq!(m.permissions.net, vec!["*", "mail.example"]);
        assert_eq!(m.permissions.env, vec!["TZ"]);
    }

    #[test]
    fn an_answered_request_is_not_asked_again_but_a_wider_one_is() {
        let mut m = module();
        let first = perms(json!({ "net": ["a.example"] }));
        record(&mut m, Some(&first));
        answer(&mut m, false).unwrap();
        assert!(m.permissions.is_closed());
        // The reinstall of the same version asks the same thing: not asked.
        record(&mut m, Some(&first));
        assert_eq!(pending(&m), None);
        // An upgrade that asks for more is.
        let wider = perms(json!({ "net": ["a.example", "b.example"] }));
        record(&mut m, Some(&wider));
        assert_eq!(pending(&m), Some(wider));
        // And an upgrade that asks for nothing clears what was pending.
        record(&mut m, None);
        assert_eq!(pending(&m), None);
    }

    #[test]
    fn a_request_already_granted_needs_no_answer() {
        let mut m = module();
        m.permissions = perms(json!({ "net": ["*"], "apps": ["build"] }));
        record(
            &mut m,
            Some(&perms(json!({ "net": ["x.example"], "apps": ["read"] }))),
        );
        assert_eq!(pending(&m), None);
    }
}
