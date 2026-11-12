#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixture;
#[path = "support/gate_server.rs"]
mod gate_server;
mod support;

use adlc_evidence::{Statement, StepResult};
use adlc_models::stub::{Response, Stub};
use fixture::{Repo, git};
use serde_json::{Value, json};
use std::process::Output;

struct Run {
    repo: Repo,
    remote: std::path::PathBuf,
    base: String,
    id: String,
    models: Stub,
}
impl Run {
    fn build_open() -> Self {
        let repo = Repo::new();
        support::signing::signal_repo(&repo.0);
        std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
        let base = repo.commit(
            ".adlc/config.json",
            &json!({
                "signing":{"mode":"git","emailDomain":"example.org"},
                "test":{"command":"git --version"}
            })
            .to_string(),
        );
        let remote = repo.bare();
        // The bare origin is inside the throwaway fixture, not part of its change.
        std::fs::OpenOptions::new()
            .append(true)
            .open(repo.0.join(".git/info/exclude"))
            .map(|mut file| {
                use std::io::Write;
                writeln!(file, "/remote.git/").unwrap();
            })
            .unwrap();
        git(&repo.0, &["push", "origin", "main"]);
        git(
            &repo.0,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        git(&repo.0, &["checkout", "-q", "-b", "change"]);
        let models = Stub::start(vec![Response::json(
            200,
            json!({
                "model":"synthetic/judge",
                "choices":[{"message":{"content":json!({"verdicts":[
                    {"signal":"behavior-change","verdict":"none","reason":"documentation"},
                    {"signal":"unclear-request","verdict":"add","reason":"needs a plan"}
                ]}).to_string()}}],
                "usage":{"prompt_tokens":1,"completion_tokens":1}
            }),
        )]);
        let mut run = Self {
            repo,
            remote,
            base,
            id: String::new(),
            models,
        };
        let started = run.call(&["start", "Clarify the documentation"]);
        assert_eq!(started["step"], "plan", "{started}");
        run.id = started["run"].as_str().unwrap().into();
        support::planning::write_plan(&run.repo.0, &run.id);
        let folder = run.repo.0.join(format!(".adlc/changes/{}", run.id));
        let path = folder.join("ticket.json");
        let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        ticket["signals"] = json!([]);
        ticket["tests"] = json!({"required":false,"skipReason":"Documentation only"});
        std::fs::write(path, ticket.to_string()).unwrap();
        std::fs::write(
            folder.join("spec.md"),
            support::planning::SPEC.replace("cargo test", "git --version"),
        )
        .unwrap();
        assert_eq!(run.call(&["done"])["step"], "questions");
        assert_eq!(run.call(&["done"])["step"], "plan-approval");
        support::signing::approve_signal_plan(&run.repo.0, &run.id);
        let packet = run.call(&["done"]);
        assert_eq!(packet["step"], "build", "{packet}");
        std::fs::write(run.repo.0.join("guide.md"), "# Synthetic guide\n").unwrap();
        run.commit_all();
        run
    }
    fn call(&self, args: &[&str]) -> Value {
        let output = support::command()
            .current_dir(&self.repo.0)
            .args(args)
            .env("ADLC_NEXT_SESSION", "statement-test")
            .env("ADLC_NEXT_STEP_TABLE", "builtin")
            .env(adlc_models::GatewayProvider::BASE_ENV, self.models.url())
            .env(adlc_models::ApiKey::ENV, ["synthetic", "key"].join("-"))
            .output()
            .unwrap();
        serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)))
    }
    fn commit_all(&self) {
        git(&self.repo.0, &["add", "."]);
        git(
            &self.repo.0,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-m",
                "Synthetic documentation change",
            ],
        );
    }
    fn chain(&self) -> Vec<(String, Statement)> {
        adlc_evidence::read_chain(&self.repo.0, &self.id)
            .unwrap()
            .into_iter()
            .map(|(sha, bytes)| (sha, serde_json::from_slice(&bytes).unwrap()))
            .collect()
    }
    fn finish(&self) {
        let packet = self.call(&["done"]);
        assert_eq!(packet["step"], "static-checks", "{packet}");
        let packet = self.call(&["done"]);
        assert_eq!(packet["ok"], true, "{packet}");
        assert!(packet["step"].is_null(), "{packet}");
    }
    fn verify(&self) -> Output {
        let server = gate_server::Server::new();
        let token = ["gh", "p_", &"z".repeat(36)].concat();
        let output = support::command()
            .current_dir(&self.repo.0)
            .env("GITHUB_API_URL", &server.url)
            .env("GITHUB_TOKEN", &token)
            .env_remove("GH_TOKEN")
            .env_remove("ADLC_NEXT_BIN")
            .args([
                "verify",
                "--base",
                &self.base,
                "--head",
                "HEAD",
                "--pr",
                "7",
                "--repo",
                "example/project",
                // An unconfigured remote selects local object reads. Production
                // fetches deliberately reject a local filesystem transport.
                "--remote",
                "offline",
                "--mode",
                "enforce",
            ])
            .output()
            .unwrap();
        assert!(!String::from_utf8_lossy(&output.stdout).contains(&token));
        assert!(!String::from_utf8_lossy(&output.stderr).contains(&token));
        assert_eq!(
            self.models.requests().len(),
            1,
            "verify must not call a model"
        );
        output
    }
}

