//! Contract 7.2: current owner confirmations act once by page or agent relay.
use crate::fixture;
use adlc_conformance::core::{self, Serve};
use serde_json::{Value, json};
use std::{io::Write, path::Path, process::Stdio, time::Duration};

fn chat(bin: &Path, repo: &Path, settings: &Path, request: Value) -> Value {
    let mut child = core::isolated_command(bin)
        .current_dir(repo)
        .env("ADLC_NEXT_SETTINGS", settings)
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
    serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap()
}

#[test]
fn confirmation_requires_the_exact_page_button_once() {
    let Some(bin) = core::bin_or_skip("confirmation_requires_the_exact_page_button_once") else {
        return;
    };
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(".adlc/config.json", r#"{"signing":{"mode":"unsigned"}}"#);
    let settings = repo.0.join(".git/personal/settings.json");
    let mut serve = Serve::start_with_env(
        &bin,
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
        ],
    )
    .unwrap();
    let ask = |serve: &mut Serve, request: Value| {
        serve
            .ask(&request.to_string(), Duration::from_secs(30))
            .unwrap()
    };
    let start = ask(
        &mut serve,
        json!({"id":"start","session":"owner","op":"start","request":"Add a note"}),
    );
    let run = start["run"].as_str().unwrap();
    let prompt = ask(
        &mut serve,
        json!({"id":"confirm","session":"owner","op":"confirm","kind":"stop","params":{"run":run},"reason":"Restart"}),
    );
    assert_eq!(prompt["ok"], true, "{prompt}");
    // A form answer without the forwarded nonce confirms nothing.
    let form = json!({"session":"owner","tool":"question","input":prompt["confirmPrompt"]["args"],"answers":[["Yes, stop this run"]]});
    let reply = chat(&bin, &repo.0, &settings, form);
    assert!(
        reply["text"]
            .as_str()
            .is_some_and(|text| text.contains("Nothing was signed or confirmed")),
        "{reply}"
    );
    let input = &prompt["confirmPage"];
    assert!(prompt["forward"].is_string(), "{prompt}");
    for nonces in [json!([]), json!([format!("wrong-{run}")])] {
        let request = json!({"session":"owner","tool":"openchamber_render","input":input,"data":{"button":"Yes, stop this run"},"nonces":nonces});
        let reply = chat(&bin, &repo.0, &settings, request);
        assert_eq!(
            reply["text"],
            "Nothing was signed or confirmed. Call adlc_next with action next for the current request, or request a new confirmation with the appropriate `confirm` kind: `stop`, `setting`, `archive`, `skip-team-review`, or `resume-run`."
        );
        let state = ask(
            &mut serve,
            json!({"id":"status","session":"owner","op":"status","run":run}),
        );
        assert_eq!(state["status"], "open", "{state}");
    }
    for answer in ["stop the run", "Yes, stop this run.", " Yes, stop this run"] {
        let request = json!({"session":"owner","tool":"openchamber_render","input":input,"data":{"button":answer},"nonces":[prompt["forward"]]});
        let reply = chat(&bin, &repo.0, &settings, request);
        assert_eq!(reply["ok"], false, "{answer}: {reply}");
    }
    let request = json!({"session":"owner","tool":"openchamber_render","input":input,"data":{"button":"Yes, stop this run"},"nonces":[prompt["forward"]]});
    let reply = chat(&bin, &repo.0, &settings, request.clone());
    assert_eq!(reply["status"], "stopped", "{reply}");
    let replay = chat(&bin, &repo.0, &settings, request);
    assert_eq!(replay["ok"], false, "{replay}");
    assert_eq!(
        replay["text"],
        "Nothing was signed or confirmed. Call adlc_next with action next for the current request, or request a new confirmation with the appropriate `confirm` kind: `stop`, `setting`, `archive`, `skip-team-review`, or `resume-run`."
    );
}

fn ask(serve: &mut Serve, session: &str, op: &str, mut request: Value) -> Value {
    request["id"] = json!(op);
    request["session"] = json!(session);
    request["op"] = json!(op);
    serve
        .ask(&request.to_string(), Duration::from_secs(30))
        .unwrap()
}

