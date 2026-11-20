//! A run from `start` to the end, driven by the scripted stand-in model
//! against `adlc-next serve`.

mod support;

use serde_json::{Value, json};
use support::model::{Call, Model, assert_packet, assert_refusal, note_path};

#[path = "support/run_documents.rs"]
mod run_documents_fixture;

#[test]
fn start_refuses_when_run_documents_are_ignored() {
    use run_documents_fixture::{Repo, ask};
    let repo = Repo::new("start-ignored-documents");
    let mut serve = repo.serve("stubs");
    let reply = ask(&mut serve, "start");
    assert_refusal(&reply, "run-documents-ignored");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains(".gitignore:1:.adlc/*")
    );
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("`!/.adlc/changes/`")
    );
    let runs = repo.0.join(".git/adlc-next/runs");
    assert!(!runs.exists() || std::fs::read_dir(&runs).unwrap().next().is_none());
    assert!(!repo.0.join(".adlc/changes").exists());
    repo.init();
    repo.git(&["add", ".gitignore", ".adlc/config.json"]);
    repo.git(&[
        "commit",
        "--no-gpg-sign",
        "-m",
        "Keep run documents committable",
    ]);
    assert_packet(&ask(&mut serve, "start"), "stub-one", [1, 3]);
    drop(serve);
}

#[test]
fn personal_session_title_is_start_only_scrubbed_and_bounded() {
    let settings = ".git/personal/settings.json";
    let mut plain = Model::new("session-title-default").with_personal_settings();
    plain.replay(vec![Call::write(
        settings,
        r#"{"session":{"titleRule":""}}"#,
    )]);
    let packet = plain.one(Call::send_with("start", json!({"request":"Export rows"})));
    assert!(packet.get("sessionTitle").is_none(), "{packet}");

    let mut model = Model::new("session-title-rule").with_personal_settings();
    model.replay(vec![Call::write(
        settings,
        r#"{"session":{"titleRule":"{request} · {run} · {repo}"}}"#,
    )]);
    let secret = ["Bearer", &"a".repeat(32)].join(" ");
    let request = format!("`Export` {secret}\nDo not include this line");
    let packet = model.one(Call::send_with("start", json!({"request":request})));
    let title = packet["sessionTitle"].as_str().unwrap();
    assert!(
        title.starts_with(&format!(
            "Export Bearer [redacted] · {} · session-title-rule-",
            packet["run"].as_str().unwrap()
        )),
        "{title}"
    );
    assert_eq!(title.chars().count(), 80);
    assert!(title.ends_with('…'), "{title}");
    assert!(model.one(Call::send("next")).get("sessionTitle").is_none());
}

#[test]
fn personal_title_rule_reaches_the_builder_dispatch() {
    let mut model = Model::new("builder-title-rule")
        .with_personal_settings()
        .with_env(vec![("ADLC_NEXT_STEP_TABLE", "build-steps".into())]);
    let packet = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    assert_eq!(packet["dispatch"]["role"], "builder", "{packet}");
    let settings = ".git/personal/settings.json";
    let next = |model: &mut Model| model.one(Call::send_with("next", json!({"id":"preferences"})));
    let baseline = next(&mut model);
    model.replay(vec![Call::write(
        settings,
        r#"{"pullRequest":{"titleRule":""}}"#,
    )]);
    assert_eq!(next(&mut model), baseline);
    model.replay(vec![Call::write(
        settings,
        r#"{"pullRequest":{"titleRule":"Start with a verb"}}"#,
    )]);
    let revised = next(&mut model);
    assert_eq!(
        revised["dispatch"]["brief"].as_str().unwrap(),
        format!(
            "{}\nTitle rule: Start with a verb",
            baseline["dispatch"]["brief"].as_str().unwrap()
        )
    );
}

