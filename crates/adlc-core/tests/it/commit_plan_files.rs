use crate::support;
use adlc_conformance::core::Serve;
use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use std::{path::Path, process::Command, time::Duration};

fn start_shape_plan(
    name: &str,
    behavior: bool,
) -> (adlc_conformance::fixture::Scratch, Serve, Value) {
    let repo = support::scratch_repo(name);
    std::fs::create_dir_all(repo.join(".adlc")).unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    )
    .unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "Synthetic base"]);
    let verdict = json!({"verdicts":[
        {"signal":"behavior-change","verdict":if behavior { "add" } else { "none" },"reason":"Synthetic {run} {request} {requestFile} {ticketShape} reason\u{2003}words"},
        {"signal":"unclear-request","verdict":"add","reason":"Owner checks plan"}
    ]});
    let stub = Stub::start(vec![Response::json(
        200,
        json!({
            "model":"synthetic/judge","choices":[{"message":{"content":verdict.to_string()}}],
            "usage":{"prompt_tokens":1,"completion_tokens":1}
        }),
    )]);
    let key = ["synthetic", "key"].join("-");
    let mut serve = Serve::start_with_env(
        Path::new(support::BIN),
        &repo,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            (adlc_models::GatewayProvider::BASE_ENV, &stub.url()),
            (adlc_models::ApiKey::ENV, &key),
        ],
    )
    .unwrap();
    let started = ask(
        &mut serve,
        "start",
        json!({"request":"Record synthetic planning fields"}),
    );
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap();
    support::planning::write_plan(&repo, run);
    (repo, serve, started)
}

#[test]
fn planning_dirty_review_turn_ended_keeps_repeat() {
    let (_repo, mut serve, _started) = start_shape_plan("planning-dirty-turn", true);
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    let repeat = ask(&mut serve, "done", json!({}));
    assert_eq!(
        repeat["refusal"]["message"], first["refusal"]["message"],
        "{repeat}"
    );
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 1);
    let turn = ask(&mut serve, "turn-ended", json!({}));
    assert_eq!(turn["ok"], true, "{turn}");
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 2);
    let repeat = ask(&mut serve, "done", json!({}));
    assert_eq!(
        repeat["refusal"]["message"], first["refusal"]["message"],
        "{repeat}"
    );
    let status = ask(&mut serve, "status", json!({}));
    assert_eq!(status["flail"]["count"], 3, "{status}");
    assert_eq!(status["waitingFor"], "owner", "{status}");
    let packet = ask(&mut serve, "next", json!({}));
    assert_eq!(packet["questions"][0]["id"], "handover-plan", "{packet}");
}

#[test]
fn planning_dirty_review_clean_before_test_command_question() {
    let (repo, mut serve, started) = start_shape_plan("planning-dirty-question", true);
    let run = started["run"].as_str().unwrap();
    let folder = format!(".adlc/changes/{run}");
    let ticket = repo.join(&folder).join("ticket.json");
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
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    support::planning::commit(&repo, &folder);
    let question = ask(&mut serve, "done", json!({}));
    assert_eq!(question["questions"][0]["id"], "test-command", "{question}");
    let answer = ask(
        &mut serve,
        "answer",
        json!({"question":"test-command","text":"git status --short"}),
    );
    assert_eq!(answer["ok"], true, "{answer}");
    let bytes = std::fs::read_to_string(&ticket).unwrap();
    std::fs::write(&ticket, format!("{bytes}\n")).unwrap();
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
    let (repo, mut serve, started) = start_shape_plan("planning-dirty-skip", true);
    let run = started["run"].as_str().unwrap();
    let folder = format!(".adlc/changes/{run}");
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
fn planning_dirty_review_same_paths_after_commit_counts() {
    let (repo, mut serve, started) = start_shape_plan("planning-dirty-head", true);
    let run = started["run"].as_str().unwrap();
    let folder = format!(".adlc/changes/{run}");
    support::planning::commit(&repo, &folder);
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    let head = git(&repo, &["rev-parse", "HEAD"]);
    std::fs::write(repo.join("synthetic.txt"), "other change\n").unwrap();
    git(&repo, &["add", "--", "synthetic.txt"]);
    git(
        &repo,
        &["commit", "-m", "Other change", "--", "synthetic.txt"],
    );
    assert_ne!(git(&repo, &["rev-parse", "HEAD"]), head);
    let repeat = ask(&mut serve, "done", json!({}));
    assert_eq!(
        repeat["refusal"]["message"], first["refusal"]["message"],
        "{repeat}"
    );
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 1);
}

