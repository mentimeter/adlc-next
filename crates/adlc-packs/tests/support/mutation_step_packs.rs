use crate::{
    changes, manifest,
    mutation::{check_totals_with_packs, check_with_packs},
    steps::{Ctx, Verdict},
    test_record,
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
#[path = "mutation_tool_error_steps.rs"]
mod tool_error_steps;
#[path = "mutation_used_tests.rs"]
mod used_tests;

const RUN: &str = "T-00000000000000000000000000";
const PLAIN: &str = r#"{"schema":"adlc.pack/1","id":"plain","files":["**/*.unit"],"testFiles":["tests/**"],"test":{"command":null,"results":null},"staticChecks":[],"grammars":[{"files":["**/*.other"],"wasm":"syntax.wasm"}],"rules":"rules.json"}"#;

struct Scenario {
    scratch: Scratch,
    state: PathBuf,
}
/// A run's switched copy is in the system temp folder, outside the scratch folder, so the
/// scenario removes it as a stopped run does.
impl Drop for Scenario {
    fn drop(&mut self) {
        crate::mutation::switched_folder::remove(&self.state);
        let _ = fs::remove_dir_all(crate::kept_folder::root_for(&self.scratch.path));
    }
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
        let mut config = json!({"test":test.unwrap_or_else(|| json!({"command":"git diff --no-index --quiet -- .git/green .git/green"}))});
        if let Some(overrides) = overrides {
            config["staticChecks"] = overrides;
        }
        Self::with_config(mixed, config, helper, lib_change)
    }
    fn with_config(
        mixed: bool,
        config: Value,
        helper: Option<&str>,
        lib_change: Option<(&str, &str)>,
    ) -> Self {
        Self::with_base_files(mixed, config, helper, lib_change, &[])
    }
    /// A scenario whose run base also holds `base_files`, each a path and its text.
    ///
    /// The test binary builds each distinct setup once into a template, and each call copies
    /// it, so a test compiles each Rust helper once and makes no repository twice.
    fn with_base_files(
        mixed: bool,
        config: Value,
        helper: Option<&str>,
        lib_change: Option<(&str, &str)>,
        base_files: &[(&str, &str)],
    ) -> Self {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        mixed.hash(&mut hasher);
        config.to_string().hash(&mut hasher);
        helper.hash(&mut hasher);
        lib_change.hash(&mut hasher);
        base_files.hash(&mut hasher);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let source = root.join("conformance/packs/rust/test-repo");
        let name = format!(
            "pack-step-{:016x}-{:016x}",
            hasher.finish(),
            adlc_conformance::template::digest(&source)
        );
        let template = adlc_conformance::template::prepared(&name, |tree| {
            let scenario = Self::build_scenario(mixed, &config, helper, lib_change, base_files);
            adlc_conformance::template::copy(&scenario.scratch.path, tree);
            scenario
                .scratch
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        });
        Self::from_template(template)
    }

    /// Copies the scenario template into a fresh scratch folder.
    fn from_template(template: adlc_conformance::template::Template) -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
        let scratch = Scratch::new(&root, "pack-step-unmatched").unwrap();
        let top = &scratch.path;
        adlc_conformance::template::copy(&template.path, top);
        adlc_conformance::template::relocate(top, &template.note);
        // The copy has new file times, so git checks each file again once, as after a checkout.
        let refresh = adlc_conformance::test_env::git()
            .args(["update-index", "-q", "--refresh"])
            .current_dir(top)
            .output()
            .unwrap();
        assert!(
            refresh.status.success(),
            "git update-index --refresh: {}",
            String::from_utf8_lossy(&refresh.stderr)
        );
        let state = top.join(".git/run");
        Self { scratch, state }
    }

    /// Builds one scenario in a fresh scratch folder, used to build a template.
    fn build_scenario(
        mixed: bool,
        config: &Value,
        helper: Option<&str>,
        lib_change: Option<(&str, &str)>,
        base_files: &[(&str, &str)],
    ) -> Self {
        let mut config = config.clone();
        // These mutation fixtures pin configured behaviour. A row that tests `"auto"` or
        // `"related"` names its setting in the configuration it passes.
        if let Some(test) = config.get_mut("test").and_then(Value::as_object_mut)
            && !test.contains_key("selection")
        {
            test.insert("selection".into(), json!("configured"));
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let scratch = Scratch::new(&root.join("target/tmp"), "pack-step-unmatched").unwrap();
        let top = &scratch.path;
        fixture::copy_tree(&root.join("conformance/packs/rust/test-repo"), top).unwrap();
        fs::write(top.join(".gitignore"), "/target\n").unwrap();
        for (path, text) in base_files {
            let path = top.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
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
        fs::write(top.join(".adlc/config.json"), config.to_string()).unwrap();
        {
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
        test_record::accept_planner_ticket(&scenario.scratch.path, RUN, &scenario.state).unwrap();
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
            folder: RUN,
            run_dir: &self.state,
            deadline: adlc_base::clock::now() + crate::steps::STEP_BUDGET,
            tests_required: true,
            config_only_no_test: false,
            frozen_at: None,
            frozen_base: None,
            built_tree: None,
            retroactive: None,
            verification: Vec::new(),
            reuse: None,
            later_review: false,
            round_base: None,
        }
    }
    fn check(&self, mixed: bool) -> Verdict {
        self.check_totals(mixed).err().unwrap_or(Verdict::Pass)
    }
    fn check_totals(&self, mixed: bool) -> Result<Value, Verdict> {
        self.check_totals_in(mixed, self.ctx())
    }
    /// [`Self::check_totals`] after a passing `test-first` or `base-proof` at HEAD that left
    /// `record` in the run folder. Without `tests`, only the sealed ticket requires tests.
    fn check_totals_proven(
        &self,
        mixed: bool,
        record: Option<(&str, Value)>,
        tests: bool,
    ) -> Result<Value, Verdict> {
        if let Some((name, value)) = record {
            fs::write(self.state.join(name), value.to_string()).unwrap();
        }
        let head = adlc_conformance::test_env::git()
            .args(["rev-parse", "HEAD"])
            .current_dir(&self.scratch.path)
            .output()
            .unwrap();
        assert!(head.status.success());
        let head = String::from_utf8(head.stdout).unwrap().trim().to_owned();
        let mut ctx = self.ctx();
        ctx.frozen_at = Some(head);
        ctx.tests_required = tests;
        self.check_totals_in(mixed, ctx)
    }
    fn check_totals_in(&self, mixed: bool, ctx: Ctx<'_>) -> Result<Value, Verdict> {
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
        check_totals_with_packs(&ctx, &packs, |pack, name| {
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
    ctx.deadline = adlc_base::clock::now() + budget;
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
        Some(json!({"rust/check":"git --version"})),
    );
    new_test(&scenario, "broken.rs", "fn broken( {\n");
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    let Verdict::NotReady { message, .. } = verdict else {
        panic!("baseline syntax must refuse: {verdict:?}")
    };
    assert!(message.contains("baseline syntaxCheck"), "{message}");
}

#[test]
fn mutation_new_test_lint_error_refuses() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "added.rs", &run_data_reference());
    let (verdict, trace) =
        crate::trace::recording(|| rust_lint_check(&scenario, crate::steps::STEP_BUDGET));
    let Verdict::NotReady { message, .. } = verdict else {
        panic!("lint must refuse: {verdict:?}")
    };
    assert!(message.contains("run-data-reference"), "{message}");
    assert!(trace.causes.contains(&"lint-failed"), "{:?}", trace.causes);
    tool_error_steps::skip_preflight_rows();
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
    new_test(&scenario, "added.rs", &run_data_reference());
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    let Verdict::NotReady { message, .. } = verdict else {
        panic!("common lint must refuse: {verdict:?}")
    };
    assert!(message.contains("run-data-reference"), "{message}");
}

#[test]
fn mutation_new_test_reasoned_lint_ignore_passes() {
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
fn mutation_oversized_new_test_is_refused() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "oversized.rs", &"x".repeat(4 * 1024 * 1024 + 1));
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    let Verdict::NotReady { message, next, .. } = verdict else {
        panic!("oversized test must be refused: {verdict:?}")
    };
    assert!(message.contains("lint-incomplete"), "{message}");
    assert!(next.contains("split or shrink"), "{next}");
    assert!(!scenario.state.join("mutation/lint-clean.json").exists());
}

#[test]
fn mutation_lint_cut_without_progress_after_full_budget_is_counted() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "slow.rs", "// clean test\n");
    crate::lint::set_lint_deadline_after_read(Some(crate::steps::STEP_BUDGET));
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    crate::lint::set_lint_deadline_after_read(None);
    let Verdict::NotReady { message, next, .. } = verdict else {
        panic!("a full-budget lint cut without progress must be counted: {verdict:?}")
    };
    assert!(message.contains("tests/slow.rs"), "{message}");
    assert!(next.contains("split or simplify"), "{next}");
    assert!(!scenario.state.join("mutation/lint-clean.json").exists());
}

#[test]
fn mutation_lint_rejects_growth_before_post_lint_read() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "growing.rs", "// clean test\n");
    crate::mutation::set_grow_test_after_lint(true);
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    crate::mutation::set_grow_test_after_lint(false);
    let Verdict::NotReady { message, next, .. } = verdict else {
        panic!("a test grown after lint must be refused: {verdict:?}")
    };
    assert!(message.contains("lint-incomplete"), "{message}");
    assert!(message.contains("tests/growing.rs"), "{message}");
    assert!(next.contains("split or shrink"), "{next}");
    assert!(!scenario.state.join("mutation/lint-clean.json").exists());
}

#[test]
fn mutation_lint_reserve_cuts_after_first_file_and_resumes() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "first.rs", "// clean first test\n");
    new_test(&scenario, "second.rs", "// clean second test\n");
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
        rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
        Verdict::Pass
    );
}

#[test]
fn mutation_lint_all_cached_does_not_require_handoff_reserve() {
    let scenario = lint_cache_scenario();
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
}

#[test]
fn mutation_test_added_to_a_run_owned_file_passes() {
    let scenario = Scenario::new(false);
    let path = scenario.scratch.path.join("tests/new.rs");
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
    }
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
}

