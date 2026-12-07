//! `adlc-next serve` and runs whose adapter asks through the harness prompt (contract §8,
//! "The serve verb"): no owner op through serve, and no forward nonce in a serve reply.

use crate::support;

use adlc_core::{engine::Engine, steps};
use serde_json::{Value, json};
use std::path::Path;
use support::model::assert_refusal;

fn git_cmd(repo: &Path, args: &[&str]) {
    let output = adlc_conformance::test_env::git()
        .current_dir(repo)
        .env("HOME", repo)
        .env("GIT_CONFIG_GLOBAL", repo.join("no-global"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A run at `plan-approval`, started with `capabilities`. Returns the repository, the run id
/// and the open approval question.
fn at_plan_approval(
    label: &str,
    capabilities: Value,
) -> (adlc_conformance::fixture::Scratch, String, String) {
    let repo = support::scratch_repo(label);
    git_cmd(&repo, &["config", "user.name", "Synthetic"]);
    git_cmd(&repo, &["config", "user.email", "a@example.org"]);
    git_cmd(
        &repo,
        &["commit", "--allow-empty", "--no-gpg-sign", "-m", "base"],
    );
    let engine = Engine::new(repo.path.clone(), steps::planning());
    let start = engine.handle(&json!({"session":"owner", "op":"start", "request":"Synthetic change", "capabilities":capabilities}));
    let run = start["run"].as_str().unwrap().to_owned();
    let folder = repo.join(format!(".adlc/changes/{run}"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(repo.join(".adlc/config.json"), r#"{"signing":{"mode":"unsigned","emailDomain":"example.org"},"test":{"command":"npm test"}}"#).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(folder.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(
        folder.join("spec.md"),
        include_str!("../../../adlc-ticket/tests/fixtures/specs/listed.md"),
    )
    .unwrap();
    let done = || engine.handle(&json!({"session":"owner", "op":"done"}));
    let first = done();
    assert!(
        support::planning::commit_after_refusal(&repo, &first),
        "{first}"
    );
    assert_eq!(done()["step"], "questions");
    let packet = done();
    assert_eq!(packet["step"], "plan-approval", "{packet}");
    let question = packet["questions"][0]["id"].as_str().unwrap().to_owned();
    (repo, run, question)
}

/// Each reply line of `requests` sent through `adlc-next serve`.
fn serve(engine: &Engine, requests: &[Value]) -> Vec<Value> {
    let input: String = requests.iter().map(|r| format!("{r}\n")).collect();
    let mut output = Vec::new();
    adlc_core::serve::serve(engine, input.as_bytes(), &mut output).unwrap();
    std::str::from_utf8(&output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn serve_refuses_a_relayed_approval_for_a_native_question_run() {
    let (repo, _run, question) =
        at_plan_approval("serve-native-approve", json!({"nativeQuestion":true}));
    let engine = Engine::new(repo.path.clone(), steps::planning()).with_serve();
    let replies = serve(
        &engine,
        &[
            json!({"id":"a","session":"owner","op":"approve","question":question,"reply":"Looks good, go"}),
        ],
    );
    assert_refusal(&replies[0], "serve-native-question");
    let next = replies[0]["refusal"]["next"].as_str().unwrap_or_default();
    assert!(next.contains("own terminal"), "{}", replies[0]);
}

#[test]
fn serve_still_relays_an_approval_for_a_plugin_run() {
    let (repo, _run, question) =
        at_plan_approval("serve-plugin-approve", json!({"confirmPrompt":true}));
    let engine = Engine::new(repo.path.clone(), steps::planning()).with_serve();
    let replies = serve(
        &engine,
        &[
            json!({"id":"a","session":"owner","op":"approve","question":question,"reply":"Looks good, go"}),
        ],
    );
    assert_ne!(
        replies[0]["refusal"]["code"], "serve-native-question",
        "{}",
        replies[0]
    );
}

#[test]
fn serve_refuses_a_relayed_confirmation_and_sends_no_nonce_for_a_native_question_run() {
    let (repo, run, _) = at_plan_approval("serve-native-confirm", json!({"nativeQuestion":true}));
    let engine = Engine::new(repo.path.clone(), steps::planning()).with_serve();
    let replies = serve(
        &engine,
        &[
            json!({"id":"request","session":"owner","op":"confirm","kind":"stop","params":{"run":run},"reason":"Restart"}),
            json!({"id":"relay","session":"owner","op":"confirm","kind":"stop","params":{"run":run},"reply":"Yes, stop it"}),
        ],
    );
    for reply in &replies {
        assert!(reply.get("forward").is_none(), "{reply}");
        assert!(reply.get("confirmPage").is_none(), "{reply}");
        assert!(reply.get("confirmPrompt").is_none(), "{reply}");
    }
    assert_refusal(&replies[1], "serve-native-question");
}
