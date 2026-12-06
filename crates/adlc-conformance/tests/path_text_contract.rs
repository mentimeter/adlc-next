//! Contract 2, paths in text: a repository-relative path in a refusal or a brief uses `/` on
//! every platform, and an absolute path is its root, then `/` and the part below it.
use adlc_conformance::core::{self, Serve};
use adlc_conformance::vectors;
use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use std::time::Duration;
#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixture;

fn ask(serve: &mut Serve, op: &str, mut input: Value) -> Value {
    input["id"] = json!(op);
    input["session"] = json!("conformance");
    input["op"] = json!(op);
    serve
        .ask(&input.to_string(), Duration::from_secs(90))
        .unwrap()
}

#[test]
fn contract_states_the_text_form_of_paths() {
    let contract = std::fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract
        .find("## 2. What lives where")
        .expect("contract has §2");
    let end = contract.find("## 3. The ticket").expect("contract has §3");
    let section = contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for text in [
        "#### Paths in text",
        "A relative path uses `/` between its parts on every platform",
        "An absolute path is a root in platform form, then `/` and the part below the root.",
        "The text form changes no path check.",
    ] {
        assert!(section.contains(text), "§2 must say {text}");
    }
}

#[test]
fn refusals_and_briefs_name_paths_with_slashes() {
    let Some(bin) = core::bin_or_skip("refusals_and_briefs_name_paths_with_slashes") else {
        return;
    };
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    let verdict = json!({"verdicts":[
        {"signal":"behavior-change","verdict":"add","reason":"Synthetic behavior change"},
        {"signal":"unclear-request","verdict":"none","reason":"Synthetic request is clear"}
    ]});
    let stub = Stub::start(vec![Response::json(
        200,
        json!({"model":"synthetic/judge","choices":[{"message":{"content":verdict.to_string()}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}),
    )]);
    let key = ["synthetic", "key"].join("-");
    let gateway = core::loopback_gateway(&repo.0.join(".git"), &stub.url());
    let mut serve = Serve::start_with_env(
        &bin,
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            (gateway[0].0, &gateway[0].1),
            (gateway[1].0, &gateway[1].1),
            (adlc_models::ApiKey::ENV, &key),
        ],
    )
    .unwrap();
    let started = ask(&mut serve, "start", json!({"request":"Export rows"}));
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap();

    // A run file is the repository folder, then `/` and its path in the repository.
    let brief = started["dispatch"]["brief"].as_str().unwrap();
    for file in ["request.txt", "team-rules.md"] {
        let below = format!("/.git/adlc-next/runs/{run}/{file}`");
        assert!(
            brief.contains(&below),
            "the brief must name {below}: {brief}"
        );
    }
    assert!(!brief.contains(".git\\"), "{brief}");

    // A nested extra in the run folder is named with `/` between each part.
    let folder = format!(".adlc/changes/{run}");
    let change = repo.0.join(&folder);
    std::fs::create_dir_all(change.join("notes").join("deep")).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(change.join("spec.md"), "# Export rows\n").unwrap();
    std::fs::write(change.join("notes").join("deep").join("a.md"), "scratch\n").unwrap();
    fixture::git(&repo.0, &["add", "--", &folder]);
    fixture::git(&repo.0, &["commit", "-qm", "Synthetic plan", "--", &folder]);
    let refused = ask(&mut serve, "done", json!({}));
    assert_eq!(refused["refusal"]["code"], "plan-extra-files", "{refused}");
    let message = refused["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains(&format!("\"{folder}/notes/deep/a.md\"")),
        "{refused}"
    );
    assert!(!message.contains('\\'), "{refused}");
}
