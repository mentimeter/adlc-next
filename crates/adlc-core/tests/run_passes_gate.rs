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
        Self::open(false)
    }
    fn open(test_first: bool) -> Self {
        Self::open_with_command(test_first, None)
    }
    fn open_with_command(test_first: bool, command: Option<&str>) -> Self {
        let repo = Repo::new();
        support::signing::signal_repo(&repo.0);
        if test_first {
            std::fs::create_dir_all(repo.0.join("tests")).unwrap();
            repo.commit("tests/expected.rs", "fn expected() {}\n");
            repo.commit("actual.txt", "Missing result\n");
        }
        std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
        let base = repo.commit(
            ".adlc/config.json",
            &json!({
                "signing":{"mode":"git","emailDomain":"example.org"},
                "test":{"command": command.unwrap_or(if test_first {
                    "git diff --no-index --exit-code tests/expected.rs actual.txt"
                } else {
                    "git --version"
                })},
                "staticChecks":{"rust/format":"git --version","rust/clippy":"git --version"}
            })
            .to_string(),
        );
        let remote = repo.bare();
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
        let mut replies = vec![Response::json(
            200,
            json!({
                "model":"synthetic/judge",
                "choices":[{"message":{"content":json!({"verdicts":[
                    {"signal":"behavior-change","verdict":"none","reason":"documentation"},
                    {"signal":"unclear-request","verdict":"add","reason":"needs a plan"}
                ]}).to_string()}}],
                "usage":{"prompt_tokens":1,"completion_tokens":1}
            }),
        )];
        // A late behavior-change now queues correctness and tests reviewers.
        replies.extend((0..2).map(|_| {
            Response::json(
                200,
                json!({
                    "model":"synthetic/reviewer",
                    "choices":[{"message":{"content":json!({"findings":[]}).to_string()}}],
                    "usage":{"prompt_tokens":1,"completion_tokens":1}
                }),
            )
        }));
        let models = Stub::start(replies);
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
        if test_first {
            // Exercise an optional test-first check without adding unsupported
            // mutation/review requirements from behavior-change to this fixture.
            let path = run
                .repo
                .0
                .join(format!(".git/adlc-next/runs/{}/signals.json", run.id));
            let mut signals: Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            let steps = signals["steps"].as_array_mut().unwrap();
            let build = steps.iter().position(|step| step == "build").unwrap();
            steps.insert(build, json!("test-first"));
            std::fs::write(path, signals.to_string()).unwrap();
            let path = folder.join("ticket.json");
            let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            ticket["tests"] = json!({"required":true,"skipReason":""});
            std::fs::write(path, ticket.to_string()).unwrap();
            return run;
        }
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
    fn push_to(&self, remote: &std::path::Path) {
        git(
            &self.repo.0,
            &[
                "remote",
                "set-url",
                "--push",
                "origin",
                remote.to_str().unwrap(),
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
    fn finish(&self, expect_review: bool) {
        let packet = self.call(&["done"]);
        assert_eq!(packet["step"], "static-checks", "{packet}");
        let mut packet = self.call(&["done"]);
        if expect_review {
            assert_eq!(packet["step"], "review", "{packet}");
            packet = self.call(&["done"]);
            let reviews: Vec<_> = self
                .chain()
                .into_iter()
                .filter(|(_, st)| st.predicate.step == "review")
                .collect();
            assert_eq!(reviews.len(), 1, "expected exactly one review statement");
            let review = &reviews[0].1.predicate;
            assert_eq!(review.result, StepResult::Pass);
            assert!(
                !review.reviewers.is_empty(),
                "review must record its reviewers"
            );
            assert!(
                !review.evidence.is_empty(),
                "review must record its evidence"
            );
        } else {
            assert!(packet["step"].is_null(), "{packet}");
            assert!(
                self.chain()
                    .iter()
                    .all(|(_, st)| st.predicate.step != "review"),
                "this scenario must not run review"
            );
        }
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
fn index_flags_cannot_hide_tracked_edits() {
    if fixture::isolated("index_flags_cannot_hide_tracked_edits") {
        return;
    }
    for flag in ["--skip-worktree", "--assume-unchanged"] {
        let run = Run::build_open();
        let before = run.chain();
        git(&run.repo.0, &["update-index", flag, "guide.md"]);
        std::fs::write(run.repo.0.join("guide.md"), "Hidden edit\n").unwrap();
        assert_eq!(git(&run.repo.0, &["status", "--porcelain"]), "");
        let reply = run.call(&["done"]);
        assert_eq!(
            reply["refusal"]["code"], "uncommitted-changes",
            "{flag}: {reply}"
        );
        assert!(
            reply["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains("guide.md")
        );
        assert_eq!(
            reply["refusal"]["next"],
            "Run git update-index --no-skip-worktree / --no-assume-unchanged on them, commit or remove the changes, then retry done."
        );
        assert_eq!(run.chain(), before);
        assert_eq!(run.call(&["next"])["step"], "build");
    }
}

#[test]
fn late_behavior_change_requires_and_completes_test_first_without_ticket_edits() {
    if fixture::isolated(
        "late_behavior_change_requires_and_completes_test_first_without_ticket_edits",
    ) {
        return;
    }
    let run = Run::open_with_command(
        false,
        Some("git diff --no-index --exit-code tests/expected.rs actual.txt"),
    );
    std::fs::create_dir_all(run.repo.0.join("tests")).unwrap();
    std::fs::create_dir_all(run.repo.0.join("src")).unwrap();
    run.repo.commit("tests/expected.rs", "fn expected() {}\n");
    run.repo.commit("actual.txt", "fn expected() {}\n");
    run.repo
        .commit("src/app.rs", "pub fn value() -> u8 { 0 }\n");
    let ticket = run
        .repo
        .0
        .join(format!(".adlc/changes/{}/ticket.json", run.id));
    let original = std::fs::read(&ticket).unwrap();
    let planned: Value = serde_json::from_slice(&original).unwrap();
    assert_eq!(planned["tests"]["required"], false);
    let late = run.call(&["done"]);
    assert_eq!(late["step"], "test-first", "{late}");
    let signals: Value = serde_json::from_slice(
        &std::fs::read(
            run.repo
                .0
                .join(format!(".git/adlc-next/runs/{}/signals.json", run.id)),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(
        signals["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "behavior-change" && s["from"] == "diff")
    );
    for question in late["questions"].as_array().unwrap() {
        assert_eq!(
            run.call(&["answer", question["id"].as_str().unwrap(), "continue"])["ok"],
            true
        );
    }
    assert_eq!(std::fs::read(&ticket).unwrap(), original);
    // The late test must really fail; the ticket's skip policy cannot bypass it.
    let passing = run.call(&["done"]);
    assert_eq!(passing["refusal"]["code"], "not-ready", "{passing}");
    assert!(
        passing["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("passed; it must fail first"),
        "{passing}"
    );
    let expected = "fn expected() { assert!(true); }\n";
    run.repo.commit("tests/expected.rs", expected);
    let built = run.call(&["done"]);
    assert_eq!(built["step"], "build", "{built}");
    assert_eq!(std::fs::read(&ticket).unwrap(), original);
    let frozen: Value = serde_json::from_slice(
        &std::fs::read(
            run.repo
                .0
                .join(format!(".git/adlc-next/runs/{}/frozen.json", run.id)),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(frozen.to_string().contains("tests/expected.rs"));
    run.repo.commit("actual.txt", expected);
    run.finish(true);
    assert_eq!(run.call(&["status"])["finished"], true);
    assert_eq!(run.chain().last().unwrap().1.predicate.step, "certificate");
    assert_eq!(std::fs::read(ticket).unwrap(), original);
}

#[test]
fn sparse_checkout_run_finishes_with_an_absent_index_entry() {
    if fixture::isolated("sparse_checkout_run_finishes_with_an_absent_index_entry") {
        return;
    }
    let run = Run::build_open();
    fixture::git_bytes(
        &run.repo.0,
        &["sparse-checkout", "set", "--no-cone", "--stdin"],
        b"/*\n!/base.txt\n",
    );
    assert!(!run.repo.0.join("base.txt").exists());
    assert_eq!(
        git(&run.repo.0, &["ls-files", "-v", "base.txt"]),
        "S base.txt"
    );
    run.finish(false);
    assert_eq!(run.call(&["status"])["finished"], true);
    assert_eq!(run.chain().last().unwrap().1.predicate.step, "certificate");
}

#[test]
fn ignored_dirty_submodule_refuses_done() {
    if fixture::isolated("ignored_dirty_submodule_refuses_done") {
        return;
    }
    let source = Repo::new();
    let run = Run::build_open();
    git(
        &run.repo.0,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "--",
            source.0.to_str().unwrap(),
            "module",
        ],
    );
    git(
        &run.repo.0,
        &[
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-am",
            "Synthetic submodule",
        ],
    );
    git(&run.repo.0, &["config", "submodule.module.ignore", "all"]);
    std::fs::write(run.repo.0.join("module/base.txt"), "Dirty submodule\n").unwrap();
    assert_eq!(git(&run.repo.0, &["status", "--porcelain"]), "");
    let before = run.chain();
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("module")
    );
    assert_eq!(run.chain(), before);
    assert_eq!(run.call(&["next"])["step"], "build");
}

#[test]
fn dirty_tree_does_not_run_a_check_that_would_clean_it() {
    if fixture::isolated("dirty_tree_does_not_run_a_check_that_would_clean_it") {
        return;
    }
    let run = Run::open_with_command(false, Some("git restore --worktree guide.md"));
    let before = run.chain();
    std::fs::write(run.repo.0.join("guide.md"), "Do not erase this edit\n").unwrap();
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert_eq!(
        std::fs::read_to_string(run.repo.0.join("guide.md")).unwrap(),
        "Do not erase this edit\n"
    );
    assert_eq!(run.chain(), before);
    assert_eq!(run.call(&["next"])["step"], "build");
}

#[test]
fn check_that_dirties_the_tree_writes_no_statement() {
    if fixture::isolated("check_that_dirties_the_tree_writes_no_statement") {
        return;
    }
    let run = Run::open_with_command(false, Some("git apply .git/dirty.patch"));
    std::fs::write(run.repo.0.join(".git/dirty.patch"), "diff --git a/guide.md b/guide.md\n--- a/guide.md\n+++ b/guide.md\n@@ -1 +1 @@\n-# Synthetic guide\n+# Changed by check\n").unwrap();
    let before = run.chain();
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("guide.md")
    );
    assert_eq!(
        std::fs::read_to_string(run.repo.0.join("guide.md")).unwrap(),
        "# Changed by check\n"
    );
    assert_eq!(run.chain(), before);
}

#[test]
fn check_that_changes_head_writes_no_statement() {
    if fixture::isolated("check_that_changes_head_writes_no_statement") {
        return;
    }
    let run = Run::open_with_command(
        false,
        Some(
            "git -c core.hooksPath=.git/no-hooks commit --allow-empty --no-gpg-sign -m Synthetic-check-change",
        ),
    );
    let before = run.chain();
    let head = git(&run.repo.0, &["rev-parse", "HEAD"]);
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("HEAD")
    );
    assert!(!reply["refusal"]["next"].as_str().unwrap().is_empty());
    assert_ne!(git(&run.repo.0, &["rev-parse", "HEAD"]), head);
    assert_eq!(run.chain(), before);
    assert_eq!(run.call(&["next"])["step"], "build");
}

#[test]
fn late_signal_does_not_dirty_committed_ticket_and_run_passes_verify() {
    if fixture::isolated("late_signal_does_not_dirty_committed_ticket_and_run_passes_verify") {
        return;
    }
    let run = Run::build_open();
    std::fs::create_dir_all(run.repo.0.join(".github/workflows")).unwrap();
    run.repo.commit(
        ".github/workflows/README.md",
        "# Synthetic workflow documentation\n",
    );
    let ticket = run
        .repo
        .0
        .join(format!(".adlc/changes/{}/ticket.json", run.id));
    let original = std::fs::read(&ticket).unwrap();
    let late = run.call(&["done"]);
    assert_eq!(late["step"], "static-checks", "{late}");
    assert_eq!(
        std::fs::read(&ticket).unwrap(),
        original,
        "execution must not refresh the committed ticket"
    );
    assert_eq!(git(&run.repo.0, &["status", "--porcelain"]), "");
    for question in late["questions"].as_array().unwrap() {
        assert_eq!(
            run.call(&["answer", question["id"].as_str().unwrap(), "continue"])["ok"],
            true
        );
    }
    // The builtin has no provider-backed second-opinion yet. Supply a signed
    // synthetic result so verify exercises the chain rather than missing providers.
    let mut opinion = run.chain().last().unwrap().1.clone();
    opinion.predicate.step = "second-opinion".into();
    opinion.predicate.result = StepResult::Pass;
    opinion.subject[0].digest =
        adlc_evidence::subject(&run.repo.0, "HEAD", Some(&run.base)).unwrap();
    assert!(
        opinion
            .predicate
            .signals
            .iter()
            .any(|signal| signal == "trust-root-change")
    );
    adlc_evidence::append(&run.repo.0, &run.id, opinion, &adlc_evidence::Signer::Git).unwrap();
    let packet = run.call(&["done"]);
    assert_eq!(packet["ok"], true, "{packet}");
    assert!(packet["step"].is_null(), "{packet}");
    assert_eq!(std::fs::read(&ticket).unwrap(), original);
    assert_eq!(git(&run.repo.0, &["status", "--porcelain"]), "");
    assert_eq!(run.chain().last().unwrap().1.predicate.step, "certificate");
    let output = run.verify();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn real_run_passes_verify_in_enforce_mode() {
    if fixture::isolated("real_run_passes_verify_in_enforce_mode") {
        return;
    }
    let run = Run::build_open();
    run.finish(false);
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
    run.finish(false);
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
fn dirty_tree_refuses_done_and_writes_no_statement() {
    if fixture::isolated("dirty_tree_refuses_done_and_writes_no_statement") {
        return;
    }
    let run = Run::build_open();
    let before = run.chain();
    std::fs::write(run.repo.0.join("guide.md"), "# Uncommitted documentation\n").unwrap();
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("guide.md")
    );
    assert_eq!(
        reply["refusal"]["next"],
        "Commit or remove these changes, then retry done."
    );
    assert_eq!(run.chain(), before);
    assert_eq!(run.call(&["next"])["step"], "build");
}

#[test]
fn untracked_file_refuses_done() {
    if fixture::isolated("untracked_file_refuses_done") {
        return;
    }
    let run = Run::build_open();
    let before = run.chain();
    std::fs::write(run.repo.0.join("untracked.md"), "# Untracked\n").unwrap();
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("untracked.md")
    );
    assert_eq!(run.chain(), before);
    assert_eq!(run.call(&["next"])["step"], "build");
}

#[test]
fn dirty_paths_include_run_notes_and_limit_the_list() {
    if fixture::isolated("dirty_paths_include_run_notes_and_limit_the_list") {
        return;
    }
    let run = Run::build_open();
    let before = run.chain();
    let note = format!(".adlc/changes/{}/notes.md", run.id);
    std::fs::write(run.repo.0.join(&note), "Uncommitted run note\n").unwrap();
    for i in 0..6 {
        std::fs::write(run.repo.0.join(format!("dirty-{i}.md")), "Untracked\n").unwrap();
    }
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(message.contains(&note), "{message}");
    for i in 0..4 {
        assert!(message.contains(&format!("dirty-{i}.md")), "{message}");
    }
    assert!(!message.contains("dirty-4.md"), "{message}");
    assert!(!message.contains("dirty-5.md"), "{message}");
    assert!(message.contains("+2 more"), "{message}");
    assert_eq!(run.chain(), before);
    assert_eq!(run.call(&["next"])["step"], "build");
}

#[test]
fn undone_risky_change_cannot_close() {
    if fixture::isolated("undone_risky_change_cannot_close") {
        return;
    }
    let run = Run::build_open();
    assert_eq!(run.call(&["done"])["step"], "static-checks");
    std::fs::create_dir_all(run.repo.0.join(".github/workflows")).unwrap();
    run.repo.commit(".github/workflows/ci.yml", "run: true\n");
    std::fs::remove_file(run.repo.0.join(".github/workflows/ci.yml")).unwrap();
    let before = run.chain();
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains(".github/workflows/ci.yml")
    );
    assert_eq!(run.chain(), before);
    assert_eq!(run.call(&["status"])["finished"], false);
    assert!(
        run.chain()
            .iter()
            .all(|(_, st)| !matches!(st.predicate.step.as_str(), "certificate" | "minimal"))
    );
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
fn certificate_signing_failure_keeps_the_last_step_open() {
    if fixture::isolated("certificate_signing_failure_keeps_the_last_step_open") {
        return;
    }
    let run = Run::build_open();
    assert_eq!(run.call(&["done"])["step"], "static-checks");
    // Stage the checked result, but not its closing statement. Publication is
    // now batched after closing, so a push failure would already retain both.
    let mut checked = run.chain().last().unwrap().1.clone();
    checked.predicate.step = "static-checks".into();
    let tip =
        adlc_evidence::append_local(&run.repo.0, &run.id, checked, &adlc_evidence::Signer::Git)
            .unwrap();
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
            run.repo
                .0
                .join(".git/synthetic-signing-key")
                .to_str()
                .unwrap(),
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

#[test]
fn committed_test_first_passes_verify() {
    if fixture::isolated("committed_test_first_passes_verify") {
        return;
    }
    let run = Run::open(true);
    let packet = run.call(&["next"]);
    for text in ["instruction", "dispatch"] {
        let instruction = if text == "dispatch" {
            packet[text]["brief"].as_str().unwrap()
        } else {
            packet[text].as_str().unwrap()
        };
        assert!(
            instruction.contains("Commit the change, then call done"),
            "{packet}"
        );
    }
    // A formatting-only test edit keeps this focused on step statements rather
    // than the unavailable behavior-change reviews.
    std::fs::write(
        run.repo.0.join("tests/expected.rs"),
        "    fn expected() {}\n",
    )
    .unwrap();
    run.commit_all();
    let test_commit = git(&run.repo.0, &["rev-parse", "HEAD"]);
    let packet = run.call(&["done"]);
    assert_eq!(packet["step"], "build", "{packet}");
    assert!(
        packet["instruction"]
            .as_str()
            .unwrap()
            .contains("Commit the change, then call done")
    );
    assert!(
        packet["dispatch"]["brief"]
            .as_str()
            .unwrap()
            .contains("Commit the change, then call done")
    );
    let chain = run.chain();
    let statement = &chain.last().unwrap().1;
    assert_eq!(statement.predicate.step, "test-first");
    assert_eq!(statement.predicate.result, StepResult::Pass);
    assert_eq!(statement.subject[0].digest.git_commit, test_commit);
    std::fs::write(run.repo.0.join("actual.txt"), "    fn expected() {}\n").unwrap();
    run.commit_all();
    run.finish(false);
    let output = run.verify();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn head_different_from_run_branch_refuses_done() {
    if fixture::isolated("head_different_from_run_branch_refuses_done") {
        return;
    }
    let run = Run::build_open();
    git(&run.repo.0, &["checkout", "-q", "-b", "other"]);
    run.repo.commit("other.md", "# Other change\n");
    let reply = run.call(&["--run", &run.id, "done"]);
    assert_eq!(reply["refusal"]["code"], "evidence", "{reply}");
    assert_eq!(
        reply["refusal"]["next"],
        "Check out change, then retry done."
    );
    assert_eq!(run.chain().len(), 1);
    assert_eq!(run.call(&["--run", &run.id, "next"])["step"], "build");
}

#[test]
fn missing_origin_head_refuses_done_with_recovery() {
    if fixture::isolated("missing_origin_head_refuses_done_with_recovery") {
        return;
    }
    let run = Run::build_open();
    git(
        &run.repo.0,
        &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
    );
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "evidence", "{reply}");
    assert_eq!(
        reply["refusal"]["next"],
        "Run `git remote set-head origin --auto`, then retry done."
    );
    assert_eq!(run.chain().len(), 1);
    git(&run.repo.0, &["remote", "set-head", "origin", "--auto"]);
    run.finish(false);
    assert!(run.verify().status.success());
}

#[cfg(unix)]
#[test]
fn certificate_push_failure_keeps_run_open_until_retry_publishes_both_refs() {
    use std::os::unix::fs::PermissionsExt;
    if fixture::isolated("certificate_push_failure_keeps_run_open_until_retry_publishes_both_refs")
    {
        return;
    }
    let run = Run::build_open();
    assert_eq!(run.call(&["done"])["step"], "static-checks");
    let hook = run.remote.join("hooks/pre-receive");
    std::fs::write(&hook, "#!/bin/sh\nwhile read old new ref; do\n  case \"$ref\" in\n    refs/adlc/cert/*)\n      if git show \"$new:statement.json\" | grep -q '\"step\":\"certificate\"'; then\n        echo 'Synthetic certificate push rejection' >&2\n        exit 1\n      fi\n      ;;\n  esac\ndone\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    for _ in 0..2 {
        let reply = run.call(&["done"]);
        assert_eq!(reply["refusal"]["code"], "evidence", "{reply}");
        assert_eq!(run.call(&["status"])["finished"], false);
        assert_eq!(run.call(&["next"])["step"], "static-checks");
    }
    let chain = run.chain();
    let tip = &chain.last().unwrap().0;
    assert_eq!(chain.last().unwrap().1.predicate.step, "certificate");
    assert_ne!(
        git(
            &run.remote,
            &["rev-parse", &format!("refs/adlc/cert/{}", run.id)]
        ),
        *tip
    );
    std::fs::remove_file(hook).unwrap();
    let reply = run.call(&["done"]);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    assert_eq!(run.call(&["status"])["finished"], true);
    assert_eq!(run.chain().len(), chain.len());
    assert_eq!(
        git(
            &run.remote,
            &["rev-parse", &format!("refs/adlc/cert/{}", run.id)]
        ),
        *tip
    );
    assert_eq!(
        git(
            &run.remote,
            &["rev-parse", &format!("refs/adlc/reviewed/{}", run.id)]
        ),
        git(&run.repo.0, &["rev-parse", "HEAD"])
    );
    assert!(run.verify().status.success());
}

#[test]
fn commit_after_build_fails_verify_for_stale_patch_id() {
    if fixture::isolated("commit_after_build_fails_verify_for_stale_patch_id") {
        return;
    }
    let run = Run::build_open();
    assert_eq!(run.call(&["done"])["step"], "static-checks");
    run.repo.commit("guide.md", "# Changed after build\n");
    let reply = run.call(&["done"]);
    assert_eq!(reply["ok"], true, "{reply}");
    let output = run.verify();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("Missing or different patch id for `build`"),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn retry_after_commit_records_pass() {
    if fixture::isolated("retry_after_commit_records_pass") {
        return;
    }
    let run = Run::build_open();
    let before = run.chain();
    std::fs::write(run.repo.0.join("guide.md"), "# Uncommitted change\n").unwrap();
    assert_eq!(
        run.call(&["done"])["refusal"]["code"],
        "uncommitted-changes"
    );
    assert_eq!(run.chain(), before);
    run.commit_all();
    let head = git(&run.repo.0, &["rev-parse", "HEAD"]);
    assert_eq!(run.call(&["done"])["step"], "static-checks");
    let chain = run.chain();
    assert_eq!(chain.len(), before.len() + 1);
    let last = &chain.last().unwrap().1;
    assert_eq!(last.predicate.step, "build");
    assert_eq!(last.predicate.result, StepResult::Pass);
    assert_eq!(last.subject[0].digest.git_commit, head);
}

#[test]
fn retry_after_base_changes_appends_new_full_digest() {
    if fixture::isolated("retry_after_base_changes_appends_new_full_digest") {
        return;
    }
    let run = Run::build_open();
    run.push_to(&run.repo.0.join("missing.git"));
    assert_eq!(run.call(&["done"])["refusal"]["code"], "evidence");
    let first = run.chain().last().unwrap().1.clone();
    let earlier = git(&run.repo.0, &["rev-parse", &format!("{}^", run.base)]);
    git(
        &run.repo.0,
        &["update-ref", "refs/remotes/origin/main", &earlier],
    );
    run.push_to(&run.remote);
    assert_eq!(run.call(&["done"])["step"], "static-checks");
    let chain = run.chain();
    assert_eq!(chain.len(), 3);
    let last = &chain.last().unwrap().1;
    assert_eq!(
        first.subject[0].digest.git_commit,
        last.subject[0].digest.git_commit
    );
    assert_eq!(
        first.subject[0].digest.git_tree,
        last.subject[0].digest.git_tree
    );
    assert_ne!(
        first.subject[0].digest.patch_id,
        last.subject[0].digest.patch_id
    );
    assert_eq!(
        last.subject[0].digest,
        adlc_evidence::subject(&run.repo.0, "HEAD", Some(&earlier)).unwrap()
    );
}
