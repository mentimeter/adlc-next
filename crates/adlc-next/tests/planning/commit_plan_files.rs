// adlc-lint-ignore-file run-data-reference -- The tests name synthetic run folder paths in their fixtures.
use crate::support;
use adlc_conformance::core::{HarnessJudge, Serve};
use adlc_conformance::model_stub::Stub;
use serde_json::{Value, json};
use std::{path::Path, process::Command, time::Duration};

/// Team review, retroactive runs and feedback-round plan revisions keep one plan commit,
/// folding earlier unpushed, unrecorded plan commits into it.
#[test]
fn one_plan_commit_cases() {
    use adlc::engine::Engine;
    use adlc::steps::{Outcome, Step, StepTable};
    let rows = ["team review", "retroactive", "feedback round"];
    for case in rows {
        let repo = support::scratch_repo("one-plan-commit");
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        let config = if case == "team review" {
            json!({"signing":{"mode":"unsigned"},"planReview":{"team":true}})
        } else {
            json!({"signing":{"mode":"unsigned"}})
        };
        std::fs::write(repo.join(".adlc/config.json"), config.to_string()).unwrap();
        git(&repo, &["add", "--", ".adlc/config.json"]);
        git(
            &repo,
            &["commit", "--quiet", "--no-gpg-sign", "-m", "Synthetic base"],
        );
        let base = git(&repo, &["rev-parse", "HEAD"]).trim().to_owned();
        let origin = repo.join(".git/origin.git");
        git(
            &repo,
            &[
                "init",
                "--quiet",
                "--bare",
                "--initial-branch=main",
                origin.to_str().unwrap(),
            ],
        );
        git(
            &repo,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git(
            &repo,
            &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
        );
        git(&repo, &["update-ref", "refs/remotes/origin/main", &base]);
        git(
            &repo,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        let engine = Engine::new(
            repo.path.clone(),
            StepTable::new(vec![
                Step {
                    id: "plan",
                    instruction: "Plan.",
                    may_write: &["**"],
                    why: "Synthetic plan",
                    check: |_| Outcome::Pass,
                    dispatch: None,
                },
                Step {
                    id: "questions",
                    instruction: "Questions.",
                    may_write: &["**"],
                    why: "Synthetic questions",
                    check: |_| Outcome::Pass,
                    dispatch: None,
                },
            ])
            .unwrap(),
        );
        let started = engine.handle(&json!({
            "session":"one-plan","op":"start","request":"Synthetic change"
        }));
        assert_eq!(started["step"], "plan", "{case}: {started}");
        let run = started["run"].as_str().unwrap();
        let folder = adlc_evidence::run_folder::name(run, None);
        let changes = repo.join(".adlc/changes").join(&folder);
        std::fs::create_dir_all(&changes).unwrap();
        let mut ticket: Value = serde_json::from_str(include_str!(
            "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        ticket["id"] = json!(run);
        ticket["decisions"] = json!([]);
        if case == "retroactive" {
            ticket["retroactive"] = json!({
                "head": base,
                "base": base,
                "baseRef": "refs/remotes/origin/HEAD",
                "patchId": "0".repeat(40),
                "commitCount": 1,
                "commits": [{"sha":base,"subject":"Synthetic base"}],
                "owner": {
                    "kind":"runner",
                    "head":base,
                    "readAt":"2026-11-12T00:00:00Z",
                    "reason":"no-open-pull-request"
                },
                "intent": {"source":"commits"}
            });
        }
        std::fs::write(changes.join("ticket.json"), ticket.to_string()).unwrap();
        std::fs::write(changes.join("spec.md"), support::planning::SPEC).unwrap();
        std::fs::write(changes.join("questions.json"), "[]\n").unwrap();
        let state_dir = repo.join(".git/adlc-next/runs").join(run);
        adlc_packs::test_record::accept_planner_ticket(&repo, &folder, &state_dir).unwrap();
        if case == "retroactive" {
            let path = state_dir.join("state.json");
            let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            state["retroactive"] = json!({
                "head": base,
                "base": base,
                "baseRef": "refs/remotes/origin/HEAD",
                "patchId": "0".repeat(40),
                "commitCount": 1,
                "commits": [{"sha":base,"subject":"Synthetic base"}],
                "owner": {
                    "kind":"runner",
                    "head":base,
                    "readAt":"2026-11-12T00:00:00Z",
                    "reason":"no-open-pull-request"
                },
                "intent": {"source":"commits"}
            });
            std::fs::write(path, state.to_string()).unwrap();
        } else if case == "feedback round" {
            std::fs::write(
                state_dir.join("feedback-round.json"),
                json!({
                    "schema":"adlc.feedback-round/1",
                    "round":1,
                    "base":base,
                    "head":base,
                    "build":0,
                    "planRevision":{"cause":"adopted-commits","needs":["Synthetic need."]}
                })
                .to_string(),
            )
            .unwrap();
        }
        let planned = engine.handle(&json!({"session":"one-plan","op":"done"}));
        assert_eq!(planned["ok"], true, "{case}: {planned}");
        assert_eq!(planned["step"], "questions", "{case}: {planned}");
        // The plan commit made at `plan` stays, and the second planning done folds it.
        let first = git(&repo, &["log", "-1", "--format=%s"]);
        assert_eq!(first.trim(), "chore(plan): update plan files", "{case}");
        std::fs::write(
            changes.join("spec.md"),
            format!("{}\nExtra plan text.\n", support::planning::SPEC),
        )
        .unwrap();
        adlc_packs::test_record::accept_planner_ticket(&repo, &folder, &state_dir).unwrap();
        let asked = engine.handle(&json!({"session":"one-plan","op":"done"}));
        assert_eq!(asked["ok"], true, "{case}: {asked}");
        let log = git(
            &repo,
            &["log", "--reverse", "--format=%s", &format!("{base}..HEAD")],
        );
        assert_eq!(
            log.lines().collect::<Vec<_>>(),
            ["chore(plan): update plan files"],
            "{case}: {log}"
        );
        let spec = git(
            &repo,
            &["show", &format!("HEAD:.adlc/changes/{folder}/spec.md")],
        );
        assert!(spec.contains("Extra plan text."), "{case}: {spec}");
        assert!(
            git(
                &repo,
                &["show", &format!("HEAD:.adlc/changes/{folder}/ticket.json")]
            )
            .contains(run),
            "{case}: ticket"
        );
        let committed = git(
            &repo,
            &[
                "ls-tree",
                "--name-only",
                "HEAD",
                &format!(".adlc/changes/{folder}/"),
            ],
        );
        assert!(
            !committed.contains("questions.json"),
            "{case}: plan commit must not include questions.json: {committed}"
        );
    }
}

fn start_shape_plan(
    name: &str,
    behavior: bool,
) -> (adlc_conformance::fixture::Scratch, Serve, Value) {
    start_shape_plan_with(name, behavior, false)
}

/// A shape plan whose run base enables team review, so the planning `done` keeps a plan commit.
fn start_shape_team_plan(
    name: &str,
    behavior: bool,
) -> (adlc_conformance::fixture::Scratch, Serve, Value) {
    start_shape_plan_with(name, behavior, true)
}

fn start_shape_plan_with(
    name: &str,
    behavior: bool,
    team_review: bool,
) -> (adlc_conformance::fixture::Scratch, Serve, Value) {
    let repo = support::scratch_repo(name);
    std::fs::create_dir_all(repo.join(".adlc")).unwrap();
    let config = if team_review {
        json!({
            "signing":{"mode":"unsigned"},
            "test":{"command":"git status --short"},
            "planReview":{"team":true}
        })
    } else {
        json!({
            "signing":{"mode":"unsigned"},
            "test":{"command":"git status --short"}
        })
    };
    std::fs::write(repo.join(".adlc/config.json"), config.to_string()).unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "Synthetic base"]);
    let verdict = json!({"verdicts":[
        {"signal":"behavior-change","verdict":if behavior { "add" } else { "none" },"reason":"Synthetic {run} {request} {requestFile} {ticketShape} reason\u{2003}words"},
        {"signal":"unclear-request","verdict":"add","reason":"Owner checks plan"}
    ]});
    let stub = Stub::start(vec![]);
    let key = ["synthetic", "key"].join("-");
    let mut serve = Serve::start_with_env(
        Path::new(support::BIN),
        &repo,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_AI_GATEWAY_URL", &stub.url()),
            ("AI_GATEWAY_API_KEY", &key),
        ],
    )
    .unwrap();
    let started = start(&mut serve, verdict, "Record synthetic planning fields");
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap();
    support::planning::write_plan(&repo, run);
    (repo, serve, started)
}

/// Makes Git refuse every commit that signs, so ADLC's own commit of the run folder fails and
/// `done` keeps the `uncommitted-changes` refusal. The agent's commits in these tests skip
/// signing.
fn block_core_commits(repo: &Path, blocked: bool) {
    git(
        repo,
        &[
            "config",
            "commit.gpgsign",
            if blocked { "true" } else { "false" },
        ],
    );
    git(repo, &["config", "gpg.program", "false"]);
}

#[test]
fn planning_dirty_review_clean_before_test_command_question() {
    let (repo, mut serve, started) = start_shape_team_plan("planning-dirty-question", true);
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"}}"#,
    )
    .unwrap();
    git(&repo, &["add", "--", ".adlc/config.json"]);
    git(
        &repo,
        &[
            "commit",
            "-m",
            "Remove test command",
            "--",
            ".adlc/config.json",
        ],
    );
    support::planning::commit(&repo, &folder);
    block_core_commits(&repo, true);
    // A dirty spec.md is not ADLC's own run-field write, so `done` refuses it when ADLC cannot
    // commit it.
    let spec = repo.join(&folder).join("spec.md");
    let text = std::fs::read_to_string(&spec).unwrap();
    std::fs::write(&spec, format!("{text}\nExtra appendix text.\n")).unwrap();
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    support::planning::commit(&repo, &folder);
    let question = ask(&mut serve, "done", json!({}));
    assert_eq!(question["questions"][0]["id"], "test-command", "{question}");
    // ADLC commits the answered test command through Git too.
    block_core_commits(&repo, false);
    let answer = ask(
        &mut serve,
        "answer",
        json!({"question":"test-command","text":"git status --short"}),
    );
    assert_eq!(answer["ok"], true, "{answer}");
    block_core_commits(&repo, true);
    let text = std::fs::read_to_string(&spec).unwrap();
    std::fs::write(&spec, format!("{text}\nMore appendix text.\n")).unwrap();
    let again = ask(&mut serve, "done", json!({}));
    assert_eq!(
        again["refusal"]["message"], first["refusal"]["message"],
        "{again}"
    );
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 0);
    let repeat = ask(&mut serve, "done", json!({}));
    assert_eq!(
        repeat["refusal"]["message"], first["refusal"]["message"],
        "{repeat}"
    );
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 1);
}

