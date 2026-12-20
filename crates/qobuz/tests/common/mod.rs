//! Helpers shared by the integration tests: loading the recorded Qobuz API responses.
//!
//! Each file in `tests/fixtures` is one recorded exchange, in the shape the Phase 0 probe
//! writes: `{ "endpoint": "track/getFileUrl", "status": 200, "body": { ... } }`.

// Each test binary compiles its own copy of this module and may use only some of it.
#![allow(dead_code)]

pub mod fake_http;
pub mod qbz1;
pub mod redaction;

use serde_json::Value;
use std::path::PathBuf;

/// The folder that holds the fixtures.
pub fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

/// Loads one fixture by file name, for example `"session-start.json"`.
pub fn load(name: &str) -> Value {
    let path = fixtures_dir().join(name);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read fixture {}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("fixture {name} is not JSON: {e}"))
}

/// Every fixture, as (file name, parsed JSON), sorted by name.
pub fn all() -> Vec<(String, Value)> {
    let mut names: Vec<String> = std::fs::read_dir(fixtures_dir())
        .expect("tests/fixtures exists")
        .map(|entry| entry.expect("readable entry").file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".json"))
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let value = load(&name);
            (name, value)
        })
        .collect()
}
