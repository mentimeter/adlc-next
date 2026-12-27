//! One stub agent walks each step table, one row per table sequence. ADLC commits to the run
//! branch while the agent works: it records the run after a step that left a foldable run file,
//! and it updates the run fields in `ticket.json`. The walk fails when a step refuses because of
//! a path or a commit that ADLC wrote.

use crate::support;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The commit subjects that ADLC writes during a run.
const ADLC_SUBJECTS: [&str; 4] = [
    adlc_core::run_record::COMMIT_MESSAGE,
    adlc_core::run_record::RESTORE_MESSAGE,
    "chore(plan): update run fields",
    "chore(adlc): record review answers",
];

/// The `commit.subjectPattern` of the rows with a pattern. It accepts no `chore(...)` subject.
const SUBJECT_PATTERN: &str = "^(feat|fix|test|docs): ";

/// A subject that the repository pattern of the `subject pattern` row accepts.
const AGENT_SUBJECT: &str = "test: walk the step";

struct Row {
    /// Shown in each failure.
    name: &'static str,
    /// The steps that the walk must see open, in order. The walk ends after `done` of the last.
    steps: &'static [&'static str],
    /// The steps that must open after a record commit of ADLC: the log of the run holds a
    /// written `run-record` for the step before each of them. The walk is not empty without it.
    recorded_before: &'static [&'static str],
    /// Sends one more `done` after the last step: a finished run must not refuse it because of
    /// what ADLC wrote at the finish.
    after_finish: bool,
    /// Builds the repository and the process, and walks the row. Returns the failures.
    run: fn(&Row) -> Vec<String>,
}

const ROWS: &[Row] = &[
    Row {
        name: "stubs",
        steps: &["stub-one", "stub-two", "stub-three"],
        recorded_before: &[],
        after_finish: false,
        run: walk_stubs,
    },
    Row {
        name: "build-steps",
        steps: &["test-first", "build", "static-checks", "mutation"],
        recorded_before: &["build", "static-checks", "mutation"],
        after_finish: false,
        run: |row| walk_build_steps(row, None),
    },
    Row {
        name: "planning",
        steps: &[
            "plan",
            "questions",
            "plan-approval",
            "test-first",
            "build",
            "static-checks",
            "mutation",
        ],
        recorded_before: &["test-first", "build", "static-checks", "mutation"],
        after_finish: false,
        run: |row| walk_planning(row, None),
    },
    Row {
        name: "planning, subject pattern",
        steps: &[
            "plan",
            "questions",
            "plan-approval",
            "test-first",
            "build",
            "static-checks",
            "mutation",
        ],
        recorded_before: &["test-first", "build", "static-checks", "mutation"],
        after_finish: false,
        run: |row| walk_planning(row, Some(SUBJECT_PATTERN)),
    },
    Row {
        name: "signals-fixture",
        steps: &["minimal"],
        recorded_before: &[],
        after_finish: true,
        run: |row| walk_docs(row, "signals-fixture", None),
    },
    Row {
        name: "builtin, quick docs change",
        steps: &["minimal", "static-checks"],
        recorded_before: &["static-checks"],
        after_finish: true,
        run: |row| walk_docs(row, "builtin", None),
    },
    Row {
        name: "builtin, quick docs change, subject pattern",
        steps: &["minimal", "static-checks"],
        recorded_before: &["static-checks"],
        after_finish: true,
        run: |row| walk_docs(row, "builtin", Some(SUBJECT_PATTERN)),
    },
    Row {
        name: "build-steps, subject pattern",
        steps: &["test-first", "build", "static-checks", "mutation"],
        recorded_before: &["build", "static-checks", "mutation"],
        after_finish: false,
        run: |row| walk_build_steps(row, Some(SUBJECT_PATTERN)),
    },
];

/// Sends one request to `serve` and gives the reply.
type Ask<'a> = Box<dyn FnMut(&str, Value) -> Value + 'a>;

/// A walk of one row: the process, the repository and what ADLC wrote so far.
struct Walk<'a> {
    row: &'a Row,
    top: PathBuf,
    run: String,
    ask: Ask<'a>,
    head: String,
    /// Full commit ids, short ids and paths of the commits that ADLC wrote.
    wrote: BTreeSet<String>,
    seen: Vec<String>,
}