#[test]
fn planning_dirty_review_skip_worktree_repeat_counts() {
    let (repo, mut serve, started) = start_shape_team_plan("planning-dirty-skip", true);
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    support::planning::commit(&repo, &folder);
    let path = format!("{folder}/spec.md");
    git(&repo, &["update-index", "--skip-worktree", "--", &path]);
    std::fs::write(
        repo.join(&path),
        format!("{}\nExtra appendix text.\n", support::planning::SPEC),
    )
    .unwrap();
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    assert!(
        first["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("index flags"),
        "{first}"
    );
    assert!(
        first["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("--no-skip-worktree"),
        "{first}"
    );
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 0);
    for count in 1..=3 {
        let repeat = ask(&mut serve, "done", json!({}));
        assert_eq!(
            repeat["refusal"]["message"], first["refusal"]["message"],
            "{repeat}"
        );
        assert_eq!(
            ask(&mut serve, "status", json!({}))["flail"]["count"],
            count
        );
    }
    let packet = ask(&mut serve, "next", json!({}));
    assert_eq!(packet["waitingFor"], "owner", "{packet}");
    assert_eq!(packet["questions"][0]["id"], "handover-plan", "{packet}");
}

#[test]
fn planning_dirty_repeats_handover_and_retry() {
    let (repo, mut serve, _started) = start_shape_team_plan("planning-dirty-repeat", true);
    block_core_commits(&repo, true);
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 0);
    let message = first["refusal"]["message"].as_str().unwrap();
    let next = first["refusal"]["next"].as_str().unwrap();
    for count in 1..=3 {
        let reply = ask(&mut serve, "done", json!({}));
        assert_eq!(reply["refusal"]["message"], message, "{reply}");
        let status = ask(&mut serve, "status", json!({}));
        assert_eq!(status["flail"]["count"], count, "{status}");
        if count == 3 {
            assert_eq!(status["waitingFor"], "owner", "{status}");
            let packet = ask(&mut serve, "next", json!({}));
            let question = &packet["questions"][0];
            assert_eq!(question["id"], "handover-plan", "{packet}");
            assert_eq!(question["options"], json!(["retry", "stop"]));
            assert!(
                question["text"].as_str().unwrap().contains(message),
                "{question}"
            );
            // The refused check's fix hint reaches the owner, but the agent's own instruction
            // to show the question stays out.
            let text = question["text"].as_str().unwrap();
            let fix = next.trim_end_matches(", then call done again.");
            assert_ne!(fix, next, "{next}");
            assert!(text.contains(&format!("Fix: {fix}.")), "{question}");
            assert!(!text.contains("call done"), "{question}");
            assert!(
                !text.contains("Show the owner the text below"),
                "{question}"
            );
        }
    }
    let answer = ask(
        &mut serve,
        "answer",
        json!({"question":"handover-plan","text":"retry"}),
    );
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 0);
    let again = ask(&mut serve, "done", json!({}));
    assert_eq!(again["refusal"]["message"], message, "{again}");
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 0);
}

