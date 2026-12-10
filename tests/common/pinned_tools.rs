//! The tool versions pinned by `ci/policy.json`, the single source of truth that
//! tests assert installed tools against. A literal copy in a test goes stale on
//! the next tool upgrade and then fails against the correctly installed tool.
#![allow(dead_code)]

fn pinned(tool: &str) -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/ci/policy.json");
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    let policy: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {path}: {e}"));
    policy["tools"][tool]
        .as_str()
        .unwrap_or_else(|| panic!("{path} pins no version for {tool}"))
        .to_owned()
}

/// The Naga CLI version the offline WGSL validation tests require.
pub fn pinned_naga_version() -> String {
    pinned("naga")
}