fn setup(bin: &Path, config: &str) -> (fixture::Repo, Serve) {
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(".adlc/config.json", config);
    let settings = repo.0.join(".git/personal/settings.json");
    let serve = Serve::start_with_env(
        bin,
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
            ("GH_TOKEN", ""),
            ("GITHUB_TOKEN", ""),
        ],
    )
    .unwrap();
    (repo, serve)
}

fn run_state(repo: &fixture::Repo, run: &str) -> Value {
    serde_json::from_slice(
        &std::fs::read(repo.0.join(format!(".git/adlc-next/runs/{run}/state.json"))).unwrap(),
    )
    .unwrap()
}

fn events(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("log.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn relay_stop_requires_a_matching_pending_request_and_records_scrubbed_words_once() {
    let Some(bin) = core::bin_or_skip(
        "relay_stop_requires_a_matching_pending_request_and_records_scrubbed_words_once",
    ) else {
        return;
    };
    let (repo, mut serve) = setup(&bin, r#"{"signing":{"mode":"unsigned"}}"#);
    let started = ask(
        &mut serve,
        "owner",
        "start",
        json!({"request":"Add a note"}),
    );
    let run = started["run"].as_str().unwrap();
    let absent = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","reply":"Go ahead"}),
    );
    assert_eq!(absent["ok"], false, "{absent}");
    let conflicting = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","run":format!("T-{}", "0".repeat(26)),"params":{"run":run},"reason":"Restart"}),
    );
    assert_eq!(conflicting["ok"], false, "{conflicting}");
    let prompt = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    );
    assert_eq!(prompt["ok"], true, "{prompt}");
    assert_eq!(run_state(&repo, run)["status"], "open");
    for input in [
        json!({"kind":"archive","reply":"Go ahead"}),
        json!({"kind":"setting","reply":"Go ahead"}),
        json!({"kind":"stop","params":{"run":format!("T-{}", "0".repeat(26))},"reply":"Go ahead"}),
        json!({"kind":"stop","run":format!("T-{}", "0".repeat(26)),"params":{"run":run},"reply":"Go ahead"}),
        json!({"kind":"stop","reply":" \n "}),
    ] {
        let refused = ask(&mut serve, "owner", "confirm", input);
        assert_eq!(refused["ok"], false, "{refused}");
        assert_eq!(run_state(&repo, run)["status"], "open");
    }
    let outsider = ask(
        &mut serve,
        "outsider",
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reply":"Go ahead"}),
    );
    assert_eq!(outsider["ok"], false, "{outsider}");
    assert_eq!(run_state(&repo, run)["status"], "open");

    let secret = ["gh", "p", "_", &"x".repeat(36)].concat();
    let words = format!("Go ahead {secret} {}", "é".repeat(350));
    let stopped = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","reply":words}),
    );
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    assert_eq!(run_state(&repo, run)["status"], "stopped");
    let dir = repo.0.join(format!(".git/adlc-next/runs/{run}"));
    let entries = events(&dir);
    let stops: Vec<_> = entries
        .iter()
        .filter(|entry| entry["request"]["op"] == "stop")
        .collect();
    assert_eq!(stops.len(), 1, "{entries:?}");
    let request = &stops[0]["request"];
    assert_eq!(request["source"], "agent-relayed");
    let logged = request["words"].as_str().unwrap();
    assert!(logged.contains("[redacted]"), "{request}");
    assert!(!logged.contains(&secret), "{request}");
    assert!(
        logged.chars().count() <= 300 && logged.ends_with('…'),
        "{request}"
    );
    assert!(request.get("judge").is_none(), "{request}");

    let replay = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","reply":"Go ahead"}),
    );
    assert_eq!(replay["ok"], false, "{replay}");
    let page = chat(
        &bin,
        &repo.0,
        &repo.0.join(".git/personal/settings.json"),
        json!({"session":"owner","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":"Yes, stop this run"},"nonces":[prompt["forward"]]}),
    );
    assert_eq!(page["ok"], false, "{page}");
    assert_eq!(
        events(&dir)
            .iter()
            .filter(|entry| entry["request"]["op"] == "stop")
            .count(),
        1
    );
}

