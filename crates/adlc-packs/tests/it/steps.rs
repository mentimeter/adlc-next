#[cfg(unix)]
use crate::evidence_repo;
#[path = "../support/go_step.rs"]
mod go_step;
#[path = "../support/lint_step.rs"]
mod lint_step;
#[path = "../support/python_step.rs"]
mod python_step;
#[path = "../support/repository_check_step.rs"]
mod repository_check_step;
#[path = "../support/runner_proof_step.rs"]
mod runner_proof_step;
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
use std::{path::PathBuf, time::Duration};

const RUN: &str = "T-00000000000000000000000000";

/// `build` runs the done-when checks first, then the test command. A failed check stops the
/// test command from starting (contract §6, "`build`: the order of the checks"). Each row:
/// name, test command, first check, the body of `./check` for a slow test command, the
/// step budget, the id and the exit of each command in run order, and the trace causes. An
/// evidence check runs no command (contract §4, "Evidence checks").
#[test]
fn build_records_the_test_and_each_check() {
    let pass = support::file_check("Cargo.toml");
    type Row<'a> = (
        &'a str,
        String,
        String,
        Option<&'a str>,
        Duration,
        Vec<(&'a str, Value)>,
        &'a [&'a str],
    );
    let rows: [Row; 4] = [
        (
            "every command passes",
            pass.clone(),
            pass.clone(),
            None,
            steps::STEP_BUDGET,
            vec![
                ("check-1", json!(0)),
                ("check-2", json!(0)),
                ("test", json!(0)),
            ],
            &[],
        ),
        (
            "an evidence check",
            pass.clone(),
            "pull-request: Cold and warm build times".into(),
            None,
            steps::STEP_BUDGET,
            vec![("check-2", json!(0)), ("test", json!(0))],
            &[],
        ),
        (
            "a slow test command",
            "./check".into(),
            pass.clone(),
            Some("touch .git/build-slow-started\nexec sleep 30"),
            Duration::from_secs(3),
            vec![
                ("check-1", json!(0)),
                ("check-2", json!(0)),
                ("test", json!("timeout")),
            ],
            &[steps::TIMED_OUT_CAUSE],
        ),
        (
            "a failed check",
            support::file_check("missing-test"),
            support::file_check("missing-check"),
            None,
            steps::STEP_BUDGET,
            vec![
                ("check-1", json!(1)),
                ("check-2", json!(0)),
                ("test", json!("not-run")),
            ],
            &["check-failed"],
        ),
    ];
    for (name, test, check, slow, budget, exits, causes) in rows {
        if slow.is_some() && !cfg!(unix) {
            continue;
        }
        let s = Scenario::new(
            &format!("trace-build-{}", name.replace(' ', "-")),
            false,
            &test,
        );
        s.spec(&check, &support::file_check("Cargo.lock"));
        #[cfg(unix)]
        if slow.is_some() {
            s.script("exit 0");
        }
        assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass, "{name}");
        #[cfg(unix)]
        if let Some(body) = slow {
            s.script(body);
        }
        let clock = slow.is_some().then(adlc_base::clock::Manual::new);
        let _clock = clock.as_ref().map(adlc_base::clock::Manual::install);
        let _advance = clock.as_ref().map(|clock| {
            support::AdvanceAfter::new(clock, s.top.join(".git/build-slow-started"), budget)
        });
        let (verdict, trace) = adlc_packs::trace::recording(|| steps::build(&s.budget(budget)));
        let records: Vec<_> = trace
            .commands
            .iter()
            .map(|command| {
                (
                    command["kind"].clone(),
                    command["id"].clone(),
                    command["exit"].clone(),
                )
            })
            .collect();
        let expected: Vec<_> = exits
            .into_iter()
            .map(|(id, exit)| {
                let kind = if id == "test" { "test" } else { "check" };
                (json!(kind), json!(id), exit)
            })
            .collect();
        assert_eq!(records, expected, "{name}");
        assert_eq!(trace.causes, causes, "{name}");
        if causes.is_empty() {
            assert_eq!(verdict, Verdict::Pass, "{name}");
        } else {
            let Verdict::NotReady { message, .. } = verdict else {
                panic!("{name}: expected a refusal, got {verdict:?}");
            };
            if name == "a failed check" {
                assert!(message.contains("Check 1 (`"), "{message}");
                assert!(
                    message.contains("ADLC did not run the test command `"),
                    "{message}"
                );
            }
        }
    }
}

/// A done-when check that fails with a log line about a missing program or module (contract
/// §6, "`build`: a check that fails for a missing tool"). Each row: name, the log line of
/// the check, and the tool that the refusal names. A line that shows no missing tool, and a
/// module that the repository holds, add no line and no report.
#[cfg(unix)]
#[test]
fn a_failed_check_that_shows_a_missing_tool_names_it_and_asks_for_a_report() {
    let rows: [(&str, &str, Option<&str>); 5] = [
        (
            "a program that is not found",
            "check: line 1: synthetic-runner: command not found",
            Some("synthetic-runner"),
        ),
        (
            "a Python module that is not installed",
            "python3: No module named synthetic_module",
            Some("synthetic_module"),
        ),
        (
            "a dotted Python module",
            "ModuleNotFoundError: No module named 'synthetic_module.sub'",
            Some("synthetic_module"),
        ),
        (
            "a module that the repository holds",
            "ModuleNotFoundError: No module named 'localmod'",
            None,
        ),
        ("a plain failure", "synthetic failure", None),
    ];
    let s = Scenario::new(
        "build-missing-tool",
        false,
        &support::file_check("Cargo.toml"),
    );
    std::fs::write(s.top.join("src/localmod.py"), "").unwrap();
    s.spec("./check", &support::file_check("Cargo.lock"));
    s.script("exit 0");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    for (name, line, tool) in rows {
        s.script(&format!("echo \"{line}\" >&2\nexit 1"));
        let Verdict::NotReady { message, next } = steps::build(&s.ctx()) else {
            panic!("{name}: expected a refusal");
        };
        assert!(
            message.contains("Check 1 (`./check`) failed"),
            "{name}: {message}"
        );
        assert_eq!(
            message.contains("is missing on this machine"),
            tool.is_some(),
            "{name}: {message}"
        );
        assert_eq!(
            next.contains("Call done with `reason` that names the missing tool"),
            tool.is_some(),
            "{name}: {next}"
        );
        if let Some(tool) = tool {
            assert!(
                message.contains(&format!("`{tool}` is missing")),
                "{name}: {message}"
            );
            assert!(
                next.contains("Do not install, upgrade or remove a tool"),
                "{name}: {next}"
            );
        }
    }
}

/// A Done-when check whose runner reports zero tests refuses `build` with its cause and
/// next action, and the selected test command does not start.
#[cfg(unix)]
#[test]
fn build_refuses_a_done_when_check_that_runs_no_test() {
    let s = Scenario::new("check-ran-no-test", false, "test -f Cargo.toml");
    evidence_repo::write_executable(
        &s.top.join("cargo"),
        "#!/bin/sh\nprintf '%s\\n' 'running 0 tests' '' 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.00s'\n",
        0o755,
    );
    s.spec(
        "./cargo test missing_filter",
        &support::file_check("Cargo.lock"),
    );
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let (verdict, trace) = adlc_packs::trace::recording(|| steps::build(&s.ctx()));
    let Verdict::NotReady { message, next } = verdict else {
        panic!("expected a refusal, got {verdict:?}");
    };
    assert!(
        message.contains("Check 1 (`./cargo test missing_filter`) exited 0")
            && message.contains("no test ran"),
        "{message}"
    );
    assert!(
        next.contains("Fix the filter of Check 1 (`./cargo test missing_filter`)")
            && next.contains("runs the test that proves Done-when line 1"),
        "{next}"
    );
    assert!(
        trace
            .causes
            .contains(&adlc_packs::done_when::CHECK_RAN_NO_TEST_CAUSE),
        "{:?}",
        trace.causes
    );
}

/// A passing build records each Done-when check result on the run base, and a second build
/// reuses the cached passing base run.
#[cfg(unix)]
#[test]
fn build_records_done_when_kinds_on_the_base_and_reuses_the_pass() {
    let s = Scenario::new("done-when-base-record", false, "test -f Cargo.toml");
    let count = s.state.join("base-check-runs");
    let script = format!(
        "#!/bin/sh\nif [ ! -f feature.txt ]; then\n  printf '%s\\n' base >> '{}'\n  printf '%s\\n' 'running 0 tests' '' 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.00s'\n  exit 0\nfi\nprintf '%s\\n' 'running 1 test' 'test feature ... ok' '' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n",
        count.display()
    );
    evidence_repo::write_executable(&s.top.join("cargo"), &script, 0o755);
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    std::fs::write(s.top.join("feature.txt"), "synthetic\n").unwrap();
    support::commit(&s.top);
    s.spec("./cargo test feature", &support::file_check("Cargo.lock"));
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let record: Value = serde_json::from_slice(
        &std::fs::read(s.state.join(adlc_packs::done_when::BASE_FILE)).unwrap(),
    )
    .unwrap();
    assert_eq!(record["schema"], "adlc.done-when-base/1");
    assert_eq!(record["checks"][0]["check"], 1);
    assert_eq!(record["checks"][0]["command"], "./cargo test feature");
    assert_eq!(record["checks"][0]["kind"], "passes-vacuous");
    assert_eq!(record["checks"][1]["kind"], "no-verdict");
    assert_eq!(std::fs::read_to_string(&count).unwrap().lines().count(), 1);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert_eq!(
        std::fs::read_to_string(&count).unwrap().lines().count(),
        1,
        "the second build reuses the cached passing base run"
    );
}

struct Scenario {
    top: PathBuf,
    state: PathBuf,
    required: bool,
    // Keep the guard last so its dependents drop first.
    _scratch: adlc_conformance::fixture::Scratch,
}
impl Scenario {
    /// A new scenario in a folder named after `label`. The test binary builds the base
    /// scenario once for each `required` and `command`, into a template, and each call copies
    /// it.
    fn new(label: &str, required: bool, command: &str) -> Self {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        required.hash(&mut hasher);
        command.hash(&mut hasher);
        let name = format!("steps-scenario-{:016x}", hasher.finish());
        let template = Self::template(&name, || {
            Self::build_new("steps-scenario-template", required, command)
        });
        Self::from_template(template, label)
    }
    /// Builds a new scenario in a folder named after `label`. Only [`Self::new`] and a build
    /// of a template call it directly; other tests copy a template.
    fn build_new(label: &str, required: bool, command: &str) -> Self {
        let scratch = support::scratch(label);
        let top = scratch.path.clone();
        support::fixture(&top);
        let state = top.join(".git/adlc-next/runs").join(RUN);
        std::fs::create_dir_all(&state).unwrap();
        changes::record_base(&top, &state).unwrap();
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({"test":{"command":command,"selection":"configured"}}).to_string(),
        )
        .unwrap();
        support::commit_config(&top);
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
        adlc_packs::test_record::accept_planner_ticket(&scenario.top, RUN, &scenario.state)
            .unwrap();
        scenario
    }
    /// A copy of the scenario that `build` makes. The test binary runs `build` once, for the
    /// first caller of `name`, and copies its folder for each caller, in a new folder named
    /// after `label`.
    fn prepared(name: &str, label: &str, build: impl FnOnce() -> Self) -> Self {
        let template = Self::template(name, build);
        Self::from_template(template, label)
    }
    /// Copies `template` into a new folder named after `label`.
    fn from_template(template: crate::template::Template, label: &str) -> Self {
        let scratch = adlc_conformance::target_scratch!(&format!("pack-{label}"));
        let top = scratch.path.clone();
        crate::template::copy(&template.path, &top);
        // The copy has new file times, so git checks each file again once, as after a checkout.
        let refresh = adlc_conformance::test_env::git()
            .args(["update-index", "-q", "--refresh"])
            .current_dir(&top)
            .output()
            .unwrap();
        assert!(
            refresh.status.success(),
            "git update-index --refresh: {}",
            String::from_utf8_lossy(&refresh.stderr)
        );
        Self {
            state: top.join(".git/adlc-next/runs").join(RUN),
            top,
            required: template.note == "true",
            _scratch: scratch,
        }
    }
    /// The template of [`Self::new`] and [`Self::prepared`]. Its name also holds a digest of
    /// the Rust test repository, which [`support::fixture`] reads at run time.
    fn template(name: &str, build: impl FnOnce() -> Self) -> crate::template::Template {
        use crate::template;
        let source = support::rust_repo();
        let name = format!("{name}-{:016x}", template::digest(&source));
        template::prepared(&name, |tree| {
            let s = build();
            // Cargo's build output is no part of the scenario.
            let _ = std::fs::remove_dir_all(s.top.join("target"));
            assert_no_folder_name(
                &s.top,
                &s.state.join("output"),
                s.top.file_name().unwrap().to_str().unwrap(),
            );
            template::copy(&s.top, tree);
            s.required.to_string()
        })
    }
    fn ctx(&self) -> Ctx<'_> {
        self.budget(steps::STEP_BUDGET)
    }
    fn budget(&self, budget: Duration) -> Ctx<'_> {
        Ctx {
            top: &self.top,
            run: RUN,
            folder: RUN,
            run_dir: &self.state,
            deadline: adlc_base::clock::now() + budget,
            tests_required: self.required,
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
    /// A spec with two outcomes. A check that starts with `pull-request:` is an evidence
    /// check; any other check is a command.
    fn spec(&self, one: &str, two: &str) {
        let line = |check: &str| {
            if check.starts_with("pull-request:") {
                check.to_owned()
            } else {
                format!("`{check}`")
            }
        };
        let (one, two) = (line(one), line(two));
        std::fs::write(self.top.join(".adlc/changes").join(RUN).join("spec.md"),
            format!("# Checks\n\n## Intent\nVerify the change.\n\n## Done when\nFirst outcome.\nSecond outcome.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: {one}\nCheck 2: {two}\n")).unwrap();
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
/// Asserts that no text file under `root`, outside the git object store and the command logs
/// at `logs`, names the folder `folder`, so a copy of the folder at another path needs no
/// rewrite of its files.
fn assert_no_folder_name(root: &std::path::Path, logs: &std::path::Path, folder: &str) {
    fn walk(root: &std::path::Path, logs: &std::path::Path, dir: &std::path::Path, folder: &str) {
        if dir == root.join(".git/objects") || dir == logs {
            return;
        }
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                walk(root, logs, &path, folder);
            } else if let Ok(text) = std::fs::read_to_string(&path) {
                assert!(
                    !text.contains(folder),
                    "the scenario template file {} holds its folder name {folder}",
                    path.display()
                );
            }
        }
    }
    walk(root, logs, root, folder);
}

fn scoped_scenario() -> Scenario {
    let s = Scenario::new(
        "scoped-test-command",
        true,
        &support::file_check("missing-full-command"),
    );
    std::fs::write(s.top.join(".adlc/config.json"), json!({"test":{
        "command":support::file_check("missing-full-command"),
        "selection":"configured",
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

/// At `test-first`, a changed test module of a Cargo test target limits the command to
/// that target and a filter for the module (contract §11.1, "Cargo test targets at
/// `test-first`"). A filter that matches no failing test cannot pass the step. Each row:
/// name, what the fake Cargo does after it saves its arguments, and whether the step passes.
#[cfg(unix)]
#[test]
fn test_first_limits_cargo_to_the_changed_test_module() {
    for (name, body, passes) in [
        (
            "a failing test in the module",
            "echo 'test foo::missing ... FAILED'; exit 101",
            true,
        ),
        ("a filter that matches no test", "exit 0", false),
    ] {
        let s = Scenario::new(
            &format!("module-filter-{}", name.replace(' ', "-")),
            true,
            "./cargo test",
        );
        std::fs::create_dir_all(s.top.join("tests/it")).unwrap();
        std::fs::write(s.top.join("tests/it/main.rs"), "mod foo;\n").unwrap();
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        evidence_repo::write_executable(
            &s.top.join("cargo"),
            &format!("#!/bin/sh\nprintf '%s\\n' \"$*\" > .git/cargo-args\n{body}\n"),
            0o755,
        );
        std::fs::write(
            s.top.join("tests/it/foo.rs"),
            "#[test]\nfn missing() {\n    panic!(\"missing behaviour\");\n}\n",
        )
        .unwrap();
        let verdict = steps::test_first(&s.ctx());
        let args = std::fs::read_to_string(s.top.join(".git/cargo-args")).unwrap();
        assert_eq!(args.trim_end(), "test --test it -- foo::", "{name}");
        if passes {
            assert_eq!(verdict, Verdict::Pass, "{name}");
        } else {
            let message = refusal(verdict, "./cargo test --test it -- foo::");
            assert!(message.contains("must fail first"), "{name}: {message}");
        }
    }
}

#[cfg(unix)]
#[test]
fn test_first_narrows_cargo_targets_with_test_data_and_falls_back_when_narrowed_passes() {
    for (name, body, expected_runs) in [
        (
            "narrowed code test fails without running the full suite",
            "echo 'test foo::missing ... FAILED'; exit 101",
            vec!["test --test it -- foo::"],
        ),
        (
            "narrowed code test passes so data file falls back to full suite",
            "if [ \"$*\" = 'test --test it -- foo::' ]; then exit 0; fi\necho 'test data::case ... FAILED'; exit 101",
            vec!["test --test it -- foo::", "test"],
        ),
    ] {
        let s = Scenario::new(
            &format!("data-narrow-{}", name.replace(' ', "-")),
            true,
            "./cargo test",
        );
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({
                "test": {"command": "./cargo test", "dataFiles": ["testdata/*.jsonl"]},
                "staticChecks": {"rust/check": "true"}
            })
            .to_string(),
        )
        .unwrap();
        std::fs::create_dir_all(s.top.join("tests/it")).unwrap();
        std::fs::write(s.top.join("tests/it/main.rs"), "mod foo;\n").unwrap();
        std::fs::create_dir_all(s.top.join("testdata")).unwrap();
        std::fs::write(s.top.join("testdata/cases.jsonl"), "{\"id\":\"base\"}\n").unwrap();
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        evidence_repo::write_executable(
            &s.top.join("cargo"),
            &format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> .git/cargo-args\n{body}\n"),
            0o755,
        );
        std::fs::write(
            s.top.join("tests/it/foo.rs"),
            "#[test]\nfn missing() {\n    panic!(\"missing behaviour\");\n}\n",
        )
        .unwrap();
        std::fs::write(
            s.top.join("testdata/cases.jsonl"),
            "{\"id\":\"base\"}\n{\"id\":\"new\"}\n",
        )
        .unwrap();
        let verdict = steps::test_first(&s.ctx());
        assert_eq!(verdict, Verdict::Pass, "{name}");
        let args = std::fs::read_to_string(s.top.join(".git/cargo-args")).unwrap();
        let runs: Vec<&str> = args.lines().collect();
        assert_eq!(runs, expected_runs, "{name}");
    }
}

#[cfg(unix)]
#[test]
fn test_first_runs_format_and_lint_before_the_test_command() {
    // Format check failure skips the test command.
    {
        let s = Scenario::new("format-before-test", true, "./run-test");
        s.script("printf 'tests/new.rs\\n'\nexit 1");
        evidence_repo::write_executable(
            &s.top.join("run-test"),
            "#!/bin/sh\ntouch .git/test-ran\nexit 1\n",
            0o755,
        );
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({
                "test": {"command": "./run-test"},
                "repositoryChecks": [{"name": "format", "kind": "format", "command": "./check"}]
            })
            .to_string(),
        )
        .unwrap();
        support::commit_config(&s.top);
        std::fs::write(s.top.join("tests/new.rs"), "#[test]\nfn missing() {}\n").unwrap();
        refusal(steps::test_first(&s.ctx()), "Unformatted test files");
        assert!(
            !s.top.join(".git/test-ran").exists(),
            "format failure should refuse before running the test command"
        );
    }
    // In-process adlc-lint failure skips both the compile check and the test command.
    {
        let s = Scenario::new("lint-before-test", true, "./run-test");
        evidence_repo::write_executable(
            &s.top.join("run-test"),
            "#!/bin/sh\ntouch .git/test-ran\nexit 1\n",
            0o755,
        );
        evidence_repo::write_executable(
            &s.top.join("run-check"),
            "#!/bin/sh\ntouch .git/check-ran\nexit 0\n",
            0o755,
        );
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({
                "test": {"command": "./run-test"},
                "staticChecks": {"rust/check": "./run-check"}
            })
            .to_string(),
        )
        .unwrap();
        support::commit_config(&s.top);
        // adlc-lint-ignore run-data-reference -- Synthetic fixture text to verify adlc-lint runs before tests in test-first.
        let bad_test = "#[test]\nfn bad() {\n    let _ = \".adlc/changes/T-1/spec.md\";\n}\n";
        std::fs::write(s.top.join("tests/new.rs"), bad_test).unwrap();
        refusal(steps::test_first(&s.ctx()), "run-data-reference");
        assert!(
            !s.top.join(".git/check-ran").exists(),
            "in-process adlc-lint failure should refuse before spawning the compile check"
        );
        assert!(
            !s.top.join(".git/test-ran").exists(),
            "adlc-lint failure should refuse before running the test command"
        );
    }
}

/// With `test.broadTests` set to `ci`, `build` limits a Cargo test command to the targets
/// of the changed tests, as `test-first` does. CI runs the broad tests (contract §11,
/// "Broad tests in CI"). Without the setting, `build` runs the command as configured.
/// Each row: name, the extra `test` settings, and the arguments that Cargo gets at build.
#[cfg(unix)]
#[test]
fn build_limits_cargo_to_the_changed_tests_only_when_ci_runs_the_broad_tests() {
    for (name, extra, expected) in [
        ("broad tests run locally", json!({}), "test --no-fail-fast"),
        (
            "broad tests run in CI",
            json!({"broadTests":"ci","ciChecks":["tests"]}),
            "test --test new",
        ),
    ] {
        let s = Scenario::new(
            &format!("broad-tests-{}", name.replace(' ', "-")),
            true,
            "./cargo test",
        );
        let mut test = json!({"command":"./cargo test","selection":"configured"});
        for (key, value) in extra.as_object().unwrap() {
            test[key] = value.clone();
        }
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({ "test": test }).to_string(),
        )
        .unwrap();
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        std::fs::write(s.top.join(".git/cargo-exit"), "101").unwrap();
        evidence_repo::write_executable(
            &s.top.join("cargo"),
            "#!/bin/sh\nprintf '%s\\n' \"$*\" > .git/cargo-args\nexit_code=$(cat .git/cargo-exit)\nif [ \"$exit_code\" = 0 ]; then echo 'test missing ... ok'; else echo 'test missing ... FAILED'; fi\nexit \"$exit_code\"\n",
            0o755,
        );
        s.red();
        std::fs::write(s.top.join(".git/cargo-exit"), "0").unwrap();
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{name}");
        let args = std::fs::read_to_string(s.top.join(".git/cargo-args")).unwrap();
        assert_eq!(args.trim_end(), expected, "{name}");
        // The review quick rerun has the same limit as build.
        let review = steps::review_selected(
            &s.ctx(),
            &["tests/new.rs".to_string()],
            adlc_packs::config::At::Run(&s.state),
        )
        .unwrap()
        .unwrap();
        let expected_command = format!("./cargo {expected}");
        assert_eq!(review.commands(), [expected_command.as_str()], "{name}");
    }
    broad_ci_data_file_cases();
    inert_file_cases();
    mixed_change_narrowing_cases();
    selected_build_cases();
    selected_result_certainty_cases();
    selected_runner_wrapper_cases();
    related_opt_in_cases();
    auto_selection_cases();
    run_time_path_cases();
    turbo_affected_cases();
}

/// With `test.broadTests` set to `ci`, a changed test data file stops narrowing only for the
/// scope command that covers it. Another selected command narrows on its own changed test
/// module. A data file that no scope covers keeps `test.command` as configured. With local
/// broad tests, the selected commands run as configured. Each row: name, whether CI runs the
/// broad tests, whether a scope covers the data file, the Cargo arguments of each run, the
/// `testNarrowFallback` entries, and the data file named by the whole-suite notice.
#[cfg(unix)]
fn broad_ci_data_file_cases() {
    type Row<'a> = (
        &'a str,
        bool,
        bool,
        &'a [&'a str],
        &'a [&'a str],
        Option<&'a str>,
    );
    let rows: [Row; 3] = [
        (
            "a covered data file limits only its own scope",
            true,
            true,
            &[
                "test --offline",
                "test --offline -p shipping --test it -- signals::",
            ],
            &["data-file:testdata/cases.jsonl"],
            None,
        ),
        (
            "an uncovered data file runs test.command as configured",
            true,
            false,
            &["test --no-fail-fast"],
            &["data-file:testdata/cases.jsonl"],
            Some("testdata/cases.jsonl"),
        ),
        (
            "local broad tests keep the selected commands as configured",
            false,
            true,
            &["test --offline", "test --offline -p shipping"],
            &[],
            None,
        ),
    ];
    for (name, ci, covered, expected_runs, expected_fallbacks, notice_file) in rows {
        let s = Scenario::new(
            &format!("broad-ci-data-{}", name.replace(' ', "-")),
            false,
            "./cargo test",
        );
        let mut test = json!({
            "command": "./cargo test",
            "selection": "configured",
            "dataFiles": ["testdata/*.jsonl"],
            "scopes": [
                {"paths": ["tests/it/**"], "command": "./cargo test --offline -p shipping"}
            ]
        });
        if covered {
            test["scopes"].as_array_mut().unwrap().insert(
                0,
                json!({"paths": ["testdata/**"], "command": "./cargo test --offline"}),
            );
        }
        if ci {
            test["broadTests"] = json!("ci");
            test["ciChecks"] = json!(["tests"]);
        }
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({ "test": test }).to_string(),
        )
        .unwrap();
        std::fs::create_dir_all(s.top.join("tests/it")).unwrap();
        std::fs::write(s.top.join("tests/it/main.rs"), "mod signals;\n").unwrap();
        std::fs::write(
            s.top.join("tests/it/signals.rs"),
            "#[test]\nfn signals() {}\n",
        )
        .unwrap();
        std::fs::create_dir_all(s.top.join("testdata")).unwrap();
        std::fs::write(s.top.join("testdata/cases.jsonl"), "{\"id\":\"base\"}\n").unwrap();
        evidence_repo::write_executable(
            &s.top.join("cargo"),
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> .git/cargo-args\necho 'test missing ... ok'\nexit 0\n",
            0o755,
        );
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass, "{name}");
        let _ = std::fs::remove_file(s.top.join(".git/cargo-args"));
        std::fs::write(
            s.top.join("testdata/cases.jsonl"),
            "{\"id\":\"base\"}\n{\"id\":\"new\"}\n",
        )
        .unwrap();
        std::fs::write(
            s.top.join("tests/it/signals.rs"),
            "#[test]\nfn signals() { assert_eq!(1, 2); }\n",
        )
        .unwrap();
        support::commit(&s.top);
        let (verdict, trace) = adlc_packs::trace::recording(|| steps::build(&s.ctx()));
        assert_eq!(verdict, Verdict::Pass, "{name}");
        let args = std::fs::read_to_string(s.top.join(".git/cargo-args")).unwrap();
        let runs: Vec<&str> = args.lines().collect();
        assert_eq!(runs, expected_runs, "{name}");
        assert_eq!(
            trace
                .narrow_fallbacks
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            expected_fallbacks,
            "{name}"
        );
        if !expected_fallbacks.is_empty() {
            assert!(
                trace.causes.contains(&"test-narrow-fallback"),
                "{name}: {:?}",
                trace.causes
            );
        }
        let notice = steps::whole_suite_build_notice(&s.ctx());
        if let Some(file) = notice_file {
            let notice = notice.unwrap_or_else(|| panic!("{name}: expected a whole-suite notice"));
            assert!(
                notice.contains("no `test.scopes` entry covers")
                    && notice.contains(&format!("`{file}`")),
                "{name}: {notice}"
            );
        } else {
            assert_eq!(notice, None, "{name}");
        }
    }
}

/// `build` runs no test command for a document or an image, which changes no test result by
/// itself, in `ci` and in `local` mode. With other changed files it runs only the commands
/// for those files. The whole-suite notice never names an inert file (contract §11, "Scoped
/// test commands", rule 8). A CI-only file (`test.ciOnlyPaths`, with `ci`) selects no test
/// command either, and the scope evidence names it; the notice names the cheapest fitting
/// fix first ("Broad tests in CI"). Each row: name, whether CI runs the broad tests, the
/// changed files, the Cargo arguments of each run, the file that the whole-suite notice
/// names, and the fix that the notice names before a scope.
#[cfg(unix)]
fn inert_file_cases() {
    type Row<'a> = (
        &'a str,
        bool,
        &'a [&'a str],
        &'a [&'a str],
        Option<&'a str>,
        Option<&'a str>,
    );
    let rows: [Row; 12] = [
        ("a document, CI", true, &["AGENTS.md"], &[], None, None),
        ("a document, local", false, &["AGENTS.md"], &[], None, None),
        (
            "a document and an image, local",
            false,
            &["docs/guide.md", "docs/shape.png"],
            &[],
            None,
            None,
        ),
        (
            "a document and a covered file, CI",
            true,
            &["README.md", "src/lib.rs"],
            &["test --offline -p shipping"],
            None,
            None,
        ),
        (
            "a document and a covered file, local",
            false,
            &["README.md", "src/lib.rs"],
            &["test --offline -p shipping"],
            None,
            None,
        ),
        (
            "a document and an uncovered code file, CI",
            true,
            &["README.md", "benches/speed.rs"],
            &["test --no-fail-fast"],
            Some("benches/speed.rs"),
            None,
        ),
        (
            "a document and an uncovered code file, local",
            false,
            &["README.md", "benches/speed.rs"],
            &["test --no-fail-fast"],
            Some("benches/speed.rs"),
            Some("set `test.broadTests` to `\"ci\"`"),
        ),
        (
            "a CI-only file, CI",
            true,
            &[".github/workflows/ci.yml"],
            &[],
            None,
            None,
        ),
        (
            "a CI-only file and a covered file, CI",
            true,
            &[".github/workflows/ci.yml", "src/lib.rs"],
            &["test --offline -p shipping"],
            None,
            None,
        ),
        (
            "a CI-only file and an inert file, CI",
            true,
            &[".github/workflows/ci.yml", "README.md"],
            &[],
            None,
            None,
        ),
        (
            "a file that no pack owns, CI",
            true,
            &["Makefile"],
            &["test --no-fail-fast"],
            Some("Makefile"),
            Some("list `Makefile` in `test.ciOnlyPaths`"),
        ),
        (
            "a file that no pack owns, local",
            false,
            &["Makefile"],
            &["test --no-fail-fast"],
            Some("Makefile"),
            Some(
                "set `test.broadTests` to `\"ci\"` with `test.ciChecks` on the base branch and list `Makefile` in `test.ciOnlyPaths`",
            ),
        ),
    ];
    for (name, ci, changed, expected_runs, notice_file, fix) in rows {
        let s = Scenario::new(
            &format!("inert-{}", name.replace([' ', ','], "-")),
            false,
            "./cargo test",
        );
        let mut test = json!({
            "command": "./cargo test",
            "selection": "configured",
            "scopes": [
                {"paths": ["src/**"], "command": "./cargo test --offline -p shipping"}
            ]
        });
        if ci {
            test["broadTests"] = json!("ci");
            test["ciChecks"] = json!(["tests"]);
            test["ciOnlyPaths"] = json!([".github/**"]);
        }
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({ "test": test }).to_string(),
        )
        .unwrap();
        evidence_repo::write_executable(
            &s.top.join("cargo"),
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> .git/cargo-args\necho 'test missing ... ok'\nexit 0\n",
            0o755,
        );
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        assert_eq!(
            steps::prepare_without_test_first(&s.ctx()),
            Verdict::Pass,
            "{name}"
        );
        for (index, path) in changed.iter().enumerate() {
            let path = s.top.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let text = if path.extension().is_some_and(|ext| ext == "rs") {
                format!("pub fn changed_{index}() {{}}\n")
            } else {
                format!("changed {index}\n")
            };
            std::fs::write(path, text).unwrap();
        }
        support::commit(&s.top);
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{name}");
        let args = std::fs::read_to_string(s.top.join(".git/cargo-args")).unwrap_or_default();
        assert_eq!(args.lines().collect::<Vec<_>>(), expected_runs, "{name}");
        // The scope evidence names each CI-only file that selected no test command.
        let ci_only: Vec<&str> = changed
            .iter()
            .copied()
            .filter(|path| ci && path.starts_with(".github/"))
            .collect();
        let evidence = steps::statement_test_scope(&s.top, &s.state)
            .unwrap()
            .and_then(|scope| scope.get("ciOnly").cloned());
        assert_eq!(
            evidence,
            (!ci_only.is_empty()).then(|| json!(ci_only)),
            "{name}"
        );
        let notice = steps::whole_suite_build_notice(&s.ctx());
        match notice_file {
            Some(file) => {
                let notice =
                    notice.unwrap_or_else(|| panic!("{name}: expected a whole-suite notice"));
                assert!(
                    notice.contains(&format!("`{file}`")) && !notice.contains("README.md"),
                    "{name}: {notice}"
                );
                // The cheapest fitting fix comes first; a new scope is always the last one.
                let scope = notice.find("add a `test.scopes` entry").expect(name);
                match fix {
                    Some(fix) => {
                        let at = notice
                            .find(fix)
                            .unwrap_or_else(|| panic!("{name}: {notice}"));
                        assert!(at < scope, "{name}: {notice}");
                    }
                    None => assert!(!notice.contains("ciOnlyPaths"), "{name}: {notice}"),
                }
            }
            None => assert_eq!(notice, None, "{name}"),
        }
    }
}