#[test]
fn mutation_changed_line_in_a_run_owned_file_passes() {
    let scenario = Scenario::new(false);
    let path = scenario.scratch.path.join("tests/new.rs");
    let text = fs::read_to_string(&path).unwrap();
    for changed in [
        format!("{}// added test\n", text.replace("marker", "label")),
        "// replaced test\n".to_string(),
    ] {
        fs::write(&path, changed).unwrap();
        assert_eq!(
            rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
            Verdict::Pass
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
fn mutation_new_test_data_file_passes() {
    let scenario = test_data_scenario(&["testdata/*.jsonl"]);
    let top = &scenario.scratch.path;
    fs::create_dir_all(top.join("testdata")).unwrap();
    fs::write(top.join("testdata/cases.jsonl"), "{\"case\":1}\n").unwrap();
    assert_eq!(
        rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
        Verdict::Pass
    );
}

#[test]
fn mutation_refuses_a_data_file_outside_the_base_test_data() {
    for globs in [&[][..], &["fixtures/*.jsonl"][..]] {
        let scenario = test_data_scenario(globs);
        let top = &scenario.scratch.path;
        fs::create_dir_all(top.join("testdata")).unwrap();
        fs::write(top.join("testdata/cases.jsonl"), "{\"case\":1}\n").unwrap();
        let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
        let Verdict::NotReady { message, .. } = verdict else {
            panic!("data outside test.dataFiles is not a test: {verdict:?}")
        };
        assert!(message.contains("Restore the implementation"), "{message}");
    }
}

/// The tree of the working tree, as the `build` statement records it.
fn working_tree(top: &Path) -> String {
    let index = top.join(".git/built-index");
    let git = |args: &[&str]| {
        let output = adlc_conformance::test_env::git()
            .args(args)
            .env("GIT_INDEX_FILE", &index)
            .current_dir(top)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["add", "-A"]);
    git(&["write-tree"])
}

#[test]
fn mutation_accepts_only_added_lines_in_a_test_of_the_run_base() {
    // A test harness of the run base. Its earlier lines break a lint rule that added lines
    // must keep, so lint reads only the added lines.
    let harness = format!("mod alpha;\n{}", run_data_reference());
    fn append(top: &Path, path: &str, text: &str) {
        let mut bytes = fs::read(top.join(path)).unwrap();
        bytes.extend_from_slice(text.as_bytes());
        fs::write(top.join(path), bytes).unwrap();
    }
    let reference = run_data_reference();
    type Edit<'a> = Box<dyn Fn(&Path) + 'a>;
    // How build left `tests/passing.rs`, and whether mutation knows the checked tree.
    #[derive(Clone, Copy)]
    enum Built {
        AsAtBase,
        Edited,
        EditedWithoutTree,
    }
    use Built::*;
    // Each row: what mutation changes, how build left the test, and the refused file or the
    // lint finding, or `None` for a pass.
    let rows: Vec<(&str, Edit, Built, Option<&str>)> = vec![
        (
            "a test appended to a base test",
            Box::new(|top: &Path| {
                append(
                    top,
                    "tests/passing.rs",
                    "\n#[test]\nfn a_heavy_parcel_costs_more() {\n    assert!(shipping_fee(9, false) > 500);\n}\n",
                )
            }),
            AsAtBase,
            None,
        ),
        (
            "a module line in the harness and its new file",
            Box::new(|top: &Path| {
                append(top, "tests/it/main.rs", "mod gamma;\n");
                fs::write(top.join("tests/it/gamma.rs"), "#[test]\nfn gamma() {}\n").unwrap();
            }),
            AsAtBase,
            None,
        ),
        (
            "a module line between the lines of the harness",
            Box::new(|top: &Path| {
                let text = fs::read_to_string(top.join("tests/it/main.rs")).unwrap();
                fs::write(
                    top.join("tests/it/main.rs"),
                    text.replacen("mod alpha;\n", "mod alpha;\nmod gamma;\n", 1),
                )
                .unwrap();
                fs::write(top.join("tests/it/gamma.rs"), "#[test]\nfn gamma() {}\n").unwrap();
            }),
            AsAtBase,
            None,
        ),
        (
            "an added line that breaks lint",
            Box::new(|top: &Path| append(top, "tests/passing.rs", &reference)),
            AsAtBase,
            Some("run-data-reference"),
        ),
        (
            "a changed line of a base test",
            Box::new(|top: &Path| {
                let text = fs::read_to_string(top.join("tests/passing.rs")).unwrap();
                let text = text.replace("500);", "0);");
                fs::write(
                    top.join("tests/passing.rs"),
                    format!("{text}// added test\n"),
                )
                .unwrap();
            }),
            AsAtBase,
            Some("tests/passing.rs"),
        ),
        (
            "a removed line of a base test",
            Box::new(|top: &Path| {
                let text = fs::read_to_string(top.join("tests/passing.rs")).unwrap();
                let text = text.replace("use shipping::shipping_fee;\n", "");
                fs::write(
                    top.join("tests/passing.rs"),
                    format!("{text}// added\n// test\n"),
                )
                .unwrap();
            }),
            AsAtBase,
            Some("tests/passing.rs"),
        ),
        (
            "a line added to the implementation",
            Box::new(|top: &Path| append(top, "src/lib.rs", "// added line\n")),
            AsAtBase,
            Some("src/lib.rs"),
        ),
        (
            "a test target added to the manifest",
            Box::new(|top: &Path| append(top, "Cargo.toml", "\n[[test]]\nname = \"it\"\n")),
            AsAtBase,
            Some("Cargo.toml"),
        ),
        (
            "a test appended to a base test that build changed",
            Box::new(|top: &Path| append(top, "tests/passing.rs", "// added test\n")),
            Edited,
            None,
        ),
        (
            "a changed line that build added to a base test",
            Box::new(|top: &Path| {
                let text = fs::read_to_string(top.join("tests/passing.rs")).unwrap();
                let text = text.replace("// edited at build\n", "// edited\n");
                fs::write(
                    top.join("tests/passing.rs"),
                    format!("{text}// added test\n"),
                )
                .unwrap();
            }),
            Edited,
            Some("tests/passing.rs"),
        ),
        (
            "a test appended to a base test that build changed, without the checked tree",
            Box::new(|top: &Path| append(top, "tests/passing.rs", "// added test\n")),
            EditedWithoutTree,
            Some("tests/passing.rs"),
        ),
    ];
    for (row, edit, built, refused) in rows {
        let scenario = Scenario::with_base_files(
            false,
            json!({
                "test":{"command":"git diff --no-index --quiet -- .git/green .git/green"},
                "staticChecks":{
                    "rust/check":"git --version",
                },
            }),
            None,
            None,
            &[
                ("tests/it/main.rs", &harness),
                ("tests/it/alpha.rs", "#[test]\nfn alpha() {}\n"),
            ],
        );
        let top = &scenario.scratch.path;
        if !matches!(built, AsAtBase) {
            append(top, "tests/passing.rs", "// edited at build\n");
            assert_eq!(crate::steps::build(&scenario.ctx()), Verdict::Pass, "{row}");
        }
        let tree = working_tree(top);
        edit(top);
        let pack = manifest::builtin()
            .unwrap()
            .iter()
            .find(|p| p.id == "rust")
            .unwrap();
        let mut ctx = scenario.ctx();
        ctx.built_tree = (!matches!(built, EditedWithoutTree)).then_some(tree);
        let verdict = check_with_packs(&ctx, std::slice::from_ref(pack), |pack, name| {
            Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec())
        });
        match refused {
            None => assert_eq!(verdict, Verdict::Pass, "{row}"),
            Some(named) => {
                let Verdict::NotReady { message, .. } = &verdict else {
                    panic!("{row}: {verdict:?}")
                };
                assert!(message.contains(named), "{row}: {message}");
            }
        }
    }
}

#[test]
fn mutation_drops_unchanged_ignore_baseline_entries_of_a_built_snapshot() {
    // Each row edits one saved file after `built.json` holds it, or edits none.
    for edited in [
        None,
        Some(".local-tool/settings.json"),
        Some("generated/out/route.js"),
    ] {
        let scenario = Scenario::new(false);
        let top = &scenario.scratch.path;
        let write = |path: &str, text: &str| {
            let path = top.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        write(".git/info/exclude", ".local-tool/\n");
        write(".local-tool/settings.json", "{\"theme\":\"dark\"}\n");
        write("generated/out/.gitignore", "*.js\n.gitignore\n");
        write("generated/out/route.js", "export const x = 1;\n");
        write(".tool-cache/.gitignore", "*\n");
        write(".tool-cache/cached.js", "export const y = 1;\n");
        let baseline = adlc_evidence::ignore_baseline::current(top, &top.join(".git")).unwrap();
        adlc_evidence::ignore_baseline::save(&scenario.state, &baseline).unwrap();
        // A build that ignored the baseline saved every untracked file in built.json.
        let base = changes::base(&scenario.state).unwrap();
        let built = changes::ChangeSnapshot::read(top, &base)
            .unwrap()
            .snapshot()
            .unwrap();
        for path in [
            ".local-tool/settings.json",
            "generated/out/route.js",
            ".tool-cache/cached.js",
        ] {
            assert!(
                built["files"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|file| file["path"] == path),
                "{built}"
            );
        }
        changes::save_built(&scenario.state, &built).unwrap();
        let Some(path) = edited else {
            // A tool-owned folder stays ignored even when its files change after build.
            write(".tool-cache/cached.js", "edited by tool\n");
            assert_eq!(
                rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
                Verdict::Pass
            );
            continue;
        };
        write(path, "edited after start\n");
        let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
        let Verdict::NotReady { message, .. } = verdict else {
            panic!("an edited saved file still counts: {verdict:?}")
        };
        assert!(message.contains("Restore the implementation"), "{message}");
        assert!(message.contains(path), "{message}");
    }
}

#[test]
fn mutation_ignores_foldable_run_files_that_done_took_from_the_working_tree() {
    fn write(scenario: &Scenario, path: &str, text: &str) {
        let path = scenario.scratch.path.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn remove(scenario: &Scenario, path: &str) {
        fs::remove_file(scenario.scratch.path.join(path)).unwrap();
    }
    fn commit(scenario: &Scenario) {
        for args in [
            vec!["add", "--all"],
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
                "Synthetic cover",
            ],
        ] {
            let output = adlc_conformance::test_env::git()
                .args(args)
                .current_dir(&scenario.scratch.path)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        }
    }
    let folder = format!(".adlc/changes/{RUN}");
    let cover = format!("{folder}/premortem-cover.json");
    let notes = format!("{folder}/premortem.json");
    let other_cover = ".adlc/changes/T-other/premortem-cover.json".to_owned();
    let nested_cover = format!("{folder}/nested/premortem-cover.json");
    type Edit<'a> = Box<dyn Fn(&Scenario) + 'a>;
    enum Want {
        Pass,
        Refused {
            cause: Option<&'static str>,
            named: Option<String>,
        },
    }
    let refused =
        |cause: Option<&'static str>, named: Option<String>| Want::Refused { cause, named };
    // Each row writes files before `built.json` holds the tree, edits the tree after, and
    // gives the expected verdict.
    let rows: Vec<(&str, Edit, Edit, bool, Want)> = vec![
        (
            "a root cover record that done took, with mutation on",
            Box::new(|scenario| write(scenario, &cover, "{\"synthetic\":1}\n")),
            Box::new(|scenario| remove(scenario, &cover)),
            false,
            Want::Pass,
        ),
        (
            "a root cover record that done took, with mutation off",
            Box::new(|scenario| write(scenario, &cover, "{\"synthetic\":1}\n")),
            Box::new(|scenario| remove(scenario, &cover)),
            true,
            Want::Pass,
        ),
        (
            "an empty foldable run file that done took",
            Box::new(|scenario| write(scenario, &cover, "")),
            Box::new(|scenario| remove(scenario, &cover)),
            false,
            Want::Pass,
        ),
        (
            "an implementation file changed during mutation",
            Box::new(|_| {}),
            Box::new(|scenario| {
                let path = scenario.scratch.path.join("src/lib.rs");
                let mut source = fs::read_to_string(&path).unwrap();
                source.push_str("// changed during mutation\n");
                fs::write(path, source).unwrap();
            }),
            false,
            refused(Some("code-changed"), Some("src/lib.rs".into())),
        ),
        (
            "ticket.json changed during mutation",
            Box::new(|_| {}),
            Box::new(|scenario| {
                let path = scenario.scratch.path.join(&folder).join("ticket.json");
                let mut text = fs::read_to_string(&path).unwrap();
                text.push('\n');
                fs::write(path, text).unwrap();
            }),
            false,
            refused(None, None),
        ),
        (
            "spec.md changed during mutation",
            Box::new(|_| {}),
            Box::new(|scenario| {
                let path = scenario.scratch.path.join(&folder).join("spec.md");
                let mut text = fs::read_to_string(&path).unwrap();
                text.push_str("\nSynthetic change.\n");
                fs::write(path, text).unwrap();
            }),
            false,
            refused(None, Some("spec.md".into())),
        ),
        (
            "a foldable run file written new during mutation",
            Box::new(|_| {}),
            Box::new(|scenario| write(scenario, &notes, "{\"synthetic\":2}\n")),
            false,
            refused(None, Some(notes.clone())),
        ),
        (
            "a foldable run file changed during mutation",
            Box::new(|scenario| write(scenario, &notes, "{\"synthetic\":1}\n")),
            Box::new(|scenario| write(scenario, &notes, "{\"synthetic\":2}\n")),
            false,
            refused(None, Some(notes.clone())),
        ),
        (
            "a committed foldable run file removed from the working tree",
            Box::new(|scenario| {
                write(scenario, &cover, "{\"synthetic\":1}\n");
                commit(scenario);
            }),
            Box::new(|scenario| remove(scenario, &cover)),
            false,
            refused(None, Some(cover.clone())),
        ),
        (
            "a foldable run file in another run folder removed",
            Box::new(|scenario| write(scenario, &other_cover, "{\"synthetic\":1}\n")),
            Box::new(|scenario| remove(scenario, &other_cover)),
            false,
            refused(None, Some(other_cover.clone())),
        ),
        (
            "a nested foldable file under the run folder removed",
            Box::new(|scenario| write(scenario, &nested_cover, "{\"synthetic\":1}\n")),
            Box::new(|scenario| remove(scenario, &nested_cover)),
            false,
            refused(None, Some(nested_cover.clone())),
        ),
    ];
    for (name, before, after, off, want) in rows {
        let scenario = Scenario::new(false);
        let top = &scenario.scratch.path;
        before(&scenario);
        changes::save_built(
            &scenario.state,
            &changes::snapshot(top, &scenario.state).unwrap(),
        )
        .unwrap();
        after(&scenario);
        let pack = manifest::builtin()
            .unwrap()
            .iter()
            .find(|pack| pack.id == "rust")
            .unwrap();
        let (verdict, trace) = crate::trace::recording(|| {
            if off {
                crate::mutation::check_with_mode(
                    &scenario.ctx(),
                    &crate::mutation::Mode::Off {
                        source: "test".into(),
                    },
                )
                .err()
                .unwrap_or(Verdict::Pass)
            } else {
                let mut ctx = scenario.ctx();
                ctx.deadline = adlc_base::clock::now() + crate::steps::STEP_BUDGET;
                check_with_packs(&ctx, std::slice::from_ref(pack), |pack, name| {
                    Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec())
                })
            }
        });
        match want {
            Want::Pass => assert_eq!(verdict, Verdict::Pass, "{name}: {verdict:?}"),
            Want::Refused { cause, named } => {
                let Verdict::NotReady { message, .. } = &verdict else {
                    panic!("{name}: expected a refusal, got {verdict:?}");
                };
                if let Some(cause) = cause {
                    assert!(
                        trace.causes.contains(&cause),
                        "{name}: {:?}: {message}",
                        trace.causes
                    );
                }
                if let Some(named) = named {
                    assert!(message.contains(&named), "{name}: {message}");
                }
            }
        }
    }
}

#[test]
fn mutation_lints_the_tests_added_to_a_run_owned_file() {
    let scenario = Scenario::new(false);
    let path = scenario.scratch.path.join("tests/new.rs");
    let mut grown = fs::read(&path).unwrap();
    grown.extend_from_slice(run_data_reference().as_bytes());
    fs::write(&path, grown).unwrap();
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    let Verdict::NotReady { message, .. } = verdict else {
        panic!("lint must refuse: {verdict:?}")
    };
    assert!(message.contains("run-data-reference"), "{message}");
}

#[test]
fn mutation_lint_cut_records_clean_files_and_resumes() {
    let scenario = lint_cache_scenario();
    new_test(&scenario, "first.rs", "// clean test\n");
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
        fs::read_to_string(scenario.state.join("mutation/lint-clean.json")).unwrap(),
        cache
    );
    assert_eq!(
        rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
        Verdict::Pass
    );
}

#[test]
fn mutation_lint_rechecks_an_edited_recorded_file() {
    let scenario = lint_cache_scenario();
    new_test(&scenario, "first.rs", "// clean test\n");
    fs::remove_file(scenario.scratch.path.join(".git/green")).unwrap();
    assert!(matches!(
        rust_lint_check(&scenario, crate::steps::STEP_BUDGET),
        Verdict::NotReady { .. }
    ));
    let cache = fs::read_to_string(scenario.state.join("mutation/lint-clean.json")).unwrap();
    assert!(cache.contains("tests/first.rs"));
    new_test(&scenario, "first.rs", &run_data_reference());
    fs::write(scenario.scratch.path.join(".git/green"), "pass").unwrap();
    let verdict = rust_lint_check(&scenario, crate::steps::STEP_BUDGET);
    let Verdict::NotReady { message, .. } = verdict else {
        panic!("edited test must be linted: {verdict:?}")
    };
    assert!(message.contains("run-data-reference"), "{message}");
}

#[test]
fn mutation_lint_invalidates_saved_files_when_asset_key_changes() {
    use sha2::{Digest, Sha256};
    let scenario = lint_cache_scenario();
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

fn lint_cache_scenario() -> Scenario {
    // Leave a clean lint record even when the static check that follows refuses. The
    // check fails when `.git/green` is gone, but prints an allowed test-first error.
    let command = format!("./.git/helper{}", std::env::consts::EXE_SUFFIX);
    Scenario::with_overrides(
        false,
        None,
        Some(
            r#"
fn main() {
    if std::path::Path::new(".git/green").exists() {
        return;
    }
    println!("error[E0425]: synthetic missing green\n  --> tests/new.rs:1:1");
    std::process::exit(1);
}
"#,
        ),
        Some(json!({"rust/check": command})),
    )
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
    let start = adlc_base::clock::now();
    let budget = Duration::from_secs(4);
    let _verdict = rust_lint_check(&scenario, budget);
    assert!(
        adlc_base::clock::since(start) < budget,
        "elapsed: {:?}",
        adlc_base::clock::since(start)
    );
}

#[test]
fn mutation_runs_the_scope_build_passed_and_new_tests_outside_fall_back() {
    let command = "git diff --no-index --quiet -- .git/green .git/green";
    let other = "git diff --no-index --quiet --exit-code -- .git/green .git/green";
    let fallback = "git diff --no-index --quiet -- .git/missing .git/missing";
    let summary = |scenario: &Scenario| -> String {
        let summary: Value = serde_json::from_slice(
            &fs::read(scenario.state.join("mutation/summary.json")).unwrap(),
        )
        .unwrap();
        summary["message"].as_str().unwrap().to_owned()
    };
    // One scope covers the change: its command runs, and nothing falls back.
    let scenario = Scenario::with_test(
        false,
        Some(json!({
            "command":fallback,
            "scopes":[{"paths":["src/**","tests/new.rs"],"command":command}]
        })),
    );
    assert_eq!(scenario.check(false), Verdict::Pass);
    assert_eq!(scenario.report()["testCommand"], command);
    assert_eq!(scenario.report()["testCommandFallback"], Value::Null);
    assert!(!summary(&scenario).contains("test command fallback"));
    // A file outside every scope runs test.command, and the result names the file.
    fs::write(
        scenario.scratch.path.join("tests/other.rs"),
        "// New test outside the scope.\n",
    )
    .unwrap();
    assert_eq!(scenario.check(false), Verdict::Pass);
    assert_eq!(scenario.report()["testCommand"], fallback);
    assert_eq!(
        scenario.report()["testCommandFallback"],
        json!({"reason":"uncovered","files":["tests/other.rs"]})
    );
    assert!(
        summary(&scenario).contains(&format!("test command fallback: every mutant runs test.command (`{fallback}`), the whole suite, because no test.scopes entry covers `tests/other.rs`.")),
        "{}",
        summary(&scenario)
    );
    // A change that needs two scopes has no fallback: each file runs its scope's command.
    let scenario = Scenario::with_test(
        false,
        Some(json!({
            "command":fallback,
            "scopes":[
                {"paths":["src/**"],"command":command},
                {"paths":["tests/**"],"command":other}
            ]
        })),
    );
    assert_eq!(scenario.check(false), Verdict::Pass);
    assert_eq!(scenario.report()["testCommand"], fallback);
    assert_eq!(scenario.report()["testCommandFallback"], Value::Null);
    assert!(!summary(&scenario).contains("test command fallback"));
}

#[test]
fn mutation_runs_the_mutants_of_each_scope_with_its_command() {
    let scope = "git diff --no-index --quiet -- .git/green .git/green";
    let tests = "git diff --no-index --quiet --exit-code -- .git/green .git/green";
    let full = "git --version";
    // The scope baseline passes, or fails at mutation, when `.git/green` is gone.
    for scope_passes in [true, false] {
        let scenario = Scenario::with_test(
            true,
            Some(json!({
                "command":full,
                "scopes":[
                    {"paths":["src/lib.rs"],"command":scope},
                    {"paths":["src/*.unit","tests/**"],"command":tests}
                ]
            })),
        );
        if !scope_passes {
            fs::remove_file(scenario.scratch.path.join(".git/green")).unwrap();
        }
        let (_, trace) = crate::trace::recording(|| scenario.check(true));
        let report = scenario.report();
        let mutants = report["mutants"].as_array().unwrap();
        assert!(!mutants.is_empty(), "{report}");
        assert_eq!(report["testCommand"], full, "{report}");
        let ran = if scope_passes { scope } else { full };
        assert!(
            mutants.iter().all(|m| m["command"] == ran),
            "{scope_passes}: {report}"
        );
        // One baseline for the scope with mutants; none for the scope without them.
        let record = &report["relatedBaselines"][scope];
        assert_eq!(record["scope"], true, "{report}");
        assert_eq!(record["passed"], scope_passes, "{report}");
        assert!(report["relatedBaselines"][tests].is_null(), "{report}");
        let baselines = trace
            .commands
            .iter()
            .filter(|call| call["kind"] == "baseline")
            .count();
        assert_eq!(baselines, 2, "classic and scope: {:?}", trace.commands);
        let fallback = if scope_passes {
            Value::Null
        } else {
            json!({"reason":"scope-baseline","files":["src/lib.rs"]})
        };
        assert_eq!(report["testCommandFallback"], fallback, "{report}");
        // A second call reuses the scope baseline of the key.
        let (_, trace) = crate::trace::recording(|| scenario.check(true));
        assert_eq!(scenario.report()["relatedBaselines"][scope], *record);
        assert!(
            !trace.commands.iter().any(|call| call["kind"] == "baseline"),
            "{:?}",
            trace.commands
        );
    }

    // The root script sets a variable, but each selected package has a plain runner script.
    // The fake pnpm keeps the test independent of a local JavaScript installation.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
        let runner = Scratch::new(&root, "scoped-pnpm").unwrap();
        let pnpm = runner.path.canonicalize().unwrap().join("pnpm");
        fs::write(
            &pnpm,
            r##"#!/bin/sh
[ -f .git/green ] || exit 1
if [ "$1" = --dir ] && [ "$2" = packages/beta ] && [ -f .git/fail-related ]; then exit 1; fi
if [ -f .git/recheck-enabled ] && [ "$1" = --dir ] && [ "$2" = packages/alpha ] && [ "$3" = exec ]; then
    if cmp -s .git/alpha-source packages/alpha/src/value.ts; then kind=baseline; else kind=mutant; fi
    printf '%s %s\n' "$kind" "$*" >> .git/calls
    if [ "$kind" = mutant ]; then
        printf ' RUN  v3.2.4 /synthetic\n\n ❯ tests/a.test.ts (1 test | 1 failed) 0ms\n\n Failed Tests 1\n\n FAIL  tests/a.test.ts > checks the value\nAssertionError: unequal\n\n Test Files  1 failed (1)\n      Tests  1 failed (1)\n'
        exit 1
    fi
    if [ "$5" = related ]; then
        printf ' RUN  v3.2.4 /synthetic\n\n ✓ tests/a.test.ts (1 test) 0ms\n ✓ tests/b.test.ts (1 test) 0ms\n\n Test Files  2 passed (2)\n      Tests  2 passed (2)\n'
    else
        printf ' RUN  v3.2.4 /synthetic\n\n ✓ tests/a.test.ts (1 test) 0ms\n\n Test Files  1 passed (1)\n      Tests  1 passed (1)\n'
    fi
    exit 0
fi
printf 'Tests  1 passed (1)\n'
"##,
        )
        .unwrap();
        fs::set_permissions(&pnpm, fs::Permissions::from_mode(0o755)).unwrap();
        let full = format!("{} test", pnpm.display());
        let alpha = format!("{} --silent --filter alpha test", pnpm.display());
        let beta = format!("{} --silent --filter beta test", pnpm.display());
        let alpha_related = format!(
            "{} --dir packages/alpha exec vitest related src/value.ts --run --bail=1 --isolate",
            pnpm.display()
        );
        let beta_related = format!(
            "{} --dir packages/beta exec vitest related src/value.ts --run --bail=1 --isolate",
            pnpm.display()
        );
        for (row, fail_related, recheck, inert) in [
            ("both related baselines pass", false, false, false),
            ("beta related baseline fails", true, false, false),
            ("a review fix rechecks a scoped kill", false, true, false),
            (
                "an uncovered document keeps package scopes",
                false,
                false,
                true,
            ),
        ] {
            let scenario = Scenario::with_base_files(
                false,
                json!({
                    "test":{
                        "command":full,
                        "scopes":[
                            {"paths":["packages/alpha/**", "src/**", "tests/**"],"command":alpha},
                            {"paths":["packages/beta/**"],"command":beta}
                        ]
                    },
                    "staticChecks":{"typescript/typecheck":"git --version"}
                }),
                None,
                None,
                &[
                    (
                        "package.json",
                        r#"{"name":"root","scripts":{"test":"MODE=all vitest run"}}"#,
                    ),
                    ("pnpm-workspace.yaml", "packages:\n  - 'packages/*'\n"),
                    (
                        "packages/alpha/package.json",
                        r#"{"name":"alpha","scripts":{"test":"vitest run"}}"#,
                    ),
                    (
                        "packages/beta/package.json",
                        r#"{"name":"beta","scripts":{"test":"vitest run"}}"#,
                    ),
                    (
                        "packages/alpha/src/value.ts",
                        "export const value = 1;\nexport const label = 'old';\n",
                    ),
                    ("packages/beta/src/value.ts", "export const value = 1;\n"),
                    ("packages/alpha/tests/a.test.ts", "// Synthetic test.\n"),
                    (
                        "packages/alpha/tests/b.test.ts",
                        "// Another synthetic test.\n",
                    ),
                ],
            );
            let top = &scenario.scratch.path;
            for package in ["alpha", "beta"] {
                fs::write(
                    top.join(format!("packages/{package}/src/value.ts")),
                    if package == "alpha" {
                        "export const value = 2;\nexport const label = 'old';\n"
                    } else {
                        "export const value = 2;\n"
                    },
                )
                .unwrap();
            }
            if inert {
                fs::write(top.join("README.md"), "# Synthetic document\n").unwrap();
            }
            assert_eq!(crate::steps::build(&scenario.ctx()), Verdict::Pass, "{row}");
            if fail_related {
                fs::write(top.join(".git/fail-related"), "fail").unwrap();
            }
            if recheck {
                fs::copy(
                    top.join("packages/alpha/src/value.ts"),
                    top.join(".git/alpha-source"),
                )
                .unwrap();
                fs::write(top.join(".git/recheck-enabled"), "yes").unwrap();
            }
            let mut typescript = manifest::builtin()
                .unwrap()
                .iter()
                .find(|p| p.id == "typescript")
                .unwrap()
                .clone();
            typescript.setup = None;
            typescript.syntax_check = Some("git --version".into());
            let packs = vec![manifest::parse("plain", PLAIN).unwrap(), typescript];
            let check = || {
                check_with_packs(&scenario.ctx(), &packs, |pack, name| {
                    if pack.id == "plain" {
                        Ok(match name {
                            "pack.json" => PLAIN.as_bytes().to_vec(),
                            "rules.json" => br#"{"schema":"adlc.rules/1","rules":[]}"#.to_vec(),
                            "syntax.wasm" => manifest::builtin_file("rust", "rust.wasm")
                                .unwrap()
                                .to_vec(),
                            _ => panic!("unexpected synthetic asset {name}"),
                        })
                    } else {
                        Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec())
                    }
                })
            };
            let verdict = check();
            assert!(
                scenario.state.join("mutation/result.json").exists(),
                "{row}: {verdict:?}"
            );
            let report = scenario.report();
            assert_eq!(report["testCommand"], full, "{row}: {report}");
            assert_eq!(
                report["testCommandFallback"],
                Value::Null,
                "{row}: {report}"
            );
            if fail_related {
                assert_eq!(
                    report["relatedBaselines"][&beta]["scope"], true,
                    "{row}: {report}"
                );
                assert_eq!(
                    report["relatedBaselines"][&beta]["passed"], true,
                    "{row}: {report}"
                );
            }
            for (file, related, expected) in [
                (
                    "packages/alpha/src/value.ts",
                    &alpha_related,
                    &alpha_related,
                ),
                (
                    "packages/beta/src/value.ts",
                    &beta_related,
                    if fail_related { &beta } else { &beta_related },
                ),
            ] {
                let mutants: Vec<_> = report["mutants"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|m| m["file"] == file)
                    .collect();
                assert!(!mutants.is_empty(), "{row}: {report}");
                let outcome = if recheck && file.contains("alpha") {
                    "killed"
                } else {
                    "survived"
                };
                assert!(
                    mutants
                        .iter()
                        .all(|m| m["command"] == *expected && m["outcome"] == outcome),
                    "{row}: {report}"
                );
                if recheck && file.contains("alpha") {
                    assert!(
                        mutants.iter().all(|m| m["tests"] == "related"
                            && m["killingFile"]["file"] == "tests/a.test.ts"),
                        "{row}: {report}"
                    );
                }
                assert_eq!(
                    report["relatedBaselines"][related]["passed"],
                    !(fail_related && file.contains("beta")),
                    "{row}: {report}"
                );
            }
            if recheck {
                assert_eq!(
                    report["relatedBaselines"][&alpha_related]["testFiles"],
                    json!([{"file":"tests/a.test.ts"},{"file":"tests/b.test.ts"}]),
                    "{row}: {report}"
                );
                // The fix changes the source but leaves the mutant's line intact.
                let source = top.join("packages/alpha/src/value.ts");
                let before = fs::read_to_string(&source).unwrap();
                let fixed = before.replace("label = 'old'", "label = 'new'");
                assert_ne!(fixed, before, "{row}");
                fs::write(&source, &fixed).unwrap();
                fs::write(top.join(".git/alpha-source"), &fixed).unwrap();
                changes::save_built(
                    &scenario.state,
                    &changes::snapshot(top, &scenario.state).unwrap(),
                )
                .unwrap();
                fs::remove_file(top.join(".git/calls")).unwrap();
                let verdict = check();
                let after = scenario.report();
                assert_ne!(after["key"], report["key"], "{row}: {verdict:?}");
                let alone = format!(
                    "{} --dir packages/alpha exec vitest run tests/a.test.ts --isolate",
                    pnpm.display()
                );
                let record = &after["recheckBaselines"][&alone];
                assert_eq!(record["passed"], true, "{row}: {after}");
                assert_eq!(record["related"], alpha_related, "{row}: {after}");
                assert_eq!(
                    record["file"],
                    json!({"file":"tests/a.test.ts"}),
                    "{row}: {after}"
                );
                let mutants: Vec<_> = after["mutants"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|m| m["file"] == "packages/alpha/src/value.ts")
                    .collect();
                assert!(!mutants.is_empty(), "{row}: {after}");
                for mutant in &mutants {
                    assert_eq!(mutant["matched"], true, "{row}: {mutant}");
                    assert_eq!(mutant["tests"], "recheck", "{row}: {mutant}");
                    assert_eq!(mutant["command"], alone, "{row}: {mutant}");
                    assert_eq!(mutant["outcome"], "killed", "{row}: {mutant}");
                    assert_eq!(
                        mutant["killingFile"]["file"], "tests/a.test.ts",
                        "{row}: {mutant}"
                    );
                    assert!(
                        crate::mutation::related::verified_kill(&after, mutant),
                        "{row}: {mutant}"
                    );
                }
                let calls = fs::read_to_string(top.join(".git/calls")).unwrap();
                let baseline =
                    "baseline --dir packages/alpha exec vitest run tests/a.test.ts --isolate";
                let mutant =
                    "mutant --dir packages/alpha exec vitest run tests/a.test.ts --isolate";
                assert_eq!(
                    calls.lines().filter(|call| *call == baseline).count(),
                    1,
                    "{row}: {calls}"
                );
                assert_eq!(
                    calls.lines().filter(|call| *call == mutant).count(),
                    mutants.len(),
                    "{row}: {calls}"
                );
                assert_eq!(
                    calls
                        .lines()
                        .filter(|call| call.starts_with("mutant "))
                        .count(),
                    mutants.len(),
                    "{row}: {calls}"
                );
            }
        }
    }
}

