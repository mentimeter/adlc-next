#[path = "support/pull_server.rs"]
mod pull_server;
#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod signing_fixture;
mod support;

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use support::model::{Call, Model};

const PR: &str = "https://github.com/example/project/pull/7";
const PULLS: &str = "/repos/example/project/pulls";
const REVIEWS: &str = "/repos/example/project/pulls/7/reviews?per_page=100&page=1";

fn git(repo: &Path, args: &[&str]) -> String {
    signing_fixture::git(repo, args).trim().to_owned()
}

fn host_env(host: &pull_server::Server) -> Vec<(&'static str, String)> {
    vec![
        ("GH_TOKEN", ["synthetic", "write"].join("-")),
        ("GITHUB_API_URL", host.url.clone()),
        ("GITHUB_REPOSITORY", "example/project".into()),
    ]
}

fn setup(team: bool, host: &pull_server::Server) -> (Model, PathBuf) {
    setup_with(team, json!(["reader", "owner"]), host)
}

fn setup_with(team: bool, reviewers: Value, host: &pull_server::Server) -> (Model, PathBuf) {
    let model = Model::builtin("team-review").with_env(host_env(host));
    std::fs::write(
        model.repo.join(".adlc/config.json"),
        json!({"signing":{"mode":"unsigned"},"test":{"command":"git status --short"},"planReview":{"team":team,"reviewers":reviewers}}).to_string(),
    ).unwrap();
    support::planning::commit(&model.repo, ".adlc/config.json");
    let origin = model.repo.join(".git/origin");
    git(
        &model.repo,
        &[
            "init",
            "--bare",
            "--initial-branch=master",
            origin.to_str().unwrap(),
        ],
    );
    git(
        &model.repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&model.repo, &["push", "origin", "master"]);
    git(&model.repo, &["switch", "-c", "change"]);
    host.respond_path(&format!("POST {PULLS}"), 201, pull());
    host.respond_path(
        "POST /repos/example/project/pulls/7/requested_reviewers",
        201,
        json!({}),
    );
    host.respond_path(
        "POST /repos/example/project/issues/7/comments",
        201,
        json!({}),
    );
    host.respond_path(REVIEWS, 200, json!([]));
    host.respond_path("/user", 200, json!({"login":"owner"}));
    (model, origin)
}

fn pull() -> Value {
    json!({"number":7,"html_url":PR,"user":{"login":"owner"},"state":"open","draft":true,
        "head":{"ref":"change","repo":{"full_name":"example/project"}}})
}

fn review(id: u64, login: &str, state: &str, commit: &str) -> Value {
    json!({"id":id,"user":{"login":login,"type":"User"},"state":state,"commit_id":commit,
        "submitted_at":format!("2026-01-01T00:00:{id:02}Z")})
}

fn waiting(packet: &Value, state: &str) {
    assert_eq!(packet["step"], "plan-approval", "{packet}");
    assert_eq!(packet["waitingFor"], "owner", "{packet}");
    assert_eq!(packet["planReview"]["state"], state, "{packet}");
    assert!(packet.get("approvalPrompt").is_none(), "{packet}");
    assert!(packet["questions"][0]["id"].is_string(), "{packet}");
}

fn cli(model: &Model, host: &pull_server::Server) -> std::process::Command {
    let mut command = support::command();
    command.current_dir(&model.repo).envs(host_env(host));
    command
}

fn chat(model: &Model, host: &pull_server::Server, packet: &Value) -> Value {
    chat_with_env(model, host, packet, [])
}

