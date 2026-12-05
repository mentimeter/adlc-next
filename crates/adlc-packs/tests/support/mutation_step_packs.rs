use crate::{
    changes, freeze, manifest,
    mutation::{check_totals_with_packs, check_with_packs},
    steps::{Ctx, Verdict},
};
use adlc_conformance::fixture::{self, Scratch};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[path = "mutation_recheck_steps.rs"]
mod recheck_steps;
#[cfg(unix)]
#[path = "mutation_switched_steps.rs"]
mod switched_steps;
#[path = "mutation_used_tests.rs"]
mod used_tests;

const RUN: &str = "T-00000000000000000000000000";
const PLAIN: &str = r#"{"schema":"adlc.pack/1","id":"plain","files":["**/*.unit"],"testFiles":["tests/**"],"test":{"command":null,"results":null},"staticChecks":[],"grammars":[{"files":["**/*.other"],"wasm":"syntax.wasm"}],"rules":"rules.json"}"#;

struct Scenario {
    scratch: Scratch,
    state: PathBuf,
}
impl Scenario {
    fn new(mixed: bool) -> Self {
        Self::with_test(mixed, None)
    }
    fn with_test(mixed: bool, test: Option<Value>) -> Self {
        Self::with_helper(mixed, test, None)
    }
    fn with_helper(mixed: bool, test: Option<Value>, helper: Option<&str>) -> Self {
        Self::with_overrides(mixed, test, helper, None)
    }
    fn with_overrides(
        mixed: bool,
        test: Option<Value>,
        helper: Option<&str>,
        overrides: Option<Value>,
    ) -> Self {
        Self::with_lib_change(mixed, test, helper, overrides, None)
    }
    fn with_lib_change(
        mixed: bool,
        test: Option<Value>,
        helper: Option<&str>,
        overrides: Option<Value>,
        lib_change: Option<(&str, &str)>,
    ) -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let scratch = Scratch::new(&root.join("target/tmp"), "pack-step-unmatched").unwrap();
        let top = &scratch.path;
        fixture::copy_tree(&root.join("conformance/packs/rust/test-repo"), top).unwrap();
        fs::write(top.join(".gitignore"), "/target\n").unwrap();
        for args in [
            vec!["init", "--quiet", "--initial-branch=master"],
            vec!["add", "."],
            vec![
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--quiet",
                "-m",
                "fixture",
            ],
        ] {
            let output = adlc_conformance::test_env::git()
                .args(args)
                .current_dir(top)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let state = top.join(".git/run");
        if let Some(source) = helper {
            fs::write(top.join(".git/helper.rs"), source).unwrap();
            assert!(
                std::process::Command::new("rustc")
                    .args([
                        ".git/helper.rs",
                        "-o",
                        &format!(".git/helper{}", std::env::consts::EXE_SUFFIX)
                    ])
                    .current_dir(top)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        fs::create_dir_all(&state).unwrap();
        changes::record_base(top, &state).unwrap();
        let dir = top.join(".adlc/changes").join(RUN);
        fs::create_dir_all(&dir).unwrap();
        let mut ticket: Value = serde_json::from_str(include_str!(
            "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        ticket["id"] = json!(RUN);
        ticket["tests"] = json!({"required":true,"skipReason":""});
        fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
        let mut config = json!({"test":test.clone().unwrap_or_else(|| json!({"command":"git diff --no-index --quiet -- .git/green .git/green"}))});
        if let Some(overrides) = overrides {
            config["staticChecks"] = overrides;
        }
        fs::write(top.join(".adlc/config.json"), config.to_string()).unwrap();
        if test.is_some() {
            for args in [
                vec!["add", ".adlc/config.json"],
                vec![
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "--quiet",
                    "-m",
                    "Scoped config",
                ],
            ] {
                assert!(
                    adlc_conformance::test_env::git()
                        .args(args)
                        .current_dir(top)
                        .status()
                        .unwrap()
                        .success()
                );
            }
            changes::record_base(top, &state).unwrap();
        }
        fs::write(dir.join("spec.md"), "# Change\n\n## Intent\nReport unmatched source.\n\n## Done when\nFirst outcome.\nSecond outcome.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `git --version`\nCheck 2: `git --version`\n").unwrap();
        fs::write(top.join("tests/new.rs"), "// Synthetic red-test marker.\n").unwrap();
        let scenario = Self { scratch, state };
        freeze::accept_planner_ticket(&scenario.scratch.path, RUN, &scenario.state).unwrap();
        assert_eq!(crate::steps::test_first(&scenario.ctx()), Verdict::Pass);
        let top = &scenario.scratch.path;
        fs::write(top.join(".git/green"), "pass").unwrap();
        fs::write(top.join("src/value.unit"), "unparsed source\n").unwrap();
        if mixed {
            let file = top.join("src/lib.rs");
            let source = fs::read_to_string(&file).unwrap();
            let (from, to) = lib_change.unwrap_or(("return 9900;", "return 9901;"));
            assert!(source.contains(from), "the fixture must hold {from}");
            fs::write(file, source.replacen(from, to, 1)).unwrap();
        }
        assert_eq!(crate::steps::build(&scenario.ctx()), Verdict::Pass);
        scenario
    }
    fn ctx(&self) -> Ctx<'_> {
        Ctx {
            top: &self.scratch.path,
            run: RUN,
            run_dir: &self.state,
            deadline: Instant::now() + crate::steps::STEP_BUDGET,
            tests_required: true,
            config_only_no_test: false,
            frozen_at: None,
            frozen_base: None,
            built_tree: None,
            existing_work: None,
        }
    }
    fn check(&self, mixed: bool) -> Verdict {
        self.check_totals(mixed).err().unwrap_or(Verdict::Pass)
    }
    fn check_totals(&self, mixed: bool) -> Result<Value, Verdict> {
        let mut packs = vec![manifest::parse("plain", PLAIN).unwrap()];
        if mixed {
            packs.push(
                manifest::builtin()
                    .unwrap()
                    .iter()
                    .find(|pack| pack.id == "rust")
                    .unwrap()
                    .clone(),
            );
        }
        check_totals_with_packs(&self.ctx(), &packs, |pack, name| {
            if pack.id != "plain" {
                return Ok(manifest::builtin_file(&pack.id, name)
                    .expect("embedded fixture asset")
                    .to_vec());
            }
            Ok(match name {
                "pack.json" => PLAIN.as_bytes().to_vec(),
                "rules.json" => br#"{"schema":"adlc.rules/1","rules":[]}"#.to_vec(),
                "syntax.wasm" => manifest::builtin_file("rust", "rust.wasm")
                    .unwrap()
                    .to_vec(),
                _ => panic!("unexpected synthetic asset {name}"),
            })
        })
    }
    fn report(&self) -> Value {
        serde_json::from_slice(&fs::read(self.state.join("mutation/result.json")).unwrap()).unwrap()
    }
    fn assert_summary_names_unmatched(&self) {
        let summary: Value =
            serde_json::from_slice(&fs::read(self.state.join("mutation/summary.json")).unwrap())
                .unwrap();
        let message = summary["message"].as_str().unwrap();
        assert!(message.contains("src/value.unit"), "{summary}");
        assert!(!message.contains("Ignored explanations"), "{summary}");
        assert!(!message.contains(": ."), "{summary}");
        // Mutants that ran the selected command end the summary with why. A run without
        // mutants planned nothing, so it gives no reason.
        let ran = !message.contains("Mutation passed: 0 selected");
        assert_eq!(
            message.ends_with(
                "\nrelated unavailable: the test command does not end in a runner form that the pack knows"
            ),
            ran,
            "{summary}"
        );
    }
}

#[test]
fn lint_cut_is_a_failure_even_without_findings() {
    let report = crate::lint::Report {
        cut: Some("tests/added.rs".into()),
        ..Default::default()
    };
    assert!(crate::lint::failure(&report).is_some());
}

fn rust_lint_check(scenario: &Scenario, budget: Duration) -> Verdict {
    let pack = manifest::builtin()
        .unwrap()
        .iter()
        .find(|p| p.id == "rust")
        .unwrap();
    let mut ctx = scenario.ctx();
    ctx.deadline = Instant::now() + budget;
    check_with_packs(&ctx, std::slice::from_ref(pack), |pack, name| {
        Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec())
    })
}

fn new_test(scenario: &Scenario, name: &str, text: &str) {
    fs::write(scenario.scratch.path.join("tests").join(name), text).unwrap();
}

fn run_data_reference() -> String {
    format!("// {}/{}\n", ".adlc", "changes")
}

#[test]
fn mutation_baseline_syntax_refuses_a_broken_test_when_static_checks_are_replaced() {
    let scenario = Scenario::with_overrides(
        true,
        None,
        None,
        Some(json!({"rust/format":"git --version","rust/clippy":"git --version"})),
    );
    new_test(&scenario, "broken.rs", "fn broken( {\n");
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    let Verdict::NotReady { message, .. } = verdict else {
        panic!("baseline syntax must refuse: {verdict:?}")
    };
    assert!(message.contains("baseline syntaxCheck"), "{message}");
    assert_eq!(
        fs::read(scenario.state.join("frozen.json")).unwrap(),
        frozen
    );
}

#[test]
fn mutation_new_test_lint_error_refuses_without_freezing() {
    let scenario = Scenario::new(false);
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    new_test(&scenario, "added.rs", &run_data_reference());
    let (verdict, trace) =
        crate::trace::recording(|| rust_lint_check(&scenario, crate::steps::STEP_BUDGET));
    let Verdict::NotReady { message, .. } = verdict else {
        panic!("lint must refuse: {verdict:?}")
    };
    assert!(message.contains("run-data-reference"), "{message}");
    assert!(trace.causes.contains(&"lint-failed"), "{:?}", trace.causes);
    assert_eq!(
        fs::read(scenario.state.join("frozen.json")).unwrap(),
        frozen
    );
}

#[test]
fn mutation_new_test_pack_lint_error_refuses_without_freezing() {
    let scenario = Scenario::new(false);
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    new_test(
        &scenario,
        "added.rs",
        "fn check(client: Client) { client.danger_accept_invalid_certs(true); }\n",
    );
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    let Verdict::NotReady { message, .. } = verdict else {
        panic!("pack lint must refuse: {verdict:?}")
    };
    assert!(message.contains("tls-checks-off"), "{message}");
    assert_eq!(
        fs::read(scenario.state.join("frozen.json")).unwrap(),
        frozen
    );
}

fn replaced_lint_scenario() -> Scenario {
    Scenario::with_overrides(
        false,
        Some(json!({"command":"git diff --no-index --quiet -- .git/green .git/green"})),
        None,
        Some(json!({"rust/security-lint":"git --version"})),
    )
}

#[test]
fn mutation_replaced_pack_lint_still_refuses_common_errors() {
    let scenario = replaced_lint_scenario();
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    new_test(&scenario, "added.rs", &run_data_reference());
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    let Verdict::NotReady { message, .. } = verdict else {
        panic!("common lint must refuse: {verdict:?}")
    };
    assert!(message.contains("run-data-reference"), "{message}");
    assert_eq!(
        fs::read(scenario.state.join("frozen.json")).unwrap(),
        frozen
    );
}

#[test]
fn mutation_replaced_pack_lint_uses_only_common_rules() {
    let scenario = replaced_lint_scenario();
    new_test(
        &scenario,
        "added.rs",
        "struct Client;\n\nimpl Client {\n    fn danger_accept_invalid_certs(&self, _: bool) {}\n}\n\n#[test]\nfn check() {\n    let client = Client;\n    client.danger_accept_invalid_certs(true);\n}\n",
    );
    assert_eq!(
        rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
        Verdict::Pass
    );
    assert!(
        freeze::frozen_paths(&scenario.state)
            .unwrap()
            .contains(&"tests/added.rs".to_string())
    );
}

#[test]
fn mutation_new_test_reasoned_lint_ignore_passes_and_freezes() {
    let scenario = Scenario::new(false);
    let text = format!(
        "// adlc-lint-ignore run-data-reference -- This test names a documented folder without reading it.\n{}",
        run_data_reference()
    );
    new_test(&scenario, "added.rs", &text);
    assert_eq!(
        rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
        Verdict::Pass
    );
    assert!(
        freeze::frozen_paths(&scenario.state)
            .unwrap()
            .contains(&"tests/added.rs".to_string())
    );
    let top = &scenario.scratch.path;
    assert!(
        adlc_conformance::test_env::git()
            .args(["add", "--", "tests/added.rs"])
            .current_dir(top)
            .status()
            .unwrap()
            .success()
    );
    let tree = adlc_conformance::test_env::git()
        .arg("write-tree")
        .current_dir(top)
        .output()
        .unwrap();
    assert!(tree.status.success());
    let tree = std::str::from_utf8(&tree.stdout).unwrap().trim();
    let report =
        crate::lint::for_review(top, tree, &[("tests/added.rs".into(), [1, 2].into())]).unwrap();
    assert!(
        report
            .ignores
            .iter()
            .any(|entry| entry.used && entry.rules.iter().any(|rule| rule == "run-data-reference"))
    );
}

#[test]
fn mutation_prepares_one_linter_for_many_new_tests_with_the_same_docs() {
    let scenario = Scenario::new(false);
    for index in 0..12 {
        new_test(&scenario, &format!("added{index}.rs"), "// clean test\n");
    }
    crate::lint::reset_preparation_count();
    assert_eq!(
        rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
        Verdict::Pass
    );
    assert_eq!(crate::lint::new_test_preparation_count(), 1);
    assert_eq!(crate::lint::preparation_count(), 2);
    let frozen = freeze::frozen_paths(&scenario.state).unwrap();
    assert!((0..12).all(|index| frozen.contains(&format!("tests/added{index}.rs"))));
    let cache: Value =
        serde_json::from_slice(&fs::read(scenario.state.join("mutation/lint-clean.json")).unwrap())
            .unwrap();
    assert_eq!(cache["files"].as_object().unwrap().len(), 12);
}

#[test]
fn mutation_prepares_once_per_matching_pack_group() {
    let scenario = Scenario::with_overrides(
        false,
        None,
        None,
        Some(json!({"typescript/typecheck":"git --version"})),
    );
    for index in 0..2 {
        new_test(
            &scenario,
            &format!("added{index}.rs"),
            "// clean Rust test\n",
        );
    }
    let top = &scenario.scratch.path;
    fs::create_dir(top.join("__tests__")).unwrap();
    for index in 0..2 {
        fs::write(
            top.join(format!("__tests__/added{index}.test.ts")),
            "// clean TypeScript test\n",
        )
        .unwrap();
    }
    let packs = manifest::builtin().unwrap();
    crate::lint::reset_preparation_count();
    let verdict = check_with_packs(&scenario.ctx(), packs, |pack, name| {
        Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec())
    });
    assert_eq!(verdict, Verdict::Pass);
    assert_eq!(crate::lint::new_test_preparation_count(), 2);
    assert_eq!(crate::lint::preparation_count(), 3);
    let cache: Value =
        serde_json::from_slice(&fs::read(scenario.state.join("mutation/lint-clean.json")).unwrap())
            .unwrap();
    assert_eq!(cache["files"].as_object().unwrap().len(), 4);
}

#[test]
fn mutation_reused_linter_checks_later_files_and_keeps_prior_clean_progress() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "first.rs", "// clean test\n");
    new_test(
        &scenario,
        "second.rs",
        "fn check(client: Client) { client.danger_accept_invalid_certs(true); }\n",
    );
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    let Verdict::NotReady { message, .. } = verdict else {
        panic!("later file must be linted: {verdict:?}")
    };
    assert!(message.contains("tls-checks-off"), "{message}");
    let cache: Value =
        serde_json::from_slice(&fs::read(scenario.state.join("mutation/lint-clean.json")).unwrap())
            .unwrap();
    assert!(cache["files"]["tests/first.rs"].is_string());
    assert!(cache["files"]["tests/second.rs"].is_null());
    assert_eq!(
        fs::read(scenario.state.join("frozen.json")).unwrap(),
        frozen
    );
}

