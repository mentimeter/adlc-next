//! Contract 7.2: an agent relays the owner's chat approval.
use adlc_conformance::core::{self, Serve};
use serde_json::{Value, json};
use std::time::Duration;

use crate::fixture;

fn ask(serve: &mut Serve, id: u32, op: &str, extra: Value) -> Value {
    ask_as(serve, "owner", id, op, extra)
}

fn ask_as(serve: &mut Serve, session: &str, id: u32, op: &str, mut extra: Value) -> Value {
    extra["id"] = json!(id);
    extra["session"] = json!(session);
    extra["op"] = json!(op);
    serve
        .ask(&extra.to_string(), Duration::from_secs(30))
        .unwrap()
}

fn approval_packet(repo: &fixture::Repo, serve: &mut Serve) -> (String, Value) {
    approval_packet_with_prompt(repo, serve, true)
}

fn approval_packet_with_prompt(
    repo: &fixture::Repo,
    serve: &mut Serve,
    prompt: bool,
) -> (String, Value) {
    let started = ask(
        serve,
        1,
        "start",
        json!({"request":"Export synthetic rows","capabilities":{"approvalPrompt":prompt}}),
    );
    let run = started["run"].as_str().unwrap().to_owned();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    let change = repo.0.join(&folder);
    std::fs::create_dir_all(&change).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(
        change.join("spec.md"),
        include_str!("../../../adlc-ticket/tests/fixtures/specs/listed.md"),
    )
    .unwrap();
    fixture::git(&repo.0, &["add", "--", &folder]);
    fixture::git(
        &repo.0,
        &[
            "commit",
            "-qm",
            "chore(plan): synthetic plan",
            "--",
            &folder,
        ],
    );
    let mut reply = ask(serve, 2, "done", json!({}));
    if reply["refusal"]["code"] == "uncommitted-changes" {
        fixture::git(&repo.0, &["add", "--", &folder]);
        fixture::git(
            &repo.0,
            &[
                "commit",
                "-qm",
                "chore(plan): synthetic run fields",
                "--",
                &folder,
            ],
        );
        reply = ask(serve, 3, "done", json!({}));
    }
    assert_eq!(reply["step"], "questions", "{reply}");
    let packet = ask(serve, 4, "done", json!({}));
    assert_eq!(packet["step"], "plan-approval", "{packet}");
    (run, packet)
}

fn approved_chat(reply: &str, name: &str) {
    let Some(bin) = core::bin_or_skip(name) else {
        return;
    };
    let repo = setup_repo(CONFIG);
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let (run, packet) = approval_packet(&repo, &mut serve);
    let id = packet["questions"][0]["id"].as_str().unwrap();
    let approved = ask(
        &mut serve,
        5,
        "approve",
        json!({"question":id,"reply":reply}),
    );
    assert_eq!(approved["ok"], true, "{approved}");
    let reference = fixture::git(
        &repo.0,
        &[
            "for-each-ref",
            "--format=%(refname)",
            &format!("refs/adlc/cert/{run}"),
        ],
    );
    assert!(
        !reference.is_empty(),
        "approval must write a statement: {approved}"
    );
    let reference = format!("refs/adlc/cert/{run}");
    let message = fixture::git(&repo.0, &["show", "-s", "--format=%B", &reference]);
    assert!(message.contains("Adlc-Actor: person"), "{message}");
    assert!(message.contains("Adlc-Approval-Source: chat"), "{message}");
    let statement: Value = serde_json::from_str(&fixture::git(
        &repo.0,
        &["show", &format!("{reference}:statement.json")],
    ))
    .unwrap();
    assert_eq!(
        statement["predicate"]["step"], "plan-approval",
        "{statement}"
    );
    let log = std::fs::read_to_string(repo.0.join(format!(".git/adlc-next/runs/{run}/log.jsonl")))
        .unwrap();
    let entries: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let event = entries
        .iter()
        .find(|event| event["event"] == "plan-approved")
        .unwrap();
    assert_eq!(event["source"], "agent-relayed");
    assert_eq!(event["words"], reply);
    assert!(event.get("judge").is_none(), "{event}");
    let before = cert_ref(&repo, &run);
    let replay = ask(
        &mut serve,
        6,
        "approve",
        json!({"question":id,"reply":reply}),
    );
    assert_eq!(replay["ok"], false, "{replay}");
    assert_eq!(cert_ref(&repo, &run), before, "{replay}");
    assert_eq!(
        events(&repo, &run)
            .iter()
            .filter(|entry| entry["event"] == "plan-approved")
            .count(),
        1
    );
    let next = ask(&mut serve, 7, "done", json!({}));
    assert!(
        next["ok"] == true && next["step"] != "plan-approval",
        "{next}"
    );
}

