use crate::support;
use adlc_conformance::{
    fixture::{self},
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
    let scratch = adlc_conformance::target_scratch!("pack-data");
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
    let scratch = adlc_conformance::target_scratch!("invalid");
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
    let hash = adlc_evidence::lower_hex(&Sha256::digest(bytes));
    let recorded = std::fs::read_to_string(root().join("packs/rust/grammars.sha256")).unwrap();
    assert_eq!(recorded.split_whitespace().next(), Some(hash.as_str()));
    for file in ["pack.json", "rules.json", "rust.wasm"] {
        assert_eq!(
            adlc_packs::manifest::builtin_file("rust", file).unwrap(),
            std::fs::read(root().join("packs/rust").join(file)).unwrap()
        );
    }
}

#[test]
fn type_error_mutant_is_unviable_and_invalid_baseline_is_refused() {
    if !support::isolate_cargo(
        "mutation_pack::type_error_mutant_is_unviable_and_invalid_baseline_is_refused",
    ) {
        return;
    }
    let top = support::scratch("unviable-pack");
    support::fixture(&top);
    let input = serde_json::json!({"id":"type-error","repo":top.path,"pack":"rust","testCommand":"cargo test --offline --example unviable","changed":[{"file":"examples/unviable.rs","lines":null}]});
    let reply = mutation::mutate_reply(&input);
    let mutants = reply["mutants"]
        .as_array()
        .unwrap_or_else(|| panic!("{reply}"));
    assert!(
        mutants.iter().any(|m| m["outcome"] == "unviable"),
        "{reply}"
    );
    assert!(mutants.iter().all(|m| m["outcome"] != "killed"), "{reply}");
    std::fs::write(
        top.join("examples/unviable.rs"),
        "fn main() { let _byte: u8 = 256; }\n",
    )
    .unwrap();
    let mut input = input;
    input["testCommand"] = serde_json::json!("git --version");
    let reply = mutation::mutate_reply(&input);
    assert!(
        reply["error"].as_str().unwrap().contains("syntaxCheck"),
        "{reply}"
    );
    assert!(!reply["next"].as_str().unwrap().is_empty());
}

#[test]
fn recorded_timeout_uses_the_full_limit() {
    struct Hanging;
    impl Runner for Hanging {
        fn run(&mut self, timeout: Duration) -> Result<RunResult, MutatorError> {
            assert_eq!(timeout, Duration::from_secs(60));
            Ok(RunResult::TimedOut)
        }
    }
    let top = support::scratch("timeout-record");
    support::fixture(&top);
    let mut mutants = mutation::builtin("rust")
        .unwrap()
        .generate(vec![fixture_input()])
        .unwrap()
        .mutants;
    mutants.truncate(1);
    adlc_mutator::run(
        &top,
        &top.join(".git/mutation"),
        &mut mutants,
        Instant::now() + Duration::from_secs(3600),
        Duration::from_secs(60),
        &mut Hanging,
    )
    .unwrap();
    let result: serde_json::Value =
        serde_json::from_slice(&std::fs::read(top.join(".git/mutation/result.json")).unwrap())
            .unwrap();
    assert_eq!(result["mutants"][0]["outcome"], "timeout");
    assert_eq!(result["mutants"][0]["timeoutMs"], 60_000);
}

fn mutation_step_fixture() -> (adlc_conformance::fixture::Scratch, PathBuf) {
    use adlc_packs::{changes, freeze, steps};
    let top = support::scratch("honest-mutation-step");
    support::fixture(&top);
    let state = top.join(".git/run");
    std::fs::create_dir_all(&state).unwrap();
    changes::record_base(&top, &state).unwrap();
    let change = top.join(".adlc/changes/T-00000000000000000000000000");
    std::fs::create_dir_all(&change).unwrap();
    let mut ticket: serde_json::Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = serde_json::json!("T-00000000000000000000000000");
    ticket["tests"] = serde_json::json!({"required":true,"skipReason":""});
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(change.join("spec.md"), "# Change\n\n## Intent\nClassify mutants.\n\n## Done when\nFirst check.\nSecond check.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `git --version`\nCheck 2: `git --version`\n").unwrap();
    std::fs::write(
        top.join(".git/check.rs"),
        r#"
use std::{fs,io::Write,process};
fn main() {
    if !std::path::Path::new(".git/green").exists() { process::exit(1); }
    let source = fs::read("src/lib.rs").unwrap();
    if source != fs::read(".git/source").unwrap() {
        process::exit(1);
    }
    let mut log = fs::OpenOptions::new().create(true).append(true).open(".git/baselines").unwrap();
    writeln!(log, "baseline").unwrap();
}
"#,
    )
    .unwrap();
    let executable = format!(".git/check{}", std::env::consts::EXE_SUFFIX);
    assert!(
        std::process::Command::new("rustc")
            .args(["--crate-name", "check", ".git/check.rs", "-o", &executable])
            .current_dir(&top)
            .status()
            .unwrap()
            .success()
    );
    std::fs::write(
        top.join(".adlc/config.json"),
        serde_json::json!({"test":{"command":format!("./{executable}")}}).to_string(),
    )
    .unwrap();
    std::fs::write(top.join("tests/new.rs"), "// Synthetic red-test marker.\n").unwrap();
    let ctx = step_ctx(&top, &state);
    freeze::accept_planner_ticket(&top, ctx.run, &state).unwrap();
    assert_eq!(steps::test_first(&ctx), steps::Verdict::Pass);
    let source = std::fs::read_to_string(top.join("src/lib.rs"))
        .unwrap()
        .replace("return 9900;", "return 9901;");
    std::fs::write(top.join("src/lib.rs"), &source).unwrap();
    std::fs::write(top.join(".git/source"), source).unwrap();
    std::fs::write(top.join(".git/green"), "pass").unwrap();
    assert_eq!(steps::build(&step_ctx(&top, &state)), steps::Verdict::Pass);
    std::fs::write(top.join(".git/baselines"), "").unwrap();
    (top, state)
}

