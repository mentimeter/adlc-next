//! Contract 6, 7.2 and 13: recommendation refusals and visible away answers over Serve.
use crate::fixture;
use adlc_conformance::core::{self, Serve};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

fn ask(serve: &mut Serve, id: &mut u32, op: &str, mut extra: Value) -> Value {
    *id += 1;
    extra["id"] = json!(*id);
    extra["session"] = json!("owner");
    extra["op"] = json!(op);
    serve
        .ask(&extra.to_string(), Duration::from_secs(10))
        .unwrap()
}

pub fn recommendation_rule_and_status(bin: &Path) {
    let cases = [
        (
            json!({"options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}]}),
            Some("recommended is missing"),
        ),
        (
            json!({"options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],"recommended":["CSV","TSV"]}),
            Some("more than one"),
        ),
        (
            json!({"options":[{"label":"CSV","effect":"Rows use commas."},{"label":"CSV","effect":"Rows use commas too."}],"recommended":"CSV"}),
            Some("must match exactly one option"),
        ),
        (
            json!({"options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],"recommended":"JSON"}),
            Some("must match exactly one option"),
        ),
        (json!({"options":[]}), Some("recommended is missing")),
        (
            json!({"options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],"recommended":"CSV","reason":"first\nsecond"}),
            Some("reason must be one non-empty line"),
        ),
        (
            json!({"options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],"recommended":"CSV"}),
            None,
        ),
    ];
    for (mut question, refusal) in cases {
        let repo = fixture::Repo::new();
        std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
        repo.commit(
            ".adlc/config.json",
            r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
        );
        let settings = repo.0.join(".git/personal.json");
        std::fs::write(&settings, r#"{"owner":{"away":"5m"}}"#).unwrap();
        let mut serve = Serve::start_with_env(
            bin,
            &repo.0,
            &[
                ("ADLC_NEXT_STEP_TABLE", "builtin"),
                ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
            ],
        )
        .unwrap();
        let mut id = 0;
        let started = ask(
            &mut serve,
            &mut id,
            "start",
            json!({"request":"Export synthetic rows"}),
        );
        let run = started["run"].as_str().unwrap();
        let run_folder = adlc_evidence::run_folder::name(run, None);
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
        question["id"] = json!("D1");
        question["text"] = json!("Which format?");
        if question.get("reason").is_none() {
            question["reason"] = json!("Keeps rows portable.");
        }
        std::fs::write(change.join("questions.json"), json!([question]).to_string()).unwrap();
        fixture::git(&repo.0, &["add", "--", &folder]);
        fixture::git(&repo.0, &["commit", "-qm", "Synthetic plan", "--", &folder]);
        let mut reply = ask(&mut serve, &mut id, "done", json!({}));
        if reply["refusal"]["code"] == "uncommitted-changes" {
            fixture::git(&repo.0, &["add", "--", &folder]);
            fixture::git(
                &repo.0,
                &["commit", "-qm", "Synthetic run fields", "--", &folder],
            );
            reply = ask(&mut serve, &mut id, "done", json!({}));
        }
        assert_eq!(reply["step"], "questions", "{reply}");
        if let Some(reason) = refusal {
            let reply = ask(&mut serve, &mut id, "done", json!({}));
            assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
            let message = reply["refusal"]["message"].as_str().unwrap();
            assert!(
                message.contains("Question D1") && message.contains(reason),
                "{reply}"
            );
            assert!(
                reply["refusal"]["next"]
                    .as_str()
                    .unwrap()
                    .contains("recommended")
            );
        } else {
            assert_eq!(reply["questions"][0]["recommended"], "CSV");
            let state_path = repo.0.join(format!(".git/adlc-next/runs/{run}/state.json"));
            let mut state: Value =
                serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
            state["asked"]["D1"] = json!(1);
            std::fs::write(&state_path, state.to_string()).unwrap();
            let reply = ask(&mut serve, &mut id, "status", json!({}));
            let answer = &reply["awayAnswers"][0];
            assert_eq!(answer["question"], "D1");
            assert_eq!(answer["text"], "CSV");
            assert_eq!(answer["by"], "away");
            assert!(answer["at"].as_u64().unwrap() > 1);
        }
    }
}

#[test]
fn duplicate_ticket_keys_are_refused_before_sealing() {
    let Some(bin) = core::bin_or_skip("duplicate_ticket_keys_are_refused_before_sealing") else {
        return;
    };
    for bytes in [
        r#"{"signals":[],"signals":[]}"#,
        r#"{"scope":[{"signals":[],"signals":[]}]}"#,
    ] {
        let repo = fixture::Repo::new();
        std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
        repo.commit(".adlc/config.json", r#"{"signing":{"mode":"unsigned"}}"#);
        let mut serve =
            Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
        let mut id = 0;
        let started = ask(
            &mut serve,
            &mut id,
            "start",
            json!({"request":"Export synthetic rows"}),
        );
        let run = started["run"].as_str().unwrap();
        let run_folder = adlc_evidence::run_folder::name(run, None);
        let folder = format!(".adlc/changes/{run_folder}");
        std::fs::create_dir_all(repo.0.join(&folder)).unwrap();
        repo.commit(&format!("{folder}/ticket.json"), bytes);
        let state = repo.0.join(format!(".git/adlc-next/runs/{run}"));
        let seal = std::fs::read(state.join("ticket-seal.json")).ok();
        let sealed = std::fs::read(state.join("ticket-sealed.json")).ok();
        let reply = ask(&mut serve, &mut id, "done", json!({}));
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(
            reply["refusal"]["next"],
            "Remove the duplicate `signals` key from ticket.json, then call done.",
            "{reply}"
        );
        assert_eq!(std::fs::read(state.join("ticket-seal.json")).ok(), seal);
        assert_eq!(std::fs::read(state.join("ticket-sealed.json")).ok(), sealed);
    }
}

/// Contract 7.2: the ordinary nudge handover separates the step from the choices.
#[test]
fn nudge_handover_question_contract() {
    let Some(bin) = core::bin_or_skip("nudge_handover_question_contract") else {
        return;
    };
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let mut id = 0;
    let started = ask(
        &mut serve,
        &mut id,
        "start",
        json!({"request":"Add a note"}),
    );
    assert_eq!(started["step"], "plan", "{started}");
    for _ in 0..4 {
        ask(&mut serve, &mut id, "turn-ended", json!({}));
    }
    let packet = ask(&mut serve, &mut id, "next", json!({}));
    assert_eq!(packet["questions"][0]["id"], "handover-plan", "{packet}");
    assert_eq!(
        packet["questions"][0]["text"],
        "The agent ended its turn at step `plan` after 3 reminders without calling done.\n\nReply retry to give the agent 3 more reminders, or stop to end the run."
    );
    assert_eq!(packet["questions"][0]["options"], json!(["retry", "stop"]));
}

/// Contract 7.2: with spent nudges, a running child's record wakes the holder on expiry, and that wake reaches the
/// owner.
#[test]
fn spent_nudge_running_child_wakes_and_reaches_the_owner_contract() {
    let Some(bin) =
        core::bin_or_skip("spent_nudge_running_child_wakes_and_reaches_the_owner_contract")
    else {
        return;
    };
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let mut id = 0;
    let started = ask(
        &mut serve,
        &mut id,
        "start",
        json!({"request":"Add a note"}),
    );
    assert_eq!(started["dispatch"]["role"], "planner", "{started}");
    for _ in 0..3 {
        let turn = ask(&mut serve, &mut id, "turn-ended", json!({}));
        assert!(turn["nudge"].is_string(), "{turn}");
    }
    id += 1;
    let child = serve
        .ask(
            &json!({"id":id,"op":"tool-before","session":"planner-child","parentSession":"owner",
                "tool":"read","args":{"filePath":"note.txt"}})
            .to_string(),
            Duration::from_secs(10),
        )
        .unwrap();
    assert_eq!(child["decision"], "allow", "{child}");
    let turn = ask(&mut serve, &mut id, "turn-ended", json!({}));
    assert!(turn["nudge"].is_null(), "{turn}");
    assert!(turn["wakeAfterMs"].is_u64(), "{turn}");
    let run = started["run"].as_str().unwrap();
    let record = repo
        .0
        .join(format!(".git/adlc-next/runs/{run}/dispatch.json"));
    let mut value: Value = serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    value["lastSeen"] = json!(1);
    std::fs::write(&record, value.to_string()).unwrap();
    let woken = ask(&mut serve, &mut id, "turn-ended", json!({"wake":true}));
    assert_eq!(
        woken["nudge"],
        "Call adlc_next with action next to see the owner question `handover-plan`.",
        "{woken}"
    );
    let packet = ask(&mut serve, &mut id, "next", json!({}));
    assert_eq!(packet["questions"][0]["id"], "handover-plan", "{packet}");
    assert_eq!(packet["questions"][0]["options"], json!(["retry", "stop"]));
}

/// Contract 7.2: repeated identical dirty planning refusals reach the owner.
#[test]
fn planning_dirty_handover_contract() {
    let Some(bin) = core::bin_or_skip("planning_dirty_handover_contract") else {
        return;
    };
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let mut id = 0;
    let started = ask(
        &mut serve,
        &mut id,
        "start",
        json!({"request":"Export synthetic rows"}),
    );
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let change = repo.0.join(format!(".adlc/changes/{run_folder}"));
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
    std::fs::write(change.join("questions.json"), "[]").unwrap();
    let first = ask(&mut serve, &mut id, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    assert_eq!(first["refusal"]["audience"], "agent", "{first}");
    let message = first["refusal"]["message"].as_str().unwrap();
    let next = first["refusal"]["next"].as_str().unwrap();
    assert_eq!(
        ask(&mut serve, &mut id, "status", json!({}))["flail"]["count"],
        0
    );
    for count in 1..=3 {
        let refusal = ask(&mut serve, &mut id, "done", json!({}));
        assert_eq!(refusal["refusal"]["message"], message, "{refusal}");
        let status = ask(&mut serve, &mut id, "status", json!({}));
        assert_eq!(status["flail"]["count"], count, "{status}");
    }
    let packet = ask(&mut serve, &mut id, "next", json!({}));
    assert_eq!(packet["waitingFor"], "owner", "{packet}");
    let question = &packet["questions"][0];
    assert_eq!(question["id"], "handover-plan", "{packet}");
    assert_eq!(question["options"], json!(["retry", "stop"]));
    assert!(question["text"].as_str().unwrap().contains(message));
    // The agent's next action stays out of the owner's question (contract §7.2, "the
    // handover text").
    assert!(!question["text"].as_str().unwrap().contains(next));
    let answer = ask(
        &mut serve,
        &mut id,
        "answer",
        json!({"question":"handover-plan","text":"retry"}),
    );
    assert_eq!(answer["ok"], true, "{answer}");
    let again = ask(&mut serve, &mut id, "done", json!({}));
    assert_eq!(again["refusal"]["message"], message, "{again}");
    assert_eq!(
        ask(&mut serve, &mut id, "status", json!({}))["flail"]["count"],
        0
    );
    for _ in 0..3 {
        ask(&mut serve, &mut id, "done", json!({}));
    }
    let answer = ask(
        &mut serve,
        &mut id,
        "answer",
        json!({"question":"handover-plan","reply":"retry"}),
    );
    assert_eq!(answer["ok"], true, "{answer}");
    let state: Value = serde_json::from_slice(
        &std::fs::read(repo.0.join(format!(".git/adlc-next/runs/{run}/state.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(state["answers"][1]["text"], "retry", "{state}");
}

/// Contract 7.2: the `plan` packet names the add-and-commit command for the run folder up
/// front. It is the command the `uncommitted-changes` refusal gives, with the run folder in
/// place of the listed paths, and it commits the plan files so that `done` passes. An agent
/// that calls `done` before it commits gets that refusal; the plan files never count
/// uncommitted. `planner_commits_and_calls_done_contract` checks the commit-first order.
#[test]
fn plan_packet_commit_command_contract() {
    let Some(bin) = core::bin_or_skip("plan_packet_commit_command_contract") else {
        return;
    };
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let mut id = 0;
    let started = ask(
        &mut serve,
        &mut id,
        "start",
        json!({"request":"Export synthetic rows"}),
    );
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    let instruction = started["instruction"].as_str().unwrap();
    let packet_command = instruction
        .split("For the whole run folder, that command is `")
        .nth(1)
        .and_then(|rest| rest.split('`').next())
        .unwrap_or_else(|| panic!("no commit command in the plan packet: {instruction}"))
        .to_owned();
    assert_eq!(
        packet_command,
        format!(
            "git add -- {folder} && git commit -m \"chore(plan): update plan files\" -- {folder}"
        )
    );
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
    std::fs::write(change.join("questions.json"), "[]").unwrap();
    let refusal = ask(&mut serve, &mut id, "done", json!({}));
    assert_eq!(
        refusal["refusal"]["code"], "uncommitted-changes",
        "{refusal}"
    );
    let next = refusal["refusal"]["next"].as_str().unwrap();
    let commands: Vec<&str> = next.split('`').skip(1).step_by(2).collect();
    assert_eq!(commands.len(), 1, "{next}");
    let words = commands[0]
        .strip_prefix("git add -- ")
        .and_then(|rest| rest.split(" && ").next())
        .unwrap_or_else(|| panic!("unexpected refusal command: {next}"));
    assert_eq!(
        packet_command.replace(&folder, "<paths>"),
        commands[0].replace(words, "<paths>"),
        "{next}"
    );
    let out = std::process::Command::new("sh")
        .current_dir(&repo.0)
        .args(["-c", &packet_command])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{packet_command}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let passed = ask(&mut serve, &mut id, "done", json!({}));
    assert_eq!(passed["ok"], true, "{passed}");
    assert_ne!(passed["step"], "plan", "{passed}");
}

/// Like [`ask`], from another session of the run tree.
fn ask_as(serve: &mut Serve, id: &mut u32, session: &str, op: &str, mut extra: Value) -> Value {
    *id += 1;
    extra["id"] = json!(*id);
    extra["session"] = json!(session);
    extra["op"] = json!(op);
    serve
        .ask(&extra.to_string(), Duration::from_secs(10))
        .unwrap()
}

/// Contract 7.2, "The commit flow for a new plan" and "Running planners and builders": the
/// planner commits and calls `done` itself. A refusal goes to the planner, which fixes the
/// plan in its own session and gets no nudge at its turn end. After a passing `done` the
/// planner is told to return, and the main agent takes the run back with `next`.
#[test]
fn planner_commits_and_calls_done_contract() {
    let Some(bin) = core::bin_or_skip("planner_commits_and_calls_done_contract") else {
        return;
    };
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let mut id = 0;
    let started = ask(
        &mut serve,
        &mut id,
        "start",
        json!({"request":"Export synthetic rows"}),
    );
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    let brief = started["dispatch"]["brief"].as_str().unwrap();
    assert!(brief.contains("call done"), "{brief}");
    let instruction = started["instruction"].as_str().unwrap();
    let packet_command = instruction
        .split("For the whole run folder, that command is `")
        .nth(1)
        .and_then(|rest| rest.split('`').next())
        .unwrap_or_else(|| panic!("no commit command in the plan packet: {instruction}"))
        .to_owned();
    let commit = || {
        let out = std::process::Command::new("sh")
            .current_dir(&repo.0)
            .args(["-c", &packet_command])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{packet_command}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    // The planner is a child of the main session.
    let seen = ask_as(
        &mut serve,
        &mut id,
        "planner",
        "tool-before",
        json!({"parentSession":"owner","tool":"read","args":{}}),
    );
    assert_eq!(seen["decision"], "allow", "{seen}");
    // The planner fills the brief's ticket shape and keeps its run fields.
    let start = brief.find("{\"schema\"").expect("inline ticket shape");
    let mut ticket: Value = serde_json::Deserializer::from_str(&brief[start..])
        .into_iter::<Value>()
        .next()
        .unwrap()
        .unwrap();
    ticket["title"] = json!("Synthetic plan");
    ticket["request"]["text"] = json!("Export synthetic rows");
    ticket["scope"] = json!(["src/**"]);
    let change = repo.0.join(&folder);
    std::fs::create_dir_all(&change).unwrap();
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(change.join("spec.md"), "# Incomplete\n").unwrap();
    commit();

    // A refused `done` goes to the planner, which keeps working in its own session.
    let refused = ask_as(&mut serve, &mut id, "planner", "done", json!({}));
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    let next = refused["refusal"]["next"].as_str().unwrap();
    assert!(!next.contains("Return to the main agent"), "{refused}");
    let packet = ask_as(&mut serve, &mut id, "planner", "next", json!({}));
    assert_eq!(packet["dispatch"], Value::Null, "{packet}");
    assert!(
        packet["instruction"]
            .as_str()
            .unwrap()
            .starts_with("Continue as the planner in this session"),
        "{packet}"
    );
    // The planner's turn end is no reminder: the main agent takes over.
    let ended = ask_as(&mut serve, &mut id, "planner", "turn-ended", json!({}));
    assert_eq!(ended["nudge"], Value::Null, "{ended}");

    std::fs::write(
        change.join("spec.md"),
        include_str!("../../../adlc-ticket/tests/fixtures/specs/listed.md"),
    )
    .unwrap();
    commit();
    let mut passed = ask_as(&mut serve, &mut id, "planner", "done", json!({}));
    assert_eq!(passed["ok"], true, "{passed}");
    assert_ne!(passed["step"], "plan", "{passed}");
    // The planner keeps calling `done` while the plan steps wait for it, and returns once
    // the owner must answer.
    for _ in 0..3 {
        let continues = passed["instruction"]
            .as_str()
            .unwrap()
            .starts_with("Continue as the planner");
        if !continues {
            break;
        }
        passed = ask_as(&mut serve, &mut id, "planner", "done", json!({}));
        assert_eq!(passed["ok"], true, "{passed}");
    }
    assert_eq!(passed["dispatch"], Value::Null, "{passed}");
    assert!(
        passed["instruction"]
            .as_str()
            .unwrap()
            .starts_with("Return to the main agent"),
        "{passed}"
    );

    // The main agent takes the run back and gets the normal packet.
    let back = ask(&mut serve, &mut id, "next", json!({}));
    assert_eq!(back["ok"], true, "{back}");
    assert!(
        !back["instruction"]
            .as_str()
            .unwrap_or_default()
            .contains("Return to the main agent"),
        "{back}"
    );
}

/// Contract 7.2: a plan-rules refusal with only new problems adds no try, at
/// most three times for each step. The handover lists each problem with its fix.
#[test]
fn new_plan_problems_add_no_try_contract() {
    let Some(bin) = core::bin_or_skip("new_plan_problems_add_no_try_contract") else {
        return;
    };
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let mut id = 0;
    let started = ask(
        &mut serve,
        &mut id,
        "start",
        json!({"request":"Export synthetic rows"}),
    );
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let change = repo.0.join(format!(".adlc/changes/{run_folder}"));
    std::fs::create_dir_all(&change).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    let spec = include_str!("../../../adlc-ticket/tests/fixtures/specs/listed.md");
    let done_without = |serve: &mut Serve, id: &mut u32, heading: &str| {
        let start = spec.find(heading).unwrap();
        let end = start + spec[start..].find("\n\n").unwrap() + 2;
        std::fs::write(
            change.join("spec.md"),
            format!("{}{}", &spec[..start], &spec[end..]),
        )
        .unwrap();
        let reply = ask(serve, id, "done", json!({}));
        assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
        let count = ask(serve, id, "status", json!({}))["flail"]["count"].clone();
        (reply, count)
    };
    for heading in ["## Intent", "## Out of scope", "## Done when"] {
        let (reply, count) = done_without(&mut serve, &mut id, heading);
        assert_eq!(count, 0, "{reply}");
    }
    let (first, count) = done_without(&mut serve, &mut id, "---");
    assert_eq!(count, 1, "{first}");
    let mut last = Value::Null;
    for expected in [2, 3] {
        let (reply, count) = done_without(&mut serve, &mut id, "---");
        assert_eq!(count, expected, "{reply}");
        last = reply;
    }
    let packet = ask(&mut serve, &mut id, "next", json!({}));
    let question = &packet["questions"][0];
    assert_eq!(question["id"], "handover-plan", "{packet}");
    let text = question["text"].as_str().unwrap();
    assert_eq!(
        text,
        format!(
            "The agent could not finish step `plan` after 3 tries: the plan files break the plan rules.\n\n- {}\n\n\
             Reply with one choice:\n\n- `retry`: give the agent 3 more tries.\n- `stop`: end the run.",
            first["refusal"]["message"].as_str().unwrap(),
        )
    );
    assert!(last["refusal"]["next"].as_str().unwrap().contains(text));
    let answer = ask(
        &mut serve,
        &mut id,
        "answer",
        json!({"question":"handover-plan","text":"retry"}),
    );
    assert_eq!(answer["ok"], true, "{answer}");
    let (reply, count) = done_without(&mut serve, &mut id, "## Intent");
    assert_eq!(count, 0, "{reply}");
}

/// Contract 7.2: a turn end adds no try, and does not make the next dirty refusal free.
#[test]
fn planning_dirty_turn_handover_contract() {
    let Some(bin) = core::bin_or_skip("planning_dirty_turn_handover_contract") else {
        return;
    };
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let mut id = 0;
    let started = ask(
        &mut serve,
        &mut id,
        "start",
        json!({"request":"Export synthetic rows"}),
    );
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let change = repo.0.join(format!(".adlc/changes/{run_folder}"));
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
    std::fs::write(change.join("questions.json"), "[]").unwrap();
    let first = ask(&mut serve, &mut id, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    let repeat = ask(&mut serve, &mut id, "done", json!({}));
    assert_eq!(
        repeat["refusal"]["message"], first["refusal"]["message"],
        "{repeat}"
    );
    assert_eq!(
        ask(&mut serve, &mut id, "status", json!({}))["flail"]["count"],
        1
    );
    let turn = ask(&mut serve, &mut id, "turn-ended", json!({}));
    assert_eq!(turn["ok"], true, "{turn}");
    assert_eq!(
        ask(&mut serve, &mut id, "status", json!({}))["flail"]["count"],
        1
    );
    for count in [2, 3] {
        let repeat = ask(&mut serve, &mut id, "done", json!({}));
        assert_eq!(
            repeat["refusal"]["message"], first["refusal"]["message"],
            "{repeat}"
        );
        assert_eq!(
            ask(&mut serve, &mut id, "status", json!({}))["flail"]["count"],
            count
        );
    }
    let status = ask(&mut serve, &mut id, "status", json!({}));
    assert_eq!(status["flail"]["count"], 3, "{status}");
    assert_eq!(status["waitingFor"], "owner", "{status}");
    let packet = ask(&mut serve, &mut id, "next", json!({}));
    assert_eq!(packet["questions"][0]["id"], "handover-plan", "{packet}");
}

/// Contract 7.2 (#613): a background planner keeps the holder's turn ends and early `done` free.
#[test]
fn running_child_turn_end_contract() {
    let Some(bin) = core::bin_or_skip("running_child_turn_end_contract") else {
        return;
    };
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let mut id = 0;
    let started = ask(
        &mut serve,
        &mut id,
        "start",
        json!({"request":"Export synthetic rows"}),
    );
    assert_eq!(started["dispatch"]["role"], "planner", "{started}");
    let flail = |serve: &mut Serve, id: &mut u32| {
        ask(serve, id, "status", json!({}))["flail"]["count"].clone()
    };
    let allowed = ask(
        &mut serve,
        &mut id,
        "tool-before",
        json!({"tool":"subagent","args":{"description":"plan · planner"},"parentSession":null}),
    );
    assert_eq!(allowed["decision"], "allow", "{allowed}");
    id += 1;
    let report = serve
        .ask(
            &json!({"id":id,"op":"usage","session":"planner-child","parentSession":"owner",
                "source":"opencode","semantics":"opencode-v2","messages":[],
                "dispatch":{"call":"call-1","startedAt":1,"agent":"general","model":null,"briefSha256":null}})
            .to_string(),
            Duration::from_secs(10),
        )
        .unwrap();
    assert_eq!(report["ok"], true, "{report}");
    let turn = ask(
        &mut serve,
        &mut id,
        "turn-ended",
        json!({"turnId":"event-a"}),
    );
    assert!(turn["nudge"].is_null(), "{turn}");
    assert_eq!(turn["wakeId"], "event-a", "{turn}");
    assert_eq!(turn["wakeGeneration"], 0, "{turn}");
    drop(serve);
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let duplicate = ask(
        &mut serve,
        &mut id,
        "turn-ended",
        json!({"turnId":"event-a"}),
    );
    assert_eq!(duplicate["duplicate"], true, "{duplicate}");
    assert!(duplicate["wakeAfterMs"].is_number(), "{duplicate}");
    let wake = ask(
        &mut serve,
        &mut id,
        "turn-ended",
        json!({"wake":true,"turnId":"event-a","wakeGeneration":0}),
    );
    assert!(wake["nudge"].is_null(), "{wake}");
    assert_eq!(wake["wakeGeneration"], 1, "{wake}");
    let repeat = ask(
        &mut serve,
        &mut id,
        "turn-ended",
        json!({"wake":true,"turnId":"event-a","wakeGeneration":0}),
    );
    assert_eq!(repeat["duplicate"], true, "{repeat}");
    assert_eq!(repeat["wakeGeneration"], 1, "{repeat}");
    let early = ask(&mut serve, &mut id, "done", json!({}));
    assert_eq!(early["refusal"]["code"], "not-ready", "{early}");
    assert!(
        early["refusal"]["next"].as_str().unwrap().starts_with(
            "The planner for plan may still be running. If it is, wait for it to return, then call done. If it has returned, act on the refusal: "
        ),
        "{early}"
    );
    for _ in 0..3 {
        let turn = ask(&mut serve, &mut id, "turn-ended", json!({}));
        assert!(turn["nudge"].is_null(), "{turn}");
    }
    assert_eq!(flail(&mut serve, &mut id), 0);
    let child_turn = |serve: &mut Serve, id: &mut u32, turn_id: &str| {
        *id += 1;
        serve
            .ask(
                &json!({"id":id,"op":"turn-ended","session":"planner-child","turnId":turn_id})
                    .to_string(),
                Duration::from_secs(10),
            )
            .unwrap()
    };
    assert_eq!(child_turn(&mut serve, &mut id, "child-a")["ok"], true);
    assert_eq!(
        ask(&mut serve, &mut id, "next", json!({}))["dispatch"]["role"],
        "planner"
    );
    assert_eq!(
        ask(
            &mut serve,
            &mut id,
            "tool-before",
            json!({"tool":"subagent","args":{},"parentSession":null})
        )["decision"],
        "allow"
    );
    id += 1;
    let resumed = serve.ask(
        &json!({"id":id,"op":"usage","session":"planner-child","parentSession":"owner",
            "source":"opencode","semantics":"opencode-v2","messages":[],
            "dispatch":{"call":"call-2","startedAt":2,"agent":"general","model":null,"briefSha256":null}}).to_string(),
        Duration::from_secs(10),
    ).unwrap();
    assert_eq!(resumed["ok"], true, "{resumed}");
    assert_eq!(child_turn(&mut serve, &mut id, "child-a")["ok"], true);
    let waiting = ask(&mut serve, &mut id, "next", json!({}));
    assert_eq!(waiting["waitingFor"], "subagent", "{waiting}");
    assert_eq!(child_turn(&mut serve, &mut id, "child-b")["ok"], true);
    // The first counted plan refusal has only new problems, so it adds no
    // try. The same problems again add one.
    for count in [0, 1] {
        let counted = ask(&mut serve, &mut id, "done", json!({}));
        assert_eq!(counted["refusal"]["code"], "not-ready", "{counted}");
        assert_eq!(flail(&mut serve, &mut id), count);
    }
}

/// Contract 8: a log failure does not lose a saved turn nudge.
#[test]
fn turn_nudge_recovers_after_a_log_failure_contract() {
    let Some(bin) = core::bin_or_skip("turn_nudge_recovers_after_a_log_failure_contract") else {
        return;
    };
    let repo = fixture::Repo::new();
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let mut id = 0;
    let started = ask(
        &mut serve,
        &mut id,
        "start",
        json!({"request":"Export synthetic rows"}),
    );
    assert_eq!(started["ok"], true, "{started}");
    let dir = repo.0.join(format!(
        ".git/adlc-next/runs/{}",
        started["run"].as_str().unwrap()
    ));
    let log = dir.join("log.jsonl");
    let backup = dir.join("log.backup");
    std::fs::rename(&log, &backup).unwrap();
    std::fs::create_dir(&log).unwrap();
    let first = ask(
        &mut serve,
        &mut id,
        "turn-ended",
        json!({"turnId":"event-a"}),
    );
    assert_eq!(first["ok"], false, "{first}");
    std::fs::remove_dir(&log).unwrap();
    std::fs::rename(&backup, &log).unwrap();
    let original = std::fs::read(&log).unwrap();
    let mut broken = original.clone();
    broken.extend_from_slice(b"{\"incomplete\":");
    std::fs::write(&log, broken).unwrap();
    let refused = ask(
        &mut serve,
        &mut id,
        "turn-ended",
        json!({"turnId":"event-a"}),
    );
    assert_eq!(refused["ok"], false, "{refused}");
    std::fs::write(&log, original).unwrap();
    let retry = ask(
        &mut serve,
        &mut id,
        "turn-ended",
        json!({"turnId":"event-a"}),
    );
    assert!(
        retry["nudge"]
            .as_str()
            .is_some_and(|text| text.contains("`plan`")),
        "{retry}"
    );
    let entries: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let recovered = entries
        .iter()
        .find(|entry| entry["event"] == "turn-nudge-recovered")
        .unwrap();
    assert_eq!(recovered["request"]["id"], id);
    assert_eq!(recovered["reply"]["nudge"], retry["nudge"]);
    let duplicate = ask(
        &mut serve,
        &mut id,
        "turn-ended",
        json!({"turnId":"event-a"}),
    );
    assert_eq!(duplicate["duplicate"], true, "{duplicate}");
    assert!(duplicate["nudge"].is_null(), "{duplicate}");
    std::fs::rename(&log, &backup).unwrap();
    std::fs::create_dir(&log).unwrap();
    let pending = ask(
        &mut serve,
        &mut id,
        "turn-ended",
        json!({"turnId":"event-b"}),
    );
    assert_eq!(pending["ok"], false, "{pending}");
    std::fs::remove_dir(&log).unwrap();
    std::fs::rename(&backup, &log).unwrap();
    let later = ask(
        &mut serve,
        &mut id,
        "turn-ended",
        json!({"turnId":"event-c"}),
    );
    assert!(later["nudge"].is_string(), "{later}");
    let stale = ask(
        &mut serve,
        &mut id,
        "turn-ended",
        json!({"turnId":"event-b"}),
    );
    assert_eq!(stale["duplicate"], true, "{stale}");
    assert!(stale["nudge"].is_null(), "{stale}");
}

/// Contract 8: a failed tracked wake retains its retry identity.
#[test]
fn tracked_wake_retries_after_log_failure_contract() {
    let Some(bin) = core::bin_or_skip("tracked_wake_retries_after_log_failure_contract") else {
        return;
    };
    let repo = fixture::Repo::new();
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let mut id = 0;
    let started = ask(
        &mut serve,
        &mut id,
        "start",
        json!({"request":"Export synthetic rows"}),
    );
    assert_eq!(started["dispatch"]["role"], "planner", "{started}");
    let dir = repo.0.join(format!(
        ".git/adlc-next/runs/{}",
        started["run"].as_str().unwrap()
    ));
    let holder = ask(
        &mut serve,
        &mut id,
        "tool-before",
        json!({"tool":"subagent","args":{},"parentSession":null}),
    );
    assert_eq!(holder["decision"], "allow", "{holder}");
    id += 1;
    let report = serve.ask(&json!({"id":id,"op":"usage","session":"planner-child","parentSession":"owner",
        "source":"opencode","semantics":"opencode-v2","messages":[],
        "dispatch":{"call":"call-1","startedAt":1,"agent":"general","model":null,"briefSha256":null}}).to_string(),
        Duration::from_secs(10)).unwrap();
    assert_eq!(report["ok"], true, "{report}");
    let turn = ask(
        &mut serve,
        &mut id,
        "turn-ended",
        json!({"turnId":"event-a"}),
    );
    assert_eq!(turn["wakeGeneration"], 0, "{turn}");
    let record = dir.join("dispatch.json");
    let mut dispatch: Value = serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    dispatch["lastSeen"] = json!(1);
    std::fs::write(record, dispatch.to_string()).unwrap();
    let log = dir.join("log.jsonl");
    let backup = dir.join("log.backup");
    std::fs::rename(&log, &backup).unwrap();
    std::fs::create_dir(&log).unwrap();
    let wake = json!({"wake":true,"turnId":"event-a","wakeGeneration":0});
    let failed = ask(&mut serve, &mut id, "turn-ended", wake.clone());
    assert_eq!(failed["ok"], false, "{failed}");
    assert_eq!(failed["wakeAfterMs"], 5_000, "{failed}");
    assert_eq!(failed["wakeId"], "event-a", "{failed}");
    assert_eq!(failed["wakeGeneration"], 0, "{failed}");
    std::fs::remove_dir(&log).unwrap();
    std::fs::rename(&backup, &log).unwrap();
    let retry = ask(&mut serve, &mut id, "turn-ended", wake.clone());
    assert!(retry["nudge"].is_string(), "{retry}");
    let duplicate = ask(&mut serve, &mut id, "turn-ended", wake);
    assert_eq!(duplicate["duplicate"], true, "{duplicate}");
    assert!(duplicate["nudge"].is_null(), "{duplicate}");
}

/// Contract 7.2 (#501): a number picks a planner option, and an unclear reply asks again.
#[test]
fn numbered_and_unclear_answers_contract() {
    let Some(bin) = core::bin_or_skip("numbered_and_unclear_answers_contract") else {
        return;
    };
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let mut id = 0;
    let started = ask(
        &mut serve,
        &mut id,
        "start",
        json!({"request":"Export synthetic rows"}),
    );
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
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
    let questions = json!([
        {"id":"D1","text":"Which format?","options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],"recommended":"CSV","reason":"Keeps rows portable."},
        {"id":"D2","text":"Add a header row?","options":[{"label":"Add a header row","effect":"Each column gets a name."},{"label":"No header row","effect":"Rows start with data."}],"recommended":"Add a header row","reason":"Names each column."}
    ]);
    std::fs::write(change.join("questions.json"), questions.to_string()).unwrap();
    fixture::git(&repo.0, &["add", "--", &folder]);
    fixture::git(&repo.0, &["commit", "-qm", "Synthetic plan", "--", &folder]);
    let mut reply = ask(&mut serve, &mut id, "done", json!({}));
    if reply["refusal"]["code"] == "uncommitted-changes" {
        fixture::git(&repo.0, &["add", "--", &folder]);
        fixture::git(
            &repo.0,
            &["commit", "-qm", "Synthetic run fields", "--", &folder],
        );
        reply = ask(&mut serve, &mut id, "done", json!({}));
    }
    assert_eq!(reply["step"], "questions", "{reply}");
    let answer = |serve: &mut Serve, id: &mut u32, question: &str, text: &str| {
        ask(
            serve,
            id,
            "answer",
            json!({"question":question,"text":text}),
        )
    };
    let unclear = answer(&mut serve, &mut id, "D2", "D2 1, D2 2");
    assert_eq!(unclear["refusal"]["code"], "unclear-answer", "{unclear}");
    let empty = answer(&mut serve, &mut id, "D2", " ");
    assert_eq!(empty["refusal"]["code"], "not-an-answer", "{empty}");
    let reply = "D1 2, D2 1";
    assert_eq!(answer(&mut serve, &mut id, "D1", reply)["ok"], true);
    // The agent read the owner's loose words and keeps them in reply.
    let loose = ask(
        &mut serve,
        &mut id,
        "answer",
        json!({"question":"D2","text":"Add a header row","reply":"let's do it"}),
    );
    assert_eq!(loose["ok"], true, "{loose}");
    let state: Value = serde_json::from_slice(
        &std::fs::read(repo.0.join(format!(".git/adlc-next/runs/{run}/state.json"))).unwrap(),
    )
    .unwrap();
    let answers: Vec<_> = state["answers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["question"].clone(), a["text"].clone(), a["reply"].clone()))
        .collect();
    assert_eq!(
        answers,
        [
            (json!("D1"), json!("TSV"), json!(reply)),
            (json!("D2"), json!("Add a header row"), json!("let's do it")),
        ]
    );
    let ticket: Value =
        serde_json::from_slice(&std::fs::read(change.join("ticket.json")).unwrap()).unwrap();
    assert_eq!(ticket["decisions"][0]["answer"], "TSV");
    assert_eq!(ticket["decisions"][1]["answer"], "Add a header row");
}

/// Contract 7.2 (#502): open planner questions come with a harness form that never signs.
#[test]
fn question_prompt_contract() {
    let Some(bin) = core::bin_or_skip("question_prompt_contract") else {
        return;
    };
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    // The close-calls level keeps the separate questions step, with away answers off.
    let settings = repo.0.join(".git/personal-close-calls.json");
    std::fs::write(&settings, r#"{"questions":{"level":"close-calls"}}"#).unwrap();
    let mut serve = Serve::start_with_env(
        &bin,
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
        ],
    )
    .unwrap();
    let mut id = 0;
    let started = ask(
        &mut serve,
        &mut id,
        "start",
        json!({"request":"Export synthetic rows","capabilities":{"questions":true}}),
    );
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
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
    let questions = json!([
        {"id":"D1","text":"Which format?","options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],"recommended":"CSV","reason":"Keeps rows portable."}
    ]);
    std::fs::write(change.join("questions.json"), questions.to_string()).unwrap();
    fixture::git(&repo.0, &["add", "--", &folder]);
    fixture::git(&repo.0, &["commit", "-qm", "Synthetic plan", "--", &folder]);
    let mut reply = ask(&mut serve, &mut id, "done", json!({}));
    if reply["refusal"]["code"] == "uncommitted-changes" {
        fixture::git(&repo.0, &["add", "--", &folder]);
        fixture::git(
            &repo.0,
            &["commit", "-qm", "Synthetic run fields", "--", &folder],
        );
        reply = ask(&mut serve, &mut id, "done", json!({}));
    }
    assert_eq!(reply["step"], "questions", "{reply}");
    assert_eq!(
        reply["questionPrompt"],
        json!({"tool":"question","args":{"questions":[{
            "question":"Which format?","header":"D1","multiple":false,
            "options":[
                {"label":"CSV","description":"Option 1, recommended: Rows open in any spreadsheet. Why: Keeps rows portable."},
                {"label":"TSV","description":"Option 2: Rows keep commas inside cells."}
            ]
        }]}}),
        "{reply}"
    );
    // The adapter hands every completed form to approve --chat; this one signs nothing.
    let mut child = core::isolated_command(&bin)
        .args(["approve", "--chat"])
        .current_dir(&repo.0)
        .env("ADLC_NEXT_SETTINGS", &settings)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let input =
        json!({"session":"owner","input":reply["questionPrompt"]["args"],"answers":[["TSV"]]});
    use std::io::Write as _;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let chat: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(chat, json!({"ok":true,"text":null}));
    assert!(
        !repo
            .0
            .join(format!(".git/adlc-next/runs/{run}/approvals"))
            .read_dir()
            .is_ok_and(|mut entries| entries.next().is_some())
    );
}

/// Contract 7.2: open planner questions come with the core's own page when the
/// adapter reports `approvalPage`. The page keeps the form as its fallback and
/// never signs a plan.
#[test]
fn question_page_contract() {
    let Some(bin) = core::bin_or_skip("question_page_contract") else {
        return;
    };
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    let settings = repo.0.join(".git/personal-close-calls.json");
    std::fs::write(&settings, r#"{"questions":{"level":"close-calls"}}"#).unwrap();
    let mut serve = Serve::start_with_env(
        &bin,
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
        ],
    )
    .unwrap();
    let mut id = 0;
    let started = ask(
        &mut serve,
        &mut id,
        "start",
        json!({"request":"Export synthetic rows","capabilities":{"questions":true,"approvalPage":true}}),
    );
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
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
    let questions = json!([
        {"id":"D1","text":"Which format?","options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],"recommended":"CSV","reason":"Keeps rows portable."},
        {"id":"D2","text":"Which file name?","options":[],"recommended":"rows.csv","reason":"Matches the export."}
    ]);
    std::fs::write(change.join("questions.json"), questions.to_string()).unwrap();
    fixture::git(&repo.0, &["add", "--", &folder]);
    fixture::git(&repo.0, &["commit", "-qm", "Synthetic plan", "--", &folder]);
    let mut reply = ask(&mut serve, &mut id, "done", json!({}));
    if reply["refusal"]["code"] == "uncommitted-changes" {
        fixture::git(&repo.0, &["add", "--", &folder]);
        fixture::git(
            &repo.0,
            &["commit", "-qm", "Synthetic run fields", "--", &folder],
        );
        reply = ask(&mut serve, &mut id, "done", json!({}));
    }
    assert_eq!(reply["step"], "questions", "{reply}");
    let page = &reply["questionPage"];
    assert_eq!(page["action"], "render.page", "{reply}");
    assert_eq!(page["parameters"]["title"], "Planner questions");
    assert_eq!(page["parameters"]["awaitAnswer"], true);
    let ui = page["parameters"]["ui"].as_str().unwrap();
    let choice = ui
        .find(r#"Choice("D1", [{label: "CSV", description: "Option 1, recommended: Rows open in any spreadsheet. Why: Keeps rows portable."}, {label: "TSV", description: "Option 2: Rows keep commas inside cells."}]"#)
        .unwrap_or_else(|| panic!("{ui}"));
    let input = ui
        .find(r#"Input("D2", "Your answer", "rows.csv", true)"#)
        .unwrap_or_else(|| panic!("{ui}"));
    assert!(choice < input, "{ui}");
    assert_eq!(reply["questionPrompt"]["tool"], "question", "{reply}");
    let instruction = reply["instruction"].as_str().unwrap();
    assert!(
        instruction.starts_with("Ask the owner through questionPrompt first."),
        "{instruction}"
    );
    // The adapter hands every completed page to approve --chat; this one signs nothing.
    let mut child = core::isolated_command(&bin)
        .args(["approve", "--chat"])
        .current_dir(&repo.0)
        .env("ADLC_NEXT_SETTINGS", &settings)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let input = json!({"session":"owner","tool":"openchamber_render","input":page,
        "metadata":{"openchamber":{"schemaVersion":1,"action":"render.page","ok":true,
            "answer":{"answered":true,"data":{"button":"Send answers","values":{"D1":["TSV"],"D2":"rows.tsv"}}}}}});
    use std::io::Write as _;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let chat: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(chat, json!({"ok":true,"text":null}));
    // The agent submits each page value with answer.
    for (question, text) in [("D1", "TSV"), ("D2", "rows.tsv")] {
        let reply = ask(
            &mut serve,
            &mut id,
            "answer",
            json!({"question":question,"text":text}),
        );
        assert_eq!(reply["ok"], true, "{reply}");
    }
    assert!(
        !repo
            .0
            .join(format!(".git/adlc-next/runs/{run}/approvals"))
            .read_dir()
            .is_ok_and(|mut entries| entries.next().is_some())
    );
}

#[test]
fn recommendation_and_away_status_contract() {
    let Some(bin) = core::bin_or_skip("recommendation_and_away_status_contract") else {
        return;
    };
    recommendation_rule_and_status(&bin);
}