/// A review fix with a changed test module, a `#[path]` support module of a harness, a
/// library source file with inline tests, an untested source file and a documentation file
/// narrows the multi-crate scope command per file. The data file keeps its planning scope
/// command as configured. Build narrows the same mixed change, and the review rerun with no
/// kept selection runs the same narrowed commands and never the four-crate command.
#[cfg(unix)]
fn mixed_change_narrowing_cases() {
    let s = Scenario::new(
        "mixed-change-narrowing",
        true,
        "./cargo test --workspace --offline",
    );
    std::fs::write(
        s.top.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/*\"]\n\n[workspace.package]\nversion = \"0.0.0\"\n",
    )
    .unwrap();
    for (dir, name) in [
        ("crates/adlc-conformance", "adlc-conformance"),
        ("crates/adlc", "adlc"),
        ("crates/adlc-next", "adlc-next"),
        ("crates/adlc-schema", "adlc-schema"),
    ] {
        std::fs::create_dir_all(s.top.join(dir).join("src")).unwrap();
        std::fs::write(
            s.top.join(dir).join("Cargo.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2024\"\n"),
        )
        .unwrap();
    }
    let put = |path: &str, text: &str| {
        let path = s.top.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    put(
        "crates/adlc/src/lib.rs",
        "mod practice_records;\npub fn core() {}\n",
    );
    put(
        "crates/adlc/src/practice_records.rs",
        "pub fn record() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn practice() {}\n}\n",
    );
    put("crates/adlc-next/src/lib.rs", "pub fn next() {}\n");
    put(
        "crates/adlc-next/tests/signals/main.rs",
        "#[path = \"../support/shared_steps.rs\"]\nmod existing_steps;\nmod signals;\n",
    );
    put(
        "crates/adlc-next/tests/signals/signals.rs",
        "#[test]\nfn signal() {}\n",
    );
    put(
        "crates/adlc-next/tests/support/shared_steps.rs",
        "pub fn helper() {}\n",
    );
    put("crates/adlc-schema/src/lib.rs", "pub fn schema() {}\n");
    put(
        "crates/adlc-conformance/src/lib.rs",
        "pub fn conformance() {}\n",
    );
    put("docs/contract.md", "# Contract\n");
    put(
        "conformance/vectors/planning/practices.jsonl",
        "{\"id\":\"base\"}\n",
    );
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({
            "test": {
                "command": "./cargo test --workspace --offline",
                "dataFiles": ["conformance/vectors/**/*.jsonl"],
                "selection": "auto",
                "broadTests": "ci",
                "ciChecks": ["rust (ubuntu-latest)"],
                "scopes": [
                    {
                        "paths": [
                            "crates/adlc-conformance/**",
                            "crates/adlc/**",
                            "crates/adlc-next/**",
                            "crates/adlc-schema/**",
                            "docs/**"
                        ],
                        "command": "./cargo test --offline -p adlc-conformance -p adlc -p adlc-next -p adlc-schema"
                    },
                    {
                        "paths": ["conformance/vectors/planning/**"],
                        "command": "./cargo test --offline -p adlc-conformance -p adlc -p adlc-next -p adlc-schema -p adlc-ticket -- --exact planning::practices"
                    }
                ]
            }
        })
        .to_string(),
    )
    .unwrap();
    evidence_repo::write_executable(
        &s.top.join("cargo"),
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> .git/cargo-args\necho 'test missing ... ok'\nexit 0\n",
        0o755,
    );
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    let changed = [
        "crates/adlc-next/tests/signals/signals.rs",
        "crates/adlc-next/tests/support/shared_steps.rs",
        "crates/adlc/src/practice_records.rs",
        "crates/adlc-schema/src/lib.rs",
        "docs/contract.md",
        "conformance/vectors/planning/practices.jsonl",
    ];
    put(
        "crates/adlc-next/tests/signals/signals.rs",
        "#[test]\nfn signal() {\n    assert_eq!(1, 1);\n}\n",
    );
    put(
        "crates/adlc-next/tests/support/shared_steps.rs",
        "pub fn helper() -> u32 { 1 }\n",
    );
    put(
        "crates/adlc/src/practice_records.rs",
        "pub fn record() -> u32 { 1 }\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn practice() {}\n}\n",
    );
    put(
        "crates/adlc-schema/src/lib.rs",
        "pub fn schema() -> u32 { 1 }\n",
    );
    put("docs/contract.md", "# Contract\n\nChanged.\n");
    put(
        "conformance/vectors/planning/practices.jsonl",
        "{\"id\":\"base\"}\n{\"id\":\"new\"}\n",
    );
    support::commit(&s.top);
    let frozen_at = support::git(&s.top, &["rev-parse", "HEAD"]);
    let mut ctx = s.ctx();
    ctx.frozen_at = Some(frozen_at);
    let narrowed = "./cargo test --offline -p adlc-next --test signals";
    let library = "./cargo test --offline -p adlc --lib -- practice_records::";
    let planning = "./cargo test --offline -p adlc-conformance -p adlc -p adlc-next -p adlc-schema -p adlc-ticket -- --exact planning::practices";
    // Build narrows the same mixed change. The whole target and the library filter run in
    // separate commands, so one target's filter never applies to another target.
    assert_eq!(steps::build(&ctx), Verdict::Pass, "build");
    let args = std::fs::read_to_string(s.top.join(".git/cargo-args")).unwrap();
    let build_args = [narrowed, library, planning].map(|command| {
        command
            .strip_prefix("./cargo ")
            .expect("the stub logs cargo's arguments")
    });
    assert_eq!(
        args.lines().collect::<Vec<_>>(),
        build_args,
        "build narrowed commands"
    );
    // The review rerun with no kept selection runs the same narrowed commands.
    let paths: Vec<String> = changed.iter().map(|path| (*path).to_string()).collect();
    let selected = steps::review_selected(&s.ctx(), &paths, adlc_packs::config::At::Run(&s.state))
        .unwrap()
        .unwrap();
    assert_eq!(
        selected.commands(),
        [narrowed, library, planning],
        "review rerun commands"
    );
    match steps::review_selection(&s.ctx()).unwrap() {
        Some(Err(reason)) => assert_eq!(reason, "build ran the configured tests"),
        other => panic!("expected no kept selection, got {other:?}"),
    }
}

/// A changed test harness that only gains a plain `mod` line narrows the Cargo command to
/// the added modules at `test-first` and at `build` with `broadTests: "ci"`.
/// Each row: name, whether CI runs the broad tests, and the Cargo arguments expected.
#[cfg(unix)]
#[test]
fn a_changed_harness_limits_test_first_and_build_ci_to_the_added_modules() {
    for (name, ci, expected) in [
        ("test-first", false, "test --test it -- new:: old::"),
        ("build with ci", true, "test --test it -- new:: old::"),
    ] {
        let s = Scenario::new(
            &format!("harness-ci-{}", name.replace(' ', "-")),
            true,
            "./cargo test",
        );
        let mut test = json!({"command":"./cargo test","selection":"configured"});
        if ci {
            test["broadTests"] = json!("ci");
            test["ciChecks"] = json!(["tests"]);
        }
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({ "test": test }).to_string(),
        )
        .unwrap();
        std::fs::create_dir_all(s.top.join("tests/it")).unwrap();
        std::fs::write(s.top.join("tests/it/main.rs"), "mod old;\n").unwrap();
        std::fs::write(s.top.join("tests/it/old.rs"), "#[test]\nfn old() {}\n").unwrap();
        evidence_repo::write_executable(
            &s.top.join("cargo"),
            "#!/bin/sh\nprintf '%s\\n' \"$*\" > .git/cargo-args\nexit_code=$(cat .git/cargo-exit 2>/dev/null || echo 101)\nif [ \"$exit_code\" = 0 ]; then echo 'test new::case ... ok'; else echo 'test new::case ... FAILED'; fi\nexit \"$exit_code\"\n",
            0o755,
        );
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        std::fs::write(s.top.join(".git/cargo-exit"), if ci { "0" } else { "101" }).unwrap();
        std::fs::write(s.top.join("tests/it/main.rs"), "mod old;\nmod new;\n").unwrap();
        std::fs::write(s.top.join("tests/it/new.rs"), "#[test]\nfn new() {}\n").unwrap();
        std::fs::write(
            s.top.join("tests/it/old.rs"),
            "#[test]\nfn old() {\n    assert!(true);\n}\n",
        )
        .unwrap();
        support::commit(&s.top);
        let verdict = if ci {
            steps::build(&s.ctx())
        } else {
            steps::test_first(&s.ctx())
        };
        assert_eq!(verdict, Verdict::Pass, "{name}");
        let args = std::fs::read_to_string(s.top.join(".git/cargo-args")).unwrap();
        assert_eq!(args.trim_end(), expected, "{name}");
    }
}

/// A late `test-first` reuses the passing result of `build` for the failure-at-HEAD check
/// across the run's own record commit. A changed test or source file makes the result stale.
/// Each row: name, the change after build, whether the record still applies, and whether the
/// failure-at-HEAD check runs the test command again.
#[cfg(unix)]
#[test]
fn late_test_first_reuses_builds_pass_across_the_run_record_commit() {
    type Change = (String, String);
    let rows: [(&str, Change, bool, Option<bool>); 3] = [
        (
            "a run-record commit",
            (
                format!(".adlc/changes/{RUN}/run-record.json"),
                "{}\n".to_string(),
            ),
            true,
            Some(false),
        ),
        (
            "a changed test file",
            (
                "tests/it/old.rs".to_string(),
                "#[test]\nfn old() {\n    assert_eq!(shipping::answer(), 2);\n}\n// Changed after build.\n".to_string(),
            ),
            false,
            Some(true),
        ),
        (
            "a changed source file",
            (
                "src/lib.rs".to_string(),
                "pub fn answer() -> u32 { 3 }\n".to_string(),
            ),
            false,
            None,
        ),
    ];
    for (name, change, applies, runs) in rows {
        let s = Scenario::new(
            &format!("late-reuse-{}", name.replace(' ', "-")),
            true,
            "./cargo test",
        );
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({"test":{"command":"./cargo test","selection":"configured","broadTests":"ci","ciChecks":["tests"]}})
                .to_string(),
        )
        .unwrap();
        std::fs::write(s.top.join("src/lib.rs"), "pub fn answer() -> u32 { 1 }\n").unwrap();
        std::fs::create_dir_all(s.top.join("tests/it")).unwrap();
        std::fs::write(s.top.join("tests/it/main.rs"), "mod old;\n").unwrap();
        std::fs::write(s.top.join("tests/it/old.rs"), "#[test]\nfn old() {}\n").unwrap();
        evidence_repo::write_executable(
            &s.top.join("cargo"),
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> .git/cargo-args\nif grep -q 'pub fn answer() -> u32 { 1 }' src/lib.rs; then echo 'running 1 test'; echo 'test old::case ... FAILED'; echo 'test result: FAILED. 0 passed; 1 failed'; exit 101; fi\necho 'running 1 test'\necho 'test old::case ... ok'\necho 'test result: ok. 1 passed'\nexit 0\n",
            0o755,
        );
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        let start = support::git(&s.top, &["rev-parse", "HEAD"]);
        std::fs::write(s.top.join("src/lib.rs"), "pub fn answer() -> u32 { 2 }\n").unwrap();
        std::fs::write(
            s.top.join("tests/it/old.rs"),
            "#[test]\nfn old() {\n    assert_eq!(shipping::answer(), 2);\n}\n",
        )
        .unwrap();
        support::commit(&s.top);
        let boundary = support::git(&s.top, &["rev-parse", "HEAD"]);
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{name}");
        let args = std::fs::read_to_string(s.top.join(".git/cargo-args")).unwrap();
        assert_eq!(args.trim_end(), "test --test it -- old::", "{name}");
        let _ = std::fs::remove_file(s.top.join(".git/cargo-args"));
        std::fs::create_dir_all(s.top.join(change.0.as_str()).parent().unwrap()).unwrap();
        std::fs::write(s.top.join(change.0.as_str()), change.1.as_str()).unwrap();
        support::commit(&s.top);
        let reuse = steps::load_check_results(&s.state).unwrap();
        assert_eq!(steps::reuse_valid(&s.ctx(), &reuse), applies, "{name}");
        if let Some(runs) = runs {
            let result = steps::test_first_on_base(&s.ctx(), &start, &boundary, true);
            let error = result.expect_err("the red base refuses test-first");
            assert_eq!(error.cause, Some("base-proof-base-red"), "{name}: {error}");
            assert_eq!(
                s.state.join("output/test-first/test.log").exists(),
                runs,
                "{name}"
            );
        }
    }
}

/// With `test.broadTests` set to `ci`, `build` narrows a `turbo run test --affected` command to
/// the one workspace package of the changed tests (contract §11.1, "Related test selection").
/// When a changed test is in no package other than the root, the command runs as configured.
/// Each row: a name, another changed test file, and the arguments that turbo gets at build.
#[cfg(unix)]
fn turbo_affected_cases() {
    // Each row: a name, another changed test file, whether CI runs the broad tests, the
    // arguments that turbo gets at build, and the fallback reason that `"auto"` records.
    let rows: [(&str, Option<&str>, bool, &str, &str); 3] = [
        (
            "one package",
            None,
            true,
            "run test --filter=@repo/web -- src/page.test.ts",
            "broad-tests-ci",
        ),
        (
            "a test in the root package",
            Some("tests/root.test.ts"),
            true,
            "run test --affected",
            "broad-tests-ci",
        ),
        (
            "auto with a local turbo task",
            None,
            false,
            "run test --affected",
            "affected-runner",
        ),
    ];
    for (name, other, ci, expected, reason) in rows {
        let command = "./turbo run test --affected";
        let s = Scenario::new(
            &format!("turbo-affected-{}", name.replace(' ', "-")),
            true,
            command,
        );
        let mut test = json!({"command": command});
        if ci {
            test["broadTests"] = json!("ci");
            test["ciChecks"] = json!(["tests"]);
        }
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({
                "test": test,
                "staticChecks": {"rust/check": "true"}
            })
            .to_string(),
        )
        .unwrap();
        evidence_repo::write_executable(
            &s.top.join("turbo"),
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> .git/runs\nif [ -f .git/fail ]; then printf '%s\\n' '@repo/web:test:  Tests  1 failed (1)'; exit 1; fi\nprintf '%s\\n' '@repo/web:test:  Test Files  1 passed (1)' '@repo/web:test:  Tests  1 passed (1)'\n",
            0o755,
        );
        std::fs::write(s.top.join("pnpm-workspace.yaml"), "packages:\n  - apps/*\n").unwrap();
        std::fs::create_dir_all(s.top.join("apps/web/src")).unwrap();
        std::fs::write(
            s.top.join("apps/web/package.json"),
            r#"{"name":"@repo/web","scripts":{"test":"vitest run"}}"#,
        )
        .unwrap();
        std::fs::write(
            s.top.join("apps/web/src/page.ts"),
            "export const page = 1;\n",
        )
        .unwrap();
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        std::fs::write(s.top.join(".git/fail"), "").unwrap();
        std::fs::write(
            s.top.join("apps/web/src/page.test.ts"),
            "import { page } from './page';\ntest('pages', () => expect(page).toBe(2));\n",
        )
        .unwrap();
        assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass, "{name}");
        std::fs::remove_file(s.top.join(".git/fail")).unwrap();
        support::commit(&s.top);
        let mut ctx = s.ctx();
        ctx.frozen_at = Some(support::git(&s.top, &["rev-parse", "HEAD"]));
        std::fs::write(
            s.top.join("apps/web/src/page.ts"),
            "export const page = 2;\n",
        )
        .unwrap();
        if let Some(other) = other {
            std::fs::create_dir_all(s.top.join(other).parent().unwrap()).unwrap();
            std::fs::write(s.top.join(other), "test('roots', () => {});\n").unwrap();
        }
        let _ = std::fs::remove_file(s.top.join(".git/runs"));
        assert_eq!(steps::build(&ctx), Verdict::Pass, "{name}");
        let runs = std::fs::read_to_string(s.top.join(".git/runs")).unwrap();
        assert_eq!(runs.lines().collect::<Vec<_>>(), [expected], "{name}");
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let selection = steps::statement_test_selection(&s.state, "build", &tree)
            .unwrap()
            .unwrap_or_else(|| panic!("{name}: no test-selection record"));
        assert_eq!(selection["mode"], "configured", "{name}");
        assert_eq!(selection["reason"], reason, "{name}");
        assert!(
            !s.state.join(adlc_packs::related_selection::FILE).exists(),
            "{name}: no selection is kept"
        );
        assert!(!s.top.join(".git/tree-calls").exists(), "{name}");
    }
}

/// A test that reaches a changed file through a path built at run time joins an agent's plan
/// when the pack can narrow its command to it. Otherwise the record names it as a gap.
/// Each row: a name, the file that the change edits besides the test of test-first, the
/// commands that `build` runs, and the test files that the record names as missed.
#[cfg(unix)]
fn run_time_path_cases() {
    use adlc_packs::related_plan::{Plan, PlannedCommand, PlannedTest};
    let s = Scenario::new("run-time-paths", true, "./cargo test");
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({
            "test": {"command": "./cargo test", "scopes": [
                {"paths": ["web/**"], "command": "./npx vitest run"},
                {"paths": ["legacy/**"], "command": "./check"}
            ]},
            "staticChecks": {"rust/check": "true"}
        })
        .to_string(),
    )
    .unwrap();
    for (path, text) in [
        (
            "web/report.test.ts",
            "const data = readFileSync(join(__dirname, \"reports\", `${name}.json`));\n",
        ),
        ("web/reports/monthly.json", "{}\n"),
        (
            "legacy/plugins.test.js",
            "const plugin = await import(`./plugins/${name}.js`);\n",
        ),
        ("legacy/plugins/csv.js", "export default 1;\n"),
        (
            "tests/data.rs",
            "#[test]\nfn orders() {\n    let dir = std::path::Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"fixtures\");\n    assert!(std::fs::read_dir(dir).is_ok());\n}\n",
        ),
        (
            "src/loader.rs",
            "#[cfg(test)]\nmod tests {\n    #[test]\n    fn pages() {\n        assert!(std::fs::read_dir(\"templates\").is_ok());\n    }\n}\n",
        ),
        ("fixtures/orders.csv", "id\n1\n"),
        ("templates/page.html", "<p>page</p>\n"),
        (
            "app/cart/total.test.ts",
            "import { total } from \"./total.ts\";\n",
        ),
        ("app/cart/total.ts", "export const total = 1;\n"),
        ("app/shop/total.ts", "export const total = 1;\n"),
        ("data/invoice.json", "{}\n"),
    ] {
        std::fs::create_dir_all(s.top.join(path).parent().unwrap()).unwrap();
        std::fs::write(s.top.join(path), text).unwrap();
    }
    // A test file over the read limit of the scan, which names a data file.
    {
        let path = "web/big.test.ts";
        let text = format!(
            "const NAME = \"invoice.json\";\n{}\n",
            "/".repeat(2 * 1024 * 1024)
        );
        std::fs::create_dir_all(s.top.join(path).parent().unwrap()).unwrap();
        std::fs::write(s.top.join(path), text).unwrap();
    }
    evidence_repo::write_executable(
        &s.top.join("cargo"),
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> .git/runs\nif [ -f .git/fail ]; then exit 101; fi\nprintf '%s\\n' 'running 1 test' 'test missing ... ok' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n",
        0o755,
    );
    evidence_repo::write_executable(
        &s.top.join("npx"),
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> .git/runs\nprintf '%s\\n' ' Test Files  1 passed (1)' ' Tests  1 passed (1)'\n",
        0o755,
    );
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    std::fs::write(s.top.join(".git/fail"), "").unwrap();
    s.red();
    std::fs::remove_file(s.top.join(".git/fail")).unwrap();
    support::commit(&s.top);
    let mut ctx = s.ctx();
    ctx.frozen_at = Some(support::git(&s.top, &["rev-parse", "HEAD"]));
    // Each row: a name, the edit, another command of the plan, the commands that run, the
    // tests that the record names as missed, and whether it marks the scan incomplete.
    type Row<'a> = (
        &'a str,
        Option<(&'a str, &'a str)>,
        Option<&'a str>,
        &'a [&'a str],
        &'a [&'a str],
        bool,
    );
    let rows: [Row; 8] = [
        (
            "no run-time reference",
            None,
            None,
            &["test --test new"],
            &[],
            false,
        ),
        (
            "rust: a fixture read with std::fs",
            Some(("fixtures/orders.csv", "id\n2\n")),
            None,
            &["test --test new", "test --test data"],
            &[],
            false,
        ),
        (
            "rust: an inline module that reads a folder",
            Some(("templates/page.html", "<p>new page</p>\n")),
            None,
            &["test --test new"],
            &["src/loader.rs"],
            false,
        ),
        (
            "ts: a fixture read with fs",
            Some(("web/reports/monthly.json", "{\"total\": 1}\n")),
            None,
            &["test --test new", "vitest run web/report.test.ts"],
            &[],
            false,
        ),
        (
            "ts: a dynamic import under a command that the pack cannot narrow",
            Some(("legacy/plugins/csv.js", "export default 2;\n")),
            None,
            &["test --test new"],
            &["legacy/plugins.test.js"],
            false,
        ),
        (
            "ts: an import of a file of the same name in another folder",
            Some(("app/shop/total.ts", "export const total = 2;\n")),
            None,
            &["test --test new"],
            &[],
            false,
        ),
        (
            "a test over the read limit that no command runs",
            Some(("data/invoice.json", "{\"total\": 2}\n")),
            None,
            &["test --test new"],
            &[],
            true,
        ),
        (
            "a test over the read limit that a command runs",
            Some(("data/invoice.json", "{\"total\": 2}\n")),
            Some("./npx vitest run web/"),
            &["test --test new", "vitest run web/"],
            &[],
            false,
        ),
    ];
    for (name, edit, extra, runs, missed, incomplete) in rows {
        support::git(
            &s.top,
            &[
                "checkout",
                "--",
                "fixtures",
                "templates",
                "web",
                "legacy",
                "data",
                "app",
            ],
        );
        if let Some((path, text)) = edit {
            std::fs::write(s.top.join(path), text).unwrap();
        }
        let tree = adlc_evidence::subject(&s.top, "HEAD", None)
            .unwrap()
            .git_tree;
        let mut plan = Plan {
            tree: tree.clone(),
            commands: vec![PlannedCommand {
                command: "./cargo test --test new".into(),
                reason: "The changed test target".into(),
                tests: vec![PlannedTest {
                    path: "tests/new.rs".into(),
                    name: None,
                }],
            }],
            uncertainty: None,
        };
        if let Some(extra) = extra {
            plan.commands.push(PlannedCommand {
                command: extra.into(),
                reason: "The web tests".into(),
                tests: Vec::new(),
            });
        }
        let _ = std::fs::remove_file(s.top.join(".git/runs"));
        assert_eq!(steps::build_selected(&ctx, &plan), Verdict::Pass, "{name}");
        assert_eq!(
            std::fs::read_to_string(s.top.join(".git/runs"))
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            runs,
            "{name}"
        );
        let record = steps::statement_related_tests(&s.state, "build", &tree)
            .unwrap()
            .unwrap();
        assert_eq!(
            record["commands"].as_array().unwrap().len(),
            runs.len(),
            "{name}"
        );
        if runs.len() > 1 && extra.is_none() {
            assert_eq!(
                record["commands"][1]["reason"],
                "a test that may reach a changed file through a path built at run time",
                "{name}"
            );
        }
        let named: Vec<&str> = record["runTimePathGaps"]["missed"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| entry["test"].as_str())
            .collect();
        assert_eq!(named, missed, "{name}");
        assert_eq!(
            record["runTimePathGaps"].is_null(),
            missed.is_empty() && !incomplete,
            "{name}"
        );
        if incomplete {
            assert_eq!(record["runTimePathGaps"]["capReached"], true, "{name}");
        }
    }
}

#[cfg(unix)]
fn selected_result_certainty_cases() {
    use adlc_packs::related_plan::{Plan, PlannedCommand, PlannedTest};
    let s = Scenario::new("selected-result-certainty", true, "./check");
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({
            "test": {"command":"./check", "results":{"rust":"junit"}},
            "staticChecks": {"rust/check":"true"}
        })
        .to_string(),
    )
    .unwrap();
    evidence_repo::write_executable(
        &s.top.join("check"),
        "#!/bin/sh\ncase $(cat .git/result-mode) in\n  fail) exit 1 ;;\n  missing) exit 0 ;;\n  absent) printf '%s\\n' '<testsuite file=\"tests/other.rs\"><testcase name=\"other\"/></testsuite>' > \"$ADLC_NEXT_TEST_RESULTS\" ;;\n  skipped) printf '%s\\n' '<testsuite file=\"tests/new.rs\"><testcase name=\"missing\"><skipped/></testcase></testsuite>' > \"$ADLC_NEXT_TEST_RESULTS\" ;;\n  pass) printf '%s\\n' '<testsuite file=\"tests/new.rs\"><testcase name=\"missing\"/></testsuite>' > \"$ADLC_NEXT_TEST_RESULTS\" ;;\nesac\nexit 0\n",
        0o755,
    );
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    std::fs::write(s.top.join(".git/result-mode"), "fail").unwrap();
    s.red();
    support::commit(&s.top);
    let mut ctx = s.ctx();
    ctx.frozen_at = Some(support::git(&s.top, &["rev-parse", "HEAD"]));
    let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
    let plan = Plan {
        tree: tree.clone(),
        commands: vec![PlannedCommand {
            command: "./check --selected".into(),
            reason: "A related custom command".into(),
            tests: vec![PlannedTest {
                path: "tests/new.rs".into(),
                name: None,
            }],
        }],
        uncertainty: None,
    };
    for (mode, failure) in [
        ("missing", None),
        (
            "absent",
            Some("no test case in the results names this file"),
        ),
        ("skipped", Some("was skipped or filtered out")),
        ("pass", None),
    ] {
        std::fs::write(s.top.join(".git/result-mode"), mode).unwrap();
        match failure {
            Some(message) => {
                refusal(steps::build_selected(&ctx, &plan), message);
            }
            None => {
                assert_eq!(steps::build_selected(&ctx, &plan), Verdict::Pass, "{mode}");
                let unproven = steps::statement_unproven(&s.state, "build", &tree).unwrap();
                assert_eq!(unproven.is_some(), mode == "missing", "{mode}");
            }
        }
    }
}

#[cfg(unix)]
fn selected_runner_wrapper_cases() {
    use adlc_packs::related_plan::{Plan, PlannedCommand};
    let s = Scenario::new("selected-wrapper-counts", false, "./check");
    s.script("exit 91");
    let vitest = "#!/bin/sh\nprintf '%s\\n' ' RUN  v3.2.4 /app' ' Test Files  1 passed (1)' ' Tests  2 passed (2)' ' Duration  20ms'\n";
    for program in ["npx", "pnpm", "npm", "bunx", "yarn"] {
        evidence_repo::write_executable(&s.top.join(program), vitest, 0o755);
    }
    evidence_repo::write_executable(
        &s.top.join("bundle"),
        "#!/bin/sh\nprintf '%s\\n' 'Finished in 0.1 seconds' '3 examples, 0 failures, 1 pending'\n",
        0o755,
    );
    for program in ["rails", "ruby"] {
        evidence_repo::write_executable(
            &s.top.join(program),
            "#!/bin/sh\nprintf '%s\\n' 'Finished in 0.1s, 10 runs/s' '2 runs, 1 assertions, 0 failures, 0 errors, 1 skips'\n",
            0o755,
        );
    }
    evidence_repo::write_executable(
        &s.top.join("node"),
        "#!/bin/sh\nprintf '%s\\n' '# tests 3' '# pass 2' '# fail 0' '# cancelled 0' '# skipped 1' '# todo 0' '# duration_ms 10.2'\n",
        0o755,
    );
    evidence_repo::write_executable(
        &s.top.join("cargo"),
        "#!/bin/sh\ncase \"$*\" in *nextest*) printf '%s\\n' 'Summary [0s] 1 test run: 1 passed, 0 skipped';; *) printf '%s\\n' 'running 1 test' 'test example ... ok' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s';; esac\n",
        0o755,
    );
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
    let cases = [
        ("./npx --no-install vitest run tests/focus.test.ts", 2),
        ("./npx vitest run tests/focus.test.ts", 2),
        ("./pnpm exec vitest run tests/focus.test.ts", 2),
        ("./npm exec --no -- vitest run tests/focus.test.ts", 2),
        ("./bunx --no-install vitest run tests/focus.test.ts", 2),
        ("./yarn exec vitest run tests/focus.test.ts", 2),
        ("./bundle exec rspec spec/focus_spec.rb", 2),
        ("./rails test test/focus_test.rb", 1),
        ("./ruby -Itest test/focus_test.rb", 1),
        ("./node --test tests/focus.test.js", 2),
        ("./cargo +stable test --test focus", 1),
        ("./cargo +stable nextest run -E 'test(example)'", 1),
    ];
    let plan = Plan {
        tree: tree.clone(),
        commands: cases
            .iter()
            .map(|(command, _)| PlannedCommand {
                command: (*command).into(),
                reason: "Synthetic related runner".into(),
                tests: vec![],
            })
            .collect(),
        uncertainty: None,
    };
    assert_eq!(steps::build_selected(&s.ctx(), &plan), Verdict::Pass);
    let record = steps::statement_related_tests(&s.state, "build", &tree)
        .unwrap()
        .unwrap();
    for (index, (command, expected)) in cases.iter().enumerate() {
        assert_eq!(record["commands"][index]["count"], *expected, "{command}");
        assert_eq!(record["commands"][index]["verified"], false, "{command}");
    }
}

