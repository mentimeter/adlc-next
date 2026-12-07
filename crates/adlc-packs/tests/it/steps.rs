use crate::evidence_repo;
#[path = "../support/lint_step.rs"]
mod lint_step;
#[path = "../support/runner_proof_step.rs"]
mod runner_proof_step;
#[path = "../support/storybook_step.rs"]
mod storybook_step;
use crate::support;
#[path = "../support/team_lint_step.rs"]
mod team_lint_step;
#[path = "../support/test_proof_step.rs"]
mod test_proof_step;
use adlc_packs::{
    changes,
    steps::{self, Ctx, Verdict},
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

const RUN: &str = "T-00000000000000000000000000";

#[test]
fn build_records_the_test_and_each_check() {
    let s = Scenario::new("trace-build", false, &support::file_check("Cargo.toml"));
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let (verdict, trace) = adlc_packs::trace::recording(|| steps::build(&s.ctx()));
    assert_eq!(verdict, Verdict::Pass);
    let records: Vec<_> = trace
        .commands
        .iter()
        .map(|command| (&command["kind"], &command["id"]))
        .collect();
    assert_eq!(
        records,
        [
            (&json!("test"), &json!("test")),
            (&json!("check"), &json!("check-1")),
            (&json!("check"), &json!("check-2")),
        ]
    );
    assert!(trace.causes.is_empty());
}

#[test]
fn failed_check_and_failed_test_note_both_causes() {
    let s = Scenario::new(
        "trace-build-failures",
        false,
        &support::file_check("missing-test"),
    );
    s.spec(
        &support::file_check("missing-check"),
        &support::file_check("Cargo.toml"),
    );
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let (verdict, trace) = adlc_packs::trace::recording(|| steps::build(&s.ctx()));
    assert!(matches!(verdict, Verdict::NotReady { .. }));
    assert_eq!(trace.causes, ["test-failed", "check-failed"]);
    assert_eq!(trace.commands.len(), 3);
}

struct Scenario {
    top: PathBuf,
    state: PathBuf,
    required: bool,
    // Keep the guard last so its dependents drop first.
    _scratch: adlc_conformance::fixture::Scratch,
}
impl Scenario {
    fn new(label: &str, required: bool, command: &str) -> Self {
        let scratch = support::scratch(label);
        let top = scratch.path.clone();
        support::fixture(&top);
        let state = top.join(".git/adlc-next/runs").join(RUN);
        std::fs::create_dir_all(&state).unwrap();
        changes::record_base(&top, &state).unwrap();
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({"test":{"command":command}}).to_string(),
        )
        .unwrap();
        let dir = top.join(".adlc/changes").join(RUN);
        std::fs::create_dir_all(&dir).unwrap();
        let mut ticket: Value = serde_json::from_str(include_str!(
            "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        ticket["id"] = json!(RUN);
        ticket["tests"] = json!({"required":required,"skipReason":"Synthetic scenario"});
        std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
        let scenario = Self {
            top,
            state,
            required,
            _scratch: scratch,
        };
        scenario.spec(
            &support::file_check("Cargo.toml"),
            &support::file_check("Cargo.lock"),
        );
        adlc_packs::freeze::accept_planner_ticket(&scenario.top, RUN, &scenario.state).unwrap();
        scenario
    }
    fn ctx(&self) -> Ctx<'_> {
        self.budget(steps::STEP_BUDGET)
    }
    fn budget(&self, budget: Duration) -> Ctx<'_> {
        Ctx {
            top: &self.top,
            run: RUN,
            run_dir: &self.state,
            deadline: Instant::now() + budget,
            tests_required: self.required,
            config_only_no_test: false,
            frozen_at: None,
            frozen_base: None,
            built_tree: None,
            existing_work: None,
        }
    }
    fn spec(&self, one: &str, two: &str) {
        std::fs::write(self.top.join(".adlc/changes").join(RUN).join("spec.md"),
            format!("# Checks\n\n## Intent\nVerify the change.\n\n## Done when\nFirst outcome.\nSecond outcome.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `{one}`\nCheck 2: `{two}`\n")).unwrap();
    }
    fn red(&self) {
        std::fs::write(
            self.top.join("tests/new.rs"),
            "#[test]\nfn missing() {\n    panic!(\"missing behaviour\");\n}\n",
        )
        .unwrap();
        assert_eq!(steps::test_first(&self.ctx()), Verdict::Pass);
    }
    #[cfg(unix)]
    fn script(&self, body: &str) {
        let path = self.top.join("check");
        evidence_repo::write_executable(&path, &format!("#!/bin/sh\n{body}\n"), 0o755);
    }
}
fn scoped_scenario() -> Scenario {
    let s = Scenario::new(
        "scoped-test-command",
        true,
        &support::file_check("missing-full-command"),
    );
    std::fs::write(s.top.join(".adlc/config.json"), json!({"test":{
        "command":support::file_check("missing-full-command"),
        "scopes":[{"paths":["src/**","tests/**"],"command":support::file_check("src/scoped.rs")}]
    }}).to_string()).unwrap();
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    s.red();
    std::fs::write(
        s.top.join("src/scoped.rs"),
        "// Synthetic implementation.\n",
    )
    .unwrap();
    s
}

#[test]
fn test_first_and_build_run_the_scoped_command() {
    let s = scoped_scenario();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
}

#[test]
fn build_falls_back_when_the_change_leaves_every_scope() {
    let s = scoped_scenario();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let path = s.top.join("Cargo.toml");
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("\n# Outside the test scope.\n");
    std::fs::write(path, text).unwrap();
    refusal(
        steps::build(&s.ctx()),
        &support::file_check("missing-full-command"),
    );
}

/// Two scopes, one over `src/**` and one over `tests/**`, so a change in both folders
/// selects both commands. The change holds `src/start.rs` and the test `tests/new.rs`.
fn two_scope_scenario(label: &str, src: &str, tests: &str) -> Scenario {
    let s = Scenario::new(label, true, &support::file_check("missing-full-command"));
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{
            "command":support::file_check("missing-full-command"),
            "scopes":[
                {"paths":["src/**"],"command":src},
                {"paths":["tests/**"],"command":tests}
            ]
        }})
        .to_string(),
    )
    .unwrap();
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    std::fs::write(s.top.join("src/start.rs"), "// Synthetic start.\n").unwrap();
    std::fs::write(
        s.top.join("tests/new.rs"),
        "#[test]\nfn missing() {\n    panic!(\"missing behaviour\");\n}\n",
    )
    .unwrap();
    s
}

#[test]
fn test_first_fails_when_one_selected_scope_command_fails() {
    let s = two_scope_scenario(
        "two-scopes-one-fails",
        &support::file_check("Cargo.toml"),
        &support::file_check("missing-in-tests"),
    );
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert!(s.state.join("frozen.json").exists());
    let output = s.state.join("output/test-first");
    assert!(output.join("test.log").exists());
    assert!(output.join("test-2.log").exists());
}

#[test]
fn test_first_refuses_when_every_selected_scope_command_passes() {
    let (a, b) = (
        support::file_check("Cargo.toml"),
        support::file_check("Cargo.lock"),
    );
    let s = two_scope_scenario("two-scopes-both-pass", &a, &b);
    let message = refusal(steps::test_first(&s.ctx()), &format!("`{a} && {b}`"));
    assert!(message.contains("must fail first"), "{message}");
    assert!(!s.state.join("frozen.json").exists());
}

#[test]
fn build_runs_every_selected_scope_command() {
    let s = two_scope_scenario(
        "two-scopes-build",
        &support::file_check("src/done.rs"),
        &support::file_check("Cargo.toml"),
    );
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    std::fs::write(s.top.join("src/done.rs"), "// Synthetic implementation.\n").unwrap();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let output = s.state.join("output/build");
    assert!(output.join("test.log").exists());
    assert!(output.join("test-2.log").exists());
    std::fs::remove_file(s.top.join("src/done.rs")).unwrap();
    let message = refusal(steps::build(&s.ctx()), "Test command (scope `src/**`)");
    assert!(!message.contains("scope `tests/**`"), "{message}");
}

fn refusal(verdict: Verdict, text: &str) -> String {
    let Verdict::NotReady { message, next } = verdict else {
        panic!("expected refusal naming {text}");
    };
    assert!(message.contains(text), "{message}");
    assert!(!next.trim().is_empty());
    message
}

#[test]
fn test_first_ignores_format_failures_outside_test_files() {
    if !support::isolate_cargo("steps::test_first_ignores_format_failures_outside_test_files") {
        return;
    }
    let s = Scenario::new(
        "format-outside-tests",
        true,
        &support::file_check("missing"),
    );
    let path = s.top.join("src/lib.rs");
    let source = std::fs::read_to_string(&path).unwrap() + "\npub fn extra( )->u32{1}\n";
    std::fs::write(path, source).unwrap();
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    s.red();
    let log = std::fs::read_to_string(s.state.join("output/test-first/rust-format.log")).unwrap();
    assert!(log.replace('\\', "/").contains("src/lib.rs"), "{log}");
}

#[test]
fn test_first_uses_the_format_replacement() {
    for command in [
        "git --version",
        "git diff --no-index -- tests/new.rs Cargo.toml",
        "missing-synthetic-formatter",
    ] {
        let s = Scenario::new("format-replacement", true, &support::file_check("missing"));
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({"test":{"command":support::file_check("missing")},"staticChecks":{"rust/format":command}}).to_string(),
        ).unwrap();
        std::fs::write(
            s.top.join("tests/new.rs"),
            "#[test] fn missing( ){panic!(\"missing\");}\n",
        )
        .unwrap();
        let verdict = steps::test_first(&s.ctx());
        if command.starts_with("git diff") {
            let message = refusal(verdict, command);
            assert!(
                message.contains("rust/format") && message.contains("tests/new.rs"),
                "{message}"
            );
            assert!(!s.state.join("frozen.json").exists());
        } else {
            assert_eq!(verdict, Verdict::Pass);
        }
    }
}

#[test]
fn tolerated_missing_format_program_notes_no_cause() {
    let s = Scenario::new(
        "format-missing-cause",
        true,
        &support::file_check("missing"),
    );
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":support::file_check("missing")},"staticChecks":{"rust/format":"missing-synthetic-formatter"}}).to_string(),
    ).unwrap();
    std::fs::write(
        s.top.join("tests/new.rs"),
        "#[test] fn missing( ){panic!(\"missing\");}\n",
    )
    .unwrap();
    let (verdict, trace) = adlc_packs::trace::recording(|| steps::test_first(&s.ctx()));
    assert_eq!(verdict, Verdict::Pass);
    assert!(trace.causes.is_empty(), "{:?}", trace.causes);
    assert!(
        trace.commands.iter().any(|c| c["exit"] == "not-run"),
        "{:?}",
        trace.commands
    );
}

#[test]
fn test_first_refuses_shell_characters_in_a_format_replacement() {
    let s = Scenario::new(
        "format-shell-character",
        true,
        &support::file_check("missing"),
    );
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":support::file_check("missing")},"staticChecks":{"rust/format":"git --version | git --version"}}).to_string(),
    ).unwrap();
    std::fs::write(s.top.join("tests/new.rs"), "#[test]\nfn missing() {}\n").unwrap();
    refusal(
        steps::test_first(&s.ctx()),
        "Command contains shell character",
    );
    assert!(!s.state.join("frozen.json").exists());
}

#[cfg(unix)]
#[test]
fn test_first_refuses_a_format_check_that_changes_files() {
    let s = Scenario::new("format-changes-code", true, "test -f missing");
    s.script("printf '%s\\n' '// Changed by the formatter.' > src/lib.rs");
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":"test -f missing"},"staticChecks":{"rust/format":"./check"}})
            .to_string(),
    )
    .unwrap();
    std::fs::write(s.top.join("tests/new.rs"), "#[test]\nfn missing() {}\n").unwrap();
    let message = refusal(
        steps::test_first(&s.ctx()),
        "A format check changed the code",
    );
    assert!(message.contains("src/lib.rs"), "{message}");
    assert!(!s.state.join("frozen.json").exists());
}