impl<'a> Walk<'a> {
    fn new(
        row: &'a Row,
        top: &Path,
        run: &str,
        first: &str,
        ask: impl FnMut(&str, Value) -> Value + 'a,
    ) -> Self {
        let mut walk = Self {
            row,
            top: top.to_path_buf(),
            run: run.into(),
            ask: Box::new(ask),
            head: support::git(top, &["rev-parse", "HEAD"]),
            wrote: BTreeSet::new(),
            seen: vec![first.into()],
        };
        walk.note_commits();
        walk
    }

    fn fail(&self, what: impl std::fmt::Display) -> String {
        format!("{}: {what}", self.row.name)
    }

    /// The commits since the last reply. The ones that ADLC wrote add their ids and paths.
    fn note_commits(&mut self) {
        let range = format!("{}..HEAD", self.head);
        let log = support::git(&self.top, &["log", "--format=%H%x00%s", &range]);
        for line in log.lines() {
            let Some((id, subject)) = line.split_once('\0') else {
                continue;
            };
            if !ADLC_SUBJECTS.contains(&subject) {
                continue;
            }
            self.wrote.insert(id.to_owned());
            self.wrote
                .insert(support::git(&self.top, &["rev-parse", "--short", id]));
            let paths = support::git(
                &self.top,
                &["diff-tree", "--no-commit-id", "-r", "--name-only", id],
            );
            self.wrote.extend(paths.lines().map(str::to_owned));
        }
        self.head = support::git(&self.top, &["rev-parse", "HEAD"]);
    }

    /// Sends `done`. A refusal ends the walk, and the failure says whether it names a path or a
    /// commit that ADLC wrote.
    fn done(&mut self) -> Result<Value, String> {
        let reply = (self.ask)("done", json!({}));
        self.note_commits();
        if reply["ok"] == false {
            let named: Vec<&String> = self
                .wrote
                .iter()
                .filter(|written| {
                    ["message", "next"]
                        .iter()
                        .any(|part| reply["refusal"][part].as_str().unwrap().contains(*written))
                })
                .collect();
            let cause = if named.is_empty() {
                "a refusal of the stub agent's own work".to_owned()
            } else {
                format!("a refusal because of what ADLC wrote, {named:?}")
            };
            return Err(self.fail(format!(
                "{} refused `done`: {cause}: {reply}",
                self.seen.last().unwrap()
            )));
        }
        if let Some(step) = reply["step"].as_str() {
            self.seen.push(step.to_owned());
        }
        Ok(reply)
    }

    /// Does the work of each step of the row with `act`, then sends `done`. The failures are
    /// the first refusal, a sequence that is not the row's, or a missing record commit.
    fn walk(mut self, mut act: impl FnMut(&Walk, &str)) -> Vec<String> {
        for &step in self.row.steps {
            if self.seen.last().map(String::as_str) != Some(step) {
                return vec![self.fail(format!("expected step {step}, saw {:?}", self.seen))];
            }
            act(&self, step);
            if let Err(failure) = self.done() {
                return vec![failure];
            }
        }
        let mut failures = Vec::new();
        let expected: Vec<&str> = self.row.steps.to_vec();
        let seen: Vec<&str> = self.seen.iter().map(String::as_str).collect();
        if seen[..expected.len()] != expected[..] {
            failures.push(self.fail(format!("expected the steps {expected:?}, saw {seen:?}")));
        }
        failures.extend(self.recorded());
        if self.row.after_finish
            && failures.is_empty()
            && let Err(failure) = self.done()
        {
            failures.push(failure);
        }
        failures
    }