#[test]
fn mutation_oversized_new_test_is_refused_without_freezing() {
    let scenario = Scenario::new(false);
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    new_test(&scenario, "oversized.rs", &"x".repeat(4 * 1024 * 1024 + 1));
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    let Verdict::NotReady { message, next, .. } = verdict else {
        panic!("oversized test must be refused: {verdict:?}")
    };
    assert!(message.contains("lint-incomplete"), "{message}");
    assert!(next.contains("split or shrink"), "{next}");
    assert_eq!(
        fs::read(scenario.state.join("frozen.json")).unwrap(),
        frozen
    );
    assert!(!scenario.state.join("mutation/lint-clean.json").exists());
}

#[test]
fn mutation_lint_cut_without_progress_after_full_budget_is_counted() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "slow.rs", "// clean test\n");
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    crate::lint::set_lint_deadline_after_read(Some(crate::steps::STEP_BUDGET));
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    crate::lint::set_lint_deadline_after_read(None);
    let Verdict::NotReady { message, next, .. } = verdict else {
        panic!("a full-budget lint cut without progress must be counted: {verdict:?}")
    };
    assert!(message.contains("tests/slow.rs"), "{message}");
    assert!(next.contains("split or simplify"), "{next}");
    assert_eq!(
        fs::read(scenario.state.join("frozen.json")).unwrap(),
        frozen
    );
    assert!(!scenario.state.join("mutation/lint-clean.json").exists());
}

#[test]
fn mutation_lint_rejects_growth_before_post_lint_read() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "growing.rs", "// clean test\n");
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    crate::mutation::set_grow_test_after_lint(true);
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    crate::mutation::set_grow_test_after_lint(false);
    let Verdict::NotReady { message, next, .. } = verdict else {
        panic!("a test grown after lint must be refused: {verdict:?}")
    };
    assert!(message.contains("lint-incomplete"), "{message}");
    assert!(message.contains("tests/growing.rs"), "{message}");
    assert!(next.contains("split or shrink"), "{next}");
    assert_eq!(
        fs::read(scenario.state.join("frozen.json")).unwrap(),
        frozen
    );
    assert!(!scenario.state.join("mutation/lint-clean.json").exists());
}

#[test]
fn mutation_lint_reserve_cuts_after_first_file_and_resumes() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "first.rs", "// clean first test\n");
    new_test(&scenario, "second.rs", "// clean second test\n");
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    crate::mutation::set_lint_clock_after_clean(Some(
        crate::steps::STEP_BUDGET - Duration::from_secs(59),
    ));
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    crate::mutation::set_lint_clock_after_clean(None);
    assert!(matches!(verdict, Verdict::Progressed { .. }), "{verdict:?}");
    let cache: Value =
        serde_json::from_slice(&fs::read(scenario.state.join("mutation/lint-clean.json")).unwrap())
            .unwrap();
    assert!(cache["files"]["tests/first.rs"].is_string());
    assert!(cache["files"]["tests/second.rs"].is_null());
    assert_eq!(
        fs::read(scenario.state.join("frozen.json")).unwrap(),
        frozen
    );
    assert_eq!(
        rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
        Verdict::Pass
    );
    let frozen = freeze::frozen_paths(&scenario.state).unwrap();
    assert!(frozen.contains(&"tests/first.rs".to_string()));
    assert!(frozen.contains(&"tests/second.rs".to_string()));
}

