#[path = "support/planning_hygiene_vectors.rs"]
mod planning_hygiene_vectors;
#[path = "support/pull_server.rs"]
mod pull_server;
mod support;

use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};
use support::model::{Call, Model};

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn pull() -> Value {
    json!({"number":7,"html_url":"https://github.com/example/project/pull/7","user":{"login":"author"},"state":"open","draft":true,"head":{"ref":"change","repo":{"full_name":"example/project"}}})
}

#[test]
fn revised_team_review_waits_for_a_clean_committed_plan_after_hygiene_refusal() {
    let case = planning_hygiene_vectors::case("planning/stage-hygiene.jsonl", "approval-next-team");
    let frozen = planning_hygiene_vectors::case("planning/frozen-approval.jsonl", "team-dirty");
    assert_eq!(case.str("source"), "committed");
    let host = pull_server::Server::new();
    let mut model = Model::builtin("plan-hygiene-team").with_env(vec![
        ("GH_TOKEN", ["synthetic", "write"].join("-")),
        ("GITHUB_API_URL", host.url.clone()),
        ("GITHUB_REPOSITORY", "example/project".into()),
    ]);
    fs::write(model.repo.join(".adlc/config.json"), json!({"signing":{"mode":"unsigned"},"test":{"command":"git status --short"},"planReview":{"team":true,"reviewers":["reader"]}}).to_string()).unwrap();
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
    host.respond_path("POST /repos/example/project/pulls", 201, pull());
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
    let reviews = "/repos/example/project/pulls/7/reviews?per_page=100&page=1";
    host.respond_path(reviews, 200, json!([]));
    host.respond_path("/user", 200, json!({"login":"owner"}));
    let started = model.one(Call::send_with(
        "start",
        json!({"request":"Export rows", "capabilities":{"approvalPrompt":true}}),
    ));
    let run = started["run"].as_str().unwrap().to_owned();
    let folder = format!(".adlc/changes/{run}");
    support::planning::write_plan(&model.repo, &run);
    support::planning::commit(&model.repo, &folder);
    assert_eq!(model.one(Call::send("done"))["step"], "questions");
    let first = model.one(Call::send("done"));
    assert_eq!(first["planReview"]["state"], "waiting", "{first}");
    let old = first["planReview"]["commit"].as_str().unwrap().to_owned();
    host.respond(json!([pull()]));
    host.respond_path(reviews, 200, json!([{"id":1,"user":{"login":"reader","type":"User"},"state":"APPROVED","commit_id":old,"submitted_at":"2026-01-01T00:00:01Z"}]));
    let approved = model.one(Call::send("next"));
    assert_eq!(approved["planReview"]["state"], "approved", "{approved}");
    let state_dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    adlc_packs::freeze::freeze(&model.repo, &[format!("{folder}/ticket.json")])
        .unwrap()
        .save(&model.repo, &state_dir)
        .unwrap();
    let followup = model.one(Call::send_with(
        "answer",
        json!({"question":approved["questions"][0]["id"],"text":"change"}),
    ));
    let asked = model.one(Call::send_with("answer", json!({"question":followup["questions"][0]["id"],"text":"Leave local caching out of scope."})));
    assert_eq!(asked["dispatch"]["role"], "planner", "{asked}");
    let dir = model.repo.join(&folder);
    fs::write(
        dir.join("spec.md"),
        support::planning::SPEC.replace("Remote storage.", "Local caching."),
    )
    .unwrap();
    let calls = host.requests.lock().unwrap().len();
    let uncommitted = model.one(Call::send("next"));
    assert_eq!(
        uncommitted["planReview"]["state"], "waiting",
        "{uncommitted}"
    );
    let guidance = uncommitted["planReview"]["error"].as_str().unwrap();
    let spec = format!("{folder}/spec.md");
    assert_eq!(frozen.get("expect")["recovery"], "owner-terminal");
    assert!(
        guidance.contains("owner") && guidance.contains("terminal"),
        "{guidance}"
    );
    assert!(
        guidance.contains(&format!("git add -- {spec}")),
        "{guidance}"
    );
    assert!(
        guidance.contains(&format!(
            "git commit -m \"chore(plan): update plan files\" -- {spec}"
        )),
        "{guidance}"
    );
    assert!(
        !guidance.contains(&format!("git add -- {folder}`")),
        "{guidance}"
    );
    for command in [
        format!("git add -- {folder}"),
        format!("git commit -m \"chore(plan): update plan files\" -- {folder}"),
    ] {
        let guard = model.one(Call::send_with(
            "tool-before",
            json!({"tool":"bash","args":{"command":command,"workdir":model.repo}}),
        ));
        assert_eq!(guard["decision"], "deny", "{command}: {guard}");
        assert_eq!(
            guard["decision"],
            frozen.get("expect")["folder"],
            "{command}: {guard}"
        );
    }
    assert_eq!(host.requests.lock().unwrap().len(), calls);
    assert_eq!(git(&origin, &["rev-parse", "refs/heads/change"]), old);
    planning_hygiene_vectors::write_allowed(&case, &dir);
    let extra = dir.join(case.str("path"));
    fs::create_dir_all(extra.parent().unwrap()).unwrap();
    fs::write(&extra, "scratch").unwrap();
    support::planning::commit(&model.repo, &folder);
    let calls = host.requests.lock().unwrap().len();
    let state_path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    let before: Value = serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
    for _ in 0..4 {
        let next = model.one(Call::send("next"));
        assert_eq!(next["refusal"]["code"], "plan-extra-files", "{next}");
        assert_eq!(
            next["refusal"]["code"],
            case.get("expect")["code"],
            "{next}"
        );
        assert!(
            next["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains(&format!("{folder}/{}", case.str("path")))
        );
    }
    assert_eq!(case.get("expect")["noFlail"], true);
    assert_eq!(case.get("expect")["noPublication"], true);
    let after: Value = serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
    assert_eq!(after["flail"], before["flail"]);
    assert_eq!(after["waitingFor"], before["waitingFor"]);
    assert_eq!(after["questions"], before["questions"]);
    assert_eq!(host.requests.lock().unwrap().len(), calls);
    assert_eq!(git(&origin, &["rev-parse", "refs/heads/change"]), old);
    let reply = model.one(Call::send("done"));
    assert_eq!(reply["refusal"]["code"], "plan-extra-files", "{reply}");
    assert_eq!(host.requests.lock().unwrap().len(), calls);
    assert_eq!(git(&origin, &["rev-parse", "refs/heads/change"]), old);
    assert_eq!(fs::read_to_string(&extra).unwrap(), "scratch");
    planning_hygiene_vectors::assert_allowed(&case, &dir);
    fs::remove_file(&extra).unwrap();
    support::planning::commit(&model.repo, &folder);
    let revised = model.one(Call::send("next"));
    assert_eq!(
        revised["step"],
        case.get("expect")["retryStep"],
        "{revised}"
    );
    assert_eq!(revised["planReview"]["state"], "waiting", "{revised}");
    let commit = revised["planReview"]["commit"].as_str().unwrap();
    assert_ne!(commit, old);
    assert_eq!(git(&model.repo, &["rev-parse", "HEAD"]), commit);
    assert_eq!(git(&origin, &["rev-parse", "refs/heads/change"]), commit);
    planning_hygiene_vectors::assert_allowed(&case, &dir);
}