#[test]
fn mutation_pauses_before_the_first_mutant_when_the_estimate_is_too_long() {
    for limit in [None, Some(30), Some(0)] {
        let mut config = json!({
            "test":{"command":"git diff --no-index --quiet -- .git/green .git/green"}
        });
        if let Some(limit) = limit {
            config["mutation"]["runawayMinutes"] = json!(limit);
        }
        let scenario = Scenario::with_config(true, config, None, None);
        let (verdict, trace) = crate::trace::recording(|| scenario.check(true));
        let first = scenario.report();
        let mutants = first["mutants"].as_array().unwrap();
        assert!(!mutants.is_empty(), "{first}");
        assert!(first["baselineMs"].is_u64(), "{first}");
        assert_eq!(
            trace.causes.contains(&"mutation-runaway"),
            limit == Some(0),
            "{verdict:?}"
        );
        if limit != Some(0) {
            assert!(mutants.iter().all(|m| m["outcome"] != "pending"), "{first}");
            continue;
        }

        assert!(matches!(verdict, Verdict::NotReady { .. }), "{verdict:?}");
        assert!(mutants.iter().all(|m| m["outcome"] == "pending"), "{first}");
        assert!(!trace.commands.iter().any(|call| call["kind"] == "mutant"));

        let (verdict, trace) = crate::trace::recording(|| scenario.check(true));
        assert!(!trace.causes.contains(&"mutation-runaway"), "{verdict:?}");
        assert!(!trace.commands.iter().any(|call| call["kind"] == "baseline"));
        let resumed = scenario.report();
        assert_eq!(resumed["key"], first["key"]);
        assert_eq!(resumed["baselineMs"], first["baselineMs"]);
        assert!(
            resumed["mutants"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["outcome"] != "pending"),
            "{resumed}"
        );
    }

    // A later runaway with an unresolved survivor refuses instead of becoming not-run,
    // and it never clears a saved explanation list while reporting that problem.
    let scenario = Scenario::with_config(
        true,
        json!({
            "test":{"command":"git diff --no-index --quiet -- .git/green .git/green"},
            "mutation":{"runawayMinutes":0}
        }),
        None,
        None,
    );
    let (first, trace) = crate::trace::recording(|| scenario.check(true));
    assert!(matches!(first, Verdict::NotReady { .. }), "{first:?}");
    assert!(trace.causes.contains(&"mutation-runaway"));
    let mut result = scenario.report();
    assert!(result["mutants"].as_array().unwrap().len() > 1, "{result}");
    result["mutants"][0]["outcome"] = json!("survived");
    result["runawayAllowedMs"] = Value::Null;
    result["ms"] = json!(60_000);
    fs::write(
        scenario.state.join("mutation/result.json"),
        result.to_string(),
    )
    .unwrap();
    let explained = scenario.state.join("mutation/explained.json");
    fs::write(&explained, b"synthetic saved evidence").unwrap();
    let source = changes::snapshot(&scenario.scratch.path, &scenario.state).unwrap();
    let (verdict, trace) = crate::trace::recording(|| scenario.check(true));
    assert!(matches!(verdict, Verdict::NotReady { .. }), "{verdict:?}");
    assert!(trace.causes.contains(&"mutants-survived"), "{trace:?}");
    assert!(!trace.causes.contains(&"mutation-runaway"), "{trace:?}");
    assert_eq!(fs::read(explained).unwrap(), b"synthetic saved evidence");
    assert_eq!(
        changes::snapshot(&scenario.scratch.path, &scenario.state).unwrap(),
        source
    );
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
    // The manual clock stalls after the mutants, below the 60 s reserve.
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let marker = scenario.scratch.path.join(".git/stall-started");
    let _ = fs::remove_file(&marker);
    crate::mutation::set_stall_after_mutants(Some(stall + Duration::from_millis(100)));
    crate::mutation::set_stall_marker(Some(marker.clone()));
    let _advance =
        crate::test_advance::AdvanceAfter::new(&clock, marker, stall + Duration::from_millis(100));
    let mut ctx = scenario.ctx();
    // The stall alone takes the call below the 60 s reserve after the mutants.
    ctx.deadline = adlc_base::clock::now() + Duration::from_secs(60) + stall;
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
    crate::mutation::set_stall_marker(None);
    verdict
}