#[test]
fn mutation_lint_reserve_cuts_after_last_file_before_handoff() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "first.rs", "// clean test\n");
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    crate::mutation::set_lint_clock_after_clean(Some(
        crate::steps::STEP_BUDGET - Duration::from_secs(59),
    ));
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    crate::mutation::set_lint_clock_after_clean(None);
    assert!(matches!(verdict, Verdict::Progressed { .. }), "{verdict:?}");
    assert_eq!(
        fs::read(scenario.state.join("frozen.json")).unwrap(),
        frozen
    );
    let cache: Value =
        serde_json::from_slice(&fs::read(scenario.state.join("mutation/lint-clean.json")).unwrap())
            .unwrap();
    assert!(cache["files"]["tests/first.rs"].is_string());
    assert_eq!(
        rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
        Verdict::Pass
    );
}

#[test]
fn mutation_lint_all_cached_does_not_require_handoff_reserve() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "first.rs", "// clean test\n");
    fs::remove_file(scenario.scratch.path.join(".git/green")).unwrap();
    assert!(matches!(
        rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
        Verdict::NotReady { .. }
    ));
    fs::write(scenario.scratch.path.join(".git/green"), "pass").unwrap();
    crate::lint::reset_preparation_count();
    crate::mutation::set_lint_clock_after_clean(Some(
        crate::steps::STEP_BUDGET - Duration::from_secs(59),
    ));
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    crate::mutation::set_lint_clock_after_clean(None);
    assert_eq!(verdict, Verdict::Pass);
    assert_eq!(crate::lint::new_test_preparation_count(), 0);
    assert_eq!(crate::lint::preparation_count(), 1);
    assert!(
        freeze::frozen_paths(&scenario.state)
            .unwrap()
            .contains(&"tests/first.rs".to_string())
    );
}

#[test]
fn mutation_lint_rejects_oversized_before_lint_read() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "oversized.rs", &"x".repeat(4 * 1024 * 1024 + 1));
    let path = "tests/oversized.rs".to_string();
    let deadline = Instant::now() + crate::steps::STEP_BUDGET;
    let mut prepared =
        crate::lint::prepare_new_tests(vec![], std::slice::from_ref(&path), deadline)
            .unwrap()
            .unwrap();
    let error = crate::lint::run_new_test(
        &scenario.scratch.path,
        &mut prepared,
        &path,
        "wrong digest",
        deadline,
    )
    .unwrap_err();
    assert!(
        error.message.contains("lint-incomplete"),
        "{}",
        error.message
    );
    assert!(error.next.contains("split or shrink"), "{}", error.next);
}

#[test]
fn mutation_new_clean_test_passes_and_freezes() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "added.rs", "// clean test\n");
    assert_eq!(
        rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
        Verdict::Pass
    );
    assert!(
        freeze::frozen_paths(&scenario.state)
            .unwrap()
            .contains(&"tests/added.rs".to_string())
    );
}

fn frozen_sha(scenario: &Scenario, path: &str) -> String {
    let frozen: Value =
        serde_json::from_slice(&fs::read(scenario.state.join("frozen.json")).unwrap()).unwrap();
    frozen["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["path"] == path)
        .unwrap_or_else(|| panic!("{path} is not frozen: {frozen}"))["sha256"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn sha(bytes: &[u8]) -> String {
    use sha2::Digest;
    adlc_evidence::lower_hex(&sha2::Sha256::digest(bytes))
}

#[test]
fn mutation_test_added_to_a_run_owned_file_passes_and_refreezes() {
    let scenario = Scenario::new(false);
    let path = scenario.scratch.path.join("tests/new.rs");
    let frozen = fs::read(&path).unwrap();
    assert_eq!(frozen_sha(&scenario, "tests/new.rs"), sha(&frozen));
    for added in ["// added after\n", "// added before\n"] {
        let mut grown = fs::read(&path).unwrap();
        if added.contains("before") {
            grown.splice(0..0, added.bytes());
        } else {
            grown.extend_from_slice(added.as_bytes());
        }
        fs::write(&path, &grown).unwrap();
        assert_eq!(
            rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
            Verdict::Pass
        );
        // The core re-freezes the grown file and keeps a copy for the next comparison.
        assert_eq!(frozen_sha(&scenario, "tests/new.rs"), sha(&grown));
        assert_eq!(freeze::copy(&scenario.state, &sha(&grown)), Some(grown));
    }
    assert!(freeze::copy(&scenario.state, &sha(&frozen)).is_none());
}

#[test]
fn mutation_and_later_checks_accept_a_run_owned_file_grown_after_the_test_first_commit() {
    let scenario = Scenario::new(false);
    let top = &scenario.scratch.path;
    let git = |args: &[&str]| {
        let output = adlc_conformance::test_env::git()
            .args(args)
            .current_dir(top)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let commit = |message: &str| {
        git(&["add", "--all"]);
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            message,
        ]);
        git(&["rev-parse", "HEAD"])
    };
    let first = commit("Synthetic test-first");
    let base = changes::base(&scenario.state).unwrap();
    let ctx = || {
        let mut ctx = scenario.ctx();
        ctx.frozen_at = Some(first.clone());
        ctx.frozen_base = Some(base.clone());
        ctx
    };
    let path = top.join("tests/new.rs");
    let mut grown = fs::read(&path).unwrap();
    grown.extend_from_slice(b"// added test\n");
    fs::write(&path, &grown).unwrap();
    commit("Synthetic mutation test");
    let pack = manifest::builtin()
        .unwrap()
        .iter()
        .find(|p| p.id == "rust")
        .unwrap();
    let verdict = check_with_packs(&ctx(), std::slice::from_ref(pack), |pack, name| {
        Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec())
    });
    assert_eq!(verdict, Verdict::Pass);
    assert_eq!(frozen_sha(&scenario, "tests/new.rs"), sha(&grown));
    // A later step that checks the freeze against the test-first commit accepts it.
    crate::steps::verify_frozen(&ctx()).unwrap();
    // A further change to the grown file is still a frozen change.
    fs::write(&path, b"// replaced\n").unwrap();
    assert!(crate::steps::verify_frozen(&ctx()).is_err());
}

#[test]
fn mutation_changed_line_in_a_run_owned_file_is_refused_without_freezing() {
    let scenario = Scenario::new(false);
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    let path = scenario.scratch.path.join("tests/new.rs");
    let text = fs::read_to_string(&path).unwrap();
    for changed in [
        format!("{}// added test\n", text.replace("marker", "label")),
        "// replaced test\n".to_string(),
    ] {
        fs::write(&path, changed).unwrap();
        let (verdict, trace) =
            crate::trace::recording(|| rust_lint_check(&scenario, crate::steps::STEP_BUDGET));
        let Verdict::NotReady { message, next } = verdict else {
            panic!("a changed frozen line must refuse: {verdict:?}")
        };
        assert!(message.contains("`tests/new.rs`"), "{message}");
        assert!(message.contains("other than added lines"), "{message}");
        assert!(next.contains("Restore the frozen lines"), "{next}");
        assert!(
            trace.causes.contains(&"frozen-changed"),
            "{:?}",
            trace.causes
        );
        assert_eq!(
            fs::read(scenario.state.join("frozen.json")).unwrap(),
            frozen
        );
    }
}

fn test_data_scenario(globs: &[&str]) -> Scenario {
    Scenario::with_test(
        false,
        Some(json!({
            "command":"git diff --no-index --quiet -- .git/green .git/green",
            "dataFiles":globs,
        })),
    )
}

#[test]
fn mutation_new_test_data_file_passes_and_freezes() {
    let scenario = test_data_scenario(&["testdata/*.jsonl"]);
    let top = &scenario.scratch.path;
    fs::create_dir_all(top.join("testdata")).unwrap();
    fs::write(top.join("testdata/cases.jsonl"), "{\"case\":1}\n").unwrap();
    assert_eq!(
        rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
        Verdict::Pass
    );
    assert!(
        freeze::frozen_paths(&scenario.state)
            .unwrap()
            .contains(&"testdata/cases.jsonl".to_string())
    );
}

#[test]
fn mutation_refuses_a_data_file_outside_the_base_test_data() {
    for globs in [&[][..], &["fixtures/*.jsonl"][..]] {
        let scenario = test_data_scenario(globs);
        let top = &scenario.scratch.path;
        let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
        fs::create_dir_all(top.join("testdata")).unwrap();
        fs::write(top.join("testdata/cases.jsonl"), "{\"case\":1}\n").unwrap();
        let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
        let Verdict::NotReady { message, .. } = verdict else {
            panic!("data outside test.dataFiles is not a test: {verdict:?}")
        };
        assert!(message.contains("Restore the implementation"), "{message}");
        assert_eq!(
            fs::read(scenario.state.join("frozen.json")).unwrap(),
            frozen
        );
    }
}

#[test]
fn mutation_test_added_to_a_base_test_file_is_refused() {
    let scenario = Scenario::new(false);
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    let path = scenario.scratch.path.join("tests/passing.rs");
    let mut grown = fs::read(&path).unwrap();
    grown.extend_from_slice(b"// added test\n");
    fs::write(&path, grown).unwrap();
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    let Verdict::NotReady { message, .. } = verdict else {
        panic!("a base test must stay unchanged: {verdict:?}")
    };
    assert!(message.contains("Restore the implementation"), "{message}");
    assert_eq!(
        fs::read(scenario.state.join("frozen.json")).unwrap(),
        frozen
    );
}

#[test]
fn mutation_lints_the_tests_added_to_a_run_owned_file() {
    let scenario = Scenario::new(false);
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    let path = scenario.scratch.path.join("tests/new.rs");
    let mut grown = fs::read(&path).unwrap();
    grown.extend_from_slice(run_data_reference().as_bytes());
    fs::write(&path, grown).unwrap();
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    let Verdict::NotReady { message, .. } = verdict else {
        panic!("lint must refuse: {verdict:?}")
    };
    assert!(message.contains("run-data-reference"), "{message}");
    assert_eq!(
        fs::read(scenario.state.join("frozen.json")).unwrap(),
        frozen
    );
}

#[test]
fn mutation_lint_cut_records_clean_files_and_resumes() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "first.rs", "// clean test\n");
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    fs::remove_file(scenario.scratch.path.join(".git/green")).unwrap();
    assert!(matches!(
        rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
        Verdict::NotReady { .. }
    ));
    let cache = fs::read_to_string(scenario.state.join("mutation/lint-clean.json")).unwrap();
    assert!(cache.contains("tests/first.rs"), "{cache}");
    new_test(&scenario, "second.rs", "// another clean test\n");
    fs::write(scenario.scratch.path.join(".git/green"), "pass").unwrap();
    let verdict = rust_lint_check(&scenario, Duration::from_secs(1));
    assert!(matches!(verdict, Verdict::Progressed { .. }), "{verdict:?}");
    assert_eq!(
        fs::read(scenario.state.join("frozen.json")).unwrap(),
        frozen
    );
    assert_eq!(
        fs::read_to_string(scenario.state.join("mutation/lint-clean.json")).unwrap(),
        cache
    );
    assert_eq!(
        rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
        Verdict::Pass
    );
    let paths = freeze::frozen_paths(&scenario.state).unwrap();
    assert!(paths.contains(&"tests/first.rs".to_string()));
    assert!(paths.contains(&"tests/second.rs".to_string()));
}

