use crate::support;
use adlc_packs::test_record::{drift, freeze};

#[test]
fn a_snapshot_detects_edits_and_deletions_and_is_never_saved() {
    let top = support::scratch("freeze");
    std::fs::create_dir_all(top.join("tests")).unwrap();
    std::fs::write(top.join("tests/a.rs"), "synthetic test").unwrap();
    std::fs::write(top.join("tests/b.rs"), "synthetic test").unwrap();
    let snapshot = freeze(&top, &["tests/a.rs".into(), "tests/b.rs".into()]).unwrap();
    assert_eq!(snapshot.files[0].sha256.len(), 64);
    assert!(drift(&top, &snapshot).is_empty());
    std::fs::write(top.join("tests/a.rs"), "changed").unwrap();
    assert_eq!(drift(&top, &snapshot), ["tests/a.rs"]);
    std::fs::remove_file(top.join("tests/b.rs")).unwrap();
    assert_eq!(drift(&top, &snapshot), ["tests/a.rs", "tests/b.rs"]);
    assert!(!top.join(".git/run/frozen.json").exists());
}

#[test]
fn a_file_with_a_test_module_snapshots_only_the_module() {
    let top = support::scratch("freeze-module");
    std::fs::create_dir_all(top.join("src")).unwrap();
    let module = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn one() {}\n}\n";
    std::fs::write(
        top.join("src/lib.rs"),
        format!("pub fn one() {{}}\n{module}"),
    )
    .unwrap();
    let snapshot = freeze(&top, &["src/lib.rs".into()]).unwrap();
    assert!(snapshot.files[0].modules.is_some());
    std::fs::write(
        top.join("src/lib.rs"),
        format!("pub fn one() {{\n    two();\n}}\n{module}"),
    )
    .unwrap();
    assert!(drift(&top, &snapshot).is_empty());
    std::fs::write(top.join("src/lib.rs"), "pub fn one() {}\n").unwrap();
    assert_eq!(drift(&top, &snapshot), ["src/lib.rs"]);
}

#[test]
fn a_file_with_a_test_module_that_cannot_be_parsed_snapshots_whole() {
    let top = support::scratch("freeze-module-unparsed");
    std::fs::create_dir_all(top.join("src")).unwrap();
    std::fs::write(
        top.join("src/lib.rs"),
        "pub fn one( {}\n#[cfg(test)]\nmod tests {}\n",
    )
    .unwrap();
    let snapshot = freeze(&top, &["src/lib.rs".into()]).unwrap();
    assert_eq!(snapshot.files[0].modules, None);
}

#[test]
fn test_growth_vectors_pass() {
    const FILE: &str = "gate/test-growth.jsonl";
    let cases = adlc_conformance::vectors::parse(
        FILE,
        include_str!("../../../../conformance/vectors/gate/test-growth.jsonl"),
    )
    .expect("read test growth vectors");
    assert!(!cases.is_empty());
    let mut failures = Vec::new();
    for case in cases {
        adlc_conformance::schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        let actual = adlc_packs::test_record::adds_lines_only(
            case.str("old").as_bytes(),
            case.str("new").as_bytes(),
        );
        if serde_json::Value::Bool(actual) != *case.get("expect") {
            failures.push(format!("{}: got {actual}", case.at()));
        }
        let added = adlc_packs::test_record::added_lines(
            case.str("old").as_bytes(),
            case.str("new").as_bytes(),
        );
        let added = added.map_or(serde_json::Value::Null, |lines| serde_json::json!(lines));
        if case.value.get("added").unwrap_or(&serde_json::Value::Null) != &added {
            failures.push(format!("{}: added {added}", case.at()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

const RESTART: &str = "restart the run";
const RETRY: &str = "call done again";

#[test]
fn a_missing_run_base_asks_to_restart_and_a_failed_read_or_write_asks_to_retry() {
    let top = support::scratch("changes-io");
    let run_dir = top.join(".git/run");
    std::fs::create_dir_all(&run_dir).unwrap();
    let error = adlc_packs::changes::base(&run_dir).unwrap_err();
    assert!(error.next.contains(RESTART), "{error:?}");
    std::fs::create_dir_all(run_dir.join("base")).unwrap();
    let error = adlc_packs::changes::base(&run_dir).unwrap_err();
    assert!(error.next.contains(RETRY), "{error:?}");
    // The base path is a folder, so the write fails: retry.
    let error = adlc_packs::changes::record_base(&top, &run_dir).unwrap_err();
    assert!(
        error.message.contains("Cannot record the run base"),
        "{error:?}"
    );
    assert!(error.next.contains(RETRY), "{error:?}");
}