#[test]
fn mutation_stall_after_mutants_leaves_the_step_pending() {
    let scenario = Scenario::new(true);
    let built = fs::read(scenario.state.join("built.json")).unwrap();
    let state = scenario.state.join("mutation");
    let untouched = || {
        assert_eq!(fs::read(scenario.state.join("built.json")).unwrap(), built);
        assert!(!state.join("summary.json").exists());
        assert!(!state.join("totals.json").exists());
    };
    let stall = Duration::from_secs(2);
    let Verdict::Progressed { message, next } = mixed_check_with_stall(&scenario, stall) else {
        panic!("a call that ran mutants returns progress when the reserve is spent");
    };
    assert!(
        message.contains("left for the checks after them"),
        "{message}"
    );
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
    assert!(
        message.contains("left for the checks after them"),
        "{message}"
    );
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
fn resumed_mutation_reuses_only_a_syntax_baseline_that_passed_under_the_key() {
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
    assert_eq!(report["syntaxPassed"], true, "{report}");
    for mutant in report["mutants"].as_array_mut().unwrap() {
        mutant["outcome"] = json!("pending");
    }
    let result_path = scenario.state.join("mutation/result.json");
    // The syntax checker is unavailable now. Only a pass saved under the same key skips it.
    fs::remove_file(top.join(".git/syntax-ready")).unwrap();
    type Edit = fn(&mut Value);
    let cases: [(&str, Edit, bool); 4] = [
        ("no saved pass", |v| v["syntaxPassed"] = Value::Null, true),
        (
            "a failed record",
            |v| v["syntaxPassed"] = json!("true"),
            true,
        ),
        ("another key", |v| v["key"] = json!("sha256:other"), true),
        ("a pass under the key", |_| {}, false),
    ];
    for (case, edit, runs) in cases {
        let mut saved = report.clone();
        edit(&mut saved);
        fs::write(&result_path, saved.to_string()).unwrap();
        let verdict = check();
        let ran = matches!(&verdict, Verdict::NotReady { message, .. } if message.contains("baseline syntaxCheck"));
        assert_eq!(ran, runs, "{case}: {verdict:?}");
        if runs {
            let Verdict::NotReady { next, .. } = &verdict else {
                unreachable!()
            };
            assert!(next.contains("install"), "{case}: {next}");
            assert_eq!(
                scenario.report(),
                saved,
                "{case}: do not classify any pending mutant"
            );
        }
    }
}

#[test]
fn the_first_mutation_call_uses_the_build_test_run_only_on_the_same_tree() {
    type Change = fn(&Path, &Path);
    // Each row: the case, the change after build, whether mutation uses build's run, and
    // whether a call stopped before it saved its result, so the next call repeats it.
    let cases: [(&str, Change, bool, bool); 7] = [
        ("the same tree", |_, _| {}, true, false),
        (
            "an added test",
            |top, _| fs::write(top.join("tests/more.rs"), "// More tests.\n").unwrap(),
            false,
            false,
        ),
        (
            "another command",
            |_, state| edit_build_baseline(state, |v| v["runs"][0]["command"] = json!("other")),
            false,
            false,
        ),
        (
            "another binary",
            |_, state| edit_build_baseline(state, |v| v["binaryVersion"] = json!("0.0.0")),
            false,
            false,
        ),
        (
            "another schema",
            |_, state| edit_build_baseline(state, |v| v["schema"] = json!("other")),
            false,
            false,
        ),
        (
            "no record",
            |_, state| fs::remove_file(state.join("build-baseline.json")).unwrap(),
            false,
            false,
        ),
        (
            "a call that stopped after its passed baseline",
            |_, state| fs::remove_file(state.join("build-baseline.json")).unwrap(),
            false,
            true,
        ),
    ];
    for (case, change, from_build, stopped) in cases {
        let command = format!("./.git/helper{}", std::env::consts::EXE_SUFFIX);
        // Each run on the unmutated source logs a baseline. A mutant fails as a reported test.
        let scenario = Scenario::with_helper(
            true,
            Some(json!({"command":command})),
            Some(
                r#"
fn main() {
    use std::{fs, io::Write, path::Path, process};
    if !Path::new(".git/green").exists() { process::exit(1); }
    if Path::new(".git/source").exists() && fs::read("src/lib.rs").unwrap() != fs::read(".git/source").unwrap() {
        println!("test result: FAILED. 0 passed; 1 failed;");
        process::exit(1);
    }
    writeln!(fs::OpenOptions::new().create(true).append(true).open(".git/baselines").unwrap(), "baseline").unwrap();
}
"#,
            ),
        );
        let top = &scenario.scratch.path;
        fs::copy(top.join("src/lib.rs"), top.join(".git/source")).unwrap();
        assert!(
            fs::read_to_string(top.join(".git/baselines"))
                .unwrap()
                .contains("baseline"),
            "{case}: build runs the test command"
        );
        fs::remove_file(top.join(".git/baselines")).unwrap();
        change(top, &scenario.state);
        let mut pack = manifest::builtin()
            .unwrap()
            .iter()
            .find(|p| p.id == "rust")
            .unwrap()
            .clone();
        pack.syntax_check = Some("git diff --no-index --quiet -- .git/green .git/green".into());
        if stopped {
            // Without a switch form, the classic baseline runs before the related baselines,
            // and so before the first save of the result.
            for form in &mut pack.mutation.related {
                form.switch = None;
            }
        }
        let check = || {
            check_with_packs(
                &scenario.ctx(),
                std::slice::from_ref(&pack),
                |pack, name| Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec()),
            )
        };
        let mut verdict = check();
        if stopped {
            // The call stopped before it saved its result. The next call on the same tree
            // reuses the baseline that passed.
            assert_eq!(verdict, Verdict::Pass, "{case}");
            fs::remove_file(scenario.state.join("mutation/result.json")).unwrap();
            fs::remove_file(top.join(".git/baselines")).unwrap();
            verdict = check();
        }
        assert_eq!(verdict, Verdict::Pass, "{case}");
        let report = scenario.report();
        assert_eq!(report["baselineFromBuild"], from_build, "{case}: {report}");
        assert_eq!(
            top.join(".git/baselines").exists(),
            !from_build && !stopped,
            "{case}: {report}"
        );
        assert!(report["baselineMs"].is_u64(), "{case}: {report}");
    }
}

