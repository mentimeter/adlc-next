use adlc_conformance::vectors;
use serde_json::Value;
use std::fs;

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn rust_pack_nearest_clippy_and_check_outputs_match_the_contract() {
    let root = vectors::repo_root();
    let contract = flat(&fs::read_to_string(root.join("docs/contract.md")).unwrap());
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
    for text in [
        "The Rust pack uses this for Clippy, with `--manifest-path {manifest}`.",
        "The final `static-checks` step always runs `command`.",
        "The Rust pack declares `Cargo.lock`.",
        "The core removes each check output after the check, and the check does not count it as a change.",
        "Any other new or changed path still refuses the check, as before.",
        "appends one JSON line with `path` and `sha256` to `check-outputs.jsonl`",
        "A symbolic link or a folder at a declared path is not a check output.",
        "doctor prints `cargo-target: warning:",
    ] {
        assert!(contract.contains(text), "{text}");
    }
}
