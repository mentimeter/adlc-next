use crate::support;
use adlc_conformance::core::{HarnessJudge, Serve};
use adlc_conformance::model_stub::Stub;
use adlc_core::engine::FLAIL_LIMIT;
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

struct Fixture {
    repo: PathBuf,
    run: String,
    serve: Serve,
    _stub: Stub,
    /// The harness judge subagent: `start` and `done` answer its dispatches from this queue.
    judge: HarnessJudge,
    // Keep the guard last so its dependents drop first.
    _scratch: adlc_conformance::fixture::Scratch,
}
impl Fixture {
    fn new(label: &str) -> Self {
        Self::setup(label, false, false, false)
    }
    fn setup(label: &str, rust: bool, generated: bool, mutation_generated: bool) -> Self {
        let scratch = support::scratch_repo(label);
        let repo = scratch.path.clone();
        if rust {
            let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../conformance/packs/rust/test-repo");
            for file in ["Cargo.toml", "Cargo.lock", "src/lib.rs"] {
                let dest = repo.join(file);
                std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
                std::fs::copy(source.join(file), dest).unwrap();
            }
            std::fs::write(repo.join(".gitignore"), "/target/\n").unwrap();
        }
        if generated {
            support::write_executable(
                &repo.join("make-dirt"),
                &format!(
                    "#!/bin/sh\nprintf generated > '{}'\nexit 1\n",
                    repo.join("generated.txt").display()
                ),
                0o755,
            );
        }
        if mutation_generated {
            support::write_executable(
                &repo.join("test-wrapper"),
                &format!(
                    "#!/bin/sh\nif [ -f '{}' ]; then printf generated > '{}'; fi\nexec cargo test --offline --test new\n",
                    repo.join(".git/generate-mutation").display(),
                    repo.join("generated.txt").display()
                ),
                0o755,
            );
        }
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        std::fs::write(
            repo.join(".adlc/config.json"),
            if generated { r#"{"signing":{"mode":"unsigned"},"test":{"command":"./make-dirt"}}"# } else if mutation_generated { r#"{"signing":{"mode":"unsigned"},"test":{"command":"./test-wrapper"},"mutation":{"mode":"on"}}"# } else if rust { r#"{"signing":{"mode":"unsigned"},"test":{"command":"cargo test --offline --test new"}}"# } else { r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"# },
        )
        .unwrap();
        std::fs::write(repo.join("outside.txt"), "original\n").unwrap();
        support::planning::commit(&repo, ".");
        let verdict = json!({"verdicts":[
            {"signal":"behavior-change","verdict":"add","reason":"Synthetic behavior change"},
            {"signal":"unclear-request","verdict":"none","reason":"Synthetic request is clear"}
        ]});
        let stub = Stub::start(vec![]);
        let key = ["synthetic", "key"].join("-");
        let serve = Serve::start_with_env(
            std::path::Path::new(support::BIN),
            &repo,
            &[
                ("ADLC_NEXT_STEP_TABLE", "builtin"),
                ("ADLC_AI_GATEWAY_URL", &stub.url()),
                ("AI_GATEWAY_API_KEY", &key),
            ],
        )
        .unwrap();
        let mut f = Self {
            repo,
            run: String::new(),
            serve,
            _stub: stub,
            judge: HarnessJudge::answering([verdict]),
            _scratch: scratch,
        };
        let started = f.ask("start", json!({"request":"Export synthetic rows"}));
        assert_eq!(started["step"], "plan", "{started}");
        f.run = started["run"].as_str().unwrap().into();
        support::planning::write_plan(&f.repo, &f.run);
        if rust {
            std::fs::write(
                f.repo.join(format!(
                    ".adlc/changes/{}/spec.md",
                    adlc_evidence::run_folder::name(&f.run, None)
                )),
                support::planning::SPEC.replace(
                    "cargo test",
                    "cargo test --offline --test new fees_at_every_boundary",
                ),
            )
            .unwrap();
        }
        let first = f.ask("done", json!({}));
        assert!(
            support::planning::commit_after_refusal(&f.repo, &first),
            "{first}"
        );
        let approval = f.ask("done", json!({}));
        assert_eq!(approval["step"], "plan-approval", "{approval}");
        support::signing::approve_signal_plan(&f.repo, &f.run);
        // Without subagents the premortem records "not run" and passes.
        let planned = f.ask("done", json!({}));
        assert_eq!(planned["step"], "test-first", "{planned}");
        f
    }
    fn ask(&mut self, op: &str, mut extra: Value) -> Value {
        extra["id"] = json!(op);
        extra["session"] = json!("synthetic");
        extra["op"] = json!(op);
        if matches!(op, "start" | "done") {
            return self
                .judge
                .ask(&mut self.serve, extra, Duration::from_secs(90));
        }
        self.serve
            .ask(&extra.to_string(), Duration::from_secs(90))
            .unwrap()
    }
    fn count(&mut self) -> Value {
        self.ask("status", json!({}))["flail"]["count"].clone()
    }
}

#[cfg(unix)]
#[test]
fn test_command_generated_file_is_refused_after_check() {
    let mut f = Fixture::setup("out-scope-generated", true, true, false);
    std::fs::create_dir_all(f.repo.join("tests")).unwrap();
    std::fs::write(f.repo.join("tests/new.rs"), "#[test]\nfn synthetic() {}\n").unwrap();
    support::planning::commit(&f.repo, "tests/new.rs");
    let reply = f.ask("done", json!({}));
    assert!(
        f.repo.join("generated.txt").exists(),
        "test command did not run: {reply}"
    );
    assert_eq!(
        reply["refusal"]["message"],
        "Cannot record `test-first`: changes outside this step's commit scope: generated.txt.",
        "{reply}"
    );
    assert_eq!(reply["refusal"]["next"], NEXT, "{reply}");
    assert_eq!(f.count(), 0);
    let repeated = f.ask("done", json!({}));
    assert_eq!(
        repeated["refusal"]["message"], reply["refusal"]["message"],
        "{repeated}"
    );
    assert_eq!(f.count(), 1);
}

#[cfg(unix)]
#[test]
fn regenerated_file_counts_across_clean_before_checks() {
    let mut f = Fixture::setup("out-scope-regenerated", true, true, false);
    std::fs::create_dir_all(f.repo.join("tests")).unwrap();
    std::fs::write(f.repo.join("tests/new.rs"), "#[test]\nfn synthetic() {}\n").unwrap();
    support::planning::commit(&f.repo, "tests/new.rs");
    let first = f.ask("done", json!({}));
    assert_eq!(
        first["refusal"]["message"],
        "Cannot record `test-first`: changes outside this step's commit scope: generated.txt.",
        "{first}"
    );
    assert_eq!(f.count(), 0);
    for count in 1..=FLAIL_LIMIT {
        std::fs::rename(
            f.repo.join("generated.txt"),
            f.repo.join(format!(".git/removed-{count}")),
        )
        .unwrap();
        let reply = f.ask("done", json!({}));
        assert_eq!(
            reply["refusal"]["message"], first["refusal"]["message"],
            "{reply}"
        );
        assert_eq!(f.count(), count, "{reply}");
    }
    let packet = f.ask("next", json!({}));
    assert_eq!(
        packet["questions"][0]["id"], "handover-test-first",
        "{packet}"
    );
    let text = packet["questions"][0]["text"].as_str().unwrap();
    assert!(text.contains(&handover("generated.txt")), "{packet}");
    assert!(
        text.starts_with("**ADLC needs your decision: files outside the change.**"),
        "{packet}"
    );
    assert!(
        !text
            .split("<details>")
            .next()
            .unwrap()
            .contains("Reply with one choice"),
        "{packet}"
    );
    assert_eq!(packet["questions"][0]["options"], json!(["retry", "stop"]));
}

#[test]
fn owner_retry_clears_dirty_marker() {
    let mut f = Fixture::new("out-scope-retry");
    std::fs::write(f.repo.join("generated.txt"), "generated\n").unwrap();
    let first = f.ask("done", json!({}));
    for _ in 0..FLAIL_LIMIT {
        f.ask("done", json!({}));
    }
    let reply = f.ask(
        "answer",
        json!({"question":"handover-test-first", "text":"retry"}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    let state = f
        .repo
        .join(format!(".git/adlc-next/runs/{}/state.json", f.run));
    let saved: Value = serde_json::from_slice(&std::fs::read(state).unwrap()).unwrap();
    assert!(saved["planning_dirty"].is_null(), "{saved}");
    let again = f.ask("done", json!({}));
    assert_eq!(
        again["refusal"]["message"], first["refusal"]["message"],
        "{again}"
    );
    assert_eq!(f.count(), 0);
}

fn at_mutation(mutation_generated: bool) -> Fixture {
    let mut f = Fixture::setup("out-scope-mutation", true, false, mutation_generated);
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../conformance/packs/rust/test-repo/tests/strong.rs");
    let test = std::fs::read_to_string(source)
        .unwrap()
        .replace(
            "shipping_fee(30, false), 800",
            "shipping_fee(30, false), 9900",
        )
        .replace(
            "shipping_fee(3, false), 800);",
            "shipping_fee(3, false), 800);\n    assert_eq!(shipping_fee(29, false), 800);",
        );
    std::fs::create_dir_all(f.repo.join("tests")).unwrap();
    std::fs::write(f.repo.join("tests/new.rs"), test).unwrap();
    support::planning::commit(&f.repo, "tests/new.rs");
    let red = f.ask("done", json!({}));
    assert_eq!(red["step"], "build", "{red}");
    let source = f.repo.join("src/lib.rs");
    let original = std::fs::read_to_string(&source).unwrap();
    std::fs::write(
        source,
        original.replace("weight_kg > 30", "weight_kg >= 30"),
    )
    .unwrap();
    support::planning::commit(&f.repo, "src/lib.rs");
    for step in ["static-checks", "mutation"] {
        let reply = f.ask("done", json!({}));
        assert_eq!(reply["step"], step, "{reply}");
    }
    f
}

#[cfg(unix)]
#[test]
fn mutation_command_regenerates_file_after_check() {
    let mut f = at_mutation(true);
    std::fs::write(f.repo.join(".git/generate-mutation"), "enabled\n").unwrap();
    // Build's test command wrote no file, so build kept its run. The command writes files
    // only from now on, so mutation must run its own baseline (contract, "Mutation: the
    // build's test run as the classic baseline").
    std::fs::remove_file(
        f.repo
            .join(format!(".git/adlc-next/runs/{}/build-baseline.json", f.run)),
    )
    .unwrap();
    let first = f.ask("done", json!({}));
    assert!(
        f.repo.join("generated.txt").exists(),
        "mutation command did not run: {first}"
    );
    assert_eq!(
        first["refusal"]["message"],
        "Cannot record `mutation`: changes outside this step's commit scope: generated.txt.",
        "{first}"
    );
    assert_eq!(f.count(), 0);
    for count in 1..=FLAIL_LIMIT {
        std::fs::rename(
            f.repo.join("generated.txt"),
            f.repo.join(format!(".git/mutation-removed-{count}")),
        )
        .unwrap();
        let reply = f.ask("done", json!({}));
        assert_eq!(
            reply["refusal"]["message"], first["refusal"]["message"],
            "{reply}"
        );
        assert_eq!(f.count(), count, "{reply}");
    }
    let packet = f.ask("next", json!({}));
    assert_eq!(
        packet["questions"][0]["id"], "handover-mutation",
        "{packet}"
    );
    let text = packet["questions"][0]["text"].as_str().unwrap();
    assert!(text.contains(&handover("generated.txt")), "{packet}");
    assert!(
        text.starts_with("**ADLC needs your decision: files outside the change.**"),
        "{packet}"
    );
    assert!(
        !text
            .split("<details>")
            .next()
            .unwrap()
            .contains("Reply with one choice"),
        "{packet}"
    );
}

#[test]
fn mutation_out_of_scope_first_and_repeat_handover() {
    let mut f = at_mutation(false);
    std::fs::write(f.repo.join("generated.txt"), "generated\n").unwrap();
    let first = f.ask("done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    assert_eq!(
        first["refusal"]["message"],
        "Cannot record `mutation`: changes outside this step's commit scope: generated.txt.",
        "{first}"
    );
    assert_eq!(first["refusal"]["next"], NEXT, "{first}");
    assert_eq!(f.count(), 0);
    for count in 1..=FLAIL_LIMIT {
        let reply = f.ask("done", json!({}));
        assert_eq!(
            reply["refusal"]["message"], first["refusal"]["message"],
            "{reply}"
        );
        assert_eq!(f.count(), count);
    }
    let packet = f.ask("next", json!({}));
    assert_eq!(
        packet["questions"][0]["id"], "handover-mutation",
        "{packet}"
    );
    let text = packet["questions"][0]["text"].as_str().unwrap();
    assert!(text.contains(&handover("generated.txt")), "{packet}");
    assert!(
        text.starts_with("**ADLC needs your decision: files outside the change.**"),
        "{packet}"
    );
    assert!(
        !text
            .split("<details>")
            .next()
            .unwrap()
            .contains("Reply with one choice"),
        "{packet}"
    );
    assert_eq!(packet["questions"][0]["options"], json!(["retry", "stop"]));
}

const NEXT: &str = "Remove any of these changes you made, then retry done. If done creates them again, tell the owner: stop the run, then on the base branch commit these files or add them to a committed .gitignore, and start again.";

fn handover(paths: &str) -> String {
    format!(
        "Files outside this step's commit scope are still changed after repeated tries: {paths}. If the agent made these changes, reply retry so it can remove them. If done or the test command creates them, commit them or add them to a committed .gitignore on the base branch, then reply stop and start a new run; retry will not help."
    )
}

#[test]
fn out_of_scope_first_refusal_is_free() {
    let mut f = Fixture::new("out-scope-first");
    std::fs::write(f.repo.join(".git/info/exclude"), "Cargo.lock\n").unwrap();
    std::fs::write(f.repo.join("Cargo.lock"), "generated\n").unwrap();
    let reply = f.ask("done", json!({}));
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert_eq!(
        reply["refusal"]["message"],
        "Cannot record `test-first`: changes outside this step's commit scope: Cargo.lock.",
        "{reply}"
    );
    assert_eq!(reply["refusal"]["next"], NEXT, "{reply}");
    assert_eq!(f.count(), 0);
}

#[test]
fn repeat_hands_over_with_stop_guidance() {
    let mut f = Fixture::new("out-scope-repeat");
    std::fs::write(f.repo.join("Cargo.lock"), "generated\n").unwrap();
    let first = f.ask("done", json!({}));
    assert_eq!(f.count(), 0);
    for count in 1..=FLAIL_LIMIT {
        let reply = f.ask("done", json!({}));
        assert_eq!(
            reply["refusal"]["message"], first["refusal"]["message"],
            "{reply}"
        );
        assert_eq!(f.count(), count);
    }
    let packet = f.ask("next", json!({}));
    assert_eq!(
        packet["questions"][0]["id"], "handover-test-first",
        "{packet}"
    );
    let text = packet["questions"][0]["text"].as_str().unwrap();
    assert!(text.contains(&handover("Cargo.lock")), "{packet}");
    assert!(
        text.starts_with("**ADLC needs your decision: files outside the change.**"),
        "{packet}"
    );
    assert_eq!(packet["questions"][0]["options"], json!(["retry", "stop"]));
}

#[test]
fn in_scope_dirt_keeps_existing_refusal_and_never_counts() {
    let mut f = Fixture::new("in-scope-dirt");
    std::fs::create_dir_all(f.repo.join("tests")).unwrap();
    std::fs::write(f.repo.join("tests/new.rs"), "// synthetic test\n").unwrap();
    for _ in 0..=FLAIL_LIMIT {
        let reply = f.ask("done", json!({}));
        assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
        assert_eq!(
            reply["refusal"]["message"],
            "Cannot record test-first with uncommitted changes: tests/new.rs.",
            "{reply}"
        );
        assert_eq!(
            reply["refusal"]["next"], "Commit or remove these changes, then retry done.",
            "{reply}"
        );
        assert_eq!(f.count(), 0);
    }
}

#[test]
fn hidden_index_flags_take_precedence_and_never_count() {
    let mut f = Fixture::new("out-scope-hidden");
    let status = adlc_conformance::test_env::git()
        .current_dir(&f.repo)
        .args(["update-index", "--skip-worktree", "outside.txt"])
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::write(f.repo.join("outside.txt"), "changed\n").unwrap();
    std::fs::write(f.repo.join("Cargo.lock"), "generated\n").unwrap();
    for _ in 0..=FLAIL_LIMIT {
        let reply = f.ask("done", json!({}));
        assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
        assert!(
            reply["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains("index flags hide tracked paths: outside.txt"),
            "{reply}"
        );
        assert_eq!(
            reply["refusal"]["next"],
            "Run git update-index --no-skip-worktree / --no-assume-unchanged on them, commit or remove the changes, then retry done.",
            "{reply}"
        );
        assert_eq!(f.count(), 0);
    }
}

#[cfg(unix)]
#[test]
fn renamed_branch_keeps_ignore_baseline_and_records_test_first() {
    let scratch = support::scratch_repo("renamed-branch-baseline");
    let repo = scratch.path.clone();
    std::fs::create_dir_all(repo.join(".adlc")).unwrap();
    support::write_executable(&repo.join("fail-test"), "#!/bin/sh\nexit 1\n", 0o755);
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"./fail-test"}}"#,
    )
    .unwrap();
    support::planning::commit(&repo, ".");
    let status = adlc_conformance::test_env::git()
        .current_dir(&repo)
        .args(["checkout", "--quiet", "-b", "placeholder-branch"])
        .status()
        .unwrap();
    assert!(status.success());
    // Untracked self-ignoring harness ignore file present before start, saved in ignore-baseline.json.
    std::fs::create_dir_all(repo.join(".opencode")).unwrap();
    std::fs::write(
        repo.join(".opencode/.gitignore"),
        "package.json\n.gitignore\n",
    )
    .unwrap();
    std::fs::write(repo.join(".opencode/package.json"), "{}\n").unwrap();

    let verdict = json!({"verdicts":[
        {"signal":"behavior-change","verdict":"add","reason":"Synthetic behavior change"},
        {"signal":"unclear-request","verdict":"none","reason":"Synthetic request is clear"}
    ]});
    let stub = Stub::start(vec![]);
    let mut judge = HarnessJudge::answering([verdict]);
    let key = ["synthetic", "key"].join("-");
    let mut serve = Serve::start_with_env(
        std::path::Path::new(support::BIN),
        &repo,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_AI_GATEWAY_URL", &stub.url()),
            ("AI_GATEWAY_API_KEY", &key),
        ],
    )
    .unwrap();
    let mut ask = |op: &str, mut extra: Value| -> Value {
        extra["id"] = json!(op);
        extra["session"] = json!("synthetic");
        extra["op"] = json!(op);
        if matches!(op, "start" | "done") {
            return judge.ask(&mut serve, extra, Duration::from_secs(90));
        }
        serve
            .ask(&extra.to_string(), Duration::from_secs(90))
            .unwrap()
    };