fn setup_repo(config: &str) -> fixture::Repo {
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(".adlc/config.json", config);
    repo
}

const CONFIG: &str = r#"{"signing":{"mode":"unsigned","emailDomain":"example.org"},"test":{"command":"git status --short"}}"#;

fn cert_ref(repo: &fixture::Repo, run: &str) -> String {
    fixture::git(
        &repo.0,
        &[
            "for-each-ref",
            "--format=%(objectname)",
            &format!("refs/adlc/cert/{run}"),
        ],
    )
}

fn events(repo: &fixture::Repo, run: &str) -> Vec<Value> {
    std::fs::read_to_string(repo.0.join(format!(".git/adlc-next/runs/{run}/log.jsonl")))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn plain_chat_approval_signs_without_nonce_or_judge() {
    approved_chat(
        "looks good, go",
        "plain_chat_approval_signs_without_nonce_or_judge",
    );
}

#[test]
fn late_form_answer_relayed_from_chat_signs() {
    approved_chat("Approve", "late_form_answer_relayed_from_chat_signs");
}

#[test]
fn log_scrubs_and_caps_relayed_words_everywhere() {
    let Some(bin) = core::bin_or_skip("log_scrubs_and_caps_relayed_words_everywhere") else {
        return;
    };
    let repo = setup_repo(CONFIG);
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let (run, packet) = approval_packet(&repo, &mut serve);
    let id = packet["questions"][0]["id"].as_str().unwrap();
    let secret = ["gh", "p", "_", &"x".repeat(36)].concat();
    let words = format!("Looks good {secret} {}", "z".repeat(500));
    let reply = ask(
        &mut serve,
        5,
        "approve",
        json!({"question":id,"reply":words}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(!cert_ref(&repo, &run).is_empty(), "{reply}");
    let log = std::fs::read_to_string(repo.0.join(format!(".git/adlc-next/runs/{run}/log.jsonl")))
        .unwrap();
    assert!(!log.contains(&secret), "raw credential in run log");
    assert!(!log.contains(&words), "raw owner words in run log");
    assert!(
        !log.contains(&"z".repeat(301)),
        "oversize owner words in run log"
    );
    let entries = events(&repo, &run);
    let event = entries
        .iter()
        .find(|entry| entry["event"] == "plan-approved")
        .unwrap();
    let logged = event["words"].as_str().unwrap();
    assert_eq!(event["source"], "agent-relayed");
    assert!(logged.contains("[redacted]"), "{event}");
    assert!(logged.chars().count() <= 300, "{event}");
    assert!(logged.ends_with('…'), "{event}");
    assert!(event.get("judge").is_none(), "{event}");
}

#[test]
fn stale_id_after_plan_revision_names_current_id_and_signs_nothing() {
    let Some(bin) =
        core::bin_or_skip("stale_id_after_plan_revision_names_current_id_and_signs_nothing")
    else {
        return;
    };
    let repo = setup_repo(CONFIG);
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let (run, packet) = approval_packet(&repo, &mut serve);
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let old_id = packet["questions"][0]["id"].as_str().unwrap();
    let change = ask(
        &mut serve,
        5,
        "answer",
        json!({"question":old_id,"text":"change"}),
    );
    let followup = change["questions"][0]["id"].as_str().unwrap();
    let answered = ask(
        &mut serve,
        6,
        "answer",
        json!({"question":followup,"text":"Keep rows compact"}),
    );
    assert_eq!(answered["ok"], true, "{answered}");
    let spec = format!(".adlc/changes/{run_folder}/spec.md");
    let path = repo.0.join(&spec);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        path,
        text.replace("Rows are exported.", "Rows are compact."),
    )
    .unwrap();
    fixture::git(&repo.0, &["add", "--", &spec]);
    fixture::git(
        &repo.0,
        &["commit", "-qm", "chore(plan): revise plan", "--", &spec],
    );
    let revised = ask(&mut serve, 7, "done", json!({}));
    assert_eq!(revised["step"], "plan-approval", "{revised}");
    let current_id = revised["questions"][0]["id"].as_str().unwrap();
    assert_ne!(old_id, current_id, "{revised}");
    let before = cert_ref(&repo, &run);
    let refused = ask(
        &mut serve,
        8,
        "approve",
        json!({"question":old_id,"reply":"approve"}),
    );
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(refused.to_string().contains(current_id), "{refused}");
    assert_eq!(cert_ref(&repo, &run), before, "{refused}");
    assert!(
        !events(&repo, &run)
            .iter()
            .any(|entry| entry["event"] == "plan-approved")
    );
    let approved = ask(
        &mut serve,
        9,
        "approve",
        json!({"question":current_id,"reply":"approve"}),
    );
    assert_eq!(approved["ok"], true, "{approved}");
    assert_ne!(cert_ref(&repo, &run), before, "{approved}");
}

#[test]
fn changed_covered_plan_cannot_use_an_open_old_question() {
    let Some(bin) = core::bin_or_skip("changed_covered_plan_cannot_use_an_open_old_question")
    else {
        return;
    };
    let repo = setup_repo(CONFIG);
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let (run, packet) = approval_packet(&repo, &mut serve);
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let id = packet["questions"][0]["id"].as_str().unwrap();
    let spec = format!(".adlc/changes/{run_folder}/spec.md");
    let path = repo.0.join(&spec);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        path,
        text.replace("Rows are exported.", "Rows are compact."),
    )
    .unwrap();
    fixture::git(&repo.0, &["add", "--", &spec]);
    fixture::git(
        &repo.0,
        &[
            "commit",
            "-qm",
            "chore(plan): change covered plan",
            "--",
            &spec,
        ],
    );
    let before = cert_ref(&repo, &run);
    let refused = ask(
        &mut serve,
        5,
        "approve",
        json!({"question":id,"reply":"approve"}),
    );
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(cert_ref(&repo, &run), before, "{refused}");
    assert!(
        !events(&repo, &run)
            .iter()
            .any(|entry| entry["event"] == "plan-approved")
    );
}

#[test]
fn team_review_failure_cannot_be_bypassed_by_relay() {
    let Some(bin) = core::bin_or_skip("team_review_failure_cannot_be_bypassed_by_relay") else {
        return;
    };
    let repo = setup_repo(
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"},"planReview":{"team":true,"reviewers":["reader"]}}"#,
    );
    let mut serve = Serve::start_with_env(
        &bin,
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("GH_TOKEN", ""),
            ("GITHUB_TOKEN", ""),
        ],
    )
    .unwrap();
    let (run, packet) = approval_packet(&repo, &mut serve);
    assert_eq!(packet["planReview"]["state"], "failed", "{packet}");
    assert!(packet["approvalPrompt"].is_null(), "{packet}");
    let id = packet["questions"][0]["id"].as_str().unwrap();
    let before = cert_ref(&repo, &run);
    let refused = ask(
        &mut serve,
        5,
        "approve",
        json!({"question":id,"reply":"approve"}),
    );
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(
        refused["refusal"]["code"], "team-review-pending",
        "{refused}"
    );
    assert_eq!(refused["refusal"]["audience"], "owner", "{refused}");
    assert_eq!(cert_ref(&repo, &run), before, "{refused}");
    assert!(
        !events(&repo, &run)
            .iter()
            .any(|entry| entry["event"] == "plan-approved")
    );
}

