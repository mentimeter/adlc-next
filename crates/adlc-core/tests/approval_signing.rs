mod support;
use adlc_core::{
    approve::{Confirm, approve},
    engine::Engine,
    git, planning, state, steps,
};
use adlc_evidence::*;
use serde_json::{Value, json};
use std::{
    path::Path,
    process::{Command, Stdio},
};

fn git_cmd(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(repo)
        .env("HOME", repo)
        .env("GIT_CONFIG_GLOBAL", repo.join("no-global"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}
fn ask(engine: &Engine, op: &str, extra: Value) -> Value {
    let mut req = json!({"session":"synthetic", "op":op});
    for (key, value) in extra.as_object().unwrap() {
        req[key] = value.clone();
    }
    engine.handle(&req)
}
fn setup() -> (Engine, std::path::PathBuf, String, Value) {
    let repo = support::scratch_repo("approval-signing");
    git_cmd(&repo, &["config", "user.name", "Synthetic"]);
    git_cmd(&repo, &["config", "user.email", "a@example.org"]);
    git_cmd(
        &repo,
        &["commit", "--allow-empty", "--no-gpg-sign", "-m", "base"],
    );
    let engine = Engine::new(repo.clone(), steps::builtin());
    let run = ask(&engine, "start", json!({"request":"Synthetic change"}))["run"]
        .as_str()
        .unwrap()
        .to_string();
    let dir = repo.join(format!(".adlc/changes/{run}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned","emailDomain":"example.org"}}"#,
    )
    .unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(
        dir.join("spec.md"),
        include_str!("../../adlc-ticket/tests/fixtures/specs/good.md"),
    )
    .unwrap();
    assert_eq!(ask(&engine, "done", json!({}))["step"], "questions");
    let reply = ask(&engine, "done", json!({}));
    assert_eq!(reply["step"], "plan-approval");
    (engine, repo, run, reply)
}
struct Yes;
impl Confirm for Yes {
    fn confirm(&mut self, text: &str, digest: &str) -> bool {
        assert!(text.contains("Done when"));
        assert!(digest.starts_with("sha256:"));
        true
    }
}

#[test]
fn agent_answer_cannot_approve_and_names_terminal_command() {
    let (engine, _, _, reply) = setup();
    let reply = ask(
        &engine,
        "answer",
        json!({"question":reply["questions"][0]["id"], "text":"approve"}),
    );
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("adlc-next approve")
    );
}
#[test]
fn approve_is_not_a_serve_operation() {
    let (engine, _, _, _) = setup();
    assert_eq!(
        ask(&engine, "approve", json!({}))["refusal"]["code"],
        "unknown-op"
    );
}
#[test]
fn terminal_approval_writes_person_digest_and_pushes_then_stale_plan_fails() {
    let (engine, repo, run, _) = setup();
    let remote = repo.join("remote.git");
    git_cmd(&repo, &["init", "--bare", remote.to_str().unwrap()]);
    git_cmd(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    let commit = approve(&git::discover(&repo).unwrap(), &run, &mut Yes).unwrap();
    assert!(git_cmd(&repo, &["show", "-s", "--format=%B", &commit]).contains("Adlc-Actor: person"));
    let reference = format!("refs/adlc/cert/{run}");
    assert_eq!(git_cmd(&remote, &["rev-parse", &reference]), commit);
    let chain = read_chain(&repo, &run).unwrap();
    let st: Statement = serde_json::from_slice(&chain[0].1).unwrap();
    assert_eq!(st.predicate.evidence[0].name, "approved-plan");
    assert!(planning::has_approval(&repo, &run).unwrap());
    let spec = repo.join(format!(".adlc/changes/{run}/spec.md"));
    let text = std::fs::read_to_string(&spec).unwrap();
    std::fs::write(spec, text.replace("Rows are exported.", "Rows are saved.")).unwrap();
    assert!(!planning::has_approval(&repo, &run).unwrap());
    let reply = ask(&engine, "next", json!({}));
    assert_eq!(reply["waitingFor"], "owner");
    assert!(
        reply["questions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|q| q["text"].as_str().unwrap().contains("Rows are saved.")),
        "{reply}"
    );
}
#[test]
fn run_marked_approval_does_not_pass_planning_or_host_judgment() {
    let (_, repo, run, _) = setup();
    let covered = planning::covered_plan(&repo, &run).unwrap();
    let st = planning::approval_statement(&repo, &run, &covered).unwrap();
    append(&repo, &run, st, &Signer::Unsigned).unwrap();
    assert!(!planning::has_approval(&repo, &run).unwrap());
    let v = HostVerification {
        sha: "a".repeat(40),
        verified: true,
        reason: "valid".into(),
        committer_email: "a@example.org".into(),
    };
    assert_eq!(
        judge(
            &v,
            &Domain::parse("example.org").unwrap(),
            "plan-approval",
            "run"
        ),
        Outcome::EvidenceOnly {
            reason: "approval-by-run".into()
        }
    );
    let discovered = git::discover(&repo).unwrap();
    assert!(state::load(&discovered.common_dir, &run).is_ok());
}
#[test]
fn approve_refuses_piped_stdin() {
    let (_, repo, _, _) = setup();
    let output = Command::new(support::BIN)
        .current_dir(repo)
        .arg("approve")
        .stdin(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("run it in a terminal"));
}