#[test]
fn real_run_passes_verify_in_enforce_mode() {
    if fixture::isolated("real_run_passes_verify_in_enforce_mode") {
        return;
    }
    let run = Run::build_open();
    run.finish();
    let chain = run.chain();
    assert_eq!(
        chain
            .iter()
            .map(|(_, st)| st.predicate.step.as_str())
            .collect::<Vec<_>>(),
        ["plan-approval", "build", "static-checks", "certificate"]
    );
    assert!(
        chain
            .iter()
            .all(|(_, st)| st.predicate.result == StepResult::Pass)
    );
    // Check the actual canonical bytes and every previous link.
    adlc_evidence::check_chain(&run.repo.0, &run.id, &adlc_evidence::Verify::Unsigned).unwrap();
    assert!(chain[0].1.predicate.previous.is_none());
    assert!(
        chain[1..]
            .iter()
            .all(|(_, st)| st.predicate.previous.is_some())
    );
    for (sha, st) in &chain {
        git(&run.repo.0, &["verify-commit", sha]);
        let message = git(&run.repo.0, &["show", "-s", "--format=%B", sha]);
        assert!(message.contains(if st.predicate.step == "plan-approval" {
            "Adlc-Actor: person"
        } else {
            "Adlc-Actor: run"
        }));
        assert_eq!(st.predicate.tool.version, adlc_core::version());
        if st.predicate.step != "plan-approval" {
            assert_eq!(st.predicate.signals, ["unclear-request"]);
            assert_eq!(
                st.subject[0].digest,
                adlc_evidence::subject(&run.repo.0, "HEAD", Some(&run.base)).unwrap()
            );
        }
    }
    let reference = format!("refs/adlc/cert/{}", run.id);
    assert_eq!(
        git(&run.remote, &["rev-parse", &reference]),
        chain.last().unwrap().0
    );
    let output = run.verify();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("Pass"));
}

