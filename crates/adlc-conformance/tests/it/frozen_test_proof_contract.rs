//! Contract: a lint rule refuses a test that reads a source file.

use adlc_conformance::vectors;
use std::fs;

#[test]
fn the_test_reads_source_file_rule_is_an_error_in_test_files() {
    let rules = fs::read_to_string(vectors::repo_root().join("crates/adlc-lint/rules/common.json"))
        .unwrap();
    let rules: serde_json::Value = serde_json::from_str(&rules).unwrap();
    let found = rules["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|rule| rule["id"] == "test-reads-source-file")
        .expect("the common rules must hold test-reads-source-file");
    assert_eq!(found["severity"], "error");
    assert_eq!(found["tests"], "only");
}
