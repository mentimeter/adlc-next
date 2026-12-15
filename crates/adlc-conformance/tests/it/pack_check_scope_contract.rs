use adlc_conformance::vectors;
use serde_json::Value;
use std::fs;

#[test]
fn rust_pack_nearest_clippy_adds_only_the_manifest_and_declares_check_outputs() {
    let root = vectors::repo_root();
    let pack: Value =
        serde_json::from_slice(&fs::read(root.join("packs/rust/pack.json")).unwrap()).unwrap();
    let clippy = pack["staticChecks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["id"] == "clippy")
        .unwrap();
    let nearest = clippy["nearest"]["command"].as_str().unwrap();
    assert!(nearest.contains("--manifest-path {manifest}"), "{nearest}");
    assert_eq!(
        nearest.replace(" --manifest-path {manifest}", ""),
        clippy["command"].as_str().unwrap(),
        "the nearest form adds only the manifest path"
    );
    assert_eq!(clippy["nearest"]["package"]["manifest"], "Cargo.toml");
    assert_eq!(pack["checkOutputs"], serde_json::json!(["Cargo.lock"]));
}
