//! The human gate policy settles low-risk gates in a real run (contract §12).
use crate::support;
use adlc_core::{engine::Engine, steps};
use serde_json::{Value, json};
use std::path::Path;
use support::model::{Call, Model};

const SPEC: &str = include_str!("../../../adlc-ticket/tests/fixtures/specs/listed.md");
const TICKET: &str = include_str!("../../../adlc-ticket/tests/fixtures/tickets/good/basic.json");

fn git(repo: &Path, args: &[&str]) -> String {
    let output = adlc_conformance::test_env::git()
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

/// The base config of a team that lets the rules settle an ownership-only plan.
fn ownership_policy() -> Option<Value> {
    Some(json!({"level":"standard","gates":{"ownershipChange":"policy"}}))
}

#[test]
fn a_named_ownership_policy_approves_an_ownership_only_plan_by_rules() {
    let (mut model, run) = start("gates-ownership-policy", ownership_policy());
    ask(&mut model, &run, &["unclear-request", "ownership-change"]);
    let reply = link(&mut model, &run);
    assert_eq!(reply["step"], "plan-approval", "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    assert_eq!(
        approval_actor(&model.repo, &run),
        ("policy".into(), Some("rules"))
    );
    let log = model.log(&run);
    let approved = log.iter().find(|e| e["event"] == "plan-approved").unwrap();
    assert_eq!(
        approved["gates"],
        json!(["planApproval.unclear-request", "ownershipChange"]),
        "{approved}"
    );
}

#[test]
fn a_person_approves_an_ownership_change_by_default_or_when_mixed() {
    for (label, signals, gates) in [
        (
            "gates-ownership-default",
            vec!["unclear-request", "ownership-change"],
            standard(),
        ),
        (
            "gates-ownership-mixed",
            vec!["unclear-request", "ownership-change", "trust-root-change"],
            ownership_policy(),
        ),
    ] {
        let (mut model, run) = start(label, gates);
        ask(&mut model, &run, &signals);
        let reply = link(&mut model, &run);
        assert_eq!(reply["step"], "plan-approval", "{label}: {reply}");
        assert_eq!(reply["waitingFor"], "owner", "{label}: {reply}");
        let text = reply["questions"][0]["text"].as_str().unwrap_or_default();
        // Only an ownership-only plan says why a person decides.
        assert_eq!(
            text.contains("#### Why a person decides"),
            !signals.contains(&"trust-root-change"),
            "{label}: {reply}"
        );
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

/// Like [`ask`], with `scope` as the plan's change list in the ticket.
fn ask_scoped(model: &mut Model, run: &str, signals: &[&str], scope: Value) -> Value {
    let mut ticket: Value = serde_json::from_str(TICKET).unwrap();
    ticket["scope"] = scope;
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    ticket["signals"] = json!(
        signals
            .iter()
            .map(|id| json!({"id":id,"from":"request","reason":"Synthetic signal"}))
            .collect::<Vec<_>>()
    );
    write(model, run, "ticket.json", &ticket.to_string());
    write(model, run, "spec.md", SPEC);
    write(
        model,
        run,
        "questions.json",
        r#"[{"id":"D1","text":"Which format?","options":[],"recommended":"CSV","reason":"Keeps rows portable."}]"#,
    );
    model.one(Call::send("done"))
}

fn src_person() -> Option<Value> {
    Some(json!({"level":"standard","paths":[{"paths":["src/**"],"gate":"person"}]}))
}

/// No file is changed yet at plan time: the plan's change list meets the cap. The run
/// commits no source file before it asks.
#[test]
fn a_paths_entry_that_the_plan_names_keeps_a_person_before_any_change() {
    for (label, scope) in [
        ("gates-plan-path", json!(["src/lib.rs"])),
        ("gates-plan-glob", json!(["src/export/**"])),
        ("gates-plan-folder", json!(["src"])),
        // A plan without a change list could go anywhere: any cap holds.
        ("gates-plan-none", json!([])),
    ] {
        let (mut model, run) = start(label, src_person());
        let reply = ask_scoped(&mut model, &run, &["unclear-request"], scope);
        assert_eq!(reply["waitingFor"], "owner", "{label}: {reply}");
        assert_eq!(reply["questions"][0]["id"], "D1", "{label}: {reply}");
        assert!(
            state(&model, &run)["answers"]
                .as_array()
                .unwrap()
                .is_empty(),
            "{label}"
        );
    }
}

#[test]
fn a_plan_outside_every_cap_is_settled_by_rules() {
    let (mut model, run) = start("gates-plan-outside", src_person());
    let reply = ask_scoped(&mut model, &run, &["unclear-request"], json!(["docs/**"]));
    assert_eq!(reply["waitingFor"], "agent", "{reply}");
    let reply = link(&mut model, &run);
    assert_eq!(reply["step"], "plan-approval", "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    assert_eq!(
        approval_actor(&model.repo, &run),
        ("policy".into(), Some("rules"))
    );
}

/// The plan said `docs/**`, then the run changed a capped path. The next `done` reopens
/// plan approval for a person, who sees why.
#[test]
fn a_capped_path_changed_after_a_policy_approval_reopens_it() {
    let (mut model, run) = start("gates-plan-drift", src_person());
    ask_scoped(&mut model, &run, &["unclear-request"], json!(["docs/**"]));
    link(&mut model, &run);
    assert_eq!(
        approval_actor(&model.repo, &run),
        ("policy".into(), Some("rules"))
    );
    std::fs::create_dir_all(model.repo.join("src")).unwrap();
    std::fs::write(model.repo.join("src/lib.rs"), "// synthetic\n").unwrap();
    git(&model.repo, &["add", "--", "src/lib.rs"]);
    git(
        &model.repo,
        &["commit", "-q", "--no-gpg-sign", "-m", "Source"],
    );
    let reply = model.one(Call::send("done"));
    assert_eq!(reply["step"], "plan-approval", "{reply}");
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    let text = reply["questions"][0]["text"].as_str().unwrap_or_default();
    assert!(
        text.contains("A policy decision no longer holds"),
        "{reply}"
    );
    assert!(text.contains("`src/lib.rs`"), "{reply}");
    // The policy does not approve the reopened plan again.
    assert_eq!(
        approval_actor(&model.repo, &run),
        ("policy".into(), Some("rules"))
    );
    let again = model.one(Call::send("done"));
    assert_eq!(again["waitingFor"], "owner", "{again}");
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

/// A grant key made at run time in `dir`, outside the repository, and its public key
/// line. `None` without ssh-keygen outside CI.
fn grant_key(dir: &Path) -> Option<(std::path::PathBuf, String)> {
    let key = dir.join("grant_key");
    let made = adlc_conformance::test_env::ssh_keygen(
        "the grant tests",
        std::process::Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "synthetic", "-f"])
            .arg(&key),
    )?;
    assert!(made.status.success(), "{made:?}");
    let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
    Some((key, public.trim().to_string()))
}

/// A launch grant for `scope`, signed with `key`. Returns the grant file's path.
fn launch_grant(dir: &Path, key: &Path, scope: &[&str]) -> std::path::PathBuf {
    let path = dir.join("grant.json");
    let grant = json!({"schema":"adlc.grant/1","repository":"acme/app","scope":scope,"expires":"2999-01-01T00:00:00Z"});
    std::fs::write(&path, grant.to_string()).unwrap();
    let signed = std::process::Command::new("ssh-keygen")
        .args([
            "-q",
            "-Y",
            "sign",
            "-n",
            adlc_evidence::GRANT_NAMESPACE,
            "-f",
        ])
        .arg(key)
        .arg(&path)
        .status()
        .unwrap();
    assert!(signed.success());
    path
}

/// A model reply from the approver stub.
fn approver_reply(answer: Value) -> adlc_models::stub::Response {
    adlc_models::stub::Response::json(
        200,
        json!({
            "model":"other/mid","choices":[{"message":{"content":answer.to_string()}}],
            "usage":{"prompt_tokens":4,"completion_tokens":2}
        }),
    )
}

/// The gates that the base config of a granted run opens, and its approver models.
fn granted_gates(public: &str) -> Value {
    json!({
        "level":"autonomous","max":"autonomous","grantKeys":[public],
        "gates":{"trustRoot":"grant","waiver":"grant","waiverNotBuilt":"grant","reviewDecision":"grant","refreeze":"grant","planApproval.trust-root-change":"grant"}
    })
}

/// A run under a launch grant for `scope`, with the approver model served by `stub`.
/// `models` is the base config's `models` section. `None` without ssh-keygen.
fn granted(
    label: &str,
    scope: &[&str],
    models: Value,
    stub: &adlc_models::stub::Stub,
) -> Option<(Model, String, adlc_conformance::fixture::Scratch)> {
    granted_with(label, scope, models, stub, json!({}))
}

/// Like [`granted`], where the base's `humanGates` section also holds each key of `extra`.
fn granted_with(
    label: &str,
    scope: &[&str],
    models: Value,
    stub: &adlc_models::stub::Stub,
    extra: Value,
) -> Option<(Model, String, adlc_conformance::fixture::Scratch)> {
    let keys = adlc_conformance::target_scratch!(&format!("{label}-keys"));
    let (key, public) = grant_key(&keys.path)?;
    let grant = launch_grant(&keys.path, &key, scope);
    let token = ["synthetic", "approver", "token"].join("-");
    let mut model = Model::builtin(label).with_env(vec![
        (adlc_models::GatewayProvider::BASE_ENV, stub.url()),
        (adlc_models::ApiKey::ENV, token),
        ("ADLC_NEXT_GRANT", grant.to_str().unwrap().to_string()),
    ]);
    git(
        &model.repo,
        &["remote", "add", "origin", "https://github.com/acme/app.git"],
    );
    let mut config = json!({"signing":{"mode":"unsigned"},"test":{"command":"git status --short"},"models":models});
    config["humanGates"] = granted_gates(&public);
    for (key, value) in extra.as_object().unwrap() {
        config["humanGates"][key] = value.clone();
    }
    std::fs::write(model.repo.join(".adlc/config.json"), config.to_string()).unwrap();
    git(&model.repo, &["add", "--", ".adlc/config.json"]);
    git(
        &model.repo,
        &["commit", "-q", "--no-gpg-sign", "-m", "Policy"],
    );
    let reply = model.one(Call::send_with(
        "start",
        json!({"request":"Export rows as text"}),
    ));
    assert_eq!(reply["ok"], true, "{reply}");
    let run = reply["run"].as_str().unwrap().to_owned();
    Some((model, run, keys))
}

fn approver_models() -> Value {
    json!({"roles":{"planner":"acme/large","approver":"other/mid"}})
}

const ALL_GATES: &[&str] = &[
    "questions",
    "planApproval.unclear-request",
    "handover",
    "planApproval.sensitive-code",
    "planApproval.existing-work",
    "planApproval.existing-test-change",
    "waiverNotBuilt",
    "planApproval.trust-root-change",
    "trustRoot",
    "waiver",
    "reviewDecision",
    "refreeze",
];

#[test]
fn rules_then_model_approve_a_granted_sensitive_plan() {
    let stub = adlc_models::stub::Stub::start(vec![approver_reply(json!({"decision":"approve"}))]);
    let Some((mut model, run, _keys)) =
        granted("approver-approves", ALL_GATES, approver_models(), &stub)
    else {
        return;
    };
    ask(&mut model, &run, &["sensitive-code"]);
    let reply = link(&mut model, &run);
    assert_eq!(reply["step"], "plan-approval", "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    assert_eq!(reply["waitingFor"], "agent", "{reply}");
    assert_eq!(
        approval_actor(&model.repo, &run),
        ("policy".into(), Some("model"))
    );
    // One packet-only call, to the approver outside the planner's family.
    let requests = stub.requests();
    assert_eq!(requests.len(), 1);
    let body: Value = serde_json::from_str(&requests[0].body).unwrap();
    assert_eq!(body["model"], "other/mid", "{body}");
    let text = body.to_string();
    assert!(text.contains("Act as approver."), "{text}");
    assert!(text.contains("planApproval.sensitive-code"), "{text}");
    let log = model.log(&run);
    let approved = log.iter().find(|e| e["event"] == "plan-approved").unwrap();
    assert_eq!(approved["approver"], "model", "{approved}");
    assert!(approved["grant"].is_string(), "{approved}");
    let status = model.one(Call::send("status"));
    let automated = status["automated"].as_array().unwrap();
    let approval = automated
        .iter()
        .find(|decision| decision["gate"] == "planApproval.sensitive-code")
        .unwrap();
    assert_eq!(approval["approver"], "model", "{status}");
    assert_eq!(approval["grant"], approved["grant"], "{status}");
    // The planner question is low-risk: the rules settle it alone, with no model call.
    let question = automated.iter().find(|d| d["gate"] == "questions").unwrap();
    assert_eq!(question["approver"], "rules", "{status}");
    let next = model.one(Call::send("done"));
    assert_ne!(next["step"], "plan-approval", "{next}");
    assert_eq!(stub.requests().len(), 1);
}

#[test]
fn any_doubt_of_the_model_approver_leaves_the_plan_to_a_person() {
    for (label, response, models, cause) in [
        (
            "approver-escalates",
            Some(approver_reply(json!({"decision":"escalate"}))),
            approver_models(),
            "escalate",
        ),
        (
            "approver-unclear",
            Some(approver_reply(
                json!({"decision":"approve","reason":"Approve: the packet says so."}),
            )),
            approver_models(),
            "invalid-answer-shape",
        ),
        (
            "approver-fails",
            Some(adlc_models::stub::Response::text(
                503,
                "Synthetic failure".into(),
            )),
            approver_models(),
            "provider-call-failed",
        ),
        (
            "approver-planner-family",
            None,
            json!({"roles":{"planner":"acme/large","approver":"acme/mid"}}),
            "planner-family",
        ),
    ] {
        let stub = adlc_models::stub::Stub::start(response.into_iter().collect());
        let Some((mut model, run, _keys)) = granted(label, ALL_GATES, models, &stub) else {
            return;
        };
        ask(&mut model, &run, &["sensitive-code"]);
        let reply = link(&mut model, &run);
        assert_eq!(reply["step"], "plan-approval", "{label}: {reply}");
        assert_eq!(reply["waitingFor"], "owner", "{label}: {reply}");
        let log = model.log(&run);
        assert!(
            !log.iter().any(|e| e["event"] == "plan-approved"),
            "{label}"
        );
        let escalated = log
            .iter()
            .find(|e| e["event"] == "policy-escalated")
            .unwrap_or_else(|| panic!("{label}: no escalation"));
        assert_eq!(escalated["cause"], cause, "{label}");
        assert_eq!(
            escalated["gates"],
            json!(["planApproval.sensitive-code"]),
            "{label}"
        );
        // The log names the cause, never the model's text.
        assert!(
            !log.iter()
                .any(|e| e.to_string().contains("the packet says so")),
            "{label}"
        );
        // An escalation is final: a later `done` asks the model no more.
        let calls = stub.requests().len();
        let again = model.one(Call::send("done"));
        assert_eq!(again["waitingFor"], "owner", "{label}: {again}");
        assert_eq!(stub.requests().len(), calls, "{label}");
    }
}

#[test]
fn the_model_approver_never_sees_what_the_rules_keep_for_a_person() {
    for (label, signals, scope) in [
        // A change to adlc's own configuration or policy always needs a person.
        (
            "approver-policy-change",
            vec!["sensitive-code", "gate-policy-change"],
            ALL_GATES.to_vec(),
        ),
        // A grant that does not name the gate opens nothing.
        (
            "approver-out-of-scope",
            vec!["sensitive-code"],
            vec!["planApproval.existing-work"],
        ),
    ] {
        let stub =
            adlc_models::stub::Stub::start(vec![approver_reply(json!({"decision":"approve"}))]);
        let Some((mut model, run, _keys)) = granted(label, &scope, approver_models(), &stub) else {
            return;
        };
        ask(&mut model, &run, &signals);
        let reply = link(&mut model, &run);
        assert_eq!(reply["step"], "plan-approval", "{label}: {reply}");
        assert_eq!(reply["waitingFor"], "owner", "{label}: {reply}");
        assert!(stub.requests().is_empty(), "{label}");
        assert!(
            !model
                .log(&run)
                .iter()
                .any(|e| e["event"] == "plan-approved" || e["event"] == "policy-escalated"),
            "{label}"
        );
    }
}

#[test]
fn a_mixed_plan_names_the_approver_of_each_gate() {
    let stub = adlc_models::stub::Stub::start(vec![approver_reply(json!({"decision":"approve"}))]);
    let Some((mut model, run, _keys)) =
        granted("approver-mixed", ALL_GATES, approver_models(), &stub)
    else {
        return;
    };
    ask(&mut model, &run, &["unclear-request", "sensitive-code"]);
    let reply = link(&mut model, &run);
    assert_eq!(reply["waitingFor"], "agent", "{reply}");
    assert_eq!(
        approval_actor(&model.repo, &run),
        ("policy".into(), Some("model"))
    );
    let status = model.one(Call::send("status"));
    let approver = |gate: &str| {
        status["automated"]
            .as_array()
            .unwrap()
            .iter()
            .find(|decision| decision["gate"] == gate)
            .unwrap_or_else(|| panic!("{gate}: {status}"))["approver"]
            .clone()
    };
    // The rules settle the low-risk gate alone; the model approves the granted one.
    assert_eq!(approver("planApproval.unclear-request"), "rules");
    assert_eq!(approver("planApproval.sensitive-code"), "model");
    assert_eq!(stub.requests().len(), 1);
}

/// Opens `question` in the run's state, as the core does when it asks the owner.
fn open_question(model: &Model, run: &str, question: Value) {
    let path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["questions"] = json!([question]);
    saved["waiting_for"] = json!("owner");
    std::fs::write(&path, saved.to_string()).unwrap();
    // The run's signals, as the core saves them once it computed them, with the run's
    // steps unchanged.
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let table: Value =
        serde_json::from_slice(&std::fs::read(dir.join("step-table.json")).unwrap()).unwrap();
    std::fs::write(
        dir.join("signals.json"),
        json!({
            "base":null,
            "signals":[{"id":"sensitive-code","from":"request","reason":"Synthetic signal"}],
            "steps":table["steps"],"notRun":[],"reviewers":[],"size":"small"
        })
        .to_string(),
    )
    .unwrap();
}

/// Records a `not-run` statement for `mutation` and opens its question.
fn not_run_mutation(model: &Model, run: &str) {
    adlc_evidence::not_run(&adlc_evidence::NotRun {
        repo: &model.repo,
        ticket: run,
        step: "mutation",
        reason: "No mutants on changed lines: synthetic",
        signals: &["sensitive-code".into()],
        signer: &adlc_evidence::Signer::Unsigned,
    })
    .unwrap();
    open_question(
        model,
        run,
        json!({"id":"not-run-mutation","text":"No mutants on changed lines: synthetic. Continue without it, or stop the run?","options":["continue","stop"]}),
    );
}

/// The actor and approver of the run's latest waiver statement, if any.
fn waiver_actor(repo: &Path, run: &str) -> Option<(String, Option<&'static str>)> {
    let (commit, _) = adlc_evidence::read_chain(repo, run)
        .unwrap()
        .into_iter()
        .rfind(|(_, bytes)| {
            serde_json::from_slice::<Value>(bytes).unwrap()["predicate"]["step"]
                == adlc_evidence::WAIVER_STEP
        })?;
    Some((
        adlc_evidence::actor(repo, &commit).unwrap(),
        adlc_evidence::approver(repo, &commit)
            .unwrap()
            .map(|approver| approver.as_str()),
    ))
}

#[test]
fn rules_then_model_waive_a_step_under_a_grant_that_opens_waiver() {
    let stub = adlc_models::stub::Stub::start(vec![approver_reply(json!({"decision":"approve"}))]);
    let Some((mut model, run, _keys)) =
        granted("approver-waiver", ALL_GATES, approver_models(), &stub)
    else {
        return;
    };
    not_run_mutation(&model, &run);
    let reply = model.one(Call::send("done"));
    assert!(reply["questions"].is_null(), "{reply}");
    assert_eq!(
        waiver_actor(&model.repo, &run),
        Some(("policy".into(), Some("model")))
    );
    // One packet-only call that names the step and its not-run reason.
    let requests = stub.requests();
    assert_eq!(requests.len(), 1);
    let text = requests[0].body.clone();
    assert!(text.contains("not-run-mutation"), "{text}");
    assert!(text.contains("No mutants on changed lines"), "{text}");
    let log = model.log(&run);
    let waived = log.iter().find(|e| e["event"] == "not-run-waived").unwrap();
    assert_eq!(waived["by"], "policy", "{waived}");
    assert_eq!(waived["approver"], "model", "{waived}");
    assert!(waived["grant"].is_string(), "{waived}");
    let status = model.one(Call::send("status"));
    let decision = status["automated"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["question"] == "not-run-mutation")
        .unwrap_or_else(|| panic!("{status}"))
        .clone();
    assert_eq!(decision["gate"], "waiver", "{status}");
    assert_eq!(decision["answer"], "continue", "{status}");
    assert_eq!(decision["approver"], "model", "{status}");
    assert_eq!(decision["grant"], waived["grant"], "{status}");
    assert_eq!(
        decision["reason"], "No mutants on changed lines: synthetic",
        "{status}"
    );
}

#[test]
fn any_doubt_keeps_a_waiver_with_a_person() {
    for (label, scope, escalate, floor_change) in [
        // The model approver escalates: a person decides, with no waiver.
        ("waiver-escalates", ALL_GATES.to_vec(), true, false),
        // The grant does not name the waiver gate: no model call.
        (
            "waiver-out-of-scope",
            vec!["planApproval.sensitive-code"],
            false,
            false,
        ),
        // A change under `.adlc/` outside the run's folder keeps every decision after
        // the plan with a person: no model call.
        ("waiver-config-change", ALL_GATES.to_vec(), false, true),
        // A trust-root change that the run's signal file does not record: the core reads
        // the signals from the diff too, so no model call. The grant does not name
        // `trustRoot`, so the trust-root change keeps the waiver with a person.
        (
            "waiver-workflow-change",
            ALL_GATES
                .iter()
                .copied()
                .filter(|gate| *gate != "trustRoot")
                .collect(),
            false,
            true,
        ),
    ] {
        let answer = if escalate { "escalate" } else { "approve" };
        let stub = adlc_models::stub::Stub::start(vec![approver_reply(json!({"decision":answer}))]);
        let Some((mut model, run, _keys)) = granted(label, &scope, approver_models(), &stub) else {
            return;
        };
        if floor_change {
            let path = if label == "waiver-workflow-change" {
                ".github/workflows/ci.yml"
            } else {
                ".adlc/extra.json"
            };
            std::fs::create_dir_all(model.repo.join(path).parent().unwrap()).unwrap();
            std::fs::write(model.repo.join(path), "{}\n").unwrap();
            git(&model.repo, &["add", "--", path]);
            git(
                &model.repo,
                &["commit", "-q", "--no-gpg-sign", "-m", "Config"],
            );
        }
        not_run_mutation(&model, &run);
        model.one(Call::send("done"));
        let status = model.one(Call::send("status"));
        assert_eq!(status["waitingFor"], "owner", "{label}: {status}");
        assert_eq!(waiver_actor(&model.repo, &run), None, "{label}");
        let log = model.log(&run);
        assert!(
            !log.iter().any(|e| e["event"] == "not-run-waived"),
            "{label}"
        );
        if escalate {
            let escalated = log
                .iter()
                .find(|e| e["event"] == "policy-escalated")
                .unwrap_or_else(|| panic!("{label}: no escalation"));
            assert_eq!(escalated["gates"], json!(["waiver"]), "{label}");
            assert_eq!(escalated["question"], "not-run-mutation", "{label}");
        } else {
            assert!(stub.requests().is_empty(), "{label}");
        }
    }
}

/// A review state that waits for the owner at its rounds limit, or after a dismissed
/// high finding when `stop_only`.
fn review_waits(model: &Model, run: &str, stop_only: bool) {
    let head = git(&model.repo, &["rev-parse", "HEAD"]).trim().to_string();
    let mut review = json!({
        "schema":"adlc.review-state/1","round":2,"limit":2,"phase":"owner","from":head,"to":head,
        "documents_from":head,"snapshot_commit":null,"reviewers":["correctness"],"may_write":[],
        "frozen":[],"results":[],"history":[],"verdicts":[],"follow_ups":[],"confirmed":[],
        "evidence":[],"owner_reason":"Review reached its rounds limit with open findings."
    });
    if !stop_only {
        review["rounds_limit_from"] = json!(head);
    }
    std::fs::write(
        model
            .repo
            .join(format!(".git/adlc-next/runs/{run}/review.json")),
        review.to_string(),
    )
    .unwrap();
    let options = if stop_only {
        json!(["stop"])
    } else {
        json!(["another round", "stop"])
    };
    // The low-risk `handover` gate already used its one round on this handover.
    let path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["answers"] =
        json!([{"question":"handover-review","text":"another round","by":"policy","at":1}]);
    std::fs::write(&path, saved.to_string()).unwrap();
    let log = path.with_file_name("log.jsonl");
    let mut text = std::fs::read_to_string(&log).unwrap();
    text.push_str(&format!(
        "{}\n",
        json!({"ts":1,"event":"policy-decision","gate":"handover","question":"handover-review","answer":"another round","by":"policy","approver":"rules"})
    ));
    std::fs::write(&log, text).unwrap();
    open_question(
        model,
        run,
        json!({"id":"handover-review","text":"Review reached its rounds limit with open findings.","options":options}),
    );
}

fn review_accepted(model: &Model, run: &str) -> bool {
    let review: Value = serde_json::from_slice(
        &std::fs::read(
            model
                .repo
                .join(format!(".git/adlc-next/runs/{run}/review.json")),
        )
        .unwrap(),
    )
    .unwrap();
    review["accepted"] == true
}

#[test]
fn rules_then_model_accept_a_review_at_its_rounds_limit_under_a_grant() {
    let stub = adlc_models::stub::Stub::start(vec![approver_reply(json!({"decision":"approve"}))]);
    let Some((mut model, run, _keys)) =
        granted("approver-review", ALL_GATES, approver_models(), &stub)
    else {
        return;
    };
    review_waits(&model, &run, false);
    let reply = model.one(Call::send("done"));
    assert!(reply["questions"].is_null(), "{reply}");
    assert!(review_accepted(&model, &run));
    assert_eq!(stub.requests().len(), 1);
    let status = model.one(Call::send("status"));
    let automated = status["automated"].as_array().unwrap();
    // The handover's earlier round keeps its own gate and approver.
    let round = automated
        .iter()
        .find(|d| d["answer"] == "another round")
        .unwrap_or_else(|| panic!("{status}"));
    assert_eq!(round["gate"], "handover", "{status}");
    assert_eq!(round["approver"], "rules", "{status}");
    let decision = automated
        .iter()
        .find(|d| d["answer"] == "accept")
        .unwrap_or_else(|| panic!("{status}"))
        .clone();
    assert_eq!(decision["question"], "handover-review", "{status}");
    assert_eq!(decision["gate"], "reviewDecision", "{status}");
    assert_eq!(decision["answer"], "accept", "{status}");
    assert_eq!(decision["approver"], "model", "{status}");
    assert!(decision["grant"].is_string(), "{status}");
    assert!(
        decision["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("rounds limit")),
        "{status}"
    );
}

#[test]
fn a_stop_only_review_handover_stays_with_a_person() {
    let stub = adlc_models::stub::Stub::start(vec![approver_reply(json!({"decision":"approve"}))]);
    let Some((mut model, run, _keys)) =
        granted("approver-review-stop", ALL_GATES, approver_models(), &stub)
    else {
        return;
    };
    review_waits(&model, &run, true);
    model.one(Call::send("done"));
    let status = model.one(Call::send("status"));
    assert_eq!(status["waitingFor"], "owner", "{status}");
    assert!(!review_accepted(&model, &run));
    assert!(stub.requests().is_empty());
}

#[test]
fn an_escalated_review_decision_stays_with_a_person() {
    let stub = adlc_models::stub::Stub::start(vec![approver_reply(json!({"decision":"escalate"}))]);
    let Some((mut model, run, _keys)) = granted(
        "approver-review-escalates",
        ALL_GATES,
        approver_models(),
        &stub,
    ) else {
        return;
    };
    review_waits(&model, &run, false);
    model.one(Call::send("done"));
    let status = model.one(Call::send("status"));
    assert_eq!(status["waitingFor"], "owner", "{status}");
    assert!(!review_accepted(&model, &run));
    let log = model.log(&run);
    let escalated = log
        .iter()
        .find(|e| e["event"] == "policy-escalated")
        .unwrap();
    assert_eq!(escalated["gates"], json!(["reviewDecision"]), "{escalated}");
    // An escalation is final for the question.
    model.one(Call::send("done"));
    assert_eq!(stub.requests().len(), 1);
}

#[test]
fn a_refreeze_that_the_core_refuses_never_reaches_the_model_approver() {
    let stub = adlc_models::stub::Stub::start(vec![approver_reply(json!({"decision":"approve"}))]);
    let Some((mut model, run, _keys)) =
        granted("approver-refreeze", ALL_GATES, approver_models(), &stub)
    else {
        return;
    };
    // The run is at `plan`, not at `build`: the core's own checks refuse both stages.
    for request in [
        json!({"kind":"refreeze-tests","params":{"files":["tests/expected.rs"]},"reason":"The fixture did not run."}),
        json!({"kind":"refreeze-tests","reason":"Fixed the fixture."}),
    ] {
        let reply = model.one(Call::send_with("confirm", request.clone()));
        assert_eq!(reply["ok"], false, "{request}: {reply}");
    }
    assert!(stub.requests().is_empty());
    let log = model.log(&run);
    assert!(
        !log.iter()
            .any(|e| e["event"] == "policy-decision" || e["event"] == "policy-escalated"),
        "{log:?}"
    );
}

/// Commits a change to `path` in the run's repository.
fn commit_change(model: &Model, path: &str) {
    std::fs::create_dir_all(model.repo.join(path).parent().unwrap()).unwrap();
    std::fs::write(model.repo.join(path), "on: push\n").unwrap();
    git(&model.repo, &["add", "--", path]);
    git(
        &model.repo,
        &["commit", "-q", "--no-gpg-sign", "-m", "Change"],
    );
}

#[test]
fn a_grant_that_opens_trust_root_lets_the_model_approver_waive_in_a_trust_root_change() {
    let stub = adlc_models::stub::Stub::start(vec![approver_reply(json!({"decision":"approve"}))]);
    let Some((mut model, run, _keys)) =
        granted("trust-root-waiver", ALL_GATES, approver_models(), &stub)
    else {
        return;
    };
    // A workflow change raises trust-root-change from the diff. The base names
    // trustRoot at grant and the grant names it.
    commit_change(&model, ".github/workflows/ci.yml");
    not_run_mutation(&model, &run);
    let reply = model.one(Call::send("done"));
    assert!(reply["questions"].is_null(), "{reply}");
    assert_eq!(
        waiver_actor(&model.repo, &run),
        Some(("policy".into(), Some("model")))
    );
    // The model approver is told that the change touches a trust root.
    let requests = stub.requests();
    assert_eq!(requests.len(), 1);
    let body: Value = serde_json::from_str(&requests[0].body).unwrap();
    let packet = body.to_string();
    assert!(packet.contains("trustRootChange"), "{packet}");
    let status = model.one(Call::send("status"));
    let decision = status["automated"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["question"] == "not-run-mutation")
        .unwrap_or_else(|| panic!("{status}"))
        .clone();
    assert_eq!(decision["gate"], "waiver", "{status}");
    assert_eq!(decision["approver"], "model", "{status}");
}

#[test]
fn a_trust_root_change_keeps_decisions_with_a_person_unless_every_condition_holds() {
    for (label, scope, floor_path, escalate) in [
        // The model approver escalates: a person decides.
        ("trust-root-escalates", ALL_GATES.to_vec(), false, true),
        // A floorPaths entry of the base keeps the decision with a person, even with
        // trustRoot open: no model call.
        ("trust-root-floor-path", ALL_GATES.to_vec(), true, false),
        // The grant names trustRoot but not the waiver gate: no model call.
        (
            "trust-root-no-waiver",
            vec!["trustRoot", "planApproval.sensitive-code"],
            false,
            false,
        ),
    ] {
        let answer = if escalate { "escalate" } else { "approve" };
        let stub = adlc_models::stub::Stub::start(vec![approver_reply(json!({"decision":answer}))]);
        // A floorPaths entry of the base names the workflow.
        let extra = if floor_path {
            json!({"floorPaths": [".github/workflows/ci.yml"]})
        } else {
            json!({})
        };
        let Some((mut model, run, _keys)) =
            granted_with(label, &scope, approver_models(), &stub, extra)
        else {
            return;
        };
        commit_change(&model, ".github/workflows/ci.yml");
        not_run_mutation(&model, &run);
        model.one(Call::send("done"));
        let status = model.one(Call::send("status"));
        assert_eq!(status["waitingFor"], "owner", "{label}: {status}");
        assert_eq!(waiver_actor(&model.repo, &run), None, "{label}");
        let log = model.log(&run);
        assert!(
            !log.iter().any(|e| e["event"] == "not-run-waived"),
            "{label}"
        );
        if escalate {
            assert!(
                log.iter().any(|e| e["event"] == "policy-escalated"),
                "{label}: no escalation"
            );
        } else {
            assert!(stub.requests().is_empty(), "{label}");
        }
    }
}

/// The base gates of a team that opens `trustRoot` and the decisions after the plan, but
/// leaves the plan approval of a trust-root change at its default `person`.
fn trust_root_gates(trust_root: bool) -> Value {
    let mut gates = json!({
        "waiver":"grant","waiverNotBuilt":"grant","reviewDecision":"grant","refreeze":"grant",
        "planApproval.sensitive-code":"grant"
    });
    if trust_root {
        gates["trustRoot"] = json!("grant");
    }
    json!({"gates": gates})
}

#[test]
fn opening_trust_root_never_approves_the_plan_of_a_trust_root_change() {
    let stub = adlc_models::stub::Stub::start(vec![approver_reply(json!({"decision":"approve"}))]);
    let Some((mut model, run, _keys)) = granted_with(
        "trust-root-plan",
        ALL_GATES,
        approver_models(),
        &stub,
        trust_root_gates(true),
    ) else {
        return;
    };
    ask(&mut model, &run, &["sensitive-code", "trust-root-change"]);
    let reply = link(&mut model, &run);
    assert_eq!(reply["step"], "plan-approval", "{reply}");
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    assert!(stub.requests().is_empty());
    assert!(
        !model
            .log(&run)
            .iter()
            .any(|e| e["event"] == "plan-approved" || e["event"] == "policy-escalated")
    );
}

#[test]
fn a_run_that_names_trust_root_in_its_own_branch_stays_closed() {
    for (label, committed) in [
        // The run's working tree names trustRoot: the policy reads only the base.
        ("trust-root-working-tree", false),
        // The run commits it: a change under `.adlc/` keeps a person too.
        ("trust-root-committed", true),
    ] {
        let stub =
            adlc_models::stub::Stub::start(vec![approver_reply(json!({"decision":"approve"}))]);
        let Some((mut model, run, _keys)) = granted_with(
            label,
            ALL_GATES,
            approver_models(),
            &stub,
            trust_root_gates(false),
        ) else {
            return;
        };
        let path = model.repo.join(".adlc/config.json");
        let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        config["humanGates"]["gates"]["trustRoot"] = json!("grant");
        std::fs::write(&path, config.to_string()).unwrap();
        if committed {
            git(&model.repo, &["add", "--", ".adlc/config.json"]);
        }
        commit_change(&model, ".github/workflows/ci.yml");
        not_run_mutation(&model, &run);
        model.one(Call::send("done"));
        let status = model.one(Call::send("status"));
        assert_eq!(status["waitingFor"], "owner", "{label}: {status}");
        assert_eq!(waiver_actor(&model.repo, &run), None, "{label}");
        assert!(stub.requests().is_empty(), "{label}");
    }
}

#[test]
fn a_codeowners_change_keeps_decisions_with_a_person_even_with_trust_root_open() {
    let stub = adlc_models::stub::Stub::start(vec![approver_reply(json!({"decision":"approve"}))]);
    let Some((mut model, run, _keys)) =
        granted("trust-root-codeowners", ALL_GATES, approver_models(), &stub)
    else {
        return;
    };
    commit_change(&model, ".github/workflows/ci.yml");
    commit_change(&model, ".github/CODEOWNERS");
    not_run_mutation(&model, &run);
    model.one(Call::send("done"));
    let status = model.one(Call::send("status"));
    assert_eq!(status["waitingFor"], "owner", "{status}");
    assert_eq!(waiver_actor(&model.repo, &run), None);
    assert!(stub.requests().is_empty());
}

/// A base config key that this core does not know gives a `start` notice that the core may be older
/// than the repository, with the update routes (contract §7.1, "A core older than the repository").
#[test]
fn start_says_the_core_is_older_for_a_base_key_it_does_not_know() {
    let mut model = Model::builtin("human-gates-core-older");
    commit_policy(&model.repo, Some(json!({"futureKey": "allowed"})));
    let reply = model.one(Call::send_with(
        "start",
        json!({"request":"Export rows as text"}),
    ));
    assert_eq!(reply["ok"], true, "{reply}");
    let notice = reply["notice"].as_str().unwrap_or_default();
    assert!(
        notice.contains("unknown key humanGates.futureKey")
            && notice.contains("This core may be older than the repository: adlc-next ")
            && notice.contains("does not know humanGates.futureKey, and a newer adlc-next may. If so, do not remove the key.")
            && notice.contains("Update the core.")
            && notice.contains("Run adlc-next update in the shell"),
        "{reply}"
    );

    // A base that this core reads gives no such notice.
    let mut current = Model::builtin("human-gates-core-current");
    commit_policy(&current.repo, Some(json!({"level": "standard"})));
    let reply = current.one(Call::send_with(
        "start",
        json!({"request":"Export rows as text"}),
    ));
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(
        !reply["notice"]
            .as_str()
            .unwrap_or_default()
            .contains("older than the repository"),
        "{reply}"
    );
}