/// With a kept related selection (from `test.selection: "related"` or `"auto"`), mutation
/// runs build's selection: it reuses build's run of the same commands on the same tree,
/// records which, and never starts the configured command or a broader one (contract §11.1,
/// "One selection per tree").
#[test]
fn mutation_runs_the_kept_related_selection_and_never_a_broader_command() {
    type Change = fn(&Path, &Path);
    // Each row: the case, the setting, the selected commands, the change after build, whether
    // mutation passes, whether its baseline is build's run, the `selection` that it records,
    // and the reason when it has no selection.
    type Case<'a> = (
        &'a str,
        &'a str,
        &'a [&'a str],
        Change,
        bool,
        bool,
        Option<&'a str>,
        Option<&'a str>,
    );
    let cases: [Case; 8] = [
        (
            "one command on the same tree",
            "related",
            &["one"],
            |_, _| {},
            true,
            true,
            Some("same tree"),
            None,
        ),
        (
            "two commands on the same tree",
            "related",
            &["one", "two"],
            |_, _| {},
            true,
            true,
            Some("same tree"),
            None,
        ),
        (
            "a kept selection without build's run",
            "related",
            &["one"],
            |_, state| fs::remove_file(state.join("build-baseline.json")).unwrap(),
            true,
            false,
            Some("same tree"),
            None,
        ),
        (
            "a failed selected baseline",
            "related",
            &["one", "two"],
            |top, state| {
                fs::remove_file(state.join("build-baseline.json")).unwrap();
                fs::write(top.join(".git/red"), "fail").unwrap();
            },
            false,
            false,
            Some("same tree"),
            None,
        ),
        (
            "a core update after build",
            "related",
            &["one", "two"],
            |_, state| {
                let path = state.join(crate::related_selection::FILE);
                let mut kept: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                kept["binaryVersion"] = json!("0.0.1+older");
                fs::write(&path, kept.to_string()).unwrap();
                // Build's run was of the older core, so the step runs the baseline itself.
                fs::remove_file(state.join("build-baseline.json")).unwrap();
            },
            true,
            false,
            Some("same tree"),
            None,
        ),
        (
            "an added test that the pack cannot narrow a command to",
            "related",
            &["one"],
            |top, _| fs::write(top.join("tests/more.rs"), "// More tests.\n").unwrap(),
            true,
            false,
            None,
            Some(
                "the pack cannot narrow a test command to the test files that changed after the selection",
            ),
        ),
        (
            "auto keeps build's kept selection",
            "auto",
            &["one"],
            |_, _| {},
            true,
            true,
            Some("same tree"),
            None,
        ),
        (
            "auto without a kept selection",
            "auto",
            &["one"],
            |_, state| fs::remove_file(state.join(crate::related_selection::FILE)).unwrap(),
            true,
            false,
            None,
            Some("build ran the configured tests"),
        ),
    ];
    for (case, setting, selected, change, passes, from_build, selection, unavailable) in cases {
        let command = format!("./.git/helper{}", std::env::consts::EXE_SUFFIX);
        // Every run logs its words. A run on the unmutated source logs a baseline. With
        // `.git/red`, each run fails in a named test.
        let scenario = Scenario::with_helper(
            true,
            Some(json!({"command":command})),
            Some(
                r#"
fn main() {
    use std::{fs, io::Write, path::Path, process};
    let words: Vec<String> = std::env::args().skip(1).collect();
    writeln!(fs::OpenOptions::new().create(true).append(true).open(".git/runs").unwrap(), "[{}]", words.join(" ")).unwrap();
    if !Path::new(".git/green").exists() { process::exit(1); }
    if Path::new(".git/red").exists() {
        println!("test broken::case ... FAILED");
        process::exit(1);
    }
    if Path::new(".git/source").exists() && fs::read("src/lib.rs").unwrap() != fs::read(".git/source").unwrap() {
        println!("test result: FAILED. 0 passed; 1 failed;");
        process::exit(1);
    }
    writeln!(fs::OpenOptions::new().create(true).append(true).open(".git/baselines").unwrap(), "baseline").unwrap();
}
"#,
            ),
        );
        let top = &scenario.scratch.path;
        // The run base now selects related tests.
        fs::write(
            top.join(".adlc/config.json"),
            json!({"test":{"command":command,"selection":setting}}).to_string(),
        )
        .unwrap();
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
                "Related selection",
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
        changes::record_base(top, &scenario.state).unwrap();
        let tree = adlc_evidence::subject(top, "HEAD", None).unwrap().git_tree;
        let plan = crate::related_plan::Plan {
            tree,
            commands: selected
                .iter()
                .map(|word| crate::related_plan::PlannedCommand {
                    command: format!("{command} {word}"),
                    reason: format!("Covers the changed rule {word}"),
                    tests: vec![crate::related_plan::PlannedTest {
                        path: "tests/new.rs".into(),
                        name: None,
                    }],
                })
                .collect(),
            uncertainty: None,
        };
        assert_eq!(
            crate::steps::build_selected(&scenario.ctx(), &plan),
            Verdict::Pass,
            "{case}"
        );
        fs::copy(top.join("src/lib.rs"), top.join(".git/source")).unwrap();
        let _ = fs::remove_file(top.join(".git/baselines"));
        fs::write(top.join(".git/runs"), "").unwrap();
        change(top, &scenario.state);
        let mut pack = manifest::builtin()
            .unwrap()
            .iter()
            .find(|p| p.id == "rust")
            .unwrap()
            .clone();
        pack.syntax_check = Some("git diff --no-index --quiet -- .git/green .git/green".into());
        let verdict = check_with_packs(
            &scenario.ctx(),
            std::slice::from_ref(&pack),
            |pack, name| Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec()),
        );
        let runs = fs::read_to_string(top.join(".git/runs")).unwrap();
        if selection.is_some() {
            // No run is the configured command or anything outside the selection.
            for line in runs.lines() {
                assert!(
                    selected.iter().any(|word| line == format!("[{word}]")),
                    "{case}: {line} in {runs}"
                );
            }
        }
        if !passes {
            let Verdict::NotReady { message, .. } = &verdict else {
                panic!("{case}: {verdict:?}");
            };
            assert!(message.contains("`broken::case`"), "{case}: {message}");
            assert!(message.contains("failed-tests.json"), "{case}: {message}");
            let record: Value = serde_json::from_slice(
                &fs::read(scenario.state.join("failed-tests.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(record["step"], "mutation", "{case}");
            assert_eq!(
                record["commands"][0]["tests"],
                json!(["broken::case"]),
                "{case}"
            );
            // The chain stopped at its first command.
            assert_eq!(runs.lines().count(), 1, "{case}: {runs}");
            continue;
        }
        assert_eq!(verdict, Verdict::Pass, "{case}");
        let report = scenario.report();
        assert_eq!(report["baselineFromBuild"], from_build, "{case}: {report}");
        assert_eq!(
            report["selection"]["selection"].as_str(),
            selection,
            "{case}: {report}"
        );
        match selection {
            Some(_) => {
                let commands = report["selection"]["commands"].as_array().unwrap();
                assert_eq!(commands.len(), selected.len(), "{case}: {report}");
                assert_eq!(
                    commands[0]["reason"],
                    format!("Covers the changed rule {}", selected[0]),
                    "{case}"
                );
                assert!(report["selectionUnavailable"].is_null(), "{case}: {report}");
                // A core update keeps the selection and names both binaries.
                assert_eq!(
                    report["selection"]["binaryChanged"]["kept"].as_str(),
                    (case == "a core update after build").then_some("0.0.1+older"),
                    "{case}: {report}"
                );
                // The commands are no Cargo commands, so no mutant has a switch form, and the
                // result says why.
                assert_eq!(
                    report["switched"]["status"], "unavailable",
                    "{case}: {report}"
                );
                let note_part = if cfg!(windows) {
                    "ADLC cannot read the package name of the file"
                } else {
                    "does not start with the runner of the pack"
                };
                assert!(
                    report["switched"]["note"].as_str().is_some_and(|note| note
                        .starts_with("no mutated file has a switch form: ")
                        && note.contains(note_part)),
                    "{case}: {report}"
                );
                let mutants = report["mutants"].as_array().unwrap();
                let classic = mutants
                    .iter()
                    .filter(|m| m["classicReason"] == "kept-selection-no-full-command")
                    .count();
                assert!(classic > 0, "{case}: {report}");
                assert_eq!(
                    report["classicReasons"],
                    json!({"kept-selection-no-full-command": classic}),
                    "{case}: {report}"
                );
                let summary: Value = serde_json::from_slice(
                    &fs::read(scenario.state.join("mutation/summary.json")).unwrap(),
                )
                .unwrap();
                let message = summary["message"].as_str().unwrap();
                assert!(
                    message.contains(&format!(
                        "Classic path: {classic} mutants (kept-selection-no-full-command: {classic})."
                    )),
                    "{case}: {message}"
                );
                let record = crate::steps::take_step_tests(&scenario.state, "mutation").unwrap();
                assert_eq!(
                    record["baseline"],
                    if from_build { "build" } else { "ran" },
                    "{case}"
                );
                assert_eq!(record["broadTests"], "ci", "{case}");
            }
            None => assert_eq!(
                report["selectionUnavailable"].as_str(),
                unavailable,
                "{case}: {report}"
            ),
        }
    }
}

#[test]
fn the_static_checks_cover_the_baseline_syntax_check_only_on_the_same_tree() {
    type Change = fn(&Path, &Path);
    let cases: [(&str, Change, bool); 7] = [
        ("the same tree", |_, _| {}, true),
        (
            "an added test",
            |top, _| fs::write(top.join("tests/more.rs"), "// More tests.\n").unwrap(),
            false,
        ),
        (
            "another syntaxCheck",
            |_, state| edit_record(state, "/packs/rust/syntaxCheck"),
            false,
        ),
        (
            "another covering command",
            |_, state| edit_record(state, "/packs/rust/coveredBy"),
            false,
        ),
        (
            "an empty covering command",
            |_, state| {
                edit_record_value(state, "/packs/rust/coveredBy", json!(""));
            },
            false,
        ),
        (
            "another binary",
            |_, state| edit_record(state, "/binaryVersion"),
            false,
        ),
        (
            "no record",
            |_, state| fs::remove_file(state.join("syntax-covered.json")).unwrap(),
            false,
        ),
    ];
    let rust = manifest::builtin()
        .unwrap()
        .iter()
        .find(|p| p.id == "rust")
        .unwrap()
        .clone();
    for (case, change, covered) in cases {
        let scenario = Scenario::new(true);
        assert_eq!(
            crate::steps::static_checks(&scenario.ctx()),
            Verdict::Pass,
            "{case}"
        );
        change(&scenario.scratch.path, &scenario.state);
        let _ = check_with_packs(
            &scenario.ctx(),
            std::slice::from_ref(&rust),
            |pack, name| Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec()),
        );
        let report = scenario.report();
        assert_eq!(
            report["syntaxFromStaticChecks"], covered,
            "{case}: {report}"
        );
        assert_eq!(report["syntaxPassed"], true, "{case}: {report}");
    }
    // A repository check that covers the pack's covering check records its own command as the
    // covering command of the pack's syntaxCheck.
    let scenario = Scenario::with_config(
        true,
        json!({
            "test": {"command": "git diff --no-index --quiet -- .git/green .git/green"},
            "repositoryChecks": [{
                "name": "lint",
                "command": "git --version",
                "covers": ["rust/check"]
            }]
        }),
        None,
        None,
    );
    assert_eq!(crate::steps::static_checks(&scenario.ctx()), Verdict::Pass);
    let record: Value =
        serde_json::from_slice(&fs::read(scenario.state.join("syntax-covered.json")).unwrap())
            .unwrap();
    assert_eq!(
        record["packs"]["rust"]["coveredBy"], "git --version",
        "{record}"
    );
    let _ = check_with_packs(
        &scenario.ctx(),
        std::slice::from_ref(&rust),
        |pack, name| Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec()),
    );
    let report = scenario.report();
    assert_eq!(
        report["syntaxFromStaticChecks"], true,
        "a repository coverer covers the baseline syntax check: {report}"
    );
    assert_eq!(report["syntaxPassed"], true, "{report}");
    // A record whose coverer is no longer in the run's config does not cover.
    let scenario = Scenario::with_config(
        true,
        json!({
            "test": {"command": "git diff --no-index --quiet -- .git/green .git/green"},
            "repositoryChecks": [{
                "name": "lint",
                "command": "git --version",
                "covers": ["rust/check"]
            }]
        }),
        None,
        None,
    );
    assert_eq!(crate::steps::static_checks(&scenario.ctx()), Verdict::Pass);
    record_new_config_commit(
        &scenario.scratch.path,
        &scenario.state,
        json!({"test": {"command": "git diff --no-index --quiet -- .git/green .git/green"}}),
    );
    let _ = check_with_packs(
        &scenario.ctx(),
        std::slice::from_ref(&rust),
        |pack, name| Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec()),
    );
    let report = scenario.report();
    assert_eq!(
        report["syntaxFromStaticChecks"], false,
        "a coverer no longer in the run's config does not cover: {report}"
    );
    assert_eq!(report["syntaxPassed"], true, "{report}");
    // A replaced pack covering command does not cover.
    let scenario = Scenario::new(true);
    assert_eq!(crate::steps::static_checks(&scenario.ctx()), Verdict::Pass);
    record_new_config_commit(
        &scenario.scratch.path,
        &scenario.state,
        json!({
            "test": {"command": "git diff --no-index --quiet -- .git/green .git/green"},
            "staticChecks": {"rust/check": "git --version"}
        }),
    );
    let _ = check_with_packs(
        &scenario.ctx(),
        std::slice::from_ref(&rust),
        |pack, name| Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec()),
    );
    let report = scenario.report();
    assert_eq!(
        report["syntaxFromStaticChecks"], false,
        "a replaced pack covering command does not cover: {report}"
    );
    assert_eq!(report["syntaxPassed"], true, "{report}");
}

