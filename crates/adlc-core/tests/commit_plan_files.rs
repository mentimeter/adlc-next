mod support;
use adlc_conformance::core::Serve;
use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use std::{path::Path, process::Command, time::Duration};

fn ask(serve: &mut Serve, op: &str, mut fields: Value) -> Value {
    fields["id"] = json!(op);
    fields["op"] = json!(op);
    fields["session"] = json!("planning-commits");
    serve
        .ask(&fields.to_string(), Duration::from_secs(120))
        .unwrap()
}

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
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
        vec!["commit", "-m", "Plan files", "--", folder],
    ] {
        let command = if args[0] == "add" {
            format!("git add -- {folder}")
        } else {
            format!("git commit -m \"Plan files\" -- {folder}")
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
        support::planning::SPEC.replace("Use plain text.", "Use CSV."),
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
    // Behavior is not covered text, so this edit keeps the owner's approval.
    std::fs::write(
        repo.join(&folder).join("spec.md"),
        support::planning::SPEC.replace("Use plain text.", "Use TSV."),
    )
    .unwrap();
    packet = finish_dirty(&mut serve, &repo, run, "plan-approval");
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
    // Test commits are outside this issue's narrow planning-command guard.
    git(&repo, &["add", "--", "tests/double.rs"]);
    git(
        &repo,
        &[
            "commit",
            "-m",
            "Failing synthetic test",
            "--",
            "tests/double.rs",
        ],
    );
    // Cargo's generated lockfile must not make the checked step dirty.
    git(
        &repo,
        &["config", "--local", "status.showUntrackedFiles", "all"],
    );
    let lock = Command::new("cargo")
        .current_dir(&repo)
        .args(["generate-lockfile", "--offline"])
        .output()
        .unwrap();
    assert!(lock.status.success());
    git(&repo, &["add", "--", "Cargo.lock"]);
    git(
        &repo,
        &["commit", "-m", "Synthetic lockfile", "--", "Cargo.lock"],
    );
    let built = ask(&mut serve, "done", json!({"step":"test-first"}));
    assert_eq!(built["step"], "build", "{built}");
    assert!(git(&repo, &["status", "--porcelain", "--", &folder]).is_empty());
}
