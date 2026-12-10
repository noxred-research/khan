//! Tests default to the canonical repository's web directory. A staged consumer
//! is an explicit, pinned test dependency and cannot grant package authority.
use std::path::PathBuf;
pub fn consumer_web() -> PathBuf {
    let Some(override_path) = std::env::var_os("KHAN_TEXT_PACKAGE_TEST_CONSUMER") else {
        return PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web");
    };
    let root = PathBuf::from(override_path);
    assert!(
        root.is_absolute(),
        "test consumer override must be absolute"
    );
    const FREEZE: &str = include_str!("../fixtures/text-consumer-v2-freeze.json");
    assert_eq!(
        khan::digest::sha256_hex(FREEZE.as_bytes()),
        "e7291060351c8bd8f057bc30f5e58722cf0b4d179b7885bf0830083f6ae89d5a"
    );
    let manifest: serde_json::Value = serde_json::from_str(FREEZE).unwrap();
    for (relative, expected) in manifest["files"].as_object().unwrap() {
        let path = root.join(relative);
        let bytes = std::fs::read(&path)
            .unwrap_or_else(|e| panic!("missing frozen test dependency {}: {e}", path.display()));
        assert_eq!(
            khan::digest::sha256_hex(&bytes),
            expected.as_str().unwrap(),
            "test consumer dependency drift: {}",
            path.display()
        );
    }
    root.join("web")
}