    /// Each step of `recorded_before` opened after a record commit of ADLC for the step before.
    fn recorded(&self) -> Vec<String> {
        let log = std::fs::read_to_string(
            self.top
                .join(".git/adlc-next/runs")
                .join(&self.run)
                .join("log.jsonl"),
        )
        .unwrap();
        let events: Vec<Value> = log
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let mut failures = Vec::new();
        for step in self.row.recorded_before {
            let at = self.row.steps.iter().position(|s| s == step).unwrap();
            let before = self.row.steps[at - 1];
            if !events.iter().any(|event| {
                event["event"] == "run-record"
                    && event["step"] == before
                    && event["outcome"] == "written"
            }) {
                failures.push(self.fail(format!(
                    "no record commit of ADLC under {step}: the log holds no written run-record for {before}"
                )));
            }
        }
        failures
    }
}

/// Writes `files` and commits them as the agent, from the repository root. No files, no
/// commit: an agent has no empty commit to make.
fn commit(top: &Path, files: &[(String, String)]) {
    if files.is_empty() {
        return;
    }
    for (path, text) in files {
        let target = top.join(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, text).unwrap();
    }
    commit_all(top);
}

/// Commits every change as the agent.
fn commit_all(top: &Path) {
    commit_all_with(top, AGENT_SUBJECT);
}

fn commit_all_with(top: &Path, subject: &str) {
    support::git(top, &["add", "--all"]);
    support::git(
        top,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            subject,
        ],
    );
}

/// A run file that ADLC folds into the run record. Its text differs at each step, so each
/// commit changes the file and ADLC has something to record.
fn foldable(walk: &Walk, step: &str) -> (String, String) {
    let folder = adlc_evidence::run_folder::name(&walk.run, None);
    let at = walk.row.steps.iter().position(|s| *s == step).unwrap();
    // The file of `static-checks` is `premortem.json`: an agent commits it there.
    let name = [
        "review-eval-1.json",
        "second-opinion-fixes.json",
        "premortem.json",
    ][at % 3];
    (
        format!(".adlc/changes/{folder}/{name}"),
        json!({"risks":[{"text": format!("A synthetic risk at {step}.")}]}).to_string(),
    )
}

fn walk_stubs(row: &Row) -> Vec<String> {
    let repo = crate::run_documents::Repo::new("walk-stubs");
    let mut serve = repo.serve("stubs");
    let mut sent = 0;
    let mut ask = move |op: &str, extra: Value| {
        sent += 1;
        let mut request = extra;
        request["id"] = json!(sent.to_string());
        request["session"] = json!("walk");
        request["op"] = json!(op);
        serve
            .ask(&request.to_string(), Duration::from_secs(60))
            .unwrap()
    };
    let started = ask("start", json!({"request": "Walk the stub steps"}));
    let run = started["run"].as_str().unwrap().to_owned();
    let first = started["step"].as_str().unwrap().to_owned();
    Walk::new(row, &repo.0, &run, &first, ask).walk(|walk, step| {
        let folder = adlc_evidence::run_folder::name(&walk.run, None);
        commit(
            &walk.top,
            &[(
                format!(".adlc/changes/{folder}/{step}.md"),
                "A synthetic note.\n".into(),
            )],
        );
    })
}

/// The work of the steps `test-first`, `build` and `mutation` on the rust fixture, and a run
/// file that ADLC folds at each step but the last. `spec` also writes the spec of the run.
fn rust_act(walk: &Walk, step: &str, spec: bool) {
    // The last step adds no run file: ADLC would have no later step to record it under.
    let mut files = Vec::new();
    if walk.row.steps.last() != Some(&step) && !PLANNING_STEPS.contains(&step) {
        files.push(foldable(walk, step));
    }
    match step {
        // A test for a mutant that survives, committed on top of the record commit that ADLC
        // made after `static-checks`. An agent commits that file here.
        "mutation" => files.push((
            "tests/more.rs".into(),
            "use shipping::shipping_fee;\n\n#[test]\nfn one_kg_costs() {\n    assert!(shipping_fee(1, false) > 0);\n}\n".into(),
        )),
        "test-first" => {
            files.push((
                "tests/free.rs".into(),
                "use shipping::shipping_fee;\n\n#[test]\nfn zero_weight_is_free() {\n    assert_eq!(shipping_fee(0, false), 0);\n}\n".into(),
            ));
            if spec {
                // The checks of the run's spec: the test command, and a file that exists.
                files.push((
                    format!(
                        ".adlc/changes/{}/spec.md",
                        adlc_evidence::run_folder::name(&walk.run, None)
                    ),
                    format!(
                        "# Shipping\n\n## Intent\nKeep checks core-driven.\n\n## Done when\nTests pass.\nNotes exist.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `cargo test --offline`\nCheck 2: `{}`\n",
                        support::file_check("Cargo.toml")
                    ),
                ));
            }
        }
        "build" => {
            let source = std::fs::read_to_string(walk.top.join("src/lib.rs"))
                .unwrap()
                .replace(
                    "    if weight_kg > 30 {",
                    "    if weight_kg == 0 {\n        return 0;\n    }\n    if weight_kg > 30 {",
                );
            files.push(("src/lib.rs".into(), source));
        }
        _ => {}
    }
    commit(&walk.top, &files);
}

