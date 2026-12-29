use crate::support;
use adlc_packs::{
    base_proof::{self, RunResult},
    changes,
    steps::{self, Ctx},
    test_record,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::time::Duration;
const RUN: &str = "T-00000000000000000000000000";
const CARGO: &str = "cargo test --offline --quiet";
struct Scenario {
    top: adlc_conformance::fixture::Scratch,
    state: PathBuf,
    base: String,
}
fn write(top: &Path, path: &str, text: &str) {
    let path = top.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}
impl Scenario {
    fn new(command: &str, required: bool) -> Self {
        let top = support::scratch("base-proof");
        for (path, text) in [
            (
                "Cargo.toml",
                "[package]\nname = \"synthetic-proof\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            ),
            ("src/lib.rs", "pub fn answer() -> u32 { 1 }\n"),
            (
                "tests/old.rs",
                "#[test]\nfn old() { assert_eq!(synthetic_proof::answer(), 1); }\n",
            ),
            (".gitignore", "/target\n"),
        ] {
            write(&top, path, text);
        }
        write(
            &top,
            ".adlc/config.json",
            &json!({"test":{"command":command}}).to_string(),
        );
        support::commit(&top);
        let base = support::git(&top, &["rev-parse", "HEAD"]);
        let state = top.join(".git/run");
        std::fs::create_dir_all(&state).unwrap();
        changes::record_base_at(&top, &state, &base).unwrap();
        let mut ticket: Value = serde_json::from_str(include_str!(
            "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        ticket["id"] = json!(RUN);
        ticket["steps"] = json!(["plan", "base-proof", "build", "static-checks"]);
        ticket["tests"] = json!({"required":required,"skipReason":"Synthetic metadata change"});
        write(
            &top,
            &format!(".adlc/changes/{RUN}/ticket.json"),
            &ticket.to_string(),
        );
        test_record::accept_planner_ticket(&top, RUN, &state).unwrap();
        Self { top, state, base }
    }
    fn ctx(&self) -> Ctx<'_> {
        Ctx {
            top: &self.top,
            run: RUN,
            folder: RUN,
            run_dir: &self.state,
            deadline: adlc_base::clock::now() + steps::STEP_BUDGET,
            tests_required: false,
            config_only_no_test: false,
            frozen_at: None,
            frozen_base: Some(self.base.clone()),
            built_tree: None,
            retroactive: None,
            verification: Vec::new(),
            reuse: None,
            later_review: false,
            round_base: None,
        }
    }
    fn change(&self) {
        write(
            &self.top,
            "tests/new.rs",
            "#[test]\nfn added() { assert_eq!(synthetic_proof::answer(), 2); }\n",
        );
        write(&self.top, "src/lib.rs", "pub fn answer() -> u32 { 2 }\n");
        support::commit(&self.top);
    }
    fn proof(&self) -> base_proof::Proof {
        base_proof::check(&self.ctx(), &self.base).unwrap()
    }
    fn refused(&self, text: &str) -> String {
        let error = base_proof::check(&self.ctx(), &self.base).unwrap_err();
        assert!(error.message.contains(text), "{error}");
        assert!(!error.next.is_empty());
        error.next
    }
}
#[test]
fn tests_that_fail_on_base_prove_the_change() {
    let s = Scenario::new(CARGO, true);
    s.change();
    let before = support::git(&s.top, &["status", "--porcelain", "--untracked-files=all"]);
    let e = s.proof().evidence();
    assert_eq!(e["kind"], "test-report");
    assert_eq!(e["runA"], 0);
    assert_ne!(e["runB"], 0);
    assert_eq!(e["base"], s.base);
    assert_eq!(e["schema"], "adlc.base-proof/1");
    assert!(!e.to_string().contains("test result:"));
    assert!(e.get("output").is_none() && e.get("tail").is_none());
    assert_eq!(e["testPathCount"], 1);
    // The checkout is untouched and the temporary tree is gone.
    assert_eq!(
        support::git(&s.top, &["status", "--porcelain", "--untracked-files=all"]),
        before
    );
    assert!(!s.top.join("target").exists());
    timeout_guard_rows();
}

/// Rows for a base-proof retry whose test command timed out on this tree before: it does
/// not start again on the same tree or with the same budget, and the refusal carries the
/// existing timeout cause for the settler (contract §6, "A test command that timed out on
/// this tree").
#[cfg(unix)]
fn timeout_guard_rows() {
    for (name, ci) in [
        ("base-proof-timeout-ci", true),
        ("base-proof-timeout-local", false),
    ] {
        let s = Scenario::new(CARGO, true);
        let mut config = json!({"test":{"command":CARGO}});
        if ci {
            config["test"]["broadTests"] = json!("ci");
            config["test"]["ciChecks"] = json!(["tests (ubuntu-latest)"]);
        }
        write(&s.top, ".adlc/config.json", &config.to_string());
        support::commit(&s.top);
        let base = support::git(&s.top, &["rev-parse", "HEAD"]);
        changes::record_base_at(&s.top, &s.state, &base).unwrap();
        let s = Scenario { base, ..s };
        s.change();
        let narrowed = format!("{CARGO} --test old");
        assert!(adlc_packs::test_overlap::record_timeout(
            &s.ctx(),
            "base-proof",
            &narrowed,
            "run-a",
            1500,
            steps::STEP_BUDGET,
            steps::STEP_BUDGET,
        ));
        let error = base_proof::check(&s.ctx(), &s.base).expect_err(name);
        assert_eq!(error.cause, Some(steps::TIMED_OUT_CAUSE), "{name}: {error}");
        assert!(
            error.message.contains("did not start it again"),
            "{name}: {error}"
        );
        assert!(
            !s.state.join("output/base-proof/run-a.log").exists(),
            "{name}: the timed-out command ran again"
        );
        let ledger: Value =
            serde_json::from_slice(&std::fs::read(s.state.join("test-overlap.json")).unwrap())
                .unwrap();
        let entries = ledger["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1, "{name}: {ledger}");
        assert_eq!(entries[0]["result"], "timeout", "{name}");
        assert_eq!(entries[0]["step"], "base-proof", "{name}");
    }
}

#[test]
fn test_files_come_from_pack_globs_not_names() {
    let s = Scenario::new(CARGO, true);
    write(&s.top, "src/test_named.rs", "// Not a pack test.\n");
    support::commit(&s.top);
    assert_eq!(
        s.refused("No test file"),
        "Add a test that fails without the change, commit it, then call done."
    );
}
#[test]
fn tests_that_pass_on_base_are_refused_with_next_action() {
    let next = "Strengthen the existing test in place so that it fails without the change, or otherwise add a test that fails without the change. Each test that you add or strengthen must name the `Done when` line of the approved spec that it checks. Never delete or skip a test. Commit it, then call done.";
    let s = Scenario::new(CARGO, true);
    write(&s.top, "tests/new.rs", "#[test]\nfn added() {}\n");
    support::commit(&s.top);
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert_eq!(error.cause, Some("base-proof-passes-on-base"), "{error}");
    assert!(error.message.contains("`tests/new.rs`: unknown"), "{error}");
    assert!(
        error.message.contains("Run A result: exit code 0"),
        "{error}"
    );
    assert_eq!(error.next, next);
    // A retry on the same base tree with the same command reuses the passing Run A.
    let run_a = s.state.join("output/base-proof/run-a.log");
    std::fs::remove_file(&run_a).unwrap();
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert!(error.message.contains("`tests/new.rs`: unknown"), "{error}");
    assert!(!run_a.exists(), "the cached Run A ran again");
    assert!(s.state.join("output/base-proof/run-b.log").exists());

    // A changed test that exists on the base passes there, and the refusal names it.
    let s = Scenario::new(CARGO, true);
    write(
        &s.top,
        "tests/old.rs",
        "#[test]\nfn old() { assert_eq!(synthetic_proof::answer(), 1); /* changed */ }\n",
    );
    support::commit(&s.top);
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert_eq!(error.cause, Some("base-proof-passes-on-base"), "{error}");
    assert!(
        error
            .message
            .contains("`tests/old.rs`: passes on base, not proof"),
        "{error}"
    );

    // A configured command that ADLC cannot attribute to a file records the command
    // result, exit code 0, and marks the file unknown.
    let s = scripted("exit 0");
    write(
        &s.top,
        "tests/old.rs",
        "#[test]\nfn old() { assert_eq!(synthetic_proof::answer(), 1); /* changed */ }\n",
    );
    support::commit(&s.top);
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert_eq!(error.cause, Some("base-proof-passes-on-base"), "{error}");
    assert!(error.message.contains("`tests/old.rs`: unknown"), "{error}");
    assert!(
        error.message.contains("Run A result: exit code 0"),
        "{error}"
    );

    // The builder strengthens the existing test in place and names its Done when line. The
    // next try proves, and the evidence records the per-file result and the named line.
    let s = Scenario::new(CARGO, true);
    write(
        &s.top,
        &format!(".adlc/changes/{RUN}/spec.md"),
        "# Answer\n\n## Intent\nReturn two.\n\n## Done when\n1. The answer is two.\n\n## Out of scope\nNone.\n\n---\n\n## Appendix\n### Checks\nCheck 1: `cargo test --offline --quiet`\n",
    );
    write(
        &s.top,
        "tests/old.rs",
        "// Done when 1\n#[test]\nfn old() { assert_eq!(synthetic_proof::answer(), 1); }\n",
    );
    support::commit(&s.top);
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert_eq!(error.cause, Some("base-proof-passes-on-base"), "{error}");
    assert!(
        error
            .message
            .contains("`tests/old.rs`: passes on base, not proof"),
        "{error}"
    );
    write(&s.top, "src/lib.rs", "pub fn answer() -> u32 { 2 }\n");
    write(
        &s.top,
        "tests/old.rs",
        "// Done when 1\n#[test]\nfn old() { assert_eq!(synthetic_proof::answer(), 2); }\n",
    );
    support::commit(&s.top);
    let proof = s.proof().evidence();
    assert_eq!(proof["baseResults"][0]["path"], "tests/old.rs");
    assert_eq!(proof["baseResults"][0]["result"], "passes");
    assert_eq!(proof["baseResults"][0]["doneWhen"], json!([1]));
    assert!(proof["baseResults"][0].get("label").is_none(), "{proof}");

    // Mixed: one changed file passes on the base and another fails in Run B. The run proves,
    // and the passing file is labelled as not proof in the evidence.
    let s = Scenario::new(CARGO, true);
    write(
        &s.top,
        &format!(".adlc/changes/{RUN}/spec.md"),
        "# Answer\n\n## Intent\nReturn two.\n\n## Done when\n1. The answer is two.\n\n## Out of scope\nNone.\n\n---\n\n## Appendix\n### Checks\nCheck 1: `cargo test --offline --quiet`\n",
    );
    write(
        &s.top,
        "tests/old.rs",
        "// Done when 1\n#[test]\nfn old() { assert_eq!(synthetic_proof::answer(), 1); }\n",
    );
    write(
        &s.top,
        "tests/new.rs",
        "// Done when 1\n#[test]\nfn added() { assert_eq!(synthetic_proof::answer(), 2); }\n",
    );
    support::commit(&s.top);
    let proof = s.proof().evidence();
    assert_eq!(proof["kind"], "test-report", "{proof}");
    let results = proof["baseResults"].as_array().unwrap();
    let old = results
        .iter()
        .find(|entry| entry["path"] == "tests/old.rs")
        .unwrap();
    assert_eq!(old["result"], "passes", "{old}");
    assert_eq!(old["label"], "passes on base, not proof", "{old}");
    assert_eq!(old["doneWhen"], json!([1]), "{old}");
    let new = results
        .iter()
        .find(|entry| entry["path"] == "tests/new.rs")
        .unwrap();
    assert_eq!(new["result"], "unknown", "{new}");

    // A configured command that proves the change but names no file records the
    // command-level result and marks the changed file unknown.
    let s = scripted("if grep -q 'changed' tests/old.rs; then exit 1; fi");
    write(
        &s.top,
        "tests/old.rs",
        "#[test]\nfn old() { assert_eq!(synthetic_proof::answer(), 1); /* changed */ }\n",
    );
    support::commit(&s.top);
    let proof = s.proof().evidence();
    assert_eq!(proof["kind"], "no-test-report", "{proof}");
    assert_eq!(proof["runA"], 0, "{proof}");
    assert!(proof["runB"].is_number(), "{proof}");
    assert_eq!(proof["baseResults"][0]["path"], "tests/old.rs", "{proof}");
    assert_eq!(proof["baseResults"][0]["result"], "unknown", "{proof}");
}
#[test]
fn red_base_is_refused_not_counted_as_proof() {
    let mut s = Scenario::new(CARGO, true);
    write(
        &s.top,
        "tests/old.rs",
        "#[test] fn old() { assert_eq!(1, 2); }\n",
    );
    support::commit(&s.top);
    s.base = support::git(&s.top, &["rev-parse", "HEAD"]);
    changes::record_base_at(&s.top, &s.state, &s.base).unwrap();
    s.change();
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert_eq!(error.cause, Some("base-proof-base-red"), "{error}");
    assert!(
        error.message.contains(
            "The base commit's own tests fail, so failures cannot be told from the change's."
        ),
        "{error}"
    );
    assert!(
        error.message.contains("output/base-proof/run-a.log"),
        "{error}"
    );
    assert!(
        error
            .message
            .contains("No test run at HEAD changes this result."),
        "{error}"
    );
    assert!(!s.state.join("output/base-proof/run-b.log").exists());
    // A failed Run A is never reused: a retry runs it again.
    let run_a = s.state.join("output/base-proof/run-a.log");
    std::fs::remove_file(&run_a).unwrap();
    s.refused("The base commit's own tests fail, so failures cannot be told from the change's.");
    assert!(run_a.exists(), "a failed Run A was reused");
}
#[test]
fn load_failure_is_recorded_as_no_test_report() {
    let s = Scenario::new(CARGO, true);
    write(&s.top, "tests/new.rs", "not valid rust\n");
    support::commit(&s.top);
    assert_eq!(s.proof().evidence()["kind"], "no-test-report");
}

#[test]
fn base_proof_records_how_run_b_failed() {
    let rows = [
        (
            "only names a new symbol",
            "pub fn answer() -> u32 { 1 }\npub fn new_api() -> u32 { 2 }\n",
            "#[test]\nfn added() { let _ = synthetic_proof::new_api(); }\n",
            "no-test-report",
            "build-failure",
        ),
        (
            "new API with a real assertion",
            "pub fn answer() -> u32 { 1 }\npub fn new_api() -> u32 { 2 }\n",
            "#[test]\nfn added() { assert_eq!(synthetic_proof::new_api(), 2); }\n",
            "no-test-report",
            "build-failure",
        ),
        (
            "assertion failure after a green base",
            "pub fn answer() -> u32 { 2 }\n",
            "#[test]\nfn added() { assert_eq!(synthetic_proof::answer(), 2); }\n",
            "test-report",
            "test-failure",
        ),
    ];
    for (name, lib, test, kind, failure) in rows {
        let s = Scenario::new(CARGO, true);
        write(&s.top, "src/lib.rs", lib);
        write(&s.top, "tests/new.rs", test);
        support::commit(&s.top);
        let evidence = s.proof().evidence();
        assert_eq!(evidence["kind"], kind, "{name}: {evidence}");
        let entry = evidence["baseResults"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["path"] == "tests/new.rs")
            .unwrap_or_else(|| panic!("{name}: {evidence}"));
        assert_eq!(entry["runBFailure"], failure, "{name}: {evidence}");
    }
    // A narrowed single-file command whose output names no failed test and no build or
    // load error records an unexplained failure.
    #[cfg(unix)]
    {
        let s = fake_cargo_scenario(
            &[("tests/old.rs", "#[test]\nfn old() {}\n")],
            "./cargo test --offline --quiet",
            &format!(
                "{FAKE_CARGO_LOG}if [ -f tests/new.rs ]; then\necho 'fatal: synthetic startup failed' >&2\nexit 1\nfi\necho 'running 1 test'\necho 'test result: ok. 1 passed'\nexit 0\n"
            ),
        );
        write(&s.top, "tests/new.rs", "#[test]\nfn added() {}\n");
        support::commit(&s.top);
        let evidence = s.proof().evidence();
        assert_eq!(evidence["kind"], "no-test-report", "{evidence}");
        let entry = evidence["baseResults"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["path"] == "tests/new.rs")
            .unwrap_or_else(|| panic!("{evidence}"));
        assert_eq!(entry["runBFailure"], "unexplained", "{evidence}");
    }
}
#[cfg(unix)]
#[test]
fn overlay_refuses_symlink_test_files_and_symlinked_parents() {
    let s = Scenario::new(CARGO, true);
    std::os::unix::fs::symlink("../src/lib.rs", s.top.join("tests/link.rs")).unwrap();
    support::commit(&s.top);
    s.refused("symlink");
    let s = Scenario::new(CARGO, true);
    std::os::unix::fs::symlink("src", s.top.join("nested")).unwrap();
    support::commit(&s.top);
    let base = support::git(&s.top, &["rev-parse", "HEAD"]);
    std::fs::remove_file(s.top.join("nested")).unwrap();
    write(&s.top, "nested/tests/new.rs", "#[test] fn new() {}\n");
    support::commit(&s.top);
    let error = base_proof::check(&s.ctx(), &base).unwrap_err();
    assert!(error.message.contains("symlink"), "{error}");
}
#[cfg(unix)]
#[test]
fn base_tree_runs_no_hooks_or_filters() {
    let s = Scenario::new(CARGO, true);
    write(&s.top, ".gitattributes", "*.rs filter=sentinel\n");
    support::commit(&s.top);
    let base = support::git(&s.top, &["rev-parse", "HEAD"]);
    s.change();
    let marker = s.state.join("executed");
    let command = format!("touch {}", marker.display());
    for key in [
        "filter.sentinel.clean",
        "filter.sentinel.smudge",
        "filter.sentinel.process",
    ] {
        support::git(&s.top, &["config", key, &command]);
    }
    write(
        &s.top,
        ".git/hooks/post-checkout",
        &format!("#!/bin/sh\n{command}\n"),
    );
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(
        s.top.join(".git/hooks/post-checkout"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    base_proof::check(&s.ctx(), &base).unwrap();
    assert!(!marker.exists());
}
#[test]
fn metadata_only_proof_freezes_without_tests_or_command() {
    let s = Scenario::new("unavailable-synthetic-command", false);
    support::commit(&s.top);
    assert_eq!(s.proof().evidence()["kind"], "no-tests-required");
    let mut ctx = s.ctx();
    ctx.frozen_at = Some(support::git(&s.top, &["rev-parse", "HEAD"]));
    support::refusal(steps::build(&ctx), "spec.md");
    assert!(!s.state.join("output/base-proof").exists());
}
/// base-proof may write a file with an inline test module, but only inside its modules,
/// counted from the recorded head (contract §11.1, "Inline test modules").
#[test]
fn base_proof_changes_only_the_test_modules_of_a_source_file() {
    const MODULE: &str = "pub fn answer() -> u32 { 1 }\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn one() {\n        assert_eq!(super::answer(), 1);\n    }\n}\n";
    // (case, the file after the commits, the file after base-proof, refused)
    let rows = [
        (
            "a new test in the module",
            MODULE.to_owned(),
            MODULE.replace(
                "fn one()",
                "fn two() { assert!(true); }\n    #[test]\n    fn one()",
            ),
            false,
        ),
        (
            "a code change outside the module",
            MODULE.to_owned(),
            MODULE.replace("u32 { 1 }", "u32 { 2 }"),
            true,
        ),
        (
            "code that the commits changed before the recorded head",
            MODULE.replace("u32 { 1 }", "u32 { 2 }"),
            MODULE.replace("u32 { 1 }", "u32 { 2 }").replace(
                "fn one()",
                "fn two() { assert!(true); }\n    #[test]\n    fn one()",
            ),
            false,
        ),
    ];
    for (case, at_head, after, refused) in rows {
        let s = Scenario::new("git --version", false);
        write(&s.top, "src/lib.rs", &at_head);
        support::commit(&s.top);
        let head = support::git(&s.top, &["rev-parse", "HEAD"]);
        write(&s.top, "src/lib.rs", &after);
        support::commit(&s.top);
        let mut ctx = s.ctx();
        ctx.retroactive = Some(steps::Retroactive {
            head,
            intent_source: "commits".into(),
            extra_work: false,
            repair_tests: Vec::new(),
            repair_edits: Vec::new(),
            preserved_behaviour: false,
        });
        let error = base_proof::check(&ctx, &s.base).err();
        let code_refusal = error.as_ref().filter(|error| {
            error.message
                == "base-proof changed code outside the #[cfg(test)] modules of `src/lib.rs`."
        });
        assert_eq!(code_refusal.is_some(), refused, "{case}: {error:?}");
        if let Some(error) = code_refusal {
            assert_eq!(
                error.next,
                "Restore the code outside the test modules (see git diff) and change only tests, then call done.",
                "{case}"
            );
        }
    }
}

#[test]
fn verified_config_only_proof_passes_without_claiming_a_test() {
    let s = Scenario::new("git --version", true);
    write(&s.top, ".prettierignore", "dist/\n");
    support::commit(&s.top);
    let head = support::git(&s.top, &["rev-parse", "HEAD"]);
    let mut ctx = s.ctx();
    ctx.tests_required = true;
    ctx.retroactive = Some(steps::Retroactive {
        head: head.clone(),
        intent_source: "commits".into(),
        extra_work: true,
        repair_tests: Vec::new(),
        repair_edits: Vec::new(),
        preserved_behaviour: false,
    });
    assert!(
        base_proof::check(&ctx, &s.base)
            .unwrap_err()
            .message
            .contains("No test file")
    );
    ctx.config_only_no_test = true;
    let proof = base_proof::check(&ctx, &s.base).unwrap().evidence();
    assert_eq!(proof["kind"], "config-only-no-test");
    assert!(proof["runA"].is_null() && proof["runB"].is_null() && proof["runC"].is_null());
    assert!(proof.get("runATests").is_none() && proof.get("runAControl").is_none());
    assert!(proof.get("baseResults").is_none());
    assert_eq!(proof["testPathCount"], 0);
    assert!(!s.state.join("output/base-proof").exists());
    ctx.frozen_at = Some(head);
    support::refusal(steps::build(&ctx), "spec.md");
    write(&s.top, "src/lib.rs", "pub fn answer() -> u32 { 3 }\n");
    support::commit(&s.top);
    support::refusal(steps::build(&ctx), "config-only base proof");

    // The preserved-behaviour route records Run A alone and names the new proof kind.
    let s = Scenario::new("git --version", true);
    write(&s.top, "src/lib.rs", "pub fn answer() -> u32 { 2 }\n");
    support::commit(&s.top);
    let head = support::git(&s.top, &["rev-parse", "HEAD"]);
    let mut ctx = s.ctx();
    ctx.tests_required = true;
    ctx.retroactive = Some(steps::Retroactive {
        head,
        intent_source: "commits".into(),
        extra_work: false,
        repair_tests: Vec::new(),
        repair_edits: Vec::new(),
        preserved_behaviour: true,
    });
    let proof = base_proof::check(&ctx, &s.base).unwrap().evidence();
    assert_eq!(proof["kind"], "preserved-behaviour");
    assert_eq!(proof["runA"], 0);
    assert!(proof["runB"].is_null() && proof["runC"].is_null());
    assert!(proof["command"].is_string());
    assert!(proof["runATests"].is_boolean() && proof["runAControl"].is_string());
    assert!(proof.get("baseResults").is_none());
    assert!(s.state.join("output/base-proof/run-a.log").exists());
    assert!(!s.state.join("output/base-proof/run-b.log").exists());
}

#[test]
fn stale_config_flag_cannot_exempt_new_or_mixed_work() {
    for (path, content) in [
        (".gitignore", "changed after the recorded head\n"),
        (
            "src/lib.rs",
            "pub fn changed_after_the_recorded_head() {}\n",
        ),
    ] {
        let s = Scenario::new("git --version", true);
        write(&s.top, ".prettierignore", "dist/\n");
        support::commit(&s.top);
        let head = support::git(&s.top, &["rev-parse", "HEAD"]);
        write(&s.top, path, content);
        support::commit(&s.top);
        let mut ctx = s.ctx();
        ctx.tests_required = true;
        ctx.config_only_no_test = true;
        ctx.retroactive = Some(steps::Retroactive {
            head,
            intent_source: "request".into(),
            extra_work: true,
            repair_tests: Vec::new(),
            repair_edits: Vec::new(),
            preserved_behaviour: false,
        });
        assert!(
            base_proof::check(&ctx, &s.base)
                .unwrap_err()
                .message
                .contains("No test file")
        );
    }
}

#[test]
fn config_only_proof_refuses_new_work_even_after_it_is_reverted() {
    for (path, original) in [
        (".gitignore", "/target\n"),
        ("src/lib.rs", "pub fn answer() -> u32 { 1 }\n"),
    ] {
        let s = Scenario::new("git --version", true);
        write(&s.top, ".prettierignore", "dist/\n");
        support::commit(&s.top);
        let head = support::git(&s.top, &["rev-parse", "HEAD"]);
        write(&s.top, path, "temporary change\n");
        support::commit(&s.top);
        write(&s.top, path, original);
        support::commit(&s.top);
        assert!(!base_proof::only_run_metadata_between(&s.top, RUN, &head, "HEAD").unwrap());
        let mut ctx = s.ctx();
        ctx.tests_required = true;
        ctx.config_only_no_test = true;
        ctx.retroactive = Some(steps::Retroactive {
            head,
            intent_source: "request".into(),
            extra_work: true,
            repair_tests: Vec::new(),
            repair_edits: Vec::new(),
            preserved_behaviour: false,
        });
        assert!(
            base_proof::check(&ctx, &s.base)
                .unwrap_err()
                .message
                .contains("No test file")
        );
    }
}

#[test]
fn config_only_proof_checks_reverted_work_on_merged_side_branches() {
    let s = Scenario::new("git --version", true);
    write(&s.top, ".prettierignore", "dist/\n");
    support::commit(&s.top);
    let head = support::git(&s.top, &["rev-parse", "HEAD"]);
    let branch = support::git(&s.top, &["branch", "--show-current"]);
    support::git(&s.top, &["checkout", "-q", "-b", "side"]);
    write(&s.top, "src/lib.rs", "temporary side work\n");
    support::commit(&s.top);
    write(&s.top, "src/lib.rs", "pub fn answer() -> u32 { 1 }\n");
    support::commit(&s.top);
    support::git(&s.top, &["checkout", "-q", &branch]);
    support::git(
        &s.top,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "merge",
            "--no-ff",
            "--no-edit",
            "side",
        ],
    );
    assert!(!base_proof::only_run_metadata_between(&s.top, RUN, &head, "HEAD").unwrap());
    let mut ctx = s.ctx();
    ctx.tests_required = true;
    ctx.config_only_no_test = true;
    ctx.retroactive = Some(steps::Retroactive {
        head,
        intent_source: "request".into(),
        extra_work: true,
        repair_tests: Vec::new(),
        repair_edits: Vec::new(),
        preserved_behaviour: false,
    });
    assert!(
        base_proof::check(&ctx, &s.base)
            .unwrap_err()
            .message
            .contains("No test file")
    );
}

#[test]
fn pre_head_side_branch_allows_metadata_but_not_reverted_source() {
    // With `side_first`, the side branch is the first parent of the merge, so ADLC checks
    // each side commit.
    for (source_work, side_first) in [(false, false), (true, false), (false, true), (true, true)] {
        let s = Scenario::new("git --version", true);
        write(&s.top, ".prettierignore", "dist/\n");
        support::commit(&s.top);
        let head = support::git(&s.top, &["rev-parse", "HEAD"]);
        let branch = support::git(&s.top, &["branch", "--show-current"]);
        support::git(&s.top, &["checkout", "-q", "-b", "side", &s.base]);
        if source_work {
            write(&s.top, "src/lib.rs", "temporary side work\n");
            support::commit(&s.top);
            write(&s.top, "src/lib.rs", "pub fn answer() -> u32 { 1 }\n");
            support::commit(&s.top);
        }
        write(
            &s.top,
            &format!(".adlc/changes/{RUN}/questions.json"),
            "[]\n",
        );
        support::commit(&s.top);
        let merged = if side_first {
            branch.clone()
        } else {
            support::git(&s.top, &["checkout", "-q", &branch]);
            "side".to_owned()
        };
        support::git(
            &s.top,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "merge",
                "--no-ff",
                "--no-edit",
                &merged,
            ],
        );
        assert_eq!(
            base_proof::only_run_metadata_between(&s.top, RUN, &head, "HEAD").unwrap(),
            !source_work
        );
        let mut ctx = s.ctx();
        ctx.tests_required = true;
        ctx.config_only_no_test = true;
        ctx.retroactive = Some(steps::Retroactive {
            head,
            intent_source: "commits".into(),
            extra_work: true,
            repair_tests: Vec::new(),
            repair_edits: Vec::new(),
            preserved_behaviour: false,
        });
        let proof = base_proof::check(&ctx, &s.base);
        if source_work {
            assert!(proof.unwrap_err().message.contains("No test file"));
        } else {
            assert_eq!(proof.unwrap().evidence()["kind"], "config-only-no-test");
        }
    }
}

#[cfg(unix)]
#[test]
fn verified_config_only_proof_refuses_symlinked_metadata() {
    let s = Scenario::new("git --version", true);
    write(&s.top, ".prettierignore", "dist/\n");
    support::commit(&s.top);
    let head = support::git(&s.top, &["rev-parse", "HEAD"]);
    let mut ctx = s.ctx();
    ctx.tests_required = true;
    ctx.config_only_no_test = true;
    ctx.retroactive = Some(steps::Retroactive {
        head,
        intent_source: "commits".into(),
        extra_work: true,
        repair_tests: Vec::new(),
        repair_edits: Vec::new(),
        preserved_behaviour: false,
    });
    std::fs::rename(
        s.top.join(".adlc/config.json"),
        s.top.join(".adlc/copy.json"),
    )
    .unwrap();
    std::os::unix::fs::symlink("copy.json", s.top.join(".adlc/config.json")).unwrap();
    assert!(
        base_proof::check(&ctx, &s.base)
            .unwrap_err()
            .message
            .contains("symlink")
    );
}

#[test]
fn read_log_rejoins_a_line_that_the_cut_marker_split() {
    const MIB: usize = 1024 * 1024;
    let report = [
        r#"{"type":"suite","event":"started","test_count":1,"nextest":{"crate":"demo","test_binary":"demo","kind":"lib"}}"#,
        r#"{"type":"test","event":"started","name":"demo::demo$a_failed_test"}"#,
        r#"{"type":"test","event":"failed","name":"demo::demo$a_failed_test","stdout":"panic"}"#,
        r#"{"type":"suite","event":"failed","passed":0,"failed":1,"ignored":0,"measured":0,"filtered_out":0,"exec_time":0.1,"nextest":{"crate":"demo","test_binary":"demo","kind":"lib"}}"#,
    ]
    .join("\n");
    let mut output = format!("{}\n{}", "p".repeat(MIB - 10), report);
    output.push('\n');
    assert!(output.len() > MIB && output.len() < 2 * MIB);
    let read = base_proof::read_log("cargo nextest run", &output, "run-a");
    assert!(read.reported_test_failure, "{read:?}");
    assert_eq!(read.failed, ["a_failed_test"]);
}

#[test]
fn read_log_reads_a_cut_log_from_its_kept_parts() {
    const MIB: usize = 1024 * 1024;
    let output = format!(
        "{}\n{}\n{}\n",
        r#"{"type":"suite","event":"started","test_count":1,"nextest":{"crate":"demo","test_binary":"demo","kind":"lib"}}"#,
        "p".repeat(2 * MIB),
        r#"{"type":"test","event":"failed","name":"demo::demo$a_failed_test","stdout":"panic"}"#,
    );
    let read = base_proof::read_log("cargo nextest run", &output, "run-a");
    assert!(read.reported_test_failure, "{read:?}");
    assert_eq!(read.failed, ["a_failed_test"]);
}

#[test]
fn base_proof_vectors_run_in_process() {
    for line in include_str!("../../../../conformance/vectors/retroactive/base-proof.jsonl").lines()
    {
        let v: Value = serde_json::from_str(line).unwrap();
        // A run with a `log` must read from that log what the row says it reads.
        for run in ["runA", "runB"] {
            let Some(log) = v[run].get("log") else {
                continue;
            };
            let mut output = String::new();
            for text in log["lines"].as_array().unwrap() {
                output.push_str(text.as_str().unwrap());
                output.push('\n');
            }
            let padding = log["padBytes"].as_u64().unwrap() as usize;
            while output.len() < padding + log["lines"].to_string().len() {
                output
                    .push_str("    Finished `test` profile [unoptimized + debuginfo] target(s)\n");
            }
            let read = base_proof::read_log(
                log["command"].as_str().unwrap(),
                &output,
                if run == "runA" { "run-a" } else { "run-b" },
            );
            assert_eq!(
                read.reported_test_failure,
                v[run]["reportedTestFailure"] == true,
                "{} {run}",
                v["id"]
            );
            let named: Vec<String> = v[run]
                .get("failedTests")
                .map(|names| serde_json::from_value(names.clone()).unwrap())
                .unwrap_or_default();
            assert_eq!(read.failed, named, "{} {run}", v["id"]);
        }
        let run = |v: &Value| RunResult {
            exit: if v["timeout"] == true {
                adlc_packs::command::Exit::TimedOut
            } else {
                v["exit"]
                    .as_i64()
                    .map_or(adlc_packs::command::Exit::Signal, |n| {
                        adlc_packs::command::Exit::Code(n as i32)
                    })
            },
            reported_test_failure: v["reportedTestFailure"] == true,
            no_test_ran: v["noTestRan"] == true,
            ran_tests: v.get("ranTests").and_then(Value::as_bool).unwrap_or(true),
        };
        let failed = |v: &Value| -> Option<Vec<String>> {
            serde_json::from_value(v.get("failedTests")?.clone()).ok()
        };
        let (failed_a, failed_b) = (failed(&v["runA"]), failed(&v["runB"]));
        let failed_c1 = v.get("runC").and_then(|c| failed(&c["base"]));
        let failed_c2 = v.get("runC").and_then(|c| failed(&c["withTests"]));
        let red_new: Option<Vec<String>> = v
            .get("redNew")
            .and_then(|names| serde_json::from_value(names.clone()).ok());
        assert_eq!(
            base_proof::decide_with_head(
                v["testsRequired"].as_bool().unwrap(),
                v["testFileCount"].as_u64().unwrap() as usize,
                run(&v["runA"]),
                run(&v["runB"]),
                v.get("runC")
                    .map(|c| (run(&c["base"]), run(&c["withTests"]))),
                base_proof::Named {
                    run_a: failed_a.as_deref(),
                    run_b: failed_b.as_deref(),
                    red_new: red_new.as_deref(),
                },
                base_proof::HeadNamed {
                    base: failed_c1.as_deref(),
                    with_tests: failed_c2.as_deref(),
                },
                base_proof::ZeroTest {
                    ran_tests: v.get("runATests").and_then(Value::as_bool).unwrap_or(true),
                    build_differs: v
                        .get("buildDiffers")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                },
            )
            .to_json(),
            v["expect"],
            "{}",
            v["id"]
        );
    }
}

#[cfg(unix)]
fn scripted(body: &str) -> Scenario {
    use std::os::unix::fs::PermissionsExt;
    let mut s = Scenario::new("./check", true);
    write(&s.top, "check", &format!("#!/bin/sh\n{body}\n"));
    std::fs::set_permissions(s.top.join("check"), std::fs::Permissions::from_mode(0o755)).unwrap();
    support::commit(&s.top);
    s.base = support::git(&s.top, &["rev-parse", "HEAD"]);
    changes::record_base_at(&s.top, &s.state, &s.base).unwrap();
    s
}

#[cfg(unix)]
#[test]
fn base_tree_supports_read_only_git_commands() {
    let s = scripted(
        "set -e\ngit rev-parse HEAD\ngit ls-files | grep -qx 'tests/old.rs'\ngit diff --quiet -- src/lib.rs\nif test -f tests/new.rs; then exit 1; fi",
    );
    s.change();
    let proof = s.proof();
    assert_eq!(proof.evidence()["kind"], "no-test-report");
    for run in ["run-a", "run-b"] {
        let log =
            std::fs::read_to_string(s.state.join(format!("output/base-proof/{run}.log"))).unwrap();
        assert!(log.lines().any(|line| line == s.base), "{run}: {log}");
    }
}

#[cfg(unix)]
#[test]
fn overlay_updates_index_and_uses_fresh_git_metadata() {
    let s = scripted(
        "if test -f tests/new.rs; then\n  git config --get fixture.marker && exit 0\n  git ls-files --error-unmatch tests/new.rs >/dev/null 2>&1 || exit 0\n  git ls-files --error-unmatch tests/old.rs >/dev/null 2>&1 && exit 0\n  git diff --cached --name-only | grep -qx tests/new.rs || exit 0\n  exit 1\nfi\ngit config fixture.marker from-run-a",
    );
    s.change();
    support::git(&s.top, &["rm", "tests/old.rs"]);
    support::commit(&s.top);
    assert_eq!(s.proof().evidence()["kind"], "no-test-report");
}

#[cfg(unix)]
#[test]
fn test_git_ignores_checkout_and_inherited_configuration() {
    let mut s = scripted(
        "test \"$(git rev-parse --git-dir)\" = .git || exit 9\ntest -z \"${GIT_GRAFT_FILE+x}\" || exit 9\nif git config --get fixture.danger >/dev/null; then exit 9; fi\ngit diff HEAD -- src/lib.rs >/dev/null || exit 9\nif test -f tests/new.rs; then exit 1; fi",
    );
    write(&s.top, ".gitattributes", "*.rs filter=sentinel\n");
    support::commit(&s.top);
    s.base = support::git(&s.top, &["rev-parse", "HEAD"]);
    changes::record_base_at(&s.top, &s.state, &s.base).unwrap();
    s.change();
    let marker = s.state.join("executed");
    let global = s.state.join("global-config");
    std::fs::write(
        &global,
        format!(
            "[fixture]\n  danger = global\n[filter \"sentinel\"]\n  clean = touch {}\n",
            marker.display()
        ),
    )
    .unwrap();
    write(
        &s.top,
        ".adlc/config.json",
        &json!({"test":{"command":format!("GIT_CONFIG_GLOBAL='{}' GIT_COMMON_DIR='{}' GIT_GRAFT_FILE=synthetic-graft GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=fixture.danger GIT_CONFIG_VALUE_0=injected ./check", global.display(), s.top.join(".git").display())}}).to_string(),
    );
    support::commit(&s.top);
    support::git(&s.top, &["config", "fixture.danger", "checkout"]);
    support::git(
        &s.top,
        &[
            "config",
            "filter.sentinel.clean",
            &format!("touch {}", marker.display()),
        ],
    );
    s.proof();
    assert!(!marker.exists());
}

#[cfg(unix)]
#[test]
fn head_overlay_is_visible_to_git_test_selection() {
    let s = scripted(
        r#"set -e
printf 'head=%s\n' "$(git rev-parse HEAD)"
packed=$(git rev-parse --verify refs/remotes/upstream/team/branch)
loose=$(git rev-parse --verify refs/remotes/origin/main)
remote_head=$(git rev-parse --verify refs/remotes/origin/HEAD)
remote_head_target=$(git symbolic-ref --no-recurse refs/remotes/origin/HEAD)
alias_target=$(git symbolic-ref --no-recurse refs/remotes/origin/alias)
external=$(git rev-parse --verify refs/remotes/upstream/local)
external_alias=$(git symbolic-ref --no-recurse refs/remotes/upstream/alias-local)
pseudo=$(git rev-parse --verify refs/remotes/upstream/pseudo)
if git symbolic-ref -q refs/remotes/upstream/local >/dev/null; then exit 9; fi
if git symbolic-ref -q refs/remotes/upstream/pseudo >/dev/null; then exit 9; fi
byte_ref=$(printf 'refs/remotes/origin/odd-\377')
byte_oid=$(git rev-parse --verify "$byte_ref")
byte_target=$(git symbolic-ref --no-recurse refs/remotes/origin/byte-alias)
[ "$byte_target" = "$byte_ref" ] || exit 9
[ "$(git rev-parse --verify refs/remotes/origin/byte-alias)" = "$byte_oid" ] || exit 9
refs=$(git for-each-ref --format='%(refname)')
for reference in $refs; do
  case "$reference" in
    refs/remotes/*) ;;
    *) printf 'unexpected ref: %s\n' "$reference" >&2; exit 9 ;;
  esac
done
printf 'packed=%s\nloose=%s\nremote-head=%s\nremote-head-target=%s\nalias-target=%s\nexternal=%s\nexternal-alias=%s\npseudo=%s\nbyte-oid=%s\n' "$packed" "$loose" "$remote_head" "$remote_head_target" "$alias_target" "$external" "$external_alias" "$pseudo" "$byte_oid"
changed=$(git diff --cached --name-only refs/remotes/upstream/team/branch)
git update-ref -d refs/remotes/upstream/team/branch
git update-ref -d refs/remotes/origin/main
printf 'refs-checked\n'
if git ls-files --error-unmatch tests/extra.rs >/dev/null 2>&1; then
  printf '%s\n' "$changed" | grep -qx tests/extra.rs || exit 0
  exit 1
fi
if git ls-files --error-unmatch tests/new.rs >/dev/null 2>&1 && grep -q '{ 1 }' src/lib.rs; then exit 1; fi"#,
    );
    s.change();
    let head = support::git(&s.top, &["rev-parse", "HEAD"]);
    write(&s.top, "tests/extra.rs", "#[test] fn extra() {}\n");
    support::commit(&s.top);

    for reference in [
        "refs/remotes/upstream/team/branch",
        "refs/remotes/origin/main",
        "refs/heads/fixture-packed",
        "refs/tags/fixture-packed",
        "refs/adlc/fixture-packed",
        "refs/private/fixture-packed",
        "refs/notes/fixture-packed",
        "refs/stash",
    ] {
        support::git(&s.top, &["update-ref", reference, &s.base]);
    }
    support::git(&s.top, &["pack-refs", "--all"]);
    for reference in [
        "refs/remotes/origin/main",
        "refs/heads/fixture-loose",
        "refs/tags/fixture-loose",
        "refs/adlc/fixture-loose",
        "refs/private/fixture-loose",
        "refs/notes/fixture-loose",
    ] {
        support::git(&s.top, &["update-ref", reference, &head]);
    }
    support::git(
        &s.top,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/alias",
        ],
    );
    support::git(
        &s.top,
        &[
            "symbolic-ref",
            "refs/remotes/origin/alias",
            "refs/remotes/origin/main",
        ],
    );
    support::git(
        &s.top,
        &[
            "symbolic-ref",
            "refs/remotes/upstream/local",
            "refs/heads/fixture-loose",
        ],
    );
    support::git(
        &s.top,
        &[
            "symbolic-ref",
            "refs/remotes/upstream/alias-local",
            "refs/remotes/upstream/local",
        ],
    );
    support::git(&s.top, &["update-ref", "ORIG_HEAD", &head]);
    support::git(
        &s.top,
        &["symbolic-ref", "refs/remotes/upstream/pseudo", "ORIG_HEAD"],
    );
    {
        let path = s.top.join(".git/packed-refs");
        let mut packed = std::fs::read(&path).unwrap();
        let before = packed
            .windows(b"refs/remotes/upstream/team/branch".len())
            .position(|part| part == b"refs/remotes/upstream/team/branch")
            .unwrap();
        let start = packed[..before].iter().rposition(|b| *b == b'\n').unwrap() + 1;
        let mut entry = format!("{} refs/remotes/origin/odd-", s.base).into_bytes();
        entry.extend_from_slice(b"\xff\n");
        packed.splice(start..start, entry);
        std::fs::write(path, packed).unwrap();
    }
    {
        use std::os::unix::ffi::OsStrExt;
        let status = adlc_conformance::test_env::git()
            .args(["symbolic-ref", "refs/remotes/origin/byte-alias"])
            .arg(std::ffi::OsStr::from_bytes(b"refs/remotes/origin/odd-\xff"))
            .current_dir(&s.top)
            .status()
            .unwrap();
        assert!(status.success());
    }
    let packed = std::fs::read(s.top.join(".git/packed-refs")).unwrap();
    let entry = format!("{} refs/remotes/upstream/team/branch", s.base);
    assert!(
        packed
            .windows(entry.len())
            .any(|part| part == entry.as_bytes())
    );
    assert!(s.top.join(".git/refs/remotes/origin/main").is_file());

    // Each command deletes its copies, so the next export must restore them from the checkout.
    let proof = base_proof::check(&head_context(&s, &head, "request"), &s.base).unwrap();
    assert_eq!(proof.evidence()["runA"], 0);
    assert_eq!(proof.evidence()["runB"], 1);
    assert_eq!(proof.evidence()["runC"], json!({"base":0,"withTests":1}));
    for (run, commit) in [
        ("run-a", &s.base),
        ("run-b", &s.base),
        ("run-c1", &head),
        ("run-c2", &head),
    ] {
        let log =
            std::fs::read_to_string(s.state.join(format!("output/base-proof/{run}.log"))).unwrap();
        for line in [
            format!("head={commit}"),
            format!("packed={}", s.base),
            format!("loose={head}"),
            format!("remote-head={head}"),
            "remote-head-target=refs/remotes/origin/alias".to_owned(),
            "alias-target=refs/remotes/origin/main".to_owned(),
            format!("external={head}"),
            "external-alias=refs/remotes/upstream/local".to_owned(),
            format!("pseudo={head}"),
            format!("byte-oid={}", s.base),
            "refs-checked".to_owned(),
        ] {
            assert!(log.lines().any(|actual| actual == line), "{run}: {log}");
        }
    }
    assert_eq!(
        support::git(&s.top, &["rev-parse", "refs/remotes/upstream/team/branch"]),
        s.base
    );
    assert_eq!(
        support::git(&s.top, &["rev-parse", "refs/remotes/origin/HEAD"]),
        head
    );
}

#[cfg(unix)]
#[test]
fn base_command_failure_without_test_report_quotes_first_stderr_line() {
    // Unrecognized output is not proof that no test ran; known runner output uses the other refusal.
    for (name, before, cause, names_log) in [
        ("no test ran", "starting", "base-proof-no-test-ran", true),
        (
            "tests ran",
            "running 1 test",
            "base-proof-command-failed",
            false,
        ),
    ] {
        let s = scripted(&format!(
            "printf '{before}\\n'\nprintf 'missing synthetic tool\\nmore detail\\n' >&2\nexit 1"
        ));
        s.change();
        let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
        assert_eq!(error.cause, Some(cause), "{name}: {error}");
        if names_log {
            assert!(
                error.message.contains("no recognized test run"),
                "{name}: {error}"
            );
        }
        assert!(
            error.message.contains("missing synthetic tool"),
            "{name}: {error}"
        );
        assert!(!error.message.contains("more detail"), "{name}: {error}");
        assert_eq!(
            error.message.contains("output/base-proof/run-a.log"),
            names_log,
            "{name}: {error}"
        );
        assert!(!error.next.contains("ebase"), "{name}: {error}");
        assert!(!s.state.join("output/base-proof/run-b.log").exists());
    }
}

/// On a red base whose failed tests the log names, Run B runs. It proves the change only when
/// it fails each failed test of the base and one more named test.
#[cfg(unix)]
#[test]
fn red_base_proves_a_new_failure_against_the_base_failures() {
    let fail = |names: &str| {
        format!(
            "for name in {names}; do printf 'test %s ... FAILED\\n' \"$name\"; done\nprintf 'test result: FAILED. 0 passed; 1 failed\\n'\nexit 101"
        )
    };
    for (name, with_tests, proved) in [
        ("a new failure", fail("old added"), true),
        ("the same failures", fail("old"), false),
        ("a base failure passes", fail("added"), true),
        ("passes", "exit 0".to_owned(), false),
    ] {
        let s = scripted(&format!(
            "if test -f tests/new.rs; then\n{with_tests}\nfi\n{}",
            fail("old")
        ));
        s.change();
        let result = base_proof::check(&s.ctx(), &s.base);
        assert!(
            s.state.join("output/base-proof/run-b.log").exists(),
            "{name}"
        );
        let known = adlc_packs::base_failures::known_failure(&s.state, "", "old")
            .unwrap_or_else(|| panic!("{name}: Run A records its known base failure"));
        assert_eq!(known.step, "base-proof", "{name}");
        assert_eq!(known.log, "output/base-proof/run-a.log", "{name}");
        if proved {
            let evidence = result.unwrap().evidence();
            assert_eq!(evidence["kind"], "new-failure-on-red-base", "{name}");
            assert_eq!(evidence["baseFailures"], json!(["old"]), "{name}");
            assert_eq!(evidence["runA"], 101, "{name}");
            assert_eq!(evidence["runB"], 101, "{name}");
        } else {
            let error = result.unwrap_err();
            assert_eq!(error.cause, Some("base-proof-base-red"), "{name}: {error}");
            assert!(error.message.contains("`old`"), "{name}: {error}");
            assert!(
                error.message.contains("output/base-proof/run-a.log"),
                "{name}: {error}"
            );
            assert!(
                error
                    .message
                    .contains("No test run at HEAD changes this result."),
                "{name}: {error}"
            );
            assert!(
                error.next.contains("is not one of these"),
                "{name}: {error}"
            );
        }
    }
    // With test.knownBaseFailures set to ask, the earlier rule applies: Run B must name
    // the base failure too.
    let s = scripted(&format!(
        "if test -f tests/new.rs; then\n{}\nfi\n{}",
        fail("added"),
        fail("old")
    ));
    write(
        &s.top,
        ".adlc/config.json",
        &json!({"test":{"command":"./check","knownBaseFailures":"ask"}}).to_string(),
    );
    support::commit(&s.top);
    let mut s = s;
    s.base = support::git(&s.top, &["rev-parse", "HEAD"]);
    changes::record_base_at(&s.top, &s.state, &s.base).unwrap();
    s.change();
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert_eq!(error.cause, Some("base-proof-base-red"), "{error}");
    assert!(s.state.join("output/base-proof/run-b.log").exists());
    // The exported base check at test-first uses the same rule when the failed base test
    // is outside the change.
    let s = scripted(
        "if grep -q changed tests/new.rs 2>/dev/null; then\n  printf 'test added ... FAILED\\n'\nelse\n  printf 'test old ... FAILED\\n'\nfi\nprintf 'test result: FAILED. 0 passed; 1 failed\\n'\nexit 101",
    );
    write(
        &s.top,
        "tests/new.rs",
        "#[test]\nfn added() {\n    // changed\n}\n",
    );
    write(&s.top, "src/lib.rs", "pub fn answer() -> u32 { 2 }\n");
    support::commit(&s.top);
    let proof = steps::test_first_on_base(&s.ctx(), &s.base, &s.base, false)
        .unwrap()
        .expect("test-first red base proof");
    assert_eq!(proof.evidence()["kind"], "new-failure-on-red-base");
    assert_eq!(proof.evidence()["baseFailures"], json!(["old"]));
    assert!(adlc_packs::base_failures::known_failure(&s.state, "", "old").is_some());
    // A branch failure that also fails alone on the plain base keeps the refusal.
    let s = scripted(
        "if grep -q changed tests/new.rs 2>/dev/null; then\n  printf 'test added ... FAILED\\n'\nelse\n  printf 'test old ... FAILED\\n'\nfi\nprintf 'test result: FAILED. 0 passed; 1 failed\\n'\nexit 101",
    );
    write(&s.top, "tests/new.rs", "#[test]\nfn added() {}\n");
    support::commit(&s.top);
    let mut s = s;
    s.base = support::git(&s.top, &["rev-parse", "HEAD"]);
    changes::record_base_at(&s.top, &s.state, &s.base).unwrap();
    write(
        &s.top,
        "tests/new.rs",
        "#[test]\nfn added() {\n    // changed\n}\n",
    );
    write(&s.top, "src/lib.rs", "pub fn answer() -> u32 { 2 }\n");
    support::commit(&s.top);
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert_eq!(error.cause, Some("base-proof-base-red"), "{error}");
    assert!(error.message.contains("so it proves nothing"), "{error}");
    // A base log that names no failed test gives no proof, and Run B does not run.
    let s = scripted("printf 'test result: FAILED. 0 passed; 1 failed\\n'\nexit 101");
    s.change();
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert_eq!(error.cause, Some("base-proof-base-red"), "{error}");
    assert!(!s.state.join("output/base-proof/run-b.log").exists());
}

/// Before it calls the base red, `base-proof` reruns the failed tests of Run A alone and
/// then the whole command once more (contract §6, "`base-proof`: a red base"). Each row:
/// the case, the fake `cargo`, whether the recorded time makes the whole rerun not fit, and
/// whether the base becomes green.
#[cfg(unix)]
#[test]
fn red_base_reruns_failed_tests_before_calling_the_base_red() {
    use std::os::unix::fs::PermissionsExt;
    const COMMAND: &str = "./cargo test --offline --quiet";
    const NARROWED: &str = "./cargo test --offline --quiet --test old";
    const FAIL_ADDED: &str = "if [ -f tests/new.rs ]; then\n  printf 'test added ... FAILED\\n'\n  printf 'test result: FAILED. 0 passed; 1 failed\\n'\n  exit 101\nfi\n";
    let green = format!(
        "#!/bin/sh\n{FAIL_ADDED}case \" $* \" in\n  *' --exact '*) printf 'test old ... ok\\n'; exit 0 ;;\nesac\nif [ ! -e \"$CARGO_TARGET_DIR/flaky-once\" ]; then\n  mkdir -p \"$CARGO_TARGET_DIR\"\n  : > \"$CARGO_TARGET_DIR/flaky-once\"\n  printf 'test old ... FAILED\\n'\n  printf 'test result: FAILED. 0 passed; 1 failed\\n'\n  exit 101\nfi\nprintf 'test old ... ok\\n'\nexit 0\n"
    );
    let named_fails = "#!/bin/sh\nif [ -f tests/new.rs ]; then\n  printf 'test old ... FAILED\\n'\n  printf 'test result: FAILED. 0 passed; 1 failed\\n'\n  exit 101\nfi\nprintf 'test old ... FAILED\\n'\nprintf 'test result: FAILED. 0 passed; 1 failed\\n'\nexit 101\n".to_owned();
    let whole_fails = "#!/bin/sh\ncase \" $* \" in\n  *' --exact '*) printf 'test old ... ok\\n'; exit 0 ;;\nesac\nprintf 'test old ... FAILED\\n'\nprintf 'test result: FAILED. 0 passed; 1 failed\\n'\nexit 101\n".to_owned();
    for (case, script, over_budget, green_base) in [
        ("passes alone and whole rerun passes", &green, false, true),
        ("named test fails alone again", &named_fails, false, false),
        (
            "named test passes alone but whole rerun fails",
            &whole_fails,
            false,
            false,
        ),
        ("whole rerun does not fit the budget", &green, true, false),
    ] {
        let mut s = Scenario::new(COMMAND, true);
        write(&s.top, "cargo", script);
        std::fs::set_permissions(s.top.join("cargo"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        support::commit(&s.top);
        s.base = support::git(&s.top, &["rev-parse", "HEAD"]);
        changes::record_base_at(&s.top, &s.state, &s.base).unwrap();
        s.change();
        if over_budget {
            let whole = adlc_packs::test_targets::cargo_fewer_threads(
                NARROWED,
                adlc_packs::test_targets::fewer_test_threads(),
            );
            let times = json!({
                whole: {"ms": 9_000_000, "exit": 101, "at": 0}
            });
            std::fs::write(
                s.state.join(adlc_packs::command::running::TIMES_FILE),
                times.to_string(),
            )
            .unwrap();
        }
        let output = s.state.join("output/base-proof");
        let result = base_proof::check(&s.ctx(), &s.base);
        if green_base {
            let proof = result.unwrap().evidence();
            assert_eq!(proof["kind"], "test-report", "{case}: {proof}");
            assert_eq!(proof["runA"], 0, "{case}: {proof}");
            assert_eq!(proof["runB"], 101, "{case}: {proof}");
            for log in [
                "run-a.log",
                "run-a-rerun.log",
                "run-a-full.log",
                "run-b.log",
            ] {
                assert!(output.join(log).exists(), "{case}: {log}");
            }
            let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
            let bytes = steps::statement_flaky(&s.state, "base-proof", &tree)
                .unwrap()
                .expect("base-proof carries its flaky-test record");
            let record: adlc_evidence::FlakyEvidence = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(record.shape_problem(), None, "{case}: {record:?}");
            assert_eq!(record.step, "base-proof", "{case}");
            assert_eq!(record.tree, tree, "{case}");
            let [rerun] = record.reruns.as_slice() else {
                panic!("{case}: one flaky command: {record:?}");
            };
            assert_eq!(rerun.command, NARROWED, "{case}");
            assert_eq!(rerun.exit, 101, "{case}");
            assert_eq!(rerun.failed, ["old"], "{case}");
            let parts: Vec<&str> = rerun.rerun.split(" && ").collect();
            assert_eq!(parts.len(), 2, "{case}: {rerun:?}");
            assert!(
                parts.iter().all(|part| part.contains("--test old")),
                "{case}: {rerun:?}"
            );
            assert!(rerun.rerun.contains("--exact old"), "{case}: {rerun:?}");
            assert!(rerun.rerun.contains("--test-threads="), "{case}: {rerun:?}");
            assert!(rerun.first_log.contains("test old ... FAILED"), "{case}");
            assert!(rerun.rerun_log.contains("test old ... ok"), "{case}");
            let events = timings(&s.state);
            for id in ["run-a", "run-a-rerun", "run-a-full", "run-b"] {
                assert!(
                    has_timing(&events, "command", id),
                    "{case}: {id}: {events:?}"
                );
            }
            for id in ["run-a", "run-b"] {
                assert!(
                    has_timing(&events, "export", id),
                    "{case}: {id}: {events:?}"
                );
            }
        } else {
            let error = result.unwrap_err();
            assert_eq!(error.cause, Some("base-proof-base-red"), "{case}: {error}");
            assert!(error.message.contains("`old`"), "{case}: {error}");
            assert!(
                !s.state.join(steps::FLAKY_FILE).exists(),
                "{case}: a red base has no flaky record"
            );
            assert!(output.join("run-a-rerun.log").exists(), "{case}");
            assert_eq!(
                output.join("run-a-full.log").exists(),
                !over_budget && case.contains("whole rerun fails"),
                "{case}"
            );
            if over_budget {
                for part in [
                    "skipped the whole test command once more",
                    "its last run took 9000.0 s",
                    "step budget was left",
                ] {
                    assert!(error.message.contains(part), "{case}: {part}: {error}");
                }
                assert!(!output.join("run-b.log").exists(), "{case}");
            } else {
                assert!(output.join("run-b.log").exists(), "{case}");
                assert!(
                    error.message.contains("so it proves nothing"),
                    "{case}: {error}"
                );
            }
        }
    }
}

/// A jest failure of a test is a red base; a suite that fails to load is a failed command.
#[cfg(unix)]
#[test]
fn jest_reported_base_test_failure_is_red() {
    for (tests, cause) in [
        (
            "  ● example\\nTest Suites: 1 failed, 1 total\\nTests: 1 failed, 1 total",
            "base-proof-base-red",
        ),
        (
            "  Test suite failed to run\\nTest Suites: 1 failed, 1 total\\nTests: 0 total",
            "base-proof-command-failed",
        ),
    ] {
        let s = scripted(&format!(
            "printf 'FAIL tests/example.test.js\\n{tests}\\n' >&2\nexit 1"
        ));
        s.change();
        let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
        assert_eq!(error.cause, Some(cause), "{error}");
    }
}

#[cfg(unix)]
#[test]
fn base_command_failure_scrubs_known_environment_values() {
    let secret = ["synthetic", "unique", "value"].join("-");
    if std::env::var("ADLC_PROOF_SCRUB_CHILD").as_deref() == Ok("1") {
        let s = scripted("printf '%s\\n' \"$GITHUB_TOKEN\" >&2\nexit 1");
        s.change();
        let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
        assert!(!error.message.contains(&secret), "{error}");
        assert!(error.message.contains("[redacted]"), "{error}");
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "base_proof::base_command_failure_scrubs_known_environment_values",
            "--nocapture",
        ])
        .env("ADLC_PROOF_SCRUB_CHILD", "1")
        .env("GITHUB_TOKEN", &secret)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("running 1 test"),
        "the child ran no test"
    );
}

#[cfg(unix)]
#[test]
fn base_command_failure_scrubs_the_error_line() {
    let secret = ["gh", "p_", &"x".repeat(36)].concat();
    let s = scripted(&format!("printf '%s\\n' '{secret}' >&2\nexit 1"));
    s.change();
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert!(!error.message.contains(&secret), "{error}");
    assert!(error.message.contains("[redacted]"), "{error}");
}

#[cfg(unix)]
#[test]
fn test_first_base_tree_missing_ignored_tool_is_a_counted_failure() {
    let tool = "node_modules/typescript/bin/tsc";
    // A tool that fails before any test ran names its error; a failure after tests ran is a red base.
    for (name, before, cause) in [
        ("no test ran", "", "base-proof-no-test-ran"),
        (
            "tests ran",
            "printf 'running 1 test\\n'\n",
            "base-proof-base-red",
        ),
    ] {
        let s = scripted(&format!(
            "if test ! -f {tool}; then\n{before}printf \"Cannot find module '%s/{tool}'\\n\" \"$PWD\"\nexit 1\nfi"
        ));
        write(&s.top, ".git/info/exclude", "/node_modules/\n");
        write(&s.top, tool, "installed only in the checkout");
        s.change();
        let error = steps::test_first_on_base(&s.ctx(), &s.base, &s.base, false).unwrap_err();
        assert_eq!(error.code(), "not-ready", "{name}: {error}");
        assert_eq!(error.cause, Some(cause), "{name}: {error}");
        if cause == "base-proof-no-test-ran" {
            assert!(error.message.contains("Cannot find module"), "{error}");
            assert!(
                error.message.contains("output/test-first/run-a.log"),
                "{error}"
            );
            assert!(!error.next.contains("ebase"), "{error}");
        } else {
            assert!(
                error.message.contains("output/test-first/run-a.log"),
                "{error}"
            );
            assert!(
                error
                    .message
                    .contains("No test run at HEAD changes this result."),
                "{error}"
            );
        }
    }
}

#[test]
fn late_test_first_checks_inline_tests_after_the_build_boundary() {
    for (name, boundary_has_code, after_code, refused) in [
        ("build code before boundary", true, false, false),
        ("code after boundary", true, true, true),
    ] {
        let s = Scenario::new(CARGO, true);
        write(
            &s.top,
            "src/lib.rs",
            "pub fn answer() -> u32 { 1 }\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn old() {}\n}\n",
        );
        support::commit(&s.top);
        let base = support::git(&s.top, &["rev-parse", "HEAD"]);
        changes::record_base_at(&s.top, &s.state, &base).unwrap();
        if boundary_has_code {
            write(
                &s.top,
                "src/lib.rs",
                "pub fn answer() -> u32 { 2 }\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn old() {}\n}\n",
            );
            support::commit(&s.top);
        }
        let boundary = support::git(&s.top, &["rev-parse", "HEAD"]);
        let code = if after_code { 3 } else { 2 };
        write(
            &s.top,
            "src/lib.rs",
            &format!(
                "pub fn answer() -> u32 {{ {code} }}\n#[cfg(test)]\nmod tests {{\n    #[test]\n    fn added() {{ assert_eq!(super::answer(), 2); }}\n}}\n"
            ),
        );
        write(
            &s.top,
            "tests/new.rs",
            "#[test]\nfn added() { assert_eq!(synthetic_proof::answer(), 2); }\n",
        );
        support::commit(&s.top);
        let result = steps::test_first_on_base(&s.ctx(), &base, &boundary, false);
        if refused {
            let error = result.unwrap_err();
            assert_eq!(error.cause, Some("code-changed"), "{name}: {error}");
        } else {
            assert!(
                result.is_ok(),
                "{name}: {:?}",
                result.err().map(|error| error.message)
            );
        }
    }
}

#[cfg(unix)]
fn write_script(top: &Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let path = top.join(name);
    write(top, name, &format!("#!/bin/sh\n{body}\n"));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn logged_args(state: &Path, folder: &str, log: &str) -> String {
    let text = std::fs::read_to_string(state.join("output").join(folder).join(log)).unwrap();
    text.lines()
        .find_map(|line| line.strip_prefix("ARGS: "))
        .unwrap_or_else(|| panic!("{log} has no command arguments: {text}"))
        .trim()
        .to_owned()
}

/// A base with fake programs that log their arguments and fail when the branch's changed
/// test content is in the tree.
#[cfg(unix)]
fn fake_tool_scenario(
    base_files: &[(&str, &str)],
    command: &str,
    programs: &[(&str, &str)],
) -> Scenario {
    let mut s = Scenario::new(command, true);
    for (path, text) in base_files {
        write(&s.top, path, text);
    }
    write(
        &s.top,
        ".adlc/config.json",
        &json!({"test":{
            "command":command,
            "selection":"configured",
            "scopes":[{"paths":["**"],"command":command}]
        }})
        .to_string(),
    );
    for (name, script) in programs {
        write_script(&s.top, name, script);
    }
    support::commit(&s.top);
    s.base = support::git(&s.top, &["rev-parse", "HEAD"]);
    changes::record_base_at(&s.top, &s.state, &s.base).unwrap();
    s
}

#[cfg(unix)]
fn fake_cargo_scenario(base_files: &[(&str, &str)], command: &str, script: &str) -> Scenario {
    fake_tool_scenario(base_files, command, &[("cargo", script)])
}

#[cfg(unix)]
fn timings(state: &Path) -> Vec<Value> {
    std::fs::read_to_string(state.join("output/base-proof/timings.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[cfg(unix)]
fn has_timing(events: &[Value], event: &str, id: &str) -> bool {
    events
        .iter()
        .any(|entry| entry["event"] == event && entry["id"] == id && entry["ms"].as_u64().is_some())
}

const FAKE_CARGO_LOG: &str = "printf 'ARGS: %s\\n' \"$*\"\n";
const FAKE_CARGO_FAIL: &str = "echo 'running 1 test'\necho 'test changed ... FAILED'\necho 'test result: FAILED. 0 passed; 1 failed'\nexit 101\n";
const FAKE_CARGO_PASS: &str = "echo 'running 1 test'\necho 'test result: ok. 1 passed'\nexit 0\n";

/// `base-proof` narrows every command per file like `test-first`, in Run A and Run B.
/// Each row names the case, the base test layout, the branch change, and the narrowed
/// arguments both runs must log together with the configured command they must not run.
#[cfg(unix)]
#[test]
fn base_proof_narrows_each_command_per_file() {
    // Three changed test modules of one target run one command with their filters.
    let s = fake_cargo_scenario(
        &[
            ("tests/it/main.rs", "mod alpha;\nmod beta;\nmod gamma;\n"),
            ("tests/it/alpha.rs", "#[test]\nfn alpha() {}\n"),
            ("tests/it/beta.rs", "#[test]\nfn beta() {}\n"),
            ("tests/it/gamma.rs", "#[test]\nfn gamma() {}\n"),
        ],
        "./cargo test --offline --quiet -p synthetic-proof",
        &format!(
            "{FAKE_CARGO_LOG}if grep -Rq 'assert!(false)' tests/it; then\n{FAKE_CARGO_FAIL}else\n{FAKE_CARGO_PASS}fi"
        ),
    );
    for name in ["alpha", "beta", "gamma"] {
        write(
            &s.top,
            &format!("tests/it/{name}.rs"),
            "#[test]\nfn changed() { assert!(false); }\n",
        );
    }
    support::commit(&s.top);
    let proof = s.proof().evidence();
    assert_eq!(proof["kind"], "test-report");
    assert_eq!(proof["runA"], 0);
    assert_eq!(proof["runB"], 101);
    let expected = "test --offline --quiet -p synthetic-proof --test it -- alpha:: beta:: gamma::";
    for log in ["run-a.log", "run-b.log"] {
        assert_eq!(logged_args(&s.state, "base-proof", log), expected, "{log}");
    }
    assert_ne!(expected, "test --offline --quiet -p synthetic-proof");

    // The base lacks every changed test file: Run A runs the nearest existing test file as
    // its control, not the configured command, and Run B's failing new test proves it.
    let s = fake_cargo_scenario(
        &[],
        "./cargo test --offline --quiet",
        &format!(
            "{FAKE_CARGO_LOG}if [ -f tests/new.rs ]; then\n{FAKE_CARGO_FAIL}else\n{FAKE_CARGO_PASS}fi"
        ),
    );
    write(
        &s.top,
        "tests/new.rs",
        "#[test]\nfn added() { assert!(false); }\n",
    );
    support::commit(&s.top);
    let proof = s.proof().evidence();
    assert_eq!(proof["kind"], "test-report");
    assert_eq!(proof["runA"], 0);
    assert_eq!(proof["runB"], 101);
    assert_eq!(
        logged_args(&s.state, "base-proof", "run-a.log"),
        "test --offline --quiet --test old"
    );
    assert_eq!(
        logged_args(&s.state, "base-proof", "run-b.log"),
        "test --offline --quiet --test new"
    );
    assert_ne!(
        logged_args(&s.state, "base-proof", "run-a.log"),
        "test --offline --quiet"
    );

    // A changed `#[path]` helper runs its whole target in Run A and Run B.
    let s = fake_cargo_scenario(
        &[
            (
                "tests/it/main.rs",
                "#[path = \"../support/helper.rs\"]\nmod helper;\n#[test]\nfn one() { helper::value(); }\n",
            ),
            ("tests/support/helper.rs", "pub fn value() -> u32 { 1 }\n"),
        ],
        "./cargo test --offline --quiet",
        &format!(
            "{FAKE_CARGO_LOG}if grep -q synthetic_changed tests/support/helper.rs; then\n{FAKE_CARGO_FAIL}else\n{FAKE_CARGO_PASS}fi"
        ),
    );
    write(
        &s.top,
        "tests/support/helper.rs",
        "pub fn value() -> u32 { 2 } // synthetic_changed\n",
    );
    support::commit(&s.top);
    let proof = s.proof().evidence();
    assert_eq!(proof["kind"], "test-report");
    for log in ["run-a.log", "run-b.log"] {
        assert_eq!(
            logged_args(&s.state, "base-proof", log),
            "test --offline --quiet --test it",
            "{log}"
        );
    }

    // A changed library test module runs only its library module filter.
    let s = fake_cargo_scenario(
        &[
            ("src/lib.rs", "pub mod area;\n"),
            ("src/area/mod.rs", "#[cfg(test)]\nmod tests;\n"),
            ("src/area/tests.rs", "#[test]\nfn old() {}\n"),
        ],
        "./cargo test --offline --quiet",
        &format!(
            "{FAKE_CARGO_LOG}if grep -q 'assert!(false)' src/area/tests.rs; then\n{FAKE_CARGO_FAIL}else\n{FAKE_CARGO_PASS}fi"
        ),
    );
    write(
        &s.top,
        "src/area/tests.rs",
        "#[test]\nfn changed() { assert!(false); }\n",
    );
    support::commit(&s.top);
    let proof = s.proof().evidence();
    assert_eq!(proof["kind"], "test-report");
    for log in ["run-a.log", "run-b.log"] {
        assert_eq!(
            logged_args(&s.state, "base-proof", log),
            "test --offline --quiet --lib -- area::tests::",
            "{log}"
        );
    }

    // A file whose package ADLC cannot read keeps the configured command and records
    // why narrowing fell back.
    let s = fake_cargo_scenario(
        &[],
        "./cargo test --offline --quiet -p synthetic-proof",
        &format!(
            "{FAKE_CARGO_LOG}if [ -f sub/tests/new.rs ]; then\n{FAKE_CARGO_FAIL}else\n{FAKE_CARGO_PASS}fi"
        ),
    );
    write(&s.top, "sub/tests/new.rs", "#[test]\nfn added() {}\n");
    support::commit(&s.top);
    let (proof, trace) = adlc_packs::trace::recording(|| s.proof());
    let proof = proof.evidence();
    assert_eq!(proof["kind"], "test-report");
    assert!(
        trace
            .narrow_fallbacks
            .iter()
            .any(|reason| reason == "file-category"),
        "{:?}",
        trace.narrow_fallbacks
    );
    for log in ["run-a.log", "run-b.log"] {
        assert_eq!(
            logged_args(&s.state, "base-proof", log),
            "test --offline --quiet -p synthetic-proof",
            "{log}"
        );
    }

    // Mixed existing and new Cargo test modules: Run A keeps the new module selector.
    let s = fake_cargo_scenario(
        &[
            ("tests/it/main.rs", "mod old;\n"),
            ("tests/it/old.rs", "#[test]\nfn old() {}\n"),
        ],
        "./cargo test --offline --quiet",
        &format!(
            "{FAKE_CARGO_LOG}if [ -f tests/it/new.rs ]; then\n{FAKE_CARGO_FAIL}else\n{FAKE_CARGO_PASS}fi"
        ),
    );
    write(&s.top, "tests/it/main.rs", "mod old;\nmod new;\n");
    write(
        &s.top,
        "tests/it/new.rs",
        "#[test]\nfn added() { assert!(false); }\n",
    );
    support::commit(&s.top);
    let proof = s.proof().evidence();
    assert_eq!(proof["kind"], "test-report");
    for log in ["run-a.log", "run-b.log"] {
        assert_eq!(
            logged_args(&s.state, "base-proof", log),
            "test --offline --quiet --test it -- new::",
            "{log}"
        );
    }

    // Mixed existing module and new standalone target: Run A drops the absent target.
    let s = fake_cargo_scenario(
        &[
            ("tests/it/main.rs", "mod old;\n"),
            ("tests/it/old.rs", "#[test]\nfn old() {}\n"),
        ],
        "./cargo test --offline --quiet",
        &format!(
            "{FAKE_CARGO_LOG}if [ -f tests/fresh.rs ]; then\n{FAKE_CARGO_FAIL}else\n{FAKE_CARGO_PASS}fi"
        ),
    );
    write(
        &s.top,
        "tests/it/old.rs",
        "#[test]\nfn old() { /* changed */ }\n",
    );
    write(&s.top, "tests/fresh.rs", "#[test]\nfn fresh() {}\n");
    support::commit(&s.top);
    let proof = s.proof().evidence();
    assert_eq!(proof["kind"], "test-report");
    assert_eq!(
        logged_args(&s.state, "base-proof", "run-a.log"),
        "test --offline --quiet --test it -- old::"
    );
    assert_eq!(
        logged_args(&s.state, "base-proof", "run-b.log"),
        "test --offline --quiet --test fresh"
    );

    // Mixed existing module and new nextest module: Run A keeps the target, adds
    // --no-tests=pass, and never runs a filter without it.
    let nextest = |fail_overlay: bool| {
        format!(
            "printf 'ARGS: %s\\n' \"$*\"\nif [ -f tests/it/new.rs ]; then\n  echo 'running 1 test'\n  echo 'test new::added ... FAILED'\n  echo 'test result: FAILED. 0 passed; 1 failed'\n  exit 101\nfi\nif [ -f tests/fresh.rs ] && {fail_overlay}; then\n  echo 'running 1 test'\n  echo 'test fresh::added ... FAILED'\n  echo 'test result: FAILED. 0 passed; 1 failed'\n  exit 101\nfi\ncase \"$*\" in\n  *--no-tests=pass*)\n    echo 'Summary [0s] 0 tests run: 0 passed, 0 skipped'\n    exit 0;;\n  *'binary(=fresh)'*)\n    if [ ! -f tests/fresh.rs ]; then\n      echo \"error: operator didn't match any binary names\" >&2\n      exit 94\n    fi;;\n  *'test(/^new::/)'*)\n    echo 'error: no tests to run' >&2\n    exit 4;;\nesac\necho 'running 1 test'\necho 'test old::old ... ok'\necho 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\nexit 0\n"
        )
    };
    let s = fake_tool_scenario(
        &[
            ("tests/it/main.rs", "mod old;\n"),
            ("tests/it/old.rs", "#[test]\nfn old() {}\n"),
        ],
        "./cargo nextest run --offline",
        &[("cargo", &nextest(false))],
    );
    write(&s.top, "tests/it/main.rs", "mod old;\nmod new;\n");
    write(&s.top, "tests/it/new.rs", "#[test]\nfn added() {}\n");
    support::commit(&s.top);
    let proof = s.proof().evidence();
    assert_eq!(proof["kind"], "test-report");
    let run_a = logged_args(&s.state, "base-proof", "run-a.log");
    let run_b = logged_args(&s.state, "base-proof", "run-b.log");
    assert!(run_a.contains("--no-tests=pass"), "{run_a}");
    assert!(run_a.contains("test(/^new::/)"), "{run_a}");
    assert!(!run_b.contains("--no-tests=pass"), "{run_b}");
    assert_eq!(proof["runAControl"], "narrowed");
    assert_eq!(proof["runATests"], false);

    // Mixed existing target and new nextest binary: Run A drops the missing OR clause
    // instead of failing with exit 94.
    let s = fake_tool_scenario(
        &[
            ("tests/it/main.rs", "mod old;\n"),
            ("tests/it/old.rs", "#[test]\nfn old() {}\n"),
        ],
        "./cargo nextest run --offline",
        &[("cargo", &nextest(true))],
    );
    write(
        &s.top,
        "tests/it/old.rs",
        "#[test]\nfn old() { /* changed */ }\n",
    );
    write(&s.top, "tests/fresh.rs", "#[test]\nfn fresh() {}\n");
    support::commit(&s.top);
    let proof = s.proof().evidence();
    assert_eq!(proof["kind"], "test-report");
    let run_a = logged_args(&s.state, "base-proof", "run-a.log");
    let run_b = logged_args(&s.state, "base-proof", "run-b.log");
    assert!(!run_a.contains("binary(=fresh)"), "{run_a}");
    assert!(run_a.contains("binary(=it)"), "{run_a}");
    assert!(run_b.contains("binary(=fresh)"), "{run_b}");

    // All-new nextest test file: Run A runs the nearest existing module as its control.
    let mut s = fake_tool_scenario(
        &[
            ("tests/it/main.rs", "mod old;\n"),
            ("tests/it/old.rs", "#[test]\nfn old() {}\n"),
        ],
        "./cargo nextest run --offline",
        &[("cargo", &nextest(true))],
    );
    std::fs::remove_file(s.top.join("tests/old.rs")).unwrap();
    support::commit(&s.top);
    s.base = support::git(&s.top, &["rev-parse", "HEAD"]);
    changes::record_base_at(&s.top, &s.state, &s.base).unwrap();
    write(&s.top, "tests/fresh.rs", "#[test]\nfn fresh() {}\n");
    support::commit(&s.top);
    let proof = s.proof().evidence();
    assert_eq!(proof["kind"], "test-report");
    assert_eq!(proof["runAControl"], "runnable-control");
    let run_a = logged_args(&s.state, "base-proof", "run-a.log");
    let run_b = logged_args(&s.state, "base-proof", "run-b.log");
    assert!(
        run_a.contains("binary(=it)") && run_a.contains("test(/^old::/)"),
        "{run_a}"
    );
    assert!(run_b.contains("binary(=fresh)"), "{run_b}");

    // All-new Rust test with no existing test file in the package: Run A builds only.
    let mut s = fake_tool_scenario(
        &[],
        "./cargo test --offline --quiet",
        &[(
            "cargo",
            "printf 'ARGS: %s\\n' \"$*\"\ncase \"$*\" in\n  *--no-run*)\n    if [ -f tests/fresh.rs ]; then\n      echo 'error: could not compile synthetic (test \"fresh\")' >&2\n      exit 101\n    fi\n    echo 'Finished test profile'\n    exit 0;;\nesac\nif [ -f tests/fresh.rs ]; then\n  echo 'error: could not compile synthetic (test \"fresh\")' >&2\n  exit 101\nfi\necho 'running 0 tests'\necho 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\nexit 0\n",
        )],
    );
    std::fs::remove_file(s.top.join("tests/old.rs")).unwrap();
    support::commit(&s.top);
    s.base = support::git(&s.top, &["rev-parse", "HEAD"]);
    changes::record_base_at(&s.top, &s.state, &s.base).unwrap();
    write(&s.top, "tests/fresh.rs", "// invalid synthetic test\n");
    support::commit(&s.top);
    let proof = s.proof().evidence();
    assert_eq!(proof["kind"], "no-test-report");
    assert_eq!(proof["runATests"], false);
    assert_eq!(proof["runAControl"], "build-only");
    assert_eq!(
        logged_args(&s.state, "base-proof", "run-a.log"),
        "test --offline --quiet --no-run"
    );
    assert_eq!(
        logged_args(&s.state, "base-proof", "run-b.log"),
        "test --offline --quiet --test fresh"
    );
    assert_eq!(
        logged_args(&s.state, "base-proof", "run-a-build.log"),
        "test --offline --quiet --no-run"
    );
    assert_eq!(
        logged_args(&s.state, "base-proof", "run-b-build.log"),
        "test --offline --quiet --no-run"
    );
    let events = timings(&s.state);
    for id in [
        "run-a",
        "run-b",
        "run-a-build",
        "run-b-build",
        "run-a-build",
        "run-b",
    ] {
        assert!(has_timing(&events, "command", id), "{id}: {events:?}");
    }
    assert!(has_timing(&events, "export", "run-a"), "{events:?}");
    assert!(has_timing(&events, "export", "run-b"), "{events:?}");
    assert!(
        events
            .iter()
            .any(|entry| entry["event"] == "control" && entry["tier"] == "build-only"),
        "{events:?}"
    );

    // Zero-test Run A with a Run B failure that is not a build difference refuses.
    let s = fake_cargo_scenario(
        &[
            ("tests/it/main.rs", "mod old;\n"),
            ("tests/it/old.rs", "#[test]\nfn old() {}\n"),
        ],
        "./cargo test --offline --quiet",
        &format!(
            "{FAKE_CARGO_LOG}case \"$*\" in *--no-run*) echo finished; exit 0;; esac\nif [ -f tests/it/new.rs ]; then\n  echo 'fatal: synthetic startup failed' >&2\n  exit 1\nfi\necho 'running 0 tests'\necho 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\nexit 0"
        ),
    );
    write(&s.top, "tests/it/main.rs", "mod old;\nmod new;\n");
    write(&s.top, "tests/it/new.rs", "#[test]\nfn added() {}\n");
    support::commit(&s.top);
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert_eq!(error.cause, Some("base-proof-no-test-report"), "{error}");
    assert!(
        error.next.contains("control") && error.next.contains("existing test file"),
        "{error}"
    );

    // Vitest and Jest: mixed existing/new files and all-new files with a control.
    let vitest = "case \"$*\" in\n  *b.test.ts*)\n    printf ' RUN  v3.2.4 /synthetic\\n\\n Failed Tests 1\\n\\n FAIL  tests/b.test.ts > fails\\nAssertionError: unequal\\n\\n Test Files  1 failed (1)\\n      Tests  1 failed (1)\\n   Duration  1ms\\n'\n    printf 'ARGS: %s\\n' \"$*\"\n    exit 1;;\nesac\nprintf ' RUN  v3.2.4 /synthetic\\n\\n Test Files  1 passed (1)\\n      Tests  1 passed (1)\\n   Duration  1ms\\n'\nprintf 'ARGS: %s\\n' \"$*\"\nexit 0\n";
    let jest = "printf 'ARGS: %s\\n' \"$*\"\ncase \"$*\" in\n  *b.test.ts*)\n    printf 'FAIL tests/b.test.ts\\n  ● b fails\\n\\n    expect(received).toBe(expected)\\n\\nTest Suites: 1 failed, 1 total\\nTests:       1 failed, 1 total\\nSnapshots:   0 total\\nTime:        0.1 s\\nRan all test suites.\\n'\n    exit 1;;\nesac\nprintf 'PASS tests/a.test.ts\\nTest Suites: 1 passed, 1 total\\nTests:       1 passed, 1 total\\nSnapshots:   0 total\\nTime:        0.1 s\\nRan all test suites.\\n'\nexit 0\n";
    for (name, program, command) in [
        ("vitest", "vitest", "./vitest run"),
        ("jest", "jest", "./jest"),
    ] {
        let script = if program == "vitest" { vitest } else { jest };
        // Mixed: a.test.ts exists on the base and is edited; b.test.ts is new.
        let s = fake_tool_scenario(
            &[
                ("package.json", "{\"name\":\"synthetic\"}\n"),
                ("tests/a.test.ts", "test('a', () => {});\n"),
            ],
            command,
            &[(program, script)],
        );
        write(
            &s.top,
            "tests/a.test.ts",
            "test('a', () => { /* changed */ });\n",
        );
        write(&s.top, "tests/b.test.ts", "test('b', () => {});\n");
        support::commit(&s.top);
        let proof = s.proof().evidence();
        assert_eq!(proof["kind"], "test-report", "{name}: {proof}");
        assert_eq!(proof["runAControl"], "narrowed", "{name}");
        let a = logged_args(&s.state, "base-proof", "run-a.log");
        let b = logged_args(&s.state, "base-proof", "run-b.log");
        assert!(
            a.contains("tests/a.test.ts") && !a.contains("tests/b.test.ts"),
            "{name}: {a}"
        );
        assert!(
            b.contains("tests/a.test.ts") && b.contains("tests/b.test.ts"),
            "{name}: {b}"
        );

        // All-new: only b.test.ts changed, so Run A runs the existing a.test.ts as control.
        let s = fake_tool_scenario(
            &[
                ("package.json", "{\"name\":\"synthetic\"}\n"),
                ("tests/a.test.ts", "test('a', () => {});\n"),
            ],
            command,
            &[(program, script)],
        );
        write(&s.top, "tests/b.test.ts", "test('b', () => {});\n");
        support::commit(&s.top);
        let proof = s.proof().evidence();
        assert_eq!(proof["kind"], "test-report", "{name}: {proof}");
        assert_eq!(proof["runAControl"], "runnable-control", "{name}");
        let a = logged_args(&s.state, "base-proof", "run-a.log");
        let b = logged_args(&s.state, "base-proof", "run-b.log");
        assert!(
            a.contains("tests/a.test.ts") && !a.contains("tests/b.test.ts"),
            "{name}: {a}"
        );
        assert!(
            b.contains("tests/b.test.ts") && !b.contains("tests/a.test.ts"),
            "{name}: {b}"
        );
        let events = timings(&s.state);
        assert!(
            has_timing(&events, "command", "run-a"),
            "{name}: {events:?}"
        );
        assert!(
            has_timing(&events, "command", "run-b"),
            "{name}: {events:?}"
        );
        assert!(
            events
                .iter()
                .any(|entry| entry["event"] == "control" && entry["tier"] == "runnable-control"),
            "{name}: {events:?}"
        );
    }

    // All-new Vitest test with no existing test file: Run A runs the configured command and
    // records why narrowing fell back.
    let s = fake_tool_scenario(
        &[("package.json", "{\"name\":\"synthetic\"}\n")],
        "./vitest run",
        &[("vitest", vitest)],
    );
    write(&s.top, "tests/b.test.ts", "test('b', () => {});\n");
    support::commit(&s.top);
    let (proof, trace) = adlc_packs::trace::recording(|| s.proof());
    let proof = proof.evidence();
    assert_eq!(proof["kind"], "test-report");
    assert_eq!(proof["runAControl"], "configured");
    assert_eq!(logged_args(&s.state, "base-proof", "run-a.log"), "run");
    assert_eq!(
        logged_args(&s.state, "base-proof", "run-b.log"),
        "run tests/b.test.ts"
    );
    assert!(
        trace
            .narrow_fallbacks
            .iter()
            .any(|reason| reason == "base-lacks:tests/b.test.ts"),
        "{:?}",
        trace.narrow_fallbacks
    );

    // C1 resolves its commands against the recorded head tree, as Run A does at the base.
    let s = fake_cargo_scenario(
        &[],
        "./cargo test --offline --quiet",
        &format!(
            "{FAKE_CARGO_LOG}if [ -f tests/extra.rs ]; then\n{FAKE_CARGO_FAIL}else\n{FAKE_CARGO_PASS}fi"
        ),
    );
    write(&s.top, "tests/extra.rs", "#[test]\nfn extra() {}\n");
    support::commit(&s.top);
    let proof = base_proof::check(&head_context(&s, &s.base, "request"), &s.base)
        .unwrap()
        .evidence();
    assert_eq!(proof["kind"], "test-report");
    assert_eq!(proof["runC"], json!({"base":0,"withTests":101}));
    assert_eq!(
        logged_args(&s.state, "base-proof", "run-c1.log"),
        "test --offline --quiet --test old"
    );
    assert_eq!(
        logged_args(&s.state, "base-proof", "run-c2.log"),
        "test --offline --quiet --test extra"
    );
    let events = timings(&s.state);
    assert!(has_timing(&events, "export", "run-c1"), "{events:?}");
    assert!(has_timing(&events, "command", "run-c1"), "{events:?}");
    assert!(has_timing(&events, "command", "run-c2"), "{events:?}");

    // Negative rows: a nonzero Run A exit is never a pass.
    let cargo_fail =
        "printf 'ARGS: %s\\n' \"$*\"\necho 'error: no test target named `old`' >&2\nexit 101\n";
    let s = fake_tool_scenario(
        &[
            ("tests/it/main.rs", "mod old;\n"),
            ("tests/it/old.rs", "#[test]\nfn old() {}\n"),
        ],
        "./cargo test --offline --quiet",
        &[("cargo", cargo_fail)],
    );
    write(
        &s.top,
        "tests/it/old.rs",
        "#[test]\nfn old() { /* changed */ }\n",
    );
    support::commit(&s.top);
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert!(
        matches!(
            error.cause,
            Some("base-proof-command-failed" | "base-proof-no-test-ran")
        ),
        "{error}"
    );

    let nextest_fail = "printf 'ARGS: %s\\n' \"$*\"\necho 'error: no tests to run' >&2\nexit 4\n";
    let s = fake_tool_scenario(
        &[
            ("tests/it/main.rs", "mod old;\n"),
            ("tests/it/old.rs", "#[test]\nfn old() {}\n"),
        ],
        "./cargo nextest run --offline",
        &[("cargo", nextest_fail)],
    );
    write(
        &s.top,
        "tests/it/old.rs",
        "#[test]\nfn old() { /* changed */ }\n",
    );
    support::commit(&s.top);
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert_eq!(error.cause, Some("base-proof-no-test-ran"), "{error}");

    let vitest_fail = "printf 'ARGS: %s\\n' \"$*\"\nprintf ' RUN  v3.2.4 /synthetic\\n No test files found, exiting with code 1\\n'\nexit 1\n";
    let s = fake_tool_scenario(
        &[
            ("package.json", "{\"name\":\"synthetic\"}\n"),
            ("tests/a.test.ts", "test('a', () => {});\n"),
        ],
        "./vitest run",
        &[("vitest", vitest_fail)],
    );
    write(
        &s.top,
        "tests/a.test.ts",
        "test('a', () => { /* changed */ });\n",
    );
    support::commit(&s.top);
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert_eq!(error.cause, Some("base-proof-command-failed"), "{error}");
}

#[cfg(unix)]
#[test]
fn late_test_first_limits_both_runs_to_the_changed_tests() {
    let failing_script = |explain: &str| {
        format!(
            "printf 'ARGS: %s\\n' \"$*\"\nif grep -q 'assert!(false)' tests/it/old.rs; then\necho 'running 1 test'\necho '{explain}'\necho 'test result: FAILED. 0 passed; 1 failed'\nexit 101\nfi\necho 'running 1 test'\necho 'test result: ok. 1 passed'\nexit 0"
        )
    };
    for (name, command, script_name, script, expected, falls_back) in [
        (
            "a Cargo test module",
            "./cargo test",
            "cargo",
            failing_script("test old::missing ... FAILED"),
            "test --test it -- old::",
            false,
        ),
        (
            "a command the pack cannot limit",
            "./check",
            "check",
            failing_script("failed"),
            "",
            true,
        ),
    ] {
        let mut s = Scenario::new(command, true);
        write(&s.top, "tests/it/main.rs", "mod old;\n");
        write(&s.top, "tests/it/old.rs", "#[test]\nfn old() {}\n");
        write_script(&s.top, script_name, &script);
        support::commit(&s.top);
        s.base = support::git(&s.top, &["rev-parse", "HEAD"]);
        changes::record_base_at(&s.top, &s.state, &s.base).unwrap();
        write(
            &s.top,
            "tests/it/old.rs",
            "#[test]\nfn old() {\n    assert!(false);\n}\n",
        );
        support::commit(&s.top);
        let (result, trace) = adlc_packs::trace::recording(|| {
            steps::test_first_on_base(&s.ctx(), &s.base, &s.base, false)
        });
        assert!(
            result.is_ok(),
            "{name}: {:?}",
            result.err().map(|error| error.message)
        );
        for log in ["run-a.log", "run-b.log"] {
            assert_eq!(
                logged_args(&s.state, "test-first", log),
                expected,
                "{name}: {log}"
            );
        }
        assert_eq!(
            trace.causes.contains(&"test-narrow-fallback"),
            falls_back,
            "{name}: {:?}",
            trace.causes
        );
    }
}

#[cfg(unix)]
#[test]
fn base_proof_run_b_reads_a_changed_harness_at_the_run_base() {
    let mut s = Scenario::new("./cargo test", true);
    write(&s.top, "tests/it/main.rs", "mod old;\n");
    write(&s.top, "tests/it/old.rs", "#[test]\nfn old() {}\n");
    write_script(
        &s.top,
        "cargo",
        "printf 'ARGS: %s\\n' \"$*\"\nif grep -q 'assert!(false)' tests/it/old.rs; then\necho 'running 1 test'\necho 'test old::missing ... FAILED'\necho 'test result: FAILED. 0 passed; 1 failed'\nexit 101\nfi\necho 'running 1 test'\necho 'test result: ok. 1 passed'\nexit 0",
    );
    support::commit(&s.top);
    s.base = support::git(&s.top, &["rev-parse", "HEAD"]);
    changes::record_base_at(&s.top, &s.state, &s.base).unwrap();
    write(&s.top, "tests/it/main.rs", "mod old;\nmod new;\n");
    write(&s.top, "tests/it/new.rs", "#[test]\nfn new() {}\n");
    write(
        &s.top,
        "tests/it/old.rs",
        "#[test]\nfn old() {\n    assert!(false);\n}\n",
    );
    support::commit(&s.top);
    let proof = base_proof::check(&s.ctx(), &s.base).unwrap();
    assert_eq!(proof.evidence()["kind"], "test-report");
    assert_eq!(
        logged_args(&s.state, "base-proof", "run-a.log"),
        "test --test it -- new:: old::"
    );
    assert_eq!(
        logged_args(&s.state, "base-proof", "run-b.log"),
        "test --test it -- new:: old::"
    );
}

#[cfg(unix)]
#[test]
fn base_tree_stays_in_the_kept_folder_after_success_refusal_timeout_and_signal() {
    for (body, budget) in [
        (
            "if test -f tests/new.rs; then exit 1; fi",
            steps::STEP_BUDGET,
        ),
        ("exit 1", steps::STEP_BUDGET),
        ("sleep 2", Duration::from_secs(1)),
        ("kill -TERM $$", steps::STEP_BUDGET),
    ] {
        let timeout = body == "sleep 2";
        let marker_scratch = adlc_conformance::fixture::Scratch::temp("base-proof-tree-timeout");
        let marker = marker_scratch.path.join("started");
        let script_body = if timeout {
            format!("touch '{}'; exec sleep 2", marker.display())
        } else {
            body.to_owned()
        };
        let s = scripted(&format!(
            "printf 'tree=%s\\n' \"$PWD\"\ntest -d .git || exit 9\ncase \"$CARGO_TARGET_DIR\" in */base/build/rust) ;; *) exit 9;; esac\n{script_body}"
        ));
        s.change();
        // A timeout row reads the manual clock, whose budget starts at the command.
        let clock = timeout.then(adlc_base::clock::Manual::new);
        let _clock = clock.as_ref().map(adlc_base::clock::Manual::install);
        let _advance = clock
            .as_ref()
            .map(|clock| support::AdvanceAfter::new(clock, marker.clone(), budget));
        let mut ctx = s.ctx();
        ctx.deadline = adlc_base::clock::now() + budget;
        let result = base_proof::check(&ctx, &s.base);
        let log = std::fs::read_to_string(s.state.join("output/base-proof/run-a.log")).unwrap();
        let path = log
            .lines()
            .find_map(|line| line.strip_prefix("tree="))
            .unwrap();
        let tree = Path::new(path);
        assert!(tree.ends_with("base/tree"), "{path}");
        assert!(tree.exists(), "{path}");
        let kept = tree.parent().unwrap().parent().unwrap();
        let _ = std::fs::remove_dir_all(kept);
        assert_eq!(result.is_ok(), body.starts_with("if test"), "{result:?}");
    }
}

#[cfg(unix)]
#[test]
fn scopes_cover_the_merge_base_diff_and_are_recorded() {
    let mut s = scripted("if test -f tests/new.rs; then exit 1; fi");
    write(&s.top, ".adlc/config.json", &json!({"test":{
        "command":"unavailable-synthetic-command", "scopes":[{"paths":["src/**","tests/**"],"command":"./check"}]
    }}).to_string());
    // Keep the checked configuration at the base so the scope may be selected.
    support::commit(&s.top);
    s.base = support::git(&s.top, &["rev-parse", "HEAD"]);
    changes::record_base_at(&s.top, &s.state, &s.base).unwrap();
    s.change();
    let e = s.proof().evidence();
    assert_eq!(e["command"], "./check");
    assert_eq!(
        e["scope"],
        json!({"command":"./check","paths":["src/**","tests/**"]})
    );
}

#[cfg(unix)]
#[test]
fn several_scopes_run_in_turn_and_are_recorded() {
    // `./check b` fails once the new test is in the tree; `./check a` always passes.
    let mut s = scripted("if test \"$1\" = b && test -f tests/new.rs; then exit 1; fi");
    write(
        &s.top,
        ".adlc/config.json",
        &json!({"test":{
            "command":"unavailable-synthetic-command", "scopes":[
                {"paths":["src/**"],"command":"./check a"},
                {"paths":["tests/**"],"command":"./check b"}
            ]
        }})
        .to_string(),
    );
    // Keep the checked configuration at the base so the scopes may be selected.
    support::commit(&s.top);
    s.base = support::git(&s.top, &["rev-parse", "HEAD"]);
    changes::record_base_at(&s.top, &s.state, &s.base).unwrap();
    s.change();
    let e = s.proof().evidence();
    assert_eq!(e["command"], "./check a && ./check b");
    assert_eq!(
        e["scope"],
        json!({"scopes":[
            {"command":"./check a","paths":["src/**"]},
            {"command":"./check b","paths":["tests/**"]}
        ]})
    );
    assert_eq!(e["runA"], 0);
    assert_eq!(e["runB"], 1);
    let output = s.state.join("output/base-proof");
    for log in ["run-a.log", "run-a-2.log", "run-b.log", "run-b-2.log"] {
        assert!(output.join(log).exists(), "{log}");
    }
}

#[cfg(unix)]
#[test]
fn deleted_and_renamed_tests_are_overlaid() {
    let s = scripted("if test -f tests/old.rs; then exit 0; fi\nexit 1");
    support::git(&s.top, &["mv", "tests/old.rs", "tests/moved.rs"]);
    support::commit(&s.top);
    let e = s.proof().evidence();
    assert_eq!(e["testPaths"], json!(["tests/moved.rs", "tests/old.rs"]));
}

#[cfg(unix)]
#[test]
fn moved_test_file_rows() {
    let old_body = "#[test]\nfn old() { assert_eq!(synthetic_proof::answer(), 1); }\n";
    let compile_failure = |name: &str, file: &str| {
        format!(
            "if [ -f {file} ]; then\n  echo 'error: could not compile `synthetic-proof` (test `{name}`) due to 1 previous error' >&2\n  echo '  --> {file}:1:1' >&2\n  exit 101\nfi\n"
        )
    };
    const CARGO_PASS: &str = "echo 'running 1 test'\necho 'test old ... ok'\necho 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\nexit 0\n";

    // Pure move with unchanged tests: the old path passes on the base, so the moved file
    // is not proof and a run with no other changed test is refused as pass-on-base.
    let script = format!(
        "printf 'ARGS: %s\\n' \"$*\"\n{}{}",
        compile_failure("moved", "tests/moved.rs"),
        CARGO_PASS
    );
    let s = fake_cargo_scenario(
        &[("tests/old.rs", old_body)],
        "./cargo test --offline --quiet",
        &script,
    );
    support::git(&s.top, &["mv", "tests/old.rs", "tests/moved.rs"]);
    support::commit(&s.top);
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert_eq!(error.cause, Some("base-proof-passes-on-base"), "{error}");
    assert!(
        error
            .message
            .contains("`tests/moved.rs`: moved, passes on base, not proof"),
        "{error}"
    );
    assert!(
        error
            .next
            .starts_with("Strengthen the existing test in place"),
        "{error}"
    );
    assert_eq!(
        logged_args(&s.state, "base-proof", "run-a-move-1.log"),
        "test --offline --quiet --test old"
    );
    assert_eq!(
        logged_args(&s.state, "base-proof", "run-b.log"),
        "test --offline --quiet --test moved"
    );

    // Mixed: another changed test fails in Run B, so the run proves and the moved file is
    // labelled as moved, not proof.
    let script = format!(
        "printf 'ARGS: %s\\n' \"$*\"\nif [ -f tests/moved.rs ]; then\n  echo 'error: could not compile `synthetic-proof` (test `moved`) due to 1 previous error' >&2\n  echo '  --> tests/moved.rs:1:1' >&2\n  echo 'error: could not compile `synthetic-proof` (test `prove`) due to 1 previous error' >&2\n  echo '  --> tests/prove.rs:1:1' >&2\n  exit 101\nfi\n{CARGO_PASS}"
    );
    let s = fake_cargo_scenario(
        &[("tests/old.rs", old_body)],
        "./cargo test --offline --quiet",
        &script,
    );
    support::git(&s.top, &["mv", "tests/old.rs", "tests/moved.rs"]);
    write(
        &s.top,
        "tests/prove.rs",
        "#[test]\nfn added() { assert_eq!(synthetic_proof::answer(), 2); }\n",
    );
    support::commit(&s.top);
    let proof = s.proof().evidence();
    assert_eq!(proof["kind"], "no-test-report", "{proof}");
    let results = proof["baseResults"].as_array().unwrap();
    let moved = results
        .iter()
        .find(|entry| entry["path"] == "tests/moved.rs")
        .unwrap();
    assert_eq!(moved["result"], "passes", "{moved}");
    assert_eq!(
        moved["label"], "moved, passes on base, not proof",
        "{moved}"
    );
    assert_eq!(moved["runBFailure"], "build-failure", "{moved}");
    assert_eq!(
        moved["rename"],
        json!({"from": "tests/old.rs", "matched": 1}),
        "{moved}"
    );
    let prove = results
        .iter()
        .find(|entry| entry["path"] == "tests/prove.rs")
        .unwrap();
    assert_eq!(prove["runBFailure"], "build-failure", "{prove}");
    assert!(prove.get("label").is_none(), "{prove}");

    // A move plus one new test keeps today's build-failure proof with the rename note.
    let old_two = "#[test]\nfn old_one() { assert_eq!(synthetic_proof::answer(), 1); }\n#[test]\nfn old_two() { assert_eq!(synthetic_proof::answer(), 1); }\n";
    let script = format!(
        "printf 'ARGS: %s\\n' \"$*\"\n{}{}",
        compile_failure("moved", "tests/moved.rs"),
        CARGO_PASS
    );
    let s = fake_cargo_scenario(
        &[("tests/old.rs", old_two)],
        "./cargo test --offline --quiet",
        &script,
    );
    support::git(&s.top, &["mv", "tests/old.rs", "tests/moved.rs"]);
    write(
        &s.top,
        "tests/moved.rs",
        &format!("{old_two}#[test]\nfn added() {{ assert_eq!(synthetic_proof::answer(), 2); }}\n"),
    );
    support::commit(&s.top);
    let proof = s.proof().evidence();
    assert_eq!(proof["kind"], "no-test-report", "{proof}");
    let moved = proof["baseResults"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == "tests/moved.rs")
        .unwrap();
    assert_eq!(moved["result"], "unknown", "{moved}");
    assert_eq!(moved["runBFailure"], "build-failure", "{moved}");
    assert_eq!(
        moved["rename"],
        json!({"from": "tests/old.rs", "matched": 2}),
        "{moved}"
    );
    assert!(moved.get("label").is_none(), "{moved}");

    // The old path fails on the base when run again: today's build-failure proof stands with
    // the reason recorded.
    let marker = s.state.join("old-failed-marker");
    let script = format!(
        "printf 'ARGS: %s\\n' \"$*\"\nif [ -f tests/moved.rs ]; then\n  echo 'error: could not compile `synthetic-proof` (test `moved`) due to 1 previous error' >&2\n  echo '  --> tests/moved.rs:1:1' >&2\n  exit 101\nfi\nif [ -f '{}' ]; then\n  echo 'error: could not compile `synthetic-proof` (test `old`) due to 1 previous error' >&2\n  echo '  --> tests/old.rs:1:1' >&2\n  exit 101\nfi\ntouch '{}'\n{CARGO_PASS}",
        marker.display(),
        marker.display()
    );
    let s = fake_cargo_scenario(
        &[("tests/old.rs", old_body)],
        "./cargo test --offline --quiet",
        &script,
    );
    support::git(&s.top, &["mv", "tests/old.rs", "tests/moved.rs"]);
    support::commit(&s.top);
    let proof = s.proof().evidence();
    assert_eq!(proof["kind"], "no-test-report", "{proof}");
    let moved = proof["baseResults"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == "tests/moved.rs")
        .unwrap();
    assert_eq!(moved["result"], "unknown", "{moved}");
    assert_eq!(moved["runBFailure"], "build-failure", "{moved}");
    assert_eq!(
        moved["rename"],
        json!({"from": "tests/old.rs", "matched": 1, "reason": "old-path-failed"}),
        "{moved}"
    );

    // The old path fails on the base already: today's Run A refusal stands and names the
    // old path of the rename.
    let script = format!(
        "printf 'ARGS: %s\\n' \"$*\"\nif [ -f tests/old.rs ]; then\n  echo 'error: could not compile `synthetic-proof` (test `old`) due to 1 previous error' >&2\n  echo '  --> tests/old.rs:1:1' >&2\n  exit 101\nfi\n{CARGO_PASS}"
    );
    let s = fake_cargo_scenario(
        &[("tests/old.rs", old_body)],
        "./cargo test --offline --quiet",
        &script,
    );
    support::git(&s.top, &["mv", "tests/old.rs", "tests/moved.rs"]);
    support::commit(&s.top);
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert!(
        matches!(
            error.cause,
            Some("base-proof-no-test-ran" | "base-proof-command-failed")
        ),
        "{error}"
    );
    assert!(
        error
            .message
            .contains("`tests/old.rs`, which failed on the base (old-path-failed)"),
        "{error}"
    );

    // A runner that cannot run the old path keeps today's proof with the reason recorded.
    let script = format!(
        "printf 'ARGS: %s\\n' \"$*\"\n{}{}",
        compile_failure("moved", "tests/moved.rs"),
        CARGO_PASS
    );
    let s = fake_cargo_scenario(
        &[("tests/old.rs", old_body)],
        "./cargo test --offline --quiet -p other",
        &script,
    );
    support::git(&s.top, &["mv", "tests/old.rs", "tests/moved.rs"]);
    support::commit(&s.top);
    let proof = s.proof().evidence();
    assert_eq!(proof["kind"], "no-test-report", "{proof}");
    let moved = proof["baseResults"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == "tests/moved.rs")
        .unwrap();
    assert_eq!(
        moved["rename"],
        json!({"from": "tests/old.rs", "matched": 1, "reason": "old-path-unrunnable"}),
        "{moved}"
    );

    // A rename that git does not detect keeps today's behaviour and has no rename facts.
    let old_big = (0..4)
        .map(|index| {
            format!(
                "#[test]\nfn old_{index}() {{ assert_eq!(synthetic_proof::answer(), 1); /* {} */ }}\n",
                "x".repeat(80)
            )
        })
        .collect::<String>();
    let new_big = format!(
        "{}{}",
        old_big
            .lines()
            .take(3)
            .map(|line| format!("{line}\n"))
            .collect::<String>(),
        (0..8)
            .map(|index| {
                format!(
                    "#[test]\nfn added_{index}() {{ assert_eq!(other(), {index}); /* {} */ }}\n",
                    "y".repeat(120)
                )
            })
            .collect::<String>()
    );
    let script = format!(
        "printf 'ARGS: %s\\n' \"$*\"\n{}{}",
        compile_failure("moved", "tests/moved.rs"),
        CARGO_PASS
    );
    let s = fake_cargo_scenario(
        &[("tests/old.rs", &old_big)],
        "./cargo test --offline --quiet",
        &script,
    );
    support::git(&s.top, &["mv", "tests/old.rs", "tests/moved.rs"]);
    write(&s.top, "tests/moved.rs", &new_big);
    support::commit(&s.top);
    let proof = s.proof().evidence();
    assert_eq!(proof["kind"], "no-test-report", "{proof}");
    let moved = proof["baseResults"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == "tests/moved.rs")
        .unwrap();
    assert_eq!(moved["runBFailure"], "build-failure", "{moved}");
    assert!(moved.get("rename").is_none(), "{moved}");

    // Nextest: Run A and the old-path run narrow to the base binary, and Run B to the new one.
    let script = format!(
        "printf 'ARGS: %s\\n' \"$*\"\n{}{}",
        compile_failure("moved", "tests/moved.rs"),
        CARGO_PASS
    );
    let s = fake_tool_scenario(
        &[("tests/old.rs", old_body)],
        "./cargo nextest run --offline",
        &[("cargo", &script)],
    );
    support::git(&s.top, &["mv", "tests/old.rs", "tests/moved.rs"]);
    support::commit(&s.top);
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert_eq!(error.cause, Some("base-proof-passes-on-base"), "{error}");
    let old_args = logged_args(&s.state, "base-proof", "run-a-move-1.log");
    let run_b_args = logged_args(&s.state, "base-proof", "run-b.log");
    assert!(old_args.contains("binary(=old)"), "{old_args}");
    assert!(run_b_args.contains("binary(=moved)"), "{run_b_args}");

    // Nextest module: the old path is resolved against the base tree, where its module
    // declaration still exists, and runs the old module filter.
    let module_script = format!(
        "printf 'ARGS: %s\\n' \"$*\"\n{}{}",
        compile_failure("moved", "tests/it/moved.rs"),
        CARGO_PASS
    );
    let s = fake_tool_scenario(
        &[
            ("tests/it/main.rs", "mod old;\n"),
            ("tests/it/old.rs", old_body),
        ],
        "./cargo nextest run --offline",
        &[("cargo", &module_script)],
    );
    write(&s.top, "tests/it/main.rs", "mod moved;\n");
    support::git(&s.top, &["mv", "tests/it/old.rs", "tests/it/moved.rs"]);
    support::commit(&s.top);
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert_eq!(error.cause, Some("base-proof-passes-on-base"), "{error}");
    assert!(
        error
            .message
            .contains("`tests/it/moved.rs`: moved, passes on base, not proof"),
        "{error}"
    );
    let old_args = logged_args(&s.state, "base-proof", "run-a-move-1.log");
    assert!(old_args.contains("binary(=it)"), "{old_args}");
    assert!(old_args.contains("test(/^old::/)"), "{old_args}");

    // One JavaScript runner: Vitest narrows Run A and the old-path run to the base file.
    let vitest = |base_text: &str, moved_text: &str| {
        let script = "printf 'ARGS: %s\\n' \"$*\"\nif [ -f tests/b.test.ts ]; then\n  printf 'FAIL tests/b.test.ts [ tests/b.test.ts ]\\nError: Failed to resolve import \"../src/new\"\\n Test Files  1 failed (1)\\n      Tests  no tests\\n'\n  exit 1\nfi\nprintf ' RUN  v3.2.4 /synthetic\\n Test Files  1 passed (1)\\n      Tests  1 passed (1)\\n   Duration  1ms\\n'\nexit 0\n";
        let s = fake_tool_scenario(
            &[
                ("package.json", "{\"name\":\"synthetic\"}\n"),
                ("tests/a.test.ts", base_text),
            ],
            "./vitest run",
            &[("vitest", script)],
        );
        support::git(&s.top, &["mv", "tests/a.test.ts", "tests/b.test.ts"]);
        write(&s.top, "tests/b.test.ts", moved_text);
        support::commit(&s.top);
        (s,)
    };
    let (s,) = vitest(
        "test('old', () => { expect(answer()).toBe(1); });\n",
        "test('old', () => { expect(answer()).toBe(1); });\n",
    );
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert_eq!(error.cause, Some("base-proof-passes-on-base"), "{error}");
    assert!(
        error
            .message
            .contains("`tests/b.test.ts`: moved, passes on base, not proof"),
        "{error}"
    );
    assert_eq!(
        logged_args(&s.state, "base-proof", "run-a-move-1.log"),
        "run tests/a.test.ts"
    );
    assert_eq!(
        logged_args(&s.state, "base-proof", "run-b.log"),
        "run tests/b.test.ts"
    );
}

#[cfg(unix)]
#[test]
fn uncommitted_test_content_cannot_be_frozen_as_the_proved_commit() {
    let s = scripted("if test -f tests/new.rs; then exit 1; fi");
    s.change();
    write(&s.top, "tests/new.rs", "// Not the proved test\n");
    s.refused("committed");
}

#[cfg(unix)]
#[test]
fn command_cannot_change_base_sources_between_runs() {
    let s = scripted("printf 'changed\\n' > src/lib.rs\nif test -f tests/new.rs; then exit 1; fi");
    s.change();
    s.refused("changed");
}

#[cfg(unix)]
#[test]
fn evidence_caps_paths_and_never_includes_raw_output() {
    let s = scripted("echo synthetic-private-output\nif test -f tests/new.rs; then exit 1; fi");
    s.change();
    for index in 0..205 {
        write(
            &s.top,
            &format!("tests/many-{index:03}.rs"),
            "// Synthetic test\n",
        );
    }
    support::commit(&s.top);
    let e = s.proof().evidence();
    assert_eq!(e["testPaths"].as_array().unwrap().len(), 200);
    assert_eq!(e["testPathCount"], 206);
    assert!(!e.to_string().contains("synthetic-private-output"));
    assert!(
        std::fs::read_to_string(s.state.join("output/base-proof/run-b.log"))
            .unwrap()
            .contains("synthetic-private-output")
    );
}

#[cfg(unix)]
#[test]
fn lfs_stays_a_pointer_and_submodules_stay_empty() {
    let mut s = scripted(
        "test -d modules/child || exit 9\ntest ! -e modules/child/.git || exit 9\ntest -z \"$(ls -A modules/child)\" || exit 9\ngrep -q '^version https://git-lfs.github.com/spec/v1$' asset.bin || exit 9\nif test -f tests/new.rs; then exit 1; fi",
    );
    write(
        &s.top,
        ".gitattributes",
        "asset.bin filter=lfs diff=lfs merge=lfs -text\n",
    );
    write(
        &s.top,
        "asset.bin",
        &format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 12\n",
            "0".repeat(64)
        ),
    );
    support::commit(&s.top);
    std::fs::create_dir_all(s.top.join("modules/child")).unwrap();
    support::git(
        &s.top,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{},modules/child", s.base),
        ],
    );
    support::commit(&s.top);
    s.base = support::git(&s.top, &["rev-parse", "HEAD"]);
    changes::record_base_at(&s.top, &s.state, &s.base).unwrap();
    s.change();
    assert_eq!(s.proof().evidence()["kind"], "no-test-report");
}

#[cfg(unix)]
#[test]
fn proof_command_credentials_are_scrubbed() {
    let mut s = scripted("if test -f tests/new.rs; then exit 1; fi");
    let secret = ["gh", "p_", &"x".repeat(36)].concat();
    // The run reads its config at the run base, so the base holds the command.
    write(
        &s.top,
        ".adlc/config.json",
        &json!({"test":{"command":format!("PROOF_TOKEN={secret} ./check")}}).to_string(),
    );
    support::commit(&s.top);
    s.base = support::git(&s.top, &["rev-parse", "HEAD"]);
    changes::record_base_at(&s.top, &s.state, &s.base).unwrap();
    s.change();
    let evidence = s.proof().evidence().to_string();
    assert!(!evidence.contains(&secret));
    assert!(evidence.contains("[redacted]"));
}

#[cfg(unix)]
#[cfg(unix)]
#[test]
fn run_b_does_not_see_files_run_a_left_behind() {
    let s = scripted("test ! -e .state/marker || exit 1\nmkdir -p .state\ntouch .state/marker");
    write(&s.top, "tests/new.rs", "#[test]\nfn added() {}\n");
    support::commit(&s.top);
    s.refused("The tests pass on the base, so they prove nothing.");
}

#[cfg(unix)]
#[test]
fn unremovable_run_a_folder_does_not_refuse_the_proof() {
    use std::os::unix::fs::PermissionsExt;

    let s = scripted(
        "printf 'tree=%s\\n' \"$PWD\"\nif test -f tests/new.rs; then exit 1; fi; mkdir -p fixture/inner; touch fixture/inner/f; chmod 555 fixture/inner",
    );
    s.change();
    let result = base_proof::check(&s.ctx(), &s.base);
    let log = std::fs::read_to_string(s.state.join("output/base-proof/run-a.log")).unwrap();
    let tree = Path::new(
        log.lines()
            .find_map(|line| line.strip_prefix("tree="))
            .unwrap(),
    );
    // Clean up before asserting, including when the regression refuses Run B.
    let inner = tree.join("fixture/inner");
    if inner.exists() {
        std::fs::set_permissions(inner, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let temp = tree.parent().unwrap();
    if temp.exists() {
        std::fs::remove_dir_all(temp).unwrap();
    }
    let proof = result.expect("Run A cleanup must not refuse a valid proof");
    assert_eq!(proof.evidence()["runA"], 0);
    assert_eq!(proof.evidence()["runB"], 1);
    assert_eq!(proof.evidence()["kind"], "no-test-report");
    assert!(!temp.exists());
}

#[cfg(unix)]
#[test]
fn deleting_the_only_changed_test_is_refused_before_running() {
    let s = scripted("test -f tests/old.rs");
    support::git(&s.top, &["rm", "tests/old.rs"]);
    support::commit(&s.top);
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert_eq!(
        error.next,
        "Dispatch the builder with the repair brief to write a repair test, commit it, then call done."
    );
    assert!(!s.state.join("output/base-proof").exists());
}

#[cfg(unix)]
#[test]
fn base_tree_folder_is_private() {
    let s = scripted(
        "mode=$(stat -f %Lp . 2>/dev/null) || mode=$(stat -c %a .)\ntest \"$mode\" = 700 || exit 9\nif test -f tests/new.rs; then exit 1; fi",
    );
    s.change();
    s.proof();
}

#[cfg(unix)]
fn head_context<'a>(s: &'a Scenario, head: &str, source: &str) -> Ctx<'a> {
    let mut ctx = s.ctx();
    ctx.retroactive = Some(steps::Retroactive {
        head: head.into(),
        intent_source: source.into(),
        extra_work: true,
        repair_tests: Vec::new(),
        repair_edits: Vec::new(),
        preserved_behaviour: false,
    });
    ctx
}

/// Tests added after the recorded head that pass there: with planned extra work they prove
/// nothing about it, so Run C refuses them. Without it they check the commits, as a restart
/// would count them, so Run A and Run B decide alone.
#[cfg(unix)]
#[test]
fn tests_that_pass_at_head_are_refused_only_for_extra_work() {
    for extra_work in [true, false] {
        let s = scripted(
            "if grep -q 'answer(), 2' tests/new.rs 2>/dev/null && grep -q '{ 1 }' src/lib.rs; then exit 1; fi",
        );
        s.change();
        let head = support::git(&s.top, &["rev-parse", "HEAD"]);
        write(&s.top, "tests/extra.rs", "#[test] fn hollow() {}\n");
        support::commit(&s.top);
        let mut ctx = head_context(&s, &head, "request");
        ctx.retroactive.as_mut().unwrap().extra_work = extra_work;
        ctx.tests_required = true;
        ctx.config_only_no_test = true; // Even a stale flag cannot suppress Run C.
        let result = base_proof::check(&ctx, &s.base);
        let ran_c = s.state.join("output/base-proof/run-c1.log").exists();
        if extra_work {
            let err = result.unwrap_err();
            assert_eq!(err.code(), "base-proof-passes-at-head");
            assert!(err.message.contains("These new tests already pass"));
            assert!(ran_c && s.state.join("output/base-proof/run-c2.log").exists());
        } else {
            let proof = result.unwrap().evidence();
            assert!(proof["runC"].is_null(), "{proof}");
            assert_eq!(proof["runA"], 0);
            assert_ne!(proof["runB"], 0);
            assert!(!ran_c);
        }
    }
}

#[cfg(unix)]
#[test]
fn extra_work_tests_that_fail_at_head_are_accepted() {
    let s = scripted(
        "if test -f tests/extra.rs; then exit 1; fi\nif test -f tests/new.rs && grep -q '{ 1 }' src/lib.rs; then exit 1; fi",
    );
    s.change();
    let head = support::git(&s.top, &["rev-parse", "HEAD"]);
    write(&s.top, "tests/extra.rs", "#[test] fn extra() {}\n");
    support::commit(&s.top);
    let proof = base_proof::check(&head_context(&s, &head, "request"), &s.base).unwrap();
    assert_eq!(proof.evidence()["runC"], json!({"base":0,"withTests":1}));
    assert!(!s.top.join("target").exists());
}

#[cfg(unix)]
#[test]
fn head_run_timeout_is_not_proof() {
    let marker_scratch = adlc_conformance::fixture::Scratch::temp("base-proof-head-timeout");
    let marker = marker_scratch.path.join("started");
    let s = scripted(&format!(
        "if grep -q '{{ 2 }}' src/lib.rs; then touch '{}'; sleep 8; exit 1; fi\nif test -f tests/new.rs; then exit 1; fi",
        marker.display()
    ));
    s.change();
    let head = support::git(&s.top, &["rev-parse", "HEAD"]);
    write(&s.top, "tests/extra.rs", "#[test] fn extra() {}\n");
    support::commit(&s.top);
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let _advance = support::AdvanceAfter::new(&clock, marker.clone(), Duration::from_secs(5));
    let mut ctx = head_context(&s, &head, "request");
    ctx.deadline = adlc_base::clock::now() + Duration::from_secs(5);
    let err = base_proof::check(&ctx, &s.base).unwrap_err();
    assert!(err.message.contains("timed out"), "{err}");
    assert!(s.state.join("output/base-proof/run-c1.log").exists());
}

#[cfg(unix)]
#[test]
fn head_run_signal_is_not_proof() {
    let s = scripted(
        "if grep -q '{ 2 }' src/lib.rs; then kill -TERM $$; fi\nif test -f tests/new.rs; then exit 1; fi",
    );
    s.change();
    let head = support::git(&s.top, &["rev-parse", "HEAD"]);
    write(&s.top, "tests/extra.rs", "#[test] fn extra() {}\n");
    support::commit(&s.top);
    let err = base_proof::check(&head_context(&s, &head, "request"), &s.base).unwrap_err();
    assert!(err.message.contains("signal"), "{err}");
}

#[cfg(unix)]
#[test]
fn red_commits_refuse_head_proof_with_next_action() {
    let refused = scripted("if test -f tests/new.rs; then exit 1; fi");
    refused.change();
    let head = support::git(&refused.top, &["rev-parse", "HEAD"]);
    write(
        &refused.top,
        "tests/extra.rs",
        "#[test] fn hollow() { assert!(true); }\n",
    );
    support::commit(&refused.top);
    let err =
        base_proof::check(&head_context(&refused, &head, "request"), &refused.base).unwrap_err();
    assert_eq!(err.code(), "base-proof-red-at-head");
    assert_eq!(
        err.message,
        "The commits' own tests fail at their head, so a new test's failure cannot be told apart from theirs."
    );
    assert_eq!(
        err.next,
        "Make the commits' tests pass, commit, then ask the owner to stop this run with the `confirm` action, kind `stop`, and start again, or drop the request's extra work."
    );
    assert!(refused.state.join("output/base-proof/run-c1.log").exists());
    assert!(!refused.state.join("output/base-proof/run-c2.log").exists());

    // A named head failure is recorded and the run goes on when C2 fails a new named test.
    let named = scripted(
        "if test -f tests/new.rs && ! test -f tests/extra.rs; then\n  echo 'test old ... FAILED'\n  exit 1\nfi\nif test -f tests/extra.rs; then\n  echo 'test old ... FAILED'\n  echo 'test extra ... FAILED'\n  exit 1\nfi",
    );
    named.change();
    let head = support::git(&named.top, &["rev-parse", "HEAD"]);
    write(
        &named.top,
        "tests/extra.rs",
        "#[test] fn hollow() { assert!(true); }\n",
    );
    support::commit(&named.top);
    let proof = base_proof::check(&head_context(&named, &head, "request"), &named.base).unwrap();
    assert_eq!(proof.evidence()["headFailures"], json!(["old"]));
    assert!(
        proof.evidence()["headFailureLog"]
            .as_str()
            .is_some_and(|log| log.ends_with("output/base-proof/run-c1.log")),
        "{}",
        proof.evidence()
    );
    let (recorded_head, names, log) =
        adlc_packs::head_failures::summary(&named.state).expect("head failure record");
    assert_eq!(recorded_head, head);
    assert_eq!(names, ["old"]);
    assert!(log.ends_with("output/base-proof/run-c1.log"), "{log}");
    assert!(named.state.join("output/base-proof/run-c1.log").exists());
    assert!(named.state.join("output/base-proof/run-c2.log").exists());

    // A new test that fails only together with the head failure is no proof, and the next
    // action does not send the owner to start again.
    let together = scripted(
        "if test -f tests/new.rs && ! test -f tests/extra.rs; then\n  echo 'test old ... FAILED'\n  exit 1\nfi\nif test -f tests/extra.rs; then\n  echo 'test old ... FAILED'\n  exit 1\nfi",
    );
    together.change();
    let head = support::git(&together.top, &["rev-parse", "HEAD"]);
    write(
        &together.top,
        "tests/extra.rs",
        "#[test] fn hollow() { assert!(true); }\n",
    );
    support::commit(&together.top);
    let err =
        base_proof::check(&head_context(&together, &head, "request"), &together.base).unwrap_err();
    assert_eq!(err.code(), "base-proof-red-at-head");
    assert!(
        err.message.contains("Head failures: `old`")
            && err.message.contains("output/base-proof/run-c1.log"),
        "{err}"
    );
    assert!(
        err.next.contains("Make each new test fail on its own")
            && !err.next.contains("start again")
            && !err.next.contains("stop this run"),
        "{err}"
    );
    let (_, names, _) =
        adlc_packs::head_failures::summary(&together.state).expect("head failure record");
    assert_eq!(names, ["old"]);
}

#[cfg(unix)]
#[test]
fn head_run_is_not_used_for_other_intent_sources() {
    for source in ["commits", "pull-request", "answer"] {
        let s = scripted("if test -f tests/new.rs; then exit 1; fi");
        s.change();
        let head = support::git(&s.top, &["rev-parse", "HEAD"]);
        write(&s.top, "tests/extra.rs", "#[test] fn extra() {}\n");
        support::commit(&s.top);
        base_proof::check(&head_context(&s, &head, source), &s.base).unwrap();
        assert!(!s.state.join("output/base-proof/run-c1.log").exists());
        assert!(!s.state.join("output/base-proof/run-c2.log").exists());
    }
}

/// A TypeScript package whose dependencies are installed, and ignored, only in the checkout.
#[cfg(unix)]
fn typescript(body: &str) -> Scenario {
    let mut s = scripted(body);
    write(&s.top, ".gitignore", "/target\nnode_modules/\n");
    write(&s.top, "package.json", "{\"name\":\"synthetic-proof\"}\n");
    write(
        &s.top,
        "packages/lib/package.json",
        "{\"name\":\"@synthetic/lib\"}\n",
    );
    write(&s.top, "packages/lib/index.ts", "export const lib = 1;\n");
    support::commit(&s.top);
    s.base = support::git(&s.top, &["rev-parse", "HEAD"]);
    changes::record_base_at(&s.top, &s.state, &s.base).unwrap();
    s
}

#[cfg(unix)]
fn install(top: &Path) {
    write(top, "node_modules/dep/index.js", "module.exports = 1;\n");
    write(top, "node_modules/.vite/cache.txt", "stale\n");
    write(top, "node_modules/dep/.cache/y", "stale\n");
    std::fs::create_dir_all(top.join("node_modules/.bin")).unwrap();
    std::fs::create_dir_all(top.join("node_modules/@synthetic")).unwrap();
    std::os::unix::fs::symlink("../dep/index.js", top.join("node_modules/.bin/dep")).unwrap();
    std::os::unix::fs::symlink(
        "../../packages/lib",
        top.join("node_modules/@synthetic/lib"),
    )
    .unwrap();
    write(top, "packages/lib/node_modules/inner/index.js", "inner\n");
}

#[cfg(unix)]
fn typescript_change(top: &Path) {
    write(
        top,
        "src/answer.test.ts",
        "import { expect, test } from 'vitest';\ntest('answer', () => expect(2).toBe(2));\n",
    );
    support::commit(top);
}

#[cfg(unix)]
#[test]
fn typescript_base_proof_uses_a_copy_of_installed_dependencies() {
    let s = typescript(
        "set -e\ntest ! -e node_modules/.vite\ntest ! -e node_modules/dep/.cache\ntest -f node_modules/dep/index.js\ntest \"$(readlink node_modules/.bin/dep)\" = ../dep/index.js\ntest -f node_modules/.bin/dep\ntest -f node_modules/@synthetic/lib/index.ts\ntest -f packages/lib/node_modules/inner/index.js\ntest \"$(readlink node_modules/example/bin/tool)\" = ../lib/tool\ntest \"$(readlink node_modules/example/bin/alias)\" = ../lib/tool\ntest \"$(readlink node_modules/inner)\" = ../packages/lib/node_modules/inner/index.js\ntest \"$(readlink packages/lib/node_modules/dep)\" = ../../../node_modules/dep\ntest -f node_modules/inner\ntest -f packages/lib/node_modules/dep/index.js\nif test -f src/answer.test.ts; then\n  test \"$(cat node_modules/example/bin/tool)\" = tool || exit 0\n  test \"$(cat node_modules/.cache/results)\" = run-a || exit 0\n  exit 1\nfi\ntest \"$(cat node_modules/example/bin/alias)\" = tool\nmkdir node_modules/.cache\necho run-a > node_modules/.cache/results\necho changed > node_modules/dep/index.js\necho changed > node_modules/example/bin/tool",
    );
    install(&s.top);
    // Absolute links into the checkout, also through another name for it and
    // across dependency folders, become relative links in the export.
    let alias = support::scratch("base-proof-alias");
    std::fs::remove_dir_all(&*alias).unwrap();
    std::os::unix::fs::symlink(&*s.top, &*alias).unwrap();
    write(&s.top, "node_modules/example/lib/tool", "tool\n");
    std::fs::create_dir_all(s.top.join("node_modules/example/bin")).unwrap();
    for (link, root, target) in [
        (
            "node_modules/example/bin/tool",
            &s.top,
            "node_modules/example/lib/tool",
        ),
        (
            "node_modules/example/bin/alias",
            &alias,
            "node_modules/example/lib/tool",
        ),
        (
            "node_modules/inner",
            &s.top,
            "packages/lib/node_modules/inner/index.js",
        ),
        ("packages/lib/node_modules/dep", &s.top, "node_modules/dep"),
    ] {
        std::os::unix::fs::symlink(root.join(target), s.top.join(link)).unwrap();
    }
    typescript_change(&s.top);
    let proof = s.proof();
    assert_eq!(proof.evidence()["kind"], "no-test-report");
    assert_eq!(proof.evidence()["testPaths"], json!(["src/answer.test.ts"]));
    assert!(!s.top.join("node_modules/.cache").exists());
    for (path, text) in [
        ("node_modules/dep/index.js", "module.exports = 1;\n"),
        ("node_modules/example/lib/tool", "tool\n"),
    ] {
        assert_eq!(std::fs::read_to_string(s.top.join(path)).unwrap(), text);
    }
    assert!(
        std::fs::read_link(s.top.join("node_modules/example/bin/tool"))
            .unwrap()
            .is_absolute()
    );
}

#[cfg(unix)]
#[test]
fn a_test_file_the_command_does_not_collect_is_refused_before_any_export() {
    let s = Scenario::new("npx vitest run --affected", true);
    write(&s.top, "src/__tests__/x.stories.ts", "export default {};\n");
    support::commit(&s.top);
    let packet = base_proof::proof_command(&s.top, &s.state).unwrap();
    assert_eq!(packet.commands, vec!["npx vitest run --affected"]);
    assert!(packet.collects.iter().any(|glob| glob == "**/*.test.ts"));
    assert_eq!(packet.log, "output/base-proof/collect.log");
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert!(error.message.contains("npx vitest run"), "{error}");
    assert!(
        error.message.contains("src/__tests__/x.stories.ts"),
        "{error}"
    );
    assert!(error.message.contains("collect.log"), "{error}");
    assert!(error.message.contains("**/*.test.ts"), "{error}");
    assert!(!s.state.join("output/base-proof/run-a.log").exists());
    assert!(s.state.join("output/base-proof/collect.log").exists());
}

#[cfg(unix)]
#[test]
fn typescript_base_proof_without_installed_dependencies_names_the_install() {
    let s = typescript(
        "test -f node_modules/dep/index.js && exit 0\necho \"Cannot find module 'dep'\" >&2\nexit 1",
    );
    typescript_change(&s.top);
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert_eq!(error.cause, Some("base-proof-no-test-ran"), "{error}");
    assert!(
        error.message.contains("Cannot find module 'dep'"),
        "{error}"
    );
    assert!(
        error
            .message
            .contains("The checkout has no installed dependencies (`node_modules`) in `.`"),
        "{error}"
    );
    assert!(error.next.contains("run npm ci in its folder"), "{error}");
    assert!(
        error
            .next
            .ends_with("Do this in `.` in the checkout, then call done."),
        "{error}"
    );
    assert!(!s.top.join("node_modules").exists());
}

#[cfg(unix)]
#[test]
fn typescript_dependency_links_out_of_the_repository_are_refused() {
    const OUT: &str = "points outside the repository";
    const UNRESOLVED: &str = "missing or is a cycle of links";
    let outside = support::scratch("base-proof-outside");
    // `{top}` is the checkout and `{out}` a folder outside it. The extra link
    // is part of a chain.
    for (link, target, extra, message) in [
        ("node_modules/abs", "{out}", None, OUT),
        ("node_modules/up", "../../escape", None, OUT),
        // Each link stays inside on its own, but `hop` is the export root, so
        // `hop/../../escape` leaves it.
        (
            "node_modules/.bin/chain",
            "hop/../../escape",
            Some(("node_modules/.bin/hop", "../..")),
            OUT,
        ),
        ("packages/lib/node_modules/top", "../../../..", None, OUT),
        (
            "node_modules/abs-chain",
            "{top}/node_modules/hop/../../escape",
            Some(("node_modules/hop", "..")),
            OUT,
        ),
        (
            "node_modules/abs-out",
            "{top}/node_modules/away",
            Some(("node_modules/away", "{out}")),
            OUT,
        ),
        (
            "node_modules/loop",
            "{top}/node_modules/loop",
            None,
            UNRESOLVED,
        ),
        ("node_modules/local", "{top}/local.txt", None, UNRESOLVED),
        (
            "node_modules/gone",
            "{top}/node_modules/gone-target",
            None,
            UNRESOLVED,
        ),
    ] {
        let s = typescript("echo ran > ran.txt\nexit 0");
        install(&s.top);
        let path = |text: &str| {
            text.replace("{top}", &s.top.display().to_string())
                .replace("{out}", &outside.display().to_string())
        };
        write(&s.top, "local.txt", "only in the checkout\n");
        for (link, target) in extra.into_iter().chain([(link, target)]) {
            std::fs::create_dir_all(s.top.join(link).parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(path(target), s.top.join(link)).unwrap();
        }
        typescript_change(&s.top);
        let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
        assert!(error.message.contains(message), "{link}: {error}");
        assert!(error.next.contains("npm ci"), "{link}: {error}");
        assert!(!s.state.join("output/base-proof/run-a.log").exists());
        assert!(!s.top.join("ran.txt").exists());
    }
}

#[cfg(unix)]
#[test]
fn typescript_symlinked_dependency_folder_is_refused() {
    let s = typescript("exit 0");
    let elsewhere = support::scratch("base-proof-modules");
    write(&elsewhere, "dep/index.js", "module.exports = 1;\n");
    std::os::unix::fs::symlink(&*elsewhere, s.top.join("node_modules")).unwrap();
    typescript_change(&s.top);
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert!(
        error
            .message
            .contains("`node_modules` in the checkout is a symlink"),
        "{error}"
    );
    assert!(error.next.contains("npm ci"), "{error}");
    assert!(
        error.next.contains("Do this in `.` in the checkout"),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn a_test_that_timed_out_in_run_b_is_not_proof() {
    let s = scripted(
        "if test -f tests/new.rs; then\n  echo 'test added has been running for over 60 seconds'\n  echo 'test added ... FAILED'\n  echo 'test result: FAILED. 0 passed; 1 failed'\n  exit 101\nfi",
    );
    s.change();
    let error = base_proof::check(&s.ctx(), &s.base).unwrap_err();
    assert_eq!(error.cause, Some("test-timed-out"), "{error}");
    assert!(
        error.message.contains("(run-b)") && error.message.contains("likely timed out: `added`"),
        "{error}"
    );
    assert!(error.next.contains("fail fast"), "{error}");
}

/// A base run that gives no proof for one of the covered causes leaves the note that `build`
/// repairs. The run that follows an accepted note leaves no new note.
#[cfg(unix)]
#[test]
fn a_failed_base_run_leaves_its_note() {
    // (script body, cause, failed tests the note names)
    let rows: [(&str, &str, &[&str]); 3] = [
        (
            "echo 'sh: no such tool' >&2\nexit 127",
            "base-proof-no-test-ran",
            &[],
        ),
        (
            "echo '   Compiling synthetic v0.0.0'\nexit 1",
            "base-proof-command-failed",
            &[],
        ),
        (
            "echo 'running 1 test'\necho 'test tests::added ... FAILED'\necho\necho 'failures:'\necho '    tests::added'\necho\necho 'test result: FAILED. 0 passed; 1 failed; 0 ignored'\nexit 101",
            "base-proof-base-red",
            &["tests::added"],
        ),
    ];
    for (body, cause, tests) in rows {
        let s = scripted(&format!("if test -f tests/new.rs; then exit 1; fi\n{body}"));
        s.change();
        let (result, _) = adlc_packs::trace::recording(|| base_proof::check(&s.ctx(), &s.base));
        let error = result.unwrap_err();
        assert_eq!(error.cause, Some(cause), "{cause}: {error}");
        let note = adlc_packs::base_note::current(&s.state).expect("a note");
        assert_eq!(note["cause"], cause);
        assert_eq!(note["command"], "./check", "{cause}");
        assert_eq!(note["log"], "output/base-proof/run-a.log", "{cause}");
        assert_eq!(note["accepted"], false, "{cause}");
        let named: Vec<String> = adlc_packs::base_note::tests(&note);
        assert_eq!(named, tests, "{cause}");
        // ADLC accepts the note. The next run, after `build`, leaves it as it is.
        assert!(adlc_packs::base_note::accept(&s.state));
        let (again, _) = adlc_packs::trace::recording(|| base_proof::check(&s.ctx(), &s.base));
        assert!(again.is_err(), "{cause}");
        assert_eq!(
            adlc_packs::base_note::accepted(&s.state).expect("the accepted note")["cause"],
            cause
        );
    }
}