#[test]
fn every_logged_request_has_ms() {
    let mut model = Model::new("timing-every-request");
    let run = start(&mut model);
    model.one(Call::send("next"));
    finish(&mut model, &run, "stub-one");
    model.one(Call::send("status"));
    let entries: Vec<_> = model
        .log(&run)
        .into_iter()
        .filter(|entry| entry.get("request").is_some())
        .collect();
    assert_eq!(entries.len(), 4);
    for entry in entries {
        assert!(entry["ms"].as_u64().is_some(), "{entry}");
    }
}

#[test]
fn done_line_has_phases_and_commands() {
    let mut s =
        support::scenario::Scenario::new("timing-build", false, "Synthetic metadata-only change");
    s.spec(
        &support::file_check("Cargo.toml"),
        &support::file_check("Cargo.lock"),
    );
    assert_eq!(s.done()["step"], "build");
    let reply = s.done();
    assert_eq!(reply["step"], "static-checks", "{reply}");
    let text = std::fs::read_to_string(s.state().join("log.jsonl")).unwrap();
    let entries: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let line = entries
        .iter()
        .rev()
        .find(|line| line["request"]["op"] == "done")
        .unwrap();
    assert!(line["phases"]["lock"].as_u64().is_some(), "{line}");
    assert!(line["phases"]["check"].as_u64().is_some(), "{line}");
    assert!(line["phases"]["packet"].as_u64().is_some(), "{line}");
    assert!(line.get("commandsDropped").is_none(), "{line}");
    let commands = line["commands"].as_array().unwrap();
    assert_eq!(commands.len(), 3);
    for (command, kind, id) in [
        (&commands[0], "test", "test"),
        (&commands[1], "check", "check-1"),
        (&commands[2], "check", "check-2"),
    ] {
        assert_eq!(command["step"], "build");
        assert_eq!(command["kind"], kind);
        assert_eq!(command["id"], id);
        assert_eq!(command["exit"], 0);
        assert!(command["ms"].as_u64().is_some());
        assert_eq!(command.as_object().unwrap().len(), 5);
    }
}

#[test]
fn refusal_cause_is_logged_and_the_reply_is_unchanged() {
    let mut model = Model::new("timing-refusal");
    let run = start(&mut model);
    let reply = model.one(Call::send("done"));
    assert_refusal(&reply, "not-ready");
    let keys: Vec<_> = reply["refusal"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, ["code", "message", "next"]);
    let log = model.log(&run);
    assert_eq!(log.last().unwrap()["cause"], "unclassified");
    let reply = model.one(Call::send_with("done", json!({"step":"stub-three"})));
    assert_refusal(&reply, "wrong-step");
    assert_eq!(model.log(&run).last().unwrap()["cause"], "wrong-step");
}

#[test]
fn status_reports_step_timing_and_old_logs_are_unknown() {
    let mut s =
        support::scenario::Scenario::new("timing-status", false, "Synthetic metadata-only change");
    s.spec(
        &support::file_check("Cargo.toml"),
        &support::file_check("Cargo.lock"),
    );
    assert_eq!(s.done()["step"], "build");
    assert_eq!(s.done()["step"], "static-checks");
    let status = s.ask("status", json!({}));
    let timing = &status["timing"]["build"];
    assert_eq!(timing["done"], 1, "{status}");
    assert_eq!(timing["refused"], 0);
    assert_eq!(timing["causes"], json!({}));
    assert_eq!(timing["commands"], json!({"test":1,"check":2}));
    assert!(timing["coreMs"].as_u64().is_some());
    assert!(timing["wallMs"].as_u64().is_some());
    let path = s.state().join("log.jsonl");
    let old = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|line| {
            let mut entry: Value = serde_json::from_str(line).unwrap();
            if let Some(object) = entry.as_object_mut() {
                for key in [
                    "ms",
                    "phases",
                    "commands",
                    "commandsDropped",
                    "cause",
                    "causes",
                ] {
                    object.remove(key);
                }
            }
            entry.to_string() + "\n"
        })
        .collect::<String>();
    std::fs::write(&path, old).unwrap();
    let status = s.ask("status", json!({}));
    assert_eq!(status["timing"]["build"]["done"], 1);
    assert!(status["timing"]["build"]["coreMs"].is_null(), "{status}");
    assert!(status["timing"]["build"]["commands"].is_null(), "{status}");
    std::fs::remove_file(&path).unwrap();
    assert!(s.ask("status", json!({}))["timing"].is_null());
}

