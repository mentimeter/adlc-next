#![allow(dead_code)]
use adlc_mutator::{Grammar, Input, Mutator};
use std::path::PathBuf;
pub fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}
pub fn grammar(name: &str, files: &[&str]) -> Grammar {
    Grammar {
        name: name.into(),
        files: files.iter().map(|s| s.to_string()).collect(),
        bytes: std::fs::read(root().join("packs/rust/rust.wasm")).unwrap(),
    }
}
pub fn rules(rules: serde_json::Value) -> String {
    serde_json::json!({"schema":"adlc.rules/1","rules":rules}).to_string()
}
pub fn load() -> Mutator {
    Mutator::load(
        vec![grammar("rust.wasm", &["**/*.rs"])],
        &std::fs::read_to_string(root().join("packs/rust/rules.json")).unwrap(),
    )
    .unwrap()
}
pub fn input() -> Input {
    Input {
        file: "src/lib.rs".into(),
        bytes: std::fs::read(root().join("conformance/packs/rust/test-repo/src/lib.rs")).unwrap(),
        lines: None,
    }
}