#[test]
fn relay_archive_moves_the_stopped_run_and_logs_in_the_archive() {
    let Some(bin) =
        core::bin_or_skip("relay_archive_moves_the_stopped_run_and_logs_in_the_archive")
    else {
        return;
    };
    let (repo, mut serve) = setup(&bin, r#"{"signing":{"mode":"unsigned"}}"#);
    let started = ask(
        &mut serve,
        "owner",
        "start",
        json!({"request":"Add a note"}),
    );
    let run = started["run"].as_str().unwrap();
    let stop = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Done"}),
    );
    assert_eq!(stop["ok"], true, "{stop}");
    let stopped = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reply":"Stop this one"}),
    );
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    let prompt = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"archive","params":{"run":run},"reason":"Keep the run aside"}),
    );
    assert_eq!(prompt["ok"], true, "{prompt}");
    let source = repo.0.join(format!(".git/adlc-next/runs/{run}"));
    let dest = repo.0.join(format!(".git/adlc-next/archive/{run}/state"));
    assert!(source.exists() && !dest.exists());
    let archived = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"archive","params":{"run":run},"reply":"Yes, put it aside"}),
    );
    assert_eq!(archived["ok"], true, "{archived}");
    assert!(!source.exists() && dest.join("state.json").exists());
    let entries = events(&dest);
    let records: Vec<_> = entries
        .iter()
        .filter(|entry| {
            entry["request"]["op"] == "confirm" && entry["request"]["kind"] == "archive"
        })
        .collect();
    assert_eq!(records.len(), 1, "{entries:?}");
    assert_eq!(records[0]["request"]["source"], "agent-relayed");
    assert_eq!(records[0]["request"]["words"], "Yes, put it aside");
    assert!(records[0]["request"].get("judge").is_none());
    let replay = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"archive","params":{"run":run},"reply":"Yes, put it aside"}),
    );
    assert_eq!(replay["ok"], false, "{replay}");
    assert_eq!(
        events(&dest)
            .iter()
            .filter(|entry| entry["request"]["op"] == "confirm"
                && entry["request"]["kind"] == "archive")
            .count(),
        1
    );
}

#[test]
fn failed_archive_move_does_not_log_an_archive_confirmation() {
    let Some(bin) = core::bin_or_skip("failed_archive_move_does_not_log_an_archive_confirmation")
    else {
        return;
    };
    let (repo, mut serve) = setup(&bin, r#"{"signing":{"mode":"unsigned"}}"#);
    let started = ask(
        &mut serve,
        "owner",
        "start",
        json!({"request":"Add a note"}),
    );
    let run = started["run"].as_str().unwrap();
    let stop = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Done"}),
    );
    assert_eq!(stop["ok"], true, "{stop}");
    let stopped = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","reply":"Stop this one"}),
    );
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    let prompt = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"archive","params":{"run":run},"reason":"Keep the run aside"}),
    );
    assert_eq!(prompt["ok"], true, "{prompt}");
    let target = repo.0.join(format!(".git/adlc-next/archive/{run}"));
    std::fs::create_dir_all(&target).unwrap();
    let refused = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"archive","reply":"Go ahead"}),
    );
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(run_state(&repo, run)["status"], "stopped");
    let entries = events(&repo.0.join(format!(".git/adlc-next/runs/{run}")));
    assert!(
        !entries
            .iter()
            .any(|entry| entry["request"]["op"] == "confirm"
                && entry["request"]["kind"] == "archive"),
        "{entries:?}"
    );
    assert!(!target.join("state").exists());
}

#[test]
fn an_ancestor_can_relay_a_childs_pending_confirmation() {
    let Some(bin) = core::bin_or_skip("an_ancestor_can_relay_a_childs_pending_confirmation") else {
        return;
    };
    let (repo, mut serve) = setup(&bin, r#"{"signing":{"mode":"unsigned"}}"#);
    let started = ask(
        &mut serve,
        "child",
        "start",
        json!({"request":"Add a note"}),
    );
    let run = started["run"].as_str().unwrap();
    let linked = ask(
        &mut serve,
        "child",
        "tool-before",
        json!({"parentSession":"owner","tool":"read","args":{"filePath":"base.txt"}}),
    );
    assert_eq!(linked["decision"], "allow", "{linked}");
    let prompt = ask(
        &mut serve,
        "child",
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    );
    assert_eq!(prompt["ok"], true, "{prompt}");
    let stopped = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reply":"Go ahead"}),
    );
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    assert_eq!(run_state(&repo, run)["status"], "stopped");
}