#[test]
fn planning_dirty_different_message_is_free() {
    let (repo, mut serve, started) = start_shape_team_plan("planning-dirty-different", true);
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    support::planning::commit(&repo, &folder);
    block_core_commits(&repo, true);
    let spec = repo.join(&folder).join("spec.md");
    std::fs::write(
        &spec,
        format!("{}\nExtra appendix text.\n", support::planning::SPEC),
    )
    .unwrap();
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    let repeated = ask(&mut serve, "done", json!({}));
    assert_eq!(repeated["refusal"]["message"], first["refusal"]["message"]);
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 1);
    // The agent commits both files, then changes only spec.md again: a shorter list.
    support::planning::commit(&repo, &folder);
    std::fs::write(
        &spec,
        format!("{}\nMore appendix text.\n", support::planning::SPEC),
    )
    .unwrap();
    let changed = ask(&mut serve, "done", json!({}));
    assert_eq!(
        changed["refusal"]["code"], "uncommitted-changes",
        "{changed}"
    );
    assert_ne!(changed["refusal"]["message"], first["refusal"]["message"]);
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 1);
    let repeated = ask(&mut serve, "done", json!({}));
    assert_eq!(
        repeated["refusal"]["message"],
        changed["refusal"]["message"]
    );
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 2);
}

