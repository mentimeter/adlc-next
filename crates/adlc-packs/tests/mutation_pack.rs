use adlc_conformance::{
    fixture::{self, Scratch},
    vectors,
};
use adlc_mutator::{Input, Mutator, MutatorError, RunResult, Runner};
use adlc_packs::mutation;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
fn fixture_input() -> Input {
    Input {
        file: "src/lib.rs".into(),
        bytes: std::fs::read(root().join("conformance/packs/rust/test-repo/src/lib.rs")).unwrap(),
        lines: None,
    }
}
#[test]
fn rust_pack_from_its_data_files_only() {
    let scratch = Scratch::new(Path::new(env!("CARGO_TARGET_TMPDIR")), "pack-data").unwrap();
    let dir = scratch.path.join("rust");
    std::fs::create_dir_all(&dir).unwrap();
    for file in ["pack.json", "rules.json", "rust.wasm"] {
        std::fs::copy(root().join("packs/rust").join(file), dir.join(file)).unwrap();
    }
    let (_, mut engine) = mutation::load_dir(&dir).unwrap();
    let out = engine.generate(vec![fixture_input()]).unwrap();
    assert!(out.mutants.len() >= 10);
    let builtin = mutation::builtin("rust")
        .unwrap()
        .generate(vec![fixture_input()])
        .unwrap();
    assert_eq!(
        serde_json::to_value(&out.mutants).unwrap(),
        serde_json::to_value(builtin.mutants).unwrap()
    );
    let source = String::from_utf8(fixture_input().bytes).unwrap();
    for case in vectors::load("mutator/rust-fixture-mutants.jsonl").unwrap() {
        let expected = fixture::replace_on_line(
            &source,
            case.get("line").as_u64().unwrap() as usize,
            case.str("from"),
            case.str("to"),
        )
        .unwrap();
        assert!(
            out.mutants
                .iter()
                .any(|m| m.apply(source.as_bytes()) == expected.as_bytes()),
            "{} was not generated",
            case.id()
        );
    }
}
#[test]
fn fewer_than_ten_percent_invalid_on_fixture() {
    let out = mutation::builtin("rust")
        .unwrap()
        .generate(vec![fixture_input()])
        .unwrap();
    let total = out.mutants.len();
    let invalid = out
        .mutants
        .iter()
        .filter(|m| m.outcome == "invalid")
        .count();
    eprintln!("fixture: total={total}, invalid={invalid}");
    assert!(total >= 10);
    assert!(invalid * 10 < total);
}
#[test]
fn invalid_mutants_never_reach_the_runner() {
    let bytes = std::fs::read(root().join("packs/rust/rust.wasm")).unwrap();
    let mut engine=Mutator::load(vec![adlc_mutator::Grammar{name:"grammar.wasm".into(),files:vec!["**".into()],bytes}],r#"{"schema":"adlc.rules/1","rules":[{"name":"broken","query":"(integer_literal) @target","replacement":"("}]}"#).unwrap();
    let mut out = engine.generate(vec![fixture_input()]).unwrap();
    assert!(!out.mutants.is_empty());
    assert!(out.mutants.iter().all(|m| m.outcome == "invalid"));
    struct Never;
    impl Runner for Never {
        fn run(&mut self, _: Duration) -> Result<RunResult, MutatorError> {
            panic!("invalid mutant ran")
        }
    }
    let scratch = Scratch::new(Path::new(env!("CARGO_TARGET_TMPDIR")), "invalid").unwrap();
    adlc_mutator::run(
        &scratch.path,
        &scratch.path.join("state"),
        &mut out.mutants,
        Instant::now() + Duration::from_secs(5),
        Duration::from_secs(1),
        &mut Never,
    )
    .unwrap();
}
#[test]
fn grammar_matches_recorded_checksum() {
    let bytes = std::fs::read(root().join("packs/rust/rust.wasm")).unwrap();
    let hash = format!("{:x}", Sha256::digest(bytes));
    let recorded = std::fs::read_to_string(root().join("packs/rust/grammars.sha256")).unwrap();
    assert_eq!(recorded.split_whitespace().next(), Some(hash.as_str()));
    for file in ["pack.json", "rules.json", "rust.wasm"] {
        assert_eq!(
            adlc_packs::manifest::builtin_file("rust", file).unwrap(),
            std::fs::read(root().join("packs/rust").join(file)).unwrap()
        );
    }
}