#[test]
fn relay_accepts_the_eligible_run_holder_of_a_parent_request() {
    let Some(bin) = core::bin_or_skip("relay_accepts_the_eligible_run_holder_of_a_parent_request")
    else {
        return;
    };
    let (repo, mut serve) = setup(&bin, r#"{"signing":{"mode":"unsigned"}}"#);
    let linked = ask(
        &mut serve,
        "child",
        "tool-before",
        json!({"parentSession":"owner","tool":"read","args":{"filePath":"base.txt"}}),
    );
    assert_eq!(linked["decision"], "allow", "{linked}");
    let started = ask(
        &mut serve,
        "child",
        "start",
        json!({"request":"Add a note"}),
    );
    let run = started["run"].as_str().unwrap();
    let prompt = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    );
    assert_eq!(prompt["ok"], true, "{prompt}");
    let stopped = ask(
        &mut serve,
        "child",
        "confirm",
        json!({"kind":"stop","reply":"Go ahead"}),
    );
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    assert_eq!(run_state(&repo, run)["status"], "stopped");
}

#[test]
fn relay_refuses_a_changed_run_or_expired_confirmation() {
    let Some(bin) = core::bin_or_skip("relay_refuses_a_changed_run_or_expired_confirmation") else {
        return;
    };
    let (repo, mut serve) = setup(&bin, r#"{"signing":{"mode":"unsigned"}}"#);
    let started = ask(
        &mut serve,
        "owner",
        "start",
        json!({"request":"Add a note"}),
    );
    let run = started["run"].as_str().unwrap();
    let prompt = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    );
    assert_eq!(prompt["ok"], true, "{prompt}");
    let path = repo.0.join(format!(".git/adlc-next/runs/{run}/state.json"));
    let mut state = run_state(&repo, run);
    state["request"] = json!("Add a different note");
    std::fs::write(&path, state.to_string()).unwrap();
    let stale = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","reply":"Go ahead"}),
    );
    assert_eq!(stale["ok"], false, "{stale}");
    assert_eq!(run_state(&repo, run)["status"], "open");
    let fresh = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    );
    assert_eq!(fresh["ok"], true, "{fresh}");
    let folder = repo.0.join(".git/adlc-next/confirmations");
    let pending = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "json"))
        .unwrap();
    let mut record: Value = serde_json::from_slice(&std::fs::read(&pending).unwrap()).unwrap();
    record["time"] = json!(0);
    std::fs::write(pending, record.to_string()).unwrap();
    let expired = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","reply":"Go ahead"}),
    );
    assert_eq!(expired["ok"], false, "{expired}");
    assert_eq!(run_state(&repo, run)["status"], "open");
}

#[test]
fn relay_skip_team_review_keeps_plan_approval_open() {
    let Some(bin) = core::bin_or_skip("relay_skip_team_review_keeps_plan_approval_open") else {
        return;
    };
    let (repo, mut serve) = setup(
        &bin,
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"},"planReview":{"team":true,"reviewers":["reader"]}}"#,
    );
    let started = ask(
        &mut serve,
        "owner",
        "start",
        json!({"request":"Export synthetic rows"}),
    );
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    let change = repo.0.join(&folder);
    std::fs::create_dir_all(&change).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(
        change.join("spec.md"),
        include_str!("../../../adlc-ticket/tests/fixtures/specs/listed.md"),
    )
    .unwrap();
    fixture::git(&repo.0, &["add", "--", &folder]);
    fixture::git(
        &repo.0,
        &[
            "commit",
            "-qm",
            "chore(plan): synthetic plan",
            "--",
            &folder,
        ],
    );
    let mut reply = ask(&mut serve, "owner", "done", json!({}));
    if reply["refusal"]["code"] == "uncommitted-changes" {
        fixture::git(&repo.0, &["add", "--", &folder]);
        fixture::git(
            &repo.0,
            &[
                "commit",
                "-qm",
                "chore(plan): synthetic run fields",
                "--",
                &folder,
            ],
        );
        reply = ask(&mut serve, "owner", "done", json!({}));
    }
    assert_eq!(reply["step"], "questions", "{reply}");
    let packet = ask(&mut serve, "owner", "done", json!({}));
    assert_eq!(packet["step"], "plan-approval", "{packet}");
    assert_eq!(packet["planReview"]["state"], "failed", "{packet}");
    let prompt = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"skip-team-review","params":{"run":run},"reason":"Proceed without waiting"}),
    );
    assert_eq!(prompt["ok"], true, "{prompt}");
    assert!(run_state(&repo, run).get("team_review_skip").is_none());
    let skipped = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"skip-team-review","reply":"Proceed without the review"}),
    );
    assert_eq!(skipped["ok"], true, "{skipped}");
    assert!(run_state(&repo, run)["team_review_skip"].is_string());
    let dir = repo.0.join(format!(".git/adlc-next/runs/{run}"));
    let entries = events(&dir);
    let event = entries
        .iter()
        .find(|entry| entry["request"]["kind"] == "skip-team-review")
        .unwrap();
    assert_eq!(event["request"]["source"], "agent-relayed");
    assert_eq!(event["request"]["words"], "Proceed without the review");
    let next = ask(&mut serve, "owner", "next", json!({}));
    assert_eq!(next["step"], "plan-approval", "{next}");
    assert_eq!(next["planReview"]["state"], "skipped", "{next}");
    let replay = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"skip-team-review","reply":"Proceed without the review"}),
    );
    assert_eq!(replay["ok"], false, "{replay}");
}