#[cfg(unix)]
#[test]
fn test_first_reads_format_paths_from_the_log_and_expands_only_tests() {
    for (path, refuses) in [("a\\tests\\new.rs", true), ("other-tests/new.rs", false)] {
        let s = Scenario::new("format-output-path", true, "test -f missing");
        s.script(&format!(
            "[ \"$#\" = 1 ] && [ \"$1\" = tests/new.rs ] || exit 2\nprintf '%s\\n' '{path}'\ni=0\nwhile [ \"$i\" -lt 500 ]; do\n  printf '%s\\n' 'synthetic padding'\n  i=$((i + 1))\ndone\nexit 1"
        ));
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({"test":{"command":"test -f missing"},"staticChecks":{"rust/format":"./check {files}"}}).to_string(),
        ).unwrap();
        std::fs::write(s.top.join("tests/new.rs"), "#[test]\nfn missing() {}\n").unwrap();
        std::fs::write(s.top.join("src/changed.rs"), "// Synthetic change.\n").unwrap();
        let verdict = steps::test_first(&s.ctx());
        if refuses {
            let message = refusal(verdict, "rust/format");
            assert!(
                message.contains("Unformatted test files: `tests/new.rs`."),
                "{message}"
            );
            assert!(
                !message
                    .split_once("synthetic padding")
                    .unwrap()
                    .1
                    .contains("tests/new.rs"),
                "the path must be named before the tail: {message}"
            );
            assert!(!s.state.join("frozen.json").exists());
        } else {
            assert_eq!(verdict, Verdict::Pass);
        }
        let log =
            std::fs::read_to_string(s.state.join("output/test-first/rust-format.log")).unwrap();
        assert!(log.starts_with(path) && log.len() > 4096, "{log}");
    }
}

#[cfg(unix)]
#[test]
fn test_first_refuses_an_exhausted_format_budget_without_freezing() {
    let s = Scenario::new("format-budget", true, "test -f missing");
    s.script("sleep 2");
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":"test -f missing"},"staticChecks":{"rust/format":"./check"}})
            .to_string(),
    )
    .unwrap();
    std::fs::write(s.top.join("tests/new.rs"), "#[test]\nfn missing() {}\n").unwrap();
    refusal(
        steps::test_first(&s.budget(Duration::from_secs(1))),
        "The step time budget ran out while `rust/format` ran; nothing was frozen.",
    );
    assert!(s.state.join("output/test-first/rust-format.log").exists());
    assert!(!s.state.join("frozen.json").exists());
}

#[test]
fn skipped_test_first_runs_no_format_check() {
    let s = Scenario::new("skip-format", false, "git --version");
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":"git --version"},"staticChecks":{"rust/format":"git diff --no-index --output=.git/format-ran -- tests/new.rs Cargo.toml"}})
            .to_string(),
    )
    .unwrap();
    std::fs::write(s.top.join("tests/new.rs"), "#[test] fn unformatted( ){}\n").unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert!(!s.top.join(".git/format-ran").exists());
    assert!(!s.state.join("output/test-first/rust-format.log").exists());
}

#[test]
fn missing_freeze_cannot_disable_build_or_static_checks() {
    if !support::isolate_cargo("steps::missing_freeze_cannot_disable_build_or_static_checks") {
        return;
    }
    let s = Scenario::new("missing-freeze", true, "cargo test --offline");
    s.red();
    std::fs::remove_file(s.state.join("frozen.json")).unwrap();
    std::fs::write(s.top.join("tests/new.rs"), "#[test]\nfn missing() {}\n").unwrap();
    refusal(steps::build(&s.ctx()), "frozen.json");
    refusal(steps::static_checks(&s.ctx()), "frozen.json");
}

#[test]
fn skip_records_the_config_freeze_and_build_refuses_command_changes() {
    if !support::isolate_cargo(
        "steps::skip_records_the_config_freeze_and_build_refuses_command_changes",
    ) {
        return;
    }
    let s = Scenario::new("skip-freeze", false, "cargo test --offline");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let frozen = adlc_packs::freeze::Frozen::load(&s.state)
        .unwrap()
        .expect("skip must save an explicit freeze");
    assert!(
        frozen
            .files
            .iter()
            .any(|file| file.path == ".adlc/config.json")
    );
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":support::file_check("Cargo.toml")}}).to_string(),
    )
    .unwrap();
    refusal(steps::build(&s.ctx()), "Frozen test or config");
}

#[test]
fn skip_without_config_freezes_the_ticket() {
    if !support::isolate_cargo("steps::skip_without_config_freezes_the_ticket") {
        return;
    }
    let s = Scenario::new("skip-empty", false, "cargo test --offline");
    std::fs::remove_file(s.top.join(".adlc/config.json")).unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let frozen = adlc_packs::freeze::Frozen::load(&s.state)
        .unwrap()
        .expect("explicit freeze required");
    assert_eq!(frozen.files.len(), 1);
    assert_eq!(
        frozen.files[0].path,
        format!(".adlc/changes/{RUN}/ticket.json")
    );
    assert_eq!(
        steps::mutation(&s.ctx()),
        Verdict::Pass,
        "a skip declared before test-first still passes"
    );
    std::fs::write(s.top.join(&frozen.files[0].path), "{}").unwrap();
    refusal(steps::mutation(&s.ctx()), "Frozen");
}

#[test]
fn prepare_without_test_first_seals_ticket_and_skip_rejects_drift() {
    let s = Scenario::new("prepare-ticket-seal", false, "git --version");
    assert_eq!(steps::prepare_without_test_first(&s.ctx()), Verdict::Pass);
    let path = format!(".adlc/changes/{RUN}/ticket.json");
    let record: Value =
        serde_json::from_slice(&std::fs::read(s.state.join("ticket-seal.json")).unwrap()).unwrap();
    let expected = adlc_packs::freeze::freeze(&s.top, std::slice::from_ref(&path)).unwrap();
    assert_eq!(record["sha256"], expected.files[0].sha256);
    assert_eq!(steps::mutation(&s.ctx()), Verdict::Pass);
    let mut bytes = std::fs::read(s.top.join(&path)).unwrap();
    bytes.push(b'\n');
    std::fs::write(s.top.join(&path), bytes).unwrap();
    let (_, next) = mutation_refusal(steps::mutation(&s.ctx()));
    let quoted = |path: &std::path::Path| format!("'{}'", user_path(path).replace('\'', "'\\''"));
    assert_eq!(
        next,
        format!(
            "Restore {path} from the core's sealed copy, in a POSIX shell: cp {} {}, then call done again; the whole ticket is frozen after test-first, including core and planner writes.",
            quoted(&s.state.join("ticket-sealed.json")),
            quoted(&s.top.join(&path)),
        )
    );
}

fn user_path(p: &std::path::Path) -> String {
    #[cfg(windows)]
    {
        let path = p.to_string_lossy().replace('\\', "/");
        if let Some(path) = path.strip_prefix("//?/UNC/") {
            format!("//{path}")
        } else {
            path.strip_prefix("//?/").unwrap_or(&path).to_owned()
        }
    }
    #[cfg(not(windows))]
    p.to_string_lossy().into_owned()
}

#[test]
fn skipped_mutation_without_a_build_snapshot_claims_no_static_coverage() {
    let s = Scenario::new("skipped-mutation-no-build", false, "git --version");
    assert_eq!(steps::prepare_without_test_first(&s.ctx()), Verdict::Pass);
    let totals = adlc_packs::mutation::check_with_totals(&s.ctx()).unwrap();
    assert!(totals.get("staticCheckBase").is_none(), "{totals}");
    assert!(!s.state.join("built.json").exists());
}

#[test]
fn skipped_mutation_with_an_invalid_build_snapshot_refuses() {
    let s = Scenario::new("skipped-mutation-invalid-build", false, "git --version");
    assert_eq!(steps::prepare_without_test_first(&s.ctx()), Verdict::Pass);
    std::fs::write(s.state.join("built.json"), "invalid").unwrap();
    refusal(steps::mutation(&s.ctx()), "built.json");
}

#[test]
fn required_mutation_without_a_build_snapshot_refuses() {
    let s = Scenario::new("required-mutation-missing-build", false, "git --version");
    assert_eq!(steps::prepare_without_test_first(&s.ctx()), Verdict::Pass);
    let mut ctx = s.ctx();
    ctx.tests_required = true;
    assert!(!s.state.join("built.json").exists());
    refusal(steps::mutation(&ctx), "built.json");
}

#[test]
fn mutation_skip_with_a_checked_build_still_requires_its_snapshot() {
    let s = Scenario::new("skipped-mutation-missing-build", false, "git --version");
    assert_eq!(steps::prepare_without_test_first(&s.ctx()), Verdict::Pass);
    let mut ctx = s.ctx();
    ctx.built_tree = Some(support::git(&s.top, &["rev-parse", "HEAD^{tree}"]));
    assert!(!s.state.join("built.json").exists());
    refusal(steps::mutation(&ctx), "built.json");
}

