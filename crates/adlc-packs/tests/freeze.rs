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
