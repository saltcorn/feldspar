//! `feldspar --version`: the line Settings → System shows, on stdout, so an
//! operator on the machine can answer "which version is installed?" without
//! signing in.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixture: starts the programs a test drives (the server binary, git, npm, a browser) directly"
)]
use std::process::Command;

#[test]
fn version_prints_the_system_tabs_line() {
    for flag in ["--version", "-V", "version"] {
        let out = Command::new(env!("CARGO_BIN_EXE_feldspar"))
            .arg(flag)
            .output()
            .expect("run feldspar");
        assert!(out.status.success(), "{flag}: {out:?}");
        let stdout = String::from_utf8(out.stdout).expect("utf-8");
        assert_eq!(stdout.trim_end(), sc_server::version_line(), "{flag}");
        assert!(
            stdout.starts_with(&format!("feldspar {} · ", env!("CARGO_PKG_VERSION"))),
            "{stdout}"
        );
    }
}

/// `feldspar version --json` (TODO-security-monitoring SM4.5): one JSON object,
/// the same as `sc_cli::release::version_json`, stable for the tools that read it.
#[test]
fn version_json_is_the_release_record() {
    let out = Command::new(env!("CARGO_BIN_EXE_feldspar"))
        .args(["version", "--json"])
        .output()
        .expect("run feldspar");
    assert!(out.status.success(), "{out:?}");
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).expect("one JSON object");
    assert_eq!(value, sc_cli::release::version_json());
    assert_eq!(value["version"], env!("CARGO_PKG_VERSION"));
    assert!(
        value["schema"]
            .as_str()
            .is_some_and(|s| s.starts_with("20"))
    );
}
