#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixture;
use adlc_core::{
    pull_request_step::{PullRequest, PullRequests, check_with, repository_from_origin},
    refusal::Refusal,
    settings::Settings,
    steps::{CheckCtx, Outcome},
};
use fixture::{Repo, git};

struct Host(Vec<PullRequest>);
impl PullRequests for Host {
    fn for_commit(&self, _: &str) -> Result<Vec<PullRequest>, Refusal> {
        Ok(self.0.clone())
    }
}
struct Never;
impl PullRequests for Never {
    fn for_commit(&self, _: &str) -> Result<Vec<PullRequest>, Refusal> {
        panic!("host must not be called")
    }
}
fn scenario(edit: impl FnOnce(&Repo, &mut PullRequest)) -> (Repo, Outcome) {
    let repo = Repo::new();
    let run = "T-0000000000000000000000000A";
    let dir = repo.0.join(".git/run");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("state.json"), r#"{"branch":"main"}"#).unwrap();
    adlc_evidence::close_run(&adlc_evidence::CloseRun {
        repo: &repo.0,
        ticket: run,
        branch: Some("main"),
        signals: &[],
        signer: &adlc_evidence::Signer::Unsigned,
    });
    let mut pr = PullRequest {
        number: 7,
        url: "https://github.com/example/project/pull/7".into(),
        head_ref: "main".into(),
        head_sha: git(&repo.0, &["rev-parse", "HEAD"]),
        state: "open".into(),
        merged: false,
        body: "Synthetic change".into(),
    };
    edit(&repo, &mut pr);
    let ctx = CheckCtx {
        top: &repo.0,
        run,
        state_dir: &dir,
        answers: &[],
        on_done: true,
    };
    let result = check_with(&ctx, &Host(vec![pr]), &Settings::default());
    (repo, result)
}
fn next(outcome: Outcome, text: &str) {
    assert!(
        matches!(outcome, Outcome::NotReady { ref next, .. } if next.contains(text)),
        "{outcome:?}"
    );
}
#[test]
fn passes_open_pr_at_certified_head() {
    assert_eq!(scenario(|_, _| {}).1, Outcome::Pass);
}
#[test]
fn no_pr_names_gh_pr_create() {
    next(
        scenario(|_, p| p.head_ref = "other".into()).1,
        "gh pr create --head main",
    );
}
#[test]
fn stale_pr_head_names_push() {
    next(scenario(|_, p| p.head_sha = "0".repeat(40)).1, "push");
}
#[test]
fn head_moved_after_certificate() {
    next(
        scenario(|r, _| {
            r.commit("later.txt", "later\n");
        })
        .1,
        "reset",
    );
}
#[test]
fn empty_body_not_ready() {
    next(
        scenario(|_, p| p.body = " \n".into()).1,
        "gh pr edit 7 --body-file",
    );
}
#[test]
fn closed_pr_names_reopen() {
    next(
        scenario(|_, p| p.state = "closed".into()).1,
        "gh pr reopen 7",
    );
}
#[test]
fn merged_pr_asks_owner() {
    assert!(
        matches!(scenario(|_, p| p.merged = true).1, Outcome::Ask { questions } if questions[0].id == "pull-request-merged" && questions[0].options == ["stop"])
    );
}
#[test]
fn held_passes_without_host() {
    let repo = Repo::new();
    let ctx = CheckCtx {
        top: &repo.0,
        run: "unused",
        state_dir: &repo.0,
        answers: &[],
        on_done: true,
    };
    assert_eq!(
        check_with(
            &ctx,
            &Never,
            &Settings {
                pull_request_hold: true
            }
        ),
        Outcome::Pass
    );
}
#[test]
fn probe_does_not_call_host() {
    let repo = Repo::new();
    let ctx = CheckCtx {
        top: &repo.0,
        run: "unused",
        state_dir: &repo.0,
        answers: &[],
        on_done: false,
    };
    next(check_with(&ctx, &Never, &Settings::default()), "done");
}
#[test]
fn repository_from_origin_url() {
    for url in [
        "git@github.com:example/project.git",
        "https://github.com/example/project.git",
        "https://github.com/example/project",
        "ssh://git@github.com/example/project.git",
    ] {
        assert_eq!(
            repository_from_origin(url).as_deref(),
            Some("example/project")
        );
    }
    assert_eq!(
        repository_from_origin("https://example.org/example/project.git"),
        None
    );
}

#[test]
fn missing_token_names_gh_token() {
    const CHILD: &str = "ADLC_PULL_REQUEST_MISSING_TOKEN_TEST";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "missing_token_names_gh_token", "--nocapture"])
            .env(CHILD, "1")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        return;
    }
    let repo = Repo::new();
    let error = adlc_core::pull_request_step::GitHubPullRequests::from_env(&repo.0)
        .err()
        .expect("missing token refuses");
    assert!(error.next.contains("GH_TOKEN"));
    assert!(error.next.contains("gh auth token"));
}

#[test]
fn merged_pull_request_stop_stops_the_run() {
    use adlc_core::{
        engine::Engine,
        state::Question,
        steps::{Step, StepTable},
    };
    use serde_json::json;
    let repo = Repo::new();
    let engine = Engine::new(
        repo.0.clone(),
        StepTable::new(vec![Step {
            id: "pull-request",
            instruction: "Call done.",
            may_write: &[],
            why: "Synthetic merged pull request.",
            check: |_| Outcome::Ask {
                questions: vec![Question {
                    id: "pull-request-merged".into(),
                    text: "The pull request was merged. Stop?".into(),
                    options: vec!["stop".into()],
                }],
            },
            dispatch: None,
        }])
        .unwrap(),
    );
    let start =
        engine.handle(&json!({"session":"merged-test","op":"start","request":"Synthetic change"}));
    assert_eq!(start["ok"], true, "{start}");
    let answer = engine.handle(&json!({"session":"merged-test","op":"answer","question":"pull-request-merged","text":"stop"}));
    assert_eq!(answer["ok"], true, "{answer}");
    assert!(answer["step"].is_null(), "{answer}");
    let status = engine.handle(&json!({"session":"merged-test","op":"status"}));
    assert_eq!(status["status"], "stopped", "{status}");
}