fn step_ctx<'a>(top: &'a Path, state: &'a Path) -> adlc_packs::steps::Ctx<'a> {
    adlc_packs::steps::Ctx {
        top,
        run: "T-00000000000000000000000000",
        run_dir: state,
        deadline: Instant::now() + adlc_packs::steps::STEP_BUDGET,
        tests_required: true,
        config_only_no_test: false,
        frozen_at: None,
        frozen_base: None,
        built_tree: None,
        existing_work: None,
    }
}

#[test]
fn pending_run_reuses_baseline_and_version_change_misses_cache() {
    if !support::isolate_cargo(
        "mutation_pack::pending_run_reuses_baseline_and_version_change_misses_cache",
    ) {
        return;
    }
    let (top, state) = mutation_step_fixture();
    let mut ctx = step_ctx(&top, &state);
    let _ = adlc_packs::steps::mutation(&ctx);
    let path = state.join("mutation/result.json");
    let mut result: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(result["baselineMs"].is_u64(), "{result}");
    // Model a saved partial run without depending on host speed.
    for mutant in result["mutants"].as_array_mut().unwrap() {
        mutant["outcome"] = serde_json::json!("pending");
    }
    std::fs::write(&path, result.to_string()).unwrap();
    ctx.deadline = Instant::now() + Duration::from_secs(3600);
    let _ = adlc_packs::steps::mutation(&ctx);
    let resumed: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let completed = |v: &serde_json::Value| {
        v["mutants"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["outcome"] != "pending")
            .count()
    };
    assert!(completed(&resumed) > completed(&result));
    assert_eq!(
        std::fs::read_to_string(top.join(".git/baselines")).unwrap(),
        "baseline\n"
    );
    result = resumed;
    result["binaryVersion"] = serde_json::json!("old-synthetic-version");
    std::fs::write(path, result.to_string()).unwrap();
    let _ = adlc_packs::steps::mutation(&step_ctx(&top, &state));
    assert_eq!(
        std::fs::read_to_string(top.join(".git/baselines")).unwrap(),
        "baseline\nbaseline\n"
    );
}

#[test]
fn mutation_requires_the_sealed_ticket_and_cannot_waive_its_tests() {
    if !support::isolate_cargo(
        "mutation_pack::mutation_requires_the_sealed_ticket_and_cannot_waive_its_tests",
    ) {
        return;
    }
    let (top, state) = mutation_step_fixture();
    let mut ctx = step_ctx(&top, &state);
    ctx.tests_required = false;
    assert_eq!(
        adlc_packs::steps::mutation(&ctx),
        adlc_packs::steps::Verdict::Pass
    );
    assert!(
        state.join("mutation/result.json").exists(),
        "sealed ticket requires mutation even without a late requirement"
    );
    let path = top.join(".adlc/changes").join(ctx.run).join("ticket.json");
    let mut ticket: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    ticket["tests"]["required"] = serde_json::json!(false);
    std::fs::write(path, ticket.to_string()).unwrap();
    support::refusal(adlc_packs::steps::mutation(&ctx), "ticket");
}

#[test]
fn kill_evidence_vectors_hold() {
    const FILE: &str = "mutator/kill-evidence.jsonl";
    let cases = vectors::load(FILE).unwrap();
    for case in &cases {
        adlc_conformance::schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let report = case.value["report"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| line.as_str().unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            adlc_packs::mutation::reports_test_failure(&report),
            case.str("expect") == "killed",
            "{}",
            case.at()
        );
    }
}