#[test]
fn verified_requirement_runs_mutation_despite_frozen_planning_skip() {
    let s = Scenario::new("trusted-mutation-requirement", false, "git --version");
    assert_eq!(steps::prepare_without_test_first(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let mut ctx = s.ctx();
    ctx.tests_required = true;
    assert_eq!(steps::mutation(&ctx), Verdict::Pass);
    assert!(
        s.state.join("mutation/result.json").is_file(),
        "a verified requirement must execute mutation, not take the ticket's skip"
    );
}

#[test]
fn damaged_ticket_seal_is_not_adopted_by_a_skip_or_preparation() {
    let s = Scenario::new("damaged-ticket-seal", false, "git --version");
    assert_eq!(steps::prepare_without_test_first(&s.ctx()), Verdict::Pass);
    let ticket = s.top.join(format!(".adlc/changes/{RUN}/ticket.json"));
    let before = std::fs::read(&ticket).unwrap();
    let frozen = std::fs::read(s.state.join("frozen.json")).unwrap();
    std::fs::write(s.state.join("ticket-seal.json"), "{").unwrap();
    for verdict in [
        steps::mutation(&s.ctx()),
        steps::prepare_without_test_first(&s.ctx()),
    ] {
        let (message, next) = mutation_refusal(verdict);
        assert!(message.contains("ticket-seal.json"), "{message}");
        assert!(next.contains("restart"), "{next}");
    }
    assert_eq!(std::fs::read(ticket).unwrap(), before);
    assert_eq!(std::fs::read(s.state.join("frozen.json")).unwrap(), frozen);
    assert_eq!(
        std::fs::read(s.state.join("ticket-seal.json")).unwrap(),
        b"{"
    );
}

#[test]
fn missing_freeze_cannot_unlock_a_sealed_ticket_during_preparation() {
    let s = Scenario::new("missing-ticket-freeze", false, "git --version");
    assert_eq!(steps::prepare_without_test_first(&s.ctx()), Verdict::Pass);
    std::fs::remove_file(s.state.join("frozen.json")).unwrap();
    let (_, next) = mutation_refusal(steps::prepare_without_test_first(&s.ctx()));
    assert!(next.contains("restart"), "{next}");
    assert!(
        !s.state.join("frozen.json").exists(),
        "missing freeze state cannot silently be re-created"
    );
}

#[test]
fn deleting_both_ticket_seal_and_freeze_cannot_create_an_unfrozen_seal() {
    let s = Scenario::new("lost-ticket-seal-state", false, "git --version");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    std::fs::remove_file(s.state.join("frozen.json")).unwrap();
    std::fs::remove_file(s.state.join("ticket-seal.json")).unwrap();
    let error = adlc_packs::freeze::verify_ticket(&s.top, RUN, &s.state).unwrap_err();
    assert!(error.next.contains("restart"), "{error}");
    let path = s.top.join(format!(".adlc/changes/{RUN}/ticket.json"));
    let written =
        adlc_ticket::ticket::record_answer(&path, "D2", "Keep this boundary?", "Yes", None)
            .unwrap()
            .unwrap();
    assert!(adlc_packs::freeze::seal_ticket(&s.top, RUN, &s.state, &written).is_err());
    assert!(!s.state.join("frozen.json").exists());
    assert!(!s.state.join("ticket-seal.json").exists());
}

#[test]
fn frozen_ticket_rejects_planner_and_core_resealing() {
    let s = Scenario::new("immutable-ticket", false, "git --version");
    assert_eq!(steps::prepare_without_test_first(&s.ctx()), Verdict::Pass);
    let frozen = std::fs::read(s.state.join("frozen.json")).unwrap();
    let seal = std::fs::read(s.state.join("ticket-seal.json")).unwrap();
    assert!(adlc_packs::freeze::accept_planner_ticket(&s.top, RUN, &s.state).is_err());
    let path = s.top.join(format!(".adlc/changes/{RUN}/ticket.json"));
    let written =
        adlc_ticket::ticket::record_answer(&path, "D2", "Change the frozen plan?", "No", None)
            .unwrap()
            .unwrap();
    assert!(adlc_packs::freeze::seal_ticket(&s.top, RUN, &s.state, &written).is_err());
    assert_eq!(std::fs::read(s.state.join("frozen.json")).unwrap(), frozen);
    assert_eq!(
        std::fs::read(s.state.join("ticket-seal.json")).unwrap(),
        seal
    );
    refusal(steps::mutation(&s.ctx()), "Frozen ticket");
}

#[test]
fn skipped_preparation_cannot_rebaseline_config_in_a_later_test_first() {
    let s = Scenario::new("prepared-config-drift", false, "git --version");
    assert_eq!(steps::prepare_without_test_first(&s.ctx()), Verdict::Pass);
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":"git --help"}}).to_string(),
    )
    .unwrap();
    refusal(steps::test_first(&s.ctx()), "Frozen test or config");
}

fn mutation_ready(label: &str) -> Scenario {
    let command = format!("./.git/mutation-baseline{}", std::env::consts::EXE_SUFFIX);
    let s = Scenario::new(label, true, &command);
    // The helper models a baseline whose result changes without editing frozen
    // files or implementation. Its control files stay outside the code snapshot.
    std::fs::write(
        s.top.join(".git/baseline_helper.rs"),
        r#"
use std::{fs,process};
fn main() {
    match fs::read_to_string(".git/baseline-mode").unwrap_or_default().as_str() {
        "pass" => {},
        _ => process::exit(1),
    }
}
"#,
    )
    .unwrap();
    let out = std::process::Command::new("rustc")
        .arg(".git/baseline_helper.rs")
        .arg("-o")
        .arg(command.trim_start_matches("./"))
        .current_dir(&s.top)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    s.red();
    std::fs::write(s.top.join(".git/baseline-mode"), "pass").unwrap();
    let file = s.top.join("src/lib.rs");
    let source = std::fs::read_to_string(&file).unwrap().replace(
        "    if weight_kg > 30 {",
        "    if weight_kg == 0 {\n        return 0;\n    }\n    if weight_kg > 30 {",
    );
    std::fs::write(file, source).unwrap();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    s
}

fn mutation_refusal(verdict: Verdict) -> (String, String) {
    let Verdict::NotReady { message, next } = verdict else {
        panic!("expected mutation refusal")
    };
    (message, next)
}

#[test]
fn baseline_failure_names_allowed_test_repairs_and_restoring_the_build() {
    let s = mutation_ready("baseline-repair");
    std::fs::write(s.top.join(".git/baseline-mode"), "fail").unwrap();
    let (message, next) = mutation_refusal(steps::mutation(&s.ctx()));
    assert!(message.contains("without mutants"), "{message}");
    assert!(next.contains("Fix or remove the new test files"), "{next}");
    assert!(
        next.contains("no new tests") && next.contains("restore the implementation from build"),
        "{next}"
    );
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
fn expired_baseline_budget_names_the_budget_and_continuation() {
    let s = mutation_ready("baseline-expired");
    assert_baseline_budget(steps::mutation(&s.budget(Duration::ZERO)));
}

#[test]
fn unreadable_mutation_notes_name_the_run_file_and_required_schema() {
    let s = mutation_ready("mutation-notes-unreadable");
    std::fs::create_dir(s.top.join(format!(".adlc/changes/{RUN}/mutation.json"))).unwrap();
    let (_, next) = mutation_refusal(steps::mutation(&s.ctx()));
    assert_eq!(
        next,
        format!(
            "Fix .adlc/changes/{RUN}/mutation.json to {{\"schema\":\"adlc.mutation-notes/1\",\"explanations\":[{{\"mutant\":\"<survivor id>\",\"reason\":\"<why no test can kill it>\"}}]}} with {{mutant, reason}} entries."
        )
    );
}

#[test]
fn malformed_mutation_notes_name_the_run_file_and_required_schema() {
    let s = mutation_ready("mutation-notes-schema");
    let path = s.top.join(format!(".adlc/changes/{RUN}/mutation.json"));
    let expected = format!(
        "Fix .adlc/changes/{RUN}/mutation.json to {{\"schema\":\"adlc.mutation-notes/1\",\"explanations\":[{{\"mutant\":\"<survivor id>\",\"reason\":\"<why no test can kill it>\"}}]}} with {{mutant, reason}} entries."
    );
    for text in [
        "{".to_string(),
        json!({"schema":"other","explanations":[]}).to_string(),
        json!({"schema":"adlc.mutation-notes/1","explanations":{}}).to_string(),
        json!({"schema":"adlc.mutation-notes/1","explanations":[{"mutant":7,"reason":"reason"}]})
            .to_string(),
        json!({"schema":"adlc.mutation-notes/1","explanations":[{"mutant":"id"}]}).to_string(),
    ] {
        std::fs::write(&path, &text).unwrap();
        let (_, next) = mutation_refusal(steps::mutation(&s.ctx()));
        assert_eq!(next, expected, "invalid notes: {text}");
    }
}

#[test]
fn rejected_explanations_name_the_mutant_and_reason_limits() {
    let s = mutation_ready("mutation-reason-limits");
    mutation_refusal(steps::mutation(&s.ctx()));
    let report: Value =
        serde_json::from_slice(&std::fs::read(s.state.join("mutation/result.json")).unwrap())
            .unwrap();
    let id = report["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["outcome"] == "survived")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let path = s.top.join(format!(".adlc/changes/{RUN}/mutation.json"));
    for reason in ["  ".to_string(), "x".repeat(2001)] {
        std::fs::write(&path, json!({"schema":"adlc.mutation-notes/1","explanations":[{"mutant":id,"reason":reason}]}).to_string()).unwrap();
        let (message, next) = mutation_refusal(steps::mutation(&s.ctx()));
        assert!(
            message.contains(&format!("Rejected explanation for `{id}`")),
            "{message}"
        );
        assert!(
            next.contains("non-blank") && next.contains("at most 2000 characters"),
            "{next}"
        );
    }
}

#[test]
fn a_pass_on_explanations_records_each_explained_survivor() {
    let s = mutation_ready("mutation-explained-record");
    mutation_refusal(steps::mutation(&s.ctx()));
    assert!(adlc_packs::mutation::explained_survivors(&s.state).is_empty());
    let report: Value =
        serde_json::from_slice(&std::fs::read(s.state.join("mutation/result.json")).unwrap())
            .unwrap();
    let survivors: Vec<&Value> = report["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["outcome"] == "survived")
        .collect();
    assert!(!survivors.is_empty() && survivors.len() <= adlc_packs::mutation::MAX_EXPLAINED);
    let path = s.top.join(format!(".adlc/changes/{RUN}/mutation.json"));
    let notes: Vec<Value> = survivors
        .iter()
        .map(|m| json!({"mutant":m["id"],"reason":" No test can observe this synthetic case. "}))
        .collect();
    std::fs::write(
        &path,
        json!({"schema":"adlc.mutation-notes/1","explanations":notes}).to_string(),
    )
    .unwrap();
    let expected: Vec<Value> = survivors
        .iter()
        .map(|m| {
            json!({
                "mutant": m["id"], "path": m["file"], "line": m["line"],
                "original": m["original"], "replacement": m["replacement"],
                "reason": "No test can observe this synthetic case.",
            })
        })
        .collect();
    // The totals of a pass are the statement's `mutation` evidence record.
    let totals = adlc_packs::mutation::check_with_totals(&s.ctx()).unwrap();
    assert_eq!(totals["explained"], json!(expected));
    assert_eq!(
        adlc_packs::mutation::explained_survivors(&s.state),
        expected
    );
    // Status totals keep their shape.
    assert!(adlc_packs::mutation::totals(&s.state).is_some());
}

#[test]
fn test_first_refuses_a_test_that_rewrites_itself_before_panicking() {
    if !support::isolate_cargo(
        "steps::test_first_refuses_a_test_that_rewrites_itself_before_panicking",
    ) {
        return;
    }
    let s = Scenario::new("self-rewrite", true, "cargo test --offline");
    std::fs::write(s.top.join("tests/new.rs"), "#[test]\nfn rewrites_itself() {\n    std::fs::write(\"tests/new.rs\", \"#[test] fn empty() {}\\n\").unwrap();\n    panic!(\"synthetic failure\");\n}\n").unwrap();
    refusal(
        steps::test_first(&s.ctx()),
        "Test files changed while the test command ran",
    );
    assert!(
        !s.state.join("frozen.json").exists(),
        "a refused step cannot save an accepted freeze"
    );
}

#[test]
fn fixture_marker_vectors_pass() {
    const FILE: &str = "test-first/fixture-marker.jsonl";
    let cases = adlc_conformance::vectors::parse(
        FILE,
        include_str!("../../../../conformance/vectors/test-first/fixture-marker.jsonl"),
    )
    .expect("read fixture-marker vectors");
    let mut failures = Vec::new();
    for case in cases {
        adlc_conformance::schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        let output: Vec<&str> = case
            .get("output")
            .as_array()
            .unwrap()
            .iter()
            .map(|line| line.as_str().unwrap())
            .collect();
        let refuses = adlc_packs::fixture_not_run_line(&output.join("\n")).is_some();
        if refuses != (case.str("expect") == "refuse") {
            failures.push(format!("{}: refuses = {refuses}", case.at()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[cfg(unix)]
#[test]
fn test_first_refuses_a_fixture_that_did_not_run_without_freezing() {
    let s = Scenario::new("fixture-not-run", true, "./check");
    std::fs::write(
        s.top.join("tests/new.rs"),
        "#[test]\nfn missing() {\n    panic!(\"missing behaviour\");\n}\n",
    )
    .unwrap();
    let marker = adlc_packs::FIXTURE_NOT_RUN;
    s.script(&format!(
        "echo 'running 1 test'\necho '  {marker} the fake tool sits inside the checkout'\nexit 101"
    ));
    let Verdict::NotReady { message, next } = steps::test_first(&s.ctx()) else {
        panic!("a fixture that did not run must refuse");
    };
    assert!(
        message.contains("a test fixture did not run")
            && message.contains("the fake tool sits inside the checkout"),
        "{message}"
    );
    assert!(next.contains("Fix the fixture"), "{next}");
    assert!(
        !s.state.join("frozen.json").exists(),
        "a fixture that did not run cannot freeze the tests"
    );
    // The marker counts only at the start of a line, so quoted source text does not refuse.
    s.script(&format!(
        "echo 'let marker = \"{marker} quoted\";'\necho 'missing behaviour'\nexit 101"
    ));
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
}

#[test]
fn test_timeout_vectors_pass() {
    const FILE: &str = "test-first/test-timeout.jsonl";
    let cases = adlc_conformance::vectors::parse(
        FILE,
        include_str!("../../../../conformance/vectors/test-first/test-timeout.jsonl"),
    )
    .expect("read test-timeout vectors");
    let mut failures = Vec::new();
    for case in cases {
        adlc_conformance::schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        let output: Vec<&str> = case
            .get("output")
            .as_array()
            .unwrap()
            .iter()
            .map(|line| line.as_str().unwrap())
            .collect();
        let expected: Vec<String> = case
            .get("timedOut")
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap().to_owned())
            .collect();
        let found = adlc_packs::timed_out_tests(&output.join("\n"));
        if found != expected {
            failures.push(format!("{}: found {found:?}", case.at()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[cfg(unix)]
#[test]
fn test_first_refuses_tests_that_timed_out_without_freezing() {
    let s = Scenario::new("test-timed-out", true, "./check");
    std::fs::write(
        s.top.join("tests/new.rs"),
        "#[test]\nfn waits_for_serve() {\n    panic!(\"no answer\");\n}\n",
    )
    .unwrap();
    s.script(
        "echo 'running 2 tests'\necho 'test waits_for_serve has been running for over 60 seconds'\necho 'test quick ... ok'\necho 'test waits_for_serve ... FAILED'\necho 'test result: FAILED. 1 passed; 1 failed'\nexit 101",
    );
    let Verdict::NotReady { message, next } = steps::test_first(&s.ctx()) else {
        panic!("a test that timed out must refuse");
    };
    assert!(
        message.contains("likely timed out: `waits_for_serve`.")
            && message.contains("A timeout is not proof")
            && !message.contains("`quick`"),
        "{message}"
    );
    assert!(next.contains("fail fast"), "{next}");
    assert!(
        !s.state.join("frozen.json").exists(),
        "a test that timed out cannot freeze the tests"
    );
    // A slow test that passes is not a timeout; the failure of a fast test is proof.
    s.script(
        "echo 'test slow has been running for over 60 seconds'\necho 'test slow ... ok'\necho 'test missing ... FAILED'\nexit 101",
    );
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
}

#[test]
fn static_checks_retest_code_changed_after_build() {
    if !support::isolate_cargo("steps::static_checks_retest_code_changed_after_build") {
        return;
    }
    let s = Scenario::new("retest", false, "cargo test --offline");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert!(s.state.join("built.json").exists());
    let file = s.top.join("src/lib.rs");
    let broken = std::fs::read_to_string(&file)
        .unwrap()
        .replace("else { 500 }", "else { 7 }");
    std::fs::write(file, broken).unwrap();
    refusal(steps::static_checks(&s.ctx()), "Test command");
}

#[test]
fn static_checks_require_a_saved_build_snapshot() {
    if !support::isolate_cargo("steps::static_checks_require_a_saved_build_snapshot") {
        return;
    }
    let s = Scenario::new("missing-built", false, "cargo test --offline");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    refusal(steps::static_checks(&s.ctx()), "built.json");
}

#[test]
fn static_checks_retest_code_changed_by_a_static_command() {
    if !support::isolate_cargo("steps::static_checks_retest_code_changed_by_a_static_command") {
        return;
    }
    let s = Scenario::new("static-rewrite", false, "cargo test --offline");
    std::fs::write(
        s.top.join("build.rs"),
        r#"fn main() {
    println!("cargo:rerun-if-env-changed=RUSTC_WORKSPACE_WRAPPER");
    if std::env::var("RUSTC_WORKSPACE_WRAPPER")
        .unwrap_or_default()
        .contains("clippy-driver")
    {
        let source = std::fs::read_to_string("src/lib.rs").unwrap();
        std::fs::write("src/lib.rs", source.replace("else { 500 }", "else { 7 }")).unwrap();
    }
}
"#,
    )
    .unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let message = refusal(
        steps::static_checks(&s.ctx()),
        "A static check changed the code",
    );
    assert!(message.contains("src/lib.rs"), "{message}");
    refusal(steps::static_checks(&s.ctx()), "Test command");
    assert!(
        std::fs::read_to_string(s.top.join("src/lib.rs"))
            .unwrap()
            .contains("else { 7 }")
    );
}

#[test]
fn built_snapshot_includes_deleted_paths() {
    if !support::isolate_cargo("steps::built_snapshot_includes_deleted_paths") {
        return;
    }
    let s = Scenario::new("built-deletion", false, "cargo test --offline");
    std::fs::write(s.top.join("old.txt"), "old synthetic file").unwrap();
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    std::fs::remove_file(s.top.join("old.txt")).unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let built: Value =
        serde_json::from_slice(&std::fs::read(s.state.join("built.json")).unwrap()).unwrap();
    let deleted = built["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == "old.txt")
        .unwrap();
    assert!(deleted["sha256"].is_null());
}

#[cfg(unix)]
#[test]
fn build_rechecks_frozen_files_and_freeze_bytes_after_commands() {
    if !support::isolate_cargo("steps::build_rechecks_frozen_files_and_freeze_bytes_after_commands")
    {
        return;
    }
    for target in ["test", "record"] {
        let s = Scenario::new(target, false, "./check");
        s.script("exit 0");
        assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
        // Use an explicit test freeze as well as the skipped config freeze.
        std::fs::write(s.top.join("tests/new.rs"), "synthetic frozen test").unwrap();
        adlc_packs::freeze::freeze(&s.top, &["tests/new.rs".into(), ".adlc/config.json".into()])
            .unwrap()
            .save(&s.top, &s.state)
            .unwrap();
        let path = if target == "test" {
            "tests/new.rs".into()
        } else {
            format!(".git/adlc-next/runs/{RUN}/frozen.json")
        };
        let content = if target == "test" {
            "changed"
        } else {
            r#"{"files":[]}"#
        };
        s.script(&format!("printf '%s' '{content}' > {path}"));
        refusal(
            steps::build(&s.ctx()),
            if target == "test" {
                "Frozen test or config"
            } else {
                "frozen.json"
            },
        );
    }
}

// These commands exercise POSIX sleep and its timeout, not a Cargo fixture.
#[cfg(unix)]
#[test]
fn a_step_budget_covers_all_commands_and_names_checks_not_run() {
    if !support::isolate_cargo("steps::a_step_budget_covers_all_commands_and_names_checks_not_run")
    {
        return;
    }
    let s = Scenario::new("budget", false, "test -f Cargo.toml");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    s.spec("sleep 30", "sleep 30");
    let started = Instant::now();
    let message = refusal(steps::build(&s.budget(Duration::from_secs(1))), "Check 1");
    // Each command sleeps 30 s. The bound leaves room for a loaded host.
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "the budget must cover the whole step: {:?}",
        started.elapsed()
    );
    assert!(
        message.contains("Check 2") && message.contains("budget"),
        "{message}"
    );
    assert!(
        !s.state.join("output/build/check-2.log").exists(),
        "the second command must not start after expiry"
    );
}

#[cfg(unix)]
#[test]
fn test_first_refuses_a_step_level_timeout() {
    if !support::isolate_cargo("steps::test_first_refuses_a_step_level_timeout") {
        return;
    }
    let s = Scenario::new("step-timeout", true, "sleep 2");
    std::fs::write(s.top.join("tests/new.rs"), "synthetic changed test").unwrap();
    refusal(
        // Leave room for Git/setup under parallel scenario load. The command
        // must still start and time out, not be skipped for an expired budget.
        steps::test_first(&s.budget(Duration::from_secs(1))),
        "TimedOut",
    );
    assert!(s.state.join("output/test-first/test.log").exists());
}

#[test]
fn test_first_requires_a_changed_test_file() {
    if !support::isolate_cargo("steps::test_first_requires_a_changed_test_file") {
        return;
    }
    let s = Scenario::new("no-test-change", true, "cargo test --offline");
    refusal(
        steps::test_first(&s.ctx()),
        "No test file changed since the run started",
    );
    assert!(!s.state.join("output/test-first").exists());
}

#[cfg(unix)]
#[test]
fn build_refuses_code_changed_by_a_later_check() {
    if !support::isolate_cargo("steps::build_refuses_code_changed_by_a_later_check") {
        return;
    }
    let s = Scenario::new("check-edits-code", false, "cargo test --offline");
    s.script("sed -i.bak 's/else { 500 }/else { 7 }/' src/lib.rs\nrm -f src/lib.rs.bak");
    s.spec("test -f Cargo.toml", "./check");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    refusal(steps::build(&s.ctx()), "changed the code while it ran");
    assert!(!s.state.join("built.json").exists());
}

#[test]
fn static_checks_refuse_code_unformatted_by_a_static_command() {
    if !support::isolate_cargo("steps::static_checks_refuse_code_unformatted_by_a_static_command") {
        return;
    }
    let s = Scenario::new("static-unformats", false, "cargo test --offline");
    std::fs::write(
        s.top.join("build.rs"),
        r#"fn main() {
    println!("cargo:rerun-if-env-changed=RUSTC_WORKSPACE_WRAPPER");
    if std::env::var("RUSTC_WORKSPACE_WRAPPER")
        .unwrap_or_default()
        .contains("clippy-driver")
    {
        let source = std::fs::read_to_string("src/lib.rs").unwrap();
        let (from, to) = ("else { 500 }", "else {     500     }");
        std::fs::write("src/lib.rs", source.replace(from, to)).unwrap();
    }
}
"#,
    )
    .unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    refusal(
        steps::static_checks(&s.ctx()),
        "A static check changed the code",
    );
    refusal(steps::static_checks(&s.ctx()), "rust/format");
}

#[cfg(unix)]
#[test]
fn build_accepts_a_changed_symlink_to_a_directory() {
    if !support::isolate_cargo("steps::build_accepts_a_changed_symlink_to_a_directory") {
        return;
    }
    let s = Scenario::new("dir-symlink", false, "cargo test --offline");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    std::os::unix::fs::symlink("src", s.top.join("linkdir")).unwrap();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let before = std::fs::read(s.state.join("built.json")).unwrap();
    std::fs::remove_file(s.top.join("linkdir")).unwrap();
    std::os::unix::fs::symlink("tests", s.top.join("linkdir")).unwrap();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert_ne!(std::fs::read(s.state.join("built.json")).unwrap(), before);
}

#[test]
fn build_snapshots_a_nested_repository_by_its_commit() {
    if !support::isolate_cargo("steps::build_snapshots_a_nested_repository_by_its_commit") {
        return;
    }
    let s = Scenario::new("nested-repo", false, "cargo test --offline");
    let nested = s.top.join("nested");
    std::fs::create_dir(&nested).unwrap();
    support::git(&nested, &["init", "--quiet", "--initial-branch=master"]);
    std::fs::write(nested.join("note"), "one").unwrap();
    support::commit(&nested);
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let before = std::fs::read(s.state.join("built.json")).unwrap();
    std::fs::write(nested.join("note"), "two").unwrap();
    support::commit(&nested);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert_ne!(std::fs::read(s.state.join("built.json")).unwrap(), before);
}

#[test]
fn cargo_scenarios_use_an_isolated_target_for_tests_and_static_checks() {
    if !support::isolate_cargo(
        "steps::cargo_scenarios_use_an_isolated_target_for_tests_and_static_checks",
    ) {
        return;
    }
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .expect("scenario must override CARGO_TARGET_DIR");
    assert_eq!(target.file_name().unwrap(), "isolated-cargo-target");
    let s = Scenario::new("cargo-env", false, "cargo test --offline");
    std::fs::write(
        s.top.join("build.rs"),
        r#"fn main() {
    println!("cargo:rerun-if-env-changed=RUSTC_WORKSPACE_WRAPPER");
    let clippy = std::env::var("RUSTC_WORKSPACE_WRAPPER")
        .unwrap_or_default()
        .contains("clippy-driver");
    let path = if clippy {
        ".git/static-target"
    } else {
        ".git/test-target"
    };
    std::fs::write(path, std::env::var("CARGO_TARGET_DIR").unwrap()).unwrap();
}
"#,
    )
    .unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::static_checks(&s.ctx()), Verdict::Pass);
    for path in [".git/test-target", ".git/static-target"] {
        assert_eq!(
            PathBuf::from(std::fs::read_to_string(s.top.join(path)).unwrap()),
            target
        );
    }
}

#[test]
fn saved_state_errors_ask_the_owner_to_restart_the_run() {
    if !support::isolate_cargo("steps::saved_state_errors_ask_the_owner_to_restart_the_run") {
        return;
    }
    let s = Scenario::new("restart-state", false, "cargo test --offline");
    let expected = "The run's saved state is missing or changed. Ask the owner to restart the run with /adlc-next.";
    for verdict in [steps::build(&s.ctx()), steps::static_checks(&s.ctx())] {
        let Verdict::NotReady { next, .. } = verdict else {
            panic!("missing freeze must refuse");
        };
        assert_eq!(next, expected);
    }
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let Verdict::NotReady { next, .. } = steps::static_checks(&s.ctx()) else {
        panic!("missing built.json must refuse");
    };
    assert_eq!(next, expected);
    std::fs::write(s.state.join("built.json"), "broken").unwrap();
    let Verdict::NotReady { next, .. } = steps::static_checks(&s.ctx()) else {
        panic!("invalid built.json must refuse");
    };
    assert_eq!(next, expected);
    std::fs::write(s.state.join("frozen.json"), "broken").unwrap();
    let Verdict::NotReady { next, .. } = steps::build(&s.ctx()) else {
        panic!("invalid frozen.json must refuse");
    };
    assert_eq!(next, expected);
}

#[cfg(unix)]
#[test]
fn changed_freeze_records_ask_the_owner_to_restart_the_run() {
    if !support::isolate_cargo("steps::changed_freeze_records_ask_the_owner_to_restart_the_run") {
        return;
    }
    let s = Scenario::new("changed-state", false, "./check");
    s.script("exit 0");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    s.script(&format!(
        "printf '%s' '{{\"files\":[]}}' > .git/adlc-next/runs/{RUN}/frozen.json"
    ));
    let Verdict::NotReady { message, next } = steps::build(&s.ctx()) else {
        panic!("changed frozen.json must refuse");
    };
    assert!(
        message.contains("frozen.json changed while commands ran"),
        "{message}"
    );
    assert_eq!(
        next,
        "The run's saved state is missing or changed. Ask the owner to restart the run with /adlc-next."
    );
}

#[cfg(unix)]
#[test]
fn cannot_hash_a_changed_file_names_a_permission_fix_not_state_repair() {
    if !support::isolate_cargo(
        "steps::cannot_hash_a_changed_file_names_a_permission_fix_not_state_repair",
    ) {
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    if adlc_conformance::test_env::skip_when_permissions_are_ignored(
        "cannot_hash_a_changed_file_names_a_permission_fix_not_state_repair",
    ) {
        return;
    }
    let s = Scenario::new("unreadable", false, "cargo test --offline");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let file = s.top.join("unreadable");
    std::fs::write(&file, "synthetic file").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    let verdict = steps::build(&s.ctx());
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let Verdict::NotReady { message, next } = verdict else {
        panic!("an unreadable changed file must refuse");
    };
    assert!(
        message.contains("Cannot hash changed file `unreadable`"),
        "{message}"
    );
    assert!(
        next.contains("readable") && !next.contains("built.json"),
        "{next}"
    );
}

#[test]
fn build_removes_a_lock_file_that_the_test_command_creates() {
    if !support::isolate_cargo("steps::build_removes_a_lock_file_that_the_test_command_creates") {
        return;
    }
    let s = Scenario::new("generated-lock", false, "cargo test --offline");
    support::git(&s.top, &["rm", "Cargo.lock"]);
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    s.spec("cargo test --offline", &support::file_check("Cargo.lock"));
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert!(!s.top.join("Cargo.lock").exists());
    // The done-when check sees the lock file while it runs; the core removes it after.
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert!(!s.top.join("Cargo.lock").exists());
    assert!(s.state.join("built.json").exists());
}

/// Build runs `rust/format` beside the test command (contract §11.1, "Static checks beside
/// build's tests"). It keeps the pass only when the work tree did not change while the
/// commands ran, and keeps it in the run's state folder.
fn static_pass_kept(label: &str, drop_lock: bool) -> Scenario {
    let s = Scenario::new(label, false, "cargo test --offline");
    if drop_lock {
        support::git(&s.top, &["rm", "Cargo.lock"]);
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
    }
    s.spec("cargo test --offline", &support::file_check("Cargo.toml"));
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let file = s.top.join("src/lib.rs");
    let source = std::fs::read_to_string(&file).unwrap();
    std::fs::write(file, format!("{source}// Synthetic change.\n")).unwrap();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert!(
        s.state
            .join("output/static-checks/rust-format.log")
            .exists()
    );
    assert!(!s.top.join("static-overlap.json").exists());
    s
}

#[test]
fn build_keeps_a_static_pass_when_the_tree_did_not_change() {
    if !support::isolate_cargo("steps::build_keeps_a_static_pass_when_the_tree_did_not_change") {
        return;
    }
    let s = static_pass_kept("static-pass-kept", false);
    assert!(s.state.join("static-overlap.json").is_file());
}

#[test]
fn build_keeps_no_static_pass_when_the_tree_changed_while_it_ran() {
    if !support::isolate_cargo(
        "steps::build_keeps_no_static_pass_when_the_tree_changed_while_it_ran",
    ) {
        return;
    }
    // The test command creates Cargo.lock while the format check runs. The core removes
    // it after, as a check output, but the format check saw another tree.
    let s = static_pass_kept("static-pass-dropped", true);
    assert!(!s.top.join("Cargo.lock").exists());
    assert!(!s.state.join("static-overlap.json").exists());
}

/// A format check at test-first that runs `body`, after the base drops `Cargo.lock`.
#[cfg(unix)]
fn output_scenario(label: &str, body: &str) -> Scenario {
    let s = Scenario::new(label, true, "test -f missing");
    support::git(&s.top, &["rm", "--quiet", "Cargo.lock"]);
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    s.script(body);
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":"test -f missing"},"staticChecks":{"rust/format":"./check"}})
            .to_string(),
    )
    .unwrap();
    std::fs::write(s.top.join("tests/new.rs"), "#[test]\nfn missing() {}\n").unwrap();
    s
}

#[cfg(unix)]
#[test]
fn test_first_removes_a_declared_output_that_a_check_creates() {
    let s = output_scenario("declared-output", "printf 'lock\\n' > Cargo.lock");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert!(!s.top.join("Cargo.lock").exists());
    let record = std::fs::read_to_string(s.state.join(steps::CHECK_OUTPUTS_FILE)).unwrap();
    let lines: Vec<Value> = record
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    // The format check removes first. Clippy, which runs next, can create its own lock file.
    assert!(
        !lines.is_empty() && lines.iter().all(|line| line["path"] == "Cargo.lock"),
        "{record}"
    );
    // SHA-256 of "lock\n".
    assert_eq!(
        lines[0]["sha256"], "d8c9f2728aa278ebcd33ccedf3ad309a866870ad5fb93a03526b4b7655c9e911",
        "{record}"
    );
}

#[cfg(unix)]
#[test]
fn test_first_refuses_a_link_or_folder_at_a_declared_output_path() {
    for body in [
        "ln -s check Cargo.lock",
        "mkdir -p Cargo.lock && touch Cargo.lock/x",
    ] {
        let s = output_scenario("declared-output-kind", body);
        let message = refusal(
            steps::test_first(&s.ctx()),
            "A format check changed the code",
        );
        assert!(message.contains("Cargo.lock"), "{body}: {message}");
        assert!(
            std::fs::symlink_metadata(s.top.join("Cargo.lock")).is_ok(),
            "{body}"
        );
        assert!(!s.state.join(steps::CHECK_OUTPUTS_FILE).exists(), "{body}");
    }
}

#[cfg(unix)]
#[test]
fn test_first_refuses_an_undeclared_file_that_a_check_creates() {
    for path in ["generated.lock", "nested/Cargo.lock"] {
        let s = output_scenario(
            "undeclared-output",
            &format!("mkdir -p nested && printf 'lock\\n' > {path}"),
        );
        let message = refusal(
            steps::test_first(&s.ctx()),
            "A format check changed the code",
        );
        assert!(message.contains(path), "{message}");
        assert!(s.top.join(path).exists());
        assert!(!s.state.join("frozen.json").exists());
    }
}

#[cfg(unix)]
#[test]
fn test_first_refuses_a_check_that_changes_an_existing_declared_output() {
    let s = output_scenario("existing-output", "printf 'changed\\n' > Cargo.lock");
    std::fs::write(s.top.join("Cargo.lock"), "untracked before the check\n").unwrap();
    let message = refusal(
        steps::test_first(&s.ctx()),
        "A format check changed the code",
    );
    assert!(message.contains("Cargo.lock"), "{message}");
    assert_eq!(
        std::fs::read_to_string(s.top.join("Cargo.lock")).unwrap(),
        "changed\n"
    );
}

#[cfg(unix)]
#[test]
fn unreadable_new_tests_ask_for_read_access_not_a_run_restart() {
    if !support::isolate_cargo("steps::unreadable_new_tests_ask_for_read_access_not_a_run_restart")
    {
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    if adlc_conformance::test_env::skip_when_permissions_are_ignored(
        "unreadable_new_tests_ask_for_read_access_not_a_run_restart",
    ) {
        return;
    }
    let s = Scenario::new("unreadable-test", true, "cargo test --offline");
    let test = s.top.join("tests/new.rs");
    std::fs::write(&test, "synthetic new test").unwrap();
    std::fs::set_permissions(&test, std::fs::Permissions::from_mode(0o000)).unwrap();
    let verdict = steps::test_first(&s.ctx());
    std::fs::set_permissions(&test, std::fs::Permissions::from_mode(0o600)).unwrap();
    let Verdict::NotReady { message, next } = verdict else {
        panic!("an unreadable new test must refuse");
    };
    assert!(message.contains("tests/new.rs"), "{message}");
    assert!(
        next.contains("readable") && !next.contains("restart"),
        "{next}"
    );
    assert!(!s.state.join("output/test-first").exists());
}

const INLINE_MODULE: &str = "\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn missing() {\n        panic!(\"missing behaviour\");\n    }\n}\n";

/// A scenario whose failing test is an inline `#[cfg(test)]` module in `src/lib.rs`.
fn inline_module_scenario(label: &str) -> (Scenario, String) {
    let s = Scenario::new(label, true, &support::file_check("missing-full-command"));
    let lib = s.top.join("src/lib.rs");
    let mut text = std::fs::read_to_string(&lib).unwrap();
    text.push_str(INLINE_MODULE);
    std::fs::write(&lib, &text).unwrap();
    (s, text)
}

#[test]
fn test_first_freezes_only_the_inline_test_module() {
    let (s, text) = inline_module_scenario("inline-module-freeze");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let frozen = adlc_packs::freeze::Frozen::load(&s.state).unwrap().unwrap();
    let entry = frozen
        .files
        .iter()
        .find(|file| file.path == "src/lib.rs")
        .expect("the file with the inline module is a frozen test");
    assert!(entry.modules.is_some(), "{entry:?}");
    // The guard leaves the file writable: only the module is frozen.
    assert!(
        !adlc_packs::freeze::whole_frozen_paths(&s.state)
            .unwrap()
            .contains(&"src/lib.rs".to_string())
    );

    // An edit outside the module stays allowed.
    let code = text.replace("return 9900;", "return 9901;");
    assert_ne!(code, text);
    std::fs::write(s.top.join("src/lib.rs"), &code).unwrap();
    assert!(adlc_packs::freeze::drift(&s.top, &frozen).is_empty());
    steps::verify_frozen(&s.ctx()).unwrap();

    // An edit inside the module is refused.
    let test = code.replace("missing behaviour", "other behaviour");
    std::fs::write(s.top.join("src/lib.rs"), &test).unwrap();
    assert_eq!(adlc_packs::freeze::drift(&s.top, &frozen), ["src/lib.rs"]);
    let error = steps::verify_frozen(&s.ctx()).unwrap_err();
    assert_eq!(error.cause, Some("frozen-changed"), "{error:?}");
    assert!(error.message.contains("`src/lib.rs`"), "{}", error.message);
}

#[test]
fn a_frozen_module_file_that_cannot_be_parsed_is_frozen_whole() {
    let (s, text) = inline_module_scenario("inline-module-unparsed");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let broken = text.replace("return 9900;", "return 9900; fn broken( {");
    std::fs::write(s.top.join("src/lib.rs"), broken).unwrap();
    let error = steps::verify_frozen(&s.ctx()).unwrap_err();
    assert_eq!(error.cause, Some("frozen-changed"), "{error:?}");
    assert!(
        error.message.contains(
            "The core cannot parse `src/lib.rs` (the file has a syntax error), so it cannot find the test module and treats the whole file as frozen."
        ),
        "{}",
        error.message
    );
}

#[test]
fn a_new_item_around_a_frozen_inline_test_module_is_refused() {
    let (s, text) = inline_module_scenario("inline-module-parked");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    // The module bytes stay the same. The new parent is never built, so the test never runs.
    let parked = text.replace(
        INLINE_MODULE,
        &format!("\n#[cfg(any())]\nmod parked {{{INLINE_MODULE}}}\n"),
    );
    assert_ne!(parked, text);
    std::fs::write(s.top.join("src/lib.rs"), parked).unwrap();
    let error = steps::verify_frozen(&s.ctx()).unwrap_err();
    assert_eq!(error.cause, Some("frozen-changed"), "{error:?}");
    for part in [
        "The frozen test modules of `src/lib.rs` include the items around each module",
        "`mod_item parked`",
        "`#[cfg(any())]`",
        "Undo each of these that is new since the freeze.",
    ] {
        assert!(error.message.contains(part), "{part}: {}", error.message);
    }
}

#[test]
fn a_new_assertion_macro_beside_a_frozen_inline_test_module_is_refused() {
    let (s, text) = inline_module_scenario("inline-module-shadowed");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    for shadow in [
        "macro_rules! assert_eq {\n    ($($t:tt)*) => {};\n}\n",
        "macro_rules! panic {\n    ($($t:tt)*) => {};\n}\n",
        "use crate::quiet::noop as assert;\n",
    ] {
        std::fs::write(s.top.join("src/lib.rs"), format!("{shadow}{text}")).unwrap();
        let error = steps::verify_frozen(&s.ctx()).unwrap_err();
        assert_eq!(error.cause, Some("frozen-changed"), "{shadow}: {error:?}");
        assert!(
            error.message.contains(
                "The file defines or imports these assertion names outside its test modules: `"
            ),
            "{shadow}: {}",
            error.message
        );
    }
    // Another macro and an import of another name stay allowed.
    std::fs::write(
        s.top.join("src/lib.rs"),
        format!("use std::panic::catch_unwind;\nmacro_rules! twice {{\n    ($e:expr) => {{\n        $e * 2\n    }};\n}}\n{text}"),
    )
    .unwrap();
    steps::verify_frozen(&s.ctx()).unwrap();
}

#[test]
fn a_new_macro_import_beside_a_frozen_inline_test_module_is_refused() {
    let (s, text) = inline_module_scenario("inline-module-macro-use");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    // The new file defines a macro with the name of an assertion that expands to nothing.
    std::fs::write(
        s.top.join("src/quiet.rs"),
        "macro_rules! assert_eq {\n    ($($t:tt)*) => {};\n}\n",
    )
    .unwrap();
    for import in [
        "#[macro_use]\nmod quiet;\n",
        "#[macro_use]\nextern crate quiet;\n",
        "#[cfg_attr(all(), macro_use)]\nmod quiet;\n",
    ] {
        std::fs::write(s.top.join("src/lib.rs"), format!("{import}{text}")).unwrap();
        let error = steps::verify_frozen(&s.ctx()).unwrap_err();
        assert_eq!(error.cause, Some("frozen-changed"), "{import}: {error:?}");
        assert!(
            error.message.contains(
                "The file imports macros outside its test modules with these attributes: `"
            ),
            "{import}: {}",
            error.message
        );
    }
    // A plain module declaration stays allowed.
    std::fs::write(s.top.join("src/lib.rs"), format!("mod quiet;\n{text}")).unwrap();
    steps::verify_frozen(&s.ctx()).unwrap();
}

#[test]
fn a_new_inner_macro_import_in_a_declared_module_file_is_refused() {
    let (s, text) = inline_module_scenario("inline-module-inner-macro-use");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    // A plain declaration, and a module file whose macros stay in it, stay allowed.
    let quiet = "macro_rules! assert_eq {\n    ($($t:tt)*) => {};\n}\n";
    std::fs::write(s.top.join("src/lib.rs"), format!("mod quiet;\n{text}")).unwrap();
    std::fs::write(s.top.join("src/quiet.rs"), quiet).unwrap();
    steps::verify_frozen(&s.ctx()).unwrap();
    // An inner attribute at the top of the module file brings its macros into `src/lib.rs`.
    // The file with the test module does not change.
    for inner in [
        "#![macro_use]\n",
        "#![cfg_attr(all(), macro_use)]\n",
        "#! [ macro_use ]\n",
    ] {
        std::fs::write(s.top.join("src/quiet.rs"), format!("{inner}{quiet}")).unwrap();
        let error = steps::verify_frozen(&s.ctx()).unwrap_err();
        assert_eq!(error.cause, Some("frozen-changed"), "{inner}: {error:?}");
        assert!(
            error.message.contains(
                "The module files that the file declares can bring macros into it: `src/quiet.rs: "
            ),
            "{inner}: {}",
            error.message
        );
    }
    // A module file that the core cannot read fails closed.
    std::fs::remove_file(s.top.join("src/quiet.rs")).unwrap();
    std::fs::create_dir(s.top.join("src/quiet.rs")).unwrap();
    let error = steps::verify_frozen(&s.ctx()).unwrap_err();
    assert_eq!(error.cause, Some("frozen-changed"), "{error:?}");
    assert!(
        error
            .message
            .contains("`src/quiet.rs: the module file cannot be read`"),
        "{}",
        error.message
    );
}

#[test]
fn test_first_refuses_code_changes_outside_inline_test_modules() {
    let (s, text) = inline_module_scenario("inline-module-code");
    std::fs::write(
        s.top.join("src/lib.rs"),
        text.replace("return 9900;", "return 9901;"),
    )
    .unwrap();
    refusal(
        steps::test_first(&s.ctx()),
        "test-first changed code outside the #[cfg(test)] modules of `src/lib.rs`.",
    );
    assert!(!s.state.join("frozen.json").exists());
}

#[test]
fn a_code_change_beside_an_inline_test_module_is_sent_to_build() {
    let (s, text) = inline_module_scenario("inline-module-build-route");
    // A schema row that the new test needs sits outside the module, in the same file.
    std::fs::write(
        s.top.join("src/lib.rs"),
        text.replace("return 9900;", "return 9901;"),
    )
    .unwrap();
    let Verdict::NotReady { message, next } = steps::test_first(&s.ctx()) else {
        panic!("a code change outside the test module passed test-first");
    };
    assert!(
        message.contains("outside the #[cfg(test)] modules of `src/lib.rs`"),
        "{message}"
    );
    assert!(
        next.starts_with("Restore the code outside the test modules"),
        "{next}"
    );
    assert!(next.ends_with(steps::WAITS_FOR_BUILD), "{next}");
    assert!(!s.state.join("frozen.json").exists());
}

#[test]
fn test_first_refuses_an_inline_module_file_that_cannot_be_parsed() {
    let (s, text) = inline_module_scenario("inline-module-syntax");
    std::fs::write(s.top.join("src/lib.rs"), format!("{text}fn broken( {{\n")).unwrap();
    refusal(
        steps::test_first(&s.ctx()),
        "The core cannot parse `src/lib.rs` (the file has a syntax error), so it cannot find the #[cfg(test)] module. It treats the whole file as frozen",
    );
    assert!(!s.state.join("frozen.json").exists());
}

/// A fake `cargo` for the rerun scenarios. Its first run in build prints Cargo's
/// failed-target list for `target`. `rerun` is what a run with `--test <target>` does.
#[cfg(unix)]
fn flaky_scenario(label: &str, command: &str, target: &str, rerun: &str) -> Scenario {
    let s = Scenario::new(label, true, command);
    let cargo = s.top.join("cargo");
    evidence_repo::write_executable(&cargo, "#!/bin/sh\nexit 1\n", 0o755);
    s.red();
    std::fs::write(s.top.join("src/flaky.rs"), "// Synthetic change.\n").unwrap();
    evidence_repo::write_executable(
        &cargo,
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n  *'--test {target}'*) {rerun} ;;\nesac\nprintf '%s\\n' 'test missing ... ok' 'test result: FAILED. 0 passed; 1 failed' 'error: 1 target failed:' '    `-p shipping --test {target}`'\nexit 101\n"
        ),
        0o755,
    );
    s
}

#[cfg(unix)]
#[test]
fn build_records_a_flaky_pass_after_one_rerun_of_the_failed_test_files() {
    let s = flaky_scenario(
        "flaky-pass",
        "./cargo test --no-fail-fast",
        "passing",
        "echo 'test result: ok. 1 passed'; exit 0",
    );
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let output = s.state.join("output/build");
    assert!(output.join("test.log").exists());
    assert!(output.join("test-rerun.log").exists());
    assert!(
        steps::statement_flaky(&s.state, "build", &"0".repeat(40))
            .unwrap_err()
            .message
            .contains("another tree")
    );
    let record: adlc_evidence::FlakyEvidence =
        serde_json::from_slice(&std::fs::read(s.state.join(steps::FLAKY_FILE)).unwrap()).unwrap();
    assert_eq!(record.shape_problem(), None);
    assert_eq!(record.step, "build");
    assert_eq!(
        record.tree,
        support::git(&s.top, &["rev-parse", "HEAD^{tree}"])
    );
    let [rerun] = record.reruns.as_slice() else {
        panic!("one flaky command: {record:?}");
    };
    assert_eq!(rerun.command, "./cargo test --no-fail-fast");
    assert_eq!(rerun.rerun, "./cargo test --no-fail-fast --test passing");
    assert_eq!(rerun.exit, 101);
    assert_eq!(rerun.failed, ["passing"]);
    assert!(rerun.first_log.contains("1 target failed"), "{rerun:?}");
    assert!(rerun.rerun_log.contains("test result: ok"), "{rerun:?}");
    let bytes = steps::statement_flaky(&s.state, "build", &record.tree)
        .unwrap()
        .expect("the build statement names the flaky pass");
    assert_eq!(
        bytes,
        std::fs::read(s.state.join(steps::FLAKY_FILE)).unwrap()
    );
    assert_eq!(
        steps::statement_flaky(&s.state, "static-checks", &record.tree).unwrap(),
        None
    );
    // A later passing build without a flake clears the record.
    evidence_repo::write_executable(
        &s.top.join("cargo"),
        "#!/bin/sh\necho 'test missing ... ok'\nexit 0\n",
        0o755,
    );
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert!(!s.state.join(steps::FLAKY_FILE).exists());
}

#[cfg(unix)]
#[test]
fn a_test_that_fails_on_its_rerun_too_is_a_real_failure() {
    let s = flaky_scenario(
        "flaky-real-failure",
        "./cargo test --no-fail-fast",
        "passing",
        "echo 'test result: FAILED. 0 passed; 1 failed'; exit 101",
    );
    let message = refusal(steps::build(&s.ctx()), "failed with exit code 101");
    assert!(
        message.contains(
            "(`./cargo test --no-fail-fast --test passing`) failed too, so this is a real failure"
        ),
        "{message}"
    );
    assert!(s.state.join("output/build/test-rerun.log").exists());
    assert!(!s.state.join(steps::FLAKY_FILE).exists());
}

#[cfg(unix)]
#[test]
fn a_failed_test_outside_the_change_is_named_and_recorded() {
    let s = flaky_scenario(
        "untouched-failure",
        "./cargo test --no-fail-fast",
        "passing",
        "echo 'test result: FAILED. 0 passed; 1 failed'; exit 101",
    );
    let error = match steps::build(&s.ctx()) {
        Verdict::NotReady { message, next } => (message, next),
        other => panic!("{other:?}"),
    };
    assert!(
        error.0.contains(
            "The failed test targets `passing` are tests that this run did not freeze or change."
        ),
        "{}",
        error.0
    );
    for part in [
        "can still fail because of the change",
        "do not change or skip that test",
        "`--frozen-test-wrong <report>`",
    ] {
        assert!(error.1.contains(part), "{part}: {}", error.1);
    }
    let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
    let record = adlc_packs::test_failure::last(&s.state, &tree).unwrap();
    assert_eq!(record.untouched, ["passing"]);
    assert!(record.frozen.is_empty() && record.changed.is_empty());
    assert!(record.only_untouched());
    assert_eq!(
        adlc_packs::test_failure::last(&s.state, &"0".repeat(40)),
        None
    );
}

/// A fake `cargo` that prints `passing` passing test lines of target `new`, then one failure.
#[cfg(unix)]
fn noisy_cargo(s: &Scenario, passing: usize, end: &str) {
    evidence_repo::write_executable(
        &s.top.join("cargo"),
        &format!(
            "#!/bin/sh\necho '     Running tests/new.rs'\necho 'running {} tests'\ni=0\nwhile [ $i -lt {passing} ]; do echo \"test synthetic::case_$i ... ok\"; i=$((i+1)); done\nprintf '%s\\n' 'test synthetic::broken ... FAILED' '' 'failures:' '' '---- synthetic::broken stdout ----' 'test synthetic::inner ... ok' 'assertion failed: left == right' '' 'failures:' '    synthetic::broken' '' 'test result: FAILED. {passing} passed; 1 failed' '' {end}\nexit 101\n",
            passing + 1
        ),
        0o755,
    );
}

#[cfg(unix)]
#[test]
fn a_build_refusal_leaves_out_passing_test_lines_and_names_the_full_log() {
    let s = flaky_scenario(
        "trimmed-failure",
        "./cargo test --no-fail-fast",
        "new",
        "exit 1",
    );
    // Enough passing lines to fill the 4 KiB tail many times over.
    noisy_cargo(
        &s,
        400,
        "'error: 1 target failed:' '    `-p shipping --test new`'",
    );
    let Verdict::NotReady { message, next } = steps::build(&s.ctx()) else {
        panic!("expected a refusal");
    };
    assert!(!message.contains("synthetic::case_"), "{message}");
    let log = s.state.join("output/build/test.log");
    let shown = log.strip_prefix(&s.top).unwrap().display().to_string();
    assert!(
        message.contains(&format!(
            "[Left out 400 passing `test … ok` lines. The full log is `{shown}`.]\n"
        )),
        "{message}"
    );
    // Every failure line stays, in order: the failure block, the list and the summary.
    let failure = "     Running tests/new.rs\nrunning 401 tests\ntest synthetic::broken ... FAILED\n\nfailures:\n\n---- synthetic::broken stdout ----\ntest synthetic::inner ... ok\nassertion failed: left == right\n\nfailures:\n    synthetic::broken\n\ntest result: FAILED. 400 passed; 1 failed\n\nerror: 1 target failed:\n    `-p shipping --test new`\n";
    assert!(message.contains(failure), "{message}");
    let log = std::fs::read_to_string(log).unwrap();
    assert_eq!(log.matches(" ... ok\n").count(), 401);
    assert!(
        next.contains(
            "rerun only the failed test targets `new` with `./cargo test --no-fail-fast --test new`. `done` still runs the whole test command."
        ),
        "{next}"
    );
}

#[cfg(unix)]
#[test]
fn a_fail_fast_build_refusal_names_the_failed_target_and_its_rerun_command() {
    let s = flaky_scenario("trimmed-fail-fast", "./cargo test", "new", "exit 1");
    noisy_cargo(
        &s,
        3,
        "'error: test failed, to rerun pass `-p shipping --test new`'",
    );
    let Verdict::NotReady { message, next } = steps::build(&s.ctx()) else {
        panic!("expected a refusal");
    };
    assert!(
        message.contains("[Left out 3 passing `test … ok` lines. The full log is `"),
        "{message}"
    );
    assert!(
        message.contains("test result: FAILED. 3 passed; 1 failed\n"),
        "{message}"
    );
    assert!(
        next.contains("rerun only the failed test targets `new` with `./cargo test --test new`."),
        "{next}"
    );
    // Output without passing lines stays as it was, with no note.
    noisy_cargo(
        &s,
        0,
        "'error: test failed, to rerun pass `-p shipping --lib`'",
    );
    let Verdict::NotReady { message, next } = steps::build(&s.ctx()) else {
        panic!("expected a refusal");
    };
    assert!(!message.contains("Left out"), "{message}");
    assert!(
        message.contains("test synthetic::inner ... ok\n"),
        "{message}"
    );
    // A failed library target names no integration target, so there is no rerun command.
    assert!(!next.contains("rerun only"), "{next}");
}

#[cfg(unix)]
#[test]
fn a_changed_shared_test_module_names_no_test_outside_the_change() {
    let s = flaky_scenario(
        "untouched-shared-module",
        "./cargo test --no-fail-fast",
        "passing",
        "echo 'test result: FAILED. 0 passed; 1 failed'; exit 101",
    );
    // Any test target can use a shared module, so the failed target may use the change.
    std::fs::create_dir_all(s.top.join("tests/common")).unwrap();
    std::fs::write(s.top.join("tests/common/mod.rs"), "// Synthetic helper.\n").unwrap();
    let message = refusal(steps::build(&s.ctx()), "failed with exit code 101");
    assert!(!message.contains("did not freeze or change"), "{message}");
    assert!(!s.state.join(adlc_packs::test_failure::FILE).exists());
}

#[cfg(unix)]
#[test]
fn a_failed_frozen_test_is_recorded_as_frozen_and_a_pass_clears_the_record() {
    let s = flaky_scenario(
        "frozen-failure",
        "./cargo test --no-fail-fast",
        "new",
        "exit 0",
    );
    let message = refusal(steps::build(&s.ctx()), "failed with exit code 101");
    assert!(!message.contains("did not freeze or change"), "{message}");
    let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
    let record = adlc_packs::test_failure::last(&s.state, &tree).unwrap();
    assert_eq!(record.frozen, ["new"]);
    assert!(!record.only_untouched());
    // The next check removes the old record first; a pass writes none.
    evidence_repo::write_executable(
        &s.top.join("cargo"),
        "#!/bin/sh\necho 'test missing ... ok'\necho 'test result: ok. 1 passed'\nexit 0\n",
        0o755,
    );
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert!(!s.state.join(adlc_packs::test_failure::FILE).exists());
}

#[cfg(unix)]
#[test]
fn a_test_command_stopped_at_its_time_limit_gets_no_rerun() {
    let s = flaky_scenario(
        "flaky-timeout",
        "./cargo test --no-fail-fast",
        "passing",
        "exit 0",
    );
    evidence_repo::write_executable(
        &s.top.join("cargo"),
        "#!/bin/sh\ncase \"$*\" in\n  *'--test passing'*) exit 0 ;;\nesac\nprintf '%s\\n' 'error: 1 target failed:' '    `--test passing`'\nexec sleep 30\n",
        0o755,
    );
    let message = refusal(
        steps::build(&s.budget(Duration::from_secs(3))),
        "failed with a timeout",
    );
    assert!(!message.contains("rerun"), "{message}");
    assert!(!s.state.join("output/build/test-rerun.log").exists());
    assert!(!s.state.join(steps::FLAKY_FILE).exists());
}

#[cfg(unix)]
#[test]
fn a_failed_frozen_test_is_never_rerun() {
    // tests/new.rs is the test that test-first froze for this run.
    let s = flaky_scenario(
        "flaky-frozen",
        "./cargo test --no-fail-fast",
        "new",
        "exit 0",
    );
    let message = refusal(steps::build(&s.ctx()), "failed with exit code 101");
    assert!(!message.contains("rerun"), "{message}");
    assert!(!s.state.join("output/build/test-rerun.log").exists());
    assert!(!s.state.join(steps::FLAKY_FILE).exists());
}

#[cfg(unix)]
#[test]
fn a_fail_fast_cargo_run_gets_no_rerun() {
    // Without --no-fail-fast, Cargo stops at the first failed target, so later
    // targets never ran and a rerun of the failed one proves nothing about them.
    let s = flaky_scenario("flaky-fail-fast", "./cargo test", "passing", "exit 0");
    refusal(steps::build(&s.ctx()), "failed with exit code 101");
    assert!(!s.state.join("output/build/test-rerun.log").exists());
    assert!(!s.state.join(steps::FLAKY_FILE).exists());
}

/// Replaces the fake `cargo` of a [`flaky_scenario`]. A run with `--test passing` passes.
/// Any other run executes the shell lines of `first` and exits with 101.
#[cfg(unix)]
fn first_run(s: &Scenario, first: &str) {
    evidence_repo::write_executable(
        &s.top.join("cargo"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n  *'--test passing'*) echo 'test result: ok. 1 passed'; exit 0 ;;\nesac\n{first}\nexit 101\n"
        ),
        0o755,
    );
}

/// The whole command fails for real and its rerun never starts.
#[cfg(unix)]
fn assert_no_rerun(s: &Scenario) {
    let message = refusal(steps::build(&s.ctx()), "failed with exit code 101");
    assert!(!message.contains("rerun of"), "{message}");
    assert!(!s.state.join("output/build/test-rerun.log").exists());
    assert!(!s.state.join("output/build/test-full.log").exists());
    assert!(!s.state.join(steps::FLAKY_FILE).exists());
}

#[cfg(unix)]
fn passing_scenario(label: &str) -> Scenario {
    flaky_scenario(
        label,
        "./cargo test --no-fail-fast",
        "passing",
        "echo 'test result: ok. 1 passed'; exit 0",
    )
}

#[cfg(unix)]
const ONLY_PASSING: &str =
    "printf '%s\\n' 'error: 1 target failed:' '    `-p shipping --test passing`' >&2";

#[cfg(unix)]
#[test]
fn a_flaky_pass_reads_the_failed_targets_from_the_whole_output() {
    // Cargo prints its lines on standard error: one line per failed target, then the list.
    let s = passing_scenario("flaky-whole-output");
    first_run(
        &s,
        &format!(
            "echo 'test missing ... ok'\necho 'test result: FAILED. 0 passed; 1 failed'\necho 'error: test failed, to rerun pass `-p shipping --test passing`' >&2\n{ONLY_PASSING}"
        ),
    );
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert!(s.state.join("output/build/test-rerun.log").exists());
    assert!(s.state.join(steps::FLAKY_FILE).exists());
}

#[cfg(unix)]
#[test]
fn a_second_failed_target_list_gets_no_rerun() {
    // tests/new.rs is frozen. Cargo's own list names it. A list below it names only an
    // unprotected target.
    for stream in ["", " >&2"] {
        let s = passing_scenario("flaky-two-lists");
        first_run(
            &s,
            &format!(
                "printf '%s\\n' 'error: 2 targets failed:' '    `-p shipping --test new`' '    `-p shipping --test passing`'{stream}\n{ONLY_PASSING}"
            ),
        );
        assert_no_rerun(&s);
    }
    // Two lists that name the same unprotected target get no rerun either.
    let s = passing_scenario("flaky-two-equal-lists");
    first_run(&s, &format!("{ONLY_PASSING}\n{ONLY_PASSING}"));
    assert_no_rerun(&s);
}

#[cfg(unix)]
#[test]
fn a_frozen_target_named_anywhere_in_the_output_gets_no_rerun() {
    // The last list names only an unprotected target, but an earlier line names the frozen
    // target as failed. Text in front of Cargo's words hides nothing.
    for line in [
        "error: test failed, to rerun pass `-p shipping --test new`",
        "noise error: test failed, to rerun pass `--test new`",
        "    `-p shipping --test new`",
    ] {
        for stream in ["", " >&2"] {
            let s = passing_scenario("flaky-named-frozen");
            first_run(&s, &format!("echo '{line}'{stream}\n{ONLY_PASSING}"));
            assert_no_rerun(&s);
        }
    }
    // A failed target that the last list leaves out gets no rerun, also when it is unprotected.
    let s = passing_scenario("flaky-named-other");
    first_run(
        &s,
        &format!("echo 'error: test failed, to rerun pass `--test other`' >&2\n{ONLY_PASSING}"),
    );
    assert_no_rerun(&s);
}

#[cfg(unix)]
#[test]
fn a_process_that_holds_the_output_after_the_test_command_exits_gets_no_rerun() {
    // The process writes nothing. It only keeps the output open past the settle time, so
    // it could have written below Cargo's list.
    let s = passing_scenario("flaky-late-output");
    first_run(&s, &format!("(sleep 0.3) &\n{ONLY_PASSING}"));
    assert_no_rerun(&s);
}

#[cfg(unix)]
#[test]
fn a_changed_test_helper_module_gets_no_rerun_of_the_failed_test_files() {
    // tests/common/mod.rs is no target of its own. Any failed target can use it, so the
    // failure can be the run's own.
    let s = passing_scenario("flaky-helper-module");
    std::fs::create_dir_all(s.top.join("tests/common")).unwrap();
    std::fs::write(s.top.join("tests/common/mod.rs"), "// Synthetic helper.\n").unwrap();
    assert_no_rerun(&s);
}

#[cfg(unix)]
#[test]
fn a_frozen_target_named_in_the_output_gets_no_rerun_by_name() {
    // The failed unit test is outside the change and would pass alone. A line with text in
    // front of Cargo's words names the frozen target `new` as failed too.
    let s = unit_flaky_scenario(
        "unit-flaky-named-frozen",
        &["lock::tests::free"],
        "echo 'test result: ok. 1 passed'; exit 0",
        "echo 'test result: ok. 2 passed'; exit 0",
    );
    let cargo = s.top.join("cargo");
    let script = std::fs::read_to_string(&cargo).unwrap();
    let forged = script.replace(
        "printf '%s\\n' 'running 2 tests'",
        "echo 'noise error: test failed, to rerun pass `-p shipping --test new`' >&2\nprintf '%s\\n' 'running 2 tests'",
    );
    assert_ne!(forged, script);
    evidence_repo::write_executable(&cargo, &forged, 0o755);
    assert_no_rerun(&s);
}

/// A fake fail-fast `cargo` whose first run fails in library unit tests `names` of package
/// `shipping`. `alone` is what the rerun of those tests alone does, and `again` what a later
/// run of the whole command does.
#[cfg(unix)]
fn unit_flaky_scenario(label: &str, names: &[&str], alone: &str, again: &str) -> Scenario {
    let s = flaky_scenario(label, "./cargo test", "passing", "exit 0");
    let marker = s.state.join("cargo-ran");
    let mut lines = vec![
        "running 2 tests".to_string(),
        String::new(),
        "failures:".into(),
    ];
    for name in names {
        lines.push(String::new());
        lines.push(format!("---- {name} stdout ----"));
        lines.push("    synthetic load failure".into());
    }
    lines.push(String::new());
    lines.push("failures:".into());
    lines.extend(names.iter().map(|name| format!("    {name}")));
    lines.push(String::new());
    lines.push(format!(
        "test result: FAILED. 0 passed; {} failed",
        names.len()
    ));
    lines.push(String::new());
    lines.push("error: test failed, to rerun pass `-p shipping --lib`".into());
    let quoted: Vec<String> = lines.iter().map(|line| format!("'{line}'")).collect();
    evidence_repo::write_executable(
        &s.top.join("cargo"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n  *'-- --exact'*) {alone} ;;\nesac\nif [ -f '{marker}' ]; then {again}; fi\ntouch '{marker}'\nprintf '%s\\n' {}\nexit 101\n",
            quoted.join(" "),
            marker = marker.display(),
        ),
        0o755,
    );
    s
}

#[cfg(unix)]
#[test]
fn a_failed_unit_test_outside_the_change_that_passes_alone_is_a_flaky_pass_by_name() {
    let s = unit_flaky_scenario(
        "unit-flaky-pass",
        &["lock::tests::free"],
        "echo 'test result: ok. 1 passed'; exit 0",
        "echo 'test missing ... ok'; echo 'test result: ok. 2 passed'; exit 0",
    );
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let output = s.state.join("output/build");
    for log in ["test.log", "test-rerun.log", "test-full.log"] {
        assert!(output.join(log).exists(), "{log}");
    }
    let record: adlc_evidence::FlakyEvidence =
        serde_json::from_slice(&std::fs::read(s.state.join(steps::FLAKY_FILE)).unwrap()).unwrap();
    assert_eq!(record.shape_problem(), None);
    let [rerun] = record.reruns.as_slice() else {
        panic!("one flaky command: {record:?}");
    };
    assert_eq!(rerun.command, "./cargo test");
    assert_eq!(rerun.failed, ["lock::tests::free"]);
    assert_eq!(
        rerun.rerun,
        "./cargo test -p shipping --lib -- --exact lock::tests::free && ./cargo test"
    );
    assert_eq!(rerun.exit, 101);
    assert!(rerun.first_log.contains("lock::tests::free"), "{rerun:?}");
    assert!(rerun.rerun_log.contains("2 passed"), "{rerun:?}");
    assert!(!s.state.join(adlc_packs::test_failure::FILE).exists());
}

#[cfg(unix)]
#[test]
fn a_failed_unit_test_outside_the_change_that_fails_alone_too_is_named_and_recorded() {
    let s = unit_flaky_scenario(
        "unit-flaky-real",
        &["lock::tests::free"],
        "echo 'test result: FAILED. 0 passed; 1 failed'; exit 101",
        "exit 0",
    );
    let Verdict::NotReady { message, next } = steps::build(&s.ctx()) else {
        panic!("expected a refusal");
    };
    for part in [
        "(`./cargo test -p shipping --lib -- --exact lock::tests::free`), failed too, so this is a real failure",
        "The failed tests `lock::tests::free` are tests that this run did not freeze or change.",
    ] {
        assert!(message.contains(part), "{part}: {message}");
    }
    assert!(
        next.contains("can still fail because of the change"),
        "{next}"
    );
    assert!(!s.state.join("output/build/test-full.log").exists());
    assert!(!s.state.join(steps::FLAKY_FILE).exists());
    let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
    let record = adlc_packs::test_failure::last(&s.state, &tree).unwrap();
    assert_eq!(record.tests.untouched, ["lock::tests::free"]);
    assert!(record.only_untouched() && !record.any_frozen());
}

#[cfg(unix)]
#[test]
fn a_fail_fast_flake_needs_the_whole_command_to_pass_once_more() {
    // The failed tests pass alone, but the whole command fails again: a real failure.
    let s = unit_flaky_scenario(
        "unit-flaky-whole",
        &["lock::tests::free"],
        "echo 'test result: ok. 1 passed'; exit 0",
        "echo 'test result: FAILED. 0 passed; 1 failed'; exit 101",
    );
    let message = refusal(steps::build(&s.ctx()), "failed with exit code 101");
    assert!(
        message.contains(
            "but the whole test command failed when it ran once more, so this is a real failure"
        ),
        "{message}"
    );
    assert!(s.state.join("output/build/test-full.log").exists());
    assert!(!s.state.join(steps::FLAKY_FILE).exists());
}

#[cfg(unix)]
#[test]
fn a_failed_unit_test_that_the_run_froze_or_changed_is_never_rerun() {
    // tests/new.rs, frozen at test-first, defines `missing`; the change defines `mine`.
    let s = unit_flaky_scenario(
        "unit-flaky-frozen",
        &["new_mod::tests::missing", "flaky::tests::mine"],
        "exit 0",
        "exit 0",
    );
    std::fs::write(
        s.top.join("src/flaky.rs"),
        "// Synthetic change.\n#[test]\nfn mine() {}\n",
    )
    .unwrap();
    let message = refusal(steps::build(&s.ctx()), "failed with exit code 101");
    assert!(!message.contains("real failure"), "{message}");
    assert!(!message.contains("did not freeze or change"), "{message}");
    assert!(!s.state.join("output/build/test-rerun.log").exists());
    let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
    let record = adlc_packs::test_failure::last(&s.state, &tree).unwrap();
    assert_eq!(record.tests.frozen, ["new_mod::tests::missing"]);
    assert_eq!(record.tests.changed, ["flaky::tests::mine"]);
    assert!(record.any_frozen() && !record.only_untouched());
}

/// Notices in the vectors are prefixes: the loader's own message follows them.
#[test]
fn team_lint_vectors_pass() {
    use adlc_packs::team_rules::TeamRules;
    for line in include_str!("../../../../conformance/vectors/review/team-lint.jsonl").lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        let to_map = |key: &str| {
            v[key]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, t)| (k.clone(), t.as_str().unwrap().to_string()))
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let guides = to_map("guides");
        let mut governed_by = to_map("governedBy");
        for path in guides.keys() {
            governed_by
                .entry(path.clone())
                .or_insert_with(|| path.clone());
        }
        let rules = TeamRules {
            guides,
            notices: vec![],
            governed_by,
        };
        let path = v["path"].as_str().unwrap().to_string();
        let text = v["text"].as_str().unwrap().as_bytes().to_vec();
        let lines = (1..=text.split(|b| *b == b'\n').count()).collect();
        let input = adlc_lint::Input {
            renamed_from: None,
            path,
            bytes: text,
            changed: Some(lines),
            test: false,
        };
        let team = adlc_packs::team_lint::docs(&rules, &[], std::slice::from_ref(&input)).unwrap();
        let expected: Vec<&str> = v["expect"]["notices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_str().unwrap())
            .collect();
        assert_eq!(
            team.notices.len(),
            expected.len(),
            "{}: {:?}",
            v["id"],
            team.notices
        );
        for (notice, prefix) in team.notices.iter().zip(&expected) {
            assert!(notice.starts_with(prefix), "{}: {notice}", v["id"]);
        }
        let mut linter = adlc_lint::Linter::load(team.docs).unwrap();
        let known = linter.ids();
        let report = linter.lint(&[input], &known, &adlc_lint::Limits::default());
        let found: Vec<_> = report
            .findings
            .iter()
            .filter(|f| f.rule.starts_with(adlc_packs::team_lint::RULE_PREFIX))
            .map(|f| f.rule.clone())
            .collect();
        assert_eq!(json!(found), v["expect"]["findings"], "{}", v["id"]);
    }
}

/// A scenario whose committed base config lists `globs` in `test.dataFiles`, with extra
/// top-level config keys from `extra`. The test command fails, as at test-first.
fn test_data_scenario(label: &str, globs: &[&str], extra: Value) -> Scenario {
    let s = Scenario::new(label, true, &support::file_check("missing-test"));
    let mut config = json!({"test":{
        "command":support::file_check("missing-test"),
        "dataFiles":globs,
    }});
    for (key, value) in extra.as_object().unwrap() {
        config[key] = value.clone();
    }
    std::fs::write(s.top.join(".adlc/config.json"), config.to_string()).unwrap();
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    s
}

#[test]
fn test_first_writes_and_freezes_test_data_from_the_base_config() {
    let s = test_data_scenario("test-data-freeze", &["testdata/*.jsonl"], json!({}));
    assert_eq!(
        steps::test_data_globs(&s.top, &s.state),
        ["testdata/*.jsonl"]
    );
    std::fs::create_dir_all(s.top.join("testdata")).unwrap();
    std::fs::write(s.top.join("testdata/cases.jsonl"), "{\"case\":1}\n").unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let frozen = adlc_packs::freeze::frozen_paths(&s.state).unwrap();
    assert!(
        frozen.iter().any(|path| path == "testdata/cases.jsonl"),
        "{frozen:?}"
    );
    assert!(frozen.iter().any(|path| path == ".adlc/config.json"));
}

#[test]
fn test_data_comes_only_from_the_base_config() {
    let s = Scenario::new(
        "test-data-worktree",
        true,
        &support::file_check("missing-test"),
    );
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    // The worktree config names the glob, but the run base does not.
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{
            "command":support::file_check("missing-test"),
            "dataFiles":["testdata/*.jsonl"],
        }})
        .to_string(),
    )
    .unwrap();
    assert!(steps::test_data_globs(&s.top, &s.state).is_empty());
    std::fs::create_dir_all(s.top.join("testdata")).unwrap();
    std::fs::write(s.top.join("testdata/cases.jsonl"), "{\"case\":1}\n").unwrap();
    refusal(steps::test_first(&s.ctx()), "No test file changed");
}

#[test]
fn test_first_refuses_a_matched_path_that_cannot_be_test_data() {
    let s = test_data_scenario(
        "test-data-protected",
        &["testdata/*.csv"],
        json!({"signals":{"trust-root-change":{"paths":["testdata/keys*.csv"]}}}),
    );
    std::fs::create_dir_all(s.top.join("testdata")).unwrap();
    std::fs::write(s.top.join("testdata/keys.csv"), "synthetic\n").unwrap();
    std::fs::write(
        s.top.join("tests/new.rs"),
        "#[test]\nfn missing() {\n    panic!(\"missing behaviour\");\n}\n",
    )
    .unwrap();
    let message = refusal(steps::test_first(&s.ctx()), "cannot be test data");
    assert!(message.contains("testdata/keys.csv"), "{message}");
    assert!(adlc_packs::freeze::frozen_paths(&s.state).is_err_or_empty());
}

#[test]
fn a_protected_data_file_that_a_test_needs_is_sent_to_build() {
    let s = test_data_scenario(
        "test-data-build-route",
        &["testdata/**/*.jsonl"],
        json!({"humanGates":{"floorPaths":["testdata/schema/**"]}}),
    );
    std::fs::create_dir_all(s.top.join("testdata/schema")).unwrap();
    std::fs::write(s.top.join("testdata/schema/rows.jsonl"), "{\"row\":1}\n").unwrap();
    std::fs::write(s.top.join("testdata/cases.jsonl"), "{\"case\":1}\n").unwrap();
    std::fs::write(
        s.top.join("tests/new.rs"),
        "#[test]\nfn missing() {\n    panic!(\"missing behaviour\");\n}\n",
    )
    .unwrap();
    let Verdict::NotReady { message, next } = steps::test_first(&s.ctx()) else {
        panic!("test-first changed a protected data file");
    };
    assert!(
        message.contains("`testdata/schema/rows.jsonl`"),
        "{message}"
    );
    assert!(!message.contains("cases.jsonl"), "{message}");
    assert!(next.ends_with(steps::WAITS_FOR_BUILD), "{next}");
    assert!(adlc_packs::freeze::frozen_paths(&s.state).is_err_or_empty());

    // Without the protected file, the test and its plain data freeze.
    std::fs::remove_file(s.top.join("testdata/schema/rows.jsonl")).unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let frozen = adlc_packs::freeze::frozen_paths(&s.state).unwrap();
    assert!(
        frozen.contains(&"testdata/cases.jsonl".to_string()),
        "{frozen:?}"
    );
    assert!(
        !frozen.iter().any(|path| path.contains("schema")),
        "{frozen:?}"
    );
}

trait ErrOrEmpty {
    fn is_err_or_empty(&self) -> bool;
}
impl<E> ErrOrEmpty for Result<Vec<String>, E> {
    fn is_err_or_empty(&self) -> bool {
        self.as_ref().map_or(true, Vec::is_empty)
    }
}

#[test]
fn an_invalid_test_data_glob_leaves_nothing_writable() {
    let s = test_data_scenario("test-data-invalid", &["testdata/**"], json!({}));
    assert!(steps::test_data_globs(&s.top, &s.state).is_empty());
    std::fs::create_dir_all(s.top.join("testdata")).unwrap();
    std::fs::write(s.top.join("testdata/cases.jsonl"), "{\"case\":1}\n").unwrap();
    let Verdict::NotReady { message, .. } = steps::test_first(&s.ctx()) else {
        panic!("an invalid base config must refuse");
    };
    assert!(message.contains("test.dataFiles"), "{message}");
}
