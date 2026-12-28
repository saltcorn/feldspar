//! Every event type this build can write has its section in
//! `docs/SECURITY_EVENTS.md`, and the document describes no type the build
//! cannot write: the file a monitor is written against is the schema, so the
//! two must not drift (TODO-security-monitoring SM1.6).

#![allow(clippy::expect_used)]

use std::path::PathBuf;

fn documented_types() -> Vec<String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/SECURITY_EVENTS.md");
    let text = std::fs::read_to_string(&path).expect("docs/SECURITY_EVENTS.md");
    text.lines()
        .filter_map(|l| l.strip_prefix("### `"))
        .filter_map(|l| l.strip_suffix('`'))
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_event_type_is_documented_in_order() {
    let documented = documented_types();
    let emitted: Vec<String> = sc_events::EVENT_TYPES
        .iter()
        .map(|t| t.to_string())
        .collect();
    assert_eq!(
        documented, emitted,
        "docs/SECURITY_EVENTS.md's `### \\`type\\`` sections and sc_events::EVENT_TYPES differ"
    );
}

#[test]
fn the_documented_schema_version_is_the_one_written() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/SECURITY_EVENTS.md");
    let text = std::fs::read_to_string(&path).unwrap();
    let sample = format!("{{\"feldspar_event\":{},", sc_events::SCHEMA_VERSION);
    assert!(
        text.contains(&sample),
        "the sample line shows another version"
    );
}