#[test]
fn mutation_lint_rechecks_an_edited_recorded_file() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "first.rs", "// clean test\n");
    fs::remove_file(scenario.scratch.path.join(".git/green")).unwrap();
    assert!(matches!(
        rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
        Verdict::NotReady { .. }
    ));
    let cache = fs::read_to_string(scenario.state.join("mutation/lint-clean.json")).unwrap();
    assert!(cache.contains("tests/first.rs"));
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    new_test(&scenario, "first.rs", &run_data_reference());
    fs::write(scenario.scratch.path.join(".git/green"), "pass").unwrap();
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    let Verdict::NotReady { message, .. } = verdict else {
        panic!("edited test must be linted: {verdict:?}")
    };
    assert!(message.contains("run-data-reference"), "{message}");
    assert_eq!(
        fs::read(scenario.state.join("frozen.json")).unwrap(),
        frozen
    );
}

#[test]
fn mutation_lint_invalidates_saved_files_when_asset_key_changes() {
    use sha2::{Digest, Sha256};
    let scenario = Scenario::new(false);
    new_test(&scenario, "first.rs", "// clean test\n");
    fs::remove_file(scenario.scratch.path.join(".git/green")).unwrap();
    assert!(matches!(
        rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
        Verdict::NotReady { .. }
    ));
    let cache_path = scenario.state.join("mutation/lint-clean.json");
    let mut cache: Value = serde_json::from_slice(&fs::read(&cache_path).unwrap()).unwrap();
    let text = run_data_reference();
    new_test(&scenario, "first.rs", &text);
    cache["files"]["tests/first.rs"] =
        json!(adlc_evidence::lower_hex(&Sha256::digest(text.as_bytes())));
    cache["key"] = json!("stale-assets-or-binary");
    fs::write(cache_path, cache.to_string()).unwrap();
    fs::write(scenario.scratch.path.join(".git/green"), "pass").unwrap();
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    let Verdict::NotReady { message, .. } = verdict else {
        panic!("stale cache must not skip lint: {verdict:?}")
    };
    assert!(message.contains("run-data-reference"), "{message}");
}

#[test]
fn mutation_lint_and_following_work_stay_before_hard_deadline() {
    let scenario = Scenario::new(false);
    for index in 0..25 {
        new_test(
            &scenario,
            &format!("large{index}.rs"),
            &format!("// {}\n", "x".repeat(512 * 1024)),
        );
    }
    let start = Instant::now();
    let budget = Duration::from_secs(4);
    let _verdict = rust_lint_check(&scenario, budget);
    assert!(start.elapsed() < budget, "elapsed: {:?}", start.elapsed());
}

#[test]
fn mutation_runs_the_scope_build_passed_and_new_tests_outside_fall_back() {
    let command = "git diff --no-index --quiet -- .git/green .git/green";
    let scenario = Scenario::with_test(
        false,
        Some(json!({
            "command":"git diff --no-index --quiet -- .git/missing .git/missing",
            "scopes":[{"paths":["src/**","tests/new.rs"],"command":command}]
        })),
    );
    assert_eq!(scenario.check(false), Verdict::Pass);
    assert_eq!(scenario.report()["testCommand"], command);
    fs::write(
        scenario.scratch.path.join("tests/other.rs"),
        "// New test outside the scope.\n",
    )
    .unwrap();
    let Verdict::NotReady { message, .. } = scenario.check(false) else {
        panic!("the new test must fall back to the full baseline");
    };
    assert!(
        message.contains("The test command fails without mutants."),
        "{message}"
    );
}

#[test]
fn mutation_runs_test_command_when_several_scopes_are_selected() {
    // test-first selects only the tests scope. build and mutation see a change in
    // src/ and tests/, so both scopes are selected, and mutation runs test.command.
    let full = "git diff --no-index --quiet -- ./.git/green ./.git/green";
    let scenario = Scenario::with_test(
        false,
        Some(json!({
            "command":full,
            "scopes":[
                {"paths":["src/**"],"command":"git diff --no-index --quiet -- src/value.unit src/value.unit"},
                {"paths":["tests/**"],"command":"git diff --no-index --quiet -- .git/green .git/green"}
            ]
        })),
    );
    assert_eq!(scenario.check(false), Verdict::Pass);
    assert_eq!(scenario.report()["testCommand"], full);
}

#[test]
fn mutation_step_reports_unmatched_source_in_result_and_summary() {
    let scenario = Scenario::new(false);
    assert_eq!(scenario.check(false), Verdict::Pass);
    let report = scenario.report();
    assert_eq!(report["unmatched"], json!(["src/value.unit"]));
    assert_eq!(report["mutants"], json!([]));
    scenario.assert_summary_names_unmatched();
}

#[test]
fn survivors_are_printed_as_found_and_match_the_refusal() {
    let scenario = Scenario::new(true);
    crate::mutation::REPORTED_SURVIVORS.with(|lines| lines.borrow_mut().clear());
    let Verdict::NotReady { message, .. } = scenario.check(true) else {
        panic!("the survivors need tests or explanations");
    };
    let printed = crate::mutation::REPORTED_SURVIVORS.with(|lines| lines.take());
    let report = scenario.report();
    let survivors = report["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["outcome"] == "survived")
        .collect::<Vec<_>>();
    assert!(survivors.len() >= 2, "{report}");
    let expected = survivors
        .iter()
        .map(|m| {
            let text = |key: &str| m[key].as_str().unwrap();
            let entry = format!(
                "{} ({} → {})",
                text("id"),
                text("original"),
                text("replacement")
            );
            assert!(
                message.contains(&entry),
                "the refusal lists `{entry}`: {message}"
            );
            format!("Mutant survived at {}:{}: {entry}", text("file"), m["line"])
        })
        .collect::<Vec<_>>();
    assert_eq!(
        printed, expected,
        "one line per survivor, in the order found"
    );
}

#[test]
fn mixed_step_reports_unmatched_source_and_requires_supported_survivor_notes() {
    let scenario = Scenario::new(true);
    let Verdict::NotReady { message, .. } = scenario.check(true) else {
        panic!("supported mutants still require tests or explanations");
    };
    assert!(message.contains("Surviving mutants"), "{message}");
    let mut report = scenario.report();
    assert_eq!(report["unmatched"], json!(["src/value.unit"]));
    let mutants = report["mutants"].as_array().unwrap();
    assert!(!mutants.is_empty());
    for m in mutants {
        let shown = format!(
            "{} ({} → {})",
            m["id"].as_str().unwrap(),
            m["original"].as_str().unwrap(),
            m["replacement"].as_str().unwrap()
        );
        assert!(
            message.contains(&shown),
            "refusal must show `{shown}`: {message}"
        );
    }
    assert!(
        mutants
            .iter()
            .all(|m| m["file"] == "src/lib.rs" && m["outcome"] == "survived")
    );
    let notes = json!({"schema":"adlc.mutation-notes/1","explanations":mutants.iter().map(|m|json!({"mutant":m["id"],"reason":"Synthetic baseline accepts each supported mutant."})).collect::<Vec<_>>()});
    fs::write(
        scenario
            .scratch
            .path
            .join(".adlc/changes")
            .join(RUN)
            .join("mutation.json"),
        notes.to_string(),
    )
    .unwrap();
    assert_eq!(scenario.check(true), Verdict::Pass);
    let after = scenario.report();
    assert!(after["ms"].as_u64().unwrap() >= report["ms"].as_u64().unwrap());
    report["ms"] = after["ms"].clone();
    assert_eq!(after, report, "notes reuse the supported outcomes");
    scenario.assert_summary_names_unmatched();
}

fn mixed_check_with_stall(scenario: &Scenario, stall: Duration) -> Verdict {
    let mut packs = vec![manifest::parse("plain", PLAIN).unwrap()];
    packs.push(
        manifest::builtin()
            .unwrap()
            .iter()
            .find(|pack| pack.id == "rust")
            .unwrap()
            .clone(),
    );
    let mut ctx = scenario.ctx();
    // The stall alone takes the call below the 60 s reserve after the mutants.
    ctx.deadline = Instant::now() + Duration::from_secs(60) + stall;
    crate::mutation::set_stall_after_mutants(Some(stall + Duration::from_millis(100)));
    let verdict = check_with_packs(&ctx, &packs, |pack, name| {
        if pack.id != "plain" {
            return Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec());
        }
        Ok(match name {
            "pack.json" => PLAIN.as_bytes().to_vec(),
            "rules.json" => br#"{"schema":"adlc.rules/1","rules":[]}"#.to_vec(),
            "syntax.wasm" => manifest::builtin_file("rust", "rust.wasm")
                .unwrap()
                .to_vec(),
            _ => panic!("unexpected synthetic asset {name}"),
        })
    });
    crate::mutation::set_stall_after_mutants(None);
    verdict
}