/// The quick path of a docs change: the agent edits `README.md`, and the steps follow. The
/// judge of the signals answers that the change has no behaviour change.
fn walk_docs(row: &Row, table: &'static str, pattern: Option<&str>) -> Vec<String> {
    let top = support::scratch_repo(&format!("walk-docs-{table}-{}", pattern.map_or(0, |_| 1)));
    std::fs::write(top.join("README.md"), "Base docs\n").unwrap();
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    let mut config = json!({"signing": {"mode": "unsigned"}});
    if let Some(pattern) = pattern {
        config["commit"] = json!({"subjectPattern": pattern});
    }
    std::fs::write(top.join(".adlc/config.json"), config.to_string()).unwrap();
    commit_all(&top);
    // The person's settings: hold the pull request, and ask no question at start.
    let settings = top.join(".git/walk-settings.json");
    std::fs::write(
        &settings,
        r#"{"pullRequest":{"hold":true},"worktree":{"mode":"off"},"notify":{"waiting":false}}"#,
    )
    .unwrap();
    let mut serve = adlc_conformance::core::Serve::start_with_env(
        Path::new(support::BIN),
        &top,
        &[
            ("ADLC_NEXT_STEP_TABLE", table),
            ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
        ],
    )
    .unwrap();
    let mut judge = adlc_conformance::core::HarnessJudge::answering([json!({"verdicts": [
        {"signal": "behavior-change", "verdict": "none", "reason": "docs"},
        {"signal": "unclear-request", "verdict": "none", "reason": "clear"}
    ]})]);
    let mut sent = 0;
    let mut ask = move |op: &str, extra: Value| {
        sent += 1;
        let mut request = extra;
        request["id"] = json!(sent.to_string());
        request["session"] = json!("walk");
        request["op"] = json!(op);
        request["request"] = json!("Edit README.md");
        // The judge answers the dispatches of `start` and `done`.
        if matches!(op, "start" | "done") {
            return judge.ask(&mut serve, request, Duration::from_secs(90));
        }
        serve
            .ask(&request.to_string(), Duration::from_secs(90))
            .unwrap()
    };
    let started = ask("start", json!({}));
    let run = started["run"].as_str().unwrap().to_owned();
    let first = started["step"].as_str().unwrap().to_owned();
    Walk::new(row, &top, &run, &first, ask).walk(|walk, step| {
        let mut files = Vec::new();
        if step == "minimal" {
            files.push(("README.md".into(), "Updated docs\n".to_owned()));
        }
        if walk.row.steps.last() != Some(&step) {
            files.push(foldable(walk, step));
        }
        commit(&walk.top, &files);
    })
}

/// The steps whose `done` folds nothing, or that hold the plan.
const PLANNING_STEPS: [&str; 2] = ["plan", "questions"];

fn walk_build_steps(row: &Row, pattern: Option<&str>) -> Vec<String> {
    let mut config = json!({
        "test": {"command": "cargo test --offline"},
        "mutation": {"mode": "on"},
    });
    if let Some(pattern) = pattern {
        config["commit"] = json!({"subjectPattern": pattern});
    }
    let config = config.to_string();
    let mut s = crate::scenario::Scenario::with_files(
        &format!("walk-{}", pattern.map_or("build", |_| "build-pattern")),
        true,
        "",
        &[(".adlc/config.json", &config)],
    );
    let (top, run) = (s.top.clone(), s.run.clone());
    Walk::new(row, &top, &run, "test-first", |op, extra| s.ask(op, extra))
        .walk(|walk, step| rust_act(walk, step, true))
}

