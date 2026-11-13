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