#[test]
fn mutation_stall_after_mutants_leaves_the_step_pending_without_freezing() {
    let scenario = Scenario::new(true);
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    let built = fs::read(scenario.state.join("built.json")).unwrap();
    let state = scenario.state.join("mutation");
    let untouched = || {
        assert_eq!(
            fs::read(scenario.state.join("frozen.json")).unwrap(),
            frozen
        );
        assert_eq!(fs::read(scenario.state.join("built.json")).unwrap(), built);
        assert!(!state.join("summary.json").exists());
        assert!(!state.join("totals.json").exists());
    };
    let stall = Duration::from_secs(2);
    let Verdict::Progressed { message, next } = mixed_check_with_stall(&scenario, stall) else {
        panic!("a call that ran mutants returns progress when the reserve is spent");
    };
    assert!(message.contains("nothing was frozen"), "{message}");
    assert!(next.contains("Call done"), "{next}");
    let report = scenario.report();
    let mutants = report["mutants"].as_array().unwrap();
    assert!(!mutants.is_empty());
    assert!(mutants.iter().all(|m| m["outcome"] != "pending"));
    untouched();
    // A call that runs no mutant cannot report progress again.
    let Verdict::NotReady { message, next } = mixed_check_with_stall(&scenario, stall) else {
        panic!("a call without mutant progress refuses when the reserve is spent");
    };
    assert!(message.contains("nothing was frozen"), "{message}");
    assert!(next.contains("finish sooner"), "{next}");
    untouched();
    // With the reserve left, the next call does the checks after the mutants.
    let Verdict::NotReady { message, .. } = scenario.check(true) else {
        panic!("survivors still need tests or explanations");
    };
    assert!(message.contains("Surviving mutants"), "{message}");
    let notes = json!({"schema":"adlc.mutation-notes/1","explanations":mutants.iter().map(|m|json!({"mutant":m["id"],"reason":"Synthetic baseline accepts each supported mutant."})).collect::<Vec<_>>()});
    fs::write(
        scenario
            .scratch
            .path
            .join(".adlc/changes")
            .join(RUN)
            .join("mutation.json"),
        notes.to_string(),
    )
    .unwrap();
    assert_eq!(scenario.check(true), Verdict::Pass);
    assert!(state.join("summary.json").exists());
}

#[test]
fn resumed_mutation_rechecks_the_unmutated_syntax_baseline() {
    let scenario = Scenario::new(true);
    let top = &scenario.scratch.path;
    let mut pack = manifest::builtin()
        .unwrap()
        .iter()
        .find(|p| p.id == "rust")
        .unwrap()
        .clone();
    pack.syntax_check =
        Some("git diff --no-index --quiet -- .git/syntax-ready .git/syntax-ready".into());
    fs::write(top.join(".git/syntax-ready"), "available").unwrap();
    let check = || {
        check_with_packs(
            &scenario.ctx(),
            std::slice::from_ref(&pack),
            |pack, name| Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec()),
        )
    };
    assert!(matches!(check(), Verdict::NotReady { .. }));
    let mut report = scenario.report();
    for mutant in report["mutants"].as_array_mut().unwrap() {
        mutant["outcome"] = json!("pending");
    }
    let result_path = scenario.state.join("mutation/result.json");
    fs::write(&result_path, report.to_string()).unwrap();
    fs::remove_file(top.join(".git/syntax-ready")).unwrap();
    let Verdict::NotReady { message, next } = check() else {
        panic!("resume must refuse an unavailable syntax checker");
    };
    assert!(message.contains("baseline syntaxCheck"), "{message}");
    assert!(next.contains("install"), "{next}");
    assert_eq!(
        scenario.report(),
        report,
        "do not classify any pending mutant"
    );
}

// The call's budget starts when its first test command is about to start, and that
// command's time limit counts from when it writes `marker`. Setup and process start on
// a loaded machine then cannot spend the budget before the command runs.
struct CommandBudget;
impl CommandBudget {
    fn start(budget: Duration, marker: PathBuf) -> Self {
        crate::mutation::set_budget_from_first_test_command(Some(budget));
        crate::command::set_timeout_from_start_marker(Some(marker));
        Self
    }
    fn started(&self) -> Instant {
        crate::mutation::budget_from_first_test_command_started()
            .expect("a test command must start the budget")
    }
}
impl Drop for CommandBudget {
    fn drop(&mut self) {
        crate::mutation::set_budget_from_first_test_command(None);
        crate::command::set_timeout_from_start_marker(None);
    }
}

// Use a synthetic syntax check here, not cargo check: compilation belongs to
// fixture setup, outside the two-second window being tested.
struct DeadlineScenario {
    scenario: Scenario,
    pack: manifest::Pack,
}
impl DeadlineScenario {
    fn new() -> Self {
        let command = format!("./.git/helper{}", std::env::consts::EXE_SUFFIX);
        let scenario = Scenario::with_helper(
            true,
            Some(json!({"command":command})),
            Some(
                r#"
fn main() {
    use std::{fs, path::Path, process, thread, time::Duration};
    if !Path::new(".git/green").exists() { process::exit(1); }
    if fs::read(".git/wait-source").is_ok_and(|source| source == fs::read("src/lib.rs").unwrap()) {
        fs::write(".git/mutant-started", "yes").unwrap();
        loop { thread::park(); }
    }
    if Path::new(".git/mutant-wait").exists() && fs::read("src/lib.rs").unwrap() != fs::read(".git/source").unwrap() {
        fs::write(".git/mutant-started", "yes").unwrap();
        thread::sleep(Duration::from_secs(30));
    }
    println!("test result: FAILED. 0 passed; 1 failed;");
    if Path::new(".git/source").exists() && fs::read("src/lib.rs").unwrap() != fs::read(".git/source").unwrap() { process::exit(1); }
    use std::io::Write;
    writeln!(fs::OpenOptions::new().create(true).append(true).open(".git/baselines").unwrap(), "baseline").unwrap();
}
"#,
            ),
        );
        let top = &scenario.scratch.path;
        fs::copy(top.join("src/lib.rs"), top.join(".git/source")).unwrap();
        let mut pack = manifest::builtin()
            .unwrap()
            .iter()
            .find(|p| p.id == "rust")
            .unwrap()
            .clone();
        pack.syntax_check = Some("git diff --no-index --quiet -- .git/green .git/green".into());
        let fixture = Self { scenario, pack };
        assert_eq!(fixture.check(crate::steps::STEP_BUDGET), Verdict::Pass);
        let mut result = fixture.scenario.report();
        result["baselineMs"] = json!(461109);
        for mutant in result["mutants"].as_array_mut().unwrap() {
            mutant["outcome"] = json!("pending");
            mutant["timeoutMs"] = json!(987654321);
        }
        fs::write(
            fixture.scenario.state.join("mutation/result.json"),
            result.to_string(),
        )
        .unwrap();
        fs::write(
            fixture.scenario.scratch.path.join(".git/mutant-wait"),
            "yes",
        )
        .unwrap();
        fs::remove_file(fixture.scenario.scratch.path.join(".git/baselines")).unwrap();
        fixture
    }
    fn check(&self, budget: Duration) -> Verdict {
        let mut ctx = self.scenario.ctx();
        ctx.deadline = Instant::now() + budget;
        check_with_packs(&ctx, std::slice::from_ref(&self.pack), |pack, name| {
            Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec())
        })
    }
    fn cut(&self) -> (String, String, Value) {
        let top = &self.scenario.scratch.path;
        let budget = CommandBudget::start(Duration::from_secs(2), top.join(".git/mutant-started"));
        let Verdict::NotReady { message, next } = self.check(crate::steps::STEP_BUDGET) else {
            panic!("the first mutant must be cut");
        };
        assert!(budget.started().elapsed() < Duration::from_secs(4));
        drop(budget);
        assert!(
            top.join(".git/mutant-started").exists(),
            "exercise the first mutant, not just setup"
        );
        let result = self.scenario.report();
        assert_eq!(result["baselineMs"], 461109);
        assert!(
            result["mutants"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["outcome"] == "pending")
        );
        assert_eq!(
            fs::read(top.join("src/lib.rs")).unwrap(),
            fs::read(top.join(".git/source")).unwrap()
        );
        assert!(!self.scenario.state.join("mutation/restore.json").exists());
        assert!(
            !top.join(".git/baselines").exists(),
            "reuse the saved baseline"
        );
        (message, next, result)
    }
}