#[test]
fn deleting_a_statement_fails_verify() {
    if fixture::isolated("deleting_a_statement_fails_verify") {
        return;
    }
    let run = Run::build_open();
    run.finish();
    let chain = run.chain();
    let removed = chain
        .iter()
        .position(|(_, st)| st.predicate.step == "build")
        .expect("build must have a statement");
    let reference = format!("refs/adlc/cert/{}", run.id);
    // Re-parent later commits without changing previous: the byte chain must reject this.
    let mut parent = chain[removed - 1].0.clone();
    for (sha, _) in &chain[removed + 1..] {
        let tree = git(&run.repo.0, &["rev-parse", &format!("{sha}^{{tree}}")]);
        parent = git(
            &run.repo.0,
            &[
                "commit-tree",
                "-S",
                &tree,
                "-p",
                &parent,
                "-m",
                "Synthetic removed statement",
            ],
        );
    }
    git(&run.repo.0, &["update-ref", &reference, &parent]);
    git(
        &run.repo.0,
        &[
            "push",
            "--force",
            "origin",
            &format!("{reference}:{reference}"),
        ],
    );
    let output = run.verify();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("previous"),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    // Rebuild through append, which repairs previous. The missing step still fails.
    git(
        &run.repo.0,
        &["update-ref", &reference, &chain[removed - 1].0],
    );
    git(
        &run.repo.0,
        &[
            "push",
            "--force",
            "origin",
            &format!("{reference}:{reference}"),
        ],
    );
    for (_, st) in &chain[removed + 1..] {
        adlc_evidence::append(
            &run.repo.0,
            &run.id,
            st.clone(),
            &adlc_evidence::Signer::Git,
        )
        .unwrap();
    }
    let output = run.verify();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("Missing passing `build` statement"),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn push_failure_refuses_done_and_retry_does_not_duplicate() {
    if fixture::isolated("push_failure_refuses_done_and_retry_does_not_duplicate") {
        return;
    }
    let run = Run::build_open();
    let missing = run.repo.0.join("missing.git");
    git(
        &run.repo.0,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            missing.to_str().unwrap(),
        ],
    );
    for _ in 0..2 {
        let reply = run.call(&["done"]);
        assert_eq!(reply["refusal"]["code"], "evidence", "{reply}");
        assert!(!reply["refusal"]["next"].as_str().unwrap().is_empty());
        assert_eq!(run.call(&["next"])["step"], "build");
        assert_eq!(run.chain().len(), 2);
    }
    let tip = run.chain().last().unwrap().0.clone();
    git(
        &run.repo.0,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            run.remote.to_str().unwrap(),
        ],
    );
    assert_eq!(run.call(&["done"])["step"], "static-checks");
    assert_eq!(run.chain().last().unwrap().0, tip);
    assert_eq!(
        git(
            &run.remote,
            &["rev-parse", &format!("refs/adlc/cert/{}", run.id)]
        ),
        tip
    );
}

#[test]
fn dirty_tree_records_needs_attention() {
    if fixture::isolated("dirty_tree_records_needs_attention") {
        return;
    }
    let run = Run::build_open();
    std::fs::write(run.repo.0.join("guide.md"), "# Uncommitted documentation\n").unwrap();
    let reply = run.call(&["done"]);
    assert_eq!(reply["step"], "static-checks", "{reply}");
    let chain = run.chain();
    let st = &chain.last().unwrap().1;
    assert_eq!(st.predicate.step, "build");
    assert_eq!(st.predicate.result, StepResult::NeedsAttention);
    run.call(&["done"]);
    let output = run.verify();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stdout).contains("Missing passing `build` statement"));
}

#[test]
fn step_cannot_finish_without_statement() {
    if fixture::isolated("step_cannot_finish_without_statement") {
        return;
    }
    let run = Run::build_open();
    git(
        &run.repo.0,
        &[
            "config",
            "user.signingkey",
            run.repo.0.join("absent-key").to_str().unwrap(),
        ],
    );
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "evidence", "{reply}");
    assert_eq!(run.call(&["next"])["step"], "build");
    assert_eq!(run.chain().len(), 1);
    assert_eq!(run.chain()[0].1.predicate.step, "plan-approval");
}

#[test]
fn certificate_write_failure_keeps_the_last_step_open() {
    if fixture::isolated("certificate_write_failure_keeps_the_last_step_open") {
        return;
    }
    let run = Run::build_open();
    assert_eq!(run.call(&["done"])["step"], "static-checks");
    git(
        &run.repo.0,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            run.repo.0.join("missing.git").to_str().unwrap(),
        ],
    );
    assert_eq!(run.call(&["done"])["refusal"]["code"], "evidence");
    let tip = run.chain().last().unwrap().0.clone();
    git(
        &run.repo.0,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            run.remote.to_str().unwrap(),
        ],
    );
    git(
        &run.repo.0,
        &[
            "config",
            "user.signingkey",
            run.repo.0.join("absent-key").to_str().unwrap(),
        ],
    );
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "evidence", "{reply}");
    assert_eq!(run.call(&["next"])["step"], "static-checks");
    assert_eq!(run.call(&["status"])["finished"], false);
    assert_eq!(run.chain().last().unwrap().0, tip);
    git(
        &run.repo.0,
        &[
            "config",
            "user.signingkey",
            run.repo.0.join("synthetic-signing-key").to_str().unwrap(),
        ],
    );
    assert_eq!(run.call(&["done"])["ok"], true);
    assert_eq!(
        run.chain()
            .iter()
            .filter(|(_, st)| st.predicate.step == "static-checks")
            .count(),
        1
    );
    assert_eq!(run.chain().last().unwrap().1.predicate.step, "certificate");
}