#[cfg(unix)]
fn related_opt_in_cases() {
    let s = Scenario::new("related-opt-in", true, "./cargo test");
    let settings = json!({
        "test": {"command": "./cargo test", "selection": "related"},
        "staticChecks": {"rust/check": "true"}
    })
    .to_string();
    std::fs::write(s.top.join(".adlc/config.json"), &settings).unwrap();
    // `tree` prints the package listings that `.git/tree-mode` names, or fails without it.
    // With `features`, the related same-build listing has a line of its own.
    let cargo = "#!/bin/sh\nif [ \"$1\" = tree ]; then\n  mode=$(cat .git/tree-mode 2>/dev/null) || exit 1\n  case \"$mode $*\" in features*'{f}'*' -p '*) echo 'shipping v0.0.0 (extra)' ;; esac\n  echo 'shipping v0.0.0'\n  exit 0\nfi\nprintf '%s\\n' \"$*\" >> .git/related-runs\nif [ -f .git/related-fail ]; then exit 1; fi\ncat .git/target-line 2>/dev/null\nprintf '%s\\n' 'running 1 test' 'test missing ... ok' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n";
    evidence_repo::write_executable(&s.top.join("cargo"), cargo, 0o755);
    evidence_repo::write_executable(
        &s.top.join("check-appendix"),
        "#!/bin/sh\ntouch .git/appendix-ran\n",
        0o755,
    );
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    std::fs::write(s.top.join(".git/related-fail"), "1").unwrap();
    s.red();
    support::commit(&s.top);
    let frozen_at = support::git(&s.top, &["rev-parse", "HEAD"]);
    let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
    let mut ctx = s.ctx();
    ctx.frozen_at = Some(frozen_at);
    std::fs::remove_file(s.top.join(".git/related-fail")).unwrap();
    let _ = std::fs::remove_file(s.top.join(".git/related-runs"));
    assert_eq!(steps::build(&ctx), Verdict::Pass);
    assert_eq!(
        std::fs::read_to_string(s.top.join(".git/related-runs"))
            .unwrap()
            .trim(),
        "test --test new"
    );
    let record = steps::statement_related_tests(&s.state, "build", &tree)
        .unwrap()
        .unwrap();
    assert_eq!(record["source"], "deterministic");
    assert_eq!(record["commands"][0]["reason"], "changed tests only");
    assert_eq!(record["commands"][0]["count"], 1);

    let configured =
        json!({"test":{"command":"./cargo test","selection":"configured"}}).to_string();
    std::fs::write(s.top.join(".adlc/config.json"), &configured).unwrap();
    assert_eq!(
        adlc_packs::config::test_selection(&s.top, adlc_packs::config::At::Run(&s.state)).unwrap(),
        adlc_packs::config::TestSelection::Related
    );
    std::fs::write(s.top.join(".adlc/config.json"), &settings).unwrap();
    let other = Scenario::new("configured-base", true, "./cargo test");
    std::fs::write(other.top.join(".adlc/config.json"), &settings).unwrap();
    assert_eq!(
        adlc_packs::config::test_selection(&other.top, adlc_packs::config::At::Run(&other.state))
            .unwrap(),
        adlc_packs::config::TestSelection::Auto
    );

    std::fs::write(
        s.top.join("src/implementation.rs"),
        "// Synthetic change.\n",
    )
    .unwrap();
    s.spec("./check-appendix", &support::file_check("Cargo.lock"));
    // Each row: the package listings, another changed file, the line that starts the output
    // of a test target, the command that `build` runs, or `None` when ADLC asks an agent
    // and runs nothing, and whether the record marks that command verified.
    type Row<'a> = (
        &'a str,
        Option<&'a str>,
        Option<&'a str>,
        Option<&'a str>,
        Option<&'a str>,
        bool,
    );
    let rows: [Row; 7] = [
        ("a listing that fails", None, None, None, None, false),
        (
            "a changed toolchain file",
            Some("same"),
            Some("rust-toolchain.toml"),
            None,
            None,
            false,
        ),
        (
            "a changed document of the package",
            Some("same"),
            Some("notes.md"),
            None,
            Some("test -p shipping"),
            false,
        ),
        (
            "a related build with other features",
            Some("features"),
            None,
            None,
            None,
            false,
        ),
        (
            "one package",
            Some("same"),
            None,
            None,
            Some("test -p shipping"),
            false,
        ),
        (
            "one package whose output lists the frozen test under its target",
            Some("same"),
            None,
            Some("     Running tests/new.rs (target/debug/deps/new-0a1b)"),
            Some("test -p shipping"),
            true,
        ),
        (
            "one package whose output lists the frozen test under another target",
            Some("same"),
            None,
            Some("     Running tests/other.rs (target/debug/deps/other-0a1b)"),
            Some("test -p shipping"),
            false,
        ),
    ];
    for (name, mode, other, target_line, expected, verified) in rows {
        match target_line {
            Some(line) => {
                std::fs::write(s.top.join(".git/target-line"), format!("{line}\n")).unwrap()
            }
            None => {
                let _ = std::fs::remove_file(s.top.join(".git/target-line"));
            }
        }
        match mode {
            Some(mode) => std::fs::write(s.top.join(".git/tree-mode"), mode).unwrap(),
            None => {
                let _ = std::fs::remove_file(s.top.join(".git/tree-mode"));
            }
        }
        if let Some(other) = other {
            std::fs::write(s.top.join(other), "Synthetic notes.\n").unwrap();
        }
        let _ = std::fs::remove_file(s.top.join(".git/related-runs"));
        let _ = std::fs::remove_file(s.top.join(".git/appendix-ran"));
        match expected {
            None => {
                for verdict in [steps::build(&ctx), steps::static_checks(&ctx)] {
                    let Verdict::Refused { code, .. } = verdict else {
                        panic!("{name}: expected a related-test handoff, got {verdict:?}");
                    };
                    assert_eq!(code, "related-tests-needed", "{name}");
                    assert!(!s.top.join(".git/related-runs").exists(), "{name}");
                    assert!(!s.top.join(".git/appendix-ran").exists(), "{name}");
                }
            }
            Some(expected) => {
                let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
                assert_eq!(steps::build(&ctx), Verdict::Pass, "{name}");
                assert_eq!(
                    std::fs::read_to_string(s.top.join(".git/related-runs"))
                        .unwrap()
                        .trim(),
                    expected,
                    "{name}"
                );
                assert!(s.top.join(".git/appendix-ran").exists(), "{name}");
                let record = steps::statement_related_tests(&s.state, "build", &tree)
                    .unwrap()
                    .unwrap();
                assert_eq!(record["source"], "deterministic", "{name}");
                assert_eq!(
                    record["commands"][0]["command"],
                    format!("./cargo {expected}")
                );
                assert_eq!(record["commands"][0]["tests"][0]["path"], "tests/new.rs");
                assert_eq!(record["commands"][0]["verified"], verified, "{name}");
            }
        }
        if let Some(other) = other {
            std::fs::remove_file(s.top.join(other)).unwrap();
        }
    }
    let _ = std::fs::remove_file(s.top.join(".git/tree-mode"));
    let _ = std::fs::remove_file(s.top.join(".git/related-runs"));
    let _ = std::fs::remove_file(s.top.join(".git/target-line"));
    std::fs::remove_file(s.top.join("src/implementation.rs")).unwrap();
    s.spec(
        &support::file_check("Cargo.toml"),
        &support::file_check("Cargo.lock"),
    );
    let mut unchanged = s.ctx();
    unchanged.frozen_at = ctx.frozen_at.clone();
    unchanged.built_tree = Some(tree);
    assert_eq!(steps::static_checks(&unchanged), Verdict::Pass);
    assert!(!s.top.join(".git/related-runs").exists());

    // A test of test-first in an inline test module of a source file: ADLC lists that
    // source file under the package command, so it asks no agent.
    let inline = Scenario::new("related-inline-module", true, "./cargo test");
    std::fs::write(inline.top.join(".adlc/config.json"), &settings).unwrap();
    evidence_repo::write_executable(&inline.top.join("cargo"), cargo, 0o755);
    support::commit(&inline.top);
    changes::record_base(&inline.top, &inline.state).unwrap();
    std::fs::write(inline.top.join(".git/related-fail"), "1").unwrap();
    let source = std::fs::read_to_string(inline.top.join("src/lib.rs")).unwrap();
    std::fs::write(
        inline.top.join("src/lib.rs"),
        format!("{source}\n#[cfg(test)]\nmod inline_tests {{\n    #[test]\n    fn missing() {{\n        panic!(\"missing behaviour\");\n    }}\n}}\n"),
    )
    .unwrap();
    assert_eq!(steps::test_first(&inline.ctx()), Verdict::Pass);
    support::commit(&inline.top);
    let mut ctx = inline.ctx();
    ctx.frozen_at = Some(support::git(&inline.top, &["rev-parse", "HEAD"]));
    let tree = support::git(&inline.top, &["rev-parse", "HEAD^{tree}"]);
    std::fs::remove_file(inline.top.join(".git/related-fail")).unwrap();
    std::fs::write(inline.top.join(".git/tree-mode"), "same").unwrap();
    let _ = std::fs::remove_file(inline.top.join(".git/related-runs"));
    assert_eq!(steps::build(&ctx), Verdict::Pass);
    assert_eq!(
        std::fs::read_to_string(inline.top.join(".git/related-runs"))
            .unwrap()
            .trim(),
        "test -p shipping"
    );
    let record = steps::statement_related_tests(&inline.state, "build", &tree)
        .unwrap()
        .unwrap();
    assert_eq!(record["source"], "deterministic");
    assert_eq!(record["commands"][0]["tests"][0]["path"], "src/lib.rs");
}

/// `test.selection: "auto"` resolves each build check to the related tests or to the configured
/// tests, and records the mode and the fallback reason (contract §11.1, "Automatic test
/// selection"). Each row checks the runs, the test-selection record, the kept selection, the
/// listing calls, and that no agent handoff happened.
#[cfg(unix)]
fn auto_selection_cases() {
    // The selection budget runs on this clock, which never moves by itself. So a busy machine
    // cannot turn a row into a `selection-budget` row. Only the "selection budget" row uses
    // the system clock.
    let clock = adlc_base::clock::Manual::new();
    let mut manual = Some(clock.install());
    let cargo = r#"#!/bin/sh
if [ "$1" = tree ]; then
  printf '%s\n' "$*" >> .git/tree-calls
  mode=$(cat .git/tree-mode 2>/dev/null) || exit 1
  case "$mode" in same) echo 'shipping v0.0.0' ;; esac
  exit 0
fi
printf '%s\n' "$*" >> .git/related-runs
if [ -f .git/related-fail ]; then exit 1; fi
printf '%s\n' 'running 1 test' 'test missing ... ok' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'
"#;
    // A fixture whose run base holds `test` and a red test of test-first, ready for a build.
    let fixture = |label: &str, test: Value| -> Scenario {
        let s = Scenario::new(&format!("auto-{label}"), true, "./cargo test");
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({"test": test, "staticChecks": {"rust/check": "true"}}).to_string(),
        )
        .unwrap();
        evidence_repo::write_executable(&s.top.join("cargo"), cargo, 0o755);
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        std::fs::write(s.top.join(".git/related-fail"), "1").unwrap();
        s.red();
        support::commit(&s.top);
        std::fs::remove_file(s.top.join(".git/related-fail")).unwrap();
        let _ = std::fs::remove_file(s.top.join(".git/related-runs"));
        let _ = std::fs::remove_file(s.top.join(".git/tree-calls"));
        s
    };
    fn ctx_at_head(s: &Scenario) -> Ctx<'_> {
        let mut ctx = s.ctx();
        ctx.frozen_at = Some(support::git(&s.top, &["rev-parse", "HEAD"]));
        ctx
    }
    let check_row = |s: &Scenario,
                     tree: &str,
                     name: &str,
                     runs: &[&str],
                     mode: Option<(&str, Option<&str>)>,
                     kept: Option<&str>,
                     listed: bool| {
        let logged = std::fs::read_to_string(s.top.join(".git/related-runs")).unwrap_or_default();
        assert_eq!(logged.lines().collect::<Vec<_>>(), runs, "{name}: runs");
        let selection = steps::statement_test_selection(&s.state, "build", tree).unwrap();
        match mode {
            Some((expected_mode, expected_reason)) => {
                let selection = selection.unwrap_or_else(|| panic!("{name}: no test-selection"));
                assert_eq!(selection["mode"], expected_mode, "{name}");
                assert_eq!(
                    selection["reason"].as_str(),
                    expected_reason,
                    "{name}: reason"
                );
            }
            None => assert!(selection.is_none(), "{name}: no test-selection record"),
        }
        let related = steps::statement_related_tests(&s.state, "build", tree).unwrap();
        assert_eq!(
            related.is_some(),
            matches!(mode, Some(("related", None))),
            "{name}: related-tests record"
        );
        let path = s.state.join(adlc_packs::related_selection::FILE);
        match kept {
            Some(command) => {
                let record: Value = serde_json::from_slice(
                    &std::fs::read(&path)
                        .unwrap_or_else(|error| panic!("{name}: no kept selection: {error}")),
                )
                .unwrap();
                assert_eq!(record["source"], "deterministic", "{name}");
                assert_eq!(record["commands"][0]["command"], command, "{name}");
            }
            None => assert!(!path.exists(), "{name}: no kept selection"),
        }
        assert_eq!(
            s.top.join(".git/tree-calls").exists(),
            listed,
            "{name}: listing calls"
        );
        assert!(
            !s.state.join("related-tests-pending.json").exists(),
            "{name}: no agent handoff"
        );
    };

    // The config table pins the default and explicit `"auto"` settings; this row checks that
    // the default selects the related tests.
    {
        let (label, test) = ("the-default-is-auto", json!({"command":"./cargo test"}));
        let name = label.replace('-', " ");
        let s = fixture(label, test);
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let ctx = ctx_at_head(&s);
        assert_eq!(steps::build(&ctx), Verdict::Pass, "{name}");
        check_row(
            &s,
            &tree,
            &name,
            &["test --test new"],
            Some(("related", None)),
            Some("./cargo test --test new"),
            false,
        );
    }

    {
        let name = "one package is every package";
        let s = fixture(
            "one-package-is-every-package",
            json!({"command":"./cargo test"}),
        );
        std::fs::write(s.top.join(".git/tree-mode"), "same").unwrap();
        let mut library = std::fs::read_to_string(s.top.join("src/lib.rs")).unwrap();
        library.push_str("\npub fn implementation() -> i32 {\n    1\n}\n");
        std::fs::write(s.top.join("src/lib.rs"), library).unwrap();
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let ctx = ctx_at_head(&s);
        assert_eq!(steps::build(&ctx), Verdict::Pass, "{name}");
        check_row(
            &s,
            &tree,
            name,
            &["test --no-fail-fast"],
            Some(("configured", Some("leaves-out-nothing"))),
            Some("./cargo test -p shipping"),
            true,
        );
        // The kept plan is what a later step, mutation included, reuses on this tree.
        let reused = match steps::review_selection(&ctx).unwrap() {
            Some(Ok(reused)) => reused,
            other => panic!("{name}: no reusable selection: {other:?}"),
        };
        assert_eq!(reused.commands[0].command, "./cargo test -p shipping");
        assert_eq!(reused.source, "deterministic");
        assert_eq!(reused.how(), "same tree");
        // Mutation reuses the kept plan that build kept on row 4 and runs its own baseline.
        let verdict = steps::mutation(&ctx);
        let report: Value = serde_json::from_slice(
            &std::fs::read(s.state.join("mutation/result.json")).unwrap_or_else(|error| {
                panic!("{name}: no mutation result: {error} ({verdict:?})")
            }),
        )
        .unwrap();
        assert_eq!(report["selection"]["selection"], "same tree", "{name}");
        assert_eq!(report["selection"]["source"], "deterministic", "{name}");
        assert_eq!(
            report["selection"]["commands"][0]["command"], "./cargo test -p shipping",
            "{name}"
        );
        assert_eq!(report["baselineFromBuild"], false, "{name}");
    }

    {
        let name = "a listing that fails";
        let s = fixture("a-listing-that-fails", json!({"command":"./cargo test"}));
        std::fs::write(
            s.top.join("src/implementation.rs"),
            "// Synthetic change.\n",
        )
        .unwrap();
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let ctx = ctx_at_head(&s);
        assert_eq!(steps::build(&ctx), Verdict::Pass, "{name}");
        check_row(
            &s,
            &tree,
            name,
            &["test --no-fail-fast"],
            Some(("configured", Some("core-cannot-select"))),
            None,
            true,
        );
    }

    {
        let name = "a changed toolchain file";
        let s = fixture(
            "a-changed-toolchain-file",
            json!({"command":"./cargo test"}),
        );
        std::fs::write(s.top.join("rust-toolchain.toml"), "Synthetic toolchain.\n").unwrap();
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let ctx = ctx_at_head(&s);
        assert_eq!(steps::build(&ctx), Verdict::Pass, "{name}");
        check_row(
            &s,
            &tree,
            name,
            &["test --no-fail-fast"],
            Some(("configured", Some("core-cannot-select"))),
            None,
            false,
        );
    }

    {
        let name = "broad tests in CI";
        let s = fixture(
            "broad-tests-in-ci",
            json!({
                "command":"./cargo test",
                "broadTests":"ci",
                "ciChecks":["tests"]
            }),
        );
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let ctx = ctx_at_head(&s);
        assert_eq!(steps::build(&ctx), Verdict::Pass, "{name}");
        check_row(
            &s,
            &tree,
            name,
            &["test --test new"],
            Some(("configured", Some("broad-tests-ci"))),
            None,
            false,
        );
    }

    {
        let name = "more than 4 commands";
        let s = Scenario::new("auto-too-many-commands", true, "./cargo test");
        let packages = ["a", "b", "c", "d", "e"];
        let scopes: Vec<Value> = packages
            .iter()
            .map(|package| {
                json!({
                    "paths":[format!("crates/{package}/tests/**")],
                    "command":format!("./cargo test -p {package}")
                })
            })
            .collect();
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({
                "test":{"command":"./cargo test","scopes":scopes},
                "staticChecks":{"rust/check":"true"}
            })
            .to_string(),
        )
        .unwrap();
        let members: Vec<String> = packages
            .iter()
            .map(|package| format!("\"crates/{package}\""))
            .collect();
        std::fs::write(
            s.top.join("Cargo.toml"),
            format!(
                "[workspace]\nresolver = \"2\"\nmembers = [{}]\n",
                members.join(", ")
            ),
        )
        .unwrap();
        for package in packages {
            let folder = s.top.join("crates").join(package);
            std::fs::create_dir_all(folder.join("src")).unwrap();
            std::fs::write(
                folder.join("Cargo.toml"),
                format!(
                    "[package]\nname = \"{package}\"\nversion = \"0.0.0\"\nedition = \"2024\"\n"
                ),
            )
            .unwrap();
            std::fs::write(folder.join("src/lib.rs"), "pub fn value() -> u32 { 1 }\n").unwrap();
        }
        evidence_repo::write_executable(&s.top.join("cargo"), cargo, 0o755);
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        std::fs::write(s.top.join(".git/related-fail"), "1").unwrap();
        for package in packages {
            let tests = s.top.join("crates").join(package).join("tests");
            std::fs::create_dir_all(&tests).unwrap();
            std::fs::write(
                tests.join("new.rs"),
                "#[test]\nfn missing() {\n    panic!(\"missing behaviour\");\n}\n",
            )
            .unwrap();
        }
        assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass, "{name}");
        support::commit(&s.top);
        std::fs::remove_file(s.top.join(".git/related-fail")).unwrap();
        let _ = std::fs::remove_file(s.top.join(".git/related-runs"));
        let _ = std::fs::remove_file(s.top.join(".git/tree-calls"));
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let ctx = ctx_at_head(&s);
        assert_eq!(steps::build(&ctx), Verdict::Pass, "{name}");
        check_row(
            &s,
            &tree,
            name,
            &[
                "test -p a",
                "test -p b",
                "test -p c",
                "test -p d",
                "test -p e",
            ],
            Some(("configured", Some("too-many-commands"))),
            None,
            false,
        );
    }

    {
        let name = "explicit configured";
        let s = fixture(
            "explicit-configured",
            json!({"command":"./cargo test","selection":"configured"}),
        );
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let ctx = ctx_at_head(&s);
        assert_eq!(steps::build(&ctx), Verdict::Pass, "{name}");
        check_row(&s, &tree, name, &["test --no-fail-fast"], None, None, false);
    }

    {
        let name = "explicit related";
        let s = fixture(
            "explicit-related",
            json!({"command":"./cargo test","selection":"related"}),
        );
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let ctx = ctx_at_head(&s);
        assert_eq!(steps::build(&ctx), Verdict::Pass, "{name}");
        assert!(
            steps::statement_test_selection(&s.state, "build", &tree)
                .unwrap()
                .is_none(),
            "{name}: related records no test-selection"
        );
    }

    {
        let name = "docs only";
        let s = Scenario::new("auto-docs-only", true, "./cargo test");
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({
                "test":{"command":"./cargo test"},
                "staticChecks":{"rust/check":"true"}
            })
            .to_string(),
        )
        .unwrap();
        evidence_repo::write_executable(&s.top.join("cargo"), cargo, 0o755);
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        std::fs::create_dir_all(s.top.join("docs")).unwrap();
        std::fs::write(s.top.join("docs/note.md"), "Synthetic docs.\n").unwrap();
        support::commit(&s.top);
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let ctx = ctx_at_head(&s);
        assert_eq!(steps::build(&ctx), Verdict::Pass, "{name}");
        check_row(
            &s,
            &tree,
            name,
            &[],
            Some(("configured", Some("core-cannot-select"))),
            None,
            false,
        );
    }

    {
        let name = "selection budget";
        drop(manual.take());
        let s = fixture("selection-budget", json!({"command":"./cargo test"}));
        std::fs::write(
            s.top.join("src/implementation.rs"),
            "// Synthetic change.\n",
        )
        .unwrap();
        evidence_repo::write_executable(
            &s.top.join("cargo"),
            "#!/bin/sh\nif [ \"$1\" = tree ]; then sleep 2; echo 'shipping v0.0.0'; exit 0; fi\nprintf '%s\\n' \"$*\" >> .git/related-runs\nprintf '%s\\n' 'running 1 test' 'test missing ... ok' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n",
            0o755,
        );
        let _ = std::fs::remove_file(s.top.join(".git/related-runs"));
        let _ = std::fs::remove_file(s.top.join(".git/tree-calls"));
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let ctx = ctx_at_head(&s);
        assert_eq!(steps::build(&ctx), Verdict::Pass, "{name}");
        check_row(
            &s,
            &tree,
            name,
            &["test --no-fail-fast"],
            Some(("configured", Some("selection-budget"))),
            None,
            false,
        );
    }
    let _manual = clock.install();

    {
        let name = "a mode that changes";
        let s = fixture("a-mode-that-changes", json!({"command":"./cargo test"}));
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let ctx = ctx_at_head(&s);
        assert_eq!(steps::build(&ctx), Verdict::Pass, "{name} build 1");
        check_row(
            &s,
            &tree,
            &format!("{name} build 1"),
            &["test --test new"],
            Some(("related", None)),
            Some("./cargo test --test new"),
            false,
        );

        std::fs::write(s.top.join("rust-toolchain.toml"), "Synthetic toolchain.\n").unwrap();
        let _ = std::fs::remove_file(s.top.join(".git/related-runs"));
        let _ = std::fs::remove_file(s.top.join(".git/tree-calls"));
        assert_eq!(steps::build(&ctx), Verdict::Pass, "{name} build 2");
        check_row(
            &s,
            &tree,
            &format!("{name} build 2"),
            &["test --no-fail-fast"],
            Some(("configured", Some("core-cannot-select"))),
            None,
            false,
        );
        match steps::review_selection(&ctx).unwrap() {
            Some(Err(why)) => assert_eq!(why, "build ran the configured tests", "{name}"),
            other => panic!("{name} build 2: expected no reusable selection, got {other:?}"),
        }

        std::fs::remove_file(s.top.join("rust-toolchain.toml")).unwrap();
        let _ = std::fs::remove_file(s.top.join(".git/related-runs"));
        let _ = std::fs::remove_file(s.top.join(".git/tree-calls"));
        assert_eq!(steps::build(&ctx), Verdict::Pass, "{name} build 3");
        check_row(
            &s,
            &tree,
            &format!("{name} build 3"),
            &["test --test new"],
            Some(("related", None)),
            Some("./cargo test --test new"),
            false,
        );
        match steps::review_selection(&ctx).unwrap() {
            Some(Ok(reused)) => assert_eq!(reused.commands[0].command, "./cargo test --test new"),
            other => panic!("{name} build 3: expected a reusable selection, got {other:?}"),
        }
    }
}

#[cfg(unix)]
fn selected_build_cases() {
    use adlc_packs::related_plan::{Plan, PlannedCommand, PlannedTest};

    let s = Scenario::new("selected-build", true, "./cargo test");
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test": {"command": "./cargo test"}, "staticChecks": {"rust/check": "true"}})
            .to_string(),
    )
    .unwrap();
    let package = json!({"scripts": {"selected": "node baseline.js"}}).to_string();
    std::fs::write(s.top.join("package.json"), &package).unwrap();
    evidence_repo::write_executable(
        &s.top.join("cargo"),
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> .git/selected-runs\ncase $(cat .git/selected-mode) in\n  fail) rm .git/selected-mode; printf '%s\\n' 'failures:' '    missing' '' 'test result: FAILED. 0 passed; 1 failed' 'error: test failed, to rerun pass `-p shipping --test new`'; exit 101 ;;\n  zero) printf '%s\\n' 'running 0 tests' 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.00s'; exit 0 ;;\n  unknown) echo 'runner output is not recognized'; exit 0 ;;\n  slow) touch .git/selected-slow-started; exec sleep 30 ;;\n  edit) echo change > src/side-effect.rs ;;\nesac\ncase \"$*\" in *'--test passing'*) printf '%s\\n' 'running 0 tests' 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.00s'; exit 0 ;; esac\nprintf '%s\\n' 'running 1 test' 'test missing ... ok' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\nexit 0\n",
        0o755,
    );
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    std::fs::write(s.top.join(".git/selected-mode"), "fail").unwrap();
    s.red();
    support::commit(&s.top);
    let frozen_at = support::git(&s.top, &["rev-parse", "HEAD"]);
    let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
    let mut ctx = s.ctx();
    ctx.frozen_at = Some(frozen_at);
    let command = PlannedCommand {
        command: "./cargo test --test new".into(),
        reason: "The changed test target".into(),
        tests: vec![PlannedTest {
            path: "tests/new.rs".into(),
            name: None,
        }],
    };
    let plan = Plan {
        tree: tree.clone(),
        commands: vec![command],
        uncertainty: None,
    };
    let mode = |value: &str| std::fs::write(s.top.join(".git/selected-mode"), value).unwrap();
    let clear_runs = || {
        let _ = std::fs::remove_file(s.top.join(".git/selected-runs"));
    };
    let runs = || std::fs::read_to_string(s.top.join(".git/selected-runs")).unwrap_or_default();

    for (label, invoke) in [
        ("build", steps::build_selected as fn(&Ctx, &Plan) -> Verdict),
        (
            "post-review build",
            steps::build_full_selected as fn(&Ctx, &Plan) -> Verdict,
        ),
        (
            "static rebuild",
            steps::static_checks_selected as fn(&Ctx, &Plan) -> Verdict,
        ),
    ] {
        clear_runs();
        mode("pass");
        assert_eq!(invoke(&ctx, &plan), Verdict::Pass, "{label}");
        assert_eq!(
            runs().lines().collect::<Vec<_>>(),
            ["test --test new"],
            "{label}"
        );
        assert_eq!(
            steps::statement_test_scope(&s.top, &s.state).unwrap(),
            Some(json!({"command":"./cargo test --test new", "paths":["tests/new.rs"]})),
            "{label}"
        );
        let step = if label == "static rebuild" {
            "static-checks"
        } else {
            "build"
        };
        let record = steps::statement_related_tests(&s.state, step, &tree)
            .unwrap()
            .unwrap();
        assert_eq!(record["source"], "agent", "{label}");
        assert_eq!(record["commands"][0]["count"], 1, "{label}");
    }
    let mut after_review = s.ctx();
    after_review.frozen_at = ctx.frozen_at.clone();
    after_review.built_tree = Some(tree.clone());
    clear_runs();
    assert_eq!(
        steps::static_checks_after_review_selected(&after_review, &plan),
        Verdict::Pass
    );
    assert!(
        runs().is_empty(),
        "post-review static checks must not add a build"
    );
    assert_eq!(steps::statement_test_scope(&s.top, &s.state).unwrap(), None);

    for (label, altered, expected) in [
        (
            "stale tree",
            Plan {
                tree: "0".repeat(tree.len()),
                ..plan.clone()
            },
            "different tree",
        ),
        (
            "shell command",
            Plan {
                commands: vec![PlannedCommand {
                    command: "sh -c 'exit 0'".into(),
                    ..plan.commands[0].clone()
                }],
                ..plan.clone()
            },
            "must name an unchanged repository script",
        ),
        (
            "assignment before launcher",
            Plan {
                commands: vec![PlannedCommand {
                    command: "A=1 env sh -c 'exit 0'".into(),
                    ..plan.commands[0].clone()
                }],
                ..plan.clone()
            },
            "indirect shell or inline command launcher",
        ),
        (
            "assignment before shell",
            Plan {
                commands: vec![PlannedCommand {
                    command: "A=1 sh -c 'exit 0'".into(),
                    ..plan.commands[0].clone()
                }],
                ..plan.clone()
            },
            "must name an unchanged repository script",
        ),
        (
            "assignment before inline node",
            Plan {
                commands: vec![PlannedCommand {
                    command: "A=1 node -e 'process.exit(0)'".into(),
                    ..plan.commands[0].clone()
                }],
                ..plan.clone()
            },
            "cannot run inline interpreter code",
        ),
        (
            "inline node",
            Plan {
                commands: vec![PlannedCommand {
                    command: "node -e 'process.exit(0)'".into(),
                    ..plan.commands[0].clone()
                }],
                ..plan.clone()
            },
            "cannot run inline interpreter code",
        ),
        (
            "inline ruby",
            Plan {
                commands: vec![PlannedCommand {
                    command: "ruby -e 'exit 0'".into(),
                    ..plan.commands[0].clone()
                }],
                ..plan.clone()
            },
            "cannot run inline interpreter code",
        ),
        (
            "inline python",
            Plan {
                commands: vec![PlannedCommand {
                    command: "python -c 'pass'".into(),
                    ..plan.commands[0].clone()
                }],
                ..plan.clone()
            },
            "cannot run inline interpreter code",
        ),
        (
            "broad command",
            Plan {
                commands: vec![PlannedCommand {
                    command: "./cargo test".into(),
                    ..plan.commands[0].clone()
                }],
                ..plan.clone()
            },
            "broad test command",
        ),
        (
            "broad wrapped runner",
            Plan {
                commands: vec![PlannedCommand {
                    command: "npx --no-install vitest run".into(),
                    ..plan.commands[0].clone()
                }],
                ..plan.clone()
            },
            "broad test command",
        ),
        (
            "broad wrapped ruby runner",
            Plan {
                commands: vec![PlannedCommand {
                    command: "bundle exec rspec".into(),
                    ..plan.commands[0].clone()
                }],
                ..plan.clone()
            },
            "broad test command",
        ),
        (
            "assignment before broad cargo",
            Plan {
                commands: vec![PlannedCommand {
                    command: "A=1 ./cargo test --workspace".into(),
                    ..plan.commands[0].clone()
                }],
                ..plan.clone()
            },
            "broad test command",
        ),
        (
            "assignment before broad wrapper",
            Plan {
                commands: vec![PlannedCommand {
                    command: "A=1 npx --no-install vitest run".into(),
                    ..plan.commands[0].clone()
                }],
                ..plan.clone()
            },
            "broad test command",
        ),
        (
            "other broad cargo form",
            Plan {
                commands: vec![PlannedCommand {
                    command: "./cargo test --workspace".into(),
                    ..plan.commands[0].clone()
                }],
                ..plan.clone()
            },
            "broad test command",
        ),
        (
            "edited package script",
            Plan {
                commands: vec![PlannedCommand {
                    command: "npm run selected -- tests/new.rs".into(),
                    ..plan.commands[0].clone()
                }],
                ..plan.clone()
            },
            "change edits that script",
        ),
        (
            "missing shell script",
            Plan {
                commands: vec![PlannedCommand {
                    command: "sh ./missing-script.sh".into(),
                    ..plan.commands[0].clone()
                }],
                ..plan.clone()
            },
            "Cannot inspect selected script",
        ),
        (
            "invalid command syntax",
            Plan {
                commands: vec![PlannedCommand {
                    command: "./cargo test | cat".into(),
                    ..plan.commands[0].clone()
                }],
                ..plan.clone()
            },
            "shell character",
        ),
        (
            "missing listed file",
            Plan {
                commands: vec![PlannedCommand {
                    tests: vec![
                        PlannedTest {
                            path: "tests/new.rs".into(),
                            name: None,
                        },
                        PlannedTest {
                            path: "tests/absent.rs".into(),
                            name: None,
                        },
                    ],
                    ..plan.commands[0].clone()
                }],
                ..plan.clone()
            },
            "does not exist or is not a regular file",
        ),
        (
            "missing frozen path",
            Plan {
                commands: vec![PlannedCommand {
                    tests: vec![PlannedTest {
                        path: "tests/passing.rs".into(),
                        name: None,
                    }],
                    ..plan.commands[0].clone()
                }],
                ..plan.clone()
            },
            "required path",
        ),
    ] {
        clear_runs();
        if label == "edited package script" {
            std::fs::write(
                s.top.join("package.json"),
                json!({"scripts": {"selected": "node changed.js"}}).to_string(),
            )
            .unwrap();
        }
        let verdict = steps::build_selected(&ctx, &altered);
        let Verdict::Refused {
            code,
            message,
            next,
        } = verdict
        else {
            panic!("{label}: expected a no-try refusal, got {verdict:?}");
        };
        assert_eq!(code, "related-tests-invalid", "{label}: {message}");
        assert!(message.contains(expected), "{label}: {message}");
        assert!(!next.is_empty(), "{label}");
        assert!(runs().is_empty(), "{label} ran a test command");
        if label == "edited package script" {
            std::fs::write(s.top.join("package.json"), &package).unwrap();
        }
    }
    std::fs::write(s.top.join("package.json"), "{").unwrap();
    let unreadable_script = Plan {
        commands: vec![PlannedCommand {
            command: "npm run selected -- tests/new.rs".into(),
            ..plan.commands[0].clone()
        }],
        ..plan.clone()
    };
    refusal(
        steps::build_selected(&ctx, &unreadable_script),
        "no regular file or is not JSON",
    );
    std::fs::write(s.top.join("package.json"), &package).unwrap();
    let missing_program = Plan {
        commands: vec![PlannedCommand {
            command: "./missing-selected-program --related".into(),
            ..plan.commands[0].clone()
        }],
        ..plan.clone()
    };
    let verdict = steps::build_selected(&ctx, &missing_program);
    assert!(matches!(verdict, Verdict::Setup { .. }), "{verdict:?}");
    clear_runs();
    let empty = Plan {
        commands: vec![],
        ..plan.clone()
    };
    let Verdict::Refused { code, message, .. } = steps::build_selected(&ctx, &empty) else {
        panic!("an empty plan must use a no-try refusal");
    };
    assert_eq!(code, "related-tests-invalid");
    assert!(message.contains("no commands"), "{message}");
    assert!(runs().is_empty());
    clear_runs();
    mode("fail");
    let known = refusal(
        steps::build_selected(&ctx, &plan),
        "failed with exit code 101",
    );
    assert!(!known.contains("could not verify"), "{known}");
    assert_eq!(runs().lines().collect::<Vec<_>>(), ["test --test new"]);
    assert!(!s.state.join("output/build/test-rerun.log").exists());
    assert!(!s.state.join(steps::FLAKY_FILE).exists());

    clear_runs();
    mode("zero");
    refusal(
        steps::build_selected(&ctx, &plan),
        "reported zero tests for frozen test",
    );
    assert_eq!(runs().lines().collect::<Vec<_>>(), ["test --test new"]);
    let zero = steps::statement_related_tests(&s.state, "build", &tree)
        .unwrap()
        .unwrap();
    assert_eq!(zero["commands"][0]["count"], "zero");
    assert!(zero["commands"][0]["warning"].is_string());

    clear_runs();
    mode("unknown");
    assert_eq!(steps::build_selected(&ctx, &plan), Verdict::Pass);
    let unknown = steps::statement_related_tests(&s.state, "build", &tree)
        .unwrap()
        .unwrap();
    assert_eq!(unknown["commands"][0]["count"], "unknown");
    assert_eq!(unknown["commands"][0]["verified"], false);
    assert!(
        steps::statement_unproven(&s.state, "build", &tree)
            .unwrap()
            .is_some()
    );

    let mut named = plan.clone();
    named.commands[0].tests[0].name = Some("missing".into());
    mode("pass");
    assert_eq!(steps::build_selected(&ctx, &named), Verdict::Pass);

    let mut with_warning = plan.clone();
    with_warning.commands.push(PlannedCommand {
        command: "./cargo test --test passing".into(),
        reason: "A related existing target".into(),
        tests: vec![PlannedTest {
            path: "tests/passing.rs".into(),
            name: None,
        }],
    });
    assert_eq!(steps::build_selected(&ctx, &with_warning), Verdict::Pass);
    let warning = steps::statement_related_tests(&s.state, "build", &tree)
        .unwrap()
        .unwrap();
    assert_eq!(warning["commands"][1]["count"], "zero");
    assert!(warning["commands"][1]["warning"].is_string());

    clear_runs();
    mode("pass");
    s.spec(
        &support::file_check("missing-check"),
        &support::file_check("Cargo.lock"),
    );
    refusal(steps::build_selected(&ctx, &plan), "Check 1");
    assert!(
        runs().is_empty(),
        "a failed Appendix check must stop selected tests"
    );
    s.spec(
        &support::file_check("Cargo.toml"),
        &support::file_check("Cargo.lock"),
    );

    mode("edit");
    refusal(steps::build_selected(&ctx, &plan), "changed the code");
    std::fs::remove_file(s.top.join("src/side-effect.rs")).unwrap();
    mode("slow");
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let _advance = support::AdvanceAfter::new(
        &clock,
        s.top.join(".git/selected-slow-started"),
        Duration::from_secs(3),
    );
    let mut timeout = s.budget(Duration::from_secs(3));
    timeout.frozen_at = ctx.frozen_at.clone();
    refusal(steps::build_selected(&timeout, &plan), "timeout");
    drop((_advance, _clock));

    // An agent-proposed custom command runs, but its exit does not prove that the frozen
    // tests ran. Another command may have no named test identities.
    let custom = Scenario::new("selected-custom", true, "./check");
    custom.script("exit 1");
    std::fs::write(
        custom.top.join("selected.sh"),
        "touch .git/selected-shell-ran\n",
    )
    .unwrap();
    evidence_repo::write_executable(
        &custom.top.join("change-selected"),
        "#!/bin/sh\nprintf '%s\\n' 'exit 0' > selected.sh\n",
        0o755,
    );
    support::commit(&custom.top);
    changes::record_base(&custom.top, &custom.state).unwrap();
    custom.red();
    support::commit(&custom.top);
    let frozen_at = support::git(&custom.top, &["rev-parse", "HEAD"]);
    let custom_tree = support::git(&custom.top, &["rev-parse", "HEAD^{tree}"]);
    custom.script("exit 0");
    let mut custom_ctx = custom.ctx();
    custom_ctx.frozen_at = Some(frozen_at);
    let custom_plan = Plan {
        tree: custom_tree.clone(),
        commands: vec![
            PlannedCommand {
                command: "./check --focused".into(),
                reason: "A custom related test".into(),
                tests: vec![PlannedTest {
                    path: "tests/new.rs".into(),
                    name: Some("missing".into()),
                }],
            },
            PlannedCommand {
                command: "./check --other".into(),
                reason: "A custom test with unknown identities".into(),
                tests: vec![],
            },
            PlannedCommand {
                command: "sh ./selected.sh".into(),
                reason: "An unchanged repository test script".into(),
                tests: vec![],
            },
            PlannedCommand {
                command: "A=1 sh ./selected.sh".into(),
                reason: "The same script with an environment setting".into(),
                tests: vec![],
            },
        ],
        uncertainty: Some("The custom command has no recognized test output".into()),
    };
    assert_eq!(
        steps::build_selected(&custom_ctx, &custom_plan),
        Verdict::Pass
    );
    let evidence = steps::statement_unproven(&custom.state, "build", &custom_tree)
        .unwrap()
        .unwrap();
    let evidence: Value = serde_json::from_slice(&evidence).unwrap();
    assert_eq!(evidence["files"], json!(["tests/new.rs"]));
    assert_eq!(evidence["commands"], json!(["./check --focused"]));
    let record = steps::statement_related_tests(&custom.state, "build", &custom_tree)
        .unwrap()
        .unwrap();
    assert_eq!(record["commands"][0]["verified"], false);
    assert_eq!(record["commands"][0]["reason"], "A custom related test");
    assert_eq!(record["commands"][1]["tests"], json!([]));
    assert_eq!(record["commands"][1]["verified"], false);
    assert_eq!(record["commands"][2]["verified"], false);
    assert_eq!(record["commands"][3]["verified"], false);
    assert!(custom.top.join(".git/selected-shell-ran").exists());
    // A failed custom command says that ADLC could not verify it.
    custom.script("exit 1");
    let failed = refusal(
        steps::build_selected(&custom_ctx, &custom_plan),
        "ADLC could not verify the custom command `./check --focused`",
    );
    assert!(
        failed.contains("could not verify the custom command `./check --other`"),
        "{failed}"
    );
    custom.script("exit 0");
    std::fs::write(custom.top.join("selected.sh"), "exit 0\n").unwrap();
    let Verdict::Refused { code, message, .. } = steps::build_selected(&custom_ctx, &custom_plan)
    else {
        panic!("a changed selected script must refuse without spending a try");
    };
    assert_eq!(code, "related-tests-invalid");
    assert!(
        message.contains("missing or changed since the run base"),
        "{message}"
    );
    std::fs::write(
        custom.top.join("selected.sh"),
        "touch .git/selected-shell-ran\n",
    )
    .unwrap();
    custom.spec("./change-selected", &support::file_check("Cargo.lock"));
    let message = refusal(
        steps::build_selected(&custom_ctx, &custom_plan),
        "missing or changed since the run base",
    );
    assert!(message.contains("changed the code"), "{message}");
}