fn chat_with_env<'a>(
    model: &Model,
    host: &pull_server::Server,
    packet: &Value,
    env: impl IntoIterator<Item = (&'a str, String)>,
) -> Value {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = cli(model, host)
        .envs(env)
        .args(["approve", "--chat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let run = packet["run"].as_str().unwrap();
    let covered = adlc_core::planning::covered_plan(&model.repo, run).unwrap();
    let spec = model
        .repo
        .canonicalize()
        .unwrap()
        .join(format!(".adlc/changes/{run}/spec.md"));
    let input = adlc_core::approve::prompt(&spec, Some("Export rows"), &covered);
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            json!({"session":"s-1","input":input,"answers":[["Approve"]],"nonces":model.nonces()})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap()
}

fn pull_request_packet(model: &Model, run: &str) -> Value {
    let repo = adlc_core::git::discover(&model.repo).unwrap();
    let mut st = adlc_core::state::load(&repo.common_dir, run).unwrap();
    st.open = 0;
    st.waiting_for = adlc_core::state::WaitingFor::Agent;
    st.questions.clear();
    let table =
        adlc_core::steps::StepTable::new(vec![adlc_core::pull_request_step::step()]).unwrap();
    adlc_core::engine::Engine::new(model.repo.clone(), table)
        .packet(&st, &repo)
        .unwrap()
}

fn pull_request_engine(model: &Model, run: &str) -> adlc_core::engine::Engine {
    let repo = adlc_core::git::discover(&model.repo).unwrap();
    let dir = adlc_core::state::run_dir(&repo.common_dir, run);
    let mut st = adlc_core::state::load(&repo.common_dir, run).unwrap();
    st.open = 0;
    st.waiting_for = adlc_core::state::WaitingFor::Agent;
    st.questions.clear();
    adlc_core::state::save_atomic(&dir, &st).unwrap();
    let table =
        adlc_core::steps::StepTable::new(vec![adlc_core::pull_request_step::step()]).unwrap();
    table.bind(&dir).unwrap();
    adlc_core::engine::Engine::new(model.repo.clone(), table)
}

#[test]
fn pull_request_guard_only_allows_the_stored_number_or_current_branch() {
    let host = pull_server::Server::new();
    let (mut model, _) = setup(true, &host);
    let packet = open_approval(&mut model, true);
    let run = packet["run"].as_str().unwrap();
    let engine = pull_request_engine(&model, run);
    for (command, decision) in [
        ("gh pr ready 8", "deny"),
        ("gh pr edit --body Description 8", "deny"),
        (
            "gh pr edit --body Description https://example.org/pr/7",
            "deny",
        ),
        ("gh pr ready 7", "allow"),
        ("gh pr edit 7 --body Description", "allow"),
        ("gh pr ready", "allow"),
        ("gh pr edit --body 8", "allow"),
    ] {
        let reply = engine.handle(&json!({
            "op":"tool-before","session":"s-1","tool":"bash","args":{"command":command},
        }));
        assert_eq!(reply["decision"], decision, "{command}: {reply}");
    }
}

#[test]
fn pull_request_nudge_names_the_team_review_draft() {
    let host = pull_server::Server::new();
    let (mut model, _) = setup(true, &host);
    let packet = open_approval(&mut model, true);
    let run = packet["run"].as_str().unwrap();
    let engine = pull_request_engine(&model, run);
    let reply = engine.handle(&json!({"op":"turn-ended","session":"s-1"}));
    let nudge = reply["nudge"].as_str().unwrap();
    assert!(nudge.contains("gh pr edit 7"), "{reply}");
    assert!(nudge.contains("gh pr ready 7"), "{reply}");
    assert!(!nudge.contains("gh pr create"), "{reply}");
}

#[test]
fn team_review_ignores_the_token_user_and_bots() {
    let host = pull_server::Server::new();
    let (mut model, _) = setup(true, &host);
    let mut existing = pull();
    existing["user"]["login"] = json!("author");
    host.respond(json!([existing]));
    let packet = open_approval(&mut model, true);
    let commit = packet["planReview"]["commit"].as_str().unwrap();
    host.respond_path(
        REVIEWS,
        200,
        json!([review(1, "Owner", "APPROVED", commit)]),
    );
    waiting(&model.one(Call::send("next")), "waiting");
    let mut bot = review(2, "reader", "APPROVED", commit);
    bot["user"]["type"] = json!("Bot");
    host.respond_path(REVIEWS, 200, json!([bot]));
    waiting(&model.one(Call::send("next")), "waiting");
    let calls = host.requests.lock().unwrap();
    assert_eq!(
        calls.iter().filter(|r| r.starts_with("GET /user ")).count(),
        2
    );
}

#[test]
fn without_named_reviewers_only_a_person_with_a_repository_role_counts() {
    let host = pull_server::Server::new();
    let (mut model, _) = setup_with(true, json!([]), &host);
    let packet = open_approval(&mut model, true);
    waiting(&packet, "waiting");
    let commit = git(&model.repo, &["rev-parse", "HEAD"]);
    // Any GitHub user can review a public pull request. Without a role, the approval waits.
    for association in [
        None,
        Some("NONE"),
        Some("CONTRIBUTOR"),
        Some("FIRST_TIME_CONTRIBUTOR"),
    ] {
        let mut approval = review(1, "outsider", "APPROVED", &commit);
        if let Some(association) = association {
            approval["author_association"] = json!(association);
        }
        host.respond_path(REVIEWS, 200, json!([approval]));
        waiting(&model.one(Call::send("next")), "waiting");
    }
    let mut approval = review(2, "teammate", "APPROVED", &commit);
    approval["author_association"] = json!("MEMBER");
    host.respond_path(REVIEWS, 200, json!([approval]));
    let offered = model.one(Call::send("next"));
    assert!(offered["forward"].is_string(), "{offered}");
}

#[test]
fn reviewer_request_failure_does_not_log_an_opened_review() {
    let host = pull_server::Server::new();
    let (mut model, _) = setup(true, &host);
    host.respond_path(
        "POST /repos/example/project/pulls/7/requested_reviewers",
        403,
        json!({}),
    );
    let packet = open_approval(&mut model, true);
    waiting(&packet, "failed");
    let events = model.log(packet["run"].as_str().unwrap());
    assert!(!events.iter().any(|e| e["event"] == "plan-review-opened"));
    assert!(events.iter().any(|e| e["event"] == "plan-review-failed"));
    assert!(model.one(Call::send("status"))["planReview"]["openedAt"].is_null());
}

#[test]
fn team_review_refuses_unbound_local_origin_before_push_or_host_call() {
    let host = pull_server::Server::new();
    let (model, origin) = setup(true, &host);
    let mut env = host_env(&host);
    env.push(("GITHUB_API_URL", String::new()));
    let mut model = model.with_env(env);
    let packet = open_approval(&mut model, true);
    waiting(&packet, "failed");
    assert!(
        packet["planReview"]["error"]
            .as_str()
            .unwrap()
            .contains("GITHUB_API_URL")
    );
    assert!(host.requests.lock().unwrap().is_empty());
    assert!(git(&origin, &["branch", "--list", "change"]).is_empty());
}

#[test]
fn team_review_host_failure_names_the_permissions_it_needs() {
    let host = pull_server::Server::new();
    let (model, _) = setup(true, &host);
    let mut env = host_env(&host);
    env.extend([("GH_TOKEN", String::new()), ("GITHUB_TOKEN", String::new())]);
    env.push((
        "ADLC_NEXT_GH",
        model
            .repo
            .join(".git/missing-gh")
            .to_string_lossy()
            .into_owned(),
    ));
    let mut model = model.with_env(env);
    let packet = open_approval(&mut model, true);
    waiting(&packet, "failed");
    let error = packet["planReview"]["error"].as_str().unwrap();
    for text in ["push", "comment", "open pull requests"] {
        assert!(error.contains(text), "{error}");
    }
    assert!(!error.contains("read token"), "{error}");
}

#[test]
fn invalid_personal_settings_do_not_block_start_or_plan_approval() {
    let host = pull_server::Server::new();
    let (model, _) = setup(false, &host);
    let mut model = model.with_personal_settings();
    let path = model.repo.join(".git/personal/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "{").unwrap();
    let packet = open_approval(&mut model, false);
    assert!(packet["approvalPrompt"].is_object(), "{packet}");
    assert!(packet.get("planReview").is_none(), "{packet}");
    for op in ["next", "done"] {
        let called = model.one(Call::send(op));
        assert_eq!(called["step"], "plan-approval", "{called}");
        assert!(called["approvalPrompt"].is_object(), "{called}");
    }
    let mut env = host_env(&host);
    env.push(("ADLC_NEXT_SETTINGS", path.to_str().unwrap().into()));
    let approval = chat_with_env(&model, &host, &packet, env);
    assert_eq!(approval["ok"], true, "{approval}");
    assert!(host.requests.lock().unwrap().is_empty());
}

#[test]
fn unavailable_base_config_does_not_block_approval_without_review_state() {
    let host = pull_server::Server::new();
    let (mut model, _) = setup(false, &host);
    let packet = open_approval(&mut model, false);
    let run = packet["run"].as_str().unwrap();
    let repo = adlc_core::git::discover(&model.repo).unwrap();
    let dir = adlc_core::state::run_dir(&repo.common_dir, run);
    let mut st = adlc_core::state::load(&repo.common_dir, run).unwrap();
    st.signal_base = Some(adlc_core::state::SignalBase {
        base: Some("a".repeat(40)),
        start_head: None,
    });
    adlc_core::state::save_atomic(&dir, &st).unwrap();
    let next = model.one(Call::send("next"));
    assert!(next["approvalPrompt"].is_object(), "{next}");
    let approval = chat(&model, &host, &next);
    assert_eq!(approval["ok"], true, "{approval}");
}

#[test]
fn team_review_off_never_contacts_host_or_pushes_run_branch() {
    let host = pull_server::Server::new();
    let (mut model, origin) = setup(false, &host);
    let packet = approval_packet(&mut model);
    assert!(packet.get("planReview").is_none(), "{packet}");
    assert!(packet.get("approvalPrompt").is_some(), "{packet}");
    assert!(host.requests.lock().unwrap().is_empty());
    assert!(git(&origin, &["branch", "--list", "change"]).is_empty());
}

#[test]
fn team_review_guard_guidance_follows_the_current_packet() {
    for failed in [false, true] {
        let host = pull_server::Server::new();
        let (mut model, _) = setup(true, &host);
        if failed {
            host.respond_path(
                "POST /repos/example/project/pulls/7/requested_reviewers",
                403,
                json!({}),
            );
        }
        let packet = open_approval(&mut model, true);
        waiting(&packet, if failed { "failed" } else { "waiting" });
        support::session_discovery::check_packet_next(|tool, args| {
            model.one(Call::send_with(
                "tool-before",
                json!({"tool":tool,"args":args}),
            ))
        });
    }
}

#[test]
fn team_review_opens_draft_and_requires_latest_eligible_review() {
    let host = pull_server::Server::new();
    let (mut model, origin) = setup(true, &host);
    let packet = open_approval(&mut model, true);
    waiting(&packet, "waiting");
    let run = packet["run"].as_str().unwrap();
    let commit = git(&model.repo, &["rev-parse", "HEAD"]);
    assert_eq!(git(&origin, &["rev-parse", "refs/heads/change"]), commit);
    assert_eq!(packet["planReview"]["url"], PR);
    let covered = adlc_core::planning::covered_plan(&model.repo, run).unwrap();
    let bodies = host.bodies.lock().unwrap().clone();
    assert_eq!(bodies[0]["base"], "master");
    assert_eq!(bodies[0]["head"], "change");
    assert_eq!(bodies[0]["draft"], true);
    let body = bodies[0]["body"].as_str().unwrap();
    for text in [
        adlc_core::approve::prompt_body(&covered),
        covered.hash(),
        commit.clone(),
        "@reader".into(),
    ] {
        assert!(body.contains(&text), "{body}");
    }
    assert_eq!(bodies[1]["reviewers"], json!(["reader", "owner"]));
    host.respond_path(
        REVIEWS,
        200,
        json!([review(9, "reader", "APPROVED", &commit)]),
    );
    let offered = model.one(Call::send("next"));
    assert!(offered["forward"].is_string(), "{offered}");
    host.respond_path(REVIEWS, 200, json!([]));
    let refused = chat(&model, &host, &packet);
    assert_eq!(
        refused["refusal"]["code"], "team-review-pending",
        "{refused}"
    );
    assert_eq!(refused["refusal"]["audience"], "owner", "{refused}");
    assert!(refused.to_string().contains(PR));
    let next = refused["refusal"]["next"].as_str().unwrap();
    assert!(
        next.contains("confirm") && next.contains("skip-team-review"),
        "{next}"
    );
    assert!(next.contains("kind `skip-team-review`"), "{next}");
    assert!(!next.to_lowercase().contains("terminal"), "{next}");
    host.respond_path(
        REVIEWS,
        200,
        json!([
            review(1, "owner", "APPROVED", &commit),
            review(2, "reader", "APPROVED", &"a".repeat(40)),
            review(3, "outsider", "APPROVED", &commit),
            review(4, "Reader", "APPROVED", &commit),
            review(5, "reader", "CHANGES_REQUESTED", &commit),
        ]),
    );
    waiting(&model.one(Call::send("done")), "waiting");
    host.respond_path(
        REVIEWS,
        200,
        json!([review(9, "reader", "APPROVED", &commit)]),
    );
    let offered = model.one(Call::send("next"));
    assert!(offered["forward"].is_string(), "{offered}");
    host.respond_path(
        REVIEWS,
        200,
        json!([
            review(1, "owner", "APPROVED", &commit),
            review(2, "reader", "APPROVED", &"a".repeat(40)),
            review(3, "outsider", "APPROVED", &commit),
            review(4, "Reader", "APPROVED", &commit),
            review(5, "reader", "CHANGES_REQUESTED", &commit),
        ]),
    );
    assert_eq!(
        chat(&model, &host, &packet)["refusal"]["code"],
        "team-review-pending"
    );
    host.respond_path(REVIEWS, 503, json!({}));
    let failed_read = model.one(Call::send("next"));
    waiting(&failed_read, "waiting");
    assert!(failed_read["planReview"]["error"].is_string());
    host.respond_path(
        REVIEWS,
        200,
        json!(vec![review(6, "reader", "APPROVED", &commit); 100]),
    );
    let page_two = format!("{}2", REVIEWS.strip_suffix('1').unwrap());
    host.respond_path(
        &page_two,
        200,
        json!([review(7, "reader", "CHANGES_REQUESTED", &commit)]),
    );
    waiting(&model.one(Call::send("next")), "waiting");
    host.respond_path(
        &page_two,
        200,
        json!([
            review(8, "reader", "APPROVED", &commit),
            review(9, "reader", "COMMENTED", &commit),
        ]),
    );
    let ready = model.one(Call::send("next"));
    assert_eq!(ready["planReview"]["approvedBy"], "reader", "{ready}");
    assert!(ready.get("approvalPrompt").is_some(), "{ready}");
    host.respond_path(REVIEWS, 503, json!({}));
    assert_eq!(
        chat(&model, &host, &ready)["refusal"]["code"],
        "team-review-pending"
    );
    assert_eq!(
        model.one(Call::send("status"))["planReview"]["state"],
        "waiting"
    );
    host.respond_path(
        REVIEWS,
        200,
        json!([review(9, "reader", "APPROVED", &commit)]),
    );
    let offered = model.one(Call::send("next"));
    assert!(offered["forward"].is_string(), "{offered}");
    host.respond_path(
        REVIEWS,
        200,
        json!([review(8, "reader", "DISMISSED", &commit)]),
    );
    assert_eq!(
        chat(&model, &host, &ready)["refusal"]["code"],
        "team-review-pending"
    );
    host.respond_path(
        REVIEWS,
        200,
        json!([review(9, "reader", "APPROVED", &commit)]),
    );
    let offered = model.one(Call::send("next"));
    assert!(offered["forward"].is_string(), "{offered}");
    let signed = chat(&model, &host, &ready);
    assert_eq!(signed["ok"], true, "{signed}");
    assert_eq!(model.one(Call::send("done"))["step"], "test-first");
    let tail = pull_request_packet(&model, run);
    let instruction = tail["instruction"].as_str().unwrap();
    assert!(
        instruction.contains("gh pr edit 7") && instruction.contains("gh pr ready 7"),
        "{tail}"
    );
    assert!(!instruction.contains("gh pr create"), "{tail}");
    let events = model.log(run);
    assert!(events.iter().any(|e| e["event"] == "plan-review-opened"));
    assert!(events.iter().any(|e| e["event"] == "plan-review-approved"
        && e["approvedBy"] == "reader"
        && e["commit"] == commit));
}

#[test]
fn team_review_comments_on_existing_pull_request() {
    let host = pull_server::Server::new();
    let (mut model, _) = setup(true, &host);
    host.respond(json!([pull()]));
    let packet = open_approval(&mut model, true);
    waiting(&packet, "waiting");
    let tail = pull_request_packet(&model, packet["run"].as_str().unwrap());
    assert!(
        tail["instruction"]
            .as_str()
            .unwrap()
            .contains("gh pr create"),
        "{tail}"
    );
    let requests = host.requests.lock().unwrap();
    assert!(
        requests
            .iter()
            .any(|r| r.starts_with("POST /repos/example/project/issues/7/comments "))
    );
    assert!(
        !requests
            .iter()
            .any(|r| r.starts_with(&format!("POST {PULLS} ")))
    );
}

#[test]
fn team_review_asks_again_after_a_committed_plan_change() {
    let host = pull_server::Server::new();
    let (mut model, origin) = setup(true, &host);
    let first = open_approval(&mut model, true);
    waiting(&first, "waiting");
    host.respond(json!([pull()]));
    let old = first["planReview"]["commit"].as_str().unwrap();
    host.respond_path(REVIEWS, 200, json!([review(1, "reader", "APPROVED", old)]));
    let approved = model.one(Call::send("next"));
    assert!(approved.get("approvalPrompt").is_some(), "{approved}");
    let followup = model.one(Call::send_with(
        "answer",
        json!({
            "question":approved["questions"][0]["id"], "text":"change",
        }),
    ));
    let asked = model.one(Call::send_with(
        "answer",
        json!({
            "question":followup["questions"][0]["id"], "text":"Leave local caching out of scope.",
        }),
    ));
    assert!(asked["dispatch"].is_object(), "{asked}");
    let run = first["run"].as_str().unwrap();
    model.replay(vec![Call::write(
        format!(".adlc/changes/{run}/spec.md"),
        support::planning::SPEC.replace("Remote storage.", "Local caching."),
    )]);
    let calls = host.requests.lock().unwrap().len();
    let uncommitted = model.one(Call::send("next"));
    waiting(&uncommitted, "waiting");
    assert_eq!(host.requests.lock().unwrap().len(), calls);
    assert_eq!(git(&origin, &["rev-parse", "refs/heads/change"]), old);
    support::planning::commit(&model.repo, &format!(".adlc/changes/{run}"));
    let revised = model.one(Call::send("done"));
    waiting(&revised, "waiting");
    assert_eq!(first["planReview"]["url"], revised["planReview"]["url"]);
    let commit = revised["planReview"]["commit"].as_str().unwrap();
    assert_ne!(commit, old);
    assert_eq!(git(&origin, &["rev-parse", "refs/heads/change"]), commit);
    assert!(
        host.bodies.lock().unwrap()[2]["body"]
            .as_str()
            .unwrap()
            .contains("Local caching.")
    );
    waiting(&model.one(Call::send("next")), "waiting");
    host.respond_path(
        REVIEWS,
        200,
        json!([review(2, "reader", "APPROVED", commit)]),
    );
    assert_eq!(
        model.one(Call::send("next"))["planReview"]["state"],
        "approved"
    );
    let requests = host.requests.lock().unwrap();
    assert_eq!(
        requests
            .iter()
            .filter(|line| line.starts_with(&format!("POST {PULLS} ")))
            .count(),
        1
    );
    assert_eq!(
        requests
            .iter()
            .filter(|line| line.starts_with("POST /repos/example/project/issues/7/comments "))
            .count(),
        1
    );
}

#[test]
fn team_review_refuses_default_and_divergent_branches_before_contacting_github() {
    let host = pull_server::Server::new();
    let (mut default, origin) = setup(true, &host);
    git(&default.repo, &["switch", "master"]);
    let base = git(&origin, &["rev-parse", "master"]);
    let packet = open_approval(&mut default, true);
    waiting(&packet, "failed");
    assert!(
        packet["planReview"]["error"]
            .as_str()
            .unwrap()
            .contains("default branch")
    );
    assert_eq!(git(&origin, &["rev-parse", "master"]), base);

    let (mut divergent, origin) = setup(true, &host);
    git(&divergent.repo, &["switch", "-c", "parallel"]);
    git(
        &divergent.repo,
        &["commit", "--allow-empty", "-m", "Other work"],
    );
    git(
        &divergent.repo,
        &["push", "origin", "HEAD:refs/heads/change"],
    );
    let other = git(&origin, &["rev-parse", "refs/heads/change"]);
    git(&divergent.repo, &["switch", "change"]);
    let packet = open_approval(&mut divergent, true);
    waiting(&packet, "failed");
    assert!(
        packet["planReview"]["error"]
            .as_str()
            .unwrap()
            .contains("does not contain")
    );
    assert_eq!(git(&origin, &["rev-parse", "refs/heads/change"]), other);
    assert!(host.requests.lock().unwrap().is_empty());
}

#[test]
fn team_review_status_and_dashboard_only_read_stored_state() {
    let host = pull_server::Server::new();
    let (mut model, _) = setup(true, &host);
    let packet = open_approval(&mut model, true);
    let calls = host.requests.lock().unwrap().len();
    let stored = model.one(Call::send("status"));
    assert_eq!(stored["planReview"]["state"], "waiting", "{stored}");
    assert_eq!(stored["planReview"]["schema"], "adlc.plan-review/1");
    assert!(stored["planReview"]["openedAt"].is_number());
    let output = cli(&model, &host)
        .args(["dashboard", "--once", "--json"])
        .output()
        .unwrap();
    let view: Value = serde_json::from_slice(&output.stdout).unwrap();
    let row = view["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["run"] == packet["run"])
        .unwrap();
    assert_eq!(row["planReview"], stored["planReview"]);
    let output = cli(&model, &host)
        .env("COLUMNS", "100")
        .args(["dashboard", "--once"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&output.stdout).contains("Team review: waiting on #7 since "));
    assert_eq!(host.requests.lock().unwrap().len(), calls);
}

#[cfg(unix)]
fn terminal(model: &Model, host: &pull_server::Server, args: &[&str], input: &str) -> String {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    let cli = cli(model, host);
    let mut tty = std::process::Command::new("script");
    tty.current_dir(&model.repo)
        .envs(cli.get_envs().filter_map(|(k, v)| v.map(|v| (k, v))));
    for (k, v) in cli.get_envs() {
        if v.is_none() {
            tty.env_remove(k);
        }
    }
    if cfg!(target_os = "macos") {
        tty.args(["-q", "/dev/null", support::BIN]).args(args);
    } else {
        tty.args([
            "-q",
            "-c",
            &format!("'{}' {}", support::BIN, args.join(" ")),
            "/dev/null",
        ]);
    }
    let mut child = tty
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut output = Vec::new();
    let mut line = Vec::new();
    while stdout.read_until(b'\n', &mut line).unwrap() != 0 {
        if String::from_utf8_lossy(&line).contains("Type approve to sign this plan:") {
            let answer = if input.is_empty() { "\n" } else { input };
            stdin.write_all(answer.as_bytes()).unwrap();
            stdin.flush().unwrap();
        }
        output.append(&mut line);
    }
    child.wait().unwrap();
    String::from_utf8_lossy(&output).into()
}

#[cfg(unix)]
#[test]
fn chat_team_review_skip_is_bound_to_the_covered_plan() {
    use std::io::Write;
    use std::process::Stdio;
    let host = pull_server::Server::new();
    let (mut model, _) = setup(true, &host);
    let packet = open_approval(&mut model, true);
    let run = packet["run"].as_str().unwrap();
    let covered = adlc_core::planning::covered_plan(&model.repo, run).unwrap();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"skip-team-review","params":{"run":run},"reason":"Proceed without waiting"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let shown = prompt["confirmPrompt"]["args"]["questions"][0]["question"]
        .as_str()
        .unwrap();
    assert!(
        shown.contains(&adlc_core::approve::prompt_body(&covered)),
        "{shown}"
    );
    let send = |request: Value| {
        let mut child = cli(&model, &host)
            .args(["approve", "--chat"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(request.to_string().as_bytes())
            .unwrap();
        serde_json::from_slice::<Value>(&child.wait_with_output().unwrap().stdout).unwrap()
    };
    let typed = send(
        json!({"session":"s-1","tool":"question","input":prompt["confirmPrompt"]["args"],"answers":[["Yes, skip this team review"]]}),
    );
    let text = typed["text"].as_str().unwrap_or_default().to_lowercase();
    assert!(
        text.contains("nothing") && text.contains("page") && text.contains("terminal"),
        "{typed}"
    );
    let pending_state: Value = serde_json::from_slice(
        &std::fs::read(
            model
                .repo
                .join(format!(".git/adlc-next/runs/{run}/state.json")),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(
        pending_state.get("team_review_skip").is_none(),
        "{pending_state}"
    );
    let reply = send(
        json!({"session":"s-1","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":"Yes, skip this team review"},"nonces":[prompt["forward"]]}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    let state: Value = serde_json::from_slice(
        &std::fs::read(
            model
                .repo
                .join(format!(".git/adlc-next/runs/{run}/state.json")),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(state["team_review_skip"], covered.hash());
    assert!(!adlc_core::planning::has_approval(&model.repo, run).unwrap());
    let next = model.one(Call::send("next"));
    assert_eq!(next["planReview"]["state"], "skipped", "{next}");
    assert!(next["approvalPrompt"].is_object(), "{next}");
    let approval = chat(&model, &host, &packet);
    assert!(
        approval["text"]
            .as_str()
            .is_some_and(|text| text.contains("approved the plan")),
        "{approval}"
    );
}

#[test]
fn relayed_team_review_skip_preserves_plan_approval() {
    let host = pull_server::Server::new();
    let (mut model, _) = setup(true, &host);
    let packet = open_approval(&mut model, true);
    let run = packet["run"].as_str().unwrap();
    let covered = adlc_core::planning::covered_plan(&model.repo, run).unwrap();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"skip-team-review","params":{"run":run},"reason":"Proceed"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let reply = model.one(Call::send_with(
        "confirm",
        json!({"kind":"skip-team-review","reply":"continue without review"}),
    ));
    assert_eq!(reply["teamReviewSkip"], covered.hash(), "{reply}");
    assert!(!adlc_core::planning::has_approval(&model.repo, run).unwrap());
    let log = model.log(run);
    let entry = log
        .iter()
        .find(|entry| entry["request"]["kind"] == "skip-team-review")
        .unwrap();
    assert_eq!(entry["request"]["source"], "agent-relayed");
    assert_eq!(entry["request"]["words"], "continue without review");
    let next = model.one(Call::send("next"));
    assert_eq!(next["planReview"]["state"], "skipped", "{next}");
    assert!(next["approvalPrompt"].is_object(), "{next}");
}

#[test]
fn relayed_team_review_skip_reports_a_log_failure_after_state_was_saved() {
    let host = pull_server::Server::new();
    let (mut model, _) = setup(true, &host);
    let packet = open_approval(&mut model, true);
    let run = packet["run"].as_str().unwrap();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"skip-team-review","params":{"run":run},"reason":"Proceed"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    std::fs::rename(dir.join("log.jsonl"), dir.join("saved-log")).unwrap();
    std::fs::create_dir(dir.join("log.jsonl")).unwrap();
    let reply = model.one(Call::send_with(
        "confirm",
        json!({"kind":"skip-team-review","reply":"continue without review"}),
    ));
    assert_eq!(reply["refusal"]["code"], "confirmation-log", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("review is skipped")
    );
    let state: Value =
        serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
    assert!(state["team_review_skip"].is_string());
}

#[test]
fn relayed_team_review_skip_refuses_a_changed_plan() {
    let host = pull_server::Server::new();
    let (mut model, _) = setup(true, &host);
    let packet = open_approval(&mut model, true);
    let run = packet["run"].as_str().unwrap();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"skip-team-review","params":{"run":run},"reason":"Proceed"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let path = model.repo.join(format!(".adlc/changes/{run}/spec.md"));
    let old = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        old.replace("Rows are exported.", "Rows are exported safely."),
    )
    .unwrap();
    support::planning::commit(&model.repo, &format!(".adlc/changes/{run}/spec.md"));
    let reply = model.one(Call::send_with(
        "confirm",
        json!({"kind":"skip-team-review","reply":"continue without review"}),
    ));
    assert_eq!(reply["refusal"]["code"], "confirmation-stale", "{reply}");
    assert!(!adlc_core::planning::has_approval(&model.repo, run).unwrap());
}

#[test]
fn team_review_skip_does_not_cover_a_changed_plan() {
    use std::io::Write;
    use std::process::Stdio;
    let host = pull_server::Server::new();
    let (mut model, _) = setup(true, &host);
    let packet = open_approval(&mut model, true);
    let run = packet["run"].as_str().unwrap();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"skip-team-review","params":{"run":run},"reason":"Proceed"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let mut child = cli(&model, &host)
        .args(["approve", "--chat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(json!({"session":"s-1","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":"Yes, skip this team review"},"nonces":[prompt["forward"]]}).to_string().as_bytes()).unwrap();
    let reply: Value = serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    let path = model.repo.join(format!(".adlc/changes/{run}/spec.md"));
    let old = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        old.replace("Rows are exported.", "Rows are exported safely."),
    )
    .unwrap();
    support::planning::commit(&model.repo, &format!(".adlc/changes/{run}/spec.md"));
    let next = model.one(Call::send("next"));
    assert_eq!(next["planReview"]["state"], "waiting", "{next}");
    assert!(!adlc_core::planning::has_approval(&model.repo, run).unwrap());
}

#[cfg(unix)]
#[test]
fn team_review_terminal_skip_is_kept_even_when_confirmation_is_cancelled() {
    let host = pull_server::Server::new();
    let (mut model, _) = setup(true, &host);
    let packet = open_approval(&mut model, true);
    let run = packet["run"].as_str().unwrap();
    let piped = cli(&model, &host)
        .args(["approve", "--without-team-review"])
        .output()
        .unwrap();
    assert!(!piped.status.success());
    let stderr = String::from_utf8_lossy(&piped.stderr);
    assert!(
        stderr.contains("this command requires a terminal"),
        "{stderr}"
    );
    assert!(
        stderr.contains("adlc_next") && stderr.contains("approve"),
        "{stderr}"
    );
    let refused = terminal(&model, &host, &["approve"], "");
    assert!(
        refused.contains(PR) && refused.contains("confirm") && refused.contains("skip-team-review"),
        "{refused}"
    );
    let cancelled = terminal(
        &model,
        &host,
        &["approve", "--without-team-review"],
        "cancel\n",
    );
    assert!(
        cancelled.contains("The plan was not approved."),
        "{cancelled}"
    );
    assert_eq!(
        model.one(Call::send("status"))["planReview"]["state"],
        "skipped"
    );
    assert!(
        model
            .log(run)
            .iter()
            .any(|e| e["event"] == "plan-review-skipped")
    );
    let signed = terminal(&model, &host, &["approve"], "approve\n");
    assert!(!signed.contains("The plan was not approved."), "{signed}");
    let note = "Note: unless your signing key needs a touch or a passphrase for each signature, \
                an agent with a terminal could approve in your name. See docs/signing-keys.md.";
    let shown = signed.find(note).expect(&signed);
    assert!(
        signed[shown..]
            .lines()
            .nth(1)
            .is_some_and(|l| l.contains("Type approve to sign this plan:")),
        "{signed}"
    );
    assert!(model.log(run).iter().any(|e| e["event"] == "plan-approved"));
}

#[cfg(unix)]
#[test]
fn team_review_opening_failure_leaves_only_terminal_skip() {
    let host = pull_server::Server::new();
    let (mut model, _) = setup(true, &host);
    host.respond_path(&format!("POST {PULLS}"), 403, json!({}));
    let packet = open_approval(&mut model, true);
    waiting(&packet, "failed");
    assert!(packet["planReview"]["error"].is_string());
    let run = packet["run"].as_str().unwrap();
    let calls = host.requests.lock().unwrap().len();
    waiting(&model.one(Call::send("next")), "failed");
    assert_eq!(host.requests.lock().unwrap().len(), calls);
    assert!(
        model
            .log(run)
            .iter()
            .any(|e| e["event"] == "plan-review-failed")
    );
    let signed = terminal(
        &model,
        &host,
        &["approve", "--without-team-review"],
        "approve\n",
    );
    assert!(
        model.log(run).iter().any(|e| e["event"] == "plan-approved"),
        "{signed}"
    );
}

#[test]
fn team_review_eval_never_contacts_host_or_pushes_run_branch() {
    let host = pull_server::Server::new();
    let (mut model, origin) = setup(true, &host);
    let outer = adlc_conformance::target_scratch!("team-review-eval");
    let eval_dir = outer.join("eval");
    std::fs::create_dir(&eval_dir).unwrap();
    let eval = eval_dir.canonicalize().unwrap().join("config.json");
    std::fs::write(
        &eval,
        r#"{"schema":"adlc.eval/1","planApproval":{"policy":"approve"}}"#,
    )
    .unwrap();
    let settings = model.repo.join(".git/settings.json");
    std::fs::write(&settings, r#"{"planReview":{"team":true}}"#).unwrap();
    let mut env = host_env(&host);
    env.extend([
        ("ADLC_NEXT_EVAL", eval.to_str().unwrap().into()),
        ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap().into()),
    ]);
    model = model.with_env(env);
    let packet = open_approval(&mut model, true);
    assert_eq!(packet["eval"], true, "{packet}");
    assert!(packet.get("planReview").is_none(), "{packet}");
    assert_eq!(packet["waitingFor"], "agent", "{packet}");
    assert!(host.requests.lock().unwrap().is_empty());
    assert!(git(&origin, &["branch", "--list", "change"]).is_empty());
}

fn approval_packet(model: &mut Model) -> Value {
    open_approval(model, false)
}

#[cfg(unix)]
#[test]
fn notification_plan_approval_without_team_review() {
    use support::notifier::{Stub, events};
    let mut model = Model::builtin("notify-approval").with_personal_settings();
    let stub = Stub::new(&model.repo, true, "");
    model = model.with_env(vec![(stub.env().0, stub.env().1.into())]);
    let packet = approval_packet(&mut model);
    assert!(packet["approvalPrompt"].is_object());
    let run = packet["run"].as_str().unwrap();
    model.one(Call::send("next"));
    stub.expect(&model.repo, &["Export rows waits for plan approval"]);
    assert_eq!(events(model.log(run)), vec![("plan-approval".into(), true)]);
}

#[cfg(unix)]
#[test]
fn notification_team_review_then_owner_approval() {
    use support::notifier::{Stub, events};
    let host = pull_server::Server::new();
    let (model, _) = setup(true, &host);
    let stub = Stub::new(&model.repo, true, "");
    let mut env = host_env(&host);
    env.push((stub.env().0, stub.env().1.into()));
    let mut model = model.with_personal_settings().with_env(env);
    let packet = open_approval(&mut model, true);
    waiting(&packet, "waiting");
    let run = packet["run"].as_str().unwrap();
    stub.expect(&model.repo, &["Export rows waits for team review"]);
    waiting(&model.one(Call::send("next")), "waiting");
    let commit = git(&model.repo, &["rev-parse", "HEAD"]);
    host.respond_path(
        REVIEWS,
        200,
        json!([review(1, "reader", "APPROVED", &commit)]),
    );
    assert!(model.one(Call::send("next"))["approvalPrompt"].is_object());
    model.one(Call::send("next"));
    stub.expect(
        &model.repo,
        &[
            "Export rows waits for team review",
            "Export rows waits for plan approval",
        ],
    );
    assert_eq!(
        events(model.log(run)),
        vec![("team-review".into(), true), ("plan-approval".into(), true)]
    );
}

#[cfg(unix)]
#[test]
fn notification_off_leaves_approval_state_and_log_without_notification_fields() {
    use support::notifier::{Stub, events};
    let mut model = Model::builtin("notify-off").with_personal_settings();
    let stub = Stub::new(&model.repo, false, "");
    model = model.with_env(vec![(stub.env().0, stub.env().1.into())]);
    let packet = approval_packet(&mut model);
    assert!(packet["approvalPrompt"].is_object());
    assert!(packet.get("notification").is_none(), "{packet}");
    let run = packet["run"].as_str().unwrap();
    let saved = std::fs::read_to_string(
        model
            .repo
            .join(format!(".git/adlc-next/runs/{run}/state.json")),
    )
    .unwrap();
    assert!(!saved.to_lowercase().contains("notif"), "{saved}");
    let log = model.log(run);
    assert!(
        log.iter()
            .all(|entry| entry["reply"].get("notification").is_none())
    );
    assert!(events(log).is_empty());
    stub.expect(&model.repo, &[]);
}

fn open_approval(model: &mut Model, committed: bool) -> Value {
    open_approval_with_capabilities(model, committed, json!({"approvalPrompt":true}))
}

fn open_approval_with_capabilities(
    model: &mut Model,
    committed: bool,
    capabilities: Value,
) -> Value {
    open_approval_with_spec(
        model,
        committed,
        capabilities,
        include_str!("../../adlc-ticket/tests/fixtures/specs/listed.md"),
    )
}

fn open_approval_with_spec(
    model: &mut Model,
    committed: bool,
    capabilities: Value,
    spec: &str,
) -> Value {
    let started = model.one(Call::send_with(
        "start",
        json!({"request":"Export rows", "capabilities":capabilities}),
    ));
    let run = started["run"].as_str().unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    model.replay(vec![
        Call::write(
            format!(".adlc/changes/{run}/ticket.json"),
            ticket.to_string(),
        ),
        Call::write(format!(".adlc/changes/{run}/spec.md"), spec),
    ]);
    if committed {
        support::planning::commit(&model.repo, &format!(".adlc/changes/{run}"));
    }
    assert_eq!(model.one(Call::send("done"))["step"], "questions");
    model.one(Call::send("done"))
}

#[test]
fn approval_packet_has_one_form_for_the_reported_capabilities() {
    for (capabilities, page, prompt) in [
        (
            json!({"approvalPrompt":true,"approvalPage":true}),
            true,
            false,
        ),
        (
            json!({"approvalPrompt":false,"approvalPage":true}),
            true,
            false,
        ),
        (
            json!({"approvalPrompt":true,"approvalPage":false}),
            false,
            true,
        ),
        (
            json!({"approvalPrompt":false,"approvalPage":false}),
            false,
            false,
        ),
    ] {
        let mut model = Model::builtin("approval-form-choice").with_personal_settings();
        let packet = open_approval_with_capabilities(&mut model, true, capabilities);
        assert_eq!(packet["step"], "plan-approval", "{packet}");
        assert_eq!(packet.get("approvalPage").is_some(), page, "{packet}");
        assert_eq!(packet.get("approvalPrompt").is_some(), prompt, "{packet}");
        if page {
            assert!(
                packet["approvalPage"]["parameters"]["ui"].is_string(),
                "{packet}"
            );
            assert_eq!(packet["approvalPage"]["parameters"]["awaitAnswer"], true);
        }
    }
}

#[test]
fn unsafe_approval_page_returns_a_refusal_instead_of_dropping_the_form() {
    let spec = include_str!("../../adlc-ticket/tests/fixtures/specs/listed.md")
        .replace("Keep exported rows readable.", "Keep refs/adlc readable.");
    // Without a question form, the refusal stays and names the approval id.
    let mut model = Model::builtin("approval-page-refusal").with_personal_settings();
    let reply = open_approval_with_spec(
        &mut model,
        true,
        json!({"approvalPrompt":false,"approvalPage":true}),
        &spec,
    );
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["refusal"]["code"], "approval-page-content", "{reply}");
    assert_eq!(reply["refusal"]["audience"], "agent", "{reply}");
    assert!(reply.get("approvalPrompt").is_none(), "{reply}");
    assert!(reply.get("approvalPage").is_none(), "{reply}");
    let next = reply["refusal"]["next"].as_str().unwrap();
    assert!(next.contains("`approval-"), "{reply}");
    // With a question form, the packet falls back to it and the step goes on.
    let mut model = Model::builtin("approval-page-fallback").with_personal_settings();
    let packet = open_approval_with_spec(
        &mut model,
        true,
        json!({"approvalPrompt":true,"approvalPage":true}),
        &spec,
    );
    assert_eq!(packet["step"], "plan-approval", "{packet}");
    assert!(packet.get("approvalPage").is_none(), "{packet}");
    assert_eq!(packet["approvalPrompt"]["tool"], "question", "{packet}");
}

#[test]
fn approval_page_names_the_repository_and_its_exact_page_is_allowed() {
    let mut model = Model::builtin("approval-page-repository").with_personal_settings();
    let spec = include_str!("../../adlc-ticket/tests/fixtures/specs/listed.md").replace(
        "Keep exported rows readable.",
        "Keep exported rows readable ([issue](https://github.com/example/adlc-next/issues/7)).",
    );
    let packet = open_approval_with_spec(
        &mut model,
        true,
        json!({"approvalPrompt":true,"approvalPage":true}),
        &spec,
    );
    assert_eq!(packet["step"], "plan-approval", "{packet}");
    let page = packet["approvalPage"].clone();
    let ui = page["parameters"]["ui"]
        .as_str()
        .unwrap_or_else(|| panic!("{packet}"));
    assert!(ui.contains("adlc-next/issues/7"), "{ui}");
    assert!(ui.contains("Button(\"Approve\""), "{ui}");
    let decide = |model: &mut Model, args: Value| {
        model.one(Call::send_with(
            "tool-before",
            json!({"tool":"openchamber_render","args":args}),
        ))["decision"]
            .clone()
    };
    assert_eq!(decide(&mut model, page.clone()), "allow");
    // Any change to the page loses the exception and gets the whole-string scan.
    let mut changed = page.clone();
    changed["parameters"]["ui"] = json!(ui.replace("readable", "readable soon"));
    assert_eq!(decide(&mut model, changed), "deny");
    let mut signing = page.clone();
    signing["parameters"]["ui"] = json!(ui.replace("readable", "readable; run adlc-next approve"));
    assert_eq!(decide(&mut model, signing), "deny");
}

#[test]
fn approve_without_a_question_names_the_open_approval_id() {
    let mut model = Model::builtin("approval-missing-question").with_personal_settings();
    let packet = open_approval(&mut model, true);
    assert_eq!(packet["step"], "plan-approval", "{packet}");
    let reply = model.one(Call::send_with("approve", json!({"reply":"approve"})));
    assert_eq!(reply["refusal"]["code"], "bad-request", "{reply}");
    let next = reply["refusal"]["next"].as_str().unwrap();
    assert!(next.contains("`approval-"), "{reply}");
}

#[test]
fn off_keeps_the_approval_packet() {
    let mut model = Model::builtin("plan-review-off").with_personal_settings();
    assert!(!model.repo.join(".git/personal/settings.json").exists());
    let packet = approval_packet(&mut model);
    let run = packet["run"].as_str().unwrap();
    let repo = adlc_core::git::discover(&model.repo).unwrap();
    let spec = repo.top.join(format!(".adlc/changes/{run}/spec.md"));
    let path = spec.to_string_lossy().replace('\\', "/");
    let placeholder = "<repo>/.adlc/changes/<run>/spec.md";
    let nonce = packet["forward"].as_str().expect("serve forwards a nonce");
    assert!(
        nonce.len() == 64
            && nonce
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
        "invalid forward nonce"
    );
    let mut normalized = packet.clone();
    normalized["forward"] = json!("<forward>");
    let actual = serde_json::to_string_pretty(&normalized).unwrap();
    let actual = actual
        .replace(&format!("<{path}>"), placeholder)
        .replace(&path, placeholder)
        .replace(run, "<run>");
    let golden = r####"{
  "approvalPrompt": {
    "args": {
      "questions": [
        {
          "header": "Plan approval",
          "options": [
            {
              "description": "Sign the plan with your git signing key and go on to the build.",
              "label": "Approve"
            },
            {
              "description": "Say what to change. The planner edits the plan, then you approve again.",
              "label": "Change"
            }
          ],
          "question": "### Export rows\n\n#### Intent\nKeep exported rows readable.\n\n#### Done when\n1. Rows are exported.\n2. Empty input works.\n\n#### Behavior choices\n- Rows export as plain text.\n\n#### Out of scope\n- Remote storage.\n\n#### Tests\n- Failing test required: yes\n- Skip reason: none\n\nThe Appendix, below the --- line in spec.md, says how the change is built. This approval does not cover it.\n\nApprove this plan? [See the full spec](<repo>/.adlc/changes/<run>/spec.md)."
        }
      ]
    },
    "tool": "question"
  },
  "dispatch": null,
  "forward": "<forward>",
  "id": "r-3",
  "instruction": "Show the core's approval request. If the packet asks a planner question instead, relay it and submit the owner's answer with answer, as at the questions step. The planner then links the answer before a new approval request. If the packet has approvalPage, render its arguments exactly. Otherwise, if it has approvalPrompt, call its tool with its args exactly. Never answer either prompt yourself. An approval that the owner typed before this request was shown, such as an early \"Approve\", approves no plan: show the request and ask again. If the owner approves in chat in any words, call adlc_next with action approve, the id of the plan they approved as question and their words verbatim as reply. If that id is stale, you cannot identify the plan they approved, or its notices changed, show the current request and ask for approval again. If the owner stops a prompt, tell them nothing was signed and show the current request again. Never submit approve with answer. If the owner asks for changes, submit change with answer, ask what to change using the core's follow-up question and submit the answer word for word. Only then dispatch the planner as given in the packet. Commit only the changed ticket.json, spec.md or questions.json paths with `git add -- <paths>` then `git commit -m \"chore(plan): update plan files\" -- <paths>`, and call done for a new approval request. After the owner approves, call done. On uncommitted-changes, follow its commit instructions, then call done again.",
  "mayWrite": [
    ".adlc/changes/<run>/**"
  ],
  "ok": true,
  "position": [
    3,
    7
  ],
  "questions": [
    {
      "id": "approval-c349c7af728e",
      "options": [
        "approve",
        "change"
      ],
      "text": "Approve this plan, or choose change.\n\n## Intent\nKeep exported rows readable.\n\n## Done when\nRows are exported.\nEmpty input works.\n\n## Behavior choices\n- Rows export as plain text.\n\n## Out of scope\n- Remote storage.\n\n## Tests\nFailing test required: yes\nSkip reason: none\n\nThe Appendix, below the --- line in spec.md, says how the change is built. This approval does not cover it."
    }
  ],
  "run": "<run>",
  "sessionTitle": "⏳ Export rows · plan approval",
  "step": "plan-approval",
  "waitingFor": "owner"
}"####;
    assert_eq!(actual, golden);
}

#[test]
fn express_settles_approval_and_returns_the_next_step() {
    // The fixed table opens plan-approval even when no risk signal asks for it.
    let mut model = Model::builtin("plan-review-express").with_personal_settings();
    model.replay(vec![Call::write(
        ".git/personal/settings.json",
        r#"{"approval":{"express":true}}"#,
    )]);
    let packet = approval_packet(&mut model);
    assert_eq!(packet["step"], "test-first", "{packet}");
    assert!(packet.get("approvalPrompt").is_none(), "{packet}");
    let run = packet["run"].as_str().unwrap();
    let chain = adlc_evidence::read_chain(&model.repo, run).unwrap();
    let [(commit, bytes)] = chain.as_slice() else {
        panic!("expected one approval: {chain:?}");
    };
    let statement: adlc_evidence::Statement = serde_json::from_slice(bytes).unwrap();
    assert_eq!(statement.predicate.step, "plan-approval");
    assert_eq!(
        adlc_evidence::actor(&model.repo, commit).unwrap(),
        "express"
    );
    assert_eq!(
        adlc_evidence::approval_source(&model.repo, commit).unwrap(),
        None
    );
    let message = signing_fixture::git(&model.repo, &["show", "-s", "--format=%B", commit]);
    assert!(!message.contains("Adlc-Approval-Source:"), "{message}");
    assert!(adlc_core::planning::has_approval(&model.repo, run).unwrap());
    let digest = adlc_core::planning::covered_plan(&model.repo, run)
        .unwrap()
        .hash();
    assert_eq!(statement.predicate.evidence[0].digest, digest);
    let repo = adlc_core::git::discover(&model.repo).unwrap();
    let state =
        serde_json::to_value(adlc_core::state::load(&repo.common_dir, run).unwrap()).unwrap();
    assert_eq!(state["answers"][0]["by"], "express");
    assert_eq!(state["answers"][0]["text"], "approve");
    assert!(
        model
            .log(run)
            .iter()
            .any(|event| event["event"] == "plan-approved"
                && event["source"] == "express"
                && event["commit"] == *commit
                && event["digest"] == digest)
    );
    assert_eq!(
        model.one(Call::send("status"))["planApproval"],
        json!({"by":"express","commit":commit,"digest":digest}),
    );
    model.replay(vec![Call::write(
        format!(".adlc/changes/{run}/spec.md"),
        support::planning::SPEC.replace("Remote storage.", "Local caching."),
    )]);
    assert!(
        model
            .one(Call::send("status"))
            .get("planApproval")
            .is_none()
    );
}

#[test]
fn express_uses_the_run_signer() {
    if signing_fixture::isolated("express_uses_the_run_signer") {
        return;
    }
    let mut model = Model::builtin("plan-review-signature").with_personal_settings();
    if !support::signing::ssh(&model.repo) {
        return;
    }
    model.replay(vec![
        Call::write(
            ".git/personal/settings.json",
            r#"{"approval":{"express":true}}"#,
        ),
        Call::write(
            ".adlc/config.json",
            r#"{"signing":{"mode":"git","emailDomain":"example.org"},"test":{"command":"git status --short"}}"#,
        ),
    ]);
    let packet = approval_packet(&mut model);
    assert_eq!(packet["step"], "test-first", "{packet}");
    let run = packet["run"].as_str().unwrap();
    let chain = adlc_evidence::read_chain(&model.repo, run).unwrap();
    let [(commit, _)] = chain.as_slice() else {
        panic!("expected one approval: {chain:?}");
    };
    assert!(adlc_evidence::signature_shaped(&model.repo, commit).unwrap());
    let verify =
        adlc_evidence::Verify::AllowedSigners(model.repo.join(".git/synthetic-allowed-signers"));
    adlc_evidence::check_chain(&model.repo, run, &verify).unwrap();
}

#[test]
fn test_command_trust_root_falls_back_to_normal_approval_with_express_on() {
    let mut model = Model::builtin("test-command-express")
        .with_personal_settings()
        .with_env(vec![("ADLC_NEXT_STEP_TABLE", "builtin".into())]);
    model.replay(vec![
        Call::write(
            ".git/personal/settings.json",
            r#"{"approval":{"express":true}}"#,
        ),
        Call::write(".adlc/config.json", r#"{"signing":{"mode":"unsigned"}}"#),
    ]);
    support::planning::commit(&model.repo, ".adlc/config.json");
    let start = model.one(Call::send_with(
        "start",
        json!({"request":"Export rows","capabilities":{"approvalPrompt":true}}),
    ));
    let run = start["run"].as_str().unwrap();
    support::planning::write_plan(&model.repo, run);
    support::planning::commit(&model.repo, &format!(".adlc/changes/{run}"));
    let question = model.one(Call::send("done"));
    assert_eq!(question["questions"][0]["id"], "test-command", "{question}");
    let answer = model.one(Call::send_with(
        "answer",
        json!({"question":"test-command","text":"git status --short"}),
    ));
    assert_eq!(answer["ok"], true, "{answer}");
    let mut approval = model.one(Call::send("done"));
    if approval["step"] == "questions" {
        approval = model.one(Call::send("done"));
    }
    assert_eq!(approval["step"], "plan-approval", "{approval}");
    assert_eq!(approval["waitingFor"], "owner", "{approval}");
    assert_eq!(approval["approvalPrompt"]["tool"], "question");
    let signal = model.one(Call::send_with("why", json!({"step":"trust-root-change"})));
    assert_eq!(signal["present"], true, "{signal}");
}

#[test]
fn a_real_run_with_unclear_request_still_asks_a_person() {
    use std::path::Path;
    use std::time::Duration;
    let repo = support::scratch_repo("express-blocked");
    std::fs::create_dir(repo.join(".adlc")).unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    )
    .unwrap();
    support::planning::commit(&repo, ".adlc/config.json");
    let settings = repo.join(".git/settings.json");
    std::fs::write(&settings, r#"{"approval":{"express":true}}"#).unwrap();
    let mut serve = adlc_conformance::core::Serve::start_with_env(
        Path::new(support::BIN),
        &repo,
        &[("ADLC_NEXT_SETTINGS", settings.to_str().unwrap())],
    )
    .unwrap();
    let mut ask = |request: Value| {
        serve
            .ask(&request.to_string(), Duration::from_secs(30))
            .unwrap()
    };
    let packet = ask(
        json!({"id":"start","session":"owner","op":"start","request":"Export rows","capabilities":{"approvalPrompt":true}}),
    );
    assert_eq!(packet["step"], "plan", "{packet}");
    let run = packet["run"].as_str().unwrap();
    support::planning::write_plan(&repo, run);
    support::planning::commit(&repo, &format!(".adlc/changes/{run}"));
    let mut done = |id| ask(json!({"id":id,"session":"owner","op":"done"}));
    let mut reply = done("plan");
    if support::planning::commit_after_refusal(&repo, &reply) {
        reply = done("plan-retry");
    }
    assert_eq!(reply["step"], "questions", "{reply}");
    let mut reply = done("questions");
    if support::planning::commit_after_refusal(&repo, &reply) {
        reply = done("questions-retry");
    }
    assert_eq!(reply["step"], "plan-approval", "{reply}");
    assert_eq!(reply["waitingFor"], "owner");
    assert_eq!(reply["approvalPrompt"]["tool"], "question");
    let ticket: Value = serde_json::from_slice(
        &std::fs::read(repo.join(format!(".adlc/changes/{run}/ticket.json"))).unwrap(),
    )
    .unwrap();
    assert!(
        ticket["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "unclear-request")
    );
    assert!(
        adlc_evidence::read_chain(&repo, run)
            .unwrap()
            .iter()
            .all(
                |(_, bytes)| serde_json::from_slice::<Value>(bytes).unwrap()["predicate"]["step"]
                    != "plan-approval"
            )
    );
    assert!(
        ask(json!({"id":"status","session":"owner","op":"status"}))
            .get("planApproval")
            .is_none()
    );
}

#[test]
fn eval_keeps_its_own_approval_policy_with_express_on() {
    use std::path::Path;
    use std::time::Duration;
    let repo = support::scratch_repo("express-eval");
    std::fs::create_dir(repo.join(".adlc")).unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    )
    .unwrap();
    support::planning::commit(&repo, ".adlc/config.json");
    let settings = repo.join(".git/settings.json");
    std::fs::write(
        &settings,
        r#"{"approval":{"express":true},"planReview":{"team":true}}"#,
    )
    .unwrap();
    let outer = adlc_conformance::target_scratch!("express-eval-config");
    let eval_dir = outer.join("eval");
    std::fs::create_dir(&eval_dir).unwrap();
    let eval = eval_dir.canonicalize().unwrap().join("config.json");
    std::fs::write(
        &eval,
        r#"{"schema":"adlc.eval/1","planApproval":{"policy":"approve"}}"#,
    )
    .unwrap();
    let mut serve = adlc_conformance::core::Serve::start_with_env(
        Path::new(support::BIN),
        &repo,
        &[
            ("ADLC_NEXT_STEP_TABLE", "planning"),
            ("ADLC_NEXT_EVAL", eval.to_str().unwrap()),
            ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
        ],
    )
    .unwrap();
    let mut ask = |request: Value| {
        serve
            .ask(&request.to_string(), Duration::from_secs(30))
            .unwrap()
    };
    let packet = ask(json!({"id":"start","session":"owner","op":"start","request":"Export rows"}));
    assert_eq!(packet["step"], "plan", "{packet}");
    let run = packet["run"].as_str().unwrap();
    support::planning::write_plan(&repo, run);
    support::planning::commit(&repo, &format!(".adlc/changes/{run}"));
    let mut done = |id| ask(json!({"id":id,"session":"owner","op":"done"}));
    assert_eq!(done("plan")["step"], "questions");
    let reply = done("questions");
    assert_eq!(reply["step"], "plan-approval", "{reply}");
    assert_eq!(reply["waitingFor"], "agent");
    let chain = adlc_evidence::read_chain(&repo, run).unwrap();
    let [(commit, _)] = chain.as_slice() else {
        panic!("expected one eval approval: {chain:?}");
    };
    assert_eq!(adlc_evidence::actor(&repo, commit).unwrap(), "eval");
    assert!(
        ask(json!({"id":"status","session":"owner","op":"status"}))
            .get("planApproval")
            .is_none()
    );
}