#[test]
fn carry_requires_unchanged_inputs_and_an_added_test_file() {
    for change in [
        "code",
        "edit",
        "delete",
        "skip",
        "command",
        "version",
        "assets",
        "append",
        "unchanged",
        "no addition",
    ] {
        let fixture = DeadlineScenario::new();
        let top = &fixture.scenario.scratch.path;
        fs::remove_file(top.join(".git/mutant-wait")).unwrap();
        let path = fixture.scenario.state.join("mutation/result.json");
        let mut cached = fixture.scenario.report();
        cached["mutants"][0]["outcome"] = json!("killed");
        cached["mutants"][0]["ms"] = json!(543_210);
        let earlier_path = top.join("tests/passing.rs");
        let earlier = fs::read_to_string(&earlier_path).unwrap();
        match change {
            "code" => fs::write(top.join("setup.txt"), "new setup").unwrap(),
            "edit" => fs::write(earlier_path, format!("// edit\n{earlier}")).unwrap(),
            "delete" => fs::remove_file(earlier_path).unwrap(),
            "skip" => fs::write(earlier_path, format!("{earlier}\n#[ignore]\n")).unwrap(),
            "command" => cached["testCommand"] = json!("another-command"),
            "version" => cached["binaryVersion"] = json!("another-version"),
            "assets" => cached["packAssets"] = json!("different-assets"),
            "append" => fs::write(earlier_path, format!("{earlier}\n// a comment\n")).unwrap(),
            "unchanged" => {}
            "no addition" => cached["key"] = json!("stale-key"),
            _ => unreachable!(),
        }
        if change != "no addition" {
            fs::write(top.join("tests/added.rs"), "// freshly added\n").unwrap();
        }
        // Model a new checked build, so mutation's separate frozen-input and
        // build-snapshot checks need not accept edits during mutation.
        changes::save_built(
            &fixture.scenario.state,
            &changes::snapshot(top, &fixture.scenario.state).unwrap(),
        )
        .unwrap();
        fs::write(&path, cached.to_string()).unwrap();
        assert_eq!(
            fixture.check(crate::steps::STEP_BUDGET),
            Verdict::Pass,
            "{change}"
        );
        let result = fixture.scenario.report();
        assert_ne!(result["key"], cached["key"], "{change}");
        assert_eq!(
            fs::read_to_string(top.join(".git/baselines")).unwrap(),
            "baseline\n",
            "{change}"
        );
        let mutant = &result["mutants"][0];
        assert_eq!(mutant["outcome"], "killed", "{change}");
        assert_eq!(
            mutant["carried"] == true,
            change == "unchanged",
            "{change}: {mutant}"
        );
        assert_eq!(
            mutant["ms"] == 543_210,
            change == "unchanged",
            "{change}: {mutant}"
        );
    }
}

#[test]
fn a_new_key_keeps_the_earlier_result_and_records_the_base() {
    let fixture = DeadlineScenario::new();
    let top = &fixture.scenario.scratch.path;
    let state = &fixture.scenario.state;
    let previous = state.join("mutation/previous.json");
    fs::remove_file(top.join(".git/mutant-wait")).unwrap();
    // Resuming the same key keeps no earlier result.
    assert_eq!(fixture.check(crate::steps::STEP_BUDGET), Verdict::Pass);
    assert!(!previous.exists());
    let mut first = fixture.scenario.report();
    assert_eq!(first["base"], changes::base(state).unwrap());
    let killing = json!({"file":"tests/strong.test.ts","project":"unit"});
    first["mutants"][0]["killingFile"] = killing.clone();
    fs::write(state.join("mutation/result.json"), first.to_string()).unwrap();
    let new_key = |name: &str| {
        fs::write(top.join("tests").join(name), "// freshly added\n").unwrap();
        changes::save_built(state, &changes::snapshot(top, state).unwrap()).unwrap();
        assert_eq!(fixture.check(crate::steps::STEP_BUDGET), Verdict::Pass);
    };
    new_key("added.rs");
    let saved: Value = serde_json::from_slice(&fs::read(&previous).unwrap()).unwrap();
    assert_eq!(saved, first);
    let second = fixture.scenario.report();
    assert_ne!(second["key"], first["key"]);
    assert_eq!(second["base"], first["base"]);
    // A carried kill keeps the file that made it.
    assert_eq!(second["mutants"][0]["carried"], true, "{second}");
    assert_eq!(second["mutants"][0]["killingFile"], killing);
    // Without a saved result, no earlier evidence is kept.
    fs::remove_file(state.join("mutation/result.json")).unwrap();
    new_key("another.rs");
    assert!(!previous.exists());
}

#[test]
fn rust_helper_in_typescript_test_directory_is_mutated_and_part_of_code_hash() {
    let scenario = Scenario::new(false);
    let top = &scenario.scratch.path;
    let helper = "__tests__/helper.rs";
    fs::create_dir(top.join("__tests__")).unwrap();
    fs::write(top.join(helper), "pub fn answer() -> u32 { 42 }\n").unwrap();
    let record_build = || {
        changes::save_built(
            &scenario.state,
            &changes::snapshot(top, &scenario.state).unwrap(),
        )
        .unwrap();
    };
    record_build();
    let mut packs = manifest::builtin().unwrap().to_vec();
    let rust = packs.iter_mut().find(|p| p.id == "rust").unwrap();
    rust.syntax_check = Some("git --version".into());
    let check = || {
        check_with_packs(&scenario.ctx(), &packs, |pack, name| {
            Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec())
        })
    };
    let verdict = check();
    let first = scenario.report();
    assert!(matches!(verdict, Verdict::NotReady { .. }), "{verdict:?}");
    assert!(
        first["mutants"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["file"] == helper),
        "{first}"
    );
    assert!(
        !first["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["file"] == helper),
        "{first}"
    );
    fs::write(top.join(helper), "pub fn answer() -> u32 { 43 }\n").unwrap();
    record_build();
    assert!(matches!(check(), Verdict::NotReady { .. }));
    assert_ne!(
        first["carry"]["codeSha256"],
        scenario.report()["carry"]["codeSha256"]
    );
}

#[test]
fn mutation_result_explains_a_test_gitlink_refusal() {
    let scenario = Scenario::new(false);
    let top = &scenario.scratch.path;
    assert_eq!(scenario.check(false), Verdict::Pass);
    let output = adlc_conformance::test_env::git()
        .args(["rev-parse", "HEAD"])
        .current_dir(top)
        .output()
        .unwrap();
    assert!(output.status.success());
    let head = String::from_utf8(output.stdout).unwrap();
    let link = "tests/example.rs";
    assert!(
        adlc_conformance::test_env::git()
            .args([
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{},{}", head.trim(), link)
            ])
            .current_dir(top)
            .status()
            .unwrap()
            .success()
    );
    fs::create_dir(top.join(link)).unwrap();
    fs::write(top.join("tests/added.rs"), "// synthetic test\n").unwrap();
    changes::save_built(
        &scenario.state,
        &changes::snapshot(top, &scenario.state).unwrap(),
    )
    .unwrap();
    assert_eq!(scenario.check(false), Verdict::Pass);
    let result = scenario.report();
    let reason = result["carry"]["refused"].as_str().unwrap_or_default();
    assert!(
        reason.contains(link) && reason.contains("not a regular file"),
        "{result}"
    );
}

#[test]
fn a_cached_mutation_call_adds_time_without_attempting_mutants() {
    let scenario = Scenario::new(false);
    assert_eq!(scenario.check(false), Verdict::Pass);
    let mut result = scenario.report();
    result["ms"] = json!(100_000);
    fs::write(
        scenario.state.join("mutation/result.json"),
        result.to_string(),
    )
    .unwrap();
    assert_eq!(scenario.check(false), Verdict::Pass);
    let saved = scenario.report();
    let totals = crate::mutation::totals(&scenario.state).unwrap();
    assert_eq!(totals["run"], 0);
    assert!(totals["ms"].as_u64().unwrap() > 100_000, "{totals}");
    assert_eq!(totals["ms"], saved["ms"]);
    result["ms"] = saved["ms"].clone();
    assert_eq!(saved, result);
}

// Use the full minimum per-mutant limit, not the two-second setup window above.
// Only the selected mutant waits; all setup and earlier mutants finish normally.
fn check_progress_through_real_path(reuse: bool) -> (Verdict, Value) {
    let fixture = DeadlineScenario::new();
    let top = &fixture.scenario.scratch.path;
    fs::remove_file(top.join(".git/mutant-wait")).unwrap();
    let mut cached = fixture.scenario.report();
    let waiting = if reuse {
        cached["mutants"][0]["outcome"] = json!("killed");
        2
    } else {
        cached["key"] = json!("different-source");
        1
    };
    let mut mutant: adlc_mutator::Mutant =
        serde_json::from_value(cached["mutants"][waiting].clone()).unwrap();
    let source = fs::read_to_string(top.join("src/lib.rs")).unwrap();
    // Saved results keep line/column, not the generated byte offsets.
    mutant.start = source
        .split_inclusive('\n')
        .take(mutant.line - 1)
        .map(str::len)
        .sum::<usize>()
        + mutant.column
        - 1;
    mutant.end = mutant.start + mutant.original.len();
    fs::write(
        top.join(".git/wait-source"),
        mutant.apply(source.as_bytes()),
    )
    .unwrap();
    fs::write(
        fixture.scenario.state.join("mutation/result.json"),
        cached.to_string(),
    )
    .unwrap();
    let verdict = fixture.check(Duration::from_secs(60));
    let result = fixture.scenario.report();
    assert!(top.join(".git/mutant-started").exists());
    assert_eq!(result["mutants"][0]["outcome"], "killed");
    if reuse {
        assert_eq!(result["key"], cached["key"]);
        assert_eq!(result["mutants"][1]["outcome"], "killed");
    } else {
        assert_ne!(result["key"], cached["key"]);
    }
    assert_eq!(result["mutants"][waiting]["outcome"], "pending");
    (verdict, result)
}