#[test]
fn build_falls_back_when_the_change_leaves_every_scope() {
    let s = scoped_scenario();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    // Post-review build keeps the scoped selection from changed paths instead of forcing test.command.
    assert_eq!(steps::build_full(&s.ctx()), Verdict::Pass);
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
            "selection":"configured",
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
    let command = support::file_check("missing");
    let s = Scenario::new("format-outside-tests", true, &command);
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({
            "test": {"command": command},
            "repositoryChecks": [{
                "name": "format",
                "kind": "format",
                "command": "rustfmt --check --edition 2024 src/lib.rs"
            }]
        })
        .to_string(),
    )
    .unwrap();
    support::commit_config(&s.top);
    let path = s.top.join("src/lib.rs");
    let source = std::fs::read_to_string(&path).unwrap() + "\npub fn extra( )->u32{1}\n";
    std::fs::write(path, source).unwrap();
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    s.red();
    let log =
        std::fs::read_to_string(s.state.join("output/test-first/repository-format.log")).unwrap();
    assert!(log.replace('\\', "/").contains("src/lib.rs"), "{log}");
}

#[test]
fn test_first_uses_the_repository_format_check() {
    for command in [
        "git --version",
        "git diff --no-index -- tests/new.rs Cargo.toml",
        "missing-synthetic-formatter",
    ] {
        let s = Scenario::new("format-replacement", true, &support::file_check("missing"));
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({
                "test": {"command": support::file_check("missing")},
                "repositoryChecks": [{"name": "format", "kind": "format", "command": command}]
            })
            .to_string(),
        )
        .unwrap();
        support::commit_config(&s.top);
        std::fs::write(
            s.top.join("tests/new.rs"),
            "#[test] fn missing( ){panic!(\"missing\");}\n",
        )
        .unwrap();
        let verdict = steps::test_first(&s.ctx());
        if command.starts_with("git diff") {
            let message = refusal(verdict, command);
            assert!(
                message.contains("repository/format") && message.contains("tests/new.rs"),
                "{message}"
            );
        } else {
            assert_eq!(verdict, Verdict::Pass);
        }
    }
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
            json!({"test":{"command":"test -f missing"},"repositoryChecks":[{"name":"format","kind":"format","command":"./check {files}"}]}).to_string(),
        ).unwrap();
        support::commit_config(&s.top);
        std::fs::write(s.top.join("tests/new.rs"), "#[test]\nfn missing() {}\n").unwrap();
        std::fs::write(s.top.join("src/changed.rs"), "// Synthetic change.\n").unwrap();
        let verdict = steps::test_first(&s.ctx());
        if refuses {
            let message = refusal(verdict, "repository/format");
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
        } else {
            assert_eq!(verdict, Verdict::Pass);
        }
        let log = std::fs::read_to_string(s.state.join("output/test-first/repository-format.log"))
            .unwrap();
        assert!(log.starts_with(path) && log.len() > 4096, "{log}");
    }
}

#[cfg(unix)]
#[test]
fn test_first_refuses_an_exhausted_format_budget_without_freezing() {
    let s = Scenario::new("format-budget", true, "test -f missing");
    s.script("touch .git/format-started\nexec sleep 2");
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":"test -f missing"},"repositoryChecks":[{"name":"format","kind":"format","command":"./check"}]})
            .to_string(),
    )
    .unwrap();
    support::commit_config(&s.top);
    std::fs::write(s.top.join("tests/new.rs"), "#[test]\nfn missing() {}\n").unwrap();
    // The budget starts at the command, so setup on a loaded host cannot spend it.
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let _advance = support::AdvanceAfter::new(
        &clock,
        s.top.join(".git/format-started"),
        Duration::from_secs(1),
    );
    refusal(
        steps::test_first(&s.budget(Duration::from_secs(1))),
        "The step time budget ran out while `repository/format` ran.",
    );
    assert!(
        s.state
            .join("output/test-first/repository-format.log")
            .exists()
    );
}

#[test]
fn skipped_test_first_runs_no_format_check() {
    let s = Scenario::new("skip-format", false, "git --version");
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":"git --version"},"repositoryChecks":[{"name":"format","kind":"format","command":"git diff --no-index --output=.git/format-ran -- tests/new.rs Cargo.toml"}]})
            .to_string(),
    )
    .unwrap();
    support::commit_config(&s.top);
    std::fs::write(s.top.join("tests/new.rs"), "#[test] fn unformatted( ){}\n").unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert!(!s.top.join(".git/format-ran").exists());
    assert!(
        !s.state
            .join("output/test-first/repository-format.log")
            .exists()
    );
}

