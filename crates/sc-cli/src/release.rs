//! What this build is, as data (TODO-security-monitoring SM4.2, SM4.5):
//! `feldspar version --json`, and the `RELEASE.json` a release tree carries
//! at its top (`/opt/feldspar/RELEASE.json`), which a tool reads without
//! running the binary.
//!
//! **Stable**: BoxKeeper and feldspar-hosted read these fields. A field may be
//! added; none is renamed or removed while `feldspar_release` is 1.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::{Value, json};

/// The format's own version.
pub const RELEASE_FORMAT: u64 = 1;

/// The oldest release a database can be upgraded from in one step: every
/// migration since then is in [`sc_migrate::MIGRATIONS`], and none has been
/// dropped. Raise it, with a note in the CHANGELOG, when one is.
pub const OLDEST_DIRECT_UPGRADE: &str = "0.1.0";

/// `feldspar version --json`: the version, the build's commit and time (none
/// for a build from a checkout), and the database schema it brings —
/// `schema`, the newest migration's id, and `migrations`, every id, so that
/// whether an upgrade from another release runs migrations is a comparison of
/// two of these.
pub fn version_json() -> Value {
    let migrations: Vec<&str> = sc_migrate::MIGRATIONS.iter().map(|m| m.id).collect();
    json!({
        "feldspar_release": RELEASE_FORMAT,
        "version": sc_server::VERSION,
        "commit": sc_server::build_commit(),
        "built": sc_server::build_time(),
        "schema": migrations.last(),
        "migrations": migrations,
        "oldest_direct_upgrade": OLDEST_DIRECT_UPGRADE,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
    })
}

/// Whether an upgrade from a release whose `version --json` listed `from`
/// runs migrations on its database: whether this build has a migration that
/// one did not.
pub fn upgrade_migrates(from: &[&str]) -> bool {
    sc_migrate::MIGRATIONS.iter().any(|m| !from.contains(&m.id))
}

/// The prefix this binary was packaged for (`SC_BUNDLE_PREFIX` at build time,
/// `/opt/feldspar` for a release), when it was packaged at all.
const PACKAGED_PREFIX: Option<&str> = option_env!("SC_INSTALL_PREFIX");

/// The release tree this binary runs from: the directory above the `bin/`
/// that holds the executable, symlinks resolved, when it is a release tree
/// (it has the `VARIANT` file every tree has carried). `None` for a binary run
/// from a checkout's `target/`.
///
/// Found from the executable rather than compiled in, so a tree works
/// wherever it is unpacked (TODO-security-monitoring SM4.7): two versions
/// side by side as `/opt/feldspar-<version>`, or `/opt/feldspar` pointing at
/// one of them. On the bundled glibc the kernel still runs the binary itself
/// (its loader is its `PT_INTERP`), so `/proc/self/exe` is the same file.
pub fn install_root() -> Option<&'static Path> {
    static ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();
    ROOT.get_or_init(|| {
        let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
        install_root_for(&exe)
    })
    .as_deref()
}

/// [`install_root`] for an executable at `exe`.
pub fn install_root_for(exe: &Path) -> Option<PathBuf> {
    let bin = exe.parent()?;
    if bin.file_name()? != "bin" {
        return None;
    }
    let root = bin.parent()?;
    root.join("VARIANT").is_file().then(|| root.to_path_buf())
}

/// A path the build recorded under the packaged prefix, moved to the tree this
/// binary actually runs from. Anything else, a checkout's path, say, is
/// returned as it is.
pub fn relocated(recorded: &str) -> PathBuf {
    relocate(recorded, PACKAGED_PREFIX, install_root())
}

/// [`relocated`] with the prefix and the tree given.
pub fn relocate(recorded: &str, prefix: Option<&str>, root: Option<&Path>) -> PathBuf {
    let path = Path::new(recorded);
    match (prefix, root) {
        (Some(prefix), Some(root)) => match path.strip_prefix(prefix) {
            Ok(rest) => root.join(rest),
            Err(_) => path.to_path_buf(),
        },
        _ => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The schema fields are sc-migrate's list, so they cannot drift from it.
    #[test]
    fn the_schema_is_the_newest_migration() {
        let v = version_json();
        let ids: Vec<&str> = sc_migrate::MIGRATIONS.iter().map(|m| m.id).collect();
        assert_eq!(v["schema"], json!(ids.last()));
        assert_eq!(v["migrations"], json!(ids));
        assert_eq!(v["version"], json!(env!("CARGO_PKG_VERSION")));
        assert_eq!(v["feldspar_release"], json!(1));
        assert!(!upgrade_migrates(&ids));
        if ids.len() > 1 {
            assert!(upgrade_migrates(&ids[..ids.len() - 1]));
        }
    }

    /// SM4.7: a path recorded under the packaged prefix follows the tree to
    /// wherever it was unpacked, and a tree is told by its VARIANT file.
    #[test]
    fn a_recorded_path_follows_the_tree() {
        let root = Path::new("/opt/feldspar-0.3.0");
        assert_eq!(
            relocate(
                "/opt/feldspar/ui/admin/dist",
                Some("/opt/feldspar"),
                Some(root)
            ),
            Path::new("/opt/feldspar-0.3.0/ui/admin/dist")
        );
        // Not under the prefix (a checkout's bundle), or no tree: unchanged.
        assert_eq!(
            relocate("/src/ui/admin/dist", Some("/opt/feldspar"), Some(root)),
            Path::new("/src/ui/admin/dist")
        );
        assert_eq!(
            relocate("/opt/feldspar/plugins", None, Some(root)),
            Path::new("/opt/feldspar/plugins")
        );
        assert_eq!(
            relocate("/opt/feldspar/plugins", Some("/opt/feldspar"), None),
            Path::new("/opt/feldspar/plugins")
        );
        // A prefix is a whole component: /opt/feldspar-x is not under /opt/feldspar.
        assert_eq!(
            relocate("/opt/feldspar-x/plugins", Some("/opt/feldspar"), Some(root)),
            Path::new("/opt/feldspar-x/plugins")
        );

        let dir = std::env::temp_dir().join(format!("sc-install-root-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let exe = dir.join("bin/feldspar");
        assert_eq!(install_root_for(&exe), None, "no VARIANT: not a tree");
        std::fs::write(dir.join("VARIANT"), "linux\n").unwrap();
        assert_eq!(install_root_for(&exe), Some(dir.clone()));
        assert_eq!(install_root_for(&dir.join("target/debug/feldspar")), None);
        std::fs::remove_dir_all(&dir).ok();
    }
}