#[test]
fn same_key_check_that_finishes_the_next_mutant_reports_progress() {
    let (verdict, result) = check_progress_through_real_path(true);
    assert_eq!(
        verdict,
        Verdict::Progressed {
            message: format!(
                "Ran 2 of {} mutants; call done to continue.{}",
                result["mutants"].as_array().unwrap().len(),
                crate::mutation::estimate(&result, result["mutants"].as_array().unwrap().len() - 2)
            ),
            next: "Call done to continue the saved mutation run.".into(),
        }
    );
}

#[test]
fn different_key_check_that_finishes_a_mutant_counts() {
    let (verdict, result) = check_progress_through_real_path(false);
    assert_eq!(
        verdict,
        Verdict::NotReady {
            message: format!(
                "Ran 1 of {} mutants; call done to continue.{}",
                result["mutants"].as_array().unwrap().len(),
                crate::mutation::estimate(&result, result["mutants"].as_array().unwrap().len() - 1)
            ),
            next: "Call done to continue the saved mutation run.".into(),
        }
    );
}

// Classify completed batches without racing the setup commands against a deadline.
// The deadline fixtures below exercise real commands and zero-completion calls.
fn progress_result() -> Value {
    json!({
        "key":"synthetic-source",
        "binaryVersion":crate::binary_version(),
        "baselineMs":10,
        "mutants":[
            {"id":"first","outcome":"killed"},
            {"id":"second","outcome":"pending"},
            {"id":"third","outcome":"pending"}
        ]
    })
}

#[test]
fn resumed_call_that_finishes_a_mutant_reports_progress() {
    let cached = progress_result();
    let reuse = crate::mutation::resumes(Some(&cached), "synthetic-source");
    let mut result = cached.clone();
    result["mutants"][1]["outcome"] = json!("killed");
    let mutants = result["mutants"].as_array().unwrap();
    assert_eq!(
        Verdict::from(crate::mutation::pending_result(&result, reuse, 1).unwrap_err()),
        Verdict::Progressed {
            message: format!(
                "Ran 2 of {} mutants; call done to continue. Estimated time left: about 1 min for 1 pending mutants at about 1 s each (the baseline test run, without rebuilds), over about 1 more done calls.",
                mutants.len()
            ),
            next: "Call done to continue the saved mutation run.".into(),
        }
    );
}

#[test]
fn progress_estimates_the_time_left_from_the_mutants_that_finished() {
    let mut mutants = vec![
        json!({"id":"a","outcome":"killed","ms":120000,"command":"cargo test -p a"}),
        json!({"id":"b","outcome":"survived","ms":60000,"command":"cargo test -p a"}),
        // A carried kill took its time under another key, so it does not count.
        json!({"id":"c","outcome":"killed","ms":1,"command":"cargo test -p a","carried":true}),
    ];
    mutants.extend((0..40).map(|i| json!({"id":format!("p{i}"),"outcome":"pending"})));
    let result = json!({"key":"k","binaryVersion":crate::binary_version(),"baselineMs":5000,"mutants":mutants});
    let error = crate::mutation::pending_result(&result, false, 0).unwrap_err();
    assert_eq!(
        error.message,
        "Ran 3 of 43 mutants; call done to continue. Estimated time left: about 60 min for 40 pending mutants at about 90 s each (the mean of 2 finished mutants), over about 3 more done calls."
    );
    // A first call that finished no mutant still gives an estimate, from the baseline.
    let mut first = result.clone();
    for mutant in first["mutants"].as_array_mut().unwrap() {
        mutant["outcome"] = json!("pending");
        mutant["timeoutMs"] = json!(0);
    }
    let error = crate::mutation::pending_result(&first, false, 0).unwrap_err();
    assert!(
        error.message.ends_with(
            " Estimated time left: about 4 min for 43 pending mutants at about 5 s each (the baseline test run, without rebuilds), over about 1 more done calls."
        ),
        "{}",
        error.message
    );
}

#[test]
fn fresh_call_that_leaves_mutants_pending_counts() {
    for stale in [None, Some("key"), Some("binaryVersion")] {
        let cached = stale.map(|field| {
            let mut cached = progress_result();
            cached[field] = json!("stale");
            cached
        });
        let reuse = crate::mutation::resumes(cached.as_ref(), "synthetic-source");
        assert!(!reuse);
        let result = progress_result();
        let mutants = result["mutants"].as_array().unwrap();
        assert_eq!(
            Verdict::from(crate::mutation::pending_result(&result, reuse, 0).unwrap_err()),
            Verdict::NotReady {
                message: format!(
                    "Ran 1 of {} mutants; call done to continue. Estimated time left: about 1 min for 2 pending mutants at about 1 s each (the baseline test run, without rebuilds), over about 1 more done calls.",
                    mutants.len()
                ),
                next: "Call done to continue the saved mutation run.".into(),
            }
        );
    }
}

#[test]
fn call_that_finishes_no_mutant_names_it_and_the_next_action() {
    let fixture = DeadlineScenario::new();
    let (message, next, cut) = fixture.cut();
    let first = &cut["mutants"][0];
    assert!(message.contains(first["id"].as_str().unwrap()), "{message}");
    assert!(
        message.contains("2305545 ms"),
        "name the full limit: {message}"
    );
    let allowed = first["timeoutMs"].as_u64().unwrap();
    assert!(allowed > 0 && allowed <= 2000, "{first}");
    assert!(
        message.contains(&format!("{allowed} ms")),
        "name this call's time, not the stale cached limit: {message}"
    );
    assert!(!message.contains("987654321"), "{message}");
    for text in [
        "call done to continue",
        "cut again",
        "hang",
        "reduce the load",
        "owner",
        "stop",
    ] {
        assert!(next.to_lowercase().contains(text), "{next}");
    }
}

#[test]
fn slow_cached_baseline_does_not_stretch_a_call_past_the_step_budget() {
    let fixture = DeadlineScenario::new();
    let (_, _, cut) = fixture.cut();
    let Verdict::NotReady { message, .. } = fixture.check(Duration::ZERO) else {
        panic!("an expired call must be refused");
    };
    assert!(message.contains("syntaxCheck"), "{message}");
    assert_eq!(fixture.scenario.report(), cut);
    fs::remove_file(fixture.scenario.scratch.path.join(".git/mutant-wait")).unwrap();
    assert_eq!(fixture.check(crate::steps::STEP_BUDGET), Verdict::Pass);
    assert!(
        !fixture
            .scenario
            .scratch
            .path
            .join(".git/baselines")
            .exists()
    );
}

// The baseline writes its marker, then waits far past the two-second budget.
fn waiting_baseline() -> Scenario {
    let command = format!("./.git/helper{}", std::env::consts::EXE_SUFFIX);
    let scenario = Scenario::with_helper(
        true,
        Some(json!({"command":command})),
        Some(
            r#"
fn main() {
    use std::{fs, path::Path, process, thread, time::Duration};
    if !Path::new(".git/green").exists() { process::exit(1); }
    if Path::new(".git/baseline-wait").exists() {
        fs::write(".git/baseline-started", "yes").unwrap();
        thread::sleep(Duration::from_secs(30));
    }
}
"#,
        ),
    );
    fs::write(scenario.scratch.path.join(".git/baseline-wait"), "yes").unwrap();
    scenario
}

fn baseline_cut(scenario: &Scenario) -> Verdict {
    let marker = scenario.scratch.path.join(".git/baseline-started");
    let _budget = CommandBudget::start(Duration::from_secs(2), marker);
    crate::steps::mutation(&scenario.ctx())
}

fn mutation_refusal(verdict: Verdict) -> (String, String) {
    let Verdict::NotReady { message, next } = verdict else {
        panic!("expected mutation refusal")
    };
    (message, next)
}

fn assert_baseline_budget(verdict: Verdict) {
    let (message, next) = mutation_refusal(verdict);
    assert!(
        message.contains("baseline") && message.contains("budget"),
        "{message}"
    );
    assert!(
        !message.contains("fails"),
        "a budget cut is not a failing baseline: {message}"
    );
    assert!(
        next.to_lowercase().contains("call done to continue"),
        "{next}"
    );
}

#[test]
fn running_baseline_budget_cut_is_not_reported_as_test_failure() {
    let s = waiting_baseline();
    assert_baseline_budget(baseline_cut(&s));
    assert!(
        s.scratch.path.join(".git/baseline-started").is_file(),
        "exercise a running baseline, not just an expired deadline"
    );
}

#[test]
fn fresh_baseline_budget_cut_warns_about_hangs_and_names_the_step_budget() {
    let s = waiting_baseline();
    let (message, next) = mutation_refusal(baseline_cut(&s));
    assert!(
        message.contains("baseline") && message.contains("budget"),
        "{message}"
    );
    assert!(
        s.scratch.path.join(".git/baseline-started").is_file(),
        "exercise a running baseline"
    );
    assert!(next.contains("test command may hang"), "{next}");
    assert!(
        next.contains(&format!("{} seconds", crate::steps::STEP_BUDGET.as_secs())),
        "name the full fresh-call budget: {next}"
    );
    assert!(
        next.contains("new test files") && next.contains("restore the implementation from build"),
        "give an allowed repair instead of only repeating done: {next}"
    );
}

// The worker tests start this test binary as the lint worker. The harness runs only
// `lint_worker_entry`, which acts as the worker when the variable is set.
const LINT_WORKER_ENV: &str = "ADLC_TEST_LINT_WORKER";

