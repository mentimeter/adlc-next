mod support;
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
fn test_growth_vectors_pass() {
    const FILE: &str = "gate/test-growth.jsonl";
    let cases = adlc_conformance::vectors::parse(
        FILE,
        include_str!("../../../conformance/vectors/gate/test-growth.jsonl"),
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
