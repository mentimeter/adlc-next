use crate::support;
use adlc_packs::freeze::{Frozen, drift, freeze, frozen_paths};

#[test]
fn frozen_hashes_round_trip_and_detect_edits_deletion_and_config_drift() {
    let top = support::scratch("freeze");
    std::fs::create_dir_all(top.join("tests")).unwrap();
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    std::fs::write(top.join("tests/a.rs"), "synthetic test").unwrap();
    std::fs::write(top.join(".adlc/config.json"), "{}").unwrap();
    let run_dir = top.join(".git/run");
    std::fs::create_dir_all(&run_dir).unwrap();
    assert!(Frozen::load(&run_dir).unwrap().is_none());
    let frozen = freeze(&top, &["tests/a.rs".into(), ".adlc/config.json".into()]).unwrap();
    frozen.save(&top, &run_dir).unwrap();
    let loaded = Frozen::load(&run_dir).unwrap().unwrap();
    assert_eq!(loaded, frozen);
    assert_eq!(loaded.files[0].sha256.len(), 64);
    assert!(drift(&top, &loaded).is_empty());
    assert!(
        frozen_paths(&run_dir)
            .unwrap()
            .contains(&"tests/a.rs".into())
    );
    std::fs::write(top.join("tests/a.rs"), "changed").unwrap();
    assert_eq!(drift(&top, &loaded), ["tests/a.rs"]);
    std::fs::remove_file(top.join("tests/a.rs")).unwrap();
    std::fs::write(top.join(".adlc/config.json"), "changed").unwrap();
    assert_eq!(drift(&top, &loaded), ["tests/a.rs", ".adlc/config.json"]);
    std::fs::write(run_dir.join("frozen.json"), "broken").unwrap();
    assert!(Frozen::load(&run_dir).is_err());
    assert!(frozen_paths(&run_dir).is_err());
}

#[test]
fn a_file_with_a_test_module_freezes_only_the_module() {
    let top = support::scratch("freeze-module");
    std::fs::create_dir_all(top.join("src")).unwrap();
    let module = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn one() {}\n}\n";
    std::fs::write(
        top.join("src/lib.rs"),
        format!("pub fn one() {{}}\n{module}"),
    )
    .unwrap();
    let run_dir = top.join(".git/run");
    std::fs::create_dir_all(&run_dir).unwrap();
    let frozen = freeze(&top, &["src/lib.rs".into()]).unwrap();
    assert!(frozen.files[0].modules.is_some());
    frozen.save(&top, &run_dir).unwrap();
    assert_eq!(Frozen::load(&run_dir).unwrap().unwrap(), frozen);
    assert!(
        adlc_packs::freeze::whole_frozen_paths(&run_dir)
            .unwrap()
            .is_empty()
    );
    assert_eq!(frozen_paths(&run_dir).unwrap(), ["src/lib.rs"]);

    std::fs::write(
        top.join("src/lib.rs"),
        format!("pub fn one() {{\n    two();\n}}\n{module}"),
    )
    .unwrap();
    assert!(drift(&top, &frozen).is_empty());
    std::fs::write(top.join("src/lib.rs"), "pub fn one() {}\n").unwrap();
    assert_eq!(drift(&top, &frozen), ["src/lib.rs"]);

    let text = std::fs::read_to_string(run_dir.join("frozen.json")).unwrap();
    let bad = text.replace(frozen.files[0].modules.as_deref().unwrap(), "not-hex");
    std::fs::write(run_dir.join("frozen.json"), bad).unwrap();
    assert!(Frozen::load(&run_dir).is_err());
}

#[test]
fn a_file_with_a_test_module_that_cannot_be_parsed_freezes_whole() {
    let top = support::scratch("freeze-module-unparsed");
    std::fs::create_dir_all(top.join("src")).unwrap();
    std::fs::write(
        top.join("src/lib.rs"),
        "pub fn one( {}\n#[cfg(test)]\nmod tests {}\n",
    )
    .unwrap();
    let frozen = freeze(&top, &["src/lib.rs".into()]).unwrap();
    assert_eq!(frozen.files[0].modules, None);
    let run_dir = top.join(".git/run");
    std::fs::create_dir_all(&run_dir).unwrap();
    frozen.save(&top, &run_dir).unwrap();
    assert_eq!(
        adlc_packs::freeze::whole_frozen_paths(&run_dir).unwrap(),
        ["src/lib.rs"]
    );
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
        let actual = adlc_packs::freeze::adds_lines_only(
            case.str("old").as_bytes(),
            case.str("new").as_bytes(),
        );
        if serde_json::Value::Bool(actual) != *case.get("expect") {
            failures.push(format!("{}: got {actual}", case.at()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

const RESTART: &str = "restart the run";
const RETRY: &str = "call done again";

#[test]
fn a_failed_frozen_write_or_read_asks_to_retry_and_changed_state_asks_to_restart() {
    let top = support::scratch("freeze-io");
    std::fs::create_dir_all(top.join("tests")).unwrap();
    std::fs::write(top.join("tests/a.rs"), "synthetic test").unwrap();
    let frozen = freeze(&top, &["tests/a.rs".into()]).unwrap();
    // A folder blocks the temporary file, so the write fails: the state is intact, retry.
    let run_dir = top.join(".git/run");
    std::fs::create_dir_all(run_dir.join("frozen.json.tmp")).unwrap();
    let error = frozen.save(&top, &run_dir).unwrap_err();
    assert!(
        error.message.contains("Cannot save frozen.json"),
        "{error:?}"
    );
    assert!(error.next.contains(RETRY), "{error:?}");
    assert!(!error.next.contains(RESTART), "{error:?}");
    std::fs::remove_dir(run_dir.join("frozen.json.tmp")).unwrap();
    // frozen.json is a folder, so the read fails: retry.
    std::fs::create_dir_all(run_dir.join("frozen.json")).unwrap();
    let error = Frozen::load(&run_dir).unwrap_err();
    assert!(error.next.contains(RETRY), "{error:?}");
    // A changed frozen.json is changed state: restart.
    std::fs::remove_dir(run_dir.join("frozen.json")).unwrap();
    std::fs::write(run_dir.join("frozen.json"), "broken").unwrap();
    let error = Frozen::load(&run_dir).unwrap_err();
    assert!(error.next.contains(RESTART), "{error:?}");
}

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