#[test]
fn planning_dirty_counted_try_resets_marker() {
    let (repo, mut serve, started) = start_shape_team_plan("planning-dirty-other", true);
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let spec = repo.join(format!(".adlc/changes/{run_folder}/spec.md"));
    block_core_commits(&repo, true);
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    std::fs::write(&spec, "# Incomplete\n").unwrap();
    // The first plan refusal has only new problems, so it adds no try and
    // keeps the marker. The repeat counts.
    for count in [0, 1] {
        let invalid = ask(&mut serve, "done", json!({}));
        assert_eq!(invalid["refusal"]["code"], "not-ready", "{invalid}");
        assert_eq!(
            ask(&mut serve, "status", json!({}))["flail"]["count"],
            count
        );
    }
    std::fs::write(&spec, support::planning::SPEC).unwrap();
    let again = ask(&mut serve, "done", json!({}));
    assert_eq!(
        again["refusal"]["message"], first["refusal"]["message"],
        "{again}"
    );
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 1);
    let repeated = ask(&mut serve, "done", json!({}));
    assert_eq!(repeated["refusal"]["message"], first["refusal"]["message"]);
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 2);
}

#[test]
fn planning_dirty_early_refusal_keeps_marker() {
    let (repo, mut serve, started) = start_shape_team_plan("planning-dirty-early", true);
    let run = started["run"].as_str().unwrap();
    let signals = repo.join(format!(".git/adlc-next/runs/{run}/signals.json"));
    block_core_commits(&repo, true);
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    let original = std::fs::read(&signals).unwrap();
    std::fs::write(&signals, "invalid json").unwrap();
    let invalid = ask(&mut serve, "done", json!({}));
    assert_eq!(invalid["ok"], false, "{invalid}");
    assert_ne!(
        invalid["refusal"]["code"], "uncommitted-changes",
        "{invalid}"
    );
    std::fs::write(&signals, original).unwrap();
    let repeat = ask(&mut serve, "done", json!({}));
    assert_eq!(
        repeat["refusal"]["message"], first["refusal"]["message"],
        "{repeat}"
    );
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 1);
}

#[test]
fn planning_dirty_pass_clears_marker() {
    let (repo, mut serve, started) = start_shape_team_plan("planning-dirty-pass", true);
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    let state_path = repo.join(format!(".git/adlc-next/runs/{run}/state.json"));
    block_core_commits(&repo, true);
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    let state: Value = serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    assert_eq!(state["planning_dirty"]["step"], "plan", "{state}");
    support::planning::commit(&repo, &folder);
    let passed = ask(&mut serve, "done", json!({}));
    assert_eq!(passed["ok"], true, "{passed}");
    assert_ne!(passed["step"], "plan", "{passed}");
    let state: Value = serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    assert!(state["planning_dirty"].is_null(), "{state}");
}