#[test]
fn eval_process_cannot_relay_person_approval() {
    let Some(bin) = core::bin_or_skip("eval_process_cannot_relay_person_approval") else {
        return;
    };
    let repo = setup_repo(CONFIG);
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let (run, packet) = approval_packet(&repo, &mut serve);
    let id = packet["questions"][0]["id"].as_str().unwrap();
    let before = cert_ref(&repo, &run);
    drop(serve);
    let folder = repo.0.with_extension("eval");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();
    let config = folder.join("config.json");
    std::fs::write(
        &config,
        r#"{"schema":"adlc.eval/1","planApproval":{"policy":"stop"}}"#,
    )
    .unwrap();
    let mut eval = Serve::start_with_env(
        &bin,
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_NEXT_EVAL", config.to_str().unwrap()),
        ],
    )
    .unwrap();
    let refused = ask(
        &mut eval,
        5,
        "approve",
        json!({"question":id,"reply":"approve"}),
    );
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["refusal"]["code"], "eval-approval", "{refused}");
    assert_eq!(cert_ref(&repo, &run), before, "{refused}");
    assert!(
        !events(&repo, &run)
            .iter()
            .any(|entry| entry["event"] == "plan-approved")
    );
    drop(eval);
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn approval_packet_and_refusal_keep_owner_in_chat_and_shell_guard_stays() {
    let Some(bin) =
        core::bin_or_skip("approval_packet_and_refusal_keep_owner_in_chat_and_shell_guard_stays")
    else {
        return;
    };
    let repo = setup_repo(CONFIG);
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let (run, packet) = approval_packet(&repo, &mut serve);
    let instruction = packet["instruction"].as_str().unwrap().to_lowercase();
    assert!(!instruction.contains("terminal"), "{packet}");
    assert!(
        !instruction.contains("plain chat approval signs nothing"),
        "{packet}"
    );
    assert!(
        instruction.contains("approve")
            && instruction.contains("reply")
            && instruction.contains("question"),
        "{packet}"
    );
    let id = packet["questions"][0]["id"].as_str().unwrap();
    let refused = ask(
        &mut serve,
        5,
        "answer",
        json!({"question":id,"text":"approve"}),
    );
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(
        !refused["refusal"]
            .to_string()
            .to_lowercase()
            .contains("terminal"),
        "{refused}"
    );
    let guarded = ask(
        &mut serve,
        6,
        "tool-before",
        json!({"tool":"bash","args":{"command":"adlc-next approve"}}),
    );
    assert_eq!(guarded["decision"], "deny", "{guarded}");
    assert!(cert_ref(&repo, &run).is_empty(), "{guarded}");
}

