mod support;
use adlc_conformance::core::Serve;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}
struct Fixture {
    repo: PathBuf,
    serve: Serve,
    base: String,
    head: String,
}
impl Fixture {
    fn new(label: &str, message: &str) -> Self {
        let repo = support::scratch_repo(label);
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        std::fs::write(
            repo.join(".adlc/config.json"),
            r#"{"signing":{"mode":"unsigned"}}"#,
        )
        .unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "Base"]);
        let base = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["update-ref", "refs/remotes/origin/main", &base]);
        git(
            &repo,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        git(&repo, &["checkout", "-b", "topic"]);
        std::fs::write(repo.join("README.md"), "Synthetic existing change\n").unwrap();
        git(&repo, &["add", "README.md"]);
        git(&repo, &["commit", "-m", message]);
        let head = git(&repo, &["rev-parse", "HEAD"]);
        let serve = Serve::start_with_env(Path::new(support::BIN), &repo, &[]).unwrap();
        Self {
            repo,
            serve,
            base,
            head,
        }
    }
    fn ask(&mut self, op: &str, extra: Value) -> Value {
        let mut request = extra;
        request["op"] = json!(op);
        request["session"] = json!("synthetic");
        request["id"] = json!("1");
        self.serve
            .ask(&request.to_string(), Duration::from_secs(30))
            .unwrap()
    }
    fn start(&mut self) -> String {
        let reply = self.ask("start", json!({}));
        assert_eq!(reply["ok"], true, "{reply}");
        reply["run"].as_str().unwrap().into()
    }
    fn dir(&self, run: &str) -> PathBuf {
        self.repo.join(".git/adlc-next/runs").join(run)
    }
    fn state(&self, run: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.dir(run).join("state.json")).unwrap()).unwrap()
    }
}
fn refused(reply: &Value, code: &str) {
    assert_eq!(reply["refusal"]["code"], code, "{reply}");
}

#[test]
fn next_without_run_counts_unchecked_commits() {
    let mut f = Fixture::new("existing-next", "Add CSV export for invoices");
    let reply = f.ask("next", json!({}));
    refused(&reply, "no-run");
    assert_eq!(
        reply["refusal"]["message"],
        "This branch already has 1 commits that no run has checked."
    );
    assert_eq!(reply["refusal"]["next"], "Call start with no request.");
}
#[test]
fn start_without_request_asks_nothing() {
    let mut f = Fixture::new("existing-start", "Add CSV export for invoices");
    let reply = f.ask("start", json!({"request":"  "}));
    assert_eq!(reply["step"], "plan", "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    assert!(reply["dispatch"].is_null(), "{reply}");
    assert_eq!(
        reply["instruction"],
        "Call done: the core reads the pull request and the commit messages first."
    );
    let run = reply["run"].as_str().unwrap();
    let state = f.state(run);
    assert_eq!(state["existingWork"]["base"], f.base);
    assert_eq!(state["existingWork"]["head"], f.head);
    assert_eq!(state["existingWork"]["commitCount"], 1);
    assert_eq!(
        std::fs::read_to_string(f.dir(run).join("base"))
            .unwrap()
            .trim(),
        f.base
    );
    assert_eq!(
        state["request"],
        "Check the `1` commits on `topic` that no run has checked."
    );
}
#[test]
fn start_with_request_stays_a_normal_run() {
    let mut f = Fixture::new("existing-normal", "Add CSV export for invoices");
    let reply = f.ask("start", json!({"request":"Change the documentation"}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(f.state(reply["run"].as_str().unwrap())["existingWork"].is_null());
}
#[test]
fn start_refuses_dirty_tree_with_commit_commands() {
    let mut f = Fixture::new("existing-dirty", "Add CSV export for invoices");
    std::fs::write(f.repo.join("README.md"), "dirty").unwrap();
    let reply = f.ask("start", json!({}));
    refused(&reply, "uncommitted-changes");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("README.md")
    );
    assert_eq!(
        reply["refusal"]["next"],
        adlc_core::existing_work::entry::DIRTY_NEXT
    );
}
#[test]
fn code_commit_before_approval_is_refused() {
    let mut f = Fixture::new("existing-code-moved", "Add CSV export for invoices");
    f.start();
    std::fs::write(f.repo.join("README.md"), "changed again").unwrap();
    support::planning::commit(&f.repo, "README.md");
    refused(&f.ask("done", json!({})), "existing-work-moved");
}
#[test]
fn rewritten_history_refuses_existing_work_moved() {
    let mut f = Fixture::new("existing-rewrite", "Add CSV export for invoices");
    f.start();
    git(&f.repo, &["commit", "--amend", "-m", "Different head"]);
    refused(&f.ask("done", json!({})), "existing-work-moved");
}
#[test]
fn forged_state_without_existing_work_is_refused() {
    let mut f = Fixture::new("existing-forged", "Add CSV export for invoices");
    let run = f.start();
    let mut state = f.state(&run);
    state.as_object_mut().unwrap().remove("existingWork");
    std::fs::write(f.dir(&run).join("state.json"), state.to_string()).unwrap();
    refused(&f.ask("done", json!({})), "signals-state");
}