/// Records a new config commit without changing the working tree's config file.
fn record_new_config_commit(top: &Path, state: &Path, config: Value) {
    let old_config = fs::read(top.join(".adlc/config.json")).unwrap();
    fs::write(top.join(".adlc/config.json"), config.to_string()).unwrap();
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
            "New config",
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
    let head = adlc_conformance::test_env::git()
        .args(["rev-parse", "HEAD"])
        .current_dir(top)
        .output()
        .unwrap();
    assert!(head.status.success());
    let head = String::from_utf8(head.stdout).unwrap().trim().to_owned();
    fs::write(top.join(".adlc/config.json"), old_config).unwrap();
    changes::record_config_base(top, state, &head).unwrap();
}

fn edit_record(state: &Path, pointer: &str) {
    edit_record_value(state, pointer, json!("other"));
}

fn edit_record_value(state: &Path, pointer: &str, value: Value) {
    let path = state.join("syntax-covered.json");
    let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    *record.pointer_mut(pointer).unwrap() = value;
    fs::write(path, record.to_string()).unwrap();
}

fn edit_build_baseline(state: &Path, edit: impl FnOnce(&mut Value)) {
    let path = state.join("build-baseline.json");
    let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    edit(&mut record);
    fs::write(path, record.to_string()).unwrap();
}

// The call's budget starts when its first test command is about to start, and that
// command's time limit counts from when it writes `marker`. Setup and process start on
// a loaded machine then cannot spend the budget before the command runs.
struct CommandBudget {
    _clock: adlc_base::clock::ManualGuard,
    _advance: crate::test_advance::AdvanceAfter,
}
impl CommandBudget {
    fn start(budget: Duration, marker: PathBuf) -> Self {
        let clock = adlc_base::clock::Manual::new();
        let guard = clock.install();
        crate::mutation::set_budget_from_first_test_command(Some(budget));
        crate::command::set_timeout_from_start_marker(Some(marker.clone()));
        let advance = crate::test_advance::AdvanceAfter::new(&clock, marker, budget);
        Self {
            _clock: guard,
            _advance: advance,
        }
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
        while !Path::new(".git/mutant-release").exists() {
            thread::sleep(Duration::from_millis(10));
        }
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
        // This fixture tests the step's own classic baseline, so build keeps no test run for it
        // (contract, "Mutation: the build's test run as the classic baseline").
        fs::remove_file(scenario.state.join("build-baseline.json")).unwrap();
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
        ctx.deadline = adlc_base::clock::now() + budget;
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
        let _ = fs::write(top.join(".git/mutant-release"), "go");
        assert!(adlc_base::clock::since(budget.started()) < Duration::from_secs(4));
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
        "edit, kill by another file",
        "edit, kill by the edited file",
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
            // A Rust test file has no test-name globs, so it can be a helper that the tests of
            // other files use. After its edit, no kill carries over, whatever its killing file.
            "edit, kill by another file" | "edit, kill by the edited file" => {
                fs::write(earlier_path, format!("{earlier}\n// a comment\n")).unwrap();
                let killer = if change.ends_with("another file") {
                    "tests/added.rs"
                } else {
                    "tests/passing.rs"
                };
                cached["mutants"][0]["killingFile"] = json!({"file": killer});
            }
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
        let carried = change == "unchanged";
        assert_eq!(mutant["carried"] == true, carried, "{change}: {mutant}");
        assert_eq!(mutant["ms"] == 543_210, carried, "{change}: {mutant}");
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
    let killing = json!({"file":"tests/passing.rs","project":"unit"});
    first["mutants"][0]["killingFile"] = killing.clone();
    let identity = json!(crate::mutation::carry::identity(top, "tests/passing.rs").unwrap());
    first["mutants"][0]["killingFileIdentity"] = identity.clone();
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
    assert_eq!(second["mutants"][0]["killingFileIdentity"], identity);
    // Without a saved result, no earlier evidence is kept.
    fs::remove_file(state.join("mutation/result.json")).unwrap();
    new_key("another.rs");
    assert!(!previous.exists());
}

// The call's deadline is the minimum per-mutant limit, so the parked mutant can never
// finish. Only the selected mutant waits; all setup and earlier mutants finish normally.
// A command budget, as in `cut`, ends the parked mutant soon after it starts, so the call
// does not wait out its whole deadline. The budget starts at the call's first test command,
// so the earlier mutants share it. Four seconds leaves them room on a loaded runner.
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
    let budget = CommandBudget::start(Duration::from_secs(4), top.join(".git/mutant-started"));
    let verdict = fixture.check(Duration::from_secs(60));
    assert!(
        adlc_base::clock::since(budget.started()) < Duration::from_secs(8),
        "the command budget, not the call's deadline, must end the parked mutant"
    );
    drop(budget);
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
                crate::mutation::estimate(
                    &result,
                    result["mutants"].as_array().unwrap().len() - 2,
                    crate::steps::STEP_BUDGET
                )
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
                crate::mutation::estimate(
                    &result,
                    result["mutants"].as_array().unwrap().len() - 1,
                    crate::steps::STEP_BUDGET
                )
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
        Verdict::from(
            crate::mutation::pending_result(&result, reuse, 1, crate::steps::STEP_BUDGET)
                .unwrap_err()
        ),
        Verdict::Progressed {
            message: format!(
                "Ran 2 of {} mutants; call done to continue. Estimated time left: about 1 min for 1 pending mutants at about 1 s each (upper bound from the baseline test run, without rebuilds), over about 1 more done calls.",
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
    let error =
        crate::mutation::pending_result(&result, false, 0, crate::steps::STEP_BUDGET).unwrap_err();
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
    let error =
        crate::mutation::pending_result(&first, false, 0, crate::steps::STEP_BUDGET).unwrap_err();
    assert!(
        error.message.ends_with(
            " Estimated time left: about 4 min for 43 pending mutants at about 5 s each (upper bound from the baseline test run, without rebuilds), over about 1 more done calls."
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
            Verdict::from(
                crate::mutation::pending_result(&result, reuse, 0, crate::steps::STEP_BUDGET)
                    .unwrap_err()
            ),
            Verdict::NotReady {
                message: format!(
                    "Ran 1 of {} mutants; call done to continue. Estimated time left: about 1 min for 2 pending mutants at about 1 s each (upper bound from the baseline test run, without rebuilds), over about 1 more done calls.",
                    mutants.len()
                ),
                next: "Call done to continue the saved mutation run.".into(),
            }
        );
    }
}

#[test]
fn slow_cached_baseline_does_not_stretch_a_call_past_the_step_budget() {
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
        while !Path::new(".git/baseline-release").exists() {
            thread::sleep(Duration::from_millis(10));
        }
    }
}
"#,
        ),
    );
    fs::write(scenario.scratch.path.join(".git/baseline-wait"), "yes").unwrap();
    // This fixture tests the step's own classic baseline, so build keeps no test run for it
    // (contract, "Mutation: the build's test run as the classic baseline").
    fs::remove_file(scenario.state.join("build-baseline.json")).unwrap();
    scenario
}