#[test]
fn planning_dirty_repeats_handover_and_retry() {
    let (_repo, mut serve, _started) = start_shape_plan("planning-dirty-repeat", true);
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
            assert!(
                question["text"].as_str().unwrap().contains(next),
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
    let (repo, mut serve, started) = start_shape_plan("planning-dirty-different", true);
    let run = started["run"].as_str().unwrap();
    let folder = format!(".adlc/changes/{run}");
    support::planning::commit(&repo, &folder);
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    let repeated = ask(&mut serve, "done", json!({}));
    assert_eq!(repeated["refusal"]["message"], first["refusal"]["message"]);
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 1);
    let spec = repo.join(&folder).join("spec.md");
    std::fs::write(
        &spec,
        format!("{}\nExtra appendix text.\n", support::planning::SPEC),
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
    let (repo, mut serve, started) = start_shape_plan("planning-dirty-other", true);
    let run = started["run"].as_str().unwrap();
    let spec = repo.join(format!(".adlc/changes/{run}/spec.md"));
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
fn planning_dirty_normal_commit_then_pass_is_free() {
    let (repo, mut serve, started) = start_shape_plan("planning-dirty-normal", true);
    let run = started["run"].as_str().unwrap();
    let folder = format!(".adlc/changes/{run}");
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 0);
    support::planning::commit(&repo, &folder);
    let passed = ask(&mut serve, "done", json!({}));
    assert_eq!(passed["ok"], true, "{passed}");
    assert_ne!(passed["step"], "plan", "{passed}");
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 0);
}

/// The plan packet names the add-and-commit command up front. It is the command that the
/// `uncommitted-changes` refusal gives, for the run folder instead of the listed paths. The
/// guard allows it, and after it runs, `done` passes.
#[test]
fn plan_packet_names_the_refusal_commit_command() {
    let (repo, mut serve, started) = start_shape_plan("plan-packet-commit-command", true);
    let run = started["run"].as_str().unwrap();
    let folder = format!(".adlc/changes/{run}");
    let instruction = started["instruction"].as_str().unwrap();
    let packet_command = instruction
        .split("For the whole run folder, that command is `")
        .nth(1)
        .and_then(|rest| rest.split('`').next())
        .unwrap_or_else(|| panic!("no commit command in the plan packet: {instruction}"))
        .to_owned();
    let refusal = ask(&mut serve, "done", json!({}));
    assert_eq!(
        refusal["refusal"]["code"], "uncommitted-changes",
        "{refusal}"
    );
    let next = refusal["refusal"]["next"].as_str().unwrap();
    let refusal_command: Vec<&str> = next.split('`').skip(1).step_by(2).collect();
    assert_eq!(refusal_command.len(), 1, "{next}");
    let refusal_command = refusal_command[0];
    let words = refusal_command
        .strip_prefix("git add -- ")
        .and_then(|rest| rest.split(" && ").next())
        .unwrap_or_else(|| panic!("unexpected refusal command: {refusal_command}"));
    assert!(words.contains(&folder), "{refusal_command}");
    assert_eq!(
        packet_command.replace(&folder, "<paths>"),
        refusal_command.replace(words, "<paths>"),
        "packet: {packet_command}\nrefusal: {refusal_command}"
    );
    let allowed = ask(
        &mut serve,
        "tool-before",
        json!({"tool":"bash","args":{"command":packet_command}}),
    );
    assert_eq!(allowed["decision"], "allow", "{allowed}");
    let out = Command::new("sh")
        .current_dir(&repo)
        .args(["-c", &packet_command])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{packet_command}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let passed = ask(&mut serve, "done", json!({}));
    assert_eq!(passed["ok"], true, "{passed}");
    assert_ne!(passed["step"], "plan", "{passed}");
}