#[test]
fn relay_refuses_away_and_eval_without_consuming_the_pending_request() {
    let Some(bin) =
        core::bin_or_skip("relay_refuses_away_and_eval_without_consuming_the_pending_request")
    else {
        return;
    };
    let (repo, mut serve) = setup(&bin, r#"{"signing":{"mode":"unsigned"}}"#);
    let started = ask(
        &mut serve,
        "owner",
        "start",
        json!({"request":"Add a note"}),
    );
    let run = started["run"].as_str().unwrap();
    let prompt = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    );
    assert_eq!(prompt["ok"], true, "{prompt}");
    let settings = repo.0.join(".git/personal/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(&settings, r#"{"owner":{"away":"5m"}}"#).unwrap();
    let away = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","reply":"Go ahead"}),
    );
    assert_eq!(away["refusal"]["code"], "confirmation-away", "{away}");
    assert_eq!(run_state(&repo, run)["status"], "open");
    std::fs::write(&settings, r#"{"owner":{"away":"off"}}"#).unwrap();
    drop(serve);
    let eval_folder = repo.0.with_extension("eval");
    std::fs::create_dir_all(&eval_folder).unwrap();
    let eval_folder = eval_folder.canonicalize().unwrap();
    let eval_config = eval_folder.join("config.json");
    std::fs::write(
        &eval_config,
        r#"{"schema":"adlc.eval/1","planApproval":{"policy":"stop"}}"#,
    )
    .unwrap();
    let mut eval = Serve::start_with_env(
        &bin,
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
            ("ADLC_NEXT_EVAL", eval_config.to_str().unwrap()),
        ],
    )
    .unwrap();
    let refused = ask(
        &mut eval,
        "owner",
        "confirm",
        json!({"kind":"stop","reply":"Go ahead"}),
    );
    assert_eq!(refused["refusal"]["code"], "eval-confirm", "{refused}");
    assert_eq!(run_state(&repo, run)["status"], "open");
    drop(eval);
    std::fs::remove_dir_all(eval_folder).unwrap();
    let mut serve = Serve::start_with_env(
        &bin,
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
        ],
    )
    .unwrap();
    let stopped = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","reply":"Go ahead"}),
    );
    assert_eq!(stopped["status"], "stopped", "{stopped}");
}

#[test]
fn relay_refuses_ambiguous_pending_confirmations() {
    let Some(bin) = core::bin_or_skip("relay_refuses_ambiguous_pending_confirmations") else {
        return;
    };
    let (repo, mut serve) = setup(&bin, r#"{"signing":{"mode":"unsigned"}}"#);
    let started = ask(
        &mut serve,
        "owner",
        "start",
        json!({"request":"Add a note"}),
    );
    let run = started["run"].as_str().unwrap();
    let linked = ask(
        &mut serve,
        "child",
        "tool-before",
        json!({"parentSession":"owner","tool":"read","args":{"filePath":"base.txt"}}),
    );
    assert_eq!(linked["decision"], "allow", "{linked}");
    for session in ["owner", "child"] {
        let prompt = ask(
            &mut serve,
            session,
            "confirm",
            json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
        );
        assert_eq!(prompt["ok"], true, "{prompt}");
    }
    let refused = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reply":"Go ahead"}),
    );
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(run_state(&repo, run)["status"], "open");
}