fn baseline_cut(scenario: &Scenario) -> Verdict {
    let marker = scenario.scratch.path.join(".git/baseline-started");
    let _budget = CommandBudget::start(Duration::from_secs(2), marker);
    let verdict = crate::steps::mutation(&scenario.ctx());
    let _ = fs::write(scenario.scratch.path.join(".git/baseline-release"), "go");
    verdict
}

fn mutation_refusal(verdict: Verdict) -> (String, String) {
    let Verdict::NotReady { message, next } = verdict else {
        panic!("expected mutation refusal")
    };
    (message, next)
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
}

#[test]
fn mutation_lint_worker_reports_findings() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "first.rs", &run_data_reference());
    let verdict = worker_check(&scenario, crate::steps::STEP_BUDGET, None);
    let Verdict::NotReady { message, .. } = verdict else {
        panic!("a worker finding must refuse: {verdict:?}")
    };
    assert!(message.contains("run-data-reference"), "{message}");
    assert!(!scenario.state.join("mutation/lint-clean.json").exists());
}

/// A worker that never returns from `point` is killed before the step deadline. Nothing is
/// recorded clean or frozen, and the next call lints the file again.
fn stuck_worker_is_killed(point: &str) {
    let scenario = Scenario::new(false);
    new_test(&scenario, "stuck.rs", "// clean test\n");
    let budget = Duration::from_secs(6);
    // The budget reads the manual clock, and the kill deadline starts at the deadline
    // less the two-second handoff margin.
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let hard_deadline = adlc_base::clock::now() + budget;
    let _advance = crate::test_advance::AdvanceAfter::new(
        &clock,
        scenario.scratch.path.join(".git/lint-worker-held"),
        budget - Duration::from_secs(2),
    );
    let verdict = worker_check(&scenario, budget, Some((point, "tests/stuck.rs")));
    assert!(
        adlc_base::clock::now() < hard_deadline,
        "the reply came after the deadline"
    );
    assert!(matches!(verdict, Verdict::Progressed { .. }), "{verdict:?}");
    assert_worker_gone();
    assert!(!scenario.state.join("mutation/lint-clean.json").exists());
    assert_eq!(
        worker_check(&scenario, crate::steps::STEP_BUDGET, None),
        Verdict::Pass
    );
}

#[test]
fn mutation_lint_worker_stuck_in_preparation_a_rule_or_a_read_is_killed_at_the_deadline() {
    for point in ["prepare", "lint", "read"] {
        stuck_worker_is_killed(point);
    }
}

#[test]
fn mutation_lint_worker_kill_keeps_earlier_clean_records() {
    let scenario = Scenario::new(false);
    new_test(&scenario, "first.rs", "// clean test\n");
    new_test(&scenario, "second.rs", "// another clean test\n");
    // After the first clean record, the kill comes when the 60 s handoff reserve starts.
    let budget = Duration::from_secs(80);
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let reserve_start = adlc_base::clock::now() + budget - Duration::from_secs(60);
    let _advance = crate::test_advance::AdvanceAfter::new(
        &clock,
        scenario.scratch.path.join(".git/lint-worker-held"),
        budget - Duration::from_secs(60),
    );
    let verdict = worker_check(&scenario, budget, Some(("lint", "tests/second.rs")));
    assert!(
        adlc_base::clock::now() < reserve_start + Duration::from_secs(2),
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
        worker_check(&scenario, crate::steps::STEP_BUDGET, None),
        Verdict::Pass
    );
}

const SIGNATURE: &str = "pub fn needs_signature(value_cents: u32, trusted: bool) -> bool {\n";

#[test]
fn mutation_with_no_mutants_runs_no_test_command() {
    let added = format!("{SIGNATURE}    let _trusted = trusted;\n");
    for lib_change in [None, Some((SIGNATURE, added.as_str()))] {
        let mixed = lib_change.is_some();
        let scenario = Scenario::with_lib_change(mixed, None, None, None, lib_change);
        // Test-first and build used the command. Remove its input so mutation
        // would refuse if it still ran the command.
        fs::remove_file(scenario.scratch.path.join(".git/green")).unwrap();
        assert_eq!(scenario.check(mixed), Verdict::Pass, "Rust pack: {mixed}");
        let report = scenario.report();
        assert_eq!(report.get("baselineMs"), Some(&Value::Null), "{report}");
        assert_eq!(report["mutants"], json!([]), "{report}");
        assert_eq!(report["unmatched"], json!(["src/value.unit"]), "{report}");
        assert!(
            report["skipped"].as_array().unwrap().contains(&json!({
                "file":"tests/new.rs","reason":"test file"
            })),
            "{report}"
        );
        if mixed {
            assert!(report["noMutants"].is_string(), "{report}");
            assert_eq!(
                report["noMutantLines"]["src/lib.rs"],
                json!([23]),
                "{report}"
            );
        } else {
            assert_eq!(report["noMutants"], Value::Null, "{report}");
        }
    }
    // A built-in mutator that cannot load runs no mutant and no test command either.
    tool_error_steps::rows();
}

#[test]
fn mutation_skips_test_support_files() {
    let config = json!({
        "test": {"command": "git diff --no-index --quiet -- .git/green .git/green"},
    });
    let scenario = Scenario::with_config(false, config, None, None);
    let top = &scenario.scratch.path;
    // Each row: a changed path and the reason that mutation gives for not mutating it.
    let rows = [
        ("src/Button.stories.tsx", None),
        ("src/__mocks__/api.ts", Some("test support")),
        ("src/setupTests.ts", Some("test support")),
        (".storybook/main.ts", None),
    ];
    for (path, _) in rows {
        let file = top.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "export const value = 1 + 2;\n").unwrap();
    }
    assert_eq!(crate::steps::build(&scenario.ctx()), Verdict::Pass);
    scenario.check_totals(false).unwrap();
    let report = scenario.report();
    let skipped = report["skipped"].as_array().unwrap();
    for (path, reason) in rows {
        let found = skipped.iter().find(|entry| entry["file"] == path);
        assert_eq!(
            found.map(|entry| entry["reason"].as_str().unwrap()),
            reason,
            "{path}: {report}"
        );
    }

    // A changed file that `test.ciOnlyPaths` matches gets no mutants. Covered code in the same
    // change keeps its mutants (contract §11.1, "CI-only paths").
    let scenario = Scenario::with_lib_change(
        true,
        Some(json!({
            "command":"git diff --no-index --quiet -- .git/green .git/green",
            "broadTests":"ci",
            "ciChecks":["tests"],
            "ciOnlyPaths":[".skills/**"]
        })),
        None,
        None,
        None,
    );
    let top = &scenario.scratch.path;
    for path in [".skills/scripts/tool.rs", "scripts/tool.rs"] {
        let file = top.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "pub fn value() -> u32 {\n    1 + 2\n}\n").unwrap();
    }
    assert_eq!(crate::steps::build(&scenario.ctx()), Verdict::Pass);
    let verdict = scenario.check_totals(true).unwrap_err();
    assert!(matches!(verdict, Verdict::NotReady { .. }), "{verdict:?}");
    let report = scenario.report();
    // Each row: a changed path, its skip reason, or `None`, and whether it has mutants.
    for (path, skipped, mutated) in [
        (".skills/scripts/tool.rs", Some("ci only"), false),
        ("scripts/tool.rs", None, true),
        ("src/lib.rs", None, true),
    ] {
        let found = report["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["file"] == path);
        assert_eq!(
            found.map(|entry| entry["reason"].as_str().unwrap()),
            skipped,
            "{path}: {report}"
        );
        let mutants = report["mutants"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|mutant| mutant["file"] == path)
            .count();
        assert_eq!(mutants > 0, mutated, "{path}: {report}");
    }
    assert_eq!(
        report["ciOnly"],
        json!([".skills/scripts/tool.rs"]),
        "{report}"
    );
    let totals = crate::mutation::totals(&scenario.state).unwrap();
    assert_eq!(totals["skipped"]["ci only"], 1, "{totals}");
    assert_eq!(
        totals["ciOnly"],
        json!([".skills/scripts/tool.rs"]),
        "{totals}"
    );
}

#[test]
fn mutation_with_changed_code_but_no_mutant_passes() {
    let added = format!("{SIGNATURE}    let _trusted = trusted;\n");
    let scenario =
        Scenario::with_lib_change(true, None, None, None, Some((SIGNATURE, added.as_str())));
    for _ in 0..2 {
        let totals = scenario.check_totals(true).unwrap();
        assert!(totals.get("notRun").is_none(), "{totals}");
        assert_eq!(totals["selected"], 0, "{totals}");
        assert!(totals["nothingToMutate"].is_string(), "{totals}");
        let saved_totals = crate::mutation::totals(&scenario.state).unwrap();
        assert_eq!(saved_totals["nothingToMutate"], totals["nothingToMutate"]);
        let report = scenario.report();
        assert!(report["noMutants"].is_string(), "{report}");
        assert_eq!(
            report["noMutantLines"]["src/lib.rs"],
            json!([23]),
            "{report}"
        );
        let summary: Value = serde_json::from_slice(
            &fs::read(scenario.state.join("mutation/summary.json")).unwrap(),
        )
        .unwrap();
        assert!(
            summary["message"]
                .as_str()
                .unwrap()
                .starts_with("Mutation passed: nothing to mutate on changed lines."),
            "{summary}"
        );
    }
}

/// The result passes for every kind of test proof, including no failing-test proof.
#[test]
fn mutation_without_mutants_passes_with_or_without_failing_test_proof() {
    let added = format!("{SIGNATURE}    let _trusted = trusted;\n");
    let proof = |kind: &str| {
        Some((
            "base-proof.json",
            json!({"schema":"adlc.base-proof/1","kind":kind}),
        ))
    };
    let no_test = Some((
        "no-test-proof.json",
        json!({"schema":"adlc.no-test-proof/1"}),
    ));
    for (kind, record, tests) in [
        ("test-report", proof("test-report"), true),
        ("no-test-report", proof("no-test-report"), true),
        (
            "new-failure-on-red-base",
            proof("new-failure-on-red-base"),
            true,
        ),
        ("config-only-no-test", proof("config-only-no-test"), true),
        ("no-tests-required", proof("no-tests-required"), true),
        ("test-first at HEAD", None, true),
        ("test-first at HEAD, tests from the ticket", None, false),
        ("test-first without a failing test", no_test, true),
    ] {
        let scenario =
            Scenario::with_lib_change(true, None, None, None, Some((SIGNATURE, added.as_str())));
        let totals = scenario.check_totals_proven(true, record, tests).unwrap();
        assert!(totals.get("notRun").is_none(), "{kind}: {totals}");
        assert_eq!(
            totals["nothingToMutate"],
            "Mutation testing had nothing to test in `lib.rs`, so the run goes on.",
            "{kind}"
        );
    }
}