#[test]
fn planning_dirty_early_refusal_keeps_marker() {
    let (repo, mut serve, started) = start_shape_plan("planning-dirty-early", true);
    let run = started["run"].as_str().unwrap();
    let signals = repo.join(format!(".git/adlc-next/runs/{run}/signals.json"));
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
    let (repo, mut serve, started) = start_shape_plan("planning-dirty-pass", true);
    let run = started["run"].as_str().unwrap();
    let folder = format!(".adlc/changes/{run}");
    let state_path = repo.join(format!(".git/adlc-next/runs/{run}/state.json"));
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
fn planning_dirty_questions_and_approval_count_repeats() {
    let (repo, mut serve, started) = start_shape_plan("planning-dirty-stages", true);
    let run = started["run"].as_str().unwrap();
    let folder = format!(".adlc/changes/{run}");
    let spec = repo.join(&folder).join("spec.md");
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    support::planning::commit(&repo, &folder);
    let packet = ask(&mut serve, "done", json!({}));
    assert_eq!(packet["step"], "questions", "{packet}");
    let revised =
        support::planning::SPEC.replace("Rows export as plain text.", "Rows export as CSV.");
    std::fs::write(&spec, &revised).unwrap();
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 0);
    let repeat = ask(&mut serve, "done", json!({}));
    assert_eq!(
        repeat["refusal"]["message"], first["refusal"]["message"],
        "{repeat}"
    );
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 1);
    support::planning::commit(&repo, &folder);
    let packet = ask(&mut serve, "done", json!({}));
    assert_eq!(packet["step"], "plan-approval", "{packet}");
    struct Yes;
    impl adlc_core::approve::Confirm for Yes {
        fn confirm(&mut self, _: &str, _: &str) -> bool {
            true
        }
    }
    adlc_core::approve::approve(&adlc_core::git::discover(&repo).unwrap(), run, &mut Yes).unwrap();
    ask(&mut serve, "next", json!({}));
    std::fs::write(
        &spec,
        revised.replace("Reuse the existing line writer.", "Write a TSV writer."),
    )
    .unwrap();
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 0);
    let repeat = ask(&mut serve, "done", json!({}));
    assert_eq!(
        repeat["refusal"]["message"], first["refusal"]["message"],
        "{repeat}"
    );
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 1);
    support::planning::commit(&repo, &folder);
    let packet = ask(&mut serve, "done", json!({}));
    assert_eq!(packet["step"], "premortem", "{packet}");
    let packet = ask(&mut serve, "done", json!({}));
    assert_eq!(packet["step"], "test-first", "{packet}");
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
    let folder = format!(".adlc/changes/{run}");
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