fn start(model: &mut Model) -> String {
    let reply = model.one(Call::send_with(
        "start",
        json!({ "request": "Keep line breaks" }),
    ));
    assert_packet(&reply, "stub-one", [1, 3]);
    reply["run"].as_str().expect("run id").to_string()
}

fn finish(model: &mut Model, run: &str, step: &str) -> Value {
    let mut replies = model.replay(vec![
        Call::write(note_path(run, step), "finished\n"),
        Call::send("done"),
    ]);
    replies.remove(0)
}

#[cfg(unix)]
#[test]
fn notification_finish_is_sent_once_after_state_is_saved() {
    use support::notifier::{Stub, events};
    let mut model = Model::new("notify-finish").with_personal_settings();
    let stub = Stub::new(
        &model.repo,
        true,
        "grep -q '\"status\": \"finished\"' .git/adlc-next/runs/*/state.json",
    );
    model = model.with_env(vec![(stub.env().0, stub.env().1.into())]);
    let run = start(&mut model);
    for step in ["stub-one", "stub-two", "stub-three"] {
        assert_eq!(finish(&mut model, &run, step)["ok"], true);
    }
    model.one(Call::send("status"));
    model.one(Call::send("done"));
    stub.expect(&model.repo, &["Keep line breaks finished"]);
    assert_eq!(events(model.log(&run)), vec![("finished".into(), true)]);
}

#[cfg(unix)]
#[test]
fn notification_handover_is_scrubbed_and_stop_is_silent() {
    use support::notifier::{Stub, events};
    let mut model = Model::new("notify-handover").with_personal_settings();
    let stub = Stub::new(&model.repo, true, "");
    model = model.with_env(vec![(stub.env().0, stub.env().1.into())]);
    let secret = format!("Bearer {}", "a".repeat(32));
    let started = model.one(Call::send_with("start", json!({
        "request": format!("Export\trows {secret} ``private_example()`` src/private.rs\nfn private_example() {{}}")
    })));
    let run = started["run"].as_str().unwrap();
    assert_refusal(&model.one(Call::send("done")), "not-ready");
    model.one(Call::send("turn-ended"));
    let reply = model.one(Call::send("turn-ended"));
    assert!(
        reply["nudge"]
            .as_str()
            .unwrap()
            .contains("handover-stub-one")
    );
    let text = "Export rows Bearer [redacted] waits for a handover";
    stub.expect(&model.repo, &[text]);
    model.one(Call::send("next"));
    let stopped = model.one(Call::send_with(
        "answer",
        json!({"question":"handover-stub-one","text":"stop"}),
    ));
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    stub.expect(&model.repo, &[text]);
    assert_eq!(events(model.log(run)), vec![("handover".into(), true)]);
}

#[cfg(unix)]
#[test]
fn notification_failed_program_does_not_fail_finish() {
    notification_unsuccessful_program("exit 7", false);
}

#[cfg(unix)]
#[test]
fn notification_hanging_program_does_not_fail_finish() {
    notification_unsuccessful_program("exec sleep 30", true);
}

#[cfg(unix)]
fn notification_unsuccessful_program(action: &str, hangs: bool) {
    use std::time::{Duration, Instant};
    use support::notifier::{Stub, events};
    let mut model = Model::new("notify-failure").with_personal_settings();
    let stub = Stub::new(&model.repo, true, action);
    model = model.with_env(vec![(stub.env().0, stub.env().1.into())]);
    let run = start(&mut model);
    for step in ["stub-one", "stub-two"] {
        assert_eq!(finish(&mut model, &run, step)["ok"], true);
    }
    let now = Instant::now();
    assert_eq!(finish(&mut model, &run, "stub-three")["ok"], true);
    assert!(now.elapsed() < Duration::from_secs(7));
    if hangs {
        assert!(now.elapsed() >= Duration::from_secs(5));
    }
    stub.expect(&model.repo, &["Keep line breaks finished"]);
    assert_eq!(events(model.log(&run)), vec![("finished".into(), false)]);
}