#[test]
fn nothing_to_mutate_notice_lists_at_most_three_files_without_lines() {
    for (lines, expected) in [
        (
            json!({"src/View.tsx": [12, 40, 41, 42]}),
            Some("Mutation testing had nothing to test in `View.tsx`, so the run goes on."),
        ),
        (
            json!({"f1.ts":[1],"f2.ts":[1],"f3.ts":[1],"f4.ts":[1]}),
            Some(
                "Mutation testing had nothing to test in `f1.ts`, `f2.ts`, `f3.ts` and 1 more, so the run goes on.",
            ),
        ),
        (
            json!({"web/src/Badge.tsx": [75, 80, 85], "web/src/Toolbar.tsx": [119, 105]}),
            Some(
                "Mutation testing had nothing to test in `Badge.tsx` and `Toolbar.tsx`, so the run goes on.",
            ),
        ),
        (
            json!({"a/View.tsx": [3], "b/View.tsx": [4, 5], "c/Other.tsx": [9]}),
            Some(
                "Mutation testing had nothing to test in `a/View.tsx`, `b/View.tsx` and `Other.tsx`, so the run goes on.",
            ),
        ),
        (
            json!({"f1.ts":[1],"f2.ts":[1],"f3.ts":[1],"f4.ts":[1],"f5.ts":[1]}),
            Some(
                "Mutation testing had nothing to test in `f1.ts`, `f2.ts`, `f3.ts` and 2 more, so the run goes on.",
            ),
        ),
        (json!({"a.ts": []}), None),
        (Value::Null, None),
    ] {
        assert_eq!(
            crate::mutation::nothing_to_mutate_notice(&lines).as_deref(),
            expected,
            "{lines}"
        );
    }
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

/// With `test.broadTests: "ci"`, the selected command of mutation, which its classic baseline
/// runs, is the chain of the selected scope commands, never `test.command`, when every
/// uncovered file is no mutable code file. An uncovered mutable code file keeps `test.command`
/// for its mutants, and the covered files keep their scopes.
#[test]
fn the_mutation_baseline_runs_the_selected_scopes_when_ci_runs_the_broad_tests() {
    // A root script that runs every package. Rule 7 derives package scopes for a
    // `test.command` that does not limit itself to the change, and mutation also derives
    // them when `test.command` limits itself to the change.
    const FULL: &str = "pnpm run test:all";
    const AFFECTED: &str = "pnpm run test:affected";
    const ALPHA: &str = "pnpm --silent --filter alpha test";
    const BETA: &str = "pnpm --silent --filter beta test";
    const DERIVED: &str = "pnpm --silent --filter alpha test && pnpm --silent --filter beta test";
    const GAMMA_FILE: &str = "packages/gamma/src/value.ts";
    const LOCKFILE: &str = "pnpm-lock.yaml";
    // Each row: name, `test` config beyond the command, changed files, selected command,
    // selected scope commands, the fallback after `prepare` for pending mutants, and whether
    // the scope baseline fails.
    type Row = (
        &'static str,
        Value,
        &'static [&'static str],
        &'static str,
        &'static [&'static str],
        Value,
        bool,
    );
    let rows: [Row; 13] = [
        (
            "mutation derives the package commands when test.command limits itself",
            json!({"command":AFFECTED}),
            &["packages/alpha/src/value.ts", "packages/beta/src/value.ts"],
            AFFECTED,
            &[ALPHA, BETA],
            Value::Null,
            false,
        ),
        (
            "mutation derives one package command when test.command limits itself",
            json!({"command":AFFECTED}),
            &["packages/alpha/src/value.ts"],
            ALPHA,
            &[],
            Value::Null,
            false,
        ),
        (
            "a package without a test script keeps test.command when test.command limits itself",
            json!({"command":AFFECTED}),
            &[GAMMA_FILE],
            AFFECTED,
            &[],
            json!({"reason":"uncovered","files":[GAMMA_FILE]}),
            false,
        ),
        (
            "the broad tests run locally",
            json!({}),
            &["packages/alpha/src/value.ts", "packages/beta/src/value.ts"],
            FULL,
            &[ALPHA, BETA],
            Value::Null,
            false,
        ),
        (
            "CI runs the broad tests",
            json!({"broadTests":"ci","ciChecks":["test"]}),
            &["packages/alpha/src/value.ts", "packages/beta/src/value.ts"],
            DERIVED,
            &[ALPHA, BETA],
            Value::Null,
            false,
        ),
        (
            "a lockfile keeps test.command when the broad tests run locally",
            json!({}),
            &["packages/alpha/src/value.ts", LOCKFILE],
            FULL,
            &[],
            json!({"reason":"uncovered","files":[LOCKFILE]}),
            false,
        ),
        (
            "a lockfile keeps the package scope when CI runs the broad tests",
            json!({"broadTests":"ci","ciChecks":["test"]}),
            &["packages/alpha/src/value.ts", LOCKFILE],
            ALPHA,
            &[ALPHA],
            Value::Null,
            false,
        ),
        (
            "a manifest of a package without tests keeps the package scope when CI runs the broad tests",
            json!({"broadTests":"ci","ciChecks":["test"]}),
            &["packages/alpha/src/value.ts", "packages/gamma/package.json"],
            ALPHA,
            &[ALPHA],
            Value::Null,
            false,
        ),
        (
            "a mutated code file in a package without tests falls back to test.command when CI runs the broad tests",
            json!({"broadTests":"ci","ciChecks":["test"]}),
            &["packages/alpha/src/value.ts", GAMMA_FILE],
            FULL,
            &[ALPHA],
            json!({"reason":"uncovered","files":[GAMMA_FILE],"scoped":true}),
            false,
        ),
        (
            "a mutated code file in a package without tests keeps test.command when the broad tests run locally",
            json!({}),
            &["packages/alpha/src/value.ts", GAMMA_FILE],
            FULL,
            &[],
            json!({"reason":"uncovered","files":[GAMMA_FILE]}),
            false,
        ),
        (
            "a scope baseline failure with an uncovered code file records both fallbacks",
            json!({"broadTests":"ci","ciChecks":["test"]}),
            &["packages/alpha/src/value.ts", GAMMA_FILE],
            FULL,
            &[ALPHA],
            json!({
                "reason":"uncovered",
                "files":[GAMMA_FILE],
                "scoped":true,
                "scopeBaseline":["packages/alpha/src/value.ts"],
            }),
            true,
        ),
        (
            "a CI-only code file keeps the package scopes and no uncovered fallback",
            json!({"broadTests":"ci","ciChecks":["test"],"ciOnlyPaths":["packages/gamma/**"]}),
            &[
                "packages/alpha/src/value.ts",
                "packages/beta/src/value.ts",
                GAMMA_FILE,
            ],
            DERIVED,
            &[ALPHA, BETA],
            Value::Null,
            false,
        ),
        (
            "only a CI-only code file selects no scope and no uncovered fallback",
            json!({"broadTests":"ci","ciChecks":["test"],"ciOnlyPaths":["packages/gamma/**"]}),
            &[GAMMA_FILE],
            FULL,
            &[],
            Value::Null,
            false,
        ),
    ];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (row, extra, changed, expected, expected_scopes, expected_fallback, fail_scope) in rows {
        let scratch = Scratch::new(&root.join("target/tmp"), "ci-baseline-scopes").unwrap();
        let top = &scratch.path;
        let mut test = json!({"command":FULL,"selection":"configured"});
        test.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        for (path, text) in [
            (
                "package.json",
                r#"{"name":"root","scripts":{"test":"vitest run","test:all":"turbo run test","test:affected":"turbo run test --affected"}}"#
                    .to_owned(),
            ),
            (
                "pnpm-workspace.yaml",
                "packages:\n  - 'packages/*'\n".to_owned(),
            ),
            (
                "packages/alpha/package.json",
                r#"{"name":"alpha","scripts":{"test":"vitest run"}}"#.to_owned(),
            ),
            (
                "packages/beta/package.json",
                r#"{"name":"beta","scripts":{"test":"vitest run"}}"#.to_owned(),
            ),
            (
                "packages/gamma/package.json",
                r#"{"name":"gamma","scripts":{"build":"tsc"}}"#.to_owned(),
            ),
            (
                "packages/alpha/src/value.ts",
                "export const value = 1;\n".to_owned(),
            ),
            (
                "packages/beta/src/value.ts",
                "export const value = 1;\n".to_owned(),
            ),
            (GAMMA_FILE, "export const value = 1;\n".to_owned()),
            ("pnpm-lock.yaml", "lockfileVersion: '9.0'\n".to_owned()),
            (".adlc/config.json", json!({"test":test}).to_string()),
        ] {
            let path = top.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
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
            assert!(
                adlc_conformance::test_env::git()
                    .args(args)
                    .current_dir(top)
                    .status()
                    .unwrap()
                    .success(),
                "{row}"
            );
        }
        let state = top.join(".git/run");
        fs::create_dir_all(&state).unwrap();
        changes::record_base(top, &state).unwrap();
        let ctx = Ctx {
            top,
            run: RUN,
            folder: RUN,
            run_dir: &state,
            deadline: adlc_base::clock::now() + crate::steps::STEP_BUDGET,
            tests_required: true,
            config_only_no_test: false,
            frozen_at: None,
            frozen_base: None,
            built_tree: None,
            retroactive: None,
            verification: Vec::new(),
            reuse: None,
            later_review: false,
            round_base: None,
        };
        let mut before_files = vec![json!({"path":format!(".adlc/changes/{RUN}/spec.md")})];
        before_files.extend(changed.iter().map(|path| json!({"path":path})));
        let before = json!({"files":before_files});
        let packs = manifest::builtin().unwrap();
        let chosen = crate::mutation::choose_command(&ctx, packs, &before).unwrap();
        assert_eq!(chosen.choice.command, expected, "{row}");
        let scopes: Vec<&str> = chosen
            .choice
            .scopes
            .iter()
            .map(|(command, _)| command.as_str())
            .collect();
        assert_eq!(scopes, expected_scopes, "{row}");
        // Pending mutants of the changed code files; every scope baseline already passed.
        let mutants: Vec<adlc_mutator::Mutant> = changed
            .iter()
            .filter(|path| {
                path.ends_with(".ts") && !chosen.ci_only.iter().any(|file| file == *path)
            })
            .map(|file| {
                serde_json::from_value(json!({
                    "id": format!("m-{file}"),
                    "file": file,
                    "line": 1,
                    "column": 1,
                    "rule": "synthetic",
                    "original": "1",
                    "replacement": "2",
                    "outcome": "pending",
                    "ms": 0,
                }))
                .unwrap()
            })
            .collect();
        let mut records = serde_json::Map::new();
        for (command, _) in &chosen.choice.scopes {
            records.insert(
                command.clone(),
                json!({
                    "baselineMs": 1,
                    "passed": !fail_scope,
                    "scope": true,
                    "key": "key",
                    "command": command,
                }),
            );
        }
        let mut related = std::collections::BTreeMap::new();
        let fallback = crate::mutation::scope_fallback::prepare(
            &chosen.choice,
            &mutants,
            crate::mutation::scope_fallback::Prepare {
                top,
                packs,
                key: "key",
                deadline: adlc_base::clock::now() + Duration::from_secs(15),
                records: &mut records,
                related: &mut related,
            },
            || Ok(()),
        )
        .unwrap();
        assert_eq!(fallback, expected_fallback, "{row}");
        let covered: Vec<(&str, &str)> = changed
            .iter()
            .filter_map(|path| match *path {
                "packages/alpha/src/value.ts" => Some((*path, ALPHA)),
                "packages/beta/src/value.ts" => Some((*path, BETA)),
                _ => None,
            })
            .collect();
        if expected_scopes.is_empty() || fail_scope {
            assert!(related.is_empty(), "{row}: {related:?}");
        } else {
            for (file, expected_scope) in covered {
                assert_eq!(
                    related.get(file).map(String::as_str),
                    Some(expected_scope),
                    "{row}"
                );
            }
        }
        assert!(!related.contains_key(GAMMA_FILE), "{row}");
        if row.contains("falls back") {
            assert_eq!(
                chosen.choice.fallback,
                json!({"reason":"uncovered","files":[GAMMA_FILE],"scoped":true}),
                "{row}: preview"
            );
            let summary = crate::mutation::scope_fallback::summary(&json!({
                "testCommand": FULL,
                "testCommandFallback": fallback,
            }));
            assert!(
                summary.contains("because no test.scopes entry covers them"),
                "{row}: {summary}"
            );
        }
        if fail_scope {
            let summary = crate::mutation::scope_fallback::summary(&json!({
                "testCommand": FULL,
                "testCommandFallback": fallback,
            }));
            assert!(
                summary.contains(
                    "because the baseline of their test.scopes command did not pass in time"
                ),
                "{row}: {summary}"
            );
        }
    }
    timeout_baseline_rows();
}

/// Rows for a mutation baseline whose test command timed out on this tree before: it does
/// not start again on the same tree or with the same budget, and the refusal carries the
/// existing timeout cause for the settler (contract §6, "A test command that timed out on
/// this tree").
#[cfg(unix)]
fn timeout_baseline_rows() {
    const COMMAND: &str = "git diff --no-index --quiet -- .git/green .git/green";
    for (name, ci) in [
        ("mutation-baseline-timeout-ci", true),
        ("mutation-baseline-timeout-local", false),
    ] {
        let mut test = json!({"command": COMMAND});
        if ci {
            test["broadTests"] = json!("ci");
            test["ciChecks"] = json!(["tests (ubuntu-latest)"]);
        }
        let s = Scenario::with_test(true, Some(test));
        let _ = fs::remove_file(s.state.join("build-baseline.json"));
        assert!(crate::test_overlap::record_timeout(
            &s.ctx(),
            "mutation",
            COMMAND,
            "baseline",
            1500,
            crate::steps::STEP_BUDGET,
            crate::steps::STEP_BUDGET,
        ));
        let (result, trace) =
            crate::trace::recording(|| crate::mutation::check_with_totals(&s.ctx()));
        let verdict = result.expect_err(name);
        assert!(
            matches!(verdict, Verdict::NotReady { .. }),
            "{name}: {verdict:?}"
        );
        assert!(
            trace.causes.contains(&crate::steps::TIMED_OUT_CAUSE),
            "{name}: {:?}",
            trace.causes
        );
        let ledger: Value =
            serde_json::from_slice(&fs::read(s.state.join("test-overlap.json")).unwrap()).unwrap();
        let entries = ledger["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1, "{name}: {ledger}");
        assert_eq!(entries[0]["result"], "timeout", "{name}");
        assert_eq!(entries[0]["step"], "mutation", "{name}");
    }
}