#[test]
fn lint_worker_entry() {
    if std::env::var_os(LINT_WORKER_ENV).is_some() {
        // The harness has printed the test name without a line end.
        use std::io::Write;
        std::io::stdout().write_all(b"\n").unwrap();
        std::process::exit(crate::mutation::lint_worker::lint_worker_main());
    }
}

fn test_worker() -> std::io::Result<std::process::Command> {
    let mut command = std::process::Command::new(std::env::current_exe()?);
    command
        .args([
            "--exact",
            "mutation_step_tests::lint_worker_entry",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(LINT_WORKER_ENV, "1");
    Ok(command)
}

/// Run a check with the lint in a worker child, optionally held forever at one point.
fn worker_check(scenario: &Scenario, budget: Duration, hold: Option<(&str, &str)>) -> Verdict {
    use crate::mutation::lint_worker;
    lint_worker::set_test_worker(Some(test_worker));
    lint_worker::set_test_hold(hold);
    let verdict = rust_lint_check(scenario, budget);
    lint_worker::set_test_hold(None);
    lint_worker::set_test_worker(None);
    verdict
}

fn assert_worker_gone() {
    let pid =
        crate::mutation::lint_worker::last_worker_pid().expect("the worker signalled its start");
    #[cfg(unix)]
    assert!(
        !std::process::Command::new("/bin/kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success(),
        "worker {pid} still runs"
    );
    #[cfg(not(unix))]
    let _ = pid;
}

#[test]
fn mutation_lint_worker_passes_and_records_clean_files() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "first.rs", "// clean test\n");
    new_test(&scenario, "second.rs", "// another clean test\n");
    assert_eq!(
        worker_check(&scenario, crate::steps::STEP_BUDGET, None),
        Verdict::Pass
    );
    assert_worker_gone();
    let cache: Value =
        serde_json::from_slice(&fs::read(scenario.state.join("mutation/lint-clean.json")).unwrap())
            .unwrap();
    assert_eq!(cache["files"].as_object().unwrap().len(), 2);
    let frozen = freeze::frozen_paths(&scenario.state).unwrap();
    assert!(frozen.contains(&"tests/first.rs".to_string()));
    assert!(frozen.contains(&"tests/second.rs".to_string()));
}

#[test]
fn mutation_lint_worker_reports_findings_without_freezing() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "first.rs", &run_data_reference());
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    let verdict = worker_check(&scenario, crate::steps::STEP_BUDGET, None);
    let Verdict::NotReady { message, .. } = verdict else {
        panic!("a worker finding must refuse: {verdict:?}")
    };
    assert!(message.contains("run-data-reference"), "{message}");
    assert_eq!(
        fs::read(scenario.state.join("frozen.json")).unwrap(),
        frozen
    );
    assert!(!scenario.state.join("mutation/lint-clean.json").exists());
}

/// A worker that never returns from `point` is killed before the step deadline. Nothing is
/// recorded clean or frozen, and the next call lints the file again.
fn stuck_worker_is_killed(point: &str) {
    let scenario = Scenario::new(false);
    new_test(&scenario, "stuck.rs", "// clean test\n");
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    let budget = Duration::from_secs(6);
    let hard_deadline = Instant::now() + budget;
    let verdict = worker_check(&scenario, budget, Some((point, "tests/stuck.rs")));
    assert!(
        Instant::now() < hard_deadline,
        "the reply came after the deadline"
    );
    assert!(matches!(verdict, Verdict::Progressed { .. }), "{verdict:?}");
    assert_worker_gone();
    assert_eq!(
        fs::read(scenario.state.join("frozen.json")).unwrap(),
        frozen
    );
    assert!(!scenario.state.join("mutation/lint-clean.json").exists());
    assert_eq!(
        worker_check(&scenario, crate::steps::STEP_BUDGET, None),
        Verdict::Pass
    );
}

#[test]
fn mutation_lint_worker_stuck_in_preparation_is_killed_at_the_deadline() {
    stuck_worker_is_killed("prepare");
}

#[test]
fn mutation_lint_worker_stuck_in_a_rule_is_killed_at_the_deadline() {
    stuck_worker_is_killed("lint");
}

#[test]
fn mutation_lint_worker_stuck_in_a_read_is_killed_at_the_deadline() {
    stuck_worker_is_killed("read");
}

#[test]
fn mutation_lint_worker_kill_keeps_earlier_clean_records() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "first.rs", "// clean test\n");
    new_test(&scenario, "second.rs", "// another clean test\n");
    let frozen = fs::read(scenario.state.join("frozen.json")).unwrap();
    // After the first clean record, the kill comes when the 60 s handoff reserve starts.
    let budget = Duration::from_secs(80);
    let reserve_start = Instant::now() + budget - Duration::from_secs(60);
    let verdict = worker_check(&scenario, budget, Some(("lint", "tests/second.rs")));
    assert!(
        Instant::now() < reserve_start + Duration::from_secs(2),
        "the reply came after the handoff reserve started"
    );
    assert!(matches!(verdict, Verdict::Progressed { .. }), "{verdict:?}");
    assert_worker_gone();
    let cache: Value =
        serde_json::from_slice(&fs::read(scenario.state.join("mutation/lint-clean.json")).unwrap())
            .unwrap();
    assert!(cache["files"]["tests/first.rs"].is_string());
    assert!(cache["files"]["tests/second.rs"].is_null());
    assert_eq!(
        fs::read(scenario.state.join("frozen.json")).unwrap(),
        frozen
    );
    assert_eq!(
        worker_check(&scenario, crate::steps::STEP_BUDGET, None),
        Verdict::Pass
    );
    let frozen = freeze::frozen_paths(&scenario.state).unwrap();
    assert!(frozen.contains(&"tests/second.rs".to_string()));
}

const SIGNATURE: &str = "pub fn needs_signature(value_cents: u32, trusted: bool) -> bool {\n";

#[test]
fn mutation_with_changed_code_but_no_mutant_reports_not_run() {
    let added = format!("{SIGNATURE}    let _trusted = trusted;\n");
    let scenario =
        Scenario::with_lib_change(true, None, None, None, Some((SIGNATURE, added.as_str())));
    let totals = scenario.check_totals(true).unwrap();
    let reason = totals["notRun"]
        .as_str()
        .unwrap_or_else(|| panic!("{totals} {}", scenario.report()));
    assert!(
        reason.starts_with("No mutants on changed lines:") && reason.contains("src/lib.rs:23"),
        "{reason}"
    );
    assert_eq!(totals["selected"], 0, "{totals}");
    assert_eq!(scenario.report()["noMutants"], reason);
    let summary: Value =
        serde_json::from_slice(&fs::read(scenario.state.join("mutation/summary.json")).unwrap())
            .unwrap();
    assert!(
        summary["message"]
            .as_str()
            .unwrap()
            .starts_with("Mutation not run: no mutants on changed lines."),
        "{summary}"
    );
    // A cached complete result keeps the not-run reason.
    assert_eq!(scenario.check_totals(true).unwrap()["notRun"], reason);
}

#[test]
fn mutation_with_only_a_changed_comment_passes_without_not_run() {
    let added = format!("{SIGNATURE}    // A synthetic note.\n");
    let scenario =
        Scenario::with_lib_change(true, None, None, None, Some((SIGNATURE, added.as_str())));
    let totals = scenario.check_totals(true).unwrap();
    assert!(totals.get("notRun").is_none(), "{totals}");
    assert_eq!(scenario.report()["noMutants"], Value::Null);
}

#[test]
fn mutation_with_a_changed_assignment_statement_runs_its_deletion_mutant() {
    let added = format!(
        "{SIGNATURE}    let mut limit = value_cents;\n    limit = limit.saturating_sub(1);\n"
    );
    let scenario =
        Scenario::with_lib_change(true, None, None, None, Some((SIGNATURE, added.as_str())));
    let verdict = scenario.check(true);
    let ids = scenario.report()["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert!(
        ids.contains(&"src/lib.rs:24:5:remove-statement".to_owned()),
        "{ids:?}"
    );
    // The always-green test command lets every mutant survive, so mutation does not pass silently.
    let text = format!("{verdict:?}");
    assert!(
        text.contains("Surviving mutants") && text.contains("src/lib.rs:24:5:remove-statement"),
        "{text}"
    );
}

#[test]
fn a_result_saved_by_a_build_with_the_same_crate_version_is_not_resumed() {
    let mut cached = progress_result();
    assert!(crate::mutation::resumes(Some(&cached), "synthetic-source"));
    cached["binaryVersion"] = json!(env!("CARGO_PKG_VERSION"));
    assert!(!crate::mutation::resumes(Some(&cached), "synthetic-source"));
    cached["binaryVersion"] = json!(format!("{}+commit.other", env!("CARGO_PKG_VERSION")));
    assert!(!crate::mutation::resumes(Some(&cached), "synthetic-source"));
}

#[test]
fn counts_add_up_when_a_call_reuses_outcomes_of_the_same_build() {
    let result = json!({
        "ms": 5,
        "mutants": [
            {"id":"a","outcome":"killed","carried":true},
            {"id":"b","outcome":"killed"},
            {"id":"c","outcome":"killed"},
            {"id":"d","outcome":"survived"},
        ]
    });
    let totals = crate::mutation::report(&result, 2);
    assert_eq!(totals["selected"], 4);
    assert_eq!(totals["run"], 2);
    assert_eq!(totals["carriedOver"], 1);
    assert_eq!(totals["cached"], 1);
    let sum: u64 = ["run", "carriedOver", "cached"]
        .iter()
        .map(|k| totals[k].as_u64().unwrap())
        .sum();
    assert_eq!(sum, totals["selected"].as_u64().unwrap());
}