#[test]
fn draft_from_brief_shape_passes_plan_on_first_done() {
    let (repo, mut serve, started) = start_shape_plan("first-done-brief-shape", true);
    let run = started["run"].as_str().unwrap();
    let dir = repo.join(format!(".git/adlc-next/runs/{run}"));
    let mut draft = brief_shape(&started);
    let signals: Value =
        serde_json::from_slice(&std::fs::read(dir.join("signals.json")).unwrap()).unwrap();
    assert_eq!(draft["signals"], signals["signals"]);
    let brief = started["dispatch"]["brief"].as_str().unwrap();
    assert!(
        !brief.contains("Record synthetic planning fields"),
        "{brief}"
    );
    assert!(brief.contains("request.txt"), "{brief}");
    assert!(brief.split_whitespace().count() <= 300, "{brief}");
    draft["title"] = json!("Synthetic plan");
    draft["request"]["text"] = json!("Record synthetic planning fields");
    draft["scope"] = json!(["src/**"]);
    assert!(
        !draft["steps"]
            .as_array()
            .unwrap()
            .contains(&json!("pull-request"))
    );
    let folder = format!(".adlc/changes/{run}");
    let path = repo.join(&folder).join("ticket.json");
    let bytes = draft.to_string().into_bytes();
    std::fs::write(&path, &bytes).unwrap();
    support::planning::commit(&repo, &folder);
    let reply = ask(&mut serve, "done", json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_ne!(reply["step"], "plan", "{reply}");
    assert!(git(&repo, &["status", "--porcelain", "--", &folder]).is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(
        std::fs::read(dir.join("ticket-sealed.json")).unwrap(),
        bytes
    );
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    assert!(!log.contains("run-fields-updated"), "{log}");
}

/// Contract 7.2, "The commit flow for a new plan": the planner returns uncommitted, the
/// coordinator commits with the packet's command and the first `done` passes.
#[test]
fn plan_step_that_follows_the_brief_passes_done_first() {
    let (repo, mut serve, started) = start_shape_plan("plan-follows-brief", true);
    let run = started["run"].as_str().unwrap();
    let folder = format!(".adlc/changes/{run}");
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let instruction = started["instruction"].as_str().unwrap();
    let brief = started["dispatch"]["brief"].as_str().unwrap();
    assert!(
        brief.contains("Return uncommitted; coordinator commits, calls done."),
        "{brief}"
    );
    let commit_at = instruction
        .find("commit the run folder")
        .unwrap_or_else(|| panic!("{instruction}"));
    let done_at = instruction
        .find("then call done")
        .unwrap_or_else(|| panic!("{instruction}"));
    assert!(commit_at < done_at, "{instruction}");
    // The planner fills the brief's ticket shape and keeps its run fields.
    let mut draft = brief_shape(&started);
    draft["title"] = json!("Synthetic plan");
    draft["request"]["text"] = json!("Record synthetic planning fields");
    draft["scope"] = json!(["src/**"]);
    std::fs::write(repo.join(&folder).join("ticket.json"), draft.to_string()).unwrap();
    agent_commit(&mut serve, &repo, instruction, &folder);
    let reply = ask(&mut serve, "done", json!({"step":"plan"}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_ne!(reply["step"], "plan", "{reply}");
    assert!(git(&repo, &["status", "--porcelain", "--", &folder]).is_empty());
    assert_eq!(
        git(
            &repo,
            &["rev-list", "--count", &format!("{}..HEAD", base.trim())]
        )
        .trim(),
        "1"
    );
}

/// Contract 7.2, "The commit flow for a new plan": the coordinator commits before each
/// `done`. A step-check refusal after a commit means fix, commit again and call `done`
/// again; an uncommitted fix never counts.
#[test]
fn coordinator_commits_before_each_plan_done() {
    let (repo, mut serve, started) = start_shape_plan("commit-each-plan-done", true);
    let run = started["run"].as_str().unwrap();
    let folder = format!(".adlc/changes/{run}");
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let instruction = started["instruction"].as_str().unwrap();
    let brief = started["dispatch"]["brief"].as_str().unwrap();
    assert!(
        instruction.contains("When the planner returns, commit the run folder"),
        "{instruction}"
    );
    assert!(
        brief.contains("Return uncommitted; coordinator commits, calls done."),
        "{brief}"
    );
    assert!(instruction.contains("After any other refusal, fix the plan files, commit them"));
    // The planner fills the brief's ticket shape and keeps its run fields.
    let mut draft = brief_shape(&started);
    draft["title"] = json!("Synthetic plan");
    draft["request"]["text"] = json!("Record synthetic planning fields");
    draft["scope"] = json!(["src/**"]);
    std::fs::write(repo.join(&folder).join("ticket.json"), draft.to_string()).unwrap();
    let spec = repo.join(&folder).join("spec.md");
    std::fs::write(&spec, "# Incomplete\n").unwrap();
    agent_commit(&mut serve, &repo, instruction, &folder);
    let invalid = ask(&mut serve, "done", json!({"step":"plan"}));
    assert_eq!(invalid["refusal"]["code"], "not-ready", "{invalid}");
    assert!(
        !invalid["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("commit"),
        "{invalid}"
    );
    std::fs::write(&spec, support::planning::SPEC).unwrap();

    // The fix counts only once it is committed.
    let dirty = ask(&mut serve, "done", json!({"step":"plan"}));
    assert_eq!(dirty["refusal"]["code"], "uncommitted-changes", "{dirty}");
    let spec_path = format!("{folder}/spec.md");
    agent_commit(
        &mut serve,
        &repo,
        dirty["refusal"]["next"].as_str().unwrap(),
        &spec_path,
    );
    let retry = ask(&mut serve, "done", json!({"step":"plan"}));
    assert_eq!(retry["ok"], true, "{retry}");
    assert_ne!(retry["step"], "plan", "{retry}");
    assert_eq!(
        git(
            &repo,
            &["rev-list", "--count", &format!("{}..HEAD", base.trim())]
        )
        .trim(),
        "2"
    );
    assert!(git(&repo, &["status", "--porcelain", "--", &folder]).is_empty());
}

#[test]
fn draft_with_other_run_fields_is_refused_once_then_passes() {
    let (repo, mut serve, started) = start_shape_plan("first-done-other-fields", true);
    let run = started["run"].as_str().unwrap();
    let folder = format!(".adlc/changes/{run}");
    support::planning::commit(&repo, &folder);
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    assert!(
        first["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("the core has updated the run fields"),
        "{first}"
    );
    let log =
        std::fs::read_to_string(repo.join(format!(".git/adlc-next/runs/{run}/log.jsonl"))).unwrap();
    let last: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(last["cause"], "run-fields-updated", "{last}");
    support::planning::commit(&repo, &folder);
    let reply = ask(&mut serve, "done", json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_ne!(reply["step"], "plan", "{reply}");
    assert!(git(&repo, &["status", "--porcelain", "--", &folder]).is_empty());
}

#[test]
fn planner_added_signal_still_rewrites_once() {
    let (repo, mut serve, started) = start_shape_plan("brief-added-signal", false);
    let run = started["run"].as_str().unwrap();
    let mut draft = brief_shape(&started);
    draft["title"] = json!("Synthetic plan");
    draft["request"]["text"] = json!("Record synthetic planning fields");
    draft["scope"] = json!(["src/**"]);
    draft["signals"].as_array_mut().unwrap().push(json!({
        "id":"behavior-change","from":"request","reason":"Synthetic behavior change"
    }));
    let folder = format!(".adlc/changes/{run}");
    let path = repo.join(&folder).join("ticket.json");
    std::fs::write(&path, draft.to_string()).unwrap();
    support::planning::commit(&repo, &folder);
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    let rewritten: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(
        rewritten["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "behavior-change")
    );
    let next = ask(&mut serve, "next", json!({}));
    let shape = brief_shape(&next);
    for field in ["signals", "steps", "size", "tests"] {
        assert_eq!(shape[field], rewritten[field], "{field}");
    }
    support::planning::commit(&repo, &folder);
    let reply = ask(&mut serve, "done", json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_ne!(reply["step"], "plan", "{reply}");
}

#[test]
fn inline_shape_is_filled_last_and_counted_before_request_truncation() {
    use adlc_core::steps::{Dispatch, DispatchInput};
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
        "Original request",
        Path::new("state/request.txt"),
        &shape,
    );
    assert!(brief.ends_with(&shape), "{brief}");
    assert!(brief.split_whitespace().count() <= 293, "{brief}");
    assert!(brief.contains("other/change.txt"), "{brief}");
    assert!(brief.contains("Synthetic change"), "{brief}");
    assert!(brief.contains("change cut at"), "{brief}");
}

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
        r#"{"signing":{"mode":"unsigned"}}"#,
    )
    .unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "Synthetic base"]);
    let verdict = json!({"verdicts":[
        {"signal":"behavior-change","verdict":"add","reason":"New behavior"},
        {"signal":"unclear-request","verdict":"add","reason":"Owner checks plan"}
    ]});
    let stub = Stub::start(vec![Response::json(
        200,
        json!({
            "model":"synthetic/judge","choices":[{"message":{"content":verdict.to_string()}}],
            "usage":{"prompt_tokens":1,"completion_tokens":1}
        }),
    )]);
    let key = ["synthetic", "key"].join("-");
    let mut serve = Serve::start_with_env(
        Path::new(support::BIN),
        &repo,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            (adlc_models::GatewayProvider::BASE_ENV, &stub.url()),
            (adlc_models::ApiKey::ENV, &key),
        ],
    )
    .unwrap();
    let started = ask(
        &mut serve,
        "start",
        json!({"request":"Record synthetic planning fields"}),
    );
    let run = started["run"].as_str().unwrap();
    assert_eq!(started["step"], "plan", "{started}");
    support::planning::write_plan(&repo, run);
    if commit {
        support::planning::commit(&repo, &format!(".adlc/changes/{run}"));
    }
    let reply = ask(&mut serve, "done", json!({}));
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    let path = repo.join(format!(".git/adlc-next/runs/{run}/log.jsonl"));
    let text = std::fs::read_to_string(path).unwrap();
    serde_json::from_str(text.lines().last().unwrap()).unwrap()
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

// These are the agent's commands, not a commit-everything helper. Each must
// appear in the packet or refusal and pass the same hook the adapter uses.
fn agent_commit(serve: &mut Serve, repo: &Path, text: &str, folder: &str) {
    for args in [
        vec!["add", "--", folder],
        vec![
            "commit",
            "-m",
            "chore(plan): update plan files",
            "--",
            folder,
        ],
    ] {
        let command = if args[0] == "add" {
            format!("git add -- {folder}")
        } else {
            format!("git commit -m \"chore(plan): update plan files\" -- {folder}")
        };
        assert!(
            text.contains(&command),
            "Command missing from instructions: {command}\n{text}"
        );
        let allowed = ask(
            serve,
            "tool-before",
            json!({"tool":"bash","args":{"command":command}}),
        );
        assert_eq!(allowed["decision"], "allow", "{allowed}");
        git(repo, &args);
    }
}

fn finish_dirty(serve: &mut Serve, repo: &Path, run: &str, step: &str) -> Value {
    let folder = format!(".adlc/changes/{run}");
    let ticket = repo.join(&folder).join("ticket.json");
    let signals = repo.join(format!(".git/adlc-next/runs/{run}/signals.json"));
    let first = ask(serve, "done", json!({"step":step}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    let ticket_bytes = std::fs::read(&ticket).unwrap();
    let signal_bytes = std::fs::read(&signals).unwrap();
    assert_eq!(ask(serve, "status", json!({}))["flail"]["count"], 0);
    assert_eq!(ask(serve, "next", json!({}))["step"], step);
    // The refusal gives one add-and-commit command for the paths it lists, and the guard
    // allows it as one call.
    let next = first["refusal"]["next"].as_str().unwrap();
    let one = next.split('`').nth(1).unwrap();
    assert!(
        one.starts_with(&format!("git add -- {folder}/")) && one.contains(" && git commit -m "),
        "{first}"
    );
    let allowed = ask(
        serve,
        "tool-before",
        json!({"tool":"bash","args":{"command":one,"workdir":repo}}),
    );
    assert_eq!(allowed["decision"], "allow", "{one}: {allowed}");
    agent_commit(
        serve,
        repo,
        first["refusal"]["next"].as_str().unwrap(),
        &folder,
    );
    let packet = ask(serve, "done", json!({"step":step}));
    assert_eq!(std::fs::read(&ticket).unwrap(), ticket_bytes);
    assert_eq!(std::fs::read(&signals).unwrap(), signal_bytes);
    assert!(git(repo, &["status", "--porcelain", "--", &folder]).is_empty());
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
fn agent_commits_planning_files_before_test_first() {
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
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"cargo test --offline"}}"#,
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
    let verdict = json!({"verdicts":[
        {"signal":"behavior-change","verdict":"add","reason":"New behavior"},
        {"signal":"unclear-request","verdict":"add","reason":"Owner checks plan"}
    ]});
    let stub = Stub::start(vec![Response::json(
        200,
        json!({"model":"synthetic/judge","choices":[{"message":{"content":verdict.to_string()}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}),
    )]);
    let key = ["synthetic", "key"].join("-");
    let mut serve = Serve::start_with_env(
        Path::new(support::BIN),
        &repo,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            (adlc_models::GatewayProvider::BASE_ENV, &stub.url()),
            (adlc_models::ApiKey::ENV, &key),
        ],
    )
    .unwrap();
    let started = ask(&mut serve, "start", json!({"request":"Add double helper"}));
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap();
    support::planning::write_plan(&repo, run);
    let folder = format!(".adlc/changes/{run}");
    let spec = support::planning::SPEC.replace("cargo test", "cargo test --offline doubles");
    std::fs::write(repo.join(&folder).join("spec.md"), &spec).unwrap();
    let ticket = repo.join(&folder).join("ticket.json");
    let signals = repo.join(format!(".git/adlc-next/runs/{run}/signals.json"));
    let first = ask(&mut serve, "done", json!({"step":"plan"}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    assert!(
        first["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains(&folder)
    );
    let ticket_bytes = std::fs::read(&ticket).unwrap();
    let signal_bytes = std::fs::read(&signals).unwrap();
    assert_eq!(ask(&mut serve, "status", json!({}))["flail"]["count"], 0);
    agent_commit(
        &mut serve,
        &repo,
        first["refusal"]["next"].as_str().unwrap(),
        &folder,
    );
    let mut packet = ask(&mut serve, "done", json!({"step":"plan"}));
    assert_eq!(std::fs::read(&ticket).unwrap(), ticket_bytes);
    assert_eq!(std::fs::read(&signals).unwrap(), signal_bytes);
    assert!(git(&repo, &["status", "--porcelain", "--", &folder]).is_empty());
    assert_eq!(packet["step"], "questions", "{packet}");
    std::fs::write(
        repo.join(&folder).join("spec.md"),
        spec.replace("Rows export as plain text.", "Rows export as CSV."),
    )
    .unwrap();
    packet = finish_dirty(&mut serve, &repo, run, "questions");
    assert_eq!(packet["step"], "plan-approval", "{packet}");
    assert!(git(&repo, &["status", "--porcelain", "--", &folder]).is_empty());
    // Approval is the owner's action, outside the agent's governed tools.
    struct Yes;
    impl adlc_core::approve::Confirm for Yes {
        fn confirm(&mut self, _: &str, _: &str) -> bool {
            true
        }
    }
    adlc_core::approve::approve(&adlc_core::git::discover(&repo).unwrap(), run, &mut Yes).unwrap();
    ask(&mut serve, "next", json!({}));
    // The Appendix is not covered text, so this edit keeps the owner's approval.
    std::fs::write(
        repo.join(&folder).join("spec.md"),
        spec.replace("Rows export as plain text.", "Rows export as CSV.")
            .replace("Reuse the existing line writer.", "Write a TSV writer."),
    )
    .unwrap();
    packet = finish_dirty(&mut serve, &repo, run, "plan-approval");
    assert_eq!(packet["step"], "premortem", "{packet}");
    packet = ask(&mut serve, "done", json!({}));
    assert_eq!(packet["step"], "test-first", "{packet}");
    assert!(git(&repo, &["status", "--porcelain", "--", &folder]).is_empty());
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
    for command in [
        "git commit -m \"Build\" -- tests/double.rs",
        "git add -- tests",
    ] {
        let denied = ask(
            &mut serve,
            "tool-before",
            json!({"tool":"bash","args":{"command":command,"workdir":repo.path}}),
        );
        assert_eq!(denied["decision"], "deny", "{denied}");
        assert!(
            denied["reason"]
                .as_str()
                .unwrap()
                .contains("is frozen or may contain frozen paths"),
            "{denied}"
        );
        assert!(
            denied["next"]
                .as_str()
                .unwrap()
                .contains("Name changed files"),
            "{denied}"
        );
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
