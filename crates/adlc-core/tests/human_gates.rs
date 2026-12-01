//! The human gate policy settles low-risk gates in a real run (contract §12).
mod support;
use adlc_core::{engine::Engine, steps};
use serde_json::{Value, json};
use std::path::Path;
use support::model::{Call, Model};

const SPEC: &str = include_str!("../../adlc-ticket/tests/fixtures/specs/listed.md");
const TICKET: &str = include_str!("../../adlc-ticket/tests/fixtures/tickets/good/basic.json");

fn git(repo: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Commits `.adlc/config.json` with `gates` as its `humanGates` section, so the run
/// base holds the policy.
fn commit_policy(repo: &Path, gates: Option<Value>) {
    let mut config = json!({"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}});
    if let Some(gates) = gates {
        config["humanGates"] = gates;
    }
    std::fs::write(repo.join(".adlc/config.json"), config.to_string()).unwrap();
    git(repo, &["add", "--", ".adlc/config.json"]);
    git(repo, &["commit", "-q", "--no-gpg-sign", "-m", "Policy"]);
}

fn start(label: &str, gates: Option<Value>) -> (Model, String) {
    let mut model = Model::builtin(label);
    commit_policy(&model.repo, gates);
    let reply = model.one(Call::send_with(
        "start",
        json!({"request":"Export rows as text"}),
    ));
    assert_eq!(reply["ok"], true, "{reply}");
    let run = reply["run"].as_str().unwrap().to_owned();
    (model, run)
}

fn write(model: &mut Model, run: &str, file: &str, text: &str) {
    model.replay(vec![Call::write(
        format!(".adlc/changes/{run}/{file}"),
        text,
    )]);
}

fn ticket(model: &Model, run: &str) -> Value {
    serde_json::from_str(
        &std::fs::read_to_string(model.repo.join(format!(".adlc/changes/{run}/ticket.json")))
            .unwrap(),
    )
    .unwrap()
}

fn state(model: &Model, run: &str) -> Value {
    serde_json::from_slice(
        &std::fs::read(
            model
                .repo
                .join(format!(".git/adlc-next/runs/{run}/state.json")),
        )
        .unwrap(),
    )
    .unwrap()
}

/// Writes a plan with one planner question and `signals` in the ticket, then calls done.
fn ask(model: &mut Model, run: &str, signals: &[&str]) -> Value {
    let mut value: Value = serde_json::from_str(TICKET).unwrap();
    value["id"] = json!(run);
    value["decisions"] = json!([]);
    value["signals"] = json!(
        signals
            .iter()
            .map(|id| json!({"id":id,"from":"request","reason":"Synthetic signal"}))
            .collect::<Vec<_>>()
    );
    write(model, run, "ticket.json", &value.to_string());
    write(model, run, "spec.md", SPEC);
    write(
        model,
        run,
        "questions.json",
        r#"[{"id":"D1","text":"Which format?","options":[],"recommended":"CSV","reason":"Keeps rows portable."}]"#,
    );
    model.one(Call::send("done"))
}

/// Links the answer and calls done, which opens plan approval.
fn link(model: &mut Model, run: &str) -> Value {
    let mut value = ticket(model, run);
    value["decisions"][0]["noChange"] = json!(true);
    write(model, run, "ticket.json", &value.to_string());
    model.one(Call::send("done"))
}

fn approval_actor(repo: &Path, run: &str) -> (String, Option<&'static str>) {
    let (commit, _) = adlc_evidence::read_chain(repo, run)
        .unwrap()
        .into_iter()
        .rfind(|(_, bytes)| {
            serde_json::from_slice::<Value>(bytes).unwrap()["predicate"]["step"] == "plan-approval"
        })
        .unwrap();
    (
        adlc_evidence::actor(repo, &commit).unwrap(),
        adlc_evidence::approver(repo, &commit)
            .unwrap()
            .map(|approver| approver.as_str()),
    )
}

fn standard() -> Option<Value> {
    Some(json!({"level":"standard"}))
}

#[test]
fn standard_answers_planner_questions_by_rules() {
    let (mut model, run) = start("gates-questions", standard());
    let reply = ask(&mut model, &run, &["unclear-request"]);
    assert_eq!(reply["step"], "questions", "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    assert_eq!(reply["waitingFor"], "agent", "{reply}");
    let notice = reply["notice"].as_str().unwrap_or_default();
    assert!(
        notice.contains("Decided without you by the human gate policy: D1 (questions): CSV."),
        "{reply}"
    );
    assert!(
        reply["instruction"]
            .as_str()
            .unwrap()
            .starts_with("The human gate policy answered the planner questions"),
        "{reply}"
    );
    let st = state(&model, &run);
    assert_eq!(st["answers"][0]["text"], "CSV");
    assert_eq!(st["answers"][0]["by"], "policy");
    assert_eq!(ticket(&model, &run)["decisions"][0]["by"], "policy");
    let event = model
        .log(&run)
        .into_iter()
        .find(|e| e["event"] == "policy-decision")
        .unwrap();
    assert_eq!(event["gate"], "questions");
    assert_eq!(event["approver"], "rules");
    let status = model.one(Call::send("status"));
    assert_eq!(
        status["automated"],
        json!([{"gate":"questions","question":"D1","answer":"CSV","by":"policy","approver":"rules","at":st["answers"][0]["at"]}]),
        "{status}"
    );
}

#[test]
fn standard_approves_an_unclear_request_plan_by_rules() {
    let (mut model, run) = start("gates-approval", standard());
    ask(&mut model, &run, &["unclear-request"]);
    let reply = link(&mut model, &run);
    assert_eq!(reply["step"], "plan-approval", "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    assert_eq!(
        reply["instruction"],
        "The human gate policy approved the plan by rules; no person approved it. Do not ask a person and do not dispatch the planner. Call done."
    );
    assert_eq!(
        approval_actor(&model.repo, &run),
        ("policy".into(), Some("rules"))
    );
    let st = state(&model, &run);
    let approval = st["answers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["question"].as_str().unwrap().starts_with("approval-"))
        .unwrap();
    assert_eq!(approval["by"], "policy");
    let log = model.log(&run);
    let approved = log.iter().find(|e| e["event"] == "plan-approved").unwrap();
    assert_eq!(approved["source"], "policy");
    assert_eq!(approved["gates"], json!(["planApproval.unclear-request"]));
    let status = model.one(Call::send("status"));
    let automated = status["automated"].as_array().unwrap();
    assert_eq!(automated.len(), 2, "{status}");
    assert_eq!(automated[1]["gate"], "planApproval.unclear-request");
    assert_eq!(automated[1]["answer"], "approve");
    // The plan step passes on the policy approval.
    let next = model.one(Call::send("done"));
    assert_ne!(next["step"], "plan-approval", "{next}");
}

#[test]
fn a_person_approves_when_any_approval_gate_is_person() {
    for (label, signals, gates) in [
        (
            "gates-sensitive",
            vec!["unclear-request", "sensitive-code"],
            standard(),
        ),
        (
            "gates-named-person",
            vec!["unclear-request"],
            Some(json!({"level":"standard","gates":{"planApproval.unclear-request":"person"}})),
        ),
        (
            "gates-policy-change",
            vec!["unclear-request", "gate-policy-change"],
            standard(),
        ),
    ] {
        let (mut model, run) = start(label, gates);
        ask(&mut model, &run, &signals);
        let reply = link(&mut model, &run);
        assert_eq!(reply["step"], "plan-approval", "{label}: {reply}");
        assert_eq!(reply["waitingFor"], "owner", "{label}: {reply}");
        assert!(
            !model
                .log(&run)
                .iter()
                .any(|e| e["event"] == "plan-approved"),
            "{label}"
        );
    }
}

#[test]
fn without_policy_at_the_base_a_person_answers() {
    for (label, base) in [
        ("gates-none", None),
        ("gates-strict", Some(json!({"level":"strict"}))),
        (
            "gates-questions-person",
            Some(json!({"level":"standard","gates":{"questions":"person"}})),
        ),
    ] {
        let (mut model, run) = start(label, base);
        let reply = ask(&mut model, &run, &["unclear-request"]);
        assert_eq!(reply["waitingFor"], "owner", "{label}: {reply}");
        assert_eq!(reply["questions"][0]["id"], "D1", "{label}: {reply}");
        assert!(
            state(&model, &run)["answers"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(model.one(Call::send("status")).get("automated").is_none());
    }
}

#[test]
fn a_working_tree_policy_does_not_decide() {
    let (mut model, run) = start("gates-working-tree", None);
    // The agent loosens the gates in the working tree only; the run base has no section.
    model.replay(vec![Call::write(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"},"humanGates":{"level":"standard"}}"#,
    )]);
    let reply = ask(&mut model, &run, &["unclear-request"]);
    assert!(
        state(&model, &run)["answers"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{reply}"
    );
}

#[test]
fn a_paths_entry_keeps_a_person_for_changes_under_it() {
    let (mut model, run) = start(
        "gates-paths",
        Some(json!({"level":"standard","paths":[{"paths":["src/**"],"gate":"person"}]})),
    );
    std::fs::create_dir_all(model.repo.join("src")).unwrap();
    std::fs::write(model.repo.join("src/lib.rs"), "// synthetic\n").unwrap();
    git(&model.repo, &["add", "--", "src/lib.rs"]);
    git(
        &model.repo,
        &["commit", "-q", "--no-gpg-sign", "-m", "Source"],
    );
    let reply = ask(&mut model, &run, &["unclear-request"]);
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
}

fn handover_engine(
    label: &str,
    gates: Option<Value>,
) -> (Engine, adlc_conformance::fixture::Scratch) {
    let repo = support::scratch_repo(label);
    std::fs::create_dir_all(repo.join(".adlc")).unwrap();
    commit_policy(&repo, gates);
    (Engine::new(repo.to_path_buf(), steps::stubs()), repo)
}

fn send(engine: &Engine, op: &str) -> Value {
    support::handle(engine, &json!({"op":op,"session":"gates-test"}))
}

#[test]
fn standard_retries_a_handover_once() {
    let (engine, _repo) = handover_engine("gates-handover", standard());
    let started = support::handle(
        &engine,
        &json!({"op":"start","session":"gates-test","request":"Synthetic change"}),
    );
    assert_eq!(started["ok"], true, "{started}");
    for _ in 0..adlc_core::engine::FLAIL_LIMIT {
        send(&engine, "done");
    }
    let status = send(&engine, "status");
    assert_eq!(status["status"], "open", "{status}");
    assert_eq!(status["automated"][0]["gate"], "handover", "{status}");
    assert_eq!(status["automated"][0]["answer"], "retry", "{status}");
    for _ in 0..adlc_core::engine::FLAIL_LIMIT {
        send(&engine, "done");
    }
    let status = send(&engine, "status");
    assert_eq!(status["waitingFor"], "owner", "{status}");
    assert_eq!(status["automated"].as_array().unwrap().len(), 1, "{status}");
}

#[test]
fn strict_leaves_a_handover_to_a_person() {
    let (engine, _repo) = handover_engine("gates-handover-strict", Some(json!({"level":"strict"})));
    support::handle(
        &engine,
        &json!({"op":"start","session":"gates-test","request":"Synthetic change"}),
    );
    for _ in 0..adlc_core::engine::FLAIL_LIMIT {
        send(&engine, "done");
    }
    let status = send(&engine, "status");
    assert_eq!(status["waitingFor"], "owner", "{status}");
    assert!(status.get("automated").is_none(), "{status}");
}
