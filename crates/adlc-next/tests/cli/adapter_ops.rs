use crate::support;
use adlc_conformance::core;
use adlc_core::{engine::Engine, steps};
use serde_json::{Value, json};
use std::path::Path;
use support::{BIN, scratch_repo};

fn engine() -> (adlc_conformance::fixture::Scratch, Engine) {
    let repo = scratch_repo("adapter-ops");
    let engine = Engine::new(repo.path.clone(), steps::builtin());
    (repo, engine)
}
fn ask(e: &Engine, session: &str, op: &str, extra: Value) -> Value {
    let mut req = extra;
    req["session"] = json!(session);
    req["op"] = json!(op);
    support::handle(e, &req)
}
fn turn(e: &Engine, session: &str) -> Value {
    ask(e, session, "turn-ended", json!({}))
}
fn started(e: &Engine) -> Value {
    let r = ask(e, "s-1", "start", json!({"request":"Synthetic change"}));
    assert_eq!(r["ok"], true, "{r}");
    r
}

type RowCheck = fn();

/// Runs each named row in one test process. Any failure names its row.
fn run_named_rows(rows: &[(&str, RowCheck)]) {
    for (row, check) in rows {
        let result = std::panic::catch_unwind(*check);
        if let Err(payload) = result {
            let message = payload
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| payload.downcast_ref::<&str>().copied())
                .unwrap_or("row panicked");
            panic!("{row}: {message}");
        }
    }
}