#[test]
fn planning_leaves_plan_files_dirty_until_first_work_commit() {
    let (repo, mut serve, started) = start_shape_plan("planning-dirty-stages", true);
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    let spec = repo.join(&folder).join("spec.md");
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let packet = ask(&mut serve, "done", json!({}));
    assert_eq!(packet["step"], "questions", "{packet}");
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), base, "{packet}");
    assert!(
        !git(&repo, &["status", "--porcelain", "--", &folder]).is_empty(),
        "{packet}"
    );
    let revised =
        support::planning::SPEC.replace("Rows export as plain text.", "Rows export as CSV.");
    std::fs::write(&spec, &revised).unwrap();
    let packet = ask(&mut serve, "done", json!({}));
    assert_eq!(packet["step"], "plan-approval", "{packet}");
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), base, "{packet}");
    struct Yes;
    impl adlc::approve::Confirm for Yes {
        fn confirm(&mut self, _: &str, _: &str) -> bool {
            true
        }
    }
    adlc::approve::approve(&adlc::git::discover(&repo).unwrap(), run, &mut Yes).unwrap();
    // `plan-approval` stays open until the next `next` or `done` (contract §7.1, "After the
    // approval is signed").
    std::fs::write(
        &spec,
        revised.replace("Reuse the existing line writer.", "Write a TSV writer."),
    )
    .unwrap();
    let packet = ask(&mut serve, "done", json!({}));
    assert_eq!(packet["step"], "test-first", "{packet}");
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), base, "{packet}");
    assert!(
        !git(&repo, &["status", "--porcelain", "--", &folder]).is_empty(),
        "{packet}"
    );
}

fn brief_shape(packet: &Value) -> Value {
    let brief = packet["dispatch"]["brief"].as_str().unwrap();
    let start = brief.find("{\"schema\"").expect("inline ticket shape");
    serde_json::Deserializer::from_str(&brief[start..])
        .into_iter::<Value>()
        .next()
        .unwrap()
        .unwrap()
}

#[test]
fn committed_duplicate_signal_key_is_refused_before_sealing() {
    let (repo, mut serve, started) = start_shape_plan("duplicate-signal-draft", false);
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let dir = repo.join(format!(".git/adlc-next/runs/{run}"));
    let seal_before = std::fs::read(dir.join("ticket-seal.json")).ok();
    let sealed_before = std::fs::read(dir.join("ticket-sealed.json")).ok();
    let mut draft = brief_shape(&started);
    draft["title"] = json!("Synthetic plan");
    draft["request"]["text"] = json!("Record synthetic planning fields");
    draft["scope"] = json!(["src/**"]);
    let canonical = draft.to_string();
    let bytes = format!(
        "{{\"signals\":[{{\"id\":\"behavior-change\",\"from\":\"request\",\"reason\":\"Synthetic change\"}}],{}",
        &canonical[1..]
    )
    .into_bytes();
    let folder = format!(".adlc/changes/{run_folder}");
    let path = repo.join(&folder).join("ticket.json");
    std::fs::write(&path, &bytes).unwrap();
    support::planning::commit(&repo, &folder);
    let reply = ask(&mut serve, "done", json!({}));
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(
        ask(&mut serve, "next", json!({}))["step"],
        "plan",
        "{reply}"
    );
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("Remove the duplicate `signals` key from ticket.json, then call done."),
        "{reply}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(
        std::fs::read(dir.join("ticket-seal.json")).ok(),
        seal_before
    );
    assert_eq!(
        std::fs::read(dir.join("ticket-sealed.json")).ok(),
        sealed_before
    );
}

