//! Runs `conformance/vectors/packs/manual-checks.jsonl`: the manual rule checks that the
//! owner sees at plan approval, and the ones that the run's changes add after the plan
//! (contract §7.2, "Packet field: `manualChecks`").
use crate::support;

use adlc_conformance::vectors::Case;
use adlc_core::engine::Engine;
use serde_json::{Value, json};
use std::path::Path;

const FILE: &str = "packs/manual-checks.jsonl";

fn git(repo: &Path, args: &[&str]) -> String {
    crate::fixture::git(repo, args).trim().to_owned()
}

fn write(repo: &Path, path: &str, text: &str) {
    let path = repo.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn commit(repo: &Path, message: &str) {
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "--no-gpg-sign", "-m", message]);
}

/// A repository whose base commit holds the vector's packs and config.
fn base_repo(case: &Case, label: &str) -> adlc_conformance::fixture::Scratch {
    let v = &case.value;
    let repo = support::scratch_repo(label);
    git(&repo, &["config", "user.name", "Synthetic"]);
    git(&repo, &["config", "user.email", "a@example.org"]);
    write(
        &repo,
        ".adlc/config.json",
        &json!({
            "signing": {"mode": "unsigned", "emailDomain": "example.org"},
            "test": {"command": "npm test"},
            "packs": {"use": ["accessibility", "rust-lint", "typescript-lint"], "external": v["external"]},
        })
        .to_string(),
    );
    for (path, text) in v["base"].as_object().unwrap() {
        write(&repo, path, text.as_str().unwrap());
    }
    commit(&repo, "Vector base");
    repo
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry.as_str().unwrap().to_owned())
        .collect()
}

/// The checks that the core selects from the base's packs for the vector's paths.
fn selected(case: &Case) -> Value {
    let v = &case.value;
    let repo = base_repo(case, "manual-checks-select");
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let packs = adlc_review::external::base_packs(&repo, &base).unwrap();
    let (planned, changed) = (strings(&v["planned"]), strings(&v["changed"]));
    let checks = if v["phase"] == "plan-approval" {
        adlc_core::manual_checks::select(&packs, &planned, &changed)
    } else {
        adlc_core::manual_checks::added_after_plan(&packs, &planned, &changed)
    };
    json!(
        checks
            .iter()
            .map(|check| json!({"rule": check.rule, "check": check.check}))
            .collect::<Vec<_>>()
    )
}

/// The `plan-approval` packet of a run whose ticket plans the vector's paths.
fn approval_packet(case: &Case) -> Value {
    let repo = base_repo(case, "manual-checks-packet");
    let engine = Engine::new(repo.path.clone(), adlc_core::planning::table());
    let ask = |op: &str| support::handle(&engine, &json!({"op": op, "session": "manual"}));
    let started = support::handle(
        &engine,
        &json!({"op": "start", "session": "manual", "request": "Synthetic change"}),
    );
    let run = started["run"].as_str().unwrap().to_owned();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    support::planning::write_plan(&repo, &run);
    let ticket_path = repo.join(format!(".adlc/changes/{run_folder}/ticket.json"));
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&ticket_path).unwrap()).unwrap();
    ticket["scope"] = case.value["planned"].clone();
    std::fs::write(&ticket_path, ticket.to_string()).unwrap();
    let first = ask("done");
    assert!(
        support::planning::commit_after_refusal(&repo, &first),
        "{first}"
    );
    assert_eq!(ask("done")["step"], "questions");
    let reply = ask("done");
    assert_eq!(reply["step"], "plan-approval", "{reply}");
    let next = ask("next");
    assert_eq!(reply["manualChecks"], next["manualChecks"], "{}", case.at());
    reply
}

#[test]
fn manual_check_vectors_pass() {
    let cases = adlc_conformance::vectors::load(FILE).unwrap();
    assert!(cases.len() >= 6, "add vectors to {FILE}");
    for case in &cases {
        adlc_conformance::schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let expect = &case.value["expect"]["checks"];
        assert_eq!(&selected(case), expect, "{}", case.at());
        if case.value["phase"] != "plan-approval" {
            continue;
        }
        let packet = approval_packet(case);
        let instruction = packet["instruction"].as_str().unwrap();
        let approval = packet["questions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["id"].as_str().unwrap().starts_with("approval-"))
            .unwrap_or_else(|| panic!("{}: no approval question: {packet}", case.at()));
        if expect.as_array().unwrap().is_empty() {
            assert!(
                packet.get("manualChecks").is_none(),
                "{}: {packet}",
                case.at()
            );
            assert!(!instruction.contains("Manual checks"), "{}", case.at());
            continue;
        }
        assert_eq!(&packet["manualChecks"], expect, "{}", case.at());
        for check in expect.as_array().unwrap() {
            let rule = check["rule"].as_str().unwrap();
            assert!(instruction.contains(rule), "{}: {instruction}", case.at());
            // The signed reply text never holds the list, so the digest does not move.
            assert!(
                !approval["text"].as_str().unwrap().contains(rule),
                "{}: {approval}",
                case.at()
            );
        }
    }
}