    let started = ask("start", json!({"request":"Export synthetic rows"}));
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap().to_owned();

    // Rename the placeholder branch while the run is open, before planning commits.
    let status = adlc_conformance::test_env::git()
        .current_dir(&repo)
        .args(["branch", "-m", "placeholder-branch", "feat/renamed-task"])
        .status()
        .unwrap();
    assert!(status.success());

    support::planning::write_plan(&repo, &run);
    let first = ask("done", json!({"run": run}));
    assert!(
        support::planning::commit_after_refusal(&repo, &first),
        "{first}"
    );
    let approval = ask("done", json!({"run": run}));
    assert_eq!(approval["step"], "plan-approval", "{approval}");
    support::signing::approve_signal_plan(&repo, &run);
    let planned = ask("done", json!({"run": run}));
    // Without subagents the premortem records "not run" and passes.
    assert_eq!(planned["step"], "test-first", "{planned}");

    std::fs::create_dir_all(repo.join("tests")).unwrap();
    std::fs::write(
        repo.join("tests/new.test.ts"),
        "// synthetic failing test\n",
    )
    .unwrap();
    support::planning::commit(&repo, "tests/new.test.ts");

    // test-first must keep the ignore baseline (.opencode/.gitignore exempt) and record on the renamed branch.
    let tested = ask("done", json!({"run": run}));
    assert_eq!(tested["ok"], true, "{tested}");
    assert_eq!(tested["step"], "build", "{tested}");

    let saved = adlc_core::state::load(&repo.join(".git"), &run).unwrap();
    assert_eq!(saved.branch.as_deref(), Some("feat/renamed-task"));

    // A second rename is also followed without passing `run`.
    let status = adlc_conformance::test_env::git()
        .current_dir(&repo)
        .args(["branch", "-m", "feat/renamed-task", "feat/second-rename"])
        .status()
        .unwrap();
    assert!(status.success());
    let next = ask("next", json!({}));
    assert_eq!(next["ok"], true, "{next}");
    assert_eq!(next["run"], run, "{next}");
    assert_eq!(next["step"], "build", "{next}");
    let saved = adlc_core::state::load(&repo.join(".git"), &run).unwrap();
    assert_eq!(saved.branch.as_deref(), Some("feat/second-rename"));
}