/// Contract 7.2, "Plan files commit": a normal planning `done` makes no commit and leaves the
/// plan files in the working tree for the first work commit.
#[test]
fn a_planning_done_leaves_the_plan_files_for_the_first_work_commit() {
    let (repo, mut serve, started) = start_shape_plan("commit-each-plan-done", true);
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    let base = git(&repo, &["rev-parse", "HEAD"]);
    // The planner fills the brief's ticket shape and keeps its run fields.
    let mut draft = brief_shape(&started);
    draft["title"] = json!("Synthetic plan");
    draft["request"]["text"] = json!("Record synthetic planning fields");
    draft["scope"] = json!(["src/**"]);
    std::fs::write(repo.join(&folder).join("ticket.json"), draft.to_string()).unwrap();
    let spec = repo.join(&folder).join("spec.md");
    std::fs::write(&spec, "# Incomplete\n").unwrap();
    let invalid = ask(&mut serve, "done", json!({"step":"plan"}));
    assert_eq!(invalid["refusal"]["code"], "not-ready", "{invalid}");
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), base, "{invalid}");
    std::fs::write(&spec, support::planning::SPEC).unwrap();
    // A change outside the run folder stays as it is too.
    let outside = repo.join("outside.txt");
    std::fs::write(&outside, "outside\n").unwrap();
    let passed = ask(&mut serve, "done", json!({"step":"plan"}));
    assert_eq!(passed["ok"], true, "{passed}");
    assert_ne!(passed["step"], "plan", "{passed}");
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), base, "{passed}");
    assert_eq!(
        git(
            &repo,
            &["log", "--format=%s", &format!("{}..HEAD", base.trim())]
        ),
        ""
    );
    let status = git(&repo, &["status", "--porcelain", "--untracked-files=all"]);
    assert!(status.contains(&format!("?? {folder}/spec.md")), "{status}");
    assert!(
        status.contains(&format!("?? {folder}/ticket.json")),
        "{status}"
    );
    assert!(status.contains("?? outside.txt"), "{status}");
}

#[test]
fn draft_with_other_run_fields_passes_done_first() {
    let (repo, mut serve, started) = start_shape_plan("first-done-other-fields", true);
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    support::planning::commit(&repo, &folder);
    let before = git(&repo, &["rev-parse", "HEAD"]);
    let reply = ask(&mut serve, "done", json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_ne!(reply["step"], "plan", "{reply}");
    // ADLC leaves its own run-field write in the working tree for the first work commit.
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), before, "{reply}");
    let status = git(&repo, &["status", "--porcelain", "--", &folder]);
    assert!(
        status.contains(&format!(" M {folder}/ticket.json")),
        "{status}"
    );
}

#[test]
fn inline_shape_is_filled_last_and_counted_before_request_truncation() {
    use adlc::steps::{Dispatch, DispatchInput};
    let dispatch = Dispatch {
        role: "planner".into(),
        model: None,
        effort: None,
        brief: "{requestFile} {request} {ticketShape}",
        input: Some(DispatchInput {
            label: "change",
            text: "Synthetic change ".repeat(300),
            file: Path::new("other/change.txt").into(),
        }),
    };
    let shape = json!({"reason": "{run} {request} {requestFile} {ticketShape} with signal words ".repeat(8)}).to_string();
    let brief = dispatch.brief_for_with_ticket_shape(
        "run",
        "run",
        "Original request",
        Path::new("state/request.txt"),
        &shape,
    );
    assert!(brief.ends_with(&shape), "{brief}");
    assert!(
        brief.split_whitespace().count() + 7 <= adlc::steps::MAX_INSTRUCTION_WORDS,
        "{brief}"
    );
    assert!(brief.contains("other/change.txt"), "{brief}");
    assert!(brief.contains("Synthetic change"), "{brief}");
    assert!(brief.contains("change cut at"), "{brief}");
}

/// ADLC commits its own run-field write and the plan files. When Git cannot commit, `done` keeps
/// the refusal.
#[test]
fn run_field_rewrite_refusal_has_cause_run_fields_updated() {
    let last = first_plan_done("timing-plan-rewrite", true);
    assert_eq!(last["cause"], "run-fields-updated", "{last}");
}

#[test]
fn uncommitted_plan_files_keep_the_uncommitted_changes_cause() {
    let last = first_plan_done("timing-plan-uncommitted", false);
    assert_eq!(last["cause"], "uncommitted-changes", "{last}");
}