#[test]
fn a_runless_confirmation_needs_reported_ancestry() {
    let Some(bin) = core::bin_or_skip("a_runless_confirmation_needs_reported_ancestry") else {
        return;
    };
    let (repo, mut serve) = setup(&bin, r#"{"signing":{"mode":"unsigned"}}"#);
    let settings = repo.0.join(".git/personal/settings.json");
    let request = json!({"kind":"setting","params":{"key":"approval.express","value":true},"reason":"Use express"});
    let click = |prompt: &Value| json!({"session":"owner","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":"Yes, change this setting"},"nonces":[prompt["forward"]]});
    let unknown = ask(&mut serve, "owner", "confirm", request.clone());
    assert_eq!(unknown["ok"], true, "{unknown}");
    let refused = chat(&bin, &repo.0, &settings, click(&unknown));
    assert_ne!(refused["ok"], true, "{refused}");
    assert!(!settings.exists());
    let root = ask(
        &mut serve,
        "owner",
        "tool-before",
        json!({"parentSession":null,"tool":"read","args":{"filePath":"base.txt"}}),
    );
    assert_eq!(root["decision"], "allow", "{root}");
    let prompt = ask(&mut serve, "owner", "confirm", request);
    assert_eq!(prompt["ok"], true, "{prompt}");
    let changed = chat(&bin, &repo.0, &settings, click(&prompt));
    assert_eq!(changed["ok"], true, "{changed}");
    assert!(settings.exists());
}

#[test]
fn only_the_owner_page_accepts_or_restarts_a_review_wait() {
    let Some(bin) = core::bin_or_skip("only_the_owner_page_accepts_or_restarts_a_review_wait")
    else {
        return;
    };
    let (repo, mut serve) = setup(&bin, r#"{"signing":{"mode":"unsigned"}}"#);
    let started = ask(
        &mut serve,
        "owner",
        "start",
        json!({"request":"Add a note"}),
    );
    let run = started["run"].as_str().unwrap();
    for (step, text) in [
        ("review", "accept"),
        ("review", "restart"),
        ("second-opinion", "accept"),
    ] {
        let refused = ask(
            &mut serve,
            "owner",
            "answer",
            json!({"question":format!("handover-{step}"),"text":text}),
        );
        assert_eq!(
            refused["refusal"]["code"], "person-answer-required",
            "{refused}"
        );
        assert!(
            refused["refusal"]["next"]
                .as_str()
                .unwrap()
                .contains("Call confirm with kind `review-handover`"),
            "{refused}"
        );
    }
    let relayed = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"review-handover","params":{"answer":"accept"},"reply":"Go ahead"}),
    );
    assert_eq!(relayed["ok"], false, "{relayed}");
    let not_waiting = ask(
        &mut serve,
        "owner",
        "confirm",
        json!({"kind":"review-handover","params":{"answer":"accept"},"reason":"Accept"}),
    );
    assert_eq!(
        not_waiting["refusal"]["code"], "confirmation-step",
        "{not_waiting}"
    );
    assert_eq!(run_state(&repo, run)["status"], "open");
    assert_eq!(run_state(&repo, run)["answers"], json!([]));
}