#[test]
fn prepare_without_test_first_seals_ticket_and_skip_rejects_drift() {
    let s = Scenario::new("prepare-ticket-seal", false, "git --version");
    assert_eq!(steps::prepare_without_test_first(&s.ctx()), Verdict::Pass);
    let path = format!(".adlc/changes/{RUN}/ticket.json");
    let record: Value =
        serde_json::from_slice(&std::fs::read(s.state.join("ticket-seal.json")).unwrap()).unwrap();
    let expected = adlc_packs::test_record::freeze(&s.top, std::slice::from_ref(&path)).unwrap();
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
            "Restore {path} from ADLC's sealed copy, in a POSIX shell: cp {} {}, then call done again.",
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
fn required_mutation_without_a_build_snapshot_refuses() {
    let s = Scenario::new("required-mutation-missing-build", false, "git --version");
    assert_eq!(steps::prepare_without_test_first(&s.ctx()), Verdict::Pass);
    let mut ctx = s.ctx();
    ctx.tests_required = true;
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
    assert_eq!(
        std::fs::read(s.state.join("ticket-seal.json")).unwrap(),
        b"{"
    );
}

#[test]
fn deleting_the_ticket_seal_cannot_create_an_unlocked_seal() {
    let s = Scenario::new("lost-ticket-seal-state", false, "git --version");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    std::fs::remove_file(s.state.join("ticket-seal.json")).unwrap();
    let error = adlc_packs::test_record::verify_ticket(&s.top, RUN, &s.state).unwrap_err();
    assert!(error.next.contains("restart"), "{error}");
    let path = s.top.join(format!(".adlc/changes/{RUN}/ticket.json"));
    let written =
        adlc_ticket::ticket::record_answer(&path, "D2", "Keep this boundary?", "Yes", None)
            .unwrap()
            .unwrap();
    assert!(adlc_packs::test_record::seal_ticket(&s.top, RUN, &s.state, &written).is_err());
    assert!(!s.state.join("ticket-seal.json").exists());
}

#[test]
fn locked_ticket_rejects_planner_and_core_resealing() {
    let s = Scenario::new("immutable-ticket", false, "git --version");
    assert_eq!(steps::prepare_without_test_first(&s.ctx()), Verdict::Pass);
    let seal = std::fs::read(s.state.join("ticket-seal.json")).unwrap();
    assert!(adlc_packs::test_record::accept_planner_ticket(&s.top, RUN, &s.state).is_err());
    let path = s.top.join(format!(".adlc/changes/{RUN}/ticket.json"));
    let written =
        adlc_ticket::ticket::record_answer(&path, "D2", "Change the frozen plan?", "No", None)
            .unwrap()
            .unwrap();
    assert!(adlc_packs::test_record::seal_ticket(&s.top, RUN, &s.state, &written).is_err());
    assert_eq!(
        std::fs::read(s.state.join("ticket-seal.json")).unwrap(),
        seal
    );
    refusal(steps::mutation(&s.ctx()), "keeps its ticket as sealed");
}

/// A scenario past `build`, ready for `mutation`. Each call copies one prepared scenario.
fn mutation_ready(label: &str) -> Scenario {
    Scenario::prepared("steps-mutation-ready", label, || {
        build_mutation_ready(label)
    })
}

fn build_mutation_ready(label: &str) -> Scenario {
    let command = format!("./.git/mutation-baseline{}", std::env::consts::EXE_SUFFIX);
    let s = Scenario::build_new(label, true, &command);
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
    // This fixture tests the step's own classic baseline, so build keeps no test run for it
    // (contract, "Mutation: the build's test run as the classic baseline").
    std::fs::remove_file(s.state.join("build-baseline.json")).unwrap();
    s
}

fn mutation_refusal(verdict: Verdict) -> (String, String) {
    let Verdict::NotReady { message, next } = verdict else {
        panic!("expected mutation refusal")
    };
    (message, next)
}

#[test]
fn a_baseline_failure_with_no_named_test_blames_no_new_test_file() {
    let s = mutation_ready("baseline-repair");
    std::fs::write(s.top.join(".git/baseline-mode"), "fail").unwrap();
    let (message, next) = mutation_refusal(steps::mutation(&s.ctx()));
    assert!(message.contains("without mutants"), "{message}");
    // The output names no failed test, so the refusal blames no new test file.
    assert!(!next.contains("new test file"), "{next}");
    assert!(next.contains("names no failed test"), "{next}");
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

    // After a finish, the explanations live in the run record. A later round keeps them,
    // whether all of them are folded or a new mutation.json adds some.
    let record = path.with_file_name("run-record.json");
    let folded = |notes: &[Value]| {
        json!({"runFiles":{"mutation.json":{"schema":"adlc.mutation-notes/1","explanations":notes}}})
            .to_string()
    };
    let (earlier, later) = notes.split_at(notes.len() / 2);
    for (in_record, in_file) in [(&notes[..], None), (earlier, Some(later))] {
        std::fs::write(&record, folded(in_record)).unwrap();
        match in_file {
            Some(own) => std::fs::write(
                &path,
                json!({"schema":"adlc.mutation-notes/1","explanations":own}).to_string(),
            )
            .unwrap(),
            None => std::fs::remove_file(&path).unwrap(),
        }
        // The feedback round builds again after the finish commit.
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
        let totals = adlc_packs::mutation::check_with_totals(&s.ctx()).unwrap();
        let mut got = totals["explained"].as_array().unwrap().clone();
        got.sort_by_key(|entry| entry["mutant"].to_string());
        let mut want = expected.clone();
        want.sort_by_key(|entry| entry["mutant"].to_string());
        assert_eq!(got, want, "in the file: {in_file:?}");
    }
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
    // The marker counts only at the start of a line, so quoted source text does not refuse.
    s.script(&format!(
        "echo 'let marker = \"{marker} quoted\";'\necho 'missing behaviour'\nexit 101"
    ));
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
}

#[test]
fn static_base_vectors_pass() {
    const FILE: &str = "packs/static-base.jsonl";
    let cases = adlc_conformance::vectors::parse(
        FILE,
        include_str!("../../../../conformance/vectors/packs/static-base.jsonl"),
    )
    .expect("read static-base vectors");
    assert!(!cases.is_empty(), "add vectors to {FILE}");
    let mut failures = Vec::new();
    for case in cases {
        adlc_conformance::schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        let lines = |field: &str, root: &str| {
            let output: Vec<&str> = case
                .get(field)
                .as_array()
                .unwrap()
                .iter()
                .map(|line| line.as_str().unwrap())
                .collect();
            let roots: Vec<String> = case
                .value
                .get(root)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .into_iter()
                .collect();
            adlc_packs::static_base::failure_lines(&output.join("\n"), &roots)
        };
        let same = adlc_packs::static_base::same_on_base(
            &lines("branch", "branchRoot"),
            &lines("base", "baseRoot"),
        );
        let judged = if same { "base" } else { "new" };
        if judged != case.str("expect") {
            failures.push(format!("{}: judged {judged}", case.at()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn failed_first_vectors_pass() {
    const FILE: &str = "packs/failed-first.jsonl";
    let cases = adlc_conformance::vectors::parse(
        FILE,
        include_str!("../../../../conformance/vectors/packs/failed-first.jsonl"),
    )
    .expect("read failed-first vectors");
    assert!(!cases.is_empty(), "add vectors to {FILE}");
    let mut failures = Vec::new();
    for case in cases {
        adlc_conformance::schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        let step = case
            .value
            .get("step")
            .and_then(Value::as_str)
            .unwrap_or("build");
        let mut command = json!({
            "command": case.str("command"),
            "exit": "exit code 101",
            "tests": case.get("tests"),
            "tail": "",
        });
        if let Some(targets) = case.value.get("targets") {
            command["targets"] = targets.clone();
        }
        let record = json!({
            "schema": "adlc.failed-tests/1",
            "step": step,
            "tree": null,
            "commands": [command],
        });
        let before: Vec<String> = case
            .value
            .get("before")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|name| name.as_str().unwrap().to_string())
            .collect();
        let reruns = adlc_packs::failed_tests::named_reruns(&record, "build", &before);
        let got = reruns.first().map(|rerun| rerun.rerun.as_str());
        let expected = case.value.get("rerun").and_then(Value::as_str);
        let expected_len = if expected.is_some() { 1 } else { 0 };
        if got != expected || reruns.len() != expected_len {
            failures.push(format!("{}: got {got:?}, expected {expected:?}", case.at()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn test_outside_run_vectors_pass() {
    const FILE: &str = "test-first/test-outside-run.jsonl";
    let cases = adlc_conformance::vectors::parse(
        FILE,
        include_str!("../../../../conformance/vectors/test-first/test-outside-run.jsonl"),
    )
    .expect("read test-outside-run vectors");
    let mut failures = Vec::new();
    for case in cases {
        adlc_conformance::schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        let texts = |field: &str| -> Vec<String> {
            case.value
                .get(field)
                .and_then(|v| v.as_array())
                .map(|list| {
                    list.iter()
                        .map(|text| text.as_str().unwrap().to_owned())
                        .collect()
                })
                .unwrap_or_default()
        };
        let refusal = adlc_packs::test_first_outside_run_refusal(
            &texts("output").join("\n"),
            &texts("runTests"),
            &texts("modules"),
        );
        let cause = refusal
            .as_ref()
            .map_or("pass", |error| error.cause.unwrap_or("none"));
        if cause != case.get("expect").as_str().unwrap() {
            failures.push(format!("{}: judged {cause}", case.at()));
            continue;
        }
        let Some(refusal) = refusal else { continue };
        for (field, text) in [
            ("messageIncludes", &refusal.message),
            ("nextIncludes", &refusal.next),
        ] {
            for part in texts(field) {
                if !text.contains(&part) {
                    failures.push(format!("{}: {field} {part:?} in {text:?}", case.at()));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn pytest_outcome_vectors_pass() {
    const FILE: &str = "test-first/pytest-outcome.jsonl";
    let cases = adlc_conformance::vectors::parse(
        FILE,
        include_str!("../../../../conformance/vectors/test-first/pytest-outcome.jsonl"),
    )
    .expect("read pytest-outcome vectors");
    let mut failures = Vec::new();
    for case in cases {
        adlc_conformance::schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        let texts = |field: &str| -> Vec<String> {
            case.value
                .get(field)
                .and_then(|v| v.as_array())
                .map(|list| {
                    list.iter()
                        .map(|text| text.as_str().unwrap().to_owned())
                        .collect()
                })
                .unwrap_or_default()
        };
        let exit = i32::try_from(case.get("exit").as_u64().unwrap()).unwrap();
        let refusal = adlc_packs::test_first_pytest_refusal(
            &texts("output").join("\n"),
            exit,
            &texts("runFiles"),
        );
        let cause = refusal
            .as_ref()
            .map_or("pass", |error| error.cause.unwrap_or("none"));
        if cause != case.get("expect").as_str().unwrap() {
            failures.push(format!("{}: judged {cause}", case.at()));
            continue;
        }
        let Some(refusal) = refusal else { continue };
        for (field, text) in [
            ("messageIncludes", &refusal.message),
            ("nextIncludes", &refusal.next),
        ] {
            for part in texts(field) {
                if !text.contains(&part) {
                    failures.push(format!("{}: {field} {part:?} in {text:?}", case.at()));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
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
        let Some(expect) = case.value.get("expect").and_then(|v| v.as_str()) else {
            continue;
        };
        let texts = |field: &str| -> Vec<String> {
            case.value
                .get(field)
                .and_then(|v| v.as_array())
                .map(|list| {
                    list.iter()
                        .map(|text| text.as_str().unwrap().to_owned())
                        .collect()
                })
                .unwrap_or_default()
        };
        let refusal =
            adlc_packs::test_first_timeout_refusal(&output.join("\n"), &texts("runTests"));
        let cause = refusal
            .as_ref()
            .map_or("pass", |error| error.cause.unwrap_or("none"));
        if cause != expect {
            failures.push(format!("{}: judged {cause}", case.at()));
            continue;
        }
        let Some(refusal) = refusal else { continue };
        for (field, text, wanted) in [
            ("messageIncludes", &refusal.message, true),
            ("nextIncludes", &refusal.next, true),
            ("nextExcludes", &refusal.next, false),
        ] {
            for part in texts(field) {
                if text.contains(&part) != wanted {
                    failures.push(format!("{}: {field} {part:?} in {text:?}", case.at()));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[cfg(unix)]
#[test]
fn test_first_refuses_tests_that_timed_out_without_a_record() {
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
    // A slow test that passes is not a timeout; the failure of a fast test is proof.
    s.script(
        "echo 'test slow has been running for over 60 seconds'\necho 'test slow ... ok'\necho 'test new::waits_for_serve ... FAILED'\nexit 101",
    );
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    // Only the run's tests are proof (rows: name, script, refusal message or pass).
    for (name, script, refusal) in [
        (
            "unrelated-timeout-fast-run-test",
            "echo 'test retroactive::carries_evidence has been running for over 60 seconds'\necho 'test new::waits_for_serve ... FAILED'\necho 'test retroactive::carries_evidence ... FAILED'\nexit 101",
            None,
        ),
        (
            "unrelated-timeout-only",
            "echo 'test new::waits_for_serve ... ok'\necho 'test retroactive::carries_evidence has been running for over 60 seconds'\necho 'test retroactive::carries_evidence ... FAILED'\nexit 101",
            Some(
                "`retroactive::carries_evidence`. The environment, such as a loaded machine, is the likely cause.",
            ),
        ),
    ] {
        let s = Scenario::new(name, true, "./check");
        std::fs::write(
            s.top.join("tests/new.rs"),
            "#[test]\nfn waits_for_serve() {\n    panic!(\"no answer\");\n}\n",
        )
        .unwrap();
        s.script(script);
        match (steps::test_first(&s.ctx()), refusal) {
            (Verdict::Pass, None) => {}
            (Verdict::NotReady { message, next }, Some(text)) => {
                assert!(message.contains(text), "{name}: {message}");
                // The builder cannot change a test outside the run.
                assert!(
                    next.contains("Do not change the named tests") && !next.contains("fail fast"),
                    "{name}: {next}"
                );
            }
            (verdict, _) => panic!("{name}: {verdict:?}"),
        }
    }
}

/// At `test-first` only a failed run test is proof (contract §6, "`test-first`: only a run
/// test is proof"). Each row: label, the run's test file and its text, the fake Cargo
/// output, whether a test data file changed too, and the refusal cause or `None` with the
/// tests that `failed-before-change.json` records.
#[cfg(unix)]
#[test]
fn test_first_proof_needs_a_failed_run_test() {
    type Row<'a> = (
        &'a str,
        &'a str,
        String,
        bool,
        Result<&'a [&'a str], &'a str>,
    );
    let new = "tests/new.rs";
    let module = "tests/it/foo.rs";
    let lines = |failed: &[&str], list: String| {
        let failed: Vec<String> = failed
            .iter()
            .map(|name| format!("'test {name} ... FAILED'"))
            .collect();
        format!("{} {list}", failed.join(" "))
    };
    let rows: [Row; 8] = [
        (
            "only other tests",
            new,
            lines(&["lock::tests::free"], unit_failure_lines(&["lock::tests::free"])),
            false,
            Err("test-failed-outside-run"),
        ),
        (
            "a run test and another test",
            new,
            lines(
                &["missing", "lock::tests::free"],
                unit_failure_lines(&["missing", "lock::tests::free"]),
            ),
            false,
            Ok(&["lock::tests::free"]),
        ),
        (
            "no test names",
            new,
            "'error[E0425]: cannot find function `parse_flag` in this scope'".into(),
            false,
            Ok(&[]),
        ),
        (
            "a changed test data file",
            new,
            lines(&["lock::tests::free"], unit_failure_lines(&["lock::tests::free"])),
            true,
            Ok(&["lock::tests::free"]),
        ),
        (
            "a standalone test module",
            module,
            lines(
                &["foo::case_one", "sibling::broken"],
                "'failures:' '    foo::case_one' '    sibling::broken' '' 'test result: FAILED. 0 passed; 2 failed' '' 'error: test failed, to rerun pass `-p shipping --test it`'".into(),
            ),
            false,
            Ok(&["sibling::broken"]),
        ),
        (
            "only another module of the target",
            module,
            lines(
                &["sibling::broken"],
                "'failures:' '    sibling::broken' '' 'test result: FAILED. 0 passed; 1 failed' '' 'error: test failed, to rerun pass `-p shipping --test it`'".into(),
            ),
            false,
            Err("test-failed-outside-run"),
        ),
        (
            "a unit test of a same-named source module",
            module,
            lines(
                &["foo::tests::case_one"],
                "'failures:' '    foo::tests::case_one' '' 'test result: FAILED. 0 passed; 1 failed' '' 'error: test failed, to rerun pass `-p shipping --lib`'".into(),
            ),
            false,
            Err("test-failed-outside-run"),
        ),
        (
            // The log passes its size limit, so ADLC reads the tail, which lost the
            // run test's line.
            "a cut tail",
            new,
            r#"'test missing ... FAILED' "$(head -c 1100000 /dev/zero | tr '\0' x)" 'test lock::tests::free ... FAILED'"#.into(),
            false,
            Ok(&[]),
        ),
    ];
    for (label, test_file, output, data, expected) in rows {
        let s = Scenario::new(
            &format!("outside-run-{}", label.replace(' ', "-")),
            true,
            "./cargo test",
        );
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({
                "test": {"command": "./cargo test", "dataFiles": ["testdata/*.jsonl"]},
                "staticChecks": {"rust/check": "true"}
            })
            .to_string(),
        )
        .unwrap();
        std::fs::create_dir_all(s.top.join("tests/it")).unwrap();
        std::fs::write(s.top.join("tests/it/main.rs"), "mod foo;\nmod sibling;\n").unwrap();
        std::fs::write(
            s.top.join("tests/it/sibling.rs"),
            "#[test]\nfn broken() {}\n",
        )
        .unwrap();
        // A source module of the same name does not include the test module.
        std::fs::write(s.top.join("src/lib.rs"), "pub mod foo;\n").unwrap();
        std::fs::write(s.top.join("src/foo.rs"), "pub fn case_one() {}\n").unwrap();
        std::fs::create_dir_all(s.top.join("testdata")).unwrap();
        std::fs::write(s.top.join("testdata/cases.jsonl"), "{\"id\":\"base\"}\n").unwrap();
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        evidence_repo::write_executable(
            &s.top.join("cargo"),
            &format!("#!/bin/sh\nprintf '%s\\n' {output}\nexit 101\n"),
            0o755,
        );
        std::fs::write(
            s.top.join(test_file),
            "#[test]\nfn missing() {\n    panic!(\"missing behaviour\");\n}\n",
        )
        .unwrap();
        if data {
            std::fs::write(
                s.top.join("testdata/cases.jsonl"),
                "{\"id\":\"base\"}\n{\"id\":\"new\"}\n",
            )
            .unwrap();
        }
        let (verdict, trace) = adlc_packs::trace::recording(|| steps::test_first(&s.ctx()));
        let recorded = adlc_packs::test_failure::before_change(&s.state)
            .map(|record| record.names())
            .unwrap_or_default();
        match expected {
            Ok(names) => {
                assert_eq!(verdict, Verdict::Pass, "{label}");
                assert_eq!(recorded, names, "{label}");
            }
            Err(cause) => {
                let Verdict::NotReady { .. } = verdict else {
                    panic!("{label}: expected a refusal, got {verdict:?}");
                };
                assert!(trace.causes.contains(&cause), "{label}: {:?}", trace.causes);
                assert!(recorded.is_empty(), "{label}: {recorded:?}");
                assert!(
                    !s.state.join(adlc_packs::test_failure::BEFORE_FILE).exists(),
                    "{label}"
                );
            }
        }
    }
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

/// Compile a small Rust program at `.git/rewrite` that rewrites `src/lib.rs` from `from`
/// to `to`. The config can run it as a static check command on every platform.
fn rewriting_check(s: &Scenario, from: &str, to: &str) -> String {
    let source = format!(
        "fn main() {{\n    let text = std::fs::read_to_string(\"src/lib.rs\").unwrap();\n    std::fs::write(\"src/lib.rs\", text.replace({from:?}, {to:?})).unwrap();\n}}\n"
    );
    std::fs::write(s.top.join(".git/rewrite.rs"), source).unwrap();
    let command = format!(".git/rewrite{}", std::env::consts::EXE_SUFFIX);
    let out = std::process::Command::new("rustc")
        .arg(".git/rewrite.rs")
        .arg("-o")
        .arg(&command)
        .current_dir(&s.top)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    format!("./{command}")
}

#[test]
fn static_checks_retest_code_changed_by_a_static_command() {
    if !support::isolate_cargo("steps::static_checks_retest_code_changed_by_a_static_command") {
        return;
    }
    let s = Scenario::new("static-rewrite", false, "cargo test --offline");
    let command = rewriting_check(&s, "else { 500 }", "else { 7 }");
    std::fs::write(s.top.join("src/notes.rs"), "pub fn note() {}\n").unwrap();
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({
            "test": {"command": "cargo test --offline"},
            "staticChecks": {"rust/check": command}
        })
        .to_string(),
    )
    .unwrap();
    support::commit_config(&s.top);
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

#[cfg(unix)]
#[test]
fn static_checks_refusal_keeps_tests_changed_first_when_a_check_also_fails() {
    let s = Scenario::new("static-edit-and-fail", false, "./run-test");
    script_at(&s, "run-test", "exit 0");
    script_at(
        &s,
        "edit-test",
        "if [ -f tests/new.rs ]; then\n  printf '%s' edited > tests/new.rs\n  echo 'synthetic static failure'\n  exit 1\nfi\nexit 0",
    );
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({
            "test": {"command": "./run-test"},
            "staticChecks": {"rust/check": "./edit-test"}
        })
        .to_string(),
    )
    .unwrap();
    support::commit_config(&s.top);
    std::fs::write(s.top.join("tests/new.rs"), "#[test]\nfn synthetic() {}\n").unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    std::fs::write(s.top.join("src/note.rs"), "pub fn note() {}\n").unwrap();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let (verdict, trace) = adlc_packs::trace::recording(|| steps::static_checks(&s.ctx()));
    let Verdict::NotReady { message, next } = verdict else {
        panic!("expected a refusal, got {verdict:?}");
    };
    assert!(
        message.contains("Test files changed while the static checks ran")
            && message.contains("tests/new.rs"),
        "{message}"
    );
    assert!(
        message.contains("repository/") || message.contains("rust/check"),
        "{message}"
    );
    assert!(message.contains("synthetic static failure"), "{message}");
    assert_eq!(
        trace.causes.last().copied(),
        Some("tests-changed"),
        "{:?}",
        trace.causes
    );
    assert!(
        next.contains(
            "Fix every failure listed in this refusal, tests and static checks, before the next done."
        ),
        "{next}"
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
fn build_refuses_a_command_that_edits_a_test_of_test_first() {
    if !support::isolate_cargo("steps::build_refuses_a_command_that_edits_a_test_of_test_first") {
        return;
    }
    let s = Scenario::new("rechecks", false, "./check");
    s.script("exit 0");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    std::fs::write(s.top.join("tests/new.rs"), "synthetic test").unwrap();
    support::commit(&s.top);
    let mut ctx = s.ctx();
    ctx.frozen_at = Some(support::git(&s.top, &["rev-parse", "HEAD"]));
    ctx.frozen_base = Some(changes::base(&s.state).unwrap());
    s.script("printf '%s' changed > tests/new.rs");
    refusal(
        steps::build(&ctx),
        "Test files changed while the build checks ran: `tests/new.rs`.",
    );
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
    s.script("touch .git/budget-started\nexec sleep 30");
    s.spec("./check", "./check");
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let _advance = support::AdvanceAfter::new(
        &clock,
        s.top.join(".git/budget-started"),
        Duration::from_secs(1),
    );
    let started = adlc_base::clock::now();
    let message = refusal(steps::build(&s.budget(Duration::from_secs(1))), "Check 1");
    // Each command sleeps 30 s. The bound leaves room for a loaded host.
    assert!(
        adlc_base::clock::since(started) < Duration::from_secs(15),
        "the budget must cover the whole step: {:?}",
        adlc_base::clock::since(started)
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
    let s = Scenario::new("step-timeout", true, "test -f missing");
    s.script("touch .git/step-started\nexec sleep 5");
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({
            "test": {"command": "./check"},
            "staticChecks": {
                "rust/check": "true",
                "rust/security-lint": "true"
            }
        })
        .to_string(),
    )
    .unwrap();
    support::commit_config(&s.top);
    std::fs::write(s.top.join("tests/new.rs"), "#[test]\nfn synthetic() {}\n").unwrap();
    // The budget starts at the command, so setup on a loaded host cannot spend it.
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let _advance = support::AdvanceAfter::new(
        &clock,
        s.top.join(".git/step-started"),
        Duration::from_secs(3),
    );
    let message = refusal(
        steps::test_first(&s.budget(Duration::from_secs(3))),
        "ADLC stopped it at the step time limit",
    );
    // The owner reads this text: no Rust enum name.
    assert!(!message.contains("TimedOut"), "{message}");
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
    let command = rewriting_check(&s, "else { 500 }", "else {     500     }");
    std::fs::write(s.top.join("src/notes.rs"), "pub fn note() {}\n").unwrap();
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({
            "test": {"command": "cargo test --offline"},
            "staticChecks": {"rust/check": command},
            "repositoryChecks": [{
                "name": "format",
                "kind": "format",
                "command": "rustfmt --check --edition 2024 {files}",
                "paths": ["**/*.rs"]
            }]
        })
        .to_string(),
    )
    .unwrap();
    support::commit_config(&s.top);
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    refusal(
        steps::static_checks(&s.ctx()),
        "A static check changed the code",
    );
    refusal(steps::static_checks(&s.ctx()), "repository/format");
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
    println!("cargo:rerun-if-changed=.git/check-now");
    let path = if std::path::Path::new(".git/check-now").exists() {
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
    std::fs::write(s.top.join(".git/check-now"), "").unwrap();
    let mut ctx = s.ctx();
    ctx.built_tree = Some(support::git(&s.top, &["rev-parse", "HEAD^{tree}"]));
    assert_eq!(steps::static_checks(&ctx), Verdict::Pass);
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
    // The done-when check sees the lock file while it runs; ADLC removes it after.
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert!(!s.top.join("Cargo.lock").exists());
    assert!(s.state.join("built.json").exists());
}

/// Build runs the shipped TypeScript typecheck beside the test command (contract §11.1,
/// "Static checks beside build's tests"). It keeps the pass only when the work tree did not
/// change while the commands ran, and keeps it in the run's state folder.
fn static_pass_kept(label: &str, create_lock: bool) -> support::TypeScriptScenario {
    let command = if create_lock {
        "node write-lock.cjs"
    } else {
        "node --test test/passing.test.ts"
    };
    let s = support::TypeScriptScenario::new(label, false, command, json!({}));
    let tsc = s.top.join("node_modules/typescript/bin/tsc");
    std::fs::create_dir_all(tsc.parent().unwrap()).unwrap();
    std::fs::write(&tsc, "console.log('synthetic tsc ran');\n").unwrap();
    if create_lock {
        std::fs::write(
            s.top.join("write-lock.cjs"),
            "require('fs').writeFileSync('Cargo.lock', 'lock\\n');\n",
        )
        .unwrap();
    }
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    s.change_source("\nexport const count: number = 1;\n");
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert!(
        s.state
            .join("output/static-checks/typescript-typecheck.log")
            .exists()
    );
    assert!(!s.top.join("static-overlap.json").exists());
    s
}

#[test]
fn build_keeps_a_static_pass_when_the_tree_did_not_change() {
    if !support::needs_node(
        "steps::build_keeps_a_static_pass_when_the_tree_did_not_change",
        false,
    ) {
        return;
    }
    let s = static_pass_kept("static-pass-kept", false);
    assert!(s.state.join("static-overlap.json").is_file());
}

#[test]
fn build_keeps_no_static_pass_when_the_tree_changed_while_it_ran() {
    if !support::needs_node(
        "steps::build_keeps_no_static_pass_when_the_tree_changed_while_it_ran",
        false,
    ) {
        return;
    }
    // The test command creates Cargo.lock while the typecheck runs. ADLC removes it
    // after, as a check output, but the typecheck saw another tree.
    let s = static_pass_kept("static-pass-dropped", true);
    assert!(!s.top.join("Cargo.lock").exists());
    assert!(!s.state.join("static-overlap.json").exists());
}

/// Writes an executable shell script in the scenario repository.
#[cfg(unix)]
fn script_at(s: &Scenario, name: &str, body: &str) {
    evidence_repo::write_executable(&s.top.join(name), &format!("#!/bin/sh\n{body}\n"), 0o755);
}

#[cfg(unix)]
#[test]
fn a_failing_build_refusal_lists_each_static_check_result_and_failure() {
    let s = Scenario::new("build-failure-static-checks", true, "./run-test");
    script_at(&s, "run-test", "echo 'synthetic test failure'; exit 1");
    script_at(&s, "pass-one", "echo 'synthetic pass'; exit 0");
    script_at(&s, "fail-one", "echo 'synthetic failure one'; exit 1");
    script_at(&s, "fail-two", "echo 'synthetic failure two'; exit 1");
    script_at(
        &s,
        "slow-one",
        "touch .git/slow-check-started; exec sleep 60",
    );
    script_at(&s, "after-slow", "echo 'synthetic after slow'; exit 0");
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({
            "test": {"command": "./run-test"},
            "staticChecks": {"rust/check": "true"},
            "repositoryChecks": [
                {"name": "pass", "command": "./pass-one"},
                {"name": "fail-one", "command": "./fail-one"},
                {"name": "fail-two", "command": "./fail-two"},
                {"name": "slow", "command": "./slow-one"},
                {"name": "after", "command": "./after-slow"}
            ]
        })
        .to_string(),
    )
    .unwrap();
    support::commit_config(&s.top);
    s.red();
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let _advance = support::AdvanceAfter::new(
        &clock,
        s.top.join(".git/slow-check-started"),
        Duration::from_secs(4),
    );
    let message = refusal(
        steps::build(&s.budget(Duration::from_secs(4))),
        "Static checks on the same tree:",
    );
    assert!(
        message.contains("Test command (`./run-test`) failed"),
        "{message}"
    );
    for expected in [
        "repository/pass: passed",
        "repository/fail-one: failed",
        "repository/fail-two: failed",
        "synthetic failure one",
        "synthetic failure two",
        "repository/slow: not run (no time left)",
        "repository/after: not run (no time left)",
    ] {
        assert!(message.contains(expected), "missing {expected}: {message}");
    }
    let seen_pass = message.find("repository/pass: passed").unwrap();
    let seen_fail = message.find("repository/fail-one: failed").unwrap();
    assert!(message.find("Static checks on the same tree:").unwrap() < seen_pass);
    assert!(seen_pass < seen_fail);
}

#[cfg(unix)]
#[test]
fn a_moved_tree_build_failure_and_static_checks_refusal_are_combined() {
    let s = Scenario::new("moved-build-static", false, "./run-test");
    script_at(
        &s,
        "run-test",
        "if test -f .git/red; then echo 'synthetic build test failure'; exit 1; fi",
    );
    script_at(
        &s,
        "static-check",
        "if test -f .git/static-fail; then echo 'synthetic static failure'; exit 1; fi",
    );
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({
            "test": {"command": "./run-test"},
            "staticChecks": {"rust/check": "true"},
            "repositoryChecks": [{"name": "static", "command": "./static-check"}]
        })
        .to_string(),
    )
    .unwrap();
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    std::fs::write(s.top.join("src/note.rs"), "pub fn note() {}\n").unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert!(s.state.join("built.json").is_file());
    std::fs::write(s.top.join(".git/red"), "").unwrap();
    std::fs::write(s.top.join(".git/static-fail"), "").unwrap();
    let (verdict, _) = adlc_packs::trace::recording(|| steps::static_checks(&s.ctx()));
    let Verdict::NotReady { message, next } = verdict else {
        panic!("expected a refusal, got {verdict:?}");
    };
    assert!(
        message.contains("Test command (`./run-test`) failed"),
        "{message}"
    );
    assert!(
        message.contains("repository/static") && message.contains("synthetic static failure"),
        "{message}"
    );
    let build_at = message.find("Test command (`./run-test`) failed").unwrap();
    let static_at = message.find("repository/static").unwrap();
    assert!(build_at < static_at, "{message}");
    assert!(
        next.contains(
            "Fix every failure listed in this refusal, tests and static checks, before the next done."
        ),
        "{next}"
    );
}

#[cfg(unix)]
#[test]
fn static_checks_refusal_lists_every_failing_static_check() {
    let s = Scenario::new("multiple-static-failures", false, "./run-test");
    script_at(&s, "run-test", "exit 0");
    script_at(
        &s,
        "fail-one",
        "if test -f src/note.rs; then echo 'synthetic first failure'; exit 1; fi",
    );
    script_at(
        &s,
        "fail-two",
        "if test -f src/note.rs; then echo 'synthetic second failure'; exit 1; fi",
    );
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({
            "test": {"command": "./run-test"},
            "staticChecks": {"rust/check": "true"},
            "repositoryChecks": [
                {"name": "first", "command": "./fail-one"},
                {"name": "second", "command": "./fail-two"}
            ]
        })
        .to_string(),
    )
    .unwrap();
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    std::fs::write(s.top.join("src/note.rs"), "pub fn note() {}\n").unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let Verdict::NotReady { message, next } = steps::static_checks(&s.ctx()) else {
        panic!("expected a refusal");
    };
    assert!(message.contains("repository/first"), "{message}");
    assert!(message.contains("repository/second"), "{message}");
    assert!(message.contains("synthetic first failure"), "{message}");
    assert!(message.contains("synthetic second failure"), "{message}");
    assert!(
        s.state
            .join("output/static-checks/repository-first.log")
            .is_file(),
        "the first static check ran"
    );
    assert!(
        s.state
            .join("output/static-checks/repository-second.log")
            .is_file(),
        "the second static check ran"
    );
    assert!(
        next.contains(
            "Fix every failure listed in this refusal, tests and static checks, before the next done."
        ),
        "{next}"
    );
}

/// A format check at test-first that runs `body`, after the base drops `Cargo.lock`.
#[cfg(unix)]
fn output_scenario(label: &str, body: &str) -> Scenario {
    let s = Scenario::new(label, true, "test -f missing");
    support::git(&s.top, &["rm", "--quiet", "Cargo.lock"]);
    // The run base holds the config, so the run reads it.
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":"test -f missing"},"repositoryChecks":[{"name":"format","kind":"format","command":"./check"}]})
            .to_string(),
    )
    .unwrap();
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    s.script(body);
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
    // The format check removes first. The compile check, which runs next, can create its own lock file.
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

/// A check output is only a new regular file at a declared path. Each row: the check's
/// shell body, the path that the refusal names, and whether that path existed before.
#[cfg(unix)]
#[test]
fn test_first_refuses_a_check_that_writes_anything_but_a_new_declared_output() {
    for (body, path, existed) in [
        ("ln -s check Cargo.lock", "Cargo.lock", false),
        (
            "mkdir -p Cargo.lock && touch Cargo.lock/x",
            "Cargo.lock",
            false,
        ),
        ("printf 'lock\\n' > generated.lock", "generated.lock", false),
        (
            "mkdir -p nested && printf 'lock\\n' > nested/Cargo.lock",
            "nested/Cargo.lock",
            false,
        ),
        ("printf 'changed\\n' > Cargo.lock", "Cargo.lock", true),
    ] {
        let s = output_scenario("declared-output-kind", body);
        if existed {
            std::fs::write(s.top.join(path), "untracked before the check\n").unwrap();
        }
        let message = refusal(
            steps::test_first(&s.ctx()),
            "A format check changed the code",
        );
        assert!(message.contains(path), "{body}: {message}");
        assert!(
            std::fs::symlink_metadata(s.top.join(path)).is_ok(),
            "{body}"
        );
        assert!(!s.state.join(steps::CHECK_OUTPUTS_FILE).exists(), "{body}");
    }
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
}

#[test]
fn test_first_refuses_an_inline_module_file_that_cannot_be_parsed() {
    let (s, text) = inline_module_scenario("inline-module-syntax");
    std::fs::write(s.top.join("src/lib.rs"), format!("{text}fn broken( {{\n")).unwrap();
    refusal(
        steps::test_first(&s.ctx()),
        "ADLC cannot parse `src/lib.rs` (the file has a syntax error), so it cannot find the #[cfg(test)] module. It treats the whole file as code",
    );
}

/// The template name and the build of the scenario past `test-first` that
/// [`flaky_scenario`] copies for `command`.
#[cfg(unix)]
fn flaky_base<'a>(label: &'a str, command: &'a str) -> (String, impl FnOnce() -> Scenario + 'a) {
    let name = format!("steps-flaky-{}", command.replace(['.', '/', ' '], "_"));
    (name, move || {
        let s = Scenario::new(label, true, command);
        let cargo = s.top.join("cargo");
        evidence_repo::write_executable(&cargo, "#!/bin/sh\nexit 1\n", 0o755);
        s.red();
        std::fs::write(s.top.join("src/flaky.rs"), "// Synthetic change.\n").unwrap();
        s
    })
}

/// A fake `cargo` for the rerun scenarios. Its first run in build prints Cargo's
/// failed-target list for `target`. `rerun` is what a run with `--test <target>` does.
/// Each call copies the scenario past `test-first` that the test binary prepared once for
/// `command`.
#[cfg(unix)]
fn flaky_scenario(label: &str, command: &str, target: &str, rerun: &str) -> Scenario {
    let (name, build) = flaky_base(label, command);
    let s = Scenario::prepared(&name, label, build);
    let cargo = s.top.join("cargo");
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
    // The build writes its logs, records and a rerun into the copy, never into its template.
    let (name, build) = flaky_base("flaky-pass", "./cargo test --no-fail-fast");
    let template = Scenario::template(&name, build).path;
    let before = crate::template::digest(&template);
    let (verdict, trace) = adlc_packs::trace::recording(|| steps::build(&s.ctx()));
    assert_eq!(verdict, Verdict::Pass);
    assert_eq!(crate::template::digest(&template), before);
    let rerun = trace
        .commands
        .iter()
        .find(|command| command["id"] == "test-rerun")
        .expect("the flaky rerun is recorded");
    assert_eq!(rerun["rerun"], true, "{rerun}");
    assert!(
        trace
            .commands
            .iter()
            .filter(|command| command["id"] == "test")
            .all(|command| command.get("rerun").is_none()),
        "{:?}",
        trace.commands
    );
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

/// A scenario past `test-first` whose test command is `command`, a fake JavaScript test
/// program in the repository. Each call copies the scenario that the test binary prepared once
/// for `command`.
#[cfg(unix)]
fn js_flaky_scenario(label: &str, command: &str) -> Scenario {
    let program = command.split(' ').next().unwrap().trim_start_matches("./");
    let name = format!("steps-js-flaky-{program}");
    Scenario::prepared(&name, label, || {
        let s = Scenario::new(label, true, command);
        evidence_repo::write_executable(&s.top.join(program), "#!/bin/sh\nexit 1\n", 0o755);
        std::fs::write(
            s.top.join("src/other.test.ts"),
            "// Synthetic test changed.\n",
        )
        .unwrap();
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        s.red();
        std::fs::write(s.top.join("src/flaky.rs"), "// Synthetic change.\n").unwrap();
        s
    })
}

/// A failed Vitest or turbo test command outside the change reruns once (contract §6,
/// "`build`: a failed test command"). Each row: the name, the command, the failure lines of the
/// first run, whether the second run passes, whether the run changes the failed test file,
/// and the rerun command of a flaky pass, or `None` for a real failure.
#[cfg(unix)]
#[test]
fn a_javascript_test_failure_outside_the_change_reruns_once() {
    let workers = adlc_packs::test_targets::fewer_test_threads();
    let vitest_fail = "' FAIL  src/other.test.ts > math > adds' ' Tests  1 failed | 3 passed (4)'";
    let turbo_fail = "'web:test:  FAIL  [unit]  src/other.test.ts > math > adds' 'web:test:  Tests  1 failed | 3 passed (4)'";
    let vitest_rerun = format!("./vitest run --maxWorkers={workers} src/other.test.ts");
    type Row<'a> = (&'a str, &'a str, &'a str, bool, bool, Option<&'a str>);
    let rows: [Row; 6] = [
        (
            "vitest-flaky",
            "./vitest run",
            vitest_fail,
            true,
            false,
            Some(&vitest_rerun),
        ),
        (
            "turbo-flaky",
            "./turbo run test",
            turbo_fail,
            true,
            false,
            Some("./turbo run test"),
        ),
        ("run-test", "./vitest run", vitest_fail, true, true, None),
        (
            "unnamed",
            "./vitest run",
            "'Error: the suite did not start'",
            true,
            false,
            None,
        ),
        (
            "count-differs",
            "./vitest run",
            "' FAIL  src/other.test.ts > math > adds' ' Tests  2 failed | 2 passed (4)'",
            true,
            false,
            None,
        ),
        (
            "fails-again",
            "./turbo run test",
            turbo_fail,
            false,
            false,
            None,
        ),
    ];
    for (name, command, lines, second_passes, own, rerun) in rows {
        let s = js_flaky_scenario(&format!("js-{name}"), command);
        let program = command.split(' ').next().unwrap().trim_start_matches("./");
        let second = if second_passes { "pass" } else { "fail" };
        evidence_repo::write_executable(
            &s.top.join(program),
            &format!(
                "#!/bin/sh\nn=$(cat .git/js-runs 2>/dev/null || echo 0)\nn=$((n+1))\necho $n > .git/js-runs\nif [ $n -ge 2 ] && [ {second} = pass ]; then echo ' Tests  4 passed (4)'; exit 0; fi\nprintf '%s\\n' {lines}\nexit 1\n"
            ),
            0o755,
        );
        if own {
            std::fs::write(s.top.join("src/other.test.ts"), "// Synthetic test.\n").unwrap();
        }
        let verdict = steps::build(&s.ctx());
        let runs = std::fs::read_to_string(s.top.join(".git/js-runs")).unwrap_or_default();
        match rerun {
            Some(rerun) => {
                assert_eq!(verdict, Verdict::Pass, "{name}");
                let record: adlc_evidence::FlakyEvidence = serde_json::from_slice(
                    &std::fs::read(s.state.join(steps::FLAKY_FILE)).unwrap(),
                )
                .unwrap();
                let [flaky] = record.reruns.as_slice() else {
                    panic!("{name}: one flaky command: {record:?}");
                };
                assert_eq!(flaky.command, command, "{name}");
                assert_eq!(flaky.rerun, rerun, "{name}");
                assert_eq!(flaky.failed, ["src/other.test.ts > math > adds"], "{name}");
                assert!(
                    steps::statement_flaky(&s.state, "build", &record.tree)
                        .unwrap()
                        .is_some(),
                    "{name}"
                );
            }
            None => {
                assert!(
                    matches!(verdict, Verdict::NotReady { .. }),
                    "{name}: {verdict:?}"
                );
                assert!(!s.state.join(steps::FLAKY_FILE).exists(), "{name}");
                // Only a named failure outside the change reruns.
                let expected = if name == "fails-again" { "2" } else { "1" };
                assert_eq!(runs.trim(), expected, "{name}");
            }
        }
    }
    // A failed test file that imports a file of the change gets no rerun.
    let s = Scenario::prepared("steps-js-flaky-import-v2", "js-imports-changed", || {
        let s = Scenario::new("js-imports-changed", true, "./vitest run");
        evidence_repo::write_executable(
            &s.top.join("vitest"),
            &format!(
                "#!/bin/sh\nn=$(cat .git/js-runs 2>/dev/null || echo 0)\nn=$((n+1))\necho $n > .git/js-runs\nif [ $n -ge 2 ]; then echo ' Tests  4 passed (4)'; exit 0; fi\nprintf '%s\\n' {vitest_fail}\nexit 1\n"
            ),
            0o755,
        );
        std::fs::write(
            s.top.join("src/other.test.ts"),
            "import \"./lib\";\n// Synthetic test.\n",
        )
        .unwrap();
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        s.red();
        let lib = std::fs::read_to_string(s.top.join("src/lib.rs")).unwrap_or_default();
        std::fs::write(
            s.top.join("src/lib.rs"),
            format!("{lib}\n// Synthetic change.\n"),
        )
        .unwrap();
        let _ = std::fs::remove_file(s.top.join(".git/js-runs"));
        s
    });
    let verdict = steps::build(&s.ctx());
    assert!(
        matches!(verdict, Verdict::NotReady { .. }),
        "imports-changed: {verdict:?}"
    );
    assert_eq!(
        std::fs::read_to_string(s.top.join(".git/js-runs"))
            .unwrap_or_default()
            .trim(),
        "1"
    );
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
            "The failed test targets `passing` are tests that this run did not write or change."
        ),
        "{}",
        error.0
    );
    for part in [
        "can still fail because of the change",
        "do not change or skip that test",
        "`--test-report <report>`",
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
    let s = flaky_scenario(
        "trimmed-fail-fast",
        "./cargo test -p shipping",
        "new",
        "exit 1",
    );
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
        next.contains(
            "rerun only the failed test targets `new` with `./cargo test -p shipping --test new`."
        ),
        "{next}"
    );
    // Cargo prints its line on the standard error. A line of the standard output that comes
    // later ends the mixed output, but the record and the rerun command still name the target.
    let s2 = flaky_scenario(
        "trimmed-fail-fast-stderr",
        "./cargo test -p shipping",
        "new",
        "exit 1",
    );
    evidence_repo::write_executable(
        &s2.top.join("cargo"),
        "#!/bin/sh\nprintf '%s\\n' 'running 1 test' 'test synthetic::broken ... FAILED' '' 'failures:' '    synthetic::broken' ''\necho 'error: test failed, to rerun pass `-p shipping --test new`' >&2\nsleep 0.3\necho 'test result: FAILED. 0 passed; 1 failed'\nexit 101\n",
        0o755,
    );
    let Verdict::NotReady { message, next } = steps::build(&s2.ctx()) else {
        panic!("expected a refusal");
    };
    assert!(
        message.contains("test result: FAILED. 0 passed; 1 failed\n"),
        "{message}"
    );
    assert!(
        next.contains(
            "rerun only the failed test targets `new` with `./cargo test -p shipping --test new`."
        ),
        "{next}"
    );
    let tree = support::git(&s2.top, &["rev-parse", "HEAD^{tree}"]);
    let record = adlc_packs::test_failure::last(&s2.state, &tree).unwrap();
    assert_eq!(
        [record.frozen, record.changed, record.untouched].concat(),
        ["new"]
    );
    // Output without passing lines stays as it was, with no note.
    let s3 = flaky_scenario(
        "trimmed-fail-fast-lib",
        "./cargo test -p shipping",
        "new",
        "exit 1",
    );
    noisy_cargo(
        &s3,
        0,
        "'error: test failed, to rerun pass `-p shipping --lib`'",
    );
    let Verdict::NotReady { message, next } = steps::build(&s3.ctx()) else {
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
fn a_failed_test_of_test_first_is_recorded_as_such_and_a_pass_clears_the_record() {
    let s = flaky_scenario(
        "frozen-failure",
        "./cargo test --no-fail-fast",
        "new",
        "exit 0",
    );
    let message = refusal(steps::build(&s.ctx()), "failed with exit code 101");
    assert!(!message.contains("did not write or change"), "{message}");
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
        "#!/bin/sh\ncase \"$*\" in\n  *'--test passing'*) exit 0 ;;\nesac\nprintf '%s\\n' 'error: 1 target failed:' '    `--test passing`'\ntouch .git/flaky-timeout-started\nexec sleep 30\n",
        0o755,
    );
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let _advance = support::AdvanceAfter::new(
        &clock,
        s.top.join(".git/flaky-timeout-started"),
        Duration::from_secs(3),
    );
    let message = refusal(
        steps::build(&s.budget(Duration::from_secs(3))),
        "failed with a timeout",
    );
    assert!(!message.contains("rerun"), "{message}");
    assert!(!s.state.join("output/build/test-rerun.log").exists());
    assert!(!s.state.join(steps::FLAKY_FILE).exists());
}

/// A test command that ADLC stops at its time limit goes to the owner when no test
/// failed before the stop (contract §6, "`build`: a test command stopped at its time
/// limit"). Each row: name, what the fake Cargo prints before it hangs, whether the change
/// also holds a file outside every scope, and whether the stop is the change's fault.
#[cfg(unix)]
#[test]
fn a_test_command_stopped_at_its_time_limit_goes_to_the_owner() {
    let started = "printf '%s\\n' '     Running tests/it/main.rs (target/debug/deps/it-0)'";
    for (name, before, outside, real) in [
        ("no failed test", started.to_string(), false, false),
        (
            "a test failed before the stop",
            format!("{started} 'test it::slow ... FAILED'"),
            false,
            true,
        ),
        (
            "a file outside every scope",
            started.to_string(),
            true,
            false,
        ),
    ] {
        let s = Scenario::new(
            &format!("timed-out-{}", name.replace(' ', "-")),
            true,
            "./cargo test",
        );
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({"test":{
                "command":"./cargo test --workspace",
                "selection":"configured",
                "scopes":[{"paths":["src/**","tests/**"],"command":"./cargo test -p scoped"}]
            }})
            .to_string(),
        )
        .unwrap();
        // The fake Cargo reads its behaviour from the Git folder, so changing it changes
        // no file of the run.
        evidence_repo::write_executable(
            &s.top.join("cargo"),
            "#!/bin/sh\nexec sh .git/fake-cargo.sh \"$@\"\n",
            0o755,
        );
        let behave = |body: &str| {
            std::fs::write(s.top.join(".git/fake-cargo.sh"), format!("{body}\n")).unwrap();
        };
        behave("exit 1");
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        s.red();
        std::fs::write(s.top.join("src/slow.rs"), "// Synthetic change.\n").unwrap();
        if outside {
            let path = s.top.join("Cargo.toml");
            let mut text = std::fs::read_to_string(&path).unwrap();
            text.push_str("\n# Outside every test scope.\n");
            std::fs::write(path, text).unwrap();
        }
        behave(&format!(
            "{before}\ntouch .git/time-limit-started\nexec sleep 30"
        ));
        let clock = adlc_base::clock::Manual::new();
        let _clock = clock.install();
        let _advance = support::AdvanceAfter::new(
            &clock,
            s.top.join(".git/time-limit-started"),
            Duration::from_secs(3),
        );
        let (verdict, trace) =
            adlc_packs::trace::recording(|| steps::build(&s.budget(Duration::from_secs(3))));
        let Verdict::NotReady { message, next } = verdict else {
            panic!("{name}: expected a refusal, got {verdict:?}");
        };
        let cause = if real {
            "test-failed"
        } else {
            steps::TIMED_OUT_CAUSE
        };
        assert!(trace.causes.contains(&cause), "{name}: {:?}", trace.causes);
        assert_eq!(
            next.contains("fix every failed check"),
            real,
            "{name}: {next}"
        );
        assert_eq!(
            message.contains("The whole test command `./cargo test --no-fail-fast --workspace` ran because no test.scopes entry covers the changed file `Cargo.toml`."),
            outside,
            "{name}: {message}"
        );
        if name == "no failed test" {
            for fact in [
                "Test command (scope `src/**, tests/**`) (`./cargo test -p scoped`) ran for ",
                " s, and ADLC stopped it at the step time limit.",
                "The last test target that started was `tests/it/main.rs (target/debug/deps/it-0)`. 0 of 1 started test targets finished, and no failed test was seen before the stop.",
                "Check 1 (`test -f Cargo.toml`) passed.",
                "No test failed. The likely cause is load on the machine, or a test suite that needs more time than the step time limit.",
            ] {
                assert!(message.contains(fact), "{name}: {fact}\n{message}");
            }
            assert!(next.starts_with("Do not change code for this"), "{next}");
        }
    }
}

/// A scenario whose first build fails in the frozen test `new_mod::tests::missing` and the
/// changed test `flaky::tests::mine`, and whose done-when checks append to `.git/checks`.
/// Each build's fake `cargo` appends its arguments to `.git/calls`.
#[cfg(unix)]
fn failed_first_scenario(label: &str) -> Scenario {
    let s = Scenario::new(label, true, "./cargo test --no-fail-fast");
    s.spec("./check-one", "./check-two");
    for name in ["check-one", "check-two"] {
        evidence_repo::write_executable(
            &s.top.join(name),
            "#!/bin/sh\necho ran >> .git/checks\n",
            0o755,
        );
    }
    evidence_repo::write_executable(&s.top.join("cargo"), "#!/bin/sh\nexit 1\n", 0o755);
    s.red();
    std::fs::write(
        s.top.join("src/flaky.rs"),
        "// Synthetic change.\n#[test]\nfn mine() {}\n",
    )
    .unwrap();
    s
}

/// The shell lines that print the failed-test lines, the libtest report and Cargo's
/// `--no-fail-fast` closing list for `names`, then exit 101.
#[cfg(unix)]
fn failed_first_body(names: &[&str]) -> String {
    let failed: String = names
        .iter()
        .map(|name| format!("echo 'test {name} ... FAILED'\n"))
        .collect();
    format!(
        "{failed}printf '%s\\n' {} '' 'error: 1 target failed:' '    `-p shipping --lib`'\nexit 101",
        unit_failure_lines(names)
    )
}

/// After a `test-failed` refusal at `build`, the next `done` runs only the named failed
/// tests first (contract §6, "`build` and `static-checks`: the named failed tests first on a retry"). A failure
/// refuses at once with the same cause and record; a pass runs the full build. Each row:
/// name and whether the second build passes.
#[cfg(unix)]
#[test]
fn a_build_retry_runs_only_the_named_failed_tests_first() {
    let names = ["new_mod::tests::missing", "flaky::tests::mine"];
    let exact = "test --no-fail-fast -- --exact new_mod::tests::missing flaky::tests::mine";
    let pass = "echo 'test missing ... ok'\necho 'test result: ok. 1 passed'\nexit 0";
    let rows: [(&str, bool); 2] = [("still fails", false), ("named tests pass", true)];
    for (name, passes) in rows {
        let s = failed_first_scenario(&format!("failed-first-{}", name.replace(' ', "-")));
        let calls = s.top.join(".git/calls");
        let checks = s.top.join(".git/checks");
        let first = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> .git/calls\n{}",
            failed_first_body(&names)
        );
        evidence_repo::write_executable(&s.top.join("cargo"), &first, 0o755);
        let Verdict::NotReady { message, .. } = steps::build(&s.ctx()) else {
            panic!("{name}: first build must refuse");
        };
        assert!(
            message.contains("failed with exit code 101"),
            "{name}: {message}"
        );
        let record = adlc_packs::failed_tests::last(&s.state).expect("failed-test record");
        assert_eq!(record["step"], "build", "{name}");
        assert_eq!(record["commands"][0]["tests"], json!(names), "{name}");
        let _ = std::fs::remove_file(&calls);
        let _ = std::fs::remove_file(&checks);
        let second = if passes {
            format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> .git/calls\n{pass}\n")
        } else {
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> .git/calls\n{}",
                failed_first_body(&names)
            )
        };
        evidence_repo::write_executable(&s.top.join("cargo"), &second, 0o755);
        let (verdict, trace) = adlc_packs::trace::recording(|| steps::build(&s.ctx()));
        let named = trace
            .commands
            .iter()
            .filter(|command| {
                command["id"]
                    .as_str()
                    .is_some_and(|id| id.starts_with("test-failed-first-"))
            })
            .collect::<Vec<_>>();
        assert!(!named.is_empty(), "{name}: {:?}", trace.commands);
        assert!(
            named.iter().all(|command| command["rerun"] == true),
            "{name}: {:?}",
            trace.commands
        );
        assert!(
            trace
                .commands
                .iter()
                .filter(|command| command["id"] == "test")
                .all(|command| command.get("rerun").is_none()),
            "{name}: {:?}",
            trace.commands
        );
        let calls_now: Vec<String> = std::fs::read_to_string(&calls)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect();
        if passes {
            assert_eq!(verdict, Verdict::Pass, "{name}");
            assert_eq!(calls_now, [exact, "test --no-fail-fast"], "{name}");
            assert_eq!(
                std::fs::read_to_string(&checks)
                    .unwrap_or_default()
                    .lines()
                    .count(),
                2,
                "{name}: the full build runs its done-when checks"
            );
            assert!(
                adlc_packs::failed_tests::last(&s.state).is_none(),
                "{name}: a passing build removes the failed-test record"
            );
        } else {
            let Verdict::NotReady { message, .. } = verdict else {
                panic!("{name}: expected a refusal, got {verdict:?}");
            };
            assert!(
                trace.causes.contains(&"test-failed"),
                "{name}: {:?}",
                trace.causes
            );
            assert!(
                message.contains("ran only the named failed tests") && message.contains(exact),
                "{name}: {message}"
            );
            assert_eq!(calls_now, [exact], "{name}: no other command runs");
            assert!(!checks.exists(), "{name}: no done-when check runs");
            let record = adlc_packs::failed_tests::last(&s.state).expect("failed-test record");
            assert_eq!(record["step"], "build", "{name}");
            assert_eq!(
                record["commands"][0]["command"], "./cargo test --no-fail-fast",
                "{name}"
            );
            assert_eq!(record["commands"][0]["tests"], json!(names), "{name}");
            let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
            let failure = adlc_packs::test_failure::last(&s.state, &tree)
                .expect("the build failure record for this tree");
            assert_eq!(failure.tests.frozen, ["new_mod::tests::missing"], "{name}");
            assert_eq!(failure.tests.changed, ["flaky::tests::mine"], "{name}");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_fail_fast_cargo_run_gets_no_rerun() {
    // Without --no-fail-fast, Cargo stops at the first failed target, so later
    // targets never ran and a rerun of the failed one proves nothing about them.
    let s = flaky_scenario(
        "flaky-fail-fast",
        "./cargo test -p shipping",
        "passing",
        "exit 0",
    );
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
fn a_test_first_target_named_anywhere_in_the_output_gets_no_rerun() {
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
    // Each file is no target of its own. Any failed target can use it, so the failure in
    // the target `passing` can be the run's own. The record says that the command failed
    // and which file kept ADLC from sorting it; it names no untouched test.
    for helper in ["tests/common/mod.rs", "tests/it/settings.rs"] {
        let s = passing_scenario("flaky-helper-module");
        let path = s.top.join(helper);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "// Synthetic helper.\n").unwrap();
        let (message, next) = match steps::build(&s.ctx()) {
            Verdict::NotReady { message, next } => (message, next),
            other => panic!("{helper}: {other:?}"),
        };
        assert!(
            message.contains("failed with exit code 101"),
            "{helper}: {message}"
        );
        assert!(!message.contains("rerun of"), "{helper}: {message}");
        assert!(
            message.contains(&adlc_packs::steps::unclassified_text(&[helper.to_string()])),
            "{helper}: {message}"
        );
        assert!(
            !message.contains("did not write or change"),
            "{helper}: {message}"
        );
        assert!(
            next.contains(adlc_packs::steps::UNCLASSIFIED_NEXT),
            "{helper}: {next}"
        );
        assert!(
            !next.contains("`--test-report <report>`"),
            "{helper}: {next}"
        );
        assert!(!s.state.join("output/build/test-rerun.log").exists());
        assert!(!s.state.join(steps::FLAKY_FILE).exists());
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let record = adlc_packs::test_failure::last(&s.state, &tree).unwrap();
        assert_eq!(record.unclassified, [helper], "{helper}");
        assert!(record.untouched.is_empty() && record.tests.untouched.is_empty());
        assert!(!record.only_untouched(), "{helper}");
    }
    standalone_module_failure_cases();
}

/// Classification needs a package, target and full test name; it never makes a failure pass.
#[cfg(unix)]
fn standalone_module_failure_cases() {
    struct Row<'a> {
        label: &'a str,
        target: &'a str,
        names: &'a [&'a str],
        failed_count: usize,
        frozen: bool,
        shared: bool,
        expected: &'a str,
    }
    let rows = [
        Row {
            label: "changed module",
            target: "-p shipping --test it",
            names: &["foo::nested::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "changed",
        },
        Row {
            label: "frozen module",
            target: "-p shipping --test it",
            names: &["foo::broken"],
            failed_count: 1,
            frozen: true,
            shared: false,
            expected: "frozen",
        },
        Row {
            label: "sibling module",
            target: "-p shipping --test it",
            names: &["sibling::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "untouched",
        },
        Row {
            label: "whole prefix",
            target: "-p shipping --test it",
            names: &["foobar::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "untouched",
        },
        Row {
            label: "other target",
            target: "-p shipping --test other",
            names: &["foo::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "untouched",
        },
        Row {
            label: "other package",
            target: "-p elsewhere --test it",
            names: &["foo::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "untouched",
        },
        Row {
            label: "package omitted",
            target: "--test it",
            names: &["foo::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "changed",
        },
        Row {
            label: "mixed failures",
            target: "-p shipping --test it",
            names: &["foo::broken", "sibling::broken"],
            failed_count: 2,
            frozen: false,
            shared: false,
            expected: "mixed",
        },
        Row {
            label: "two changed modules",
            target: "-p shipping --test it",
            names: &["foo::broken", "sibling::broken"],
            failed_count: 2,
            frozen: false,
            shared: false,
            expected: "changed",
        },
        Row {
            label: "targeted sibling",
            target: "-p shipping --test it",
            names: &["sibling::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "untouched",
        },
        Row {
            label: "same name in two packages",
            target: "-p shipping --test it",
            names: &["foo::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "unknown",
        },
        Row {
            label: "explicit target",
            target: "-p shipping --test it",
            names: &["sibling::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "untouched",
        },
        Row {
            label: "nested declaration",
            target: "-p shipping --test it",
            names: &["sibling::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "unknown",
        },
        Row {
            label: "module referenced from example",
            target: "-p shipping --test it",
            names: &["sibling::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "unknown",
        },
        // A module that other modules use gives its kind only to its own tests. Tests of a
        // module that names it keep the kind of the target and can go to the base check.
        Row {
            label: "used module",
            target: "-p shipping --test it",
            names: &["foo::broken"],
            failed_count: 1,
            frozen: false,
            shared: true,
            expected: "changed",
        },
        Row {
            label: "used module, a user module fails",
            target: "-p shipping --test it",
            names: &["sibling::broken"],
            failed_count: 1,
            frozen: false,
            shared: true,
            expected: "untouched",
        },
        Row {
            label: "used module, another module fails",
            target: "-p shipping --test it",
            names: &["other::broken"],
            failed_count: 1,
            frozen: false,
            shared: true,
            expected: "untouched",
        },
        Row {
            label: "used module, a module that uses a user fails",
            target: "-p shipping --test it",
            names: &["other::broken"],
            failed_count: 1,
            frozen: false,
            shared: true,
            expected: "untouched",
        },
        Row {
            label: "frozen used module",
            target: "-p shipping --test it",
            names: &["foo::broken"],
            failed_count: 1,
            frozen: true,
            shared: true,
            expected: "frozen",
        },
        Row {
            label: "frozen used module, a user module fails",
            target: "-p shipping --test it",
            names: &["sibling::broken"],
            failed_count: 1,
            frozen: true,
            shared: true,
            expected: "untouched",
        },
        Row {
            label: "used module, included by path",
            target: "-p shipping --test it",
            names: &["sibling::broken"],
            failed_count: 1,
            frozen: false,
            shared: true,
            expected: "unknown",
        },
        Row {
            label: "used module, incomplete failure names",
            target: "-p shipping --test it",
            names: &["sibling::broken"],
            failed_count: 2,
            frozen: false,
            shared: true,
            expected: "unknown",
        },
        Row {
            label: "used module with macro_rules",
            target: "-p shipping --test it",
            names: &["foo::broken"],
            failed_count: 1,
            frozen: false,
            shared: true,
            expected: "unknown",
        },
        Row {
            label: "standalone module with macro_rules",
            target: "-p shipping --test it",
            names: &["foo::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "changed",
        },
        Row {
            label: "same-named source module",
            target: "-p shipping --test it",
            names: &["sibling::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "untouched",
        },
        Row {
            label: "fixture text in strings and comments",
            target: "-p shipping --test it",
            names: &["sibling::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "untouched",
        },
        Row {
            label: "include of the build output",
            target: "-p shipping --test it",
            names: &["sibling::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "untouched",
        },
        Row {
            label: "literal include",
            target: "-p shipping --test it",
            names: &["sibling::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "unknown",
        },
        Row {
            label: "unknown include",
            target: "-p shipping --test it",
            names: &["sibling::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "unknown",
        },
        Row {
            label: "manifest path",
            target: "-p shipping --test it",
            names: &["sibling::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "unknown",
        },
        Row {
            label: "missing failure names",
            target: "-p shipping --test it",
            names: &[],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "unknown",
        },
        Row {
            label: "incomplete failure names",
            target: "-p shipping --test it",
            names: &["sibling::broken"],
            failed_count: 2,
            frozen: false,
            shared: false,
            expected: "unknown",
        },
        // A file that the pack cannot sort by test name belongs only to the integration
        // test targets of its own crate.
        Row {
            label: "another crate library test",
            target: "-p other --lib",
            names: &["stub::other_case"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "untouched",
        },
        Row {
            label: "same crate integration test",
            target: "-p alpha --test it",
            names: &["m::broken"],
            failed_count: 1,
            frozen: false,
            shared: false,
            expected: "unknown",
        },
    ];
    for row in rows {
        let command = match row.label {
            "same name in two packages" => "./cargo test --no-fail-fast",
            "targeted sibling" => "./cargo test --test it -- sibling::",
            _ => "./cargo test",
        };
        let s = Scenario::new(
            &format!("classify-{}", row.label.replace(' ', "-")),
            true,
            command,
        );
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({"test": {"command": command, "selection": "configured"}, "staticChecks": {"rust/check": "true"}})
                .to_string(),
        )
        .unwrap();
        std::fs::create_dir_all(s.top.join("tests/it")).unwrap();
        let main = if row.label == "nested declaration" {
            "mod inner {\nmod foo;\n}\nmod sibling;\n"
        } else if row.shared {
            "mod foo;\nmod other;\nmod sibling;\n"
        } else {
            "mod foo;\nmod sibling;\n"
        };
        if row.shared {
            std::fs::write(
                s.top.join("tests/it/other.rs"),
                if row.label.contains("uses a user") {
                    "use crate::sibling;\n#[test]\nfn broken() {}\n"
                } else {
                    "#[test]\nfn broken() {}\n"
                },
            )
            .unwrap();
        }
        std::fs::write(s.top.join("tests/it/main.rs"), main).unwrap();
        if row.label == "explicit target" {
            let path = s.top.join("Cargo.toml");
            let manifest = std::fs::read_to_string(&path).unwrap();
            let manifest = manifest.replace("version =", "autotests = false\nversion =");
            std::fs::write(
                path,
                format!("{manifest}\n[[test]]\nname = \"it\"\npath = \"tests/it/main.rs\"\n"),
            )
            .unwrap();
        }
        // Other files that name the module `foo`: only a path that reaches
        // `tests/it/foo.rs` keeps ADLC from sorting its tests.
        let others: &[(&str, &str)] = match row.label {
            "same-named source module" => &[
                ("src/lib.rs", "pub mod foo;\n"),
                ("src/foo.rs", "pub fn foo() {}\n"),
            ],
            "fixture text in strings and comments" => &[(
                "src/fixtures.rs",
                "// include!(env!(\"X\"));\npub const A: &str = \"include!(\\\"tests.rs\\\");\";\npub const B: &str = r#\"#[path = \"../tests/it/foo.rs\"]\nmod foo;\"#;\n",
            )],
            "include of the build output" => &[(
                "src/generated.rs",
                "include!(concat!(env!(\"OUT_DIR\"), \"/foo.rs\"));\n",
            )],
            "literal include" | "used module, included by path" => {
                &[("src/foo.rs", "include!(\"../tests/it/foo.rs\");\n")]
            }
            "unknown include" => &[(
                "src/foo.rs",
                "include!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/tests/it/foo.rs\"));\n",
            )],
            "manifest path" => &[(
                "other/Cargo.toml",
                "[package]\nname = \"other\"\nversion = \"0.1.0\"\n\n[[bin]]\nname = \"other\"\npath = \"../tests/it/foo.rs\"\n",
            )],
            _ => &[],
        };
        for (path, text) in others {
            let path = s.top.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        if row.label == "module referenced from example" {
            std::fs::write(
                s.top.join("examples/unviable.rs"),
                "#[path = \"../tests/it/foo.rs\"]\nmod alias;\n",
            )
            .unwrap();
        }
        let two_crates = matches!(
            row.label,
            "another crate library test" | "same crate integration test"
        );
        if two_crates {
            for (dir, package) in [("crates/alpha", "alpha"), ("crates/other", "other")] {
                let root = s.top.join(dir);
                std::fs::create_dir_all(root.join("src")).unwrap();
                std::fs::write(
                    root.join("Cargo.toml"),
                    format!(
                        "[package]\nname = \"{package}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"
                    ),
                )
                .unwrap();
                std::fs::write(root.join("src/lib.rs"), "pub fn value() -> u32 { 1 }\n").unwrap();
            }
            let tests = s.top.join("crates/alpha/tests/it");
            std::fs::create_dir_all(&tests).unwrap();
            std::fs::write(tests.join("main.rs"), "mod m;\nmod other;\n").unwrap();
            std::fs::write(tests.join("other.rs"), "use crate::m;\n").unwrap();
            std::fs::write(tests.join("m.rs"), "#[test]\nfn m_test() {}\n").unwrap();
        }
        std::fs::write(
            s.top.join("tests/it/foo.rs"),
            if row.label.contains("macro_rules") {
                "macro_rules! mk { () => {} }\n#[test]\nfn broken() {}\n"
            } else {
                "#[test]\nfn broken() {}\n"
            },
        )
        .unwrap();
        std::fs::write(
            s.top.join("tests/it/sibling.rs"),
            if row.shared {
                "use crate::{foo};\n"
            } else {
                "#[test]\nfn broken() {}\n"
            },
        )
        .unwrap();
        evidence_repo::write_executable(&s.top.join("cargo"), "#!/bin/sh\nexit 1\n", 0o755);
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        if row.frozen {
            std::fs::write(
                s.top.join("tests/it/foo.rs"),
                "#[test]\nfn broken() {\n    panic!(\"failure\");\n}\n",
            )
            .unwrap();
            assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass, "{}", row.label);
        } else {
            s.red();
        }
        support::commit(&s.top);
        let frozen_at = support::git(&s.top, &["rev-parse", "HEAD"]);
        if two_crates {
            std::fs::write(
                s.top.join("crates/alpha/tests/it/m.rs"),
                "macro_rules! mk { () => {} }\nuse crate::other;\n#[test]\nfn m_test() {}\n",
            )
            .unwrap();
        } else if !row.frozen {
            std::fs::write(
                s.top.join("tests/it/foo.rs"),
                if row.label.contains("macro_rules") {
                    "macro_rules! mk { () => {} }\n#[test]\nfn broken() {\n    panic!(\"failure\");\n}\n"
                } else {
                    "#[test]\nfn broken() {\n    panic!(\"failure\");\n}\n"
                },
            )
            .unwrap();
        }
        if row.label == "two changed modules" {
            std::fs::write(
                s.top.join("tests/it/sibling.rs"),
                "#[test]\nfn broken() { panic!(\"failure\"); }\n",
            )
            .unwrap();
        }
        let names = row
            .names
            .iter()
            .map(|name| format!("    {name}\n"))
            .collect::<String>();
        let mut output = format!(
            "failures:\n{names}\ntest result: FAILED. 0 passed; {} failed\n\nerror: test failed, to rerun pass `{}`\n",
            row.failed_count, row.target
        );
        if row.label == "same name in two packages" {
            output.push_str("failures:\n    foo::broken\n\ntest result: FAILED. 0 passed; 1 failed\n\nerror: test failed, to rerun pass `-p elsewhere --test it`\nerror: 2 targets failed:\n    `-p shipping --test it`\n    `-p elsewhere --test it`\n");
        }
        let closing = if row.label == "same name in two packages" {
            String::new()
        } else {
            format!(
                "case \"$*\" in *--no-fail-fast*) printf '%s\\n' 'error: 1 target failed:' '    `{}`' ;; esac\n",
                row.target
            )
        };
        evidence_repo::write_executable(
            &s.top.join("cargo"),
            &format!("#!/bin/sh\ncat <<'OUTPUT'\n{output}OUTPUT\n{closing}exit 101\n"),
            0o755,
        );
        let mut ctx = s.ctx();
        ctx.frozen_at = Some(frozen_at);
        let Verdict::NotReady { message, next } = steps::build(&ctx) else {
            panic!("{}: the failure must refuse", row.label);
        };
        // Only failed tests outside the module rerun, alone and by name (including safely
        // identifiable failures in targeted Cargo commands), and only from a complete report.
        // Here the rerun fails too.
        assert_eq!(
            s.state.join("output/build/test-rerun.log").exists(),
            row.expected == "untouched" && row.label != "another crate library test",
            "{}",
            row.label
        );
        assert!(!s.state.join(steps::FLAKY_FILE).exists(), "{}", row.label);
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let record = adlc_packs::test_failure::last(&s.state, &tree).unwrap();
        assert!(
            record.frozen.is_empty() && record.changed.is_empty() && record.untouched.is_empty(),
            "{}: {record:?}",
            row.label
        );
        assert_eq!(
            !record.tests.frozen.is_empty(),
            row.expected == "frozen",
            "{}: {record:?}",
            row.label
        );
        assert_eq!(
            !record.tests.changed.is_empty(),
            matches!(row.expected, "changed" | "mixed"),
            "{}: {record:?}",
            row.label
        );
        assert_eq!(
            !record.tests.untouched.is_empty(),
            matches!(row.expected, "untouched" | "mixed"),
            "{}: {record:?}",
            row.label
        );
        assert_eq!(
            !record.unclassified.is_empty(),
            row.expected == "unknown",
            "{}: {record:?}",
            row.label
        );
        // Only a record of untouched tests lets `done --test-report` ask the owner.
        assert_eq!(
            record.only_untouched(),
            row.expected == "untouched",
            "{}: {record:?}",
            row.label
        );
        let unclassified = if row.label == "same crate integration test" {
            "crates/alpha/tests/it/m.rs"
        } else {
            "tests/it/foo.rs"
        };
        match row.expected {
            "frozen" => assert_eq!(record.tests.frozen, row.names, "{}", row.label),
            "changed" => assert_eq!(record.tests.changed, row.names, "{}", row.label),
            "untouched" => assert_eq!(record.tests.untouched, row.names, "{}", row.label),
            "mixed" => {
                assert_eq!(record.tests.changed, ["foo::broken"], "{}", row.label);
                assert_eq!(record.tests.untouched, ["sibling::broken"], "{}", row.label);
            }
            "unknown" => assert_eq!(record.unclassified, [unclassified], "{}", row.label),
            _ => unreachable!(),
        }
        if matches!(row.expected, "untouched" | "mixed") {
            assert!(
                message.contains("did not write or change"),
                "{}: {message}",
                row.label
            );
            assert!(
                next.contains("can still fail because of the change"),
                "{}: {next}",
                row.label
            );
            assert!(
                next.contains("do not change or skip that test"),
                "{}: {next}",
                row.label
            );
        }
        if row.label == "another crate library test" {
            assert!(
                !message.contains(&steps::unclassified_text(&[
                    "crates/alpha/tests/it/m.rs".into()
                ])),
                "{message}"
            );
            assert!(next.contains("`--test-report <report>`"), "{next}");
        }
        if row.label == "same crate integration test" {
            assert!(
                message.contains(&steps::unclassified_text(&[
                    "crates/alpha/tests/it/m.rs".into()
                ])),
                "{message}"
            );
            assert!(next.contains(steps::UNCLASSIFIED_NEXT), "{next}");
        }
    }
    module_failure_in_multiple_commands();
}

#[cfg(unix)]
fn module_failure_in_multiple_commands() {
    let s = Scenario::new("module-multiple-commands", true, "./cargo test --workspace");
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({
            "test": {
                "command": "./cargo test --workspace",
                "selection": "configured",
                "scopes": [
                    {"paths": ["src/**"], "command": "./cargo test -p one"},
                    {"paths": ["tests/**"], "command": "./cargo test -p two"}
                ]
            },
            "staticChecks": {"rust/check": "true"}
        })
        .to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(s.top.join("tests/it")).unwrap();
    std::fs::write(s.top.join("tests/it/main.rs"), "mod foo;\nmod sibling;\n").unwrap();
    std::fs::write(s.top.join("tests/it/foo.rs"), "#[test]\nfn broken() {}\n").unwrap();
    std::fs::write(
        s.top.join("tests/it/sibling.rs"),
        "#[test]\nfn broken() {}\n",
    )
    .unwrap();
    evidence_repo::write_executable(&s.top.join("cargo"), "#!/bin/sh\nexit 1\n", 0o755);
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    s.red();
    support::commit(&s.top);
    let frozen_at = support::git(&s.top, &["rev-parse", "HEAD"]);
    std::fs::write(
        s.top.join("tests/it/foo.rs"),
        "#[test]\nfn broken() { panic!(\"failure\"); }\n",
    )
    .unwrap();
    std::fs::write(s.top.join("src/changed.rs"), "// Synthetic change.\n").unwrap();
    evidence_repo::write_executable(
        &s.top.join("cargo"),
        "#!/bin/sh\ncase \"$*\" in\n  *'-p one'*) printf '%s\\n' 'failures:' '    sibling::broken' '' 'test result: FAILED. 0 passed; 1 failed' 'error: test failed, to rerun pass `-p one --test it`' ;;\n  *) printf '%s\\n' 'test result: FAILED. 0 passed; 1 failed' 'error: test failed, to rerun pass `-p two --test it`' ;;\nesac\nexit 101\n",
        0o755,
    );
    let mut ctx = s.ctx();
    ctx.frozen_at = Some(frozen_at);
    let Verdict::NotReady { next, .. } = steps::build(&ctx) else {
        panic!("the commands must refuse");
    };
    let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
    let record = adlc_packs::test_failure::last(&s.state, &tree).unwrap();
    assert_eq!(record.unclassified, ["tests/it/foo.rs"]);
    assert!(
        record.tests.frozen.is_empty()
            && record.tests.changed.is_empty()
            && record.tests.untouched.is_empty(),
        "{record:?}"
    );
    assert!(
        record.frozen.is_empty() && record.changed.is_empty() && record.untouched.is_empty(),
        "{record:?}"
    );
    assert!(next.contains(steps::UNCLASSIFIED_NEXT), "{next}");
    assert!(!next.contains("`--test-report <report>`"), "{next}");
}

/// A fake fail-fast `cargo` whose first run fails in library unit tests `names` of package
/// `shipping`. `alone` is what the rerun of those tests alone does, and `again` what a later
/// run of the whole command does.
#[cfg(unix)]
fn unit_flaky_scenario(label: &str, names: &[&str], alone: &str, again: &str) -> Scenario {
    let s = flaky_scenario(label, "./cargo test -p shipping", "passing", "exit 0");
    let marker = s.state.join("cargo-ran");
    evidence_repo::write_executable(
        &s.top.join("cargo"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n  *'-- --exact'*) {alone} ;;\nesac\nif [ -f '{marker}' ]; then {again}; fi\ntouch '{marker}'\nprintf '%s\\n' {}\nexit 101\n",
            unit_failure_lines(names),
            marker = marker.display(),
        ),
        0o755,
    );
    s
}

/// The quoted output lines of a fail-fast `cargo test` run whose library target failed in
/// the tests `names`.
#[cfg(unix)]
fn unit_failure_lines(names: &[&str]) -> String {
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
    quoted.join(" ")
}

#[cfg(unix)]
#[test]
fn a_build_that_fails_only_in_tests_that_failed_at_test_first_goes_to_the_owner() {
    // tests/new.rs, the test of test-first, defines `missing`. Each failed test also fails
    // when it runs alone, so the failure is real.
    type Row<'a> = (&'a str, &'a [&'a str], &'a [&'a str], bool);
    let rows: [Row; 3] = [
        (
            "failed before",
            &["new_mod::tests::missing", "lock::tests::free"],
            &["lock::tests::free"],
            true,
        ),
        (
            "passed at test-first",
            &["new_mod::tests::missing"],
            &["lock::tests::free"],
            false,
        ),
        (
            "a changed test",
            &[
                "new_mod::tests::missing",
                "lock::tests::free",
                "flaky::tests::mine",
            ],
            &["lock::tests::free", "flaky::tests::mine"],
            false,
        ),
    ];
    for (name, at_test_first, at_build, before) in rows {
        let s = Scenario::new(
            &format!("before-change-{}", name.replace(' ', "-")),
            true,
            "./cargo test -p shipping",
        );
        let cargo = |names: &[&str]| {
            evidence_repo::write_executable(
                &s.top.join("cargo"),
                &format!(
                    "#!/bin/sh\ncase \"$*\" in\n  *'-- --exact'*) echo 'test result: FAILED. 0 passed; 1 failed'; exit 101 ;;\nesac\nprintf '%s\\n' {}\nexit 101\n",
                    unit_failure_lines(names)
                ),
                0o755,
            );
        };
        cargo(at_test_first);
        s.red();
        let recorded = adlc_packs::test_failure::before_change(&s.state)
            .map(|record| record.names())
            .unwrap_or_default();
        let expected: Vec<&str> = at_test_first
            .iter()
            .copied()
            .filter(|test| *test != "new_mod::tests::missing")
            .collect();
        assert_eq!(recorded, expected, "{name}");
        assert_eq!(
            adlc_packs::test_failure::before_change_instruction(&s.state)
                .is_some_and(|text| text.contains("`lock::tests::free`")),
            expected.contains(&"lock::tests::free"),
            "{name}"
        );
        std::fs::write(
            s.top.join("src/flaky.rs"),
            "// Synthetic change.\n#[test]\nfn mine() {}\n",
        )
        .unwrap();
        cargo(at_build);
        let (verdict, trace) = adlc_packs::trace::recording(|| steps::build(&s.ctx()));
        let Verdict::NotReady { message, next } = verdict else {
            panic!("{name}: expected a refusal, got {verdict:?}");
        };
        assert_eq!(
            trace.causes.contains(&steps::BEFORE_CHANGE_CAUSE),
            before,
            "{name}: {:?}",
            trace.causes
        );
        assert_eq!(
            message.contains(
                "The failed tests `lock::tests::free` also failed at test-first, before the change."
            ),
            before,
            "{name}: {message}"
        );
        assert_eq!(
            next.contains("can still fail because of the change"),
            !before,
            "{name}: {next}"
        );
        // The check still fails, and the build record names the failure as before.
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let record = adlc_packs::test_failure::last(&s.state, &tree).unwrap();
        assert!(
            record
                .tests
                .untouched
                .contains(&"lock::tests::free".to_string()),
            "{name}"
        );
    }
}

/// A broad Cargo command whose fake `cargo`, committed at the run base, fails `lock::free` in
/// target `-p shipping --test passing` with the text of `fail.dat`, and passes without it.
#[cfg(unix)]
const BASE_FAILURE_CARGO: &str = r#"#!/bin/sh
[ -f fail.dat ] || { printf '%s\n' 'running 1 test' 'test lock::free ... ok' '' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s'; exit 0; }
printf '%s\n' 'running 2 tests' 'test lock::held ... ok' 'test lock::free ... FAILED' '' 'failures:' '' '---- lock::free stdout ----' "thread 'lock::free' ($$) panicked at tests/passing.rs:3:5:" "$(cat fail.dat)" '' '' 'failures:' '    lock::free' '' 'test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s' '' 'error: test failed, to rerun pass `-p shipping --test passing`'
exit 101
"#;

#[cfg(unix)]
#[test]
fn a_build_that_fails_only_in_tests_that_fail_the_same_way_on_the_base_is_recorded() {
    // (case, fail.dat at the base, files at the base, the change's files, whether the
    // failure is verified)
    type Row<'a> = (
        &'a str,
        Option<&'a str>,
        &'a [(&'a str, &'a str)],
        &'a [(&'a str, &'a str)],
        bool,
    );
    let rows: [Row; 10] = [
        (
            "the same failure on the base",
            Some("boom"),
            &[],
            &[("src/flaky.rs", "// Synthetic change.\n")],
            true,
        ),
        (
            "another failure on the base",
            Some("boom"),
            &[],
            &[("fail.dat", "bang\n")],
            true,
        ),
        (
            "a base that passes",
            None,
            &[],
            &[("fail.dat", "boom\n")],
            false,
        ),
        (
            "a test that the change edits",
            Some("boom"),
            &[],
            &[("tests/passing.rs", "// Synthetic change.\n")],
            false,
        ),
        (
            "a failure in a module that uses a changed module",
            Some("boom"),
            &[
                ("tests/passing/main.rs", "mod helper;\nmod lock;\n"),
                ("tests/passing/lock.rs", "use crate::helper;\n"),
                ("tests/passing/helper.rs", "pub fn help() {}\n"),
            ],
            &[("tests/passing/helper.rs", "// Synthetic change.\n")],
            true,
        ),
        (
            "a failure in a changed module that another module uses",
            Some("boom"),
            &[
                ("tests/passing/main.rs", "mod helper;\nmod lock;\n"),
                ("tests/passing/helper.rs", "use crate::lock;\n"),
                ("tests/passing/lock.rs", "\n"),
            ],
            &[("tests/passing/lock.rs", "// Synthetic change.\n")],
            false,
        ),
        // A shared test helper is no target and no test module of its own, so any target
        // can use it, and ADLC cannot sort the failure.
        (
            "a change that edits a shared test helper",
            Some("boom"),
            &[],
            &[("tests/support/helper.rs", "pub fn help() {}\n")],
            true,
        ),
        (
            "a shared test helper and another failure on the base",
            Some("boom"),
            &[],
            &[
                ("tests/support/helper.rs", "pub fn help() {}\n"),
                ("fail.dat", "bang\n"),
            ],
            true,
        ),
        (
            "a shared test helper that defines a function of the failed test's name",
            Some("boom"),
            &[],
            &[("tests/support/helper.rs", "pub fn free() {}\n")],
            false,
        ),
        // Without a frozen commit, this scenario records changed test files as tests of
        // test-first.
        (
            "a shared test helper and a failed test of test-first",
            Some("boom"),
            &[],
            &[
                ("tests/support/helper.rs", "pub fn help() {}\n"),
                ("tests/passing.rs", "// Synthetic change.\n"),
            ],
            false,
        ),
    ];
    let command = "./cargo test --offline -p shipping --test passing";
    for (name, base, base_files, change, verified) in rows {
        let s = Scenario::new(
            &format!("on-base-{}", name.replace(' ', "-")),
            false,
            command,
        );
        evidence_repo::write_executable(&s.top.join("cargo"), BASE_FAILURE_CARGO, 0o755);
        if let Some(text) = base {
            std::fs::write(s.top.join("fail.dat"), format!("{text}\n")).unwrap();
        }
        for (path, text) in base_files {
            let path = s.top.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        if !base_files.is_empty() {
            // The fixture's `tests/passing.rs` and a `tests/passing/` module folder
            // cannot both be the `passing` target in a real Cargo package.
            std::fs::remove_file(s.top.join("tests/passing.rs")).unwrap();
        }
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        for (path, text) in change {
            let path = s.top.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        support::commit(&s.top);
        assert_eq!(
            steps::prepare_without_test_first(&s.ctx()),
            Verdict::Pass,
            "{name}"
        );
        let (verdict, trace) = adlc_packs::trace::recording(|| steps::build(&s.ctx()));
        let Verdict::NotReady { message, next } = verdict else {
            panic!("{name}: the check still fails, got {verdict:?}");
        };
        assert_eq!(
            trace
                .causes
                .contains(&adlc_packs::base_failures::BUILD_CAUSE),
            verified,
            "{name}: {:?}",
            trace.causes
        );
        assert_eq!(
            message.contains("also fails the same way on the run base")
                || message.contains("Each failed test is a known base failure"),
            verified,
            "{name}: {message}"
        );
        assert_eq!(
            next.contains("fail the same way on the run base"),
            verified,
            "{name}: {next}"
        );
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let failure = adlc_packs::test_failure::last(&s.state, &tree).unwrap();
        let helper = change
            .iter()
            .any(|(path, _)| path.starts_with("tests/support/"));
        assert_eq!(
            failure.unclassified,
            if helper {
                vec!["tests/support/helper.rs".to_string()]
            } else {
                Vec::new()
            },
            "{name}: {failure:?}"
        );
        if name == "a failure in a module that uses a changed module" {
            assert_eq!(
                failure.tests.untouched,
                ["lock::free"],
                "{name}: {failure:?}"
            );
        }
        if name == "a failure in a changed module that another module uses" {
            // Without a frozen commit, this scenario records changed test files as frozen.
            assert_eq!(failure.tests.frozen, ["lock::free"], "{name}: {failure:?}");
            assert!(failure.tests.untouched.is_empty(), "{name}: {failure:?}");
        }
        let record = adlc_packs::base_failures::statement_record(&s.state, "build", &tree);
        let known = adlc_packs::base_failures::known_statement_record(&s.state, "build", &tree);
        let changed_lines = matches!(
            name,
            "another failure on the base" | "a shared test helper and another failure on the base"
        );
        assert_eq!(record.is_some() || known.is_some(), verified, "{name}");
        assert_eq!(known.is_some(), verified && changed_lines, "{name}");
        if let Some(known) = known {
            let known_command = &known.commands[0];
            assert_eq!(known_command.command, command);
            let tests: Vec<_> = known_command
                .failures
                .iter()
                .map(|test| (test.target.as_str(), test.name.as_str()))
                .collect();
            assert_eq!(tests, [("-p shipping --test passing", "lock::free")]);
            assert_eq!(known.base, support::git(&s.top, &["rev-parse", "HEAD~1"]));
        }
        if let Some(record) = record {
            let [command_record] = record.commands.as_slice() else {
                panic!("{name}: one command: {record:?}");
            };
            assert_eq!(command_record.command, command);
            let tests: Vec<_> = command_record
                .tests
                .iter()
                .map(|test| (test.target.as_str(), test.name.as_str()))
                .collect();
            assert_eq!(tests, [("-p shipping --test passing", "lock::free")]);
            assert_eq!(record.base, support::git(&s.top, &["rev-parse", "HEAD~1"]));
            // The tree was built and its tests ran, so mutation can read it.
            assert!(s.state.join("built.json").exists(), "{name}");
            // A related-test plan runs the same target with a name filter. The base runs the
            // command as the plan names it.
            let plan = adlc_packs::related_plan::Plan {
                tree: tree.clone(),
                commands: vec![adlc_packs::related_plan::PlannedCommand {
                    command: format!("{command} -- lock::"),
                    reason: "The changed module".into(),
                    tests: change
                        .iter()
                        .filter(|(path, _)| path.starts_with("tests/"))
                        .map(|(path, _)| adlc_packs::related_plan::PlannedTest {
                            path: (*path).into(),
                            name: None,
                        })
                        .collect(),
                }],
                uncertainty: None,
            };
            let (verdict, trace) =
                adlc_packs::trace::recording(|| steps::build_selected(&s.ctx(), &plan));
            assert!(
                matches!(verdict, Verdict::NotReady { .. })
                    && trace
                        .causes
                        .contains(&adlc_packs::base_failures::BUILD_CAUSE),
                "{name}: a related plan: {verdict:?} {:?}",
                trace.causes
            );
        }
    }
    // A review rerun of a kept related selection verifies its failed commands the same way.
    kept_selection_rerun_rows();
    timeout_guard_rows();
    failed_retry_rows();
    fail_fast_rows();
    cheapest_evidence_rows();
    unchanged_tree_rows();
    known_base_rows();
    static_checks_rows();
    static_checks_repeat_rows();
    nextest_base_rows();
}

/// A fake `cargo nextest` that prints libtest-json-plus output. It passes on a build with
/// `.git/build-ok`, fails when `head.dat` or `base-fail` exists, and otherwise passes.
#[cfg(unix)]
const NEXTEST_BASE_CARGO: &str = r#"#!/bin/sh
pass() { printf '%s\n' '{"type":"suite","event":"started","test_count":1,"nextest":{"crate":"shipping","test_binary":"passing","kind":"test"}}' '{"type":"test","event":"started","name":"shipping::passing$lock::free"}' '{"type":"test","event":"ok","name":"shipping::passing$lock::free","exec_time":0.01}' '{"type":"suite","event":"ok","passed":1,"failed":0,"ignored":0,"measured":0,"filtered_out":0,"exec_time":0.01,"nextest":{"crate":"shipping","test_binary":"passing","kind":"test"}}'; exit 0; }
fail() { printf '%s\n' '{"type":"suite","event":"started","test_count":1,"nextest":{"crate":"shipping","test_binary":"passing","kind":"test"}}' '{"type":"test","event":"started","name":"shipping::passing$lock::free"}' "{\"type\":\"test\",\"event\":\"failed\",\"name\":\"shipping::passing\$lock::free\",\"exec_time\":0.01,\"stdout\":\"thread 'lock::free' (123) panicked at tests/passing.rs:3:5:\\n$(cat fail.dat)\\n\"}" '{"type":"suite","event":"failed","passed":0,"failed":1,"ignored":0,"measured":0,"filtered_out":0,"exec_time":0.01,"nextest":{"crate":"shipping","test_binary":"passing","kind":"test"}}'; exit 101; }
[ -f .git/build-ok ] && pass
[ -f fail.dat ] && fail
[ -f head.dat ] && fail
[ -f base-fail ] && fail
pass
"#;

/// The nextest rows of the run-base failure rule: the build check and a moved-tree
/// `static-checks` check name the failed test by package, binary and name, rerun only it
/// with a filterset on the run base, and take the run-base rule.
#[cfg(unix)]
fn nextest_base_rows() {
    let command = "./cargo nextest run --offline -p shipping --test passing";
    let filterset = "-E (package(=shipping) & kind(=test) & binary(=passing) & test(=lock::free))";
    // Build rows: (case, fail.dat at the base, the change's files, verified).
    for (name, base_fail, change, verified) in [
        (
            "nextest the same failure on the base",
            Some("boom"),
            vec![("src/flaky.rs", "// Synthetic change.\n")],
            true,
        ),
        (
            "nextest a base that passes",
            None,
            vec![("fail.dat", "boom\n")],
            false,
        ),
    ] {
        let calls_scratch =
            adlc_conformance::target_scratch!(&format!("calls-{}", name.replace(' ', "-")));
        let calls = calls_scratch.path.join("calls");
        let s = Scenario::new(
            &format!("on-base-{}", name.replace(' ', "-")),
            false,
            command,
        );
        logging_cargo(&s, &calls, NEXTEST_BASE_CARGO);
        if let Some(text) = base_fail {
            std::fs::write(s.top.join("fail.dat"), format!("{text}\n")).unwrap();
        }
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        for (path, text) in change {
            std::fs::write(s.top.join(path), text).unwrap();
        }
        support::commit(&s.top);
        assert_eq!(
            steps::prepare_without_test_first(&s.ctx()),
            Verdict::Pass,
            "{name}"
        );
        let (verdict, trace) = adlc_packs::trace::recording(|| steps::build(&s.ctx()));
        let Verdict::NotReady { message, .. } = verdict else {
            panic!("{name}: the check still fails, got {verdict:?}");
        };
        assert_eq!(
            trace
                .causes
                .contains(&adlc_packs::base_failures::BUILD_CAUSE),
            verified,
            "{name}: {:?}",
            trace.causes
        );
        assert!(
            message.contains("`lock::free` in `-p shipping --test passing`"),
            "{name}: {message}"
        );
        let calls_text = std::fs::read_to_string(&calls).unwrap_or_default();
        let base_run = calls_text
            .lines()
            .find(|line| line.contains("--no-fail-fast"));
        assert_eq!(
            base_run.is_some(),
            verified || name.contains("passes"),
            "{name}: {calls_text}"
        );
        if verified {
            assert!(
                base_run.is_some_and(|line| line.contains(filterset)),
                "{name}: {calls_text}"
            );
        }
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let record = adlc_packs::base_failures::statement_record(&s.state, "build", &tree);
        assert_eq!(record.is_some(), verified, "{name}");
        if let Some(record) = record {
            let [command_record] = record.commands.as_slice() else {
                panic!("{name}: one command: {record:?}");
            };
            assert_eq!(command_record.command, command);
            assert_eq!(
                command_record
                    .tests
                    .iter()
                    .map(|test| (test.target.as_str(), test.name.as_str()))
                    .collect::<Vec<_>>(),
                [("-p shipping --test passing", "lock::free")]
            );
        }
    }
    // A moved tree makes `static-checks` rerun the nextest command and apply the rule.
    let calls_scratch = adlc_conformance::target_scratch!("calls-nextest-static-checks");
    let calls = calls_scratch.path.join("calls");
    let s = Scenario::new("static-base-nextest", false, command);
    logging_cargo(&s, &calls, NEXTEST_BASE_CARGO);
    std::fs::write(s.top.join("fail.dat"), "base failure\n").unwrap();
    std::fs::write(s.top.join("base-fail"), "").unwrap();
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":command,"selection":"configured"},"staticChecks":{"rust/check":"true"}})
            .to_string(),
    )
    .unwrap();
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    std::fs::write(s.top.join(".git/build-ok"), "").unwrap();
    assert_eq!(
        steps::prepare_without_test_first(&s.ctx()),
        Verdict::Pass,
        "static nextest"
    );
    assert_eq!(
        steps::build(&s.ctx()),
        Verdict::Pass,
        "static nextest build"
    );
    std::fs::remove_file(s.top.join(".git/build-ok")).unwrap();
    std::fs::write(s.top.join("head.dat"), "changed\n").unwrap();
    support::commit(&s.top);
    let (verdict, trace) = adlc_packs::trace::recording(|| steps::static_checks(&s.ctx()));
    assert!(
        matches!(verdict, Verdict::NotReady { .. }),
        "static nextest: {verdict:?}"
    );
    assert!(
        trace
            .causes
            .contains(&adlc_packs::base_failures::BUILD_CAUSE),
        "static nextest: {:?}",
        trace.causes
    );
    let calls_text = std::fs::read_to_string(&calls).unwrap_or_default();
    assert!(
        calls_text
            .lines()
            .any(|line| line.contains("--no-fail-fast") && line.contains(filterset)),
        "static nextest: {calls_text}"
    );
    let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
    let record = adlc_packs::base_failures::statement_record(&s.state, "static-checks", &tree)
        .expect("static-checks base failure record");
    let [command_record] = record.commands.as_slice() else {
        panic!("static nextest: one command: {record:?}");
    };
    assert_eq!(
        command_record
            .tests
            .iter()
            .map(|test| (test.target.as_str(), test.name.as_str()))
            .collect::<Vec<_>>(),
        [("-p shipping --test passing", "lock::free")]
    );
    // Human nextest output names no test, so the refusal keeps the exit code only and says so.
    let s = Scenario::new("nextest-unreadable", false, command);
    evidence_repo::write_executable(
        &s.top.join("cargo"),
        "#!/bin/sh\nprintf '%s\\n' 'FAIL [ 0.1s] (1/1) shipping::passing lock::free' 'error: test run failed'\nexit 101\n",
        0o755,
    );
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    std::fs::write(s.top.join("src/flaky.rs"), "// Synthetic change.\n").unwrap();
    support::commit(&s.top);
    assert_eq!(
        steps::prepare_without_test_first(&s.ctx()),
        Verdict::Pass,
        "unreadable nextest"
    );
    let Verdict::NotReady { message, .. } = steps::build(&s.ctx()) else {
        panic!("unreadable nextest: the check fails");
    };
    assert!(
        message.contains("names no failed test that ADLC can read"),
        "unreadable nextest: {message}"
    );
    let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
    assert!(
        adlc_packs::base_failures::statement_record(&s.state, "build", &tree).is_none(),
        "unreadable nextest: no base failure record"
    );
}

/// [`BASE_FAILURE_CARGO`] for a command that stops at its first failed target. With
/// `--no-fail-fast`, the output ends with Cargo's list of failed targets.
#[cfg(unix)]
const FAIL_FAST_CARGO: &str = r#"#!/bin/sh
[ -f fail.dat ] || { printf '%s\n' 'running 1 test' 'test lock::free ... ok' '' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s'; exit 0; }
printf '%s\n' 'running 2 tests' 'test lock::held ... ok' 'test lock::free ... FAILED' '' 'failures:' '' '---- lock::free stdout ----' "thread 'lock::free' ($$) panicked at tests/passing.rs:3:5:" "$(cat fail.dat)" '' '' 'failures:' '    lock::free' '' 'test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s' '' 'error: test failed, to rerun pass `-p shipping --test passing`'
case "$*" in *--no-fail-fast*) printf '%s\n' 'error: 1 target failed:' '    `-p shipping --test passing`' ;; esac
exit 101
"#;

/// A command that stops at its first failed target can skip later targets, so its own report
/// is not complete. ADLC runs it once more with `--no-fail-fast` on the tree and on the
/// base, and verifies the failure from those complete reports.
#[cfg(unix)]
fn fail_fast_rows() {
    let command = "./cargo test --offline -p shipping";
    // (case, fail.dat at the base, the change's files, whether the failure is verified)
    type Row<'a> = (&'a str, Option<&'a str>, &'a [(&'a str, &'a str)], bool);
    let rows: [Row; 2] = [
        (
            "fail-fast, the same failure on the base",
            Some("boom"),
            &[("src/flaky.rs", "// Synthetic change.\n")],
            true,
        ),
        (
            "fail-fast, a base that passes",
            None,
            &[("fail.dat", "boom\n")],
            false,
        ),
    ];
    for (name, base, change, verified) in rows {
        let s = Scenario::new(
            &format!("on-base-{}", name.replace([' ', ','], "-")),
            false,
            command,
        );
        evidence_repo::write_executable(&s.top.join("cargo"), FAIL_FAST_CARGO, 0o755);
        if let Some(text) = base {
            std::fs::write(s.top.join("fail.dat"), format!("{text}\n")).unwrap();
        }
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        for (path, text) in change {
            std::fs::write(s.top.join(path), text).unwrap();
        }
        support::commit(&s.top);
        assert_eq!(
            steps::prepare_without_test_first(&s.ctx()),
            Verdict::Pass,
            "{name}"
        );
        let (verdict, trace) = adlc_packs::trace::recording(|| steps::build(&s.ctx()));
        assert!(
            matches!(verdict, Verdict::NotReady { .. }),
            "{name}: {verdict:?}"
        );
        assert_eq!(
            trace
                .causes
                .contains(&adlc_packs::base_failures::BUILD_CAUSE),
            verified,
            "{name}: {:?}",
            trace.causes
        );
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let record = adlc_packs::base_failures::statement_record(&s.state, "build", &tree);
        assert_eq!(record.is_some(), verified, "{name}");
        if let Some(record) = record {
            let [command_record] = record.commands.as_slice() else {
                panic!("{name}: one command: {record:?}");
            };
            assert_eq!(
                command_record.command,
                "./cargo test --no-fail-fast --offline -p shipping"
            );
        }
    }
}

/// A fake `cargo` that runs `script`, committed at the run base, and records the folder and
/// arguments of each call in `calls` so a row can check their order.
#[cfg(unix)]
fn logging_cargo(s: &Scenario, calls: &std::path::Path, script: &str) {
    let body = script.strip_prefix("#!/bin/sh\n").unwrap_or(script);
    evidence_repo::write_executable(
        &s.top.join("cargo"),
        &format!(
            "#!/bin/sh\nprintf '%s\\t%s\\n' \"$PWD\" \"$*\" >> '{}'\n{body}",
            calls.display()
        ),
        0o755,
    );
}

/// The cheapest-evidence order of a failed test command at `build`: the narrow base run
/// comes first, the `--no-fail-fast` completion run waits for the budget, a complete report
/// uses a narrow base run, and a whole-suite configured command gets `--no-fail-fast` up
/// front. Each row: name, command, a recorded completion time in ms, the step budget, the
/// expected base verdict, whether the completion run is skipped, and whether the command
/// gets `--no-fail-fast` on its first run.
#[cfg(unix)]
fn cheapest_evidence_rows() {
    type Row<'a> = (&'a str, &'a str, Option<u64>, Duration, &'a str, bool, bool);
    let rows: [Row; 3] = [
        (
            "narrow base before completion",
            "./cargo test --offline -p shipping",
            None,
            Duration::from_secs(60),
            "same-complete",
            false,
            false,
        ),
        (
            "completion over budget",
            "./cargo test --offline -p shipping",
            Some(120_000),
            Duration::from_secs(60),
            "same-narrow",
            true,
            false,
        ),
        (
            "complete report runs a narrow base",
            "./cargo test --offline",
            None,
            Duration::from_secs(60),
            "same-complete",
            false,
            true,
        ),
    ];
    for (name, command, expected_ms, budget, expected_verdict, skipped, upfront) in rows {
        let calls_scratch = adlc_conformance::target_scratch!(&format!(
            "calls-cheapest-{}",
            name.replace(' ', "-")
        ));
        let calls = calls_scratch.path.join("calls");
        let s = Scenario::new(
            &format!("cheapest-{}", name.replace(' ', "-")),
            false,
            command,
        );
        logging_cargo(&s, &calls, FAIL_FAST_CARGO);
        std::fs::write(s.top.join("fail.dat"), "boom\n").unwrap();
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        std::fs::write(s.top.join("src/flaky.rs"), "// Synthetic change.\n").unwrap();
        support::commit(&s.top);
        assert_eq!(
            steps::prepare_without_test_first(&s.ctx()),
            Verdict::Pass,
            "{name}"
        );
        let full = adlc_packs::base_failures::no_fail_fast(command).unwrap();
        if let Some(ms) = expected_ms {
            std::fs::write(
                s.state.join(adlc_packs::command::running::TIMES_FILE),
                json!({full.clone(): {"ms": ms, "exit": 101, "at": 1}}).to_string(),
            )
            .unwrap();
        }
        let (verdict, trace) = adlc_packs::trace::recording(|| steps::build(&s.budget(budget)));
        let text = std::fs::read_to_string(&calls).unwrap_or_default();
        let calls: Vec<(&str, &str)> = text
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .collect();
        let top = s.top.to_string_lossy();
        let head = |cwd: &str| {
            cwd == top || cwd == s.top.canonicalize().unwrap_or_default().to_string_lossy()
        };
        let completion_args = full.strip_prefix("./cargo ").unwrap_or(&full);
        let first = calls.first().copied().unwrap_or_default();
        assert!(head(first.0), "{name}: {:?}", calls);
        assert_eq!(
            first.1.contains("--no-fail-fast"),
            upfront,
            "{name}: {:?}",
            calls
        );
        if upfront {
            assert_eq!(first.1, completion_args, "{name}: {:?}", calls);
        }
        let base = calls
            .iter()
            .position(|(cwd, args)| {
                !head(cwd) && args.contains("--exact") && args.contains("lock::free")
            })
            .unwrap_or_else(|| panic!("{name}: the narrow base run did not run: {calls:?}"));
        let completion = calls
            .iter()
            .enumerate()
            .filter(|(index, (cwd, args))| {
                *cwd == top && *args == completion_args && !(upfront && *index == 0)
            })
            .map(|(index, _)| index)
            .next();
        if skipped {
            assert_eq!(completion, None, "{name}: {:?}", calls);
            assert!(!s.state.join("output/build/test-complete.log").exists());
            let Verdict::NotReady { message, .. } = verdict else {
                panic!("{name}: expected a refusal, got {verdict:?}");
            };
            for part in [
                "skipped the `--no-fail-fast` completion run",
                "last run took 120.0 s",
                "step budget",
            ] {
                assert!(message.contains(part), "{name}: {part}: {message}");
            }
        } else {
            assert!(completion.is_none_or(|at| base < at), "{name}: {:?}", calls);
        }
        // Both a complete report and a narrow base run verify the failure on the run base.
        assert!(
            trace
                .causes
                .contains(&adlc_packs::base_failures::BUILD_CAUSE),
            "{name}: {:?}",
            trace.causes
        );
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let record = adlc_packs::base_failures::statement_record(&s.state, "build", &tree)
            .unwrap_or_else(|| panic!("{name}: no base failure record"));
        assert_eq!(
            record.commands[0].command,
            if skipped { command } else { full.as_str() },
            "{name}"
        );
        assert_eq!(record.commands[0].tests.len(), 1, "{name}");
        if upfront {
            assert_eq!(
                calls
                    .iter()
                    .filter(|(cwd, args)| *cwd == top && *args == completion_args)
                    .count(),
                1,
                "{name}: the whole command runs once: {:?}",
                calls
            );
        }
        let verdicts = adlc_packs::base_failures::verdict_at(&s.state, &tree);
        assert_eq!(
            verdicts.map(|(verdict, _)| verdict).as_deref(),
            Some(expected_verdict),
            "{name}"
        );
    }
}

/// A second `done` on the same tree whose failed-tests rerun fails again reuses the last
/// result and runs no full command (contract §6, "`build`: the named failed tests first on a
/// retry"). The failure is outside the change, and the run base passes it.
#[cfg(unix)]
fn unchanged_tree_rows() {
    let calls_scratch = adlc_conformance::target_scratch!("calls-unchanged-tree");
    let calls = calls_scratch.path.join("calls");
    let s = Scenario::new(
        "unchanged-tree",
        false,
        "./cargo test --offline -p shipping --test passing",
    );
    logging_cargo(&s, &calls, BASE_FAILURE_CARGO);
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    std::fs::write(s.top.join("fail.dat"), "boom\n").unwrap();
    support::commit(&s.top);
    assert_eq!(steps::prepare_without_test_first(&s.ctx()), Verdict::Pass);
    let Verdict::NotReady { message, .. } = steps::build(&s.ctx()) else {
        panic!("the first build must refuse");
    };
    assert!(message.contains("failed with exit code 101"), "{message}");
    assert!(adlc_packs::failed_tests::last(&s.state).is_some());
    let before = std::fs::read_to_string(&calls)
        .unwrap_or_default()
        .lines()
        .count();
    let (second, trace) = adlc_packs::trace::recording(|| steps::build(&s.ctx()));
    let Verdict::NotReady { message, next } = second else {
        panic!("the second build must refuse");
    };
    assert!(
        !trace.causes.contains(&steps::UNCHANGED_FAILURE_CAUSE),
        "{:?}",
        trace.causes
    );
    assert!(
        trace.commands.iter().all(|command| command["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("test-failed-first-"))),
        "{:?}",
        trace.commands
    );
    assert!(
        message.contains("Nothing changed since the last build check on this tree."),
        "{message}"
    );
    assert!(message.contains("lock::free"), "{message}");
    assert!(
        message.contains("The base verdict is `passes-on-base`"),
        "{message}"
    );
    assert!(message.contains("this change can cause them"), "{message}");
    assert!(
        next.contains("Fix the change, not the test")
            && next.contains("do not change or skip a test outside the change"),
        "{next}"
    );
    let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
    assert_eq!(
        adlc_packs::base_failures::verdict_at(&s.state, &tree)
            .map(|(verdict, _)| verdict)
            .as_deref(),
        Some("passes-on-base")
    );
    let text = std::fs::read_to_string(&calls).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    // The rerun of the failed tests on the head and the cheap narrow base run. No full
    // command runs again.
    assert_eq!(lines.len(), before + 2, "{lines:?}");
    let added: Vec<(&str, &str)> = lines[before..]
        .iter()
        .filter_map(|line| line.split_once('\t'))
        .collect();
    assert_eq!(
        added[0].1,
        "test --offline -p shipping --test passing -- --exact lock::free"
    );
    assert_eq!(added[1].1, added[0].1);
    assert_ne!(added[1].0, added[0].0, "the second run is on the run base");
}

/// A failed test that ADLC saw fail on the run base earlier in the run. Each row: the
/// case, whether a run-base failure was recorded, whether the head change edits the test,
/// the setting, the test script, and whether build passes with the known-failure record.
#[cfg(unix)]
fn known_base_rows() {
    const PASSES_ON_BASE: &str = r#"#!/bin/sh
[ -f src/flag ] || { printf '%s\n' 'running 1 test' 'test lock::free ... ok' '' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s'; exit 0; }
printf '%s\n' 'running 2 tests' 'test lock::held ... ok' 'test lock::free ... FAILED' '' 'failures:' '' '---- lock::free stdout ----' "thread 'lock::free' ($$) panicked at tests/passing.rs:3:5:" 'head failure' '' '' 'failures:' '    lock::free' '' 'test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s' '' 'error: test failed, to rerun pass `-p shipping --test passing`'
exit 101
"#;
    const OTHER_LINES: &str = r#"#!/bin/sh
if [ -f src/flag ]; then
  printf '%s\n' 'running 2 tests' 'test lock::held ... ok' 'test lock::free ... FAILED' '' 'failures:' '' '---- lock::free stdout ----' "thread 'lock::free' ($$) panicked at tests/passing.rs:3:5:" 'head failure' '' '' 'failures:' '    lock::free' '' 'test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s' '' 'error: test failed, to rerun pass `-p shipping --test passing`'
else
  printf '%s\n' 'running 2 tests' 'test lock::held ... ok' 'test lock::free ... FAILED' '' 'failures:' '' '---- lock::free stdout ----' "thread 'lock::free' ($$) panicked at tests/passing.rs:3:5:" 'other failure on the base' '' '' 'failures:' '    lock::free' '' 'test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s' '' 'error: test failed, to rerun pass `-p shipping --test passing`'
fi
exit 101
"#;
    type Row<'a> = (&'a str, bool, bool, &'a str, &'a str, bool);
    let rows: [Row; 5] = [
        (
            "known base failure, the narrow base run passes",
            true,
            false,
            "warn",
            PASSES_ON_BASE,
            true,
        ),
        (
            "known base failure, the narrow base run fails with other lines",
            true,
            false,
            "warn",
            OTHER_LINES,
            true,
        ),
        (
            "a base that never failed the test",
            false,
            false,
            "warn",
            PASSES_ON_BASE,
            false,
        ),
        (
            "a failed test that the change edits",
            true,
            true,
            "warn",
            PASSES_ON_BASE,
            false,
        ),
        (
            "the setting asks the owner",
            true,
            false,
            "ask",
            PASSES_ON_BASE,
            false,
        ),
    ];
    let command = "./cargo test --offline -p shipping --test passing";
    for (name, recorded, edit_test, setting, script, passed_known) in rows {
        let s = Scenario::new(
            &format!("known-base-{}", name.replace([' ', ','], "-")),
            false,
            command,
        );
        evidence_repo::write_executable(&s.top.join("cargo"), script, 0o755);
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({"test":{"command":command,"selection":"configured","knownBaseFailures":setting},"staticChecks":{"rust/check":"true"}})
                .to_string(),
        )
        .unwrap();
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        std::fs::write(s.top.join("src/flag"), "changed\n").unwrap();
        if edit_test {
            std::fs::write(s.top.join("tests/passing.rs"), "// Synthetic change.\n").unwrap();
        }
        support::commit(&s.top);
        if recorded {
            adlc_packs::base_failures::record_known(
                &s.state,
                "base-proof",
                "output/base-proof/run-a.log",
                &[adlc_evidence::BaseFailedTest {
                    target: "-p shipping --test passing".into(),
                    name: "lock::free".into(),
                    lines: vec![
                        "thread 'lock::free' (0) panicked at tests/passing.rs:0:0:".into(),
                        "head failure".into(),
                    ],
                }],
            )
            .unwrap();
        }
        assert_eq!(
            steps::prepare_without_test_first(&s.ctx()),
            Verdict::Pass,
            "{name}"
        );
        let (verdict, trace) = adlc_packs::trace::recording(|| steps::build(&s.ctx()));
        assert!(
            matches!(verdict, Verdict::NotReady { .. }),
            "{name}: {verdict:?}"
        );
        assert_eq!(
            trace
                .causes
                .contains(&adlc_packs::base_failures::BUILD_CAUSE),
            passed_known,
            "{name}: {:?}",
            trace.causes
        );
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let known = adlc_packs::base_failures::known_statement_record(&s.state, "build", &tree);
        assert_eq!(known.is_some(), passed_known, "{name}");
        if let Some(known) = known {
            let failure = &known.commands[0].failures[0];
            assert_eq!(failure.target, "-p shipping --test passing");
            assert_eq!(failure.name, "lock::free");
            assert_eq!(failure.source_step, "base-proof");
            assert_eq!(failure.source_log, "output/base-proof/run-a.log");
            if name.contains("other lines") {
                assert_eq!(failure.base_run, "other-lines");
                assert_eq!(failure.source_step, "base-proof");
            } else {
                assert_eq!(failure.base_run, "passed");
                assert_eq!(failure.base_exit, 0);
            }
            assert_eq!(
                adlc_packs::base_failures::verdict_at(&s.state, &tree)
                    .map(|(verdict, _)| verdict)
                    .as_deref(),
                Some("seen-on-base"),
                "{name}"
            );
        }
        if !passed_known {
            let Verdict::NotReady { ref message, .. } = verdict else {
                unreachable!()
            };
            if edit_test {
                assert!(!message.contains("known base failure"), "{name}: {message}");
            }
        }
        if setting == "ask" && recorded {
            let Verdict::NotReady { ref message, .. } = verdict else {
                unreachable!()
            };
            assert!(
                adlc_packs::base_failures::verdict_at(&s.state, &tree)
                    .map(|(verdict, _)| verdict)
                    .as_deref()
                    == Some("passes-on-base"),
                "{name}: {message}"
            );
        }
    }
}

/// A fake `cargo`, committed at the run base, that passes until `head.dat` exists at HEAD.
/// With `base-fail` at the base it fails on the base with the text of the base `fail.dat`;
/// at HEAD it always fails with the text of the HEAD `fail.dat`. The test `lock::free` is
/// outside the change.
#[cfg(unix)]
const STATIC_BASE_FAILURE_CARGO: &str = r#"#!/bin/sh
pass() { printf '%s\n' 'running 1 test' 'test lock::free ... ok' '' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s'; exit 0; }
fail() { printf '%s\n' 'running 2 tests' 'test lock::held ... ok' 'test lock::free ... FAILED' '' 'failures:' '' '---- lock::free stdout ----' "thread 'lock::free' ($$) panicked at tests/passing.rs:3:5:" "$(cat fail.dat)" '' '' 'failures:' '    lock::free' '' 'test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s' '' 'error: test failed, to rerun pass `-p shipping --test passing`'; exit 101; }
[ -f .git/build-ok ] && pass
[ -f head.dat ] && fail
[ -f base-fail ] && fail
pass
"#;

/// The `static-checks` rows of the run-base failure rule. A moved tree makes `static-checks`
/// run the test command again. Each row: the case, whether the base fails, whether the base
/// failure lines differ from the head ones, whether the run has a known base failure from
/// `base-proof` or `static-checks`, the setting, whether the rule lets the step go on, and
/// whether the record is a known-base-failure record.
#[cfg(unix)]
fn static_checks_rows() {
    type Row<'a> = (&'a str, bool, bool, Option<&'a str>, &'a str, bool, bool);
    let rows: [Row; 5] = [
        (
            "the same failure on the base",
            true,
            false,
            None,
            "warn",
            true,
            false,
        ),
        (
            "a known base failure and the base passes",
            false,
            false,
            Some("base-proof"),
            "warn",
            true,
            true,
        ),
        (
            "a known base failure and the base fails with other lines",
            true,
            true,
            Some("static-checks"),
            "warn",
            true,
            true,
        ),
        (
            "a failed test that passes on the base",
            false,
            false,
            None,
            "warn",
            false,
            false,
        ),
        (
            "the setting asks the owner",
            false,
            false,
            Some("base-proof"),
            "ask",
            false,
            false,
        ),
    ];
    let command = "./cargo test --offline -p shipping --test passing";
    for (name, base_fails, other_lines, recorded, setting, continues, known) in rows {
        let s = Scenario::new(
            &format!("static-base-{}", name.replace([' ', ','], "-")),
            false,
            command,
        );
        evidence_repo::write_executable(&s.top.join("cargo"), STATIC_BASE_FAILURE_CARGO, 0o755);
        std::fs::write(s.top.join("fail.dat"), "base failure\n").unwrap();
        if base_fails {
            std::fs::write(s.top.join("base-fail"), "").unwrap();
        }
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({"test":{"command":command,"selection":"configured","knownBaseFailures":setting},"staticChecks":{"rust/check":"true"}})
                .to_string(),
        )
        .unwrap();
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        std::fs::write(s.top.join(".git/build-ok"), "").unwrap();
        assert_eq!(
            steps::prepare_without_test_first(&s.ctx()),
            Verdict::Pass,
            "{name}"
        );
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{name}");
        std::fs::remove_file(s.top.join(".git/build-ok")).unwrap();
        // The tree moves after build, so static-checks reruns the test command.
        std::fs::write(s.top.join("head.dat"), "changed\n").unwrap();
        if other_lines {
            std::fs::write(s.top.join("fail.dat"), "head failure\n").unwrap();
        }
        support::commit(&s.top);
        if let Some(source) = recorded {
            adlc_packs::base_failures::record_known(
                &s.state,
                source,
                "output/base-proof/run-a.log",
                &[adlc_evidence::BaseFailedTest {
                    target: "-p shipping --test passing".into(),
                    name: "lock::free".into(),
                    lines: vec!["base failure".into()],
                }],
            )
            .unwrap();
        }
        let (verdict, trace) = adlc_packs::trace::recording(|| steps::static_checks(&s.ctx()));
        assert!(
            matches!(verdict, Verdict::NotReady { .. }),
            "{name}: {verdict:?}"
        );
        assert_eq!(
            trace
                .causes
                .contains(&adlc_packs::base_failures::BUILD_CAUSE),
            continues,
            "{name}: {:?}",
            trace.causes
        );
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let base_record =
            adlc_packs::base_failures::statement_record(&s.state, "static-checks", &tree);
        let known_record =
            adlc_packs::base_failures::known_statement_record(&s.state, "static-checks", &tree);
        assert_eq!(base_record.is_some(), continues && !known, "{name}");
        assert_eq!(known_record.is_some(), continues && known, "{name}");
        if continues {
            assert!(s.state.join("built.json").exists(), "{name}");
            let Verdict::NotReady { message, next } = verdict else {
                unreachable!()
            };
            assert!(
                message.contains("Each failed test also fails the same way on the run base")
                    || message.contains("Each failed test is a known base failure"),
                "{name}: {message}"
            );
            assert!(
                next.contains("fail the same way on the run base"),
                "{name}: {next}"
            );
        } else {
            let Verdict::NotReady { message, .. } = verdict else {
                unreachable!()
            };
            if name == "a failed test that passes on the base" {
                assert!(
                    message.contains("base verdict is `passes-on-base`"),
                    "{name}: {message}"
                );
            }
            assert!(
                adlc_packs::base_failures::verdict_at(&s.state, &tree)
                    .map(|(verdict, _)| verdict)
                    .as_deref()
                    != Some("same-complete"),
                "{name}: {message}"
            );
        }
    }
}

/// A repeated failure on an unchanged tree at `static-checks` runs only the named failed
/// tests first and uses the same shared run-base rule.
#[cfg(unix)]
fn static_checks_repeat_rows() {
    let command = "./cargo test --offline -p shipping --test passing";
    let s = Scenario::new("static-base-repeat", false, command);
    evidence_repo::write_executable(&s.top.join("cargo"), STATIC_BASE_FAILURE_CARGO, 0o755);
    std::fs::write(s.top.join("fail.dat"), "base failure\n").unwrap();
    std::fs::write(s.top.join("base-fail"), "").unwrap();
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":command,"selection":"configured"},"staticChecks":{"rust/check":"true"}}).to_string(),
    )
    .unwrap();
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    std::fs::write(s.top.join(".git/build-ok"), "").unwrap();
    assert_eq!(steps::prepare_without_test_first(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    std::fs::remove_file(s.top.join(".git/build-ok")).unwrap();
    std::fs::write(s.top.join("head.dat"), "changed\n").unwrap();
    support::commit(&s.top);
    let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
    adlc_packs::failed_tests::save(
        &s.state,
        "static-checks",
        Some(&tree),
        &[adlc_packs::failed_tests::Failed {
            command: command.into(),
            exit: "exit code 101".into(),
            tests: vec!["lock::free".into()],
            targets: Vec::new(),
            tail: String::new(),
        }],
    );
    let (verdict, trace) = adlc_packs::trace::recording(|| steps::static_checks(&s.ctx()));
    assert!(
        matches!(verdict, Verdict::NotReady { .. }),
        "static-checks repeat: {verdict:?}"
    );
    assert!(
        trace
            .causes
            .contains(&adlc_packs::base_failures::BUILD_CAUSE),
        "{:?}",
        trace.causes
    );
    assert!(
        trace.commands.iter().any(|command| command["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("test-failed-first-"))),
        "{:?}",
        trace.commands
    );
    assert!(
        adlc_packs::base_failures::statement_record(&s.state, "static-checks", &tree).is_some()
            || adlc_packs::base_failures::known_statement_record(&s.state, "static-checks", &tree)
                .is_some()
    );
    assert!(adlc_packs::failed_tests::last(&s.state).is_none());
}

/// Rows for the rule that a whole-suite command that failed on a tree does not run again on
/// that tree at the next `done`: ADLC runs only the failed tests, as the retry of `build`
/// says (contract §6, "`build` and `static-checks`: the named failed tests first on a
/// retry"). Each row: name, whether the failure is gone at the retry, whether the retry has a
/// new commit, the whole-suite runs that the fake `cargo` counts, the runs of only the failed
/// tests, and whether the build passes.
#[cfg(unix)]
fn failed_retry_rows() {
    let names = ["outside::tests::first", "outside::tests::second"];
    let cargo = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> .git/cargo-calls\nif [ -f .git/broken ]; then\n{}\nfi\necho 'test outside::tests::first ... ok'\necho 'test result: ok. 2 passed'\nexit 0\n",
        failed_first_body(&names)
    );
    let rows: [(&str, bool, bool, usize, usize, bool); 4] = [
        ("the failure stays", false, false, 1, 3, false),
        ("the failed tests pass", true, false, 1, 3, true),
        ("a new commit clears the entry", true, true, 2, 3, true),
        (
            "a new commit and the failure stays",
            false,
            true,
            2,
            3,
            false,
        ),
    ];
    for (name, fixed, commit, whole, only_failed, passes) in rows {
        let s = Scenario::new(
            &format!("failed-retry-{}", name.replace(' ', "-")),
            false,
            "./cargo test --offline",
        );
        evidence_repo::write_executable(&s.top.join("cargo"), &cargo, 0o755);
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        assert_eq!(
            steps::prepare_without_test_first(&s.ctx()),
            Verdict::Pass,
            "{name}"
        );
        std::fs::write(s.top.join("src/helper.rs"), "pub fn helper() {}\n").unwrap();
        support::commit(&s.top);
        std::fs::write(s.top.join(".git/broken"), "1\n").unwrap();
        assert!(
            matches!(steps::build(&s.ctx()), Verdict::NotReady { .. }),
            "{name}: the first build refuses"
        );
        let counted = || -> (usize, usize) {
            let text = std::fs::read_to_string(s.top.join(".git/cargo-calls")).unwrap_or_default();
            let exact = text.lines().filter(|line| line.contains("--exact")).count();
            (text.lines().count() - exact, exact)
        };
        let (_, first_exact) = counted();
        if fixed {
            std::fs::remove_file(s.top.join(".git/broken")).unwrap();
        }
        if commit {
            std::fs::write(
                s.top.join("src/helper.rs"),
                "pub fn helper() {}\npub fn more() {}\n",
            )
            .unwrap();
            support::commit(&s.top);
        }
        let verdict = steps::build(&s.ctx());
        let (whole_runs, exact_runs) = counted();
        assert_eq!(whole_runs, whole, "{name}: whole-suite runs");
        assert!(
            exact_runs > first_exact && exact_runs <= only_failed,
            "{name}: the retry runs only the failed tests first ({exact_runs} runs)"
        );
        assert_eq!(verdict == Verdict::Pass, passes, "{name}: {verdict:?}");
        let flaky = s.state.join(steps::FLAKY_FILE).exists();
        assert_eq!(flaky, passes && !commit, "{name}: the flaky record");
    }
}

/// Rows for the rule that a test command that timed out on a tree never runs again there with
/// the same command and budget, and that a command whose recorded time does not fit the time
/// left does not start (contract §6, "A test command that timed out on this tree").
#[cfg(unix)]
fn timeout_guard_rows() {
    use adlc_packs::test_overlap;
    const BUDGET: Duration = Duration::from_secs(1500);
    let slow = "#!/bin/sh\nprintf 'x\\n' >> .git/guard-calls\n[ -f .git/guard-now ] && exit 0\ntouch .git/guard-started\nwhile [ ! -f .git/guard-release ]; do :; done\nexit 0\n";
    let calls = |s: &Scenario| -> usize {
        std::fs::read_to_string(s.top.join(".git/guard-calls"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    let ledger = |s: &Scenario| -> Vec<Value> {
        std::fs::read(s.state.join("test-overlap.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|value| value["entries"].as_array().cloned())
            .unwrap_or_default()
    };

    // A timed-out review rerun, then a second done on the same tree: no second run.
    {
        let s = Scenario::new("guard-review-rerun", false, "./check");
        s.script(slow);
        assert_eq!(steps::prepare_without_test_first(&s.ctx()), Verdict::Pass);
        let clock = adlc_base::clock::Manual::new();
        let _clock = clock.install();
        let _advance = support::AdvanceAfter::new(&clock, s.top.join(".git/guard-started"), BUDGET);
        let first = adlc_packs::command::recording_groups_in(&s.state, || {
            steps::review_tests(&s.ctx(), "review", &["./check".to_string()])
        });
        assert!(first.is_err(), "the first review rerun times out");
        std::fs::write(s.top.join(".git/guard-now"), "now\n").unwrap();
        let (second, trace) = adlc_packs::trace::recording(|| {
            adlc_packs::command::recording_groups_in(&s.state, || {
                steps::review_tests(&s.ctx(), "review", &["./check".to_string()])
            })
        });
        let error = second.expect_err("the second review rerun does not start the command");
        assert_eq!(error.cause, Some(steps::TIMED_OUT_CAUSE), "{error}");
        assert!(
            trace.causes.contains(&steps::TIMED_OUT_CAUSE),
            "{:?}",
            trace.causes
        );
        assert_eq!(calls(&s), 1, "the timed-out command ran again");
        let entries = ledger(&s);
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0]["result"], "timeout");
        assert_eq!(entries[0]["step"], "review");
    }

    for name in [
        "first-run",
        "local-second-done-refuses",
        "new-commit-runs-again",
        "larger-budget-runs-again",
        "fit-check-refuses",
        "static-checks-refuses",
    ] {
        let s = Scenario::new(&format!("guard-build-{name}"), false, "./check");
        s.script(slow);
        assert_eq!(
            steps::prepare_without_test_first(&s.ctx()),
            Verdict::Pass,
            "{name}"
        );
        match name {
            "first-run" => {
                std::fs::write(s.top.join(".git/guard-now"), "now\n").unwrap();
                assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{name}");
                assert_eq!(calls(&s), 1, "{name}");
                assert!(
                    ledger(&s).iter().all(|entry| entry["result"] != "timeout"),
                    "{name}"
                );
            }
            "local-second-done-refuses" => {
                let clock = adlc_base::clock::Manual::new();
                let _clock = clock.install();
                let _advance =
                    support::AdvanceAfter::new(&clock, s.top.join(".git/guard-started"), BUDGET);
                let first =
                    adlc_packs::command::recording_groups_in(&s.state, || steps::build(&s.ctx()));
                assert!(
                    matches!(first, Verdict::NotReady { .. }),
                    "{name}: {first:?}"
                );
                std::fs::write(s.top.join(".git/guard-now"), "now\n").unwrap();
                let (second, trace) = adlc_packs::trace::recording(|| {
                    adlc_packs::command::recording_groups_in(&s.state, || steps::build(&s.ctx()))
                });
                let Verdict::NotReady { message, .. } = second else {
                    panic!("{name}: expected a refusal, got {second:?}");
                };
                assert!(
                    trace.causes.contains(&steps::TIMED_OUT_CAUSE),
                    "{name}: {:?}",
                    trace.causes
                );
                assert!(
                    message.contains("did not start it again"),
                    "{name}: {message}"
                );
                assert_eq!(calls(&s), 1, "{name}");
                let entries = ledger(&s);
                assert!(
                    entries
                        .iter()
                        .any(|entry| entry["result"] == "timeout" && entry["step"] == "build"),
                    "{name}: {entries:?}"
                );
            }
            "new-commit-runs-again" => {
                let clock = adlc_base::clock::Manual::new();
                let _clock = clock.install();
                let _advance =
                    support::AdvanceAfter::new(&clock, s.top.join(".git/guard-started"), BUDGET);
                let first =
                    adlc_packs::command::recording_groups_in(&s.state, || steps::build(&s.ctx()));
                assert!(
                    matches!(first, Verdict::NotReady { .. }),
                    "{name}: {first:?}"
                );
                std::fs::write(s.top.join(".git/guard-now"), "now\n").unwrap();
                std::fs::write(s.top.join("src/change.rs"), "pub fn changed() {}\n").unwrap();
                support::commit(&s.top);
                let second =
                    adlc_packs::command::recording_groups_in(&s.state, || steps::build(&s.ctx()));
                assert_eq!(second, Verdict::Pass, "{name}");
                assert_eq!(calls(&s), 2, "{name}");
            }
            "larger-budget-runs-again" => {
                assert!(test_overlap::record_timeout(
                    &s.ctx(),
                    "build",
                    "./check",
                    "test",
                    7,
                    Duration::from_secs(10),
                    Duration::from_secs(10),
                ));
                std::fs::write(s.top.join(".git/guard-now"), "now\n").unwrap();
                let second =
                    adlc_packs::command::recording_groups_in(&s.state, || steps::build(&s.ctx()));
                assert_eq!(second, Verdict::Pass, "{name}");
                assert_eq!(calls(&s), 1, "{name}");
            }
            "fit-check-refuses" => {
                std::fs::write(
                    s.state.join(adlc_packs::command::running::TIMES_FILE),
                    json!({"./check": {"ms": 5_000_000, "exit": 0, "at": 1}}).to_string(),
                )
                .unwrap();
                let (verdict, trace) = adlc_packs::trace::recording(|| {
                    adlc_packs::command::recording_groups_in(&s.state, || steps::build(&s.ctx()))
                });
                let Verdict::NotReady { message, .. } = verdict else {
                    panic!("{name}: expected a refusal, got {verdict:?}");
                };
                assert!(
                    trace.causes.contains(&steps::TIMED_OUT_CAUSE),
                    "{name}: {:?}",
                    trace.causes
                );
                assert!(message.contains("only"), "{name}: {message}");
                assert_eq!(calls(&s), 0, "{name}: the over-budget command started");
            }
            "static-checks-refuses" => {
                std::fs::write(s.top.join(".git/guard-now"), "now\n").unwrap();
                assert_eq!(
                    steps::build(&s.ctx()),
                    Verdict::Pass,
                    "{name}: prepare build"
                );
                std::fs::write(s.top.join("src/change.rs"), "pub fn changed() {}\n").unwrap();
                support::commit(&s.top);
                std::fs::remove_file(s.top.join(".git/guard-now")).unwrap();
                let clock = adlc_base::clock::Manual::new();
                let _clock = clock.install();
                let _advance =
                    support::AdvanceAfter::new(&clock, s.top.join(".git/guard-started"), BUDGET);
                let first = adlc_packs::command::recording_groups_in(&s.state, || {
                    steps::static_checks(&s.ctx())
                });
                assert!(
                    matches!(first, Verdict::NotReady { .. }),
                    "{name}: {first:?}"
                );
                std::fs::write(s.top.join(".git/guard-now"), "now\n").unwrap();
                let ran = calls(&s);
                let (verdict, trace) = adlc_packs::trace::recording(|| {
                    adlc_packs::command::recording_groups_in(&s.state, || {
                        steps::static_checks(&s.ctx())
                    })
                });
                let Verdict::NotReady { message, .. } = verdict else {
                    panic!("{name}: expected a refusal, got {verdict:?}");
                };
                assert!(
                    trace.causes.contains(&steps::TIMED_OUT_CAUSE),
                    "{name}: {:?}",
                    trace.causes
                );
                assert!(
                    message.contains("did not start it again"),
                    "{name}: {message}"
                );
                assert_eq!(calls(&s), ran, "{name}: the timed-out command ran again");
                let entries = ledger(&s);
                assert!(
                    entries.iter().any(|entry| {
                        entry["result"] == "timeout" && entry["step"] == "static-checks"
                    }),
                    "{name}: {entries:?}"
                );
            }
            _ => unreachable!(),
        }
    }
}

/// A fake `cargo`, committed at the run base, modelled on a review rerun of a kept related
/// selection. Every target passes, but target `it` fails
/// `adapter_ops::turn_ended_keeps_a_concurrent_claim` with the text of `fail.dat`, when that
/// file exists. With `extra.dat`, `adapter_ops::new_failure` fails too.
#[cfg(unix)]
const KEPT_SELECTION_CARGO: &str = r#"#!/bin/sh
pass() { printf '%s\n' 'running 1 test' 'test lock::held ... ok' '' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s'; exit 0; }
case "$*" in *'--test it'*) ;; *) pass ;; esac
[ -f fail.dat ] || pass
n=1
[ -f extra.dat ] && n=2
printf '%s\n' "running $((n + 1)) tests" 'test adapter_ops::other ... ok' 'test adapter_ops::turn_ended_keeps_a_concurrent_claim ... FAILED'
[ -f extra.dat ] && printf '%s\n' 'test adapter_ops::new_failure ... FAILED'
printf '%s\n' '' 'failures:' ''
[ -f extra.dat ] && printf '%s\n' '---- adapter_ops::new_failure stdout ----' "thread 'adapter_ops::new_failure' ($$) panicked at tests/it/adapter_ops.rs:10:9:" 'a new failure' ''
printf '%s\n' '---- adapter_ops::turn_ended_keeps_a_concurrent_claim stdout ----' "thread 'adapter_ops::turn_ended_keeps_a_concurrent_claim' ($$) panicked at tests/it/adapter_ops.rs:2898:9:" "$(cat fail.dat)" '' '' 'failures:'
[ -f extra.dat ] && printf '%s\n' '    adapter_ops::new_failure'
printf '%s\n' '    adapter_ops::turn_ended_keeps_a_concurrent_claim' '' "test result: FAILED. 1 passed; $n failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.50s" '' 'error: test failed, to rerun pass `-p shipping --test it`'
exit 101
"#;

/// The review rerun rows of the table of
/// `a_build_that_fails_only_in_tests_that_fail_the_same_way_on_the_base_is_recorded`.
#[cfg(unix)]
fn kept_selection_rerun_rows() {
    use adlc_packs::related_plan::PlannedCommand;
    let pipe = "called `Result::unwrap()` on an `Err` value: Os { code: 32, kind: BrokenPipe, message: \"Broken pipe\" }";
    // (case, fail.dat at the base, the change's files, the kept commands, verified)
    type Row<'a> = (
        &'a str,
        Option<&'a str>,
        &'a [(&'a str, &'a str)],
        &'a [&'a str],
        bool,
    );
    let broad: &[&str] = &[
        "./cargo test --offline -p shipping --test passing",
        "./cargo test --offline -p shipping --test it",
    ];
    let filtered: &[&str] = &["./cargo test --offline -p shipping --test it -- adapter_ops::"];
    let fix: &[(&str, &str)] = &[("src/flaky.rs", "// Synthetic fix.\n")];
    let rows: [Row; 4] = [
        ("the whole target, as kept", Some(pipe), fix, broad, true),
        (
            "the target with a name filter",
            Some(pipe),
            fix,
            filtered,
            true,
        ),
        (
            "a base that passes",
            None,
            &[("fail.dat", pipe)],
            broad,
            false,
        ),
        (
            "one more failure on the head only",
            Some(pipe),
            &[("extra.dat", "")],
            broad,
            false,
        ),
    ];
    for (name, base, change, commands, verified) in rows {
        let s = Scenario::new(
            &format!("kept-on-base-{}", name.replace(' ', "-")),
            false,
            "./cargo test --offline",
        );
        evidence_repo::write_executable(&s.top.join("cargo"), KEPT_SELECTION_CARGO, 0o755);
        if let Some(text) = base {
            std::fs::write(s.top.join("fail.dat"), format!("{text}\n")).unwrap();
        }
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        for (path, text) in change {
            std::fs::write(s.top.join(path), text).unwrap();
        }
        support::commit(&s.top);
        assert_eq!(
            steps::prepare_without_test_first(&s.ctx()),
            Verdict::Pass,
            "{name}"
        );
        let selection = adlc_packs::related_selection::Reuse {
            tree: support::git(&s.top, &["rev-parse", "HEAD^{tree}"]),
            source: "agent".into(),
            commands: commands
                .iter()
                .map(|command| PlannedCommand {
                    command: (*command).into(),
                    reason: "Kept from build".into(),
                    tests: Vec::new(),
                })
                .collect(),
            extended: Vec::new(),
            carried: Vec::new(),
            selected_again: false,
            binary_changed: None,
        };
        let (result, trace) = adlc_packs::trace::recording(|| {
            steps::review_selected_tests(&s.ctx(), "review", &selection)
        });
        // The rerun still fails; only the cause tells ADLC that the fix did not cause it.
        let error = result.expect_err(name);
        assert_eq!(
            error.cause == Some(adlc_packs::base_failures::REVIEW_CAUSE),
            verified,
            "{name}: {error:?}"
        );
        assert_eq!(
            trace
                .causes
                .contains(&adlc_packs::base_failures::REVIEW_CAUSE),
            verified,
            "{name}"
        );
        assert!(
            error
                .message
                .contains("adapter_ops::turn_ended_keeps_a_concurrent_claim"),
            "{name}: {}",
            error.message
        );
    }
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
    assert_eq!(rerun.command, "./cargo test -p shipping");
    assert_eq!(rerun.failed, ["lock::tests::free"]);
    // The whole command runs once more with fewer test threads.
    assert_eq!(
        rerun.rerun,
        format!(
            "./cargo test -p shipping -p shipping --lib -- --exact lock::tests::free && ./cargo test -p shipping -- --test-threads={}",
            adlc_packs::test_targets::fewer_test_threads()
        )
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
        "(`./cargo test -p shipping -p shipping --lib -- --exact lock::tests::free`), failed too, so this is a real failure",
        "The failed tests `lock::tests::free` are tests that this run did not write or change.",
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
fn a_failed_unit_test_that_the_run_wrote_or_changed_is_never_rerun() {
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
    assert!(!message.contains("did not write or change"), "{message}");
    assert!(!s.state.join("output/build/test-rerun.log").exists());
    let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
    let record = adlc_packs::test_failure::last(&s.state, &tree).unwrap();
    assert_eq!(record.tests.frozen, ["new_mod::tests::missing"]);
    assert_eq!(record.tests.changed, ["flaky::tests::mine"]);
    assert!(record.any_frozen() && !record.only_untouched());
}

/// Regression for #2448: a changed standalone test module is distinguished from an unchanged
/// failing module even with git-ignored dependency symlinks present, while outside symlinks,
/// tracked dependency files and shared helpers remain unclassified; safely identifiable
/// failures in a filtered Cargo command of a related-test plan rerun alone and then whole.
#[cfg(unix)]
#[test]
fn a_filtered_related_test_command_with_ignored_dependency_symlinks_classifies_and_reruns_safely() {
    use adlc_packs::related_plan::{Plan, PlannedCommand, PlannedTest};

    enum Case {
        FlakyPass,
        AlonePassWholeFail,
        RealFailure,
        OwnModuleFailure,
        OutsideSymlink,
        TrackedDepSymlink,
        SharedHelper,
    }
    let rows = [
        ("flaky-pass", Case::FlakyPass),
        ("alone-pass-whole-fail", Case::AlonePassWholeFail),
        ("real-failure", Case::RealFailure),
        ("own-module-failure", Case::OwnModuleFailure),
        ("outside-symlink", Case::OutsideSymlink),
        ("tracked-dep-symlink", Case::TrackedDepSymlink),
        ("shared-helper", Case::SharedHelper),
    ];
    for (label, case) in rows {
        let s = Scenario::new(&format!("filtered-symlink-{label}"), true, "./cargo test");
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({
                "test": {"command": "./cargo test"},
                "staticChecks": {"rust/check": "true"}
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(s.top.join(".gitignore"), "/target\nnode_modules/\n").unwrap();
        std::fs::create_dir_all(s.top.join("tests/it")).unwrap();
        std::fs::write(
            s.top.join("tests/it/main.rs"),
            "mod foo;\nmod sibling;\nmod support;\n",
        )
        .unwrap();
        std::fs::write(s.top.join("tests/it/foo.rs"), "#[test]\nfn case_one() {}\n").unwrap();
        std::fs::write(
            s.top.join("tests/it/sibling.rs"),
            "#[test]\nfn broken() {}\n",
        )
        .unwrap();
        std::fs::write(
            s.top.join("tests/it/support.rs"),
            "pub fn helper() -> u32 { 1 }\n",
        )
        .unwrap();
        if matches!(case, Case::TrackedDepSymlink) {
            std::fs::create_dir_all(s.top.join("node_modules/pkg")).unwrap();
            std::fs::write(s.top.join("node_modules/pkg/index.js"), "1\n").unwrap();
            support::git(&s.top, &["add", "-f", "--", "node_modules/pkg/index.js"]);
        }
        // Fake cargo: logs each invocation, fails on the first filtered run, then follows
        // `.git/alone-mode` for `-- --exact` and `.git/whole-mode` for the second full run.
        evidence_repo::write_executable(
            &s.top.join("cargo"),
            r#"#!/bin/sh
printf '%s\n' "$*" >> .git/cargo-runs
fail_test=$(cat .git/fail-test)
case "$*" in
  *"-- --exact"*)
    if [ "$(cat .git/alone-mode)" = "pass" ]; then
      printf 'running 1 test\ntest %s ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n' "$fail_test"
      exit 0
    fi
    printf 'running 1 test\n\nfailures:\n\n---- %s stdout ----\nstill failed alone\n\nfailures:\n    %s\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n\nerror: test failed, to rerun pass `-p shipping --test it`\n' "$fail_test" "$fail_test"
    exit 101
    ;;
esac
if [ -f .git/ran-once ] && [ "$(cat .git/whole-mode)" = "pass" ]; then
  printf 'running 2 tests\ntest foo::case_one ... ok\ntest sibling::broken ... ok\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n'
  exit 0
fi
: > .git/ran-once
printf 'running 2 tests\ntest foo::case_one ... ok\n\nfailures:\n\n---- %s stdout ----\nfirst failure\n\nfailures:\n    %s\n\ntest result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n\nerror: test failed, to rerun pass `-p shipping --test it`\n' "$fail_test" "$fail_test"
exit 101
"#,
            0o755,
        );
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        // Add an ignored dependency directory containing symlinks (as pnpm/npm installs).
        std::fs::create_dir_all(s.top.join("node_modules/.bin")).unwrap();
        std::fs::create_dir_all(s.top.join("node_modules/dep")).unwrap();
        std::fs::write(s.top.join("node_modules/dep/tool.js"), "// dep\n").unwrap();
        std::os::unix::fs::symlink("../dep/tool.js", s.top.join("node_modules/.bin/tool")).unwrap();
        if matches!(case, Case::OutsideSymlink) {
            std::os::unix::fs::symlink("src/lib.rs", s.top.join("linked.rs")).unwrap();
        }
        // Change the standalone module `tests/it/foo.rs` (or a shared helper).
        if matches!(case, Case::SharedHelper) {
            std::fs::write(
                s.top.join("tests/it/support.rs"),
                "#[macro_export]\nmacro_rules! m { () => {} }\npub fn helper() -> u32 { 2 }\n",
            )
            .unwrap();
        } else {
            std::fs::write(
                s.top.join("tests/it/foo.rs"),
                "#[test]\nfn case_one() { assert_eq!(1, 1); }\n",
            )
            .unwrap();
        }
        support::commit(&s.top);
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let fail_test = match case {
            Case::OwnModuleFailure => "foo::case_one",
            _ => "sibling::broken",
        };
        let alone_mode = match case {
            Case::RealFailure => "fail",
            _ => "pass",
        };
        let whole_mode = match case {
            Case::FlakyPass => "pass",
            _ => "fail",
        };
        std::fs::write(s.top.join(".git/fail-test"), fail_test).unwrap();
        std::fs::write(s.top.join(".git/alone-mode"), alone_mode).unwrap();
        std::fs::write(s.top.join(".git/whole-mode"), whole_mode).unwrap();
        let filter = if matches!(case, Case::OwnModuleFailure) {
            "foo::"
        } else {
            "sibling::"
        };
        let cmd = format!("./cargo test --offline -p shipping --test it -- {filter}");
        let changed_test_path = if matches!(case, Case::SharedHelper) {
            "tests/it/support.rs"
        } else {
            "tests/it/foo.rs"
        };
        let plan = Plan {
            tree: tree.clone(),
            commands: vec![PlannedCommand {
                command: cmd.clone(),
                reason: "Related integration module".into(),
                tests: vec![PlannedTest {
                    path: changed_test_path.into(),
                    name: None,
                }],
            }],
            uncertainty: None,
        };
        let verdict = steps::build_selected(&s.ctx(), &plan);
        let runs: Vec<String> = std::fs::read_to_string(s.top.join(".git/cargo-runs"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect();
        match case {
            Case::FlakyPass => {
                assert_eq!(verdict, Verdict::Pass, "{label}: {runs:?}");
                assert_eq!(
                    runs.len(),
                    3,
                    "{label}: expected first, alone, whole: {runs:?}"
                );
                assert!(
                    runs[1].contains("-- --exact sibling::broken"),
                    "{label}: {runs:?}"
                );
                let bytes = steps::statement_flaky(&s.state, "build", &tree)
                    .unwrap()
                    .expect("flaky record saved");
                let flaky: adlc_evidence::FlakyEvidence = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(flaky.reruns.len(), 1, "{label}: {flaky:?}");
                assert_eq!(flaky.reruns[0].failed, ["sibling::broken"]);
                assert!(
                    flaky.reruns[0].first_log.contains("first failure"),
                    "{label}: {:?}",
                    flaky.reruns[0].first_log
                );
                assert!(
                    flaky.reruns[0]
                        .rerun
                        .contains("-- --exact sibling::broken && "),
                    "{label}: {:?}",
                    flaky.reruns[0].rerun
                );
            }
            Case::AlonePassWholeFail => {
                let msg = refusal(verdict, "whole test command failed");
                assert!(msg.contains("first failure"), "{label}: {msg}");
                assert!(!s.state.join(steps::FLAKY_FILE).exists(), "{label}");
                assert_eq!(runs.len(), 3, "{label}: {runs:?}");
            }
            Case::RealFailure => {
                let msg = refusal(verdict, "failed too, so this is a real failure");
                assert!(msg.contains("first failure"), "{label}: {msg}");
                assert!(msg.contains("still failed alone"), "{label}: {msg}");
                assert_eq!(runs.len(), 2, "{label}: {runs:?}");
                let record = adlc_packs::test_failure::last(&s.state, &tree).unwrap();
                assert!(record.unclassified.is_empty(), "{label}: {record:?}");
                assert_eq!(
                    record.tests.untouched,
                    ["sibling::broken"],
                    "{label}: {record:?}"
                );
                assert!(record.only_untouched(), "{label}: {record:?}");
            }
            Case::OwnModuleFailure => {
                let msg = refusal(verdict, "failed with exit code 101");
                assert!(!msg.contains("real failure"), "{label}: {msg}");
                assert_eq!(
                    runs.len(),
                    1,
                    "{label}: own module must never rerun: {runs:?}"
                );
                let record = adlc_packs::test_failure::last(&s.state, &tree).unwrap();
                assert!(record.unclassified.is_empty(), "{label}: {record:?}");
                assert_eq!(
                    record.tests.frozen,
                    ["foo::case_one"],
                    "{label}: {record:?}"
                );
                assert!(!record.only_untouched(), "{label}: {record:?}");
            }
            Case::OutsideSymlink | Case::TrackedDepSymlink | Case::SharedHelper => {
                let msg = refusal(verdict, "failed with exit code 101");
                assert!(
                    msg.contains("cannot tell which failed tests are outside the change"),
                    "{label}: {msg}"
                );
                assert_eq!(
                    runs.len(),
                    1,
                    "{label}: unclassified must never rerun: {runs:?}"
                );
                let record = adlc_packs::test_failure::last(&s.state, &tree).unwrap();
                assert!(!record.unclassified.is_empty(), "{label}: {record:?}");
            }
        }
    }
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
    support::commit_config(&s.top);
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

    // Without the protected file, the test and its plain data pass.
    std::fs::remove_file(s.top.join("testdata/schema/rows.jsonl")).unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
}

/// With `test.files`, `test-first` takes a new file that a repository glob names as its test,
/// and `build` treats it as a frozen test. Without the key, the file is no test (contract §6,
/// "Repository test files").
#[test]
fn repository_test_globs_make_a_new_file_a_test() {
    for files in [Some(json!(["**/*_test.ts"])), None] {
        let label = format!("repository-test-files-{}", files.is_some());
        let s = Scenario::new(&label, true, &support::file_check("missing-test"));
        let mut test =
            json!({"command":support::file_check("missing-test"),"selection":"configured"});
        if let Some(files) = &files {
            test["files"] = files.clone();
        }
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({"test":test}).to_string(),
        )
        .unwrap();
        // A Deno repository: the TypeScript pack steps aside.
        std::fs::write(s.top.join("deno.json"), "{}\n").unwrap();
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        assert_eq!(
            steps::test_data_globs(&s.top, &s.state).contains(&"**/*_test.ts".to_owned()),
            files.is_some(),
            "{label}"
        );
        std::fs::write(
            s.top.join("src/math_test.ts"),
            "Deno.test(\"adds\", () => {\n  throw new Error(\"missing\");\n});\n",
        )
        .unwrap();
        let verdict = steps::test_first(&s.ctx());
        if files.is_none() {
            refusal(verdict, "No test file changed");
            continue;
        }
        assert_eq!(verdict, Verdict::Pass, "{label}");
        support::commit(&s.top);
        let mut ctx = s.ctx();
        ctx.frozen_at = Some(support::git(&s.top, &["rev-parse", "HEAD"]));
        std::fs::write(s.top.join("missing-test"), "").unwrap();
        support::commit(&s.top);
        assert_eq!(steps::build(&ctx), Verdict::Pass, "{label}");
        // ADLC cannot read the results of the repository's runner, so build records the
        // frozen test as unproven.
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let unproven: Value = serde_json::from_slice(
            &steps::statement_unproven(&s.state, "build", &tree)
                .unwrap()
                .unwrap_or_else(|| panic!("{label}: no unproven tests")),
        )
        .unwrap();
        assert_eq!(unproven["files"], json!(["src/math_test.ts"]), "{unproven}");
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

/// Commits the scenario as the approved plan and logs its plan commit.
#[cfg(unix)]
fn approve_at_head(s: &Scenario) {
    support::commit(&s.top);
    let plan = support::git(&s.top, &["rev-parse", "HEAD"]);
    std::fs::write(
        s.state.join("log.jsonl"),
        format!("{}\n", json!({"event":"plan-approved","planCommit":plan})),
    )
    .unwrap();
}

#[cfg(unix)]
#[test]
fn build_runs_checks_that_changed_after_approval_and_lists_them_for_review() {
    let script = "#!/bin/sh\nprintf 'ran\\n' >> .git/check-runs\n";
    let write_script = |s: &Scenario, path: &str| {
        let path = s.top.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        evidence_repo::write_executable(&path, script, 0o755);
    };
    type Change = fn(&Scenario);
    let cases: [(&str, &str, Change, &str); 4] = [
        (
            "changed-command",
            "./scripts/check.sh",
            |s| s.spec("./scripts/check.sh", "true"),
            "Check 2 changed after the owner approved the plan. The approved check is `git --version`.",
        ),
        (
            "changed-script",
            "./scripts/check.sh",
            |s| {
                let path = s.top.join("scripts/check.sh");
                let text = std::fs::read_to_string(&path).unwrap();
                std::fs::write(path, text + "true\n").unwrap();
            },
            "Check 1 runs `scripts/check.sh`, which changed after the owner approved the plan.",
        ),
        (
            "removed-script",
            "./scripts/check.sh",
            |s| {
                s.spec("true", "git --version");
                std::fs::remove_file(s.top.join("scripts/check.sh")).unwrap();
            },
            "Check 1 changed after the owner approved the plan.",
        ),
        (
            "added-script",
            "./scripts/new.sh",
            |s| {
                let path = s.top.join("scripts/new.sh");
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                evidence_repo::write_executable(
                    &path,
                    "#!/bin/sh\nprintf 'ran\\n' >> .git/check-runs\n",
                    0o755,
                );
            },
            "Check 1 runs `scripts/new.sh`, which was added after the owner approved the plan.",
        ),
    ];
    for (label, check, change, line) in cases {
        let s = Scenario::new(label, false, "git --version");
        if check == "./scripts/check.sh" {
            write_script(&s, "scripts/check.sh");
        }
        s.spec(check, "git --version");
        approve_at_head(&s);
        assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass, "{label}");
        change(&s);
        let lines = steps::checks_changed_after_approval(&s.ctx()).unwrap();
        assert!(lines.iter().any(|l| l.contains(line)), "{label}: {lines:?}");
        // The owner sentence starts with the same words and leaves out the review's note.
        let since = steps::checks_since_approval(&s.ctx()).unwrap().unwrap();
        assert_eq!(since.review, lines, "{label}");
        assert!(
            since
                .changed
                .iter()
                .any(|c| c.owner.starts_with(line) && !c.owner.contains("The review sees")),
            "{label}: {since:?}"
        );
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{label}");
        if label != "removed-script" {
            assert_eq!(
                std::fs::read_to_string(s.top.join(".git/check-runs")).unwrap(),
                "ran\n",
                "{label}: build runs the check as it is now"
            );
        }
    }
}