/// The planning table on the rust fixture: the agent writes the plan, the person approves it,
/// and the build steps follow.
fn walk_planning(row: &Row, pattern: Option<&str>) -> Vec<String> {
    let top = support::scratch_repo(&format!("walk-planning-{}", pattern.map_or(0, |_| 1)));
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/packs/rust/test-repo");
    for file in ["Cargo.toml", "Cargo.lock", "src/lib.rs", "tests/passing.rs"] {
        let target = top.join(file);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        // Checkout may use CRLF. Keep scratch edits on LF.
        let text = std::fs::read_to_string(source.join(file))
            .unwrap()
            .replace("\r\n", "\n");
        std::fs::write(target, text).unwrap();
    }
    std::fs::write(top.join(".gitignore"), "/target\n").unwrap();
    let mut config = json!({
        "signing": {"mode": "unsigned"},
        "test": {"command": "cargo test --offline"},
        "mutation": {"mode": "on"},
    });
    if let Some(pattern) = pattern {
        config["commit"] = json!({"subjectPattern": pattern});
    }
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    std::fs::write(top.join(".adlc/config.json"), config.to_string()).unwrap();
    support::git(&top, &["add", "."]);
    support::git(
        &top,
        &[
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
    );
    let target = adlc_conformance::target_scratch!("walk-planning-target");
    let mut serve = adlc_conformance::core::Serve::start_with_env(
        Path::new(support::BIN),
        &top,
        &[
            ("ADLC_NEXT_STEP_TABLE", "planning"),
            ("CARGO_TARGET_DIR", target.path.to_str().unwrap()),
        ],
    )
    .unwrap();
    let mut sent = 0;
    let mut ask = move |op: &str, extra: Value| {
        sent += 1;
        let mut request = extra;
        request["id"] = json!(sent.to_string());
        request["session"] = json!("walk");
        request["op"] = json!(op);
        request["request"] = json!("Make zero-weight shipping free");
        serve
            .ask(&request.to_string(), Duration::from_secs(90))
            .unwrap()
    };
    let started = ask("start", json!({}));
    let run = started["run"].as_str().unwrap().to_owned();
    let first = started["step"].as_str().unwrap().to_owned();
    Walk::new(row, &top, &run, &first, ask).walk(|walk, step| match step {
        "plan" => {
            support::planning::write_plan(&walk.top, &walk.run);
            let folder = support::planning::folder(&walk.top, &walk.run);
            // Checks that narrow the test command, as the plan check demands.
            std::fs::write(
                walk.top.join(format!(".adlc/changes/{folder}/spec.md")),
                support::planning::SPEC
                    .replace(
                        "Check 1: `cargo test`",
                        "Check 1: `cargo test --offline --test free zero_weight_is_free`",
                    )
                    .replace(
                        "Check 2: `EMPTY_INPUT=1 cargo test`",
                        &format!("Check 2: `{}`", support::file_check("Cargo.toml")),
                    ),
            )
            .unwrap();
            commit_all_with(
                &walk.top,
                if pattern.is_none() {
                    "chore(plan): walk the step"
                } else {
                    AGENT_SUBJECT
                },
            );
        }
        "questions" => {}
        "plan-approval" => {
            support::signing::approve_signal_plan(&walk.top, &walk.run);
            let files = [foldable(walk, step)];
            commit(&walk.top, &files);
        }
        _ => rust_act(walk, step, false),
    })
}

#[test]
fn no_step_refuses_what_adlc_wrote() {
    let failures: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = ROWS
            .iter()
            .map(|row| scope.spawn(|| (row.run)(row)))
            .collect();
        handles
            .into_iter()
            .zip(ROWS)
            .flat_map(|(handle, row)| {
                handle
                    .join()
                    .unwrap_or_else(|_| vec![format!("{}: the walk panicked", row.name)])
            })
            .collect()
    });
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