fn first_plan_done(name: &str, commit: bool) -> Value {
    let repo = support::scratch_repo(name);
    std::fs::create_dir_all(repo.join(".adlc")).unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"},"planReview":{"team":true}}"#,
    )
    .unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "Synthetic base"]);
    let verdict = json!({"verdicts":[
        {"signal":"behavior-change","verdict":"add","reason":"New behavior"},
        {"signal":"unclear-request","verdict":"add","reason":"Owner checks plan"}
    ]});
    let stub = Stub::start(vec![]);
    let key = ["synthetic", "key"].join("-");
    let mut serve = Serve::start_with_env(
        Path::new(support::BIN),
        &repo,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_AI_GATEWAY_URL", &stub.url()),
            ("AI_GATEWAY_API_KEY", &key),
        ],
    )
    .unwrap();
    let started = start(&mut serve, verdict, "Record synthetic planning fields");
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    assert_eq!(started["step"], "plan", "{started}");
    support::planning::write_plan(&repo, run);
    if commit {
        support::planning::commit(&repo, &format!(".adlc/changes/{run_folder}"));
    }
    // ADLC cannot commit now, so `done` falls back to the refusal.
    git(&repo, &["config", "commit.gpgsign", "true"]);
    git(&repo, &["config", "gpg.program", "false"]);
    let reply = ask(&mut serve, "done", json!({}));
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    let path = repo.join(format!(".git/adlc-next/runs/{run}/log.jsonl"));
    let text = std::fs::read_to_string(path).unwrap();
    serde_json::from_str(text.lines().last().unwrap()).unwrap()
}

/// Start a run; the signal judge answers `verdict` through the harness.
fn start(serve: &mut Serve, verdict: Value, request: &str) -> Value {
    let fields = json!({"id":"start","op":"start","session":"planning-commits","request":request});
    HarnessJudge::answering([verdict]).ask(serve, fields, Duration::from_secs(120))
}

fn ask(serve: &mut Serve, op: &str, mut fields: Value) -> Value {
    fields["id"] = json!(op);
    fields["op"] = json!(op);
    fields["session"] = json!("planning-commits");
    serve
        .ask(&fields.to_string(), Duration::from_secs(120))
        .unwrap()
}