#[test]
fn start_then_three_stub_steps_in_order() {
    let mut model = Model::new("lifecycle-order");
    let run = start(&mut model);
    assert!(run.starts_with("T-"), "{run}");
    assert_packet(&model.one(Call::send("next")), "stub-one", [1, 3]);

    assert_packet(&finish(&mut model, &run, "stub-one"), "stub-two", [2, 3]);
    assert_packet(&finish(&mut model, &run, "stub-two"), "stub-three", [3, 3]);
    let last = finish(&mut model, &run, "stub-three");
    assert_eq!(last["ok"], true, "{last}");
    assert!(last["step"].is_null(), "{last}");
    assert_eq!(last["position"], json!([3, 3]));
    assert_eq!(last["waitingFor"], "owner");
    assert_eq!(last["mayWrite"], json!([]));
    assert_eq!(last["run"], run.as_str());

    let status = model.one(Call::send("status"));
    assert_eq!(status["finished"], true, "{status}");
}

#[test]
fn out_of_order_done_is_refused() {
    let mut model = Model::new("lifecycle-order-refused");
    start(&mut model);
    let reply = model.one(Call::send_with("done", json!({ "step": "stub-three" })));
    assert_refusal(&reply, "wrong-step");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("stub-one")
    );
    let status = model.one(Call::send("status"));
    assert_eq!(status["step"], "stub-one", "no step was skipped: {status}");
}

#[test]
fn done_before_start_is_refused_no_run() {
    let mut model = Model::new("lifecycle-no-run");
    let reply = model.one(Call::send("done"));
    assert_refusal(&reply, "no-run");
    assert!(reply["refusal"]["next"].as_str().unwrap().contains("start"));
    let reply = model.one(Call::send("next"));
    assert_refusal(&reply, "no-run");
}

#[test]
fn start_with_an_open_run_is_refused() {
    let mut model = Model::new("lifecycle-run-open");
    let run = start(&mut model);
    let reply = model.one(Call::send_with("start", json!({ "request": "again" })));
    assert_refusal(&reply, "run-open");
    assert!(reply["refusal"]["next"].as_str().unwrap().contains(&run));
}

#[test]
fn done_before_write_is_not_ready_then_accepted() {
    let mut model = Model::new("lifecycle-not-ready");
    let run = start(&mut model);
    // One turn: `done` arrives before the write that makes it true.
    let replies = model.replay(vec![
        Call::send("done"),
        Call::write(note_path(&run, "stub-one"), "finished\n"),
        Call::send("done"),
    ]);
    assert_eq!(replies.len(), 2);
    assert_refusal(&replies[0], "not-ready");
    assert_packet(&replies[1], "stub-two", [2, 3]);
    let status = model.one(Call::send("status"));
    assert_eq!(status["step"], "stub-two", "{status}");
    assert_eq!(status["flail"]["count"], 0, "{status}");
}

#[test]
fn status_does_not_adopt_another_session() {
    assert_read_does_not_adopt("status");
}

#[test]
fn why_does_not_adopt_another_session() {
    assert_read_does_not_adopt("why");
}

fn assert_read_does_not_adopt(op: &str) {
    let mut model = Model::new(&format!("lifecycle-read-{op}"));
    let run = start(&mut model);
    let path = model
        .repo
        .join(".git/adlc-next/runs")
        .join(&run)
        .join("state.json");
    let before: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let reply = model.one(Call::send_with(op, json!({"session":"s-2"})));
    assert_eq!(reply["ok"], true, "{reply}");
    let after: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(after["session"], "s-1", "{after}");
    for field in ["sessions", "builder", "builderStep"] {
        assert_eq!(after[field], before[field], "{field} changed");
    }
    assert!(
        model
            .log(&run)
            .iter()
            .all(|entry| entry["event"] != "session-adopted")
    );
    let status = model.one(Call::send("status"));
    assert_eq!(status["session"], "s-1", "{status}");
}