fn undo_start(e: &Engine) -> Value {
    let reply = ask(
        e,
        "s-1",
        "start",
        json!({"request":"Synthetic change", "startMessage":"start", "startContext":["before", "start"], "startCompaction":null, "startedAt":100}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    reply
}

fn undo_state(repo: &Path, run: &Value) -> Value {
    let path = repo.join(format!(
        ".git/adlc-next/runs/{}/state.json",
        run.as_str().unwrap()
    ));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn synthetic_cert_dir(value: &str) -> Value {
    let mut snapshot = adlc_core::routes::snapshot(|name| {
        (name == "SSL_CERT_DIR").then(|| std::ffi::OsString::from(value))
    });
    snapshot.remove("SSL_CERT_DIR").unwrap()
}

fn install_route_change(repo: &Path, run: &str, stale: bool, restored: bool) {
    let path = repo.join(format!(".git/adlc-next/runs/{run}/state.json"));
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let current = adlc_core::routes::for_run();
    let mut pinned = current.clone();
    if !restored {
        pinned.insert(
            "SSL_CERT_DIR".into(),
            synthetic_cert_dir("adlc-test-pinned-bypass"),
        );
    }
    let mut snapshot_digest = adlc_core::routes::snapshot_digest(&current);
    if stale {
        snapshot_digest.push_str("stale");
    }
    let change = adlc_core::state::RouteChange {
        snapshot_digest,
        changed: adlc_core::routes::differences(&pinned, &current),
        notified: false,
        at: 1,
    };
    state["routes"] = serde_json::to_value(pinned).unwrap();
    state["routeChange"] = serde_json::to_value(change).unwrap();
    std::fs::write(path, state.to_string()).unwrap();
}

#[test]
fn undo_refusals_keep_the_run_open() {
    run_named_rows(&[
        (
            "unproven reports",
            undo_unproven_reports_never_stop_or_release_title,
        ),
        (
            "old run without identity",
            undo_old_runs_without_identity_offer_manual_stop,
        ),
        (
            "invalid start and revert reports",
            undo_rejects_invalid_reports_without_changing_state,
        ),
        (
            "invalid event ledger",
            undo_invalid_event_ledger_fails_closed,
        ),
        (
            "unreadable other run keeps title",
            undo_does_not_release_title_when_another_run_is_unreadable,
        ),
    ]);
}

#[test]
fn undo_proven_boundaries_guard_titles_and_sessions() {
    run_named_rows(&[
        (
            "proven boundaries",
            undo_proven_boundary_stops_and_keeps_stop_semantics,
        ),
        (
            "starting session after adoption",
            undo_uses_starting_session_after_adoption,
        ),
        (
            "other run guard and stopped titles",
            undo_preserves_other_runs_guard_and_ordinary_stopped_titles,
        ),
        (
            "oversized context",
            undo_oversized_context_does_not_block_start_or_claim_missing_messages,
        ),
        (
            "snapshot tracking",
            undo_snapshot_tracking_stops_only_when_no_known_identity_is_open,
        ),
    ]);
}

#[test]
fn undo_concurrent_requests_stop_once_and_keep_newer_stops() {
    run_named_rows(&[
        (
            "concurrent duplicates",
            undo_concurrent_duplicates_stop_only_once,
        ),
        (
            "reload after concurrent stop",
            undo_reload_does_not_overwrite_a_concurrent_stop,
        ),
    ]);
}

fn undo_proven_boundary_stops_and_keeps_stop_semantics() {
    for boundary in ["start", "before"] {
        let (repo, e) = engine();
        let start = undo_start(&e);
        let run = &start["run"];
        let dir = repo.join(format!(".git/adlc-next/runs/{}", run.as_str().unwrap()));
        let path = dir.join("state.json");
        let mut before = undo_state(&repo, run);
        assert_eq!(before["startSession"], "s-1");
        assert_eq!(before["startMessage"], "start");
        assert_eq!(before["startContext"], json!(["before", "start"]));
        assert_eq!(before.get("startCompaction"), Some(&Value::Null));
        assert_eq!(before["startedAt"], 100);
        before["questions"] = json!([{"id":"Q1","text":"Which?","options":[]}]);
        before["waiting_for"] = json!("owner");
        std::fs::write(&path, before.to_string()).unwrap();
        let reply = ask(
            &e,
            "s-1",
            "session-reverted",
            json!({"message":boundary,"event":true,"eventAt":101}),
        );
        assert_eq!(reply["stopped"], true, "{reply}");
        assert_eq!(reply["releaseTitle"], true);
        assert_eq!(reply["run"], *run);
        let after = undo_state(&repo, run);
        assert_eq!(after["status"], "stopped");
        assert_eq!(after["stopped"]["policy"], "undo");
        assert_eq!(after["questions"], json!([]));
        for field in ["request", "answers", "open", "waiting_for"] {
            assert_eq!(after[field], before[field], "{field}");
        }
        let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
        assert!(log.lines().any(|line| {
            let line: Value = serde_json::from_str(line).unwrap();
            line["request"]["op"] == "session-reverted" && line["reply"]["releaseTitle"] == true
        }));
        assert_eq!(
            ask(
                &e,
                "s-1",
                "tool-before",
                json!({"tool":"bash","args":{"command":"git reset --hard"}})
            )["decision"],
            "allow"
        );
        let duplicate = ask(
            &e,
            "s-1",
            "session-reverted",
            json!({"message":boundary,"event":true,"eventAt":101}),
        );
        assert_eq!(duplicate["stopped"], false);
        assert_eq!(duplicate["run"], *run);
        assert_eq!(duplicate["releaseTitle"], true);
        assert_eq!(std::fs::read_to_string(dir.join("log.jsonl")).unwrap(), log);
        assert!(turn(&e, "s-1").get("sessionTitle").is_none());
    }
}

fn undo_unproven_reports_never_stop_or_release_title() {
    let (repo, e) = engine();
    let start = undo_start(&e);
    let run = &start["run"];
    for report in [
        json!({"message":null,"messages":["before"],"compaction":null}),
        json!({"message":null,"messages":[],"compaction":"new"}),
        json!({"message":"start","event":true}),
        json!({"message":"start","event":false}),
        json!({"message":"start","event":false,"eventAt":101}),
        json!({"message":"start","event":true,"eventAt":99}),
        json!({"message":"start","event":true,"eventAt":100}),
        json!({"message":"unknown","event":true,"eventAt":101}),
        json!({"message":"later","messages":["start","later"],"event":true,"eventAt":101}),
    ] {
        let reply = ask(&e, "s-1", "session-reverted", report.clone());
        assert_eq!(reply["ok"], true, "{report}: {reply}");
        assert_eq!(reply["stopped"], false, "{report}: {reply}");
        assert!(reply.get("releaseTitle").is_none());
        if report["message"].is_null()
            || report["message"] == "later"
            || report["eventAt"] == 99
            || report["event"] == false
        {
            assert!(reply.get("manualStop").is_none());
        } else {
            assert!(reply["manualStop"].as_str().unwrap().contains("confirm"));
        }
        assert_eq!(undo_state(&repo, run)["status"], "open");
    }
    let wrong = ask(
        &e,
        "other",
        "session-reverted",
        json!({"message":"start","event":true,"eventAt":101}),
    );
    assert_eq!(wrong["stopped"], false);
    assert!(wrong.get("manualStop").is_none());
    assert_eq!(
        ask(
            &e,
            "s-1",
            "tool-before",
            json!({"tool":"bash","args":{"command":"git reset --hard"}})
        )["decision"],
        "deny"
    );
}

fn undo_old_runs_without_identity_offer_manual_stop() {
    let (repo, e) = engine();
    let start = started(&e);
    let reply = ask(
        &e,
        "s-1",
        "session-reverted",
        json!({"message":"anything","event":true,"eventAt":101}),
    );
    assert!(
        reply["manualStop"]
            .as_str()
            .unwrap()
            .contains("adlc-next stop")
    );
    assert_eq!(undo_state(&repo, &start["run"])["status"], "open");
    assert!(
        ask(
            &e,
            "s-1",
            "session-reverted",
            json!({"message":null,"messages":[]})
        )
        .get("manualStop")
        .is_none()
    );
}

fn undo_rejects_invalid_reports_without_changing_state() {
    let (repo, e) = engine();
    for request in [
        json!({"startMessage":42}),
        json!({"startMessage":"start","startContext":["other"]}),
        json!({"startMessage":"start","startContext":["start","start"]}),
        json!({"startContext":[]}),
        json!({"startCompaction":null}),
        json!({"startedAt":"now"}),
    ] {
        let mut request = request;
        request["request"] = json!("Synthetic change");
        assert_eq!(ask(&e, "s-1", "start", request)["ok"], false);
    }
    let start = undo_start(&e);
    for report in [
        json!({}),
        json!({"message":""}),
        json!({"message":4}),
        json!({"message":"start","event":true,"eventAt":-1}),
        json!({"message":"start","messages":["x","x"]}),
        json!({"message":"start","messages":[null]}),
        json!({"message":null,"compaction":false}),
        json!({"message":"start","run":"invalid"}),
        json!({"message":"start","event":"invalid"}),
    ] {
        assert_eq!(
            ask(&e, "s-1", "session-reverted", report.clone())["ok"],
            false,
            "{report}"
        );
        assert_eq!(undo_state(&repo, &start["run"])["status"], "open");
    }
}

fn undo_preserves_other_runs_guard_and_ordinary_stopped_titles() {
    let (repo, e) = engine();
    let start = undo_start(&e);
    let old_dir = repo.join(format!(
        ".git/adlc-next/runs/{}",
        start["run"].as_str().unwrap()
    ));
    let new_id = "T-7ZZZZZZZZZZZZZZZZZZZZZZZZZ";
    let new_dir = repo.join(format!(".git/adlc-next/runs/{new_id}"));
    std::fs::create_dir(&new_dir).unwrap();
    for entry in std::fs::read_dir(&old_dir).unwrap().flatten() {
        if entry.file_type().unwrap().is_file() {
            std::fs::copy(entry.path(), new_dir.join(entry.file_name())).unwrap();
        }
    }
    let mut other = undo_state(&repo, &start["run"]);
    other["run"] = json!(new_id);
    other["startMessage"] = json!("other");
    other["startContext"] = json!(["start", "other"]);
    other["startedAt"] = json!(100);
    std::fs::write(new_dir.join("state.json"), other.to_string()).unwrap();
    let reply = ask(
        &e,
        "s-1",
        "session-reverted",
        json!({"message":"start","event":true,"eventAt":101}),
    );
    assert_eq!(reply["run"], start["run"], "{reply}");
    assert!(reply.get("releaseTitle").is_none(), "{reply}");
    let duplicate = ask(
        &e,
        "s-1",
        "session-reverted",
        json!({"message":"start","event":true,"eventAt":101}),
    );
    assert_eq!(duplicate["stopped"], false, "{duplicate}");
    assert!(duplicate.get("releaseTitle").is_none(), "{duplicate}");
    assert_eq!(undo_state(&repo, &json!(new_id))["status"], "open");
    other["status"] = json!("stopped");
    other["stopped"] = json!({"by":"owner","policy":"stop"});
    std::fs::write(new_dir.join("state.json"), other.to_string()).unwrap();
    let newer_stopped = ask(
        &e,
        "s-1",
        "session-reverted",
        json!({"message":"start","event":true,"eventAt":101}),
    );
    assert!(
        newer_stopped.get("releaseTitle").is_none(),
        "{newer_stopped}"
    );
    other["status"] = json!("open");
    other["stopped"] = Value::Null;
    std::fs::write(new_dir.join("state.json"), other.to_string()).unwrap();
    std::fs::remove_dir_all(&old_dir).unwrap();
    let after_archive = ask(
        &e,
        "s-1",
        "session-reverted",
        json!({"message":"start","event":true,"eventAt":101}),
    );
    assert_eq!(after_archive["stopped"], false, "{after_archive}");
    assert_eq!(undo_state(&repo, &json!(new_id))["status"], "open");
    assert_eq!(
        ask(
            &e,
            "s-1",
            "tool-before",
            json!({"tool":"bash","args":{"command":"git reset --hard"}})
        )["decision"],
        "deny"
    );
    other["status"] = json!("stopped");
    other["stopped"] = json!({"by":"owner","policy":"stop"});
    std::fs::write(new_dir.join("state.json"), other.to_string()).unwrap();
    let title = turn(&e, "s-1");
    assert!(
        title["sessionTitle"]
            .as_str()
            .is_some_and(|title| title.starts_with("⚠️")),
        "{title}"
    );
}

fn undo_oversized_context_does_not_block_start_or_claim_missing_messages() {
    let long_id = "x".repeat(513);
    let many: Vec<String> = (0..513).map(|i| format!("message-{i}")).collect();
    for context in [json!([long_id, "start"]), json!(many)] {
        let (repo, e) = engine();
        let start = ask(
            &e,
            "s-1",
            "start",
            json!({"request":"Synthetic change", "startMessage":"start", "startContext":context, "startCompaction":null, "startedAt":100}),
        );
        assert_eq!(start["ok"], true, "{start}");
        let state = undo_state(&repo, &start["run"]);
        assert!(state.get("startContext").is_none());
        assert!(state.get("startCompaction").is_none());
        let dir = repo.join(format!(
            ".git/adlc-next/runs/{}",
            start["run"].as_str().unwrap()
        ));
        let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
        let first: Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
        assert!(first["request"].get("startContext").is_none());
        let huge: Vec<String> = (0..513).map(|i| format!("item-{i}")).collect();
        let unproven = ask(
            &e,
            "s-1",
            "session-reverted",
            json!({"message":"earlier","event":true,"eventAt":101,"messages":huge}),
        );
        assert_eq!(unproven["stopped"], false, "{unproven}");
        assert!(unproven["manualStop"].is_string());
        let stopped = ask(
            &e,
            "s-1",
            "session-reverted",
            json!({"message":"start","event":true,"eventAt":102,"messages":huge}),
        );
        assert_eq!(stopped["stopped"], true, "{stopped}");
        let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
        let last: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
        assert!(last["request"].get("messages").is_none());
    }
}

fn undo_does_not_release_title_when_another_run_is_unreadable() {
    let (repo, e) = engine();
    undo_start(&e);
    std::fs::create_dir(repo.join(".git/adlc-next/runs/T-7ZZZZZZZZZZZZZZZZZZZZZZZZZ")).unwrap();
    let stopped = ask(
        &e,
        "s-1",
        "session-reverted",
        json!({"message":"start","event":true,"eventAt":101}),
    );
    assert_eq!(stopped["stopped"], true, "{stopped}");
    assert!(stopped.get("releaseTitle").is_none(), "{stopped}");
}

fn undo_snapshot_tracking_stops_only_when_no_known_identity_is_open() {
    let (repo, e) = engine();
    let snapshot = |session| {
        ask(
            &e,
            session,
            "session-reverted",
            json!({"message":null,"event":false}),
        )
    };
    assert_eq!(snapshot("s-1")["tracking"], false);
    let start = undo_start(&e);
    assert!(snapshot("s-1").get("tracking").is_none());
    assert_eq!(snapshot("other")["tracking"], false);
    let path = repo.join(format!(
        ".git/adlc-next/runs/{}/state.json",
        start["run"].as_str().unwrap()
    ));
    let mut state = undo_state(&repo, &start["run"]);
    state["status"] = json!("stopped");
    state["stopped"] = json!({"by":"owner","policy":"stop"});
    std::fs::write(&path, state.to_string()).unwrap();
    assert_eq!(snapshot("s-1")["tracking"], false);
    state["status"] = json!("finished");
    std::fs::write(&path, state.to_string()).unwrap();
    assert_eq!(snapshot("s-1")["tracking"], false);
    std::fs::create_dir(repo.join(".git/adlc-next/runs/T-7ZZZZZZZZZZZZZZZZZZZZZZZZZ")).unwrap();
    assert!(snapshot("s-1").get("tracking").is_none());
}

fn undo_invalid_event_ledger_fails_closed() {
    let (repo, e) = engine();
    let start = undo_start(&e);
    let ledger = repo.join(".git/adlc-next/undo-events");
    std::fs::create_dir_all(&ledger).unwrap();
    std::fs::write(ledger.join("log.jsonl"), "invalid\n").unwrap();
    let reply = ask(
        &e,
        "s-1",
        "session-reverted",
        json!({"message":"start","event":true,"eventAt":101}),
    );
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(undo_state(&repo, &start["run"])["status"], "open");
    assert_eq!(
        ask(
            &e,
            "s-1",
            "tool-before",
            json!({"tool":"bash","args":{"command":"git reset --hard"}})
        )["decision"],
        "deny"
    );
}

fn undo_uses_starting_session_after_adoption() {
    let (repo, e) = engine();
    let start = undo_start(&e);
    ask(
        &e,
        "child",
        "tool-before",
        json!({"parentSession":"s-1","tool":"read","args":{}}),
    );
    let adopted = ask(&e, "child", "next", json!({}));
    assert_eq!(adopted["ok"], true, "{adopted}");
    let before = undo_state(&repo, &start["run"]);
    assert_eq!(before["session"], "child");
    assert_eq!(before["startSession"], "s-1");
    assert_eq!(
        ask(
            &e,
            "child",
            "session-reverted",
            json!({"message":"start","event":true,"eventAt":101})
        )["stopped"],
        false
    );
    assert_eq!(
        ask(
            &e,
            "s-1",
            "session-reverted",
            json!({"message":"start","event":true,"eventAt":101})
        )["stopped"],
        true
    );
}

fn undo_concurrent_duplicates_stop_only_once() {
    use std::sync::{Arc, Barrier};
    let (repo, e) = engine();
    let e = Arc::new(e);
    let start = undo_start(&e);
    let barrier = Arc::new(Barrier::new(3));
    let mut threads = Vec::new();
    for _ in 0..2 {
        let engine = Arc::clone(&e);
        let barrier = Arc::clone(&barrier);
        threads.push(std::thread::spawn(move || {
            barrier.wait();
            ask(
                &engine,
                "s-1",
                "session-reverted",
                json!({"message":"start","event":true,"eventAt":101}),
            )
        }));
    }
    barrier.wait();
    let replies: Vec<_> = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();
    assert_eq!(
        replies
            .iter()
            .filter(|reply| reply["stopped"] == true)
            .count(),
        1,
        "{replies:?}"
    );
    let ledger =
        std::fs::read_to_string(repo.join(".git/adlc-next/undo-events/log.jsonl")).unwrap();
    assert_eq!(ledger.lines().count(), 1);
    assert_eq!(
        undo_state(&repo, &start["run"])["stopped"]["policy"],
        "undo"
    );
}

fn undo_reload_does_not_overwrite_a_concurrent_stop() {
    use std::sync::{Arc, mpsc};
    let (repo, e) = engine();
    let e = Arc::new(e);
    let start = undo_start(&e);
    let dir = repo.join(format!(
        ".git/adlc-next/runs/{}",
        start["run"].as_str().unwrap()
    ));
    let guard = adlc_core::state::lock(&dir).unwrap();
    let (send, recv) = mpsc::channel();
    let worker = Arc::clone(&e);
    let handle = std::thread::spawn(move || {
        send.send(()).unwrap();
        ask(
            &worker,
            "s-1",
            "session-reverted",
            json!({"message":"start","event":true,"eventAt":101}),
        )
    });
    recv.recv().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(100));
    let path = dir.join("state.json");
    let mut current = undo_state(&repo, &start["run"]);
    current["status"] = json!("stopped");
    current["stopped"] = json!({"by":"owner","policy":"stop"});
    std::fs::write(path, current.to_string()).unwrap();
    drop(guard);
    let reply = handle.join().unwrap();
    assert_eq!(reply["stopped"], false, "{reply}");
    assert_eq!(
        undo_state(&repo, &start["run"])["stopped"]["policy"],
        "stop"
    );
}

#[test]
fn usage_accepts_descendants_and_late_reports_but_refuses_unrelated_sessions() {
    let (repo, e) = engine();
    let start = started(&e);
    let run = start["run"].as_str().unwrap();
    let dir = repo.join(format!(".git/adlc-next/runs/{run}"));
    let report = |parent: Value| {
        json!({"parentSession":parent,"source":"opencode","semantics":"opencode-v2",
        "dispatch":null,"messages":[{"id":"m1","time":{"created":1},"error":false}]})
    };
    assert_eq!(ask(&e, "child", "usage", report(json!("s-1")))["ok"], true);
    assert_eq!(
        ask(&e, "grandchild", "usage", report(json!("child")))["ok"],
        true
    );
    let before = std::fs::read(dir.join("usage.jsonl")).unwrap();
    let refused = ask(&e, "stranger", "usage", report(Value::Null));
    assert_eq!(refused["ok"], false);
    for key in ["code", "message", "next"] {
        assert!(
            refused["refusal"][key]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );
    }
    assert_eq!(before, std::fs::read(dir.join("usage.jsonl")).unwrap());
    let status = ask(&e, "s-1", "status", json!({}));
    assert_eq!(status["usage"]["harness"]["status"], "recorded");
    let path = dir.join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    state["status"] = json!("finished");
    std::fs::write(path, state.to_string()).unwrap();
    assert_eq!(ask(&e, "late", "usage", report(json!("child")))["ok"], true);
}

#[test]
fn usage_for_a_holder_of_two_runs_goes_to_the_newest_matching_run() {
    let (repo, e) = engine();
    let start = started(&e);
    let old = repo.join(format!(
        ".git/adlc-next/runs/{}",
        start["run"].as_str().unwrap()
    ));
    let new_id = "T-7ZZZZZZZZZZZZZZZZZZZZZZZZZ";
    let new = repo.join(format!(".git/adlc-next/runs/{new_id}"));
    std::fs::create_dir(&new).unwrap();
    let mut st: Value =
        serde_json::from_slice(&std::fs::read(old.join("state.json")).unwrap()).unwrap();
    st["run"] = json!(new_id);
    std::fs::write(new.join("state.json"), st.to_string()).unwrap();
    let report = json!({"parentSession":null,"source":"opencode","semantics":"opencode-v2",
        "dispatch":null,"messages":[{"id":"m","time":{"created":1},"error":false}]});
    assert_eq!(ask(&e, "s-1", "usage", report)["ok"], true);
    assert!(new.join("usage.jsonl").exists());
    assert!(!old.join("usage.jsonl").exists());
}

#[test]
fn usage_refuses_messages_more_than_ten_minutes_after_finish() {
    let (repo, e) = engine();
    let start = started(&e);
    let dir = repo.join(format!(
        ".git/adlc-next/runs/{}",
        start["run"].as_str().unwrap()
    ));
    let path = dir.join("state.json");
    let mut st: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    st["status"] = json!("finished");
    std::fs::write(path, st.to_string()).unwrap();
    use std::io::Write;
    writeln!(
        std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join("log.jsonl"))
            .unwrap(),
        "{}",
        json!({"ts":1000,"request":{"op":"stop"},"reply":{"ok":true,"status":"stopped"}})
    )
    .unwrap();
    let report = |at| {
        json!({"parentSession":null,"source":"opencode","semantics":"opencode-v2",
        "dispatch":null,"messages":[{"id":"m","time":{"created":at},"error":false}]})
    };
    assert_eq!(ask(&e, "s-1", "usage", report(601000))["ok"], true);
    let before = std::fs::read(dir.join("usage.jsonl")).unwrap();
    let refused = ask(&e, "s-1", "usage", report(601001));
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(std::fs::read(dir.join("usage.jsonl")).unwrap(), before);
}

#[test]
fn status_usage_handles_old_and_unreadable_files() {
    let (repo, e) = engine();
    let start = started(&e);
    let run = start["run"].as_str().unwrap();
    let path = repo.join(format!(".git/adlc-next/runs/{run}/usage.jsonl"));
    let old = ask(&e, "s-1", "status", json!({}));
    assert_eq!(old["usage"]["harness"]["status"], "not-recorded");
    assert_eq!(old["usage"]["core"]["run"]["calls"], 0);
    std::fs::write(path, "invalid\n").unwrap();
    assert!(ask(&e, "s-1", "status", json!({}))["usage"].is_null());
}

#[test]
fn command_reply_preserves_only_run_start_arguments() {
    let (_repo, e) = engine();
    for arguments in [
        None,
        Some(""),
        Some(" \n\t "),
        Some(" bug-report \n"),
        Some("settings"),
        Some(" /adlc-next settings \n"),
        Some("  Export rows\nKeep all columns.\n\t"),
    ] {
        let extra = arguments.map_or(json!({}), |text| json!({"arguments":text}));
        let reply = ask(&e, "s-1", "command", extra);
        assert_eq!(reply["ok"], true, "{reply}");
        let expected = arguments.filter(|text| {
            !matches!(
                text.trim(),
                "" | "bug-report" | "settings" | "/adlc-next settings"
            )
        });
        assert_eq!(reply["request"], json!(expected), "{reply}");
    }
}

#[test]
fn away_wakes_report_once_and_keep_nudge_budget() {
    run_named_rows(&[
        (
            "turn end reports wake time and due answers",
            turn_ended_reports_the_wake_time_and_takes_due_answers,
        ),
        (
            "wake saved before log failure",
            away_wake_is_saved_with_the_turn_before_a_log_failure,
        ),
        (
            "duplicate wakes report answers once",
            duplicate_away_wakes_report_answers_only_once,
        ),
        (
            "scheduled wake error is silent",
            away_error_on_scheduled_wake_is_silent_and_preserves_nudge_budget,
        ),
        (
            "stale wake after owner answer",
            a_stale_wake_after_the_owner_answer_is_silent_and_spends_no_nudge,
        ),
    ]);
}

#[test]
fn spent_away_failures_offer_handover_and_keep_old_behaviour() {
    run_named_rows(&[
        (
            "spent failure opens one handover",
            spent_away_failure_opens_one_owner_handover,
        ),
        (
            "spent binding error names repair step",
            spent_away_binding_error_names_the_owner_repair_step,
        ),
        (
            "away off or irrelevant keeps old behaviour",
            turn_ended_keeps_old_behaviour_when_away_is_off_or_irrelevant,
        ),
    ]);
}

fn turn_ended_reports_the_wake_time_and_takes_due_answers() {
    use support::model::{Call, Model};
    let mut model = Model::builtin("away-wake").with_personal_settings();
    model.replay(vec![Call::write(
        ".git/personal/settings.json",
        r#"{"owner":{"away":"5m"}}"#,
    )]);
    let started = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    support::planning::write_plan(&model.repo, run);
    std::fs::write(model.repo.join(format!(".adlc/changes/{run_folder}/questions.json")),
        json!([{"id":"D1","text":"Which format?","options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],"recommended":"CSV","reason":"Keeps rows portable."}]).to_string()).unwrap();
    assert_eq!(model.one(Call::send("done"))["waitingFor"], "owner");
    let reply = model.one(Call::send("turn-ended"));
    assert!(reply["nudge"].is_null(), "{reply}");
    let wake = reply["wakeAfterMs"].as_u64().unwrap();
    assert!(wake > 0 && wake <= 300_000, "{reply}");
    let path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    let mut st: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    st["asked"]["D1"] = json!(1);
    st["nudges"]["questions"] = json!(3);
    std::fs::write(&path, st.to_string()).unwrap();
    let reply = model.one(Call::send("turn-ended"));
    let nudge = reply["nudge"].as_str().unwrap();
    assert!(
        nudge.contains("D1: CSV") && nudge.contains("action next"),
        "{reply}"
    );
    assert!(reply.get("wakeAfterMs").is_none());
    let st: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        st["nudges"]["questions"], 3,
        "away nudges have a separate budget"
    );
    assert_eq!(st["answers"][0]["by"], "away");
    assert_eq!(st["waiting_for"], "agent");
    let reply = model.one(Call::send("turn-ended"));
    assert_eq!(
        reply["nudge"],
        "Call adlc_next with action next to see the owner question `handover-questions`.",
        "{reply}"
    );
    assert!(model.one(Call::send("turn-ended"))["nudge"].is_null());
}

fn away_wake_is_saved_with_the_turn_before_a_log_failure() {
    use support::model::Call;
    let (mut model, run, _) = support::planning::waiting_away("away-wake-log-failure", "5m");
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let log = dir.join("log.jsonl");
    let backup = dir.join("log.backup");
    std::fs::rename(&log, &backup).unwrap();
    std::fs::create_dir(&log).unwrap();
    let turn = model.one(Call::send_with("turn-ended", json!({"turnId":"event-a"})));
    assert_eq!(turn["ok"], false, "{turn}");
    std::fs::remove_dir(&log).unwrap();
    std::fs::rename(&backup, &log).unwrap();
    let duplicate = model.one(Call::send_with("turn-ended", json!({"turnId":"event-a"})));
    assert_eq!(duplicate["duplicate"], true, "{duplicate}");
    assert_eq!(duplicate["wakeId"], "event-a", "{duplicate}");
    assert!(duplicate["wakeAfterMs"].is_number(), "{duplicate}");
}

fn duplicate_away_wakes_report_answers_only_once() {
    use support::model::Call;
    let (mut model, run, _) = support::planning::waiting_away("away-shared-wake", "5m");
    let turn = model.one(Call::send_with("turn-ended", json!({"turnId":"event-a"})));
    assert_eq!(turn["wakeId"], "event-a", "{turn}");
    assert_eq!(turn["wakeGeneration"], 0, "{turn}");
    let duplicate = model.one(Call::send_with("turn-ended", json!({"turnId":"event-a"})));
    assert_eq!(duplicate["duplicate"], true, "{duplicate}");
    assert!(duplicate["wakeAfterMs"].is_number(), "{duplicate}");
    let path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    let mut st: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    st["asked"]["D1"] = json!(1);
    std::fs::write(&path, st.to_string()).unwrap();
    let wake = json!({"wake":true,"turnId":"event-a","wakeGeneration":0});
    let first = model.one(Call::send_with("turn-ended", wake.clone()));
    assert!(
        first["nudge"]
            .as_str()
            .is_some_and(|text| text.contains("D1: CSV")),
        "{first}"
    );
    let duplicate_wake = model.one(Call::send_with("turn-ended", wake));
    assert_eq!(duplicate_wake["duplicate"], true, "{duplicate_wake}");
    assert!(duplicate_wake["nudge"].is_null(), "{duplicate_wake}");
    let st: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(st["answers"].as_array().unwrap().len(), 1);
}

fn spent_away_failure_opens_one_owner_handover() {
    use support::model::Call;
    let (mut model, run, _) = support::planning::waiting_away("spent-away-settings", "5m");
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    model.replay(vec![Call::write(".git/personal/settings.json", "{")]);
    let path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    for count in 1..=adlc_core::engine::adapter::NUDGE_LIMIT {
        let reply = model.one(Call::send("turn-ended"));
        assert!(
            reply["nudge"]
                .as_str()
                .is_some_and(|nudge| nudge
                    .contains("Away answers could not be taken: Cannot read settings at ")),
            "{reply}"
        );
        let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(state["nudges"]["questions"], count);
    }
    let reply = model.one(Call::send("turn-ended"));
    assert_eq!(
        reply["nudge"],
        "Call adlc_next with action next to see the owner question `handover-questions`.",
        "{reply}"
    );
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let questions = state["questions"].as_array().unwrap();
    assert!(
        questions.iter().any(|question| question["id"] == "D1"),
        "{state}"
    );
    let handovers: Vec<_> = questions
        .iter()
        .filter(|question| question["id"] == "handover-questions")
        .collect();
    assert_eq!(handovers.len(), 1, "{state}");
    let text = handovers[0]["text"].as_str().unwrap();
    assert!(text.starts_with("**ADLC needs your decision.**"), "{text}");
    assert!(
        !text
            .split("<details>")
            .next()
            .unwrap()
            .contains("Reply with one choice"),
        "{text}"
    );
    assert!(
        text.contains("Away answers could not be taken at step `questions` after 3 reminders."),
        "{text}"
    );
    assert!(text.contains("Cannot read settings at "), "{text}");
    assert_eq!(handovers[0]["options"], json!(["retry", "stop"]), "{state}");
    assert!(state["answers"].as_array().unwrap().is_empty(), "{state}");
    assert_eq!(state["waiting_for"], "owner", "{state}");
    assert_eq!(
        state["nudges"]["questions"],
        adlc_core::engine::adapter::NUDGE_LIMIT,
        "{state}"
    );
    // The open handover stops a repeat.
    for _ in 0..3 {
        let again = model.one(Call::send("turn-ended"));
        assert!(again["nudge"].is_null(), "{again}");
    }
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let count = state["questions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|question| question["id"] == "handover-questions")
        .count();
    assert_eq!(count, 1, "{state}");
    let answer = model.one(Call::send_with(
        "answer",
        json!({"question":"D1","text":"TSV"}),
    ));
    assert_eq!(answer["ok"], true, "{answer}");
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["answers"][0]["question"], "D1", "{state}");
    assert_eq!(state["answers"][0]["by"], "owner", "{state}");
    let retry = model.one(Call::send_with(
        "answer",
        json!({"question":"handover-questions","text":"retry"}),
    ));
    assert_eq!(retry["ok"], true, "{retry}");
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(state["nudges"].get("questions").is_none(), "{state}");
    let ticket: Value = serde_json::from_slice(
        &std::fs::read(
            model
                .repo
                .join(format!(".adlc/changes/{run_folder}/ticket.json")),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(ticket["decisions"][0]["answer"], "TSV", "{ticket}");
}

fn spent_away_binding_error_names_the_owner_repair_step() {
    use std::io::Write;
    use std::process::Stdio;
    use support::model::Call;

    let (mut model, run, _) = support::planning::waiting_away("spent-away-binding", "5m");
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let path = dir.join("state.json");
    // A table without a name is no known table. Its steps keep the open step `questions`.
    std::fs::write(
        dir.join("step-table.json"),
        r#"{"steps":["plan","questions","plan-approval"]}"#,
    )
    .unwrap();
    for count in 1..=adlc_core::engine::adapter::NUDGE_LIMIT {
        let reply = model.one(Call::send("turn-ended"));
        assert!(
            reply["nudge"]
                .as_str()
                .unwrap()
                .contains("Away answers could not be taken:"),
            "{reply}"
        );
        let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(state["nudges"]["questions"], count);
    }
    let reply = model.one(Call::send("turn-ended"));
    assert_eq!(
        reply["nudge"],
        "Call adlc_next with action next to see the owner question `handover-questions`.",
        "{reply}"
    );
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["waiting_for"], "owner", "{state}");
    assert!(state["answers"].as_array().unwrap().is_empty(), "{state}");
    assert!(
        state["questions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|q| q["id"] == "D1"),
        "{state}"
    );
    // The handover keeps the owner's repair step.
    let handover = state["questions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["id"] == "handover-questions")
        .unwrap_or_else(|| panic!("no handover: {state}"));
    assert!(
        handover["text"]
            .as_str()
            .unwrap()
            .contains("This run's step-table.json names no known step table."),
        "{handover}"
    );
    let answer = model.one(Call::send_with(
        "answer",
        json!({"question":"D1","text":"TSV"}),
    ));
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(answer["refusal"]["code"], "table-mismatch", "{answer}");
    assert_eq!(
        answer["refusal"]["message"], "This run's step-table.json names no known step table.",
        "{answer}"
    );
    // The repair step comes first. The two binaries follow (contract §13).
    let next = answer["refusal"]["next"].as_str().unwrap();
    let binary = std::path::Path::new(support::BIN).canonicalize().unwrap();
    let binary = format!("at `{}`.", binary.display());
    let dir_shown = format!(
        "{}/.git/adlc-next/runs/{run}",
        model
            .repo
            .display()
            .to_string()
            .trim_end_matches(['\\', '/'])
    );
    let rest = next
        .strip_prefix(&format!(
            "Ask the owner to stop this readable open run with the `confirm` action, kind `stop`, then use `confirm` with kind `archive` for the run folder `{dir_shown}`. Call start <request> for a new run. Do not guess its step table. "
        ))
        .unwrap_or_else(|| panic!("{answer}"));
    assert!(
        rest.starts_with("The run's step table was bound by adlc-next ")
            && rest.contains(&format!("{binary} This binary is adlc-next "))
            && rest.ends_with(&binary),
        "{answer}"
    );

    // An owner must turn away answers off before requesting confirmation.
    model.replay(vec![Call::write(
        ".git/personal/settings.json",
        r#"{"owner":{"away":"off"}}"#,
    )]);
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let mut child = support::command()
        .current_dir(&model.repo)
        .env(
            "ADLC_NEXT_SETTINGS",
            model.repo.join(".git/personal/settings.json"),
        )
        .env("ADLC_NEXT_STEP_TABLE", "planning")
        .args(["approve", "--chat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(json!({"session":"s-1","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":"Yes, stop this run"},"nonces":model.nonces()}).to_string().as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    let approved: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(approved["ok"], true, "{approved}");
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["status"], "stopped", "{state}");
}

fn away_error_on_scheduled_wake_is_silent_and_preserves_nudge_budget() {
    use support::model::Call;
    let (mut model, run, _) = support::planning::waiting_away("away-scheduled-error", "5m");
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let path = dir.join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    state["nudges"]["questions"] = json!(1);
    std::fs::write(&path, state.to_string()).unwrap();
    // A table without a name is no known table. Its steps keep the open step `questions`.
    std::fs::write(
        dir.join("step-table.json"),
        r#"{"steps":["plan","questions","plan-approval"]}"#,
    )
    .unwrap();
    let reply = model.one(Call::send_with("turn-ended", json!({"wake":true})));
    assert!(reply["nudge"].is_null(), "{reply}");
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["nudges"]["questions"], 1);
    let reply = model.one(Call::send("turn-ended"));
    assert!(
        reply["nudge"]
            .as_str()
            .unwrap()
            .contains("Away answers could not be taken:"),
        "{reply}"
    );
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["nudges"]["questions"], 2);
}

fn away_turn_end_keeps_and_reports_a_partial_take() {
    use support::model::{Call, Model};
    let mut model = Model::builtin("away-partial-turn").with_personal_settings();
    model.replay(vec![Call::write(
        ".git/personal/settings.json",
        r#"{"owner":{"away":"5m"}}"#,
    )]);
    let start = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    let run = start["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    support::planning::write_plan(&model.repo, run);
    std::fs::write(model.repo.join(format!(".adlc/changes/{run_folder}/questions.json")), json!([
        {"id":"D1","text":"Which format?","options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],"recommended":"CSV","reason":"Portable."},
        {"id":"D2","text":"Which header?","options":[{"label":"Yes","effect":"The run does it."},{"label":"No","effect":"The run leaves it out."}],"recommended":"Yes","reason":"Readable."}
    ]).to_string()).unwrap();
    assert_eq!(model.one(Call::send("done"))["waitingFor"], "owner");
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let path = dir.join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    state["asked"]["D1"] = json!(1);
    state["asked"]["D2"] = json!(1);
    state["capabilities"]["modelPerDispatch"] = json!(true);
    std::fs::write(&path, state.to_string()).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "adapter_ops::away_partial_injected_turn",
            "--nocapture",
        ])
        .env("AWAY_PARTIAL_REPO", &model.repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    adlc_conformance::test_env::assert_ran_one_test(&output);
    let reply: Value =
        serde_json::from_slice(&std::fs::read(dir.join("partial-reply.json")).unwrap()).unwrap();
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["answers"][0]["question"], "D1", "{state}; {reply}");
    assert_eq!(state["questions"][0]["id"], "D2");
    let ticket: Value = serde_json::from_slice(
        &std::fs::read(
            model
                .repo
                .join(format!(".adlc/changes/{run_folder}/ticket.json")),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(ticket["decisions"][0]["id"], "D1");
    assert!(
        model
            .log(run)
            .iter()
            .any(|event| event["event"] == "away-answer" && event["question"] == "D1")
    );
    let nudge = reply["nudge"].as_str().unwrap();
    assert!(
        nudge.contains("Answered while you were away: D1: CSV"),
        "{reply}"
    );
    assert!(
        nudge.contains("Away answers could not be taken: Choose planner, builder"),
        "{reply}"
    );
    assert!(
        nudge.contains(
            "Use a supported model role for the step dispatch. Call adlc_next with action next."
        ),
        "{reply}"
    );
}

#[test]
fn away_partial_injected_turn() {
    let Some(repo) = std::env::var_os("AWAY_PARTIAL_REPO") else {
        run_named_rows(&[
            (
                "partial take turn end",
                away_turn_end_keeps_and_reports_a_partial_take,
            ),
            (
                "partial failure sends no wait notification",
                away_partial_failure_sends_no_wait_notification,
            ),
            (
                "saved partial take for next, done, answer and status",
                away_partial_take_stays_saved_for_next_done_answer_and_status,
            ),
        ]);
        return;
    };
    fn dispatch(ctx: &steps::CheckCtx) -> Option<steps::Dispatch> {
        (ctx.answers.len() >= 2).then(|| steps::Dispatch {
            role: "unknown-role".into(),
            model: None,
            effort: None,
            brief: "Test dispatch.",
            input: None,
        })
    }
    fn check(ctx: &steps::CheckCtx) -> steps::Outcome {
        if ctx.answers.len() == 1 {
            // D3 makes the run wait for the owner, so no dispatch is built for
            // D2. A frozen ticket makes the D2 away answer fail instead.
            std::fs::write(ctx.state_dir.join("ticket-lock.json"), "{}").unwrap();
            steps::Outcome::Ask {
                questions: vec![
                    serde_json::from_value(json!({
                        "id":"D3", "text":"A follow-up?", "options":["Yes","No"],
                        "recommended":"Yes", "reason":"A follow-up."
                    }))
                    .unwrap(),
                ],
            }
        } else {
            steps::Outcome::Continue
        }
    }
    let notify = std::env::var_os("AWAY_PARTIAL_NOTIFY").is_some();
    let base = steps::builtin();
    let custom = steps::StepTable::new(
        base.steps()
            .iter()
            .map(|step| steps::Step {
                id: step.id,
                instruction: step.instruction,
                may_write: step.may_write,
                why: step.why,
                check: if notify && step.id == "questions" {
                    check
                } else {
                    step.check
                },
                dispatch: if step.id == "questions" {
                    Some(dispatch)
                } else {
                    step.dispatch
                },
            })
            .collect(),
    )
    .unwrap();
    let repo = std::path::PathBuf::from(repo);
    let runs = repo.join(".git/adlc-next/runs");
    let dir = std::fs::read_dir(runs)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    custom.bind(&dir).unwrap();
    // The parent wrote the owner's settings in the fixture repository; the engine reads them.
    let settings = std::path::Path::new(&repo).join(".git/personal/settings.json");
    let engine = Engine::new(repo, custom).with_settings(Some(settings));
    let op = std::env::var("AWAY_PARTIAL_OP").unwrap_or_else(|_| "turn-ended".into());
    let extra = if op == "answer" {
        json!({"question":"unknown","text":"x"})
    } else {
        json!({})
    };
    let reply = ask(&engine, "s-1", &op, extra);
    std::fs::write(dir.join("partial-reply.json"), reply.to_string()).unwrap();
}

fn away_partial_failure_sends_no_wait_notification() {
    use support::model::{Call, Model};
    let mut model = Model::builtin("away-partial-notify").with_personal_settings();
    model.replay(vec![Call::write(
        ".git/personal/settings.json",
        r#"{"owner":{"away":"5m"},"notify":{"waiting":true}}"#,
    )]);
    let start = model.one(Call::send_with(
        "start",
        json!({"request":"Export rows", "capabilities":{"notifications":true}}),
    ));
    let run = start["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    support::planning::write_plan(&model.repo, run);
    std::fs::write(model.repo.join(format!(".adlc/changes/{run_folder}/questions.json")), json!([
        {"id":"D1","text":"Which format?","options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],"recommended":"CSV","reason":"Portable."},
        {"id":"D2","text":"Which header?","options":[{"label":"Yes","effect":"The run does it."},{"label":"No","effect":"The run leaves it out."}],"recommended":"Yes","reason":"Readable."}
    ]).to_string()).unwrap();
    assert_eq!(model.one(Call::send("done"))["waitingFor"], "owner");
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let path = dir.join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    state["asked"]["D1"] = json!(1);
    state["asked"]["D2"] = json!(1);
    state["waiting_for"] = json!("agent");
    state["capabilities"]["modelPerDispatch"] = json!(true);
    std::fs::write(&path, state.to_string()).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "adapter_ops::away_partial_injected_turn",
            "--nocapture",
        ])
        .env("AWAY_PARTIAL_REPO", &model.repo)
        .env("AWAY_PARTIAL_NOTIFY", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    adlc_conformance::test_env::assert_ran_one_test(&output);
    let reply: Value =
        serde_json::from_slice(&std::fs::read(dir.join("partial-reply.json")).unwrap()).unwrap();
    assert!(
        reply["nudge"]
            .as_str()
            .unwrap()
            .contains("Answered while you were away: D1: CSV"),
        "{reply}"
    );
    assert!(
        reply["nudge"]
            .as_str()
            .unwrap()
            .contains("Away answers could not be taken:"),
        "{reply}"
    );
    assert!(reply.get("notification").is_none(), "{reply}");
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["waiting_for"], "owner");
    assert!(
        state["questions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|q| q["id"] == "D3")
    );
}

fn away_partial_take_stays_saved_for_next_done_answer_and_status() {
    use support::model::{Call, Model};
    for op in ["next", "done", "answer", "status"] {
        let mut model = Model::builtin(&format!("away-partial-{op}")).with_personal_settings();
        model.replay(vec![Call::write(
            ".git/personal/settings.json",
            r#"{"owner":{"away":"5m"}}"#,
        )]);
        let start = model.one(Call::send_with("start", json!({"request":"Export rows"})));
        let run = start["run"].as_str().unwrap();
        let run_folder = adlc_evidence::run_folder::name(run, None);
        support::planning::write_plan(&model.repo, run);
        std::fs::write(model.repo.join(format!(".adlc/changes/{run_folder}/questions.json")), json!([
            {"id":"D1","text":"Which format?","options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],"recommended":"CSV","reason":"Portable."},
            {"id":"D2","text":"Which header?","options":[{"label":"Yes","effect":"The run does it."},{"label":"No","effect":"The run leaves it out."}],"recommended":"Yes","reason":"Readable."}
        ]).to_string()).unwrap();
        assert_eq!(model.one(Call::send("done"))["waitingFor"], "owner");
        let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
        let path = dir.join("state.json");
        let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        state["asked"]["D1"] = json!(1);
        state["asked"]["D2"] = json!(1);
        state["capabilities"]["modelPerDispatch"] = json!(true);
        std::fs::write(&path, state.to_string()).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "adapter_ops::away_partial_injected_turn",
                "--nocapture",
            ])
            .env("AWAY_PARTIAL_REPO", &model.repo)
            .env("AWAY_PARTIAL_OP", op)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{op}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        adlc_conformance::test_env::assert_ran_one_test(&output);
        let reply: Value =
            serde_json::from_slice(&std::fs::read(dir.join("partial-reply.json")).unwrap())
                .unwrap();
        assert_eq!(reply["ok"], false, "{op}: {reply}");
        assert_eq!(reply["refusal"]["code"], "config", "{op}: {reply}");
        let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(state["answers"][0]["question"], "D1", "{op}: {state}");
        assert_eq!(state["answers"][0]["by"], "away", "{op}: {state}");
        assert_eq!(state["questions"][0]["id"], "D2", "{op}: {state}");
        let ticket: Value = serde_json::from_slice(
            &std::fs::read(
                model
                    .repo
                    .join(format!(".adlc/changes/{run_folder}/ticket.json")),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(ticket["decisions"][0]["id"], "D1", "{op}: {ticket}");
        assert!(
            model
                .log(run)
                .iter()
                .any(|event| event["event"] == "away-answer" && event["question"] == "D1"),
            "{op}"
        );
    }
}

fn a_stale_wake_after_the_owner_answer_is_silent_and_spends_no_nudge() {
    use support::model::Call;
    let (mut model, run, _) = support::planning::waiting_away("stale-away-wake", "5m");
    assert!(
        model.one(Call::send("turn-ended"))["wakeAfterMs"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(
        model.one(Call::send_with(
            "answer",
            json!({"question":"D1","text":"TSV"})
        ))["ok"],
        true
    );
    let path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    let before = std::fs::read(&path).unwrap();
    let reply = model.one(Call::send_with("turn-ended", json!({"wake":true})));
    assert_eq!(
        reply,
        json!({"id":reply["id"],"ok":true,"nudge":null,"sessionTitle":"P1 · Export rows"})
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

fn turn_ended_keeps_old_behaviour_when_away_is_off_or_irrelevant() {
    use support::model::Call;
    for setting in ["off", "5m", "broken"] {
        let (mut model, run, _) =
            support::planning::waiting_away(&format!("irrelevant-away-{setting}"), "off");
        let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
        let mut st: Value =
            serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
        let original_questions = st["questions"].clone();
        st["questions"] =
            json!([{"id":"handover-questions","text":"Retry?","options":["retry","stop"]}]);
        std::fs::write(dir.join("state.json"), st.to_string()).unwrap();
        model.replay(vec![Call::write(
            ".git/personal/settings.json",
            if setting == "broken" {
                "{".to_string()
            } else {
                support::planning::asking_first(json!({"owner":{"away":setting}}))
            },
        )]);
        // A mismatched table used to be irrelevant to a silent owner wait.
        // A table without a name is no known table. Its steps keep the open step `questions`.
        std::fs::write(
            dir.join("step-table.json"),
            r#"{"steps":["plan","questions","plan-approval"]}"#,
        )
        .unwrap();
        for wake in [false, true] {
            let reply = model.one(Call::send_with("turn-ended", json!({"wake":wake})));
            assert_eq!(reply["ok"], true, "{reply}");
            assert!(reply["nudge"].is_null(), "{reply}");
        }
        if setting != "5m" {
            st["questions"] = original_questions;
            std::fs::write(dir.join("state.json"), st.to_string()).unwrap();
            let reply = model.one(Call::send("turn-ended"));
            assert_eq!(reply["ok"], true, "{reply}");
            if setting == "broken" {
                assert!(
                    reply["nudge"]
                        .as_str()
                        .unwrap()
                        .contains("Away answers could not be taken:"),
                    "{reply}"
                );
            } else {
                assert!(reply["nudge"].is_null(), "{reply}");
            }
        }
    }
    let (mut model, _, _) = support::planning::waiting_away("bad-settings-nudge", "off");
    assert_eq!(
        model.one(Call::send_with(
            "answer",
            json!({"question":"D1","text":"CSV"})
        ))["ok"],
        true
    );
    model.replay(vec![Call::write(".git/personal/settings.json", "{")]);
    assert!(
        model.one(Call::send("turn-ended"))["nudge"]
            .as_str()
            .unwrap()
            .contains("The open step is")
    );
}

#[test]
fn settings_set_policy_follows_the_run() {
    run_named_rows(&[
        (
            "outside a run allows away answers",
            an_agent_outside_a_run_may_set_away_answers_when_asked,
        ),
        (
            "inside a run allows only settings writes",
            settings_set_passes_in_a_run_without_allowing_other_shell_writes,
        ),
        (
            "working tree settings policy never blocks a run",
            working_tree_settings_policy_never_blocks_or_changes_a_run,
        ),
    ]);
}

fn an_agent_outside_a_run_may_set_away_answers_when_asked() {
    let (_repo, engine) = engine();
    let exe = std::env::current_exe()
        .unwrap()
        .display()
        .to_string()
        .replace('\\', "/");
    // No run governs the session, so the person's chat does what they ask (#1588). The
    // approval request still marks every away answer `by: away`.
    for command in [
        format!("'{exe}' settings set owner.away 10m"),
        "adlc-next settings set owner.away 10m".into(),
        "env adlc-next settings set owner.away 5m".into(),
    ] {
        let reply = ask(
            &engine,
            "unbound",
            "tool-before",
            json!({"tool":"bash","args":{"command":command}}),
        );
        assert_eq!(reply["decision"], "allow", "{reply}");
    }
    let reply = ask(
        &engine,
        "unbound",
        "tool-before",
        json!({"tool":"execute","args":{"code":format!("shell({{command: {:?}}})", format!("'{exe}' settings set owner.away 10m"))}}),
    );
    assert_eq!(reply["decision"], "allow", "{reply}");
}

fn settings_set_passes_in_a_run_without_allowing_other_shell_writes() {
    let (_repo, e) = engine();
    started(&e);
    let exe = std::env::current_exe()
        .unwrap()
        .display()
        .to_string()
        .replace('\\', "/");
    for (suffix, expected) in [
        ("worktree.mode new", "allow"),
        ("pullRequest.hold true", "allow"),
        ("owner.away 5m", "allow"),
        ("owner.away off", "allow"),
        ("worktree.mode new; touch src/lib.rs", "deny"),
        ("worktree.mode $(touch src/lib.rs)", "deny"),
        ("worktree.mode new && touch src/lib.rs", "deny"),
    ] {
        let command = format!("'{exe}' settings set {suffix}");
        for (session, parent) in [("s-1", None), ("child", Some("s-1"))] {
            let reply = ask(
                &e,
                session,
                "tool-before",
                json!({"parentSession":parent, "tool":"bash", "args":{"command":command}}),
            );
            assert_eq!(reply["decision"], expected, "{session}: {command}: {reply}");
        }
    }
    let reply = ask(
        &e,
        "s-1",
        "tool-before",
        json!({"tool":"bash", "args":{"command":"adlc-next settings set approval.express true"}}),
    );
    assert_eq!(reply["decision"], "allow", "{reply}");
    // A launch variable stays reserved for the process that starts the core.
    let command = format!("ADLC_NEXT_SETTINGS=src/lib.rs '{exe}' settings set worktree.mode new");
    let reply = ask(
        &e,
        "s-1",
        "tool-before",
        json!({"tool":"bash", "args":{"command":command}}),
    );
    assert_eq!(reply["decision"], "deny", "{reply}");
}

fn working_tree_settings_policy_never_blocks_or_changes_a_run() {
    let (repo, e) = engine();
    std::fs::create_dir_all(repo.join(".adlc")).unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"policy":".adlc/absent.json","worktree":{"mode":"invalid"}}"#,
    )
    .unwrap();
    for args in [
        &["add", ".adlc/config.json"][..],
        &["commit", "-qm", "Synthetic settings"],
    ] {
        assert!(
            adlc_conformance::test_env::git()
                .current_dir(&repo)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    started(&e);
}

#[test]
fn dispatch_vectors_include_explicit_model_settings() {
    for line in include_str!("../../../../conformance/vectors/adapter/dispatch.jsonl").lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        assert!(v["models"].is_object(), "{} needs models inputs", v["id"]);
        let config = json!({"models":v["models"]});
        adlc_models::ModelsConfig::from_config_json(Some(&config.to_string())).unwrap();
    }
}

#[test]
fn dispatch_vectors_pass() {
    let vectors = include_str!("../../../../conformance/vectors/adapter/dispatch.jsonl");
    for line in vectors.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        let repo = scratch_repo(v["id"].as_str().unwrap());
        // Match the old fixture's fixed planning table, without a Serve process.
        let e = Engine::new(repo.path.clone(), steps::planning());
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        std::fs::write(
            repo.join(".adlc/config.json"),
            json!({"models":v["models"]}).to_string(),
        )
        .unwrap();
        let mut request = json!({"request":"Synthetic change","capabilities":{"modelPerDispatch":v["modelPerDispatch"]}});
        if let Some(harness) = v.get("harness") {
            request["harness"] = harness.clone();
        }
        for (field, value) in v["start"].as_object().into_iter().flatten() {
            request[field] = value.clone();
        }
        let reply = ask(&e, "s-1", "start", request);
        if let Some(code) = v.get("refusal") {
            assert_eq!(reply["refusal"]["code"], *code, "{v}: {reply}");
            continue;
        }
        assert_eq!(reply["ok"], true, "{v}: {reply}");
        let reply = match v.get("question") {
            None => reply,
            Some(asked) => {
                let id = reply["questions"][0]["id"].clone();
                let answered = ask(
                    &e,
                    "s-1",
                    "answer",
                    json!({"question":id,"text":asked["answer"]}),
                );
                assert_eq!(answered["ok"], true, "{v}: {answered}");
                ask(&e, "s-1", "next", json!({}))
            }
        };
        let dispatch = &reply["dispatch"];
        let expected = &v["expect"];
        for field in ["gatewayModel", "role", "model", "agent", "effort", "title"] {
            assert!(
                dispatch.get(field).is_some(),
                "{v}: missing {field}: {reply}"
            );
            assert_eq!(dispatch[field], expected[field], "{v}: {field}: {reply}");
        }
        assert_eq!(
            dispatch["brief"]
                .as_str()
                .unwrap()
                .starts_with("Act as the planner for this run. "),
            expected["rolePrompt"].as_bool().unwrap(),
            "{v}: {reply}"
        );
        let unmapped = dispatch["unmapped"].as_array();
        let fields: Vec<_> = unmapped
            .into_iter()
            .flatten()
            .map(|entry| {
                for field in ["reason", "next"] {
                    assert!(
                        !entry[field].as_str().unwrap().trim().is_empty(),
                        "{v}: {reply}"
                    );
                }
                entry["field"].clone()
            })
            .collect();
        assert_eq!(json!(fields), expected["unmappedFields"], "{v}: {reply}");
        if let Some(text) = expected["modelReasonContains"].as_str() {
            let entry = unmapped
                .into_iter()
                .flatten()
                .find(|entry| entry["field"] == "model")
                .unwrap_or_else(|| panic!("{v}: no model entry: {reply}"));
            assert!(
                entry["reason"].as_str().unwrap().contains(text),
                "{v}: {reply}"
            );
        }
        if fields.is_empty() {
            assert!(dispatch["unmapped"].is_null(), "{v}: {reply}");
        }
    }
}

#[test]
fn serve_adapter_vectors_pass() {
    let base = adlc_conformance::target_scratch!("serve-vectors");
    core::run_serve_vectors(Path::new(BIN), &base);
}

#[test]
fn serve_undo_conformance() {
    for id in [
        "serve.undo-direct",
        "serve.undo-before-start",
        "serve.undo-ambiguous",
        "serve.undo-invalid",
    ] {
        let base = adlc_conformance::target_scratch!("serve-undo");
        core::run_serve_vector(Path::new(BIN), &base, id);
    }
}

#[test]
fn serve_turn_identity_conformance() {
    let base = adlc_conformance::target_scratch!("serve-turn-identity");
    core::run_serve_vector(
        Path::new(BIN),
        &base,
        "serve.turn-ended-deduplicates-identities",
    );
}
#[test]
fn command_text_with_arguments_starts_a_run() {
    let (repo, e) = engine();
    let text = "Keep  two spaces\nand a newline";
    let r = ask(&e, "s-1", "command", json!({"arguments": text}));
    assert_eq!(r["ok"], true, "{r}");
    let text_out = r["text"].as_str().unwrap();
    // The request, unchanged, then one call line: no settings list and no context hint.
    assert_eq!(
        text_out,
        format!("{text}\n\nCall adlc_next with action start and the request above."),
        "{r}"
    );
    assert_eq!(adlc_core::engine::adapter::command_text(text), text_out);
    for command in ["settings", "bug-report"] {
        let reply = ask(&e, "s-1", "command", json!({"arguments":command}));
        let text = reply["text"].as_str().unwrap();
        assert!(
            if command == "settings" {
                text.contains("adlc-next-user-config") && !text.contains("\"select\"")
            } else {
                text == "Load the adlc-next-report-issue skill and follow it. Do not start a run."
            },
            "{reply}"
        );
        if command == "bug-report" {
            assert!(reply.get("request").is_none(), "{reply}");
            assert!(!repo.join(".git/adlc-next/runs").exists());
        }
    }
}
#[test]
fn command_text_without_arguments_resumes() {
    let (_repo, e) = engine();
    let r = ask(&e, "s-1", "command", json!({}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(r["text"].as_str().unwrap().contains("next"));
}
/// One counted try at `plan`. The first plan refusal has only new problems,
/// so it adds no try; the repeat counts.
fn counted_plan_refusal(e: &Engine) -> Value {
    let free = ask(e, "s-1", "done", json!({}));
    support::model::assert_refusal(&free, "not-ready");
    let refused = ask(e, "s-1", "done", json!({}));
    support::model::assert_refusal(&refused, "not-ready");
    assert_eq!(refused["refusal"], free["refusal"]);
    refused
}
fn nudge_state(repo: &Path, run: &Value) -> (std::path::PathBuf, adlc_core::state::RunState) {
    let repo = adlc_core::git::discover(repo).unwrap();
    let run = run["run"].as_str().unwrap();
    let dir = adlc_core::state::run_dir(&repo.common_dir, run);
    let state = adlc_core::state::load(&repo.common_dir, run).unwrap();
    (dir, state)
}

fn spend_nudges(e: &Engine) {
    for _ in 0..3 {
        let reply = turn(e, "s-1");
        assert!(
            reply["nudge"]
                .as_str()
                .is_some_and(|n| n.contains("`plan`")),
            "{reply}"
        );
    }
}

#[test]
fn nudge_handover_opens_and_retries() {
    run_named_rows(&[
        (
            "plan handover after three reminders",
            nudge_handover_opens_once_after_three_reminders,
        ),
        (
            "two reminders in a row drop the second status line",
            two_reminders_in_a_row_drop_the_second_status_line,
        ),
        (
            "retry clears spent nudges independently",
            nudge_handover_retry_clears_spent_nudges_independently,
        ),
        (
            "stops after three nudges per step",
            turn_ended_stops_after_three_nudges_per_step,
        ),
        (
            "keeps count after uncommitted changes",
            turn_ended_keeps_count_after_uncommitted_changes,
        ),
        (
            "handover names a done refused before a try",
            handover_names_a_done_refused_before_a_try,
        ),
    ]);
}

#[test]
fn nudge_handover_exclusions_and_route_changes() {
    run_named_rows(&[
        (
            "changed route nudges once without spending",
            changed_route_turn_end_nudges_once_without_spending_or_handover,
        ),
        (
            "pending confirmation holds the handover",
            nudge_handover_and_a_pending_confirmation,
        ),
        (
            "waits for running planner",
            nudge_handover_waits_for_running_planner,
        ),
        (
            "excludes scheduled wake and opens for a builder",
            nudge_handover_excludes_scheduled_wake_and_opens_for_a_builder,
        ),
        ("excludes eval run", nudge_handover_excludes_eval_run),
        (
            "review-like handover opens after bounded silent turns",
            review_like_handover_opens_after_bounded_silent_turns,
        ),
    ]);
}

#[test]
fn turn_ended_identity_and_session() {
    run_named_rows(&[
        (
            "counts each identity once",
            turn_ended_counts_each_identity_once,
        ),
        (
            "wake does not consume an identity",
            turn_ended_wake_does_not_consume_an_identity,
        ),
        ("nudges only the owner", turn_ended_nudges_only_the_owner),
        (
            "after resume nudges the new session",
            turn_ended_after_resume_nudges_the_new_session,
        ),
        (
            "outside a repository is silent",
            turn_ended_outside_a_repository_is_silent,
        ),
    ]);
}

#[test]
fn turn_ended_recovers_a_pending_nudge() {
    run_named_rows(&[
        (
            "retries a nudge after a log failure",
            turn_ended_retries_a_nudge_after_a_log_failure,
        ),
        (
            "keeps a pending nudge until an incomplete log is repaired",
            turn_ended_keeps_a_pending_nudge_until_an_incomplete_log_is_repaired,
        ),
        (
            "redacts a reported model base",
            pending_turn_redacts_a_reported_model_base,
        ),
        (
            "does not replay a stale nudge after a later turn",
            turn_ended_does_not_replay_a_stale_nudge_after_a_later_turn,
        ),
        (
            "recovers an already logged reply without logging it twice",
            turn_ended_recovers_an_already_logged_reply_without_logging_it_twice,
        ),
    ]);
}

#[test]
fn turn_ended_counts_tries_and_progress() {
    run_named_rows(&[
        (
            "ended turns after one counted refusal add no try",
            ended_turns_after_one_counted_refusal_add_no_try,
        ),
        (
            "idle turns after progress use the new checkout as baseline",
            idle_turns_after_progress_use_the_new_checkout_as_baseline,
        ),
        (
            "progress after a refusal does not spend a try",
            progress_after_a_refusal_does_not_spend_a_try,
        ),
        (
            "approval refresh keeps the handover until the owner answers",
            approval_refresh_keeps_the_handover_until_the_owner_answers,
        ),
        (
            "nudges again after progress",
            turn_ended_nudges_again_after_progress,
        ),
        (
            "blocked turn spends no reminder",
            a_blocked_turn_spends_no_reminder,
        ),
        (
            "owner decision holds reminders",
            turn_end_spends_no_reminder_while_the_owner_decides,
        ),
        (
            "quick turn ends wait for the spacing wake",
            quick_turn_ends_wait_for_the_spacing_wake,
        ),
    ]);
}

#[cfg(unix)]
#[test]
fn turn_ended_concurrency_and_notifications() {
    run_named_rows(&[
        (
            "recovers pending notifications",
            turn_ended_recovers_pending_notifications,
        ),
        (
            "does not undo concurrent adoption",
            turn_ended_does_not_undo_concurrent_adoption,
        ),
        (
            "is silent when a discovered run disappears",
            turn_ended_is_silent_when_a_discovered_run_disappears,
        ),
        (
            "notifications ask once and use the harness tool",
            notifications_ask_once_and_use_the_harness_tool,
        ),
    ]);
}

/// Two turn ends in a row with no change in the run: the first reminder is the plain
/// instruction, and the second tells the agent to write no message to the owner.
fn two_reminders_in_a_row_drop_the_second_status_line() {
    let (repo, e) = engine();
    let run = started(&e);
    let first = turn(&e, "s-1");
    let first_nudge = first["nudge"].as_str().unwrap_or_else(|| panic!("{first}"));
    assert!(first_nudge.contains("`plan`"), "{first}");
    assert!(
        !first_nudge
            .to_lowercase()
            .contains("since the last reminder"),
        "{first}"
    );
    let second = turn(&e, "s-1");
    let second_nudge = second["nudge"]
        .as_str()
        .unwrap_or_else(|| panic!("{second}"));
    assert!(second_nudge.contains("`plan`"), "{second}");
    let lower = second_nudge.to_lowercase();
    assert!(
        lower.contains("nothing changed since the last reminder"),
        "{second}"
    );
    assert!(lower.contains("write no message to the owner"), "{second}");
    let (_, state) = nudge_state(&repo, &run);
    assert_eq!(state.nudges.get("plan"), Some(&2));
}

fn nudge_handover_opens_once_after_three_reminders() {
    let (repo, e) = engine();
    let run = started(&e);
    spend_nudges(&e);
    let reply = turn(&e, "s-1");
    assert_eq!(
        reply["nudge"],
        "Call adlc_next with action next to see the owner question `handover-plan`.",
        "{reply}"
    );
    let (_, state) = nudge_state(&repo, &run);
    assert_eq!(state.waiting_for, adlc_core::state::WaitingFor::Owner);
    assert_eq!(state.questions.len(), 1);
    assert_eq!(state.questions[0].id, "handover-plan");
    let run = run["run"].as_str().unwrap();
    assert_eq!(
        state.questions[0].text,
        format!(
            "**ADLC needs your decision.**\n- The agent could not go on without you.\n- Your commits and the run folder stay on the branch.\n**Next:** reply `retry`.\n\n<details>\n<summary>Details</summary>\n\nThe agent ended its turn at step `plan` after 3 reminders without calling done.\n\nReply retry to give the agent 3 more reminders, or stop to end the run. The commits stay on the branch, and `adlc-next resume --run {run}` brings the run back.\n\n</details>"
        )
    );
    assert_eq!(state.questions[0].options, ["retry", "stop"]);
    assert!(state.flail.is_empty());
    assert!(turn(&e, "s-1")["nudge"].is_null());
}

fn changed_route_turn_end_nudges_once_without_spending_or_handover() {
    let (repo, e) = engine();
    let run = started(&e);
    let run_id = run["run"].as_str().unwrap();
    let path = repo.join(format!(".git/adlc-next/runs/{run_id}/state.json"));
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let current = adlc_core::routes::for_run();
    let mut pinned = current.clone();
    pinned.insert(
        "SSL_CERT_DIR".into(),
        synthetic_cert_dir("adlc-test-pinned-bypass"),
    );
    state["routes"] = serde_json::to_value(pinned).unwrap();
    state["routesPending"] = Value::Null;
    state["routeChange"] = Value::Null;
    std::fs::write(&path, state.to_string()).unwrap();
    let refusal = ask(&e, "s-1", "next", json!({}));
    assert_eq!(refusal["refusal"]["code"], "route-changed", "{refusal}");
    assert!(!refusal.to_string().contains("adlc-test-pinned-bypass"));
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(state["routesPending"].is_null(), "{state}");
    assert!(
        state["routeChange"]["changed"]
            .as_array()
            .unwrap()
            .iter()
            // `SSL_CERT_DIR`, or `SSL_CERT_DIR (removed)` where the test process has none.
            .any(|name| name
                .as_str()
                .is_some_and(|name| name.split(' ').next() == Some("SSL_CERT_DIR"))),
        "{state}"
    );
    assert!(!state.to_string().contains("adlc-test-pinned-bypass"));
    state["nudges"]["plan"] = json!(adlc_core::engine::adapter::NUDGE_LIMIT);
    std::fs::write(&path, state.to_string()).unwrap();

    let first = ask(
        &e,
        "s-1",
        "turn-ended",
        json!({"turnId":"route-repin-first"}),
    );
    let nudge = first["nudge"].as_str().unwrap_or_else(|| panic!("{first}"));
    assert!(nudge.contains("SSL_CERT_DIR"), "{first}");
    assert!(nudge.contains("latest `route-changed` refusal"), "{first}");
    assert!(nudge.contains("Do not run commands from it"), "{first}");
    assert!(
        nudge.contains("Wait for the owner to decide and act"),
        "{first}"
    );
    assert!(first.get("dispatch").is_none(), "{first}");

    let duplicate = ask(
        &e,
        "s-1",
        "turn-ended",
        json!({"turnId":"route-repin-first"}),
    );
    assert_eq!(duplicate["duplicate"], true, "{duplicate}");
    assert!(duplicate["nudge"].is_null(), "{duplicate}");
    let later = ask(
        &e,
        "s-1",
        "turn-ended",
        json!({"turnId":"route-repin-later"}),
    );
    assert!(later["nudge"].is_null(), "{later}");
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        state["nudges"]["plan"],
        adlc_core::engine::adapter::NUDGE_LIMIT
    );
    assert_eq!(state["questions"], json!([]));
    assert_eq!(state["waiting_for"], "agent");
    assert_eq!(state["routeChange"]["notified"], true);
    let logged_nudges =
        std::fs::read_to_string(repo.join(format!(".git/adlc-next/runs/{run_id}/log.jsonl")))
            .unwrap()
            .lines()
            .filter(|line| {
                let entry: Value = serde_json::from_str(line).unwrap();
                entry["request"]["op"] == "turn-ended"
                    && entry["reply"]["nudge"]
                        .as_str()
                        .is_some_and(|text| text.contains("SSL_CERT_DIR"))
            })
            .count();
    assert_eq!(logged_nudges, 1);

    let (repo, e) = engine();
    let run = started(&e);
    let run_id = run["run"].as_str().unwrap();
    install_route_change(&repo.path, run_id, true, false);
    let invalid = turn(&e, "s-1");
    assert!(
        invalid["nudge"]
            .as_str()
            .is_some_and(|text| text.contains("The open step is `plan`")),
        "{invalid}"
    );
    let state: Value = serde_json::from_slice(
        &std::fs::read(repo.join(format!(".git/adlc-next/runs/{run_id}/state.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(state["nudges"]["plan"], 1);

    let (repo, e) = engine();
    let run = started(&e);
    let run_id = run["run"].as_str().unwrap();
    install_route_change(&repo.path, run_id, false, true);
    let restored = turn(&e, "s-1");
    assert!(
        restored["nudge"]
            .as_str()
            .is_some_and(|text| text.contains("The open step is `plan`")),
        "{restored}"
    );
    assert!(
        !restored["nudge"]
            .as_str()
            .unwrap()
            .contains("route-changed"),
        "{restored}"
    );
    let state: Value = serde_json::from_slice(
        &std::fs::read(repo.join(format!(".git/adlc-next/runs/{run_id}/state.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(state["nudges"]["plan"], 1);
    assert!(
        !state["routeChange"]["notified"].as_bool().unwrap(),
        "{state}"
    );
    let resumed = ask(&e, "s-1", "next", json!({}));
    assert_eq!(resumed["ok"], true, "{resumed}");
    let state: Value = serde_json::from_slice(
        &std::fs::read(repo.join(format!(".git/adlc-next/runs/{run_id}/state.json"))).unwrap(),
    )
    .unwrap();
    assert!(state.get("routeChange").is_none(), "{state}");

    let (repo, e) = engine();
    let run = started(&e);
    let run_id = run["run"].as_str().unwrap();
    install_route_change(&repo.path, run_id, false, false);
    let path = repo.join(format!(".git/adlc-next/runs/{run_id}/state.json"));
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    state["waiting_for"] = json!("owner");
    state["questions"] = json!([{"id":"D1","text":"Which format?","options":["CSV","TSV"]}]);
    std::fs::write(&path, state.to_string()).unwrap();
    let owner_question = turn(&e, "s-1");
    assert!(
        owner_question["nudge"]
            .as_str()
            .is_some_and(|text| text.contains("latest `route-changed` refusal")),
        "{owner_question}"
    );
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["waiting_for"], "owner");
    assert_eq!(state["questions"][0]["id"], "D1");
    assert_eq!(turn(&e, "s-1")["nudge"], Value::Null);
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["questions"][0]["id"], "D1");
}

fn nudge_handover_retry_clears_spent_nudges_independently() {
    let (repo, e) = engine();
    let run = started(&e);
    counted_plan_refusal(&e);
    for _ in 1..3 {
        let refused = ask(&e, "s-1", "done", json!({}));
        support::model::assert_refusal(&refused, "not-ready");
    }
    let (dir, mut state) = nudge_state(&repo, &run);
    assert_eq!(state.questions[0].id, "handover-plan");
    state.nudges.insert("plan".into(), 3);
    adlc_core::state::save_atomic(&dir, &state).unwrap();
    let answer = ask(
        &e,
        "s-1",
        "answer",
        json!({"question":"handover-plan","text":"retry"}),
    );
    assert_eq!(answer["ok"], true, "{answer}");
    let (_, state) = nudge_state(&repo, &run);
    assert!(!state.nudges.contains_key("plan"));
    assert!(
        turn(&e, "s-1")["nudge"]
            .as_str()
            .is_some_and(|n| n.contains("`plan`"))
    );
}

fn nudge_expiry_fixture() -> (
    adlc_conformance::fixture::Scratch,
    Engine,
    Value,
    std::path::PathBuf,
) {
    let (repo, e) = engine();
    let run = started(&e);
    spend_nudges(&e);
    let prompt = ask(
        &e,
        "s-1",
        "confirm",
        json!({"kind":"stop","params":{"run":run["run"]},"reason":"Restart the work"}),
    );
    assert_eq!(prompt["ok"], true, "{prompt}");
    let path = repo.join(".git/adlc-next/confirmations/732d31.json");
    (repo, e, run, path)
}

/// A pending stop confirmation holds back the handover while it may still be
/// answered. A superseded, old or far-future record lets it open. The record
/// itself is never changed.
fn nudge_handover_and_a_pending_confirmation() {
    for (row, opens) in [
        ("fresh", false),
        ("counter-missing", false),
        ("missing-yes", false),
        ("invalid-time", false),
        ("invalid-json", false),
        ("superseded", true),
        ("old", true),
        ("far-future", true),
    ] {
        let (repo, e, run, path) = nudge_expiry_fixture();
        let counter = path.with_file_name("732d31.json.generation");
        let mut pending: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        match row {
            "fresh" => {}
            "counter-missing" => std::fs::remove_file(&counter).unwrap(),
            "superseded" => {
                // A newer request advanced the counter, then failed before it saved its record.
                let newer = pending["generation"].as_u64().unwrap() + 1;
                std::fs::write(&counter, format!("{newer}\n")).unwrap();
            }
            "invalid-json" => std::fs::write(&path, "not json").unwrap(),
            _ => {
                pending["time"] = match row {
                    "far-future" => json!(now + 360_000),
                    "invalid-time" => json!("old"),
                    _ => json!(0),
                };
                if row == "missing-yes" {
                    pending.as_object_mut().unwrap().remove("yes");
                }
                std::fs::write(&path, pending.to_string()).unwrap();
            }
        }
        let record = std::fs::read(&path).unwrap();
        let reply = turn(&e, "s-1");
        let (_, state) = nudge_state(&repo, &run);
        if opens {
            assert_eq!(
                reply["nudge"],
                "Call adlc_next with action next to see the owner question `handover-plan`.",
                "{row}: {reply}"
            );
            assert_eq!(
                state.waiting_for,
                adlc_core::state::WaitingFor::Owner,
                "{row}"
            );
            assert_eq!(state.questions[0].id, "handover-plan", "{row}");
        } else {
            assert!(reply["nudge"].is_null(), "{row}: {reply}");
            assert_eq!(
                state.waiting_for,
                adlc_core::state::WaitingFor::Agent,
                "{row}"
            );
            assert!(state.questions.is_empty(), "{row}");
        }
        assert_eq!(std::fs::read(&path).unwrap(), record, "{row}");
    }
}

fn nudge_handover_waits_for_running_planner() {
    let (repo, e) = engine();
    let run = started(&e);
    spend_nudges(&e);
    let child = ask(
        &e,
        "child",
        "tool-before",
        json!({"parentSession":"s-1","tool":"read","args":{"filePath":"note.txt"}}),
    );
    assert_eq!(child["decision"], "allow", "{child}");
    let (dir, _) = nudge_state(&repo, &run);
    let before: Value =
        serde_json::from_slice(&std::fs::read(dir.join("dispatch.json")).unwrap()).unwrap();
    assert_eq!(before["child"], "child", "{before}");
    assert!(before["startedAt"].is_number(), "{before}");
    let reply = turn(&e, "s-1");
    assert!(reply["nudge"].is_null(), "{reply}");
    // The record's expiry wakes the holder.
    assert!(reply["wakeAfterMs"].is_u64(), "{reply}");
    assert!(dir.join("dispatch.json").exists());
    let (_, state) = nudge_state(&repo, &run);
    assert!(state.questions.is_empty());
}

fn nudge_handover_excludes_scheduled_wake_and_opens_for_a_builder() {
    let (repo, e) = engine();
    let run = started(&e);
    spend_nudges(&e);
    assert!(ask(&e, "s-1", "turn-ended", json!({"wake":true}))["nudge"].is_null());
    let (_, state) = nudge_state(&repo, &run);
    assert!(state.questions.is_empty());

    let repo = scratch_repo("nudge-builder");
    let table = steps::StepTable::new(vec![steps::Step {
        id: "build",
        instruction: "Build.",
        may_write: &["**"],
        why: "Synthetic builder.",
        check: |_| steps::Outcome::Continue,
        dispatch: Some(|_| {
            Some(steps::Dispatch {
                role: "builder".into(),
                model: None,
                effort: None,
                brief: "Build the change.",
                input: None,
            })
        }),
    }])
    .unwrap();
    let e = Engine::new(repo.path.clone(), table);
    let run = started(&e);
    for _ in 0..3 {
        assert!(turn(&e, "s-1")["nudge"].is_string());
    }
    let child = ask(
        &e,
        "child",
        "tool-before",
        json!({"parentSession":"s-1","tool":"read","args":{"filePath":"note.txt"}}),
    );
    assert_eq!(child["decision"], "allow", "{child}");
    let adopted = ask(&e, "child", "next", json!({}));
    assert_eq!(adopted["ok"], true, "{adopted}");
    let (_, state) = nudge_state(&repo, &run);
    assert_eq!(state.session, "child");
    assert_eq!(state.builder.as_deref(), Some("child"));
    // The builder's spent-nudge turn end gets a round after planning.
    assert!(
        turn(&e, "child")["nudge"]
            .as_str()
            .unwrap()
            .contains("ADLC gave the agent 3 more reminders")
    );
    let (_, state) = nudge_state(&repo, &run);
    assert_eq!(state.waiting_for, adlc_core::state::WaitingFor::Agent);
    assert!(state.questions.is_empty(), "{:?}", state.questions);
    assert!(state.flail.is_empty(), "no try");
}

fn nudge_handover_excludes_eval_run() {
    let repo = scratch_repo("nudge-eval");
    let folder = adlc_conformance::target_scratch!("nudge-eval-config");
    let path = folder.join("config.json");
    std::fs::write(&path, json!({"schema":"adlc.eval/1"}).to_string()).unwrap();
    let mode = adlc_core::eval::EvalMode::load(&repo, &path).unwrap();
    let e = Engine::new(repo.path.clone(), steps::builtin()).with_eval(Some(mode));
    let run = started(&e);
    spend_nudges(&e);
    assert!(turn(&e, "s-1")["nudge"].is_null());
    let (_, state) = nudge_state(&repo, &run);
    assert!(state.eval);
    assert!(state.questions.is_empty());
}

fn review_like_handover_opens_after_bounded_silent_turns() {
    use adlc_core::engine::adapter::{NUDGE_LIMIT, REVIEW_TURN_LIMIT};
    for id in ["review", "second-opinion"] {
        let repo = scratch_repo("nudge-review");
        let table = steps::StepTable::new(vec![steps::Step {
            id,
            instruction: "Review.",
            may_write: &[],
            why: "Synthetic review.",
            check: |_| steps::Outcome::Continue,
            dispatch: None,
        }])
        .unwrap();
        let e = Engine::new(repo.path.clone(), table);
        let run = started(&e);
        for _ in 0..NUDGE_LIMIT {
            assert!(turn(&e, "s-1")["nudge"].is_string());
        }
        for count in 1..=REVIEW_TURN_LIMIT {
            assert!(turn(&e, "s-1")["nudge"].is_null(), "{id}");
            let (_, state) = nudge_state(&repo, &run);
            assert!(state.questions.is_empty(), "{id}");
            assert_eq!(state.nudges.get(id), Some(&(NUDGE_LIMIT + count)), "{id}");
        }
        // A scheduled wake neither counts nor opens it.
        assert!(ask(&e, "s-1", "turn-ended", json!({"wake":true}))["nudge"].is_null());
        let (_, state) = nudge_state(&repo, &run);
        assert!(state.questions.is_empty(), "{id}");
        let reply = turn(&e, "s-1");
        assert_eq!(
            reply["nudge"],
            format!("Call adlc_next with action next to see the owner question `handover-{id}`."),
            "{id}: {reply}"
        );
        let (_, state) = nudge_state(&repo, &run);
        assert_eq!(
            state.waiting_for,
            adlc_core::state::WaitingFor::Owner,
            "{id}"
        );
        assert_eq!(state.questions.len(), 1, "{id}");
        let text = state.questions[0].text.as_str();
        assert!(
            text.starts_with("**ADLC needs your decision about a silent agent.**"),
            "{id}: {text}"
        );
        assert!(
            text.contains(&format!(
                "The agent ended 14 turns at step `{id}` without progress. A verifier may still be running.\n\nReply retry to give the agent 3 more reminders, or stop to end the run."
            )),
            "{id}: {text}"
        );
        assert!(
            !text
                .split("<details>")
                .next()
                .unwrap()
                .contains("Reply with one choice"),
            "{id}: {text}"
        );
        assert_eq!(state.questions[0].options, ["retry", "stop"], "{id}");
        assert!(state.flail.is_empty(), "{id}: no try");
        assert!(turn(&e, "s-1")["nudge"].is_null(), "{id}: no repeat");
        let answer = ask(
            &e,
            "s-1",
            "answer",
            json!({"question":format!("handover-{id}"),"text":"retry"}),
        );
        assert_eq!(answer["ok"], true, "{answer}");
        let (_, state) = nudge_state(&repo, &run);
        assert!(
            !state.nudges.contains_key(id),
            "{id}: retry starts a new count"
        );
        assert!(turn(&e, "s-1")["nudge"].is_string(), "{id}");
    }
}

fn turn_ended_counts_each_identity_once() {
    let (repo, e) = engine();
    let run = started(&e);
    let report = |id| ask(&e, "s-1", "turn-ended", json!({"turnId":id}));
    assert!(report("event-a")["nudge"].is_string());
    for _ in 0..3 {
        let duplicate = report("event-a");
        assert_eq!(duplicate["nudge"], Value::Null);
        assert_eq!(duplicate["duplicate"], true);
    }
    assert_eq!(nudge_state(&repo, &run).1.nudges.get("plan"), Some(&1));
    // A request between the turn ends: the next reminder is not a quick repeat.
    ask(&e, "s-1", "next", json!({}));
    assert!(report("event-b")["nudge"].is_string());
    assert!(report("event-a")["nudge"].is_null());
    let state = nudge_state(&repo, &run).1;
    assert_eq!(state.nudges.get("plan"), Some(&2));
    assert!(state.questions.is_empty());
}

fn turn_ended_retries_a_nudge_after_a_log_failure() {
    let (repo, e) = engine();
    let run = started(&e);
    let (dir, _) = nudge_state(&repo, &run);
    let log = dir.join("log.jsonl");
    let backup = dir.join("log.backup");
    std::fs::rename(&log, &backup).unwrap();
    std::fs::create_dir(&log).unwrap();
    let first = ask(&e, "s-1", "turn-ended", json!({"turnId":"event-a"}));
    assert_eq!(first["ok"], false, "{first}");
    assert_eq!(nudge_state(&repo, &run).1.nudges.get("plan"), Some(&1));
    std::fs::remove_dir(&log).unwrap();
    std::fs::rename(&backup, &log).unwrap();
    let restarted = Engine::new(repo.path.clone(), steps::builtin());
    let retry = ask(&restarted, "s-1", "turn-ended", json!({"turnId":"event-a"}));
    assert!(retry["nudge"].is_string(), "{retry}");
    let duplicate = ask(&restarted, "s-1", "turn-ended", json!({"turnId":"event-a"}));
    assert_eq!(duplicate["duplicate"], true, "{duplicate}");
    assert!(duplicate["nudge"].is_null(), "{duplicate}");
    assert_eq!(nudge_state(&repo, &run).1.nudges.get("plan"), Some(&1));
    let text = std::fs::read_to_string(log).unwrap();
    let logged: Vec<Value> = text
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|line| line["request"]["turnId"] == "event-a")
        .collect();
    assert_eq!(logged.len(), 2);
    assert_eq!(logged[0]["event"], "turn-nudge-saved");
    assert_eq!(logged[1]["event"], "turn-nudge-recovered");
    assert_eq!(logged[1]["reply"]["nudge"], retry["nudge"]);
}

/// A pending notification of an ended turn is recovered, through the harness and on the
/// desktop. A waiting run carries no notification; a stop in the same turn would.
#[cfg(unix)]
fn turn_ended_recovers_pending_notifications() {
    for (channel, harness) in [("harness", true), ("desktop", false)] {
        eprintln!("notification channel: {channel}");
        pending_turn_notification(harness);
    }
}

#[cfg(unix)]
fn pending_turn_notification(harness: bool) {
    use crate::notifier::{Stub, events};
    use std::io::Write;
    use support::model::{Call, Model};

    for scenario in ["missing", "logged", "stale", "failed-send"] {
        if harness && scenario == "failed-send" {
            continue;
        }
        let mut model = Model::builtin(&format!("pending-notify-{harness}-{scenario}"))
            .with_personal_settings();
        let stub = Stub::new(
            &model.repo,
            true,
            if scenario == "failed-send" {
                "exit 1"
            } else {
                ""
            },
        );
        model = model.with_env(vec![(stub.env().0, stub.env().1.into())]);
        let started = model.one(Call::send_with(
            "start",
            json!({"request":"Synthetic change","capabilities":{"notifications":harness}}),
        ));
        assert_eq!(started["ok"], true, "{started}");
        let run = started["run"].as_str().unwrap();
        let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
        for _ in 0..3 {
            assert!(model.one(Call::send("turn-ended"))["nudge"].is_string());
        }
        let log = dir.join("log.jsonl");
        let backup = dir.join("log.backup");
        std::fs::rename(&log, &backup).unwrap();
        std::fs::create_dir(&log).unwrap();
        let failed = model.one(Call::send_with("turn-ended", json!({"turnId":"event-a"})));
        assert_eq!(failed["ok"], false, "{failed}");
        stub.expect(&model.repo, &[]);
        let path = dir.join("state.json");
        let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let mut pending = state["pending_turns"]["s-1"][0].clone();
        assert!(pending["reply"]["nudge"].is_string(), "{pending}");
        assert!(pending["request"]["id"].is_string(), "{pending}");
        // A waiting run does not notify, so the pending turn carries none.
        assert!(pending["notification"].is_null(), "{pending}");
        // A stop in the same turn would carry one; inject it to check recovery delivery.
        let text = "Synthetic change stopped";
        let payload = json!({"title":Stub::title(&model.repo),"text":text});
        pending["notification"] =
            json!({"title":payload["title"],"text":text,"moment":"stopped","harness":harness});
        if harness {
            pending["reply"]["notification"] = payload.clone();
        }
        state["pending_turns"]["s-1"][0] = pending.clone();
        std::fs::remove_dir(&log).unwrap();
        std::fs::rename(&backup, &log).unwrap();
        if scenario == "logged" {
            writeln!(
                std::fs::OpenOptions::new().append(true).open(&log).unwrap(),
                "{}",
                json!({"ts":1,"request":pending["request"],"reply":pending["reply"]})
            )
            .unwrap();
        } else if scenario == "stale" {
            state["turn_epoch"] = json!(state["turn_epoch"].as_u64().unwrap() + 1);
        }
        std::fs::write(&path, state.to_string()).unwrap();
        model.replay(vec![Call::Restart {
            session: "s-1".into(),
        }]);
        let recovered = model.one(Call::send_with("turn-ended", json!({"turnId":"event-a"})));
        if scenario == "stale" {
            assert_eq!(recovered["duplicate"], true, "{recovered}");
            assert!(recovered["nudge"].is_null(), "{recovered}");
            assert!(recovered["notification"].is_null(), "{recovered}");
        } else {
            assert_eq!(recovered["nudge"], pending["reply"]["nudge"], "{recovered}");
            if harness {
                assert_eq!(recovered["notification"], payload, "{recovered}");
            } else {
                assert!(recovered["notification"].is_null(), "{recovered}");
            }
        }
        let duplicate = model.one(Call::send_with("turn-ended", json!({"turnId":"event-a"})));
        assert_eq!(duplicate["duplicate"], true, "{duplicate}");
        assert!(duplicate["nudge"].is_null(), "{duplicate}");
        assert!(duplicate["notification"].is_null(), "{duplicate}");
        if !harness && matches!(scenario, "missing" | "failed-send") {
            stub.expect(&model.repo, &[text]);
            assert_eq!(
                events(model.log(run)),
                vec![("stopped".into(), scenario == "missing")]
            );
        } else {
            stub.expect(&model.repo, &[]);
            if harness && scenario == "missing" {
                assert_eq!(events(model.log(run)), vec![("stopped".into(), true)]);
            } else if scenario != "missing" {
                assert!(events(model.log(run)).is_empty());
            }
        }
    }
}

fn turn_ended_keeps_a_pending_nudge_until_an_incomplete_log_is_repaired() {
    let (repo, e) = engine();
    let run = started(&e);
    let (dir, _) = nudge_state(&repo, &run);
    let log = dir.join("log.jsonl");
    let backup = dir.join("log.backup");
    std::fs::rename(&log, &backup).unwrap();
    std::fs::create_dir(&log).unwrap();
    assert_eq!(
        ask(&e, "s-1", "turn-ended", json!({"turnId":"event-a"}))["ok"],
        false
    );
    std::fs::remove_dir(&log).unwrap();
    std::fs::rename(&backup, &log).unwrap();
    let original = std::fs::read(&log).unwrap();
    let mut broken = original.clone();
    broken.extend_from_slice(b"{\"incomplete\":");
    std::fs::write(&log, broken).unwrap();
    let refused = ask(&e, "s-1", "turn-ended", json!({"turnId":"event-a"}));
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(
        refused["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("restore"),
        "{refused}"
    );
    std::fs::write(&log, original).unwrap();
    let retry = ask(&e, "s-1", "turn-ended", json!({"turnId":"event-a"}));
    assert!(retry["nudge"].is_string(), "{retry}");
    assert_eq!(nudge_state(&repo, &run).1.nudges.get("plan"), Some(&1));
}

fn pending_turn_redacts_a_reported_model_base() {
    let (repo, e) = engine();
    let run = started(&e);
    let (dir, _) = nudge_state(&repo, &run);
    let log = dir.join("log.jsonl");
    let backup = dir.join("log.backup");
    let base = format!(
        "https://example.invalid/{}",
        ["private", "segment"].join("-")
    );
    std::fs::rename(&log, &backup).unwrap();
    std::fs::create_dir(&log).unwrap();
    let first = ask(
        &e,
        "s-1",
        "turn-ended",
        json!({"turnId":"event-a","harness":{"modelBaseURL":base}}),
    );
    assert_eq!(first["ok"], false, "{first}");
    let saved = std::fs::read_to_string(dir.join("state.json")).unwrap();
    assert!(!saved.contains(&base));
    std::fs::remove_dir(&log).unwrap();
    std::fs::rename(&backup, &log).unwrap();
    let retry = ask(&e, "s-1", "turn-ended", json!({"turnId":"event-a"}));
    assert!(retry["nudge"].is_string(), "{retry}");
    assert!(!std::fs::read_to_string(log).unwrap().contains(&base));
}

fn turn_ended_does_not_replay_a_stale_nudge_after_a_later_turn() {
    let (repo, e) = engine();
    let run = started(&e);
    let (dir, _) = nudge_state(&repo, &run);
    let log = dir.join("log.jsonl");
    let backup = dir.join("log.backup");
    std::fs::rename(&log, &backup).unwrap();
    std::fs::create_dir(&log).unwrap();
    let first = ask(&e, "s-1", "turn-ended", json!({"turnId":"event-a"}));
    assert_eq!(first["ok"], false, "{first}");
    std::fs::remove_dir(&log).unwrap();
    std::fs::rename(&backup, &log).unwrap();
    let next = ask(&e, "s-1", "turn-ended", json!({"turnId":"event-b"}));
    assert!(next["nudge"].is_string(), "{next}");
    let stale = ask(&e, "s-1", "turn-ended", json!({"turnId":"event-a"}));
    assert_eq!(stale["duplicate"], true, "{stale}");
    assert!(stale["nudge"].is_null(), "{stale}");
    assert_eq!(nudge_state(&repo, &run).1.nudges.get("plan"), Some(&2));
    let entries: Vec<Value> = std::fs::read_to_string(log)
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry["event"] == "turn-nudge-suppressed"
                && entry["request"]["turnId"] == "event-a")
            .count(),
        1
    );
}

fn turn_ended_recovers_an_already_logged_reply_without_logging_it_twice() {
    let (repo, e) = engine();
    let run = started(&e);
    let first = ask(&e, "s-1", "turn-ended", json!({"turnId":"event-a"}));
    assert!(first["nudge"].is_string(), "{first}");
    let (dir, _) = nudge_state(&repo, &run);
    let log = dir.join("log.jsonl");
    let text = std::fs::read_to_string(&log).unwrap();
    let entry = text
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|line| line["request"]["turnId"] == "event-a")
        .unwrap();
    let path = dir.join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    state["pending_turns"] = json!({"s-1":[{"turnId":"event-a","generation":null,"epoch":state["turn_epoch"],
        "open":state["open"],"waitingFor":state["waiting_for"],"nudges":state["nudges"],
        "flail":state["flail"],"questions":state["questions"],"request":entry["request"],"reply":entry["reply"]}]});
    std::fs::write(&path, state.to_string()).unwrap();
    let recovered = ask(&e, "s-1", "turn-ended", json!({"turnId":"event-a"}));
    assert_eq!(recovered["nudge"], first["nudge"], "{recovered}");
    let after = std::fs::read_to_string(log).unwrap();
    assert!(after.starts_with(&text));
    let added: Vec<Value> = after[text.len()..]
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(added.len(), 1);
    assert_eq!(added[0]["event"], "turn-nudge-recovered");
    assert_eq!(added[0]["reply"]["nudge"], recovered["nudge"]);
    assert_eq!(nudge_state(&repo, &run).1.nudges.get("plan"), Some(&1));
    assert_eq!(
        ask(&e, "s-1", "turn-ended", json!({"turnId":"event-a"}))["duplicate"],
        true
    );
}

fn turn_ended_wake_does_not_consume_an_identity() {
    let (_repo, e) = engine();
    started(&e);
    let wake = ask(
        &e,
        "s-1",
        "turn-ended",
        json!({"wake":true,"turnId":"event-a"}),
    );
    assert!(wake["nudge"].is_null(), "{wake}");
    let turn = ask(&e, "s-1", "turn-ended", json!({"turnId":"event-a"}));
    assert!(turn["nudge"].is_string(), "{turn}");
}

fn turn_ended_nudges_only_the_owner() {
    let (_repo, e) = engine();
    let started = started(&e);
    assert_eq!(started["step"], "plan");
    assert_eq!(turn(&e, "other"), json!({"ok":true,"nudge":null}));
    let r = turn(&e, "s-1");
    assert_eq!(r["ok"], true, "{r}");
    assert!(
        r["nudge"].as_str().is_some_and(|s| s.contains("`plan`")),
        "{r}"
    );
    assert_eq!(turn(&e, "other"), json!({"ok":true,"nudge":null}));
}
fn turn_ended_stops_after_three_nudges_per_step() {
    let (repo, e) = engine();
    std::fs::create_dir(repo.join(".adlc")).unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"test":{"command":"git status --short"}}"#,
    )
    .unwrap();
    support::planning::commit(&repo, ".adlc/config.json");
    let r = started(&e);
    assert_eq!(r["step"], "plan");
    for _ in 0..3 {
        let reply = turn(&e, "s-1");
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(
            reply["nudge"].as_str().unwrap().contains("`plan`"),
            "{reply}"
        );
    }
    let reply = turn(&e, "s-1");
    assert_eq!(
        reply["nudge"],
        "Call adlc_next with action next to see the owner question `handover-plan`.",
        "{reply}"
    );
    assert!(turn(&e, "s-1")["nudge"].is_null());
    let answer = ask(
        &e,
        "s-1",
        "answer",
        json!({"question":"handover-plan","text":"retry"}),
    );
    assert_eq!(answer["ok"], true, "{answer}");
    support::planning::write_plan(&repo, r["run"].as_str().unwrap());
    let first = ask(&e, "s-1", "done", json!({}));
    assert!(
        support::planning::commit_after_refusal(&repo, &first),
        "{first}"
    );
    let advanced = ask(&e, "s-1", "done", json!({}));
    assert_eq!(advanced["ok"], true, "{advanced}");
    assert_eq!(advanced["step"], "questions", "{advanced}");
    assert_eq!(advanced["waitingFor"], "agent", "{advanced}");
    for _ in 0..3 {
        let reply = turn(&e, "s-1");
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(
            reply["nudge"].as_str().unwrap().contains("`questions`"),
            "{reply}"
        );
    }
    let reply = turn(&e, "s-1");
    assert_eq!(
        reply["nudge"],
        "Call adlc_next with action next to see the owner question `handover-questions`.",
        "{reply}"
    );
    assert!(turn(&e, "s-1")["nudge"].is_null());
}
/// A turn end is no `done` try, also after a restarted serve loads the run again. The handover
/// after the spent reminders names reminders, never tries. The agent did call done, so the
/// handover shows the refusal that it got.
fn ended_turns_after_one_counted_refusal_add_no_try() {
    let (repo, e) = engine();
    started(&e);
    let refused = counted_plan_refusal(&e);
    assert_eq!(ask(&e, "s-1", "status", json!({}))["flail"]["count"], 1);
    let e = Engine::new(repo.path.clone(), steps::builtin());
    spend_nudges(&e);
    assert_eq!(ask(&e, "s-1", "status", json!({}))["flail"]["count"], 1);
    let handover = turn(&e, "s-1");
    assert!(
        handover["nudge"]
            .as_str()
            .is_some_and(|text| text.contains("handover-plan")),
        "{handover}"
    );
    let packet = ask(&e, "s-1", "next", json!({}));
    let question = &packet["questions"][0];
    assert_eq!(question["id"], "handover-plan", "{packet}");
    assert_eq!(question["options"], json!(["retry", "stop"]));
    let text = question["text"].as_str().unwrap();
    let chat = text.split("<details>").next().unwrap();
    assert!(
        chat.starts_with("**ADLC needs your decision: the plan fails.**"),
        "{text}"
    );
    assert!(
        text.contains("The agent called done at step `plan` and the core refused it. Then the agent ended its turn 3 times without another try."),
        "{text}"
    );
    assert!(!text.contains("without calling done"), "{text}");
    let message = refused["refusal"]["message"].as_str().unwrap();
    let first = message.lines().next().unwrap();
    assert!(text.contains(first), "{first}\n{text}");
    assert!(!text.contains("tries"), "{text}");
    assert_eq!(ask(&e, "s-1", "status", json!({}))["flail"]["count"], 1);
}

fn turn_after_progress(commit: bool) {
    let (top, e) = engine();
    let path = top.join("draft.md");
    started(&e);
    if !commit {
        std::fs::write(&path, "First draft.\n").unwrap();
    }
    let refused = ask(&e, "s-1", "done", json!({"step":"not-a-step"}));
    support::model::assert_refusal(&refused, "unknown-step");
    let progress = |draft: &str| {
        if commit {
            let output = adlc_conformance::test_env::git()
                .current_dir(&top)
                .args([
                    "commit",
                    "--allow-empty",
                    "--no-gpg-sign",
                    "-m",
                    "Record progress",
                ])
                .output()
                .unwrap();
            assert!(output.status.success(), "{:?}", output);
        } else {
            std::fs::write(&path, draft).unwrap();
        }
    };
    for draft in ["Revised draft.\n", "Final draft.\n"] {
        progress(draft);
        let reply = turn(&e, "s-1");
        assert!(
            reply["nudge"]
                .as_str()
                .is_some_and(|n| n.contains("`plan`")),
            "{reply}"
        );
        let status = ask(&e, "s-1", "status", json!({}));
        assert_eq!(
            status["flail"]["count"], 1,
            "progress spent a try: {status}"
        );
    }
}

/// With the reminders spent, a turn end that sees the checkout change stays silent. The next idle
/// turn end compares with that new checkout and opens the handover. No turn end adds a try.
fn idle_turns_after_progress_use_the_new_checkout_as_baseline() {
    let (top, e) = engine();
    started(&e);
    counted_plan_refusal(&e);
    spend_nudges(&e);
    std::fs::write(top.join("draft.md"), "Draft after refusal.\n").unwrap();
    let e = Engine::new(top.path.clone(), steps::builtin());
    let progress = turn(&e, "s-1");
    assert!(progress["nudge"].is_null(), "{progress}");
    let handover = turn(&e, "s-1");
    assert!(
        handover["nudge"]
            .as_str()
            .is_some_and(|text| text.contains("handover-plan")),
        "{handover}"
    );
    assert_eq!(ask(&e, "s-1", "status", json!({}))["flail"]["count"], 1);
}

/// Progress spends no try: an edited working file, or a new head.
fn progress_after_a_refusal_does_not_spend_a_try() {
    for (progress, commit) in [("edited working file", false), ("new head", true)] {
        eprintln!("progress: {progress}");
        turn_after_progress(commit);
    }
}

fn approval_refresh_keeps_the_handover_until_the_owner_answers() {
    let top = scratch_repo("approval-handover");
    let table = steps::StepTable::new(vec![steps::Step {
        id: "plan-approval",
        instruction: "Get approval.",
        may_write: &[],
        why: "Synthetic approval check.",
        dispatch: None,
        check: |_| steps::Outcome::NotReady {
            message: "The plan cannot be read.".into(),
            next: "Restore the plan.".into(),
        },
    }])
    .unwrap();
    let e = Engine::new(top.path.clone(), table);
    let started = started(&e);
    for _ in 0..3 {
        ask(&e, "s-1", "done", json!({}));
    }
    let packet = ask(&e, "s-1", "next", json!({}));
    assert_eq!(
        packet["questions"][0]["id"], "handover-plan-approval",
        "{packet}"
    );
    let refused = ask(&e, "s-1", "done", json!({}));
    support::model::assert_refusal(&refused, "waiting-for-owner");

    let repo = adlc_core::git::discover(&top).unwrap();
    let run = started["run"].as_str().unwrap();
    let dir = adlc_core::state::run_dir(&repo.common_dir, run);
    let mut state = adlc_core::state::load(&repo.common_dir, run).unwrap();
    // A stored refusal must not survive an answer, even if it was left on disk.
    let fingerprint = adlc_packs::changes::checkout_fingerprint(&top);
    assert!(fingerprint.is_some());
    state.counted_refusal = Some(adlc_core::state::CountedRefusal {
        step: "plan-approval".into(),
        message: "The plan cannot be read.".into(),
        next: "Restore the plan.".into(),
        code: None,
        fingerprint,
        facts: None,
    });
    adlc_core::state::save_atomic(&dir, &state).unwrap();
    let answered = ask(
        &e,
        "s-1",
        "answer",
        json!({"question":"handover-plan-approval","text":"retry"}),
    );
    assert_eq!(answered["ok"], true, "{answered}");
    turn(&e, "s-1");
    assert_eq!(
        ask(&e, "s-1", "status", json!({}))["flail"]["count"],
        0,
        "an answered refusal still counted"
    );
}
fn turn_ended_nudges_again_after_progress() {
    let repo = scratch_repo("adapter-mutation-progress");
    let e = Engine::new(
        repo.path.clone(),
        steps::StepTable::new(vec![steps::Step {
            id: "mutation",
            instruction: "Call done to continue the saved mutation run.",
            may_write: &[],
            why: "Synthetic mutation progress",
            check: |_| steps::Outcome::Progressed {
                message: "Ran 2 of 9 mutants; call done to continue.".into(),
                next: "Call done to continue the saved mutation run.".into(),
            },
            dispatch: None,
        }])
        .unwrap(),
    );
    let run = started(&e);
    for _ in 0..2 {
        for _ in 0..3 {
            let reply = turn(&e, "s-1");
            assert!(
                reply["nudge"]
                    .as_str()
                    .is_some_and(|s| s.contains("`mutation`")),
                "{reply}"
            );
        }
        assert_eq!(nudge_state(&repo, &run).1.nudges.get("mutation"), Some(&3));
        assert!(ask(&e, "s-1", "turn-ended", json!({"wake":true}))["nudge"].is_null());
        assert_eq!(nudge_state(&repo, &run).1.nudges.get("mutation"), Some(&3));
        let refused = ask(&e, "s-1", "done", json!({}));
        support::model::assert_refusal(&refused, "not-ready");
        let status = ask(&e, "s-1", "status", json!({}));
        assert_eq!(status["flail"], json!({"count":0,"limit":3}), "{status}");
        assert_eq!(status["waitingFor"], "agent", "{status}");
    }
    assert!(turn(&e, "s-1")["nudge"].is_string());
}

fn turn_ended_keeps_count_after_uncommitted_changes() {
    let (repo, e) = engine();
    let run = started(&e);
    for _ in 0..3 {
        let reply = turn(&e, "s-1");
        assert!(
            reply["nudge"].as_str().unwrap().contains("`plan`"),
            "{reply}"
        );
    }
    support::planning::write_plan(&repo, run["run"].as_str().unwrap());
    let refused = ask(&e, "s-1", "done", json!({}));
    support::model::assert_refusal(&refused, "uncommitted-changes");
    let reply = turn(&e, "s-1");
    assert_eq!(
        reply["nudge"],
        "Call adlc_next with action next to see the owner question `handover-plan`.",
        "{reply}"
    );
    assert!(turn(&e, "s-1")["nudge"].is_null());
}
fn turn_ended_after_resume_nudges_the_new_session() {
    let (_repo, e) = engine();
    started(&e);
    ask(&e, "s-2", "next", json!({}));
    assert!(turn(&e, "s-1")["nudge"].is_null());
    assert!(turn(&e, "s-2")["nudge"].is_string());
}
#[cfg(unix)]
fn turn_ended_does_not_undo_concurrent_adoption() {
    use adlc_core::{git, state};
    use std::{fs, io::Write, sync::mpsc, thread, time::Duration};

    let (repo, e) = engine();
    let run = started(&e)["run"].as_str().unwrap().to_string();
    let common = git::discover(&repo).unwrap().common_dir;
    let original = state::load(&common, &run).unwrap();
    let original_dir = state::run_dir(&common, &run);
    let other_run = "T-0000000000000000000000000A";
    let (connected, connections) = mpsc::channel();
    let mut locks = Vec::new();
    let mut writers = Vec::new();
    for id in [run.as_str(), other_run] {
        let dir = state::run_dir(&common, id);
        fs::create_dir_all(&dir).unwrap();
        if id != run {
            fs::copy(original_dir.join("signals.json"), dir.join("signals.json")).unwrap();
        }
        locks.push(state::lock(&dir).unwrap());
        let path = dir.join("state.json");
        if path.exists() {
            fs::remove_file(&path).unwrap();
        }
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        let connected = connected.clone();
        let id = id.to_string();
        writers.push(thread::spawn(move || {
            let file = fs::OpenOptions::new().write(true).open(path).unwrap();
            connected.send((id, file)).unwrap();
        }));
    }
    drop(connected);
    let (completed, completion) = mpsc::channel();
    let nudge = thread::spawn(move || completed.send(turn(&e, "s-1")).unwrap());

    // Whichever directory discovery visits first supplies the old state.
    // Opening the second FIFO proves the first state was fully read, without
    // depending on directory order, sleeps, or a race between two saves.
    let (loaded_run, mut first) = connections.recv_timeout(Duration::from_secs(10)).unwrap();
    let mut old = original.clone();
    old.run = loaded_run;
    first.write_all(&serde_json::to_vec(&old).unwrap()).unwrap();
    drop(first);
    let (other_run, mut second) = connections.recv_timeout(Duration::from_secs(10)).unwrap();

    // Model another writer's adoption and progress while it holds the lock.
    let mut adopted = old.clone();
    adopted.session = "s-2".into();
    adopted.include_session(&common, "s-2");
    adopted.open += 1;
    adopted.flail.insert("plan".into(), 1);

    // The other run must not compete for the former owner's lookup.
    let mut unrelated = original;
    unrelated.run = other_run;
    unrelated.session = "unrelated".into();
    unrelated.sessions.clear();
    // The second discovery read is blocked, so install the reload FIFO first.
    let adopted_dir = state::run_dir(&common, &adopted.run);
    let path = adopted_dir.join("state.json");
    fs::remove_file(&path).unwrap();
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    let (opened, opening) = mpsc::channel();
    let reload_writer = thread::spawn(move || {
        let file = fs::OpenOptions::new().write(true).open(path).unwrap();
        opened.send(file).unwrap();
    });
    second
        .write_all(&serde_json::to_vec(&unrelated).unwrap())
        .unwrap();
    drop(second);
    // With the lock, the nudge blocks in `lock` and cannot open the FIFO, so this
    // cannot flake. Without it, a slow machine could miss the read; it never
    // fails a correct build.
    assert!(
        matches!(
            opening.recv_timeout(Duration::from_millis(500)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ),
        "turn-ended read state while the writer held the lock"
    );
    drop(locks);
    let mut reload = opening
        .recv_timeout(Duration::from_secs(10))
        .expect("turn-ended must open the state after the writer releases the run lock");
    reload
        .write_all(&serde_json::to_vec(&adopted).unwrap())
        .unwrap();
    state::save_atomic(&adopted_dir, &adopted).unwrap();
    drop(reload);
    reload_writer.join().unwrap();
    let reply = completion
        .recv_timeout(Duration::from_secs(10))
        .expect("turn-ended must finish after reading the adopted state");
    nudge.join().unwrap();
    for writer in writers {
        writer.join().unwrap();
    }

    let saved = state::load(&common, &adopted.run).unwrap();
    assert_eq!(saved.session, "s-2", "the nudge undid the adoption");
    assert!(saved.sessions.contains("s-1"), "{saved:?}");
    assert!(saved.sessions.contains("s-2"), "{saved:?}");
    assert_eq!(saved, adopted, "the nudge overwrote saved progress");
    assert_eq!(
        reply,
        json!({"ok":true,"nudge":null,"sessionTitle":"P1 · Synthetic change"})
    );
}
/// A turn end is silent when the state or the whole folder of a discovered run disappears.
#[cfg(unix)]
fn turn_ended_is_silent_when_a_discovered_run_disappears() {
    for (removed, remove_folder) in [("state", false), ("folder", true)] {
        eprintln!("removed: {removed}");
        assert_silent_when_discovered_run_disappears(remove_folder);
    }
}

#[cfg(unix)]
fn assert_silent_when_discovered_run_disappears(remove_folder: bool) {
    use adlc_core::{git, state};
    use std::{fs, io::Write, sync::mpsc, thread, time::Duration};

    let (repo, e) = engine();
    let run = started(&e)["run"].as_str().unwrap().to_string();
    let common = git::discover(&repo).unwrap().common_dir;
    let original = state::load(&common, &run).unwrap();
    let (connected, connections) = mpsc::channel();
    let mut writers = Vec::new();
    for id in [run.as_str(), "T-0000000000000000000000000A"] {
        let dir = state::run_dir(&common, id);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        if path.exists() {
            fs::remove_file(&path).unwrap();
        }
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        let connected = connected.clone();
        let id = id.to_string();
        writers.push(thread::spawn(move || {
            let file = fs::OpenOptions::new().write(true).open(path).unwrap();
            connected.send((id, file)).unwrap();
        }));
    }
    drop(connected);
    let (completed, completion) = mpsc::channel();
    let nudge = thread::spawn(move || completed.send(turn(&e, "s-1")).unwrap());
    let (discovered_run, mut first) = connections.recv_timeout(Duration::from_secs(10)).unwrap();
    let mut discovered = original.clone();
    discovered.run = discovered_run.clone();
    first
        .write_all(&serde_json::to_vec(&discovered).unwrap())
        .unwrap();
    drop(first);
    // The second FIFO opens only after discovery has read the first run.
    let (other_run, mut second) = connections.recv_timeout(Duration::from_secs(10)).unwrap();
    let dir = state::run_dir(&common, &discovered_run);
    if remove_folder {
        fs::remove_dir_all(&dir).unwrap();
    } else {
        fs::remove_file(dir.join("state.json")).unwrap();
    }
    let mut unrelated = original;
    unrelated.run = other_run;
    unrelated.session = "unrelated".into();
    unrelated.sessions.clear();
    second
        .write_all(&serde_json::to_vec(&unrelated).unwrap())
        .unwrap();
    drop(second);
    let reply = completion.recv_timeout(Duration::from_secs(10)).unwrap();
    nudge.join().unwrap();
    for writer in writers {
        writer.join().unwrap();
    }
    assert_eq!(reply, json!({"ok":true,"nudge":null}));
    if remove_folder {
        assert!(
            !dir.exists(),
            "turn-ended recreated the vanished run folder"
        );
    } else {
        assert!(!dir.join("state.json").exists());
    }
}
#[test]
fn start_records_capabilities() {
    let (repo, e) = engine();
    let caps = json!({"toolHook":true,"subagents":true,"modelPerDispatch":true,"turnEnded":true,"questions":true,"notifications":false,"commandExpansion":true});
    let r = ask(
        &e,
        "s-1",
        "start",
        json!({"request":"Synthetic change","capabilities":caps}),
    );
    assert_eq!(r["ok"], true, "{r}");
    let path = repo
        .join(".git/adlc-next/runs")
        .join(r["run"].as_str().unwrap())
        .join("state.json");
    let state: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(state["capabilities"], caps);
}
#[test]
fn configured_builder_effort_reaches_the_harness_model_variant() {
    for models in [
        json!({"roles":{"builder":{"model":"acme/builder","effort":"high"}}}),
        json!({"strengths":{"mid":["acme/builder"]},"roles":{"builder":"mid"},"effort":{"mid":"high"}}),
    ] {
        let (repo, _) = engine();
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        std::fs::write(
            repo.join(".adlc/config.json"),
            json!({"models":models}).to_string(),
        )
        .unwrap();
        let e = Engine::new(repo.path.clone(), steps::build_steps());
        let reply = ask(
            &e,
            "s-1",
            "start",
            json!({
                "request":"Synthetic change",
                "capabilities":{"modelPerDispatch":true},
                "harness":{"modelProvider":"bridge","modelNaming":"provider-prefix","agents":["general"],"defaultAgent":"general"}
            }),
        );
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["dispatch"]["role"], "builder", "{reply}");
        assert_eq!(reply["dispatch"]["effort"], "high", "{reply}");
        assert_eq!(reply["dispatch"]["gatewayModel"], "acme/builder");
        assert_eq!(reply["dispatch"]["model"], "bridge/acme/builder#high");
    }
}

#[test]
fn harness_report_maps_start_and_is_replaced_on_next() {
    let (repo, e) = engine();
    let harness = json!({"modelProvider":"bridge","modelNaming":"provider-prefix","agents":["general"],"defaultAgent":"general"});
    let r = ask(
        &e,
        "s-1",
        "start",
        json!({"request":"Synthetic change","capabilities":{"modelPerDispatch":true},"harness":harness}),
    );
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["dispatch"]["agent"], "general", "{r}");
    assert_eq!(
        r["dispatch"]["model"],
        format!("bridge/{}", r["dispatch"]["gatewayModel"].as_str().unwrap()),
        "{r}"
    );
    let replacement =
        json!({"modelNaming":"gateway","agents":["planner"],"defaultAgent":"planner"});
    let next = ask(&e, "s-1", "next", json!({"harness":replacement}));
    assert_eq!(next["dispatch"]["agent"], "planner", "{next}");
    assert_eq!(next["dispatch"]["model"], r["dispatch"]["gatewayModel"]);
    let path = repo
        .join(".git/adlc-next/runs")
        .join(r["run"].as_str().unwrap())
        .join("state.json");
    let saved: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(saved["harness"], replacement);
    assert_eq!(
        ask(&e, "s-1", "next", json!({}))["dispatch"],
        next["dispatch"]
    );
}

#[test]
fn bad_harness_reports_refuse_without_changing_state() {
    for harness in [
        json!(null),
        json!([]),
        json!({"modelNaming":"unknown","agents":[]}),
        json!({"modelNaming":"gateway","agents":[false]}),
        json!({"modelNaming":"gateway","agents":["general"],"defaultAgent":"missing"}),
        json!({"modelNaming":"provider-prefix","modelProvider":" ","agents":[]}),
        json!({"modelNaming":"gateway","agents":[],"typo":true}),
    ] {
        let (repo, e) = engine();
        let refused = ask(
            &e,
            "s-1",
            "start",
            json!({"request":"Synthetic change","harness":harness}),
        );
        support::model::assert_refusal(&refused, "bad-request");
        assert!(
            refused["refusal"]["next"]
                .as_str()
                .unwrap()
                .contains("harness")
        );
        let r = started(&e);
        let path = repo
            .join(".git/adlc-next/runs")
            .join(r["run"].as_str().unwrap())
            .join("state.json");
        let before = std::fs::read(&path).unwrap();
        let refused = ask(&e, "s-2", "next", json!({"harness":harness}));
        support::model::assert_refusal(&refused, "bad-request");
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
}
#[test]
fn start_refuses_unknown_capabilities_and_non_objects() {
    for caps in [
        json!({"toolHook":"yes"}),
        json!({"invented":true}),
        json!([]),
        json!(null),
    ] {
        let (_repo, e) = engine();
        let r = ask(
            &e,
            "s-1",
            "start",
            json!({"request":"x","capabilities":caps}),
        );
        support::model::assert_refusal(&r, "bad-request");
    }
}
fn turn_ended_outside_a_repository_is_silent() {
    // Cargo's target folder is inside the checkout, so it is not outside git.
    let scratch = adlc_conformance::fixture::outside_git_scratch("turn-outside-repository");
    assert!(adlc_core::git::discover(&scratch.path).is_err());
    let e = Engine::new(scratch.path.clone(), steps::builtin());
    assert_eq!(turn(&e, "s-1"), json!({"ok":true,"nudge":null}));
}
#[test]
fn a_fake_trusted_tool_inside_the_checkout_refuses_with_the_fixture_marker() {
    // Cargo's target folder is inside the checkout, where the trusted lookup skips tools.
    let inside = support::scratch_repo("fake-tool-inside");
    for tool in support::TRUSTED_TOOLS {
        let path = inside.join(tool);
        let panic = std::panic::catch_unwind(|| {
            support::write_executable(&path, "#!/bin/sh\nexit 0\n", 0o755);
        })
        .expect_err("a trusted tool inside the checkout must refuse");
        let text = panic.downcast_ref::<String>().unwrap();
        assert!(text.starts_with(adlc_packs::FIXTURE_NOT_RUN), "{text}");
        assert!(text.contains("support::tool_dir()"), "{text}");
        assert!(!path.exists(), "{tool}");
    }
    support::write_executable(&inside.join("make-dirt"), "#!/bin/sh\nexit 0\n", 0o755);
    assert!(inside.join("make-dirt").is_file());
    let tools = support::tool_dir("fake-tool-outside");
    assert_eq!(support::enclosing_checkout(&tools.path), None);
    support::write_executable(&tools.path.join("git"), "#!/bin/sh\nexit 0\n", 0o755);
    assert!(tools.path.join("git").is_file());
}

/// The spent-reminder handover at `plan` tells the owner about a refused `done`, and says that
/// done was never called only when no `done` was refused since the last `retry`. Each row: whether the plan is written but not committed, the refused `done`
/// calls, whether a `retry` came after them, and the expected start of the handover text. After the cause is fixed and the owner replies `retry`, the step goes on.
fn handover_names_a_done_refused_before_a_try() {
    const NONE: &str =
        "The agent ended its turn at step `plan` after 3 reminders without calling done.";
    const COUNTED: &str = "The agent called done at step `plan` and the core refused it.";
    type Row<'a> = (&'a str, bool, &'a [Value], bool, &'a str, &'a str);
    let cases: [Row; 4] = [
        (
            "plan files uncommitted, twice",
            true,
            &[json!({}), json!({})],
            false,
            COUNTED,
            "uncommitted-changes",
        ),
        (
            "unknown step",
            false,
            &[json!({"step":"not-a-step"})],
            false,
            COUNTED,
            "unknown-step",
        ),
        ("no done", false, &[], false, NONE, ""),
        (
            "retry since the refusal",
            true,
            &[json!({})],
            true,
            NONE,
            "uncommitted-changes",
        ),
    ];
    for (name, planned, calls, retried, intro, code) in cases {
        let (repo, e) = engine();
        let run = started(&e);
        let id = run["run"].as_str().unwrap();
        if planned {
            support::planning::write_plan(&repo, id);
        }
        let mut message = String::new();
        for call in calls {
            let refused = ask(&e, "s-1", "done", call.clone());
            support::model::assert_refusal(&refused, code);
            message = refused["refusal"]["message"].as_str().unwrap().to_owned();
        }
        if retried {
            spend_nudges(&e);
            assert!(
                turn(&e, "s-1")["nudge"]
                    .to_string()
                    .contains("handover-plan")
            );
            let answer = ask(
                &e,
                "s-1",
                "answer",
                json!({"question":"handover-plan","text":"retry"}),
            );
            assert_eq!(answer["ok"], true, "{name}: {answer}");
        }
        spend_nudges(&e);
        let handover = turn(&e, "s-1");
        assert!(
            handover["nudge"].to_string().contains("handover-plan"),
            "{name}: {handover}"
        );
        let (_, state) = nudge_state(&repo, &run);
        let text = &state.questions[0].text;
        let chat = text.split("<details>").next().unwrap();
        assert!(
            chat.starts_with("**ADLC needs your decision"),
            "{name}: {text}"
        );
        assert!(text.contains(intro), "{name}: {text}");
        if intro != NONE {
            assert!(
                text.contains(message.lines().next().unwrap()),
                "{name}: {message}\n{text}"
            );
            assert!(!text.contains("without calling done"), "{name}: {text}");
        }
        assert_eq!(state.questions[0].options, ["retry", "stop"], "{name}");
        let answer = ask(
            &e,
            "s-1",
            "answer",
            json!({"question":"handover-plan","text":"retry"}),
        );
        assert_eq!(answer["ok"], true, "{name}: {answer}");
        support::planning::write_plan(&repo, id);
        let first = ask(&e, "s-1", "done", json!({}));
        assert!(
            support::planning::commit_after_refusal(&repo, &first),
            "{name}: {first}"
        );
        let advanced = ask(&e, "s-1", "done", json!({}));
        assert_eq!(advanced["ok"], true, "{name}: {advanced}");
        assert!(
            !advanced["questions"].to_string().contains("handover-plan"),
            "{name}: {advanced}"
        );
    }
}

fn append_log(repo: &Path, run: &Value, line: Value) {
    use std::io::Write;
    let run = run["run"].as_str().unwrap();
    let path = repo.join(format!(".git/adlc-next/runs/{run}/log.jsonl"));
    let mut log = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    writeln!(log, "{line}").unwrap();
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// A turn end spends no reminder when, since the last reminder, the core refused one of the
/// agent's calls or one of them missed the adapter's reply limit. A refused `done` keeps its own
/// try count, so it spends reminders as before.
fn a_blocked_turn_spends_no_reminder() {
    let limit = adlc_core::engine::adapter::NUDGE_LIMIT;
    // (row, the call that the agent made before each turn end, reminders spent)
    let rows = [
        (
            "next-missed-limit",
            json!({"op":"next","ms":15_000,"ok":true}),
            0,
        ),
        (
            "next-refused",
            json!({"op":"next","ms":40,"ok":false,"cause":"run-busy"}),
            0,
        ),
        ("quick-next", json!({"op":"next","ms":40,"ok":true}), limit),
        (
            "done-refused",
            json!({"op":"done","ms":40,"ok":false,"cause":"not-ready"}),
            limit,
        ),
    ];
    for (row, call, spent) in rows {
        let (repo, e) = engine();
        let run = started(&e);
        for n in 0..limit {
            let mut line = json!({"ts":now_ms(),"request":{"op":call["op"],"session":"s-1"},
                "reply":{"ok":call["ok"]},"ms":call["ms"]});
            if let Some(cause) = call.get("cause") {
                line["cause"] = cause.clone();
            }
            append_log(&repo, &run, line);
            let reply = turn(&e, "s-1");
            assert!(
                reply["nudge"]
                    .as_str()
                    .is_some_and(|n| n.contains("`plan`")),
                "{row} {n}: {reply}"
            );
        }
        let (_, state) = nudge_state(&repo, &run);
        assert_eq!(
            state.nudges.get("plan").copied().unwrap_or_default(),
            spent,
            "{row}"
        );
    }
}

/// While the owner has a decision open, a turn end spends no reminder: a pending confirmation,
/// a refusal that waits for the owner, or a `done` of this session that a cancel ended. The
/// hold lasts `DECISION_HOLD_MS`: its wake is the turn end, and the normal reminder follows.
/// The reminders also come back when the owner or the agent acts. A `next` only reads an
/// owner refusal, so it does not close it.
fn turn_end_spends_no_reminder_while_the_owner_decides() {
    use adlc_core::engine::adapter::DECISION_HOLD_MS;
    let hold = DECISION_HOLD_MS + 1_000;
    for row in [
        "confirmation",
        "owner-refusal",
        "cancelled-done",
        "owner-refusal-then-next",
        "cancelled-done-then-next",
        "cancelled-done-of-another-session",
    ] {
        let (repo, e) = engine();
        let run = started(&e);
        let (dir, _) = nudge_state(&repo, &run);
        let run_id = run["run"].as_str().unwrap();
        // Writes the decision, `ago` ms old.
        let decide = |ago: u64| match row {
            "confirmation" => {
                let folder = repo.join(".git/adlc-next/confirmations");
                for entry in std::fs::read_dir(&folder).unwrap().flatten() {
                    let path = entry.path();
                    if path.extension().is_some_and(|ext| ext == "json") {
                        let mut record: Value =
                            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                        record["time"] = json!(now_ms() - ago);
                        std::fs::write(&path, record.to_string()).unwrap();
                    }
                }
            }
            "owner-refusal" | "owner-refusal-then-next" => append_log(
                &repo,
                &run,
                json!({"ts":now_ms() - ago,"request":{"op":"rebase","session":"s-1"},"reply":{"ok":false},"cause":"rebase-too-late"}),
            ),
            _ => {
                // The run's log is older than the cancel, as in a real run.
                let log = dir.join("log.jsonl");
                let older: Vec<String> = std::fs::read_to_string(&log)
                    .unwrap()
                    .lines()
                    .map(|line| {
                        let mut line: Value = serde_json::from_str(line).unwrap();
                        if let Some(ts) = line["ts"].as_u64() {
                            line["ts"] = json!(ts.saturating_sub(ago + 1_000));
                        }
                        line.to_string()
                    })
                    .collect();
                std::fs::write(&log, older.join("\n") + "\n").unwrap();
                std::fs::write(
                    dir.join("done-interrupted.json"),
                    json!({"step":"plan","pid":1,"startedAt":1,"cancelledAt":now_ms() - ago,
                        "session":if row.ends_with("another-session") { "builder" } else { "s-1" }})
                    .to_string(),
                )
                .unwrap()
            }
        };
        if row == "confirmation" {
            let prompt = ask(
                &e,
                "s-1",
                "confirm",
                json!({"kind":"stop","params":{"run":run_id},"reason":"Restart the work"}),
            );
            assert_eq!(prompt["ok"], true, "{prompt}");
        }
        decide(0);
        if row.ends_with("another-session") {
            assert!(turn(&e, "s-1")["nudge"].is_string(), "{row}");
            continue;
        }
        for n in 0..=adlc_core::engine::adapter::NUDGE_LIMIT {
            let reply = ask(&e, "s-1", "turn-ended", json!({"turnId":format!("t-{n}")}));
            assert!(reply["nudge"].is_null(), "{row}: {reply}");
            let wait = reply["wakeAfterMs"].as_u64().unwrap_or_default();
            assert!(wait > hold - 5_000 && wait <= hold, "{row}: {reply}");
            assert!(reply.get("wakeKind").is_none(), "{row}: {reply}");
        }
        let (_, state) = nudge_state(&repo, &run);
        assert!(!state.nudges.contains_key("plan"), "{row}");
        assert!(state.questions.is_empty(), "{row}");
        if row.ends_with("then-next") {
            // `next` acts after a cancel, but only reads an owner refusal: that stays open.
            assert_eq!(ask(&e, "s-1", "next", json!({}))["ok"], true, "{row}");
            let after = turn(&e, "s-1");
            assert_eq!(
                after["nudge"].is_string(),
                row.starts_with("cancelled"),
                "{row}: {after}"
            );
            continue;
        }
        // The hold ends while the decision is still open: the wake is the turn end.
        let silent = ask(&e, "s-1", "turn-ended", json!({"turnId":"t-hold"}));
        assert!(silent["nudge"].is_null(), "{row}: {silent}");
        decide(DECISION_HOLD_MS + 1);
        let wake = ask(
            &e,
            "s-1",
            "turn-ended",
            json!({"turnId":"t-hold","wake":true,"wakeGeneration":silent["wakeGeneration"]}),
        );
        assert!(
            wake["nudge"].as_str().is_some_and(|n| n.contains("`plan`")),
            "{row}: {wake}"
        );
        let (_, state) = nudge_state(&repo, &run);
        assert_eq!(state.nudges.get("plan"), Some(&1), "{row}");
    }
}

/// A turn end that follows a reminder within the spacing gets a wake, not a second reminder.
/// The wake is the next turn end, so an agent that never acts still reaches the handover.
/// Every reminder after the first says that the agent's own question does not pause the run.
fn quick_turn_ends_wait_for_the_spacing_wake() {
    let (repo, e) = engine();
    let run = started(&e);
    let first = ask(
        &e,
        "s-1",
        "turn-ended",
        json!({"turnId":"t-1","harness":"opencode"}),
    );
    let text = first["nudge"].as_str().unwrap_or_else(|| panic!("{first}"));
    assert!(
        !text.contains(adlc_core::engine::adapter::OWN_QUESTION),
        "{first}"
    );
    // Each quick repeat gets the tracked spacing wake. The wake is the turn end: it reminds, and
    // after the last reminder it opens the handover.
    let quick_then_wake = |turn: &str| {
        let quick = ask(
            &e,
            "s-1",
            "turn-ended",
            json!({"turnId":turn,"harness":"opencode"}),
        );
        assert!(quick["nudge"].is_null(), "{quick}");
        let wait = quick["wakeAfterMs"]
            .as_u64()
            .unwrap_or_else(|| panic!("{quick}"));
        assert!(wait > 1_000 && wait <= 61_000, "{quick}");
        assert_eq!(quick["wakeId"], turn, "{quick}");
        ask(
            &e,
            "s-1",
            "turn-ended",
            json!({"turnId":turn,"wake":true,"wakeGeneration":quick["wakeGeneration"],"harness":"opencode"}),
        )
    };
    for count in 2..=adlc_core::engine::adapter::NUDGE_LIMIT {
        let wake = quick_then_wake(&format!("t-{count}"));
        let text = wake["nudge"].as_str().unwrap_or_else(|| panic!("{wake}"));
        assert!(
            text.contains(adlc_core::engine::adapter::OWN_QUESTION),
            "{wake}"
        );
        let (_, state) = nudge_state(&repo, &run);
        assert_eq!(state.nudges.get("plan"), Some(&count));
    }
    let wake = quick_then_wake("t-last");
    assert_eq!(
        wake["nudge"], "Call adlc_next with action next to see the owner question `handover-plan`.",
        "{wake}"
    );
    // A wake that the core did not set for the spacing is no turn end.
    let (repo, e) = engine();
    let run = started(&e);
    assert!(
        ask(
            &e,
            "s-1",
            "turn-ended",
            json!({"turnId":"t-1","harness":"opencode"})
        )["nudge"]
            .is_string()
    );
    let other = ask(&e, "s-1", "turn-ended", json!({"wake":true}));
    assert!(other["nudge"].is_null(), "{other}");
    let (_, state) = nudge_state(&repo, &run);
    assert_eq!(state.nudges.get("plan"), Some(&1));
    // Claude Code, an adapter without turn identities and one without a harness keep one
    // reminder per turn end.
    let (repo, e) = engine();
    let run = started(&e);
    for harness in [
        json!({}),
        json!({"turnId":"t-1","harness":"claude-code"}),
        json!({"turnId":"t-2"}),
    ] {
        let reply = ask(&e, "s-1", "turn-ended", harness);
        assert!(reply["nudge"].is_string(), "{reply}");
    }
    let (_, state) = nudge_state(&repo, &run);
    assert_eq!(state.nudges.get("plan"), Some(&3));
}

/// The first real start with `notify.waiting` unset asks once; with the setting on, a finished
/// run carries the harness's notification or tool call, and a wait carries none (contract §12,
/// "Notifications").
#[cfg(unix)]
fn notifications_ask_once_and_use_the_harness_tool() {
    use crate::notifier::{SETTINGS, Stub};
    use support::model::{Call, Model, note_path};

    // name, settings file text (None: no file), whether start asks
    for (name, settings, asks) in [
        ("no settings file", None, true),
        (
            "the key unset",
            Some(r#"{"pullRequest":{"draft":true}}"#),
            true,
        ),
        (
            "the key set off",
            Some(r#"{"notify":{"waiting":false}}"#),
            false,
        ),
    ] {
        let model = Model::builtin(&format!("notify-ask-{}", name.replace(' ', "-")));
        if let Some(text) = settings {
            let path = model.repo.join(SETTINGS);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let mut model = model.with_personal_settings();
        let started = model.one(Call::send_with(
            "start",
            json!({"request":"Synthetic change"}),
        ));
        assert_eq!(started["ok"], true, "{name}: {started}");
        assert_eq!(
            started["notifyQuestion"].is_object(),
            asks,
            "{name}: {started}"
        );
        if asks {
            let answers: Vec<_> = started["notifyQuestion"]["options"]
                .as_array()
                .unwrap()
                .iter()
                .map(|option| option["apply"]["args"].clone())
                .collect();
            assert_eq!(
                answers,
                [
                    json!(["settings", "set", "notify.waiting", "true"]),
                    json!(["settings", "set", "notify.waiting", "false"])
                ],
                "{name}"
            );
        }
    }

    // A finished run goes to the harness's own notifications, else the agent calls the harness
    // tool, else the core runs a notifier. A waiting run sends nothing.
    for (name, capabilities, notification) in [
        ("the harness", json!({"notifications":true}), Some(false)),
        ("the tool", json!({"notifyTool":true}), Some(true)),
        ("no tool", json!({}), None),
    ] {
        let mut model = Model::new(&format!("notify-finish-{}", name.replace(' ', "-")))
            .with_personal_settings();
        let stub = Stub::new(&model.repo, true, "");
        model = model.with_env(vec![(stub.env().0, stub.env().1.into())]);
        let started = model.one(Call::send_with(
            "start",
            json!({"request":"Synthetic change","capabilities":capabilities}),
        ));
        assert_eq!(started["ok"], true, "{name}: {started}");
        assert!(started["notifyQuestion"].is_null(), "{name}: {started}");
        // A wait does not notify, whatever the channel.
        let waited = model.one(Call::send("turn-ended"));
        assert!(waited.get("notification").is_none(), "{name}: {waited}");
        let run = started["run"].as_str().unwrap();
        let mut last = Value::Null;
        for step in ["stub-one", "stub-two", "stub-three"] {
            last = model
                .replay(vec![
                    Call::write(note_path(run, step), "finished\n"),
                    Call::send("done"),
                ])
                .remove(0);
            assert_eq!(last["ok"], true, "{name}: {last}");
        }
        assert_eq!(
            last["notification"]["instruction"].is_string(),
            notification == Some(true),
            "{name}: {last}"
        );
        assert_eq!(
            last["notification"].is_object(),
            notification.is_some(),
            "{name}: {last}"
        );
        let text = "Synthetic change finished";
        if notification.is_some() {
            assert_eq!(last["notification"]["title"], Stub::title(&model.repo));
            assert_eq!(last["notification"]["text"], text);
        }
        let sent: &[&str] = if notification.is_some() { &[] } else { &[text] };
        stub.expect(&model.repo, sent);
    }
}