#[test]
fn a_remote_run_action_needs_the_requesting_chats_page_click() {
    let Some(bin) = core::bin_or_skip("a_remote_run_action_needs_the_requesting_chats_page_click")
    else {
        return;
    };
    let (repo, mut serve) = setup(&bin, r#"{"signing":{"mode":"unsigned"}}"#);
    let settings = repo.0.join(".git/personal/settings.json");
    let start = ask(
        &mut serve,
        "holder",
        "start",
        json!({"request":"Add a note"}),
    );
    let run = start["run"].as_str().unwrap().to_owned();
    let params = json!({"run":run,"action":"stop"});
    let request = json!({"kind":"remote-run","params":params,"reason":"From the run list"});
    // A session of unknown ancestry cannot request it.
    let unknown = ask(&mut serve, "remote", "confirm", request.clone());
    assert_eq!(
        unknown["refusal"]["code"], "confirmation-session",
        "{unknown}"
    );
    let root = ask(
        &mut serve,
        "remote",
        "tool-before",
        json!({"parentSession":null,"tool":"read","args":{"path":"README.md"}}),
    );
    assert_eq!(root["ok"], true, "{root}");
    let prompt = ask(&mut serve, "remote", "confirm", request);
    assert_eq!(prompt["ok"], true, "{prompt}");
    // Relayed words do not confirm this kind.
    let relay = ask(
        &mut serve,
        "remote",
        "confirm",
        json!({"kind":"remote-run","params":params,"reply":"yes, stop it"}),
    );
    assert_eq!(relay["refusal"]["code"], "confirmation-kind", "{relay}");
    let click = |session: &str| {
        json!({"session":session,"tool":"openchamber_render","input":prompt["confirmPage"],
            "data":{"button":"Yes, stop this run"},"nonces":[prompt["forward"]]})
    };
    // The holder cannot answer another chat's page.
    let holder = chat(&bin, &repo.0, &settings, click("holder"));
    assert_eq!(holder["ok"], false, "{holder}");
    assert_eq!(run_state(&repo, &run)["status"], "open");
    let reply = chat(&bin, &repo.0, &settings, click("remote"));
    assert_eq!(reply["status"], "stopped", "{reply}");
    let saved = run_state(&repo, &run);
    assert_eq!(saved["status"], "stopped");
    assert_eq!(saved["session"], "holder");
    let dir = repo.0.join(format!(".git/adlc-next/runs/{run}"));
    let logged = events(&dir)
        .into_iter()
        .filter(|entry| entry["request"]["source"] == "remote-page")
        .count();
    assert_eq!(logged, 1);
    let replay = chat(&bin, &repo.0, &settings, click("remote"));
    assert_eq!(replay["ok"], false, "{replay}");
}

#[test]
fn a_chat_reopen_needs_a_top_level_chat_a_finished_run_and_the_page() {
    let Some(bin) =
        core::bin_or_skip("a_chat_reopen_needs_a_top_level_chat_a_finished_run_and_the_page")
    else {
        return;
    };
    let (repo, mut serve) = setup(&bin, r#"{"signing":{"mode":"unsigned"}}"#);
    let start = ask(
        &mut serve,
        "holder",
        "start",
        json!({"request":"Add a note"}),
    );
    let run = start["run"].as_str().unwrap().to_owned();
    let params = json!({"run":run,"items":["review-comment-61"]});
    let request = json!({"kind":"reopen","params":params,"reason":"Address the review"});
    // A session of unknown ancestry cannot request it.
    let unknown = ask(&mut serve, "remote", "confirm", request.clone());
    assert_eq!(
        unknown["refusal"]["code"], "confirmation-session",
        "{unknown}"
    );
    let root = ask(
        &mut serve,
        "remote",
        "tool-before",
        json!({"parentSession":null,"tool":"read","args":{"path":"README.md"}}),
    );
    assert_eq!(root["ok"], true, "{root}");
    // The agent cannot supply the values that the page binds.
    let bound = ask(
        &mut serve,
        "remote",
        "confirm",
        json!({"kind":"reopen","params":{"run":run,"items":["review-comment-61"],"commit":"a".repeat(40)},"reason":"Address the review"}),
    );
    assert_eq!(bound["refusal"]["code"], "bad-request", "{bound}");
    // An open run has no round to open, and nothing changes.
    let open = ask(&mut serve, "remote", "confirm", request);
    assert_eq!(open["refusal"]["code"], "run-open", "{open}");
    // Relayed words do not confirm this kind.
    let relay = ask(
        &mut serve,
        "remote",
        "confirm",
        json!({"kind":"reopen","params":params,"reply":"yes, reopen it"}),
    );
    assert_eq!(relay["refusal"]["code"], "confirmation-kind", "{relay}");
    let saved = run_state(&repo, &run);
    assert_eq!(saved["status"], "open");
    assert_eq!(saved["session"], "holder");
}