fn git(repo: &Path, args: &[&str]) -> String {
    let out = adlc_conformance::test_env::git()
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// `done` at a normal planning step leaves the plan files uncommitted for the first work commit.
fn finish_planning(serve: &mut Serve, repo: &Path, run: &str, step: &str) -> Value {
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    let before = git(repo, &["rev-parse", "HEAD"]);
    let packet = ask(serve, "done", json!({"step":step}));
    assert_eq!(
        git(repo, &["rev-parse", "HEAD"]),
        before,
        "{step}: a normal planning done makes no commit: {packet}"
    );
    assert!(
        !git(repo, &["status", "--porcelain", "--", &folder]).is_empty(),
        "{step}: the plan files stay in the working tree: {packet}"
    );
    assert_eq!(ask(serve, "status", json!({}))["flail"]["count"], 0);
    packet
}

fn build_commit(serve: &mut Serve, repo: &Path, packet: &Value, message: &str, path: &str) {
    let instruction = packet["instruction"].as_str().unwrap();
    assert!(instruction.contains("git add -- <paths>"), "{packet}");
    assert!(
        instruction.contains("git commit -m \"<message>\" -- <paths>"),
        "{packet}"
    );
    for (command, args) in [
        (format!("git add -- {path}"), vec!["add", "--", path]),
        (
            format!("git commit -m \"{message}\" -- {path}"),
            vec!["commit", "-m", message, "--", path],
        ),
    ] {
        let allowed = ask(
            serve,
            "tool-before",
            json!({"tool":"bash","args":{"command":command,"workdir":repo}}),
        );
        assert_eq!(allowed["decision"], "allow", "{allowed}");
        git(repo, &args);
    }
}

#[test]
fn plan_files_ride_in_the_first_work_commit_before_build() {
    let repo = support::scratch_repo("commit-plan-files");
    std::fs::create_dir_all(repo.join(".adlc")).unwrap();
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::write(
        repo.join("Cargo.toml"),
        "[workspace]\n[package]\nname = \"planning-fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(
        repo.join("src/lib.rs"),
        "pub fn double(x: i32) -> i32 { x }\n",
    )
    .unwrap();
    std::fs::write(repo.join(".gitignore"), "/target/\n").unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"cargo test --offline"},"testFirst":{"mode":"on"}}"#,
    )
    .unwrap();
    // Keep generated files in the base, before the agent's governed steps.
    let lock = Command::new("cargo")
        .current_dir(&repo)
        .args(["generate-lockfile", "--offline"])
        .output()
        .unwrap();
    assert!(lock.status.success());
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "Synthetic base"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let verdict = json!({"verdicts":[
        {"signal":"behavior-change","verdict":"add","reason":"New behavior"},
        {"signal":"unclear-request","verdict":"add","reason":"Owner checks plan"}
    ]});
    let stub = Stub::start(vec![]);
    let key = ["synthetic", "key"].join("-");
    let mut serve = Serve::start_with_env(
        Path::new(support::BIN),
        &repo,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_AI_GATEWAY_URL", &stub.url()),
            ("AI_GATEWAY_API_KEY", &key),
        ],
    )
    .unwrap();
    let started = start(&mut serve, verdict, "Add double helper");
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    support::planning::write_plan(&repo, run);
    let folder = format!(".adlc/changes/{run_folder}");
    let spec = support::planning::SPEC.replace("cargo test", "cargo test --offline doubles");
    std::fs::write(repo.join(&folder).join("spec.md"), &spec).unwrap();
    let mut packet = finish_planning(&mut serve, &repo, run, "plan");
    assert_eq!(packet["step"], "questions", "{packet}");
    std::fs::write(
        repo.join(&folder).join("spec.md"),
        spec.replace("Rows export as plain text.", "Rows export as CSV."),
    )
    .unwrap();
    packet = finish_planning(&mut serve, &repo, run, "questions");
    assert_eq!(packet["step"], "plan-approval", "{packet}");
    // Approval is the owner's action, outside the agent's governed tools.
    struct Yes;
    impl adlc::approve::Confirm for Yes {
        fn confirm(&mut self, _: &str, _: &str) -> bool {
            true
        }
    }
    adlc::approve::approve(&adlc::git::discover(&repo).unwrap(), run, &mut Yes).unwrap();
    // `plan-approval` stays open until the next `next` or `done` (contract §7.1, "After the
    // approval is signed").
    // The Appendix is not covered text, so this edit keeps the owner's approval.
    std::fs::write(
        repo.join(&folder).join("spec.md"),
        spec.replace("Rows export as plain text.", "Rows export as CSV.")
            .replace("Reuse the existing line writer.", "Write a TSV writer."),
    )
    .unwrap();
    packet = finish_planning(&mut serve, &repo, run, "plan-approval");
    // Without subagents the premortem records "not run" and passes in the same done.
    assert_eq!(packet["step"], "test-first", "{packet}");
    assert!(
        !packet["mayWrite"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p.as_str().unwrap().contains(".adlc/changes"))
    );
    std::fs::create_dir_all(repo.join("tests")).unwrap();
    std::fs::write(
        repo.join("tests/double.rs"),
        "#[test]\nfn doubles() {\n    assert_eq!(planning_fixture::double(2), 4);\n}\n",
    )
    .unwrap();
    build_commit(&mut serve, &repo, &packet, "Test", "tests/double.rs");
    packet = ask(&mut serve, "done", json!({"step":"test-first"}));
    assert_eq!(packet["step"], "build", "{packet}");
    // The first work commit now holds the plan files and the test file.
    let log = git(
        &repo,
        &["log", "--format=%s", &format!("{}..HEAD", base.trim())],
    );
    assert_eq!(log.trim(), "Test", "{log}");
    let files = git(&repo, &["show", "--name-only", "--format=", "HEAD"]);
    for name in [
        "tests/double.rs".to_string(),
        format!("{folder}/spec.md"),
        format!("{folder}/ticket.json"),
    ] {
        assert!(files.lines().any(|file| file == name), "{name}: {files}");
    }
    assert!(
        !files.lines().any(|file| file.ends_with("questions.json")),
        "questions.json must stay off the branch: {files}"
    );
    assert!(git(&repo, &["status", "--porcelain"]).is_empty());
    // Build may commit a test that test-first wrote.
    for command in [
        "git commit -m \"Build\" -- tests/double.rs",
        "git add -- tests",
    ] {
        let allowed = ask(
            &mut serve,
            "tool-before",
            json!({"tool":"bash","args":{"command":command,"workdir":repo.path}}),
        );
        assert_eq!(allowed["decision"], "allow", "{allowed}");
    }
    std::fs::write(
        repo.join("src/lib.rs"),
        "pub fn double(x: i32) -> i32 { x * 2 }\n",
    )
    .unwrap();
    let dirty = ask(&mut serve, "done", json!({"step":"build"}));
    assert_eq!(dirty["refusal"]["code"], "uncommitted-changes", "{dirty}");
    build_commit(&mut serve, &repo, &packet, "Build", "src/lib.rs");
    packet = ask(&mut serve, "done", json!({"step":"build"}));
    assert_eq!(packet["step"], "static-checks", "{packet}");
    assert!(git(&repo, &["status", "--porcelain"]).is_empty());
    assert!(git(&repo, &["status", "--porcelain", "--", &folder]).is_empty());
}