#[test]
fn chat_approval_does_not_require_a_prompt_capability() {
    let Some(bin) = core::bin_or_skip("chat_approval_does_not_require_a_prompt_capability") else {
        return;
    };
    let repo = setup_repo(CONFIG);
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let (run, packet) = approval_packet_with_prompt(&repo, &mut serve, false);
    assert!(packet["approvalPrompt"].is_null(), "{packet}");
    let id = packet["questions"][0]["id"].as_str().unwrap();
    let approved = ask(
        &mut serve,
        5,
        "approve",
        json!({"question":id,"reply":"looks good, go"}),
    );
    assert_eq!(approved["ok"], true, "{approved}");
    assert!(!cert_ref(&repo, &run).is_empty(), "{approved}");
    let next = ask(&mut serve, 6, "done", json!({}));
    assert!(
        next["ok"] == true && next["step"] != "plan-approval",
        "{next}"
    );
}

#[test]
fn relay_requires_nonempty_question_and_reply() {
    let Some(bin) = core::bin_or_skip("relay_requires_nonempty_question_and_reply") else {
        return;
    };
    let repo = setup_repo(CONFIG);
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let (run, packet) = approval_packet(&repo, &mut serve);
    let id = packet["questions"][0]["id"].as_str().unwrap();
    let before = cert_ref(&repo, &run);
    for (i, input) in [
        json!({"reply":"approve"}),
        json!({"question":" ","reply":"approve"}),
        json!({"question":id}),
        json!({"question":id,"reply":" \n "}),
    ]
    .into_iter()
    .enumerate()
    {
        let refused = ask(&mut serve, 5 + i as u32, "approve", input);
        assert_eq!(refused["ok"], false, "{refused}");
        assert_eq!(cert_ref(&repo, &run), before, "{refused}");
        assert!(
            !events(&repo, &run)
                .iter()
                .any(|entry| entry["event"] == "plan-approved")
        );
    }
    let approved = ask(
        &mut serve,
        9,
        "approve",
        json!({"question":id,"reply":"approve"}),
    );
    assert_eq!(approved["ok"], true, "{approved}");
    assert_ne!(cert_ref(&repo, &run), before, "{approved}");
}

#[test]
fn only_holder_or_ancestor_can_relay_approval() {
    let Some(bin) = core::bin_or_skip("only_holder_or_ancestor_can_relay_approval") else {
        return;
    };
    let repo = setup_repo(CONFIG);
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let (run, packet) = approval_packet(&repo, &mut serve);
    let id = packet["questions"][0]["id"].as_str().unwrap();
    let linked = ask_as(
        &mut serve,
        "owner",
        5,
        "tool-before",
        json!({"parentSession":"ancestor","tool":"read","args":{"filePath":"base.txt"}}),
    );
    assert_eq!(linked["decision"], "allow", "{linked}");
    let before = cert_ref(&repo, &run);
    let refused = ask_as(
        &mut serve,
        "unrelated",
        6,
        "approve",
        json!({"run":run,"question":id,"reply":"approve"}),
    );
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(cert_ref(&repo, &run), before, "{refused}");
    assert!(
        !events(&repo, &run)
            .iter()
            .any(|entry| entry["event"] == "plan-approved")
    );
    let approved = ask_as(
        &mut serve,
        "ancestor",
        7,
        "approve",
        json!({"run":run,"question":id,"reply":"approve"}),
    );
    assert_eq!(approved["ok"], true, "{approved}");
    assert_ne!(cert_ref(&repo, &run), before, "{approved}");
}