#[test]
fn kill_mid_step_resumes_with_new_session() {
    let mut model = Model::new("lifecycle-kill");
    let run = start(&mut model);
    assert_packet(&finish(&mut model, &run, "stub-one"), "stub-two", [2, 3]);

    model.replay(vec![
        Call::Kill,
        Call::Restart {
            session: "s-2".into(),
        },
    ]);
    let resumed = model.one(Call::send("next"));
    assert_packet(&resumed, "stub-two", [2, 3]);
    assert_eq!(resumed["run"], run.as_str());
    let status = model.one(Call::send("status"));
    assert_eq!(status["session"], "s-2", "{status}");
    assert_eq!(status["step"], "stub-two", "{status}");

    let log = model.log(&run);
    let exchanges: Vec<&Value> = log.iter().filter(|e| e.get("request").is_some()).collect();
    // start, done, next, status (the restart sent nothing).
    assert_eq!(exchanges.len(), 4, "{log:?}");
    assert!(exchanges.iter().all(|e| e["reply"].is_object()));
    let adopted: Vec<&Value> = log
        .iter()
        .filter(|e| e["event"] == "session-adopted")
        .collect();
    assert_eq!(adopted.len(), 1, "{log:?}");
    assert_eq!(adopted[0]["from"], "s-1");
    assert_eq!(adopted[0]["to"], "s-2");
}

#[test]
fn flail_counter_hands_over_to_owner() {
    let mut model = Model::new("lifecycle-flail");
    start(&mut model);
    let first = model.one(Call::send("done"));
    assert_refusal(&first, "not-ready");
    let second = model.one(Call::send("done"));
    assert_refusal(&second, "not-ready");
    let third = model.one(Call::send("done"));
    assert_refusal(&third, "not-ready");
    let next_action = third["refusal"]["next"].as_str().unwrap();
    assert!(next_action.contains("owner"), "{next_action}");
    assert!(next_action.contains("handover-stub-one"), "{next_action}");

    let next = model.one(Call::send("next"));
    assert_eq!(next["waitingFor"], "owner", "{next}");
    assert_eq!(next["questions"][0]["id"], "handover-stub-one", "{next}");
    assert_eq!(next["questions"][0]["options"], json!(["retry", "stop"]));
    let status = model.one(Call::send("status"));
    assert_eq!(status["waitingFor"], "owner", "{status}");
    assert_eq!(status["flail"], json!({ "count": 3, "limit": 3 }));
    assert!(status["handover"].is_string(), "{status}");

    assert_refusal(&model.one(Call::send("done")), "waiting-for-owner");
}

#[test]
fn every_request_and_answer_is_logged() {
    let mut model = Model::new("lifecycle-log");
    let run = start(&mut model);
    for _ in 0..3 {
        model.one(Call::send("done"));
    }
    let answer = model.one(Call::send_with(
        "answer",
        json!({ "question": "handover-stub-one", "text": "retry" }),
    ));
    assert_eq!(answer["ok"], true, "{answer}");
    let odd = model.one(Call::send_with(
        "answer",
        json!({ "question": "no-such-question", "text": "  Exactly   this  " }),
    ));
    assert_refusal(&odd, "unknown-question");

    let log = model.log(&run);
    let exchanges: Vec<&Value> = log.iter().filter(|e| e.get("request").is_some()).collect();
    assert_eq!(exchanges.len(), 6, "start, 3 done, 2 answers: {log:?}");
    assert_eq!(exchanges[0]["request"]["op"], "start");
    assert_eq!(exchanges[4]["request"]["text"], "retry");
    assert_eq!(exchanges[4]["reply"]["ok"], true);
    assert_eq!(exchanges[5]["request"]["text"], "  Exactly   this  ");
    assert_eq!(exchanges[5]["reply"]["refusal"]["code"], "unknown-question");
    assert!(exchanges.iter().all(|e| e["ts"].is_number()));
}
