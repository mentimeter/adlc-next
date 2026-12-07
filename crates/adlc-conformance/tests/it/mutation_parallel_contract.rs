use adlc_conformance::vectors;
use serde_json::Value;
use std::fs;

fn pack(id: &str) -> Value {
    let root = vectors::repo_root();
    serde_json::from_slice(&fs::read(root.join("packs").join(id).join("pack.json")).unwrap())
        .unwrap()
}

#[test]
fn only_the_typescript_pack_allows_parallel_workers() {
    let shared = &pack("typescript")["mutation"]["parallel"]["shared"];
    assert_eq!(shared["dir"], "node_modules");
    assert_eq!(shared["nextTo"], "package.json");
    assert_eq!(
        shared["ownDirs"],
        serde_json::json!([".cache", ".vite", ".vitest"])
    );
    assert!(pack("rust")["mutation"].get("parallel").is_none());
}

#[test]
fn only_the_rust_switch_form_allows_workers_of_the_switched_build() {
    let rust = &pack("rust")["mutation"]["related"];
    assert_eq!(
        rust[0]["switch"]["workers"],
        serde_json::json!({"threads": "RUST_TEST_THREADS"})
    );
    let typescript = pack("typescript");
    let forms = typescript["mutation"]["related"].as_array().unwrap();
    assert!(
        forms
            .iter()
            .all(|form| form["switch"].get("workers").is_none())
    );
}
