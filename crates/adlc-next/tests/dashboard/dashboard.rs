//! Dashboard conformance: synthetic runs, explicit paths and subprocess isolation.
use crate::support;

use adlc::{
    dashboard::{
        self, Health, State,
        derive::{self, LogFacts},
        repos,
    },
    git,
    state::{self, RunState, RunStatus, WaitingFor},
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Output,
};

const NOW: u64 = 2_000_000_000_000;
const RUN: &str = "T-00000000000000000000000001";

#[test]
fn dashboard_lists_away_answers() {
    let (path, common, mut st) = fixture("dashboard-away");
    st.answers.push(state::Answer {
        reply: None,
        question: "D1".into(),
        text: "CSV".into(),
        by: state::AnswerBy::Away,
        at: NOW - 10_000,
    });
    save(&common, &st, NOW - 60_000);
    let view = snapshot(&path, false);
    let value = serde_json::to_value(&view).unwrap();
    assert_eq!(value["runs"][0]["awayAnswers"][0]["question"], "D1");
    assert_eq!(value["runs"][0]["awayAnswers"][0]["text"], "CSV");
    assert_eq!(value["runs"][0]["awayAnswers"][0]["at"], NOW - 10_000);
    let table = dashboard::render::table(
        &view,
        120,
        dashboard::render::Style::detect(false, true, true, None, None),
    );
    assert!(table.contains("#1 Answered while away: D1: CSV"), "{table}");
}

#[test]
fn timing_fields_do_not_change_the_snapshot() {
    let (path, common, st) = fixture("dashboard-timing");
    let before = serde_json::to_value(snapshot(&path, false)).unwrap();
    let log = state::run_dir(&common, &st.run).join("log.jsonl");
    let mut entry: Value =
        serde_json::from_str(std::fs::read_to_string(&log).unwrap().trim()).unwrap();
    for (key, value) in [
        ("ms", json!(12)),
        ("phases", json!({"check":10})),
        (
            "commands",
            json!([{"step":"build","id":"test","kind":"test","ms":8,"exit":0}]),
        ),
        ("commandsDropped", json!(0)),
        ("cause", json!("test-failed")),
        ("causes", json!(["test-failed", "check-failed"])),
    ] {
        entry[key] = value;
    }
    std::fs::write(log, entry.to_string() + "\n").unwrap();
    assert_eq!(
        serde_json::to_value(snapshot(&path, false)).unwrap(),
        before
    );
}

#[test]
fn a_leftover_machine_wait_note_adds_nothing_to_the_row() {
    let (path, common, st) = fixture("dashboard-machine-wait");
    let dir = state::run_dir(&common, &st.run);
    std::fs::write(
        dir.join("machine-wait.json"),
        json!({"since": NOW - 7_000, "holder": "Run T-other at build holds it."}).to_string(),
    )
    .unwrap();
    let value = serde_json::to_value(snapshot(&path, false)).unwrap();
    let row = &value["runs"][0];
    assert_eq!(row["state"], "working", "{row}");
    assert!(row.get("machineWait").is_none(), "{row}");
}

#[test]
fn a_run_with_a_leftover_mutant_shows_it_like_status() {
    let (path, common, mut st) = fixture("dashboard-leftover-mutant");
    st.branch = git::discover(&path).unwrap().branch;
    save(&common, &st, NOW - 60_000);
    let dir = state::run_dir(&common, &st.run);
    let original = b"fn note() -> bool { 1 < 2 }\n";
    let mutant = b"fn note() -> bool { 1 <= 2 }\n";
    std::fs::create_dir_all(path.join("src")).unwrap();
    std::fs::write(path.join("src/note.rs"), mutant).unwrap();
    std::fs::create_dir_all(dir.join("mutation")).unwrap();
    std::fs::write(dir.join("mutation/restore.bin"), original).unwrap();
    let sha = |bytes: &[u8]| -> String {
        use sha2::{Digest, Sha256};
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    std::fs::write(
        dir.join("mutation/restore.json"),
        json!({"file":"src/note.rs","originalSha256":sha(original),"mutantSha256":sha(mutant)})
            .to_string(),
    )
    .unwrap();
    let value = serde_json::to_value(snapshot(&path, false)).unwrap();
    let leftover = &value["runs"][0]["mutantLeftover"];
    assert_eq!(leftover["file"], "src/note.rs", "{value}");
    assert_eq!(leftover["state"], "mutant", "{value}");
    assert!(leftover["next"].as_str().unwrap().contains("src/note.rs"));
    // Once the file holds the original, the row has no marker.
    std::fs::write(path.join("src/note.rs"), original).unwrap();
    let value = serde_json::to_value(snapshot(&path, false)).unwrap();
    assert!(value["runs"][0].get("mutantLeftover").is_none(), "{value}");
}

fn sample() -> RunState {
    serde_json::from_value(json!({"run":RUN,"request":"Add a synthetic note","branch":"topic","session":"child","open":1,"status":"open","flail":{},"waiting_for":"agent","questions":[],"answers":[]})).unwrap()
}
fn fixture(label: &str) -> (adlc_conformance::fixture::Scratch, PathBuf, RunState) {
    let path = support::scratch_repo(label);
    let common = git::discover(&path).unwrap().common_dir;
    let st = sample();
    save(&common, &st, NOW - 60_000);
    (path, common, st)
}
fn save(common: &Path, st: &RunState, ts: u64) {
    let dir = state::run_dir(common, &st.run);
    std::fs::create_dir_all(&dir).unwrap();
    state::save_atomic(&dir, st).unwrap();
    std::fs::write(
        dir.join("step-table.json"),
        r#"{"steps":["plan","build","review"]}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("log.jsonl"),
        format!(
            "{}\n",
            json!({"ts":ts,"request":{"op":"start"},"reply":{"ok":true,"step":"build"}})
        ),
    )
    .unwrap();
}
fn snapshot(path: &Path, all: bool) -> dashboard::Dashboard {
    dashboard::collect(path, None, all, NOW).unwrap()
}
fn cli(path: &Path, args: &[&str]) -> Output {
    support::command()
        .current_dir(path)
        .args(args)
        .env("ADLC_NEXT_REPOS", "")
        .env("HOME", path)
        .env("USERPROFILE", path)
        .env("XDG_STATE_HOME", path.join("state"))
        .output()
        .unwrap()
}

#[test]
fn repo_list_adds_once_dedupes_and_skips_missing() {
    let (path, common, _) = fixture("dashboard-repos");
    let list = path.join("personal/repos.json");
    repos::add_at(&list, &common).unwrap();
    let before = std::fs::read(&list).unwrap();
    repos::add_at(&list, &common.join(".")).unwrap();
    assert_eq!(std::fs::read(&list).unwrap(), before);
    let missing = path.join("missing/.git");
    std::fs::write(&list, json!({"repos":[common, missing]}).to_string()).unwrap();
    let before = std::fs::read(&list).unwrap();
    let view = dashboard::collect(&path, Some(&list), false, NOW).unwrap();
    assert_eq!(view.repos.len(), 2);
    assert_eq!(view.repos.iter().filter(|r| r.found).count(), 1);
    assert_eq!(view.runs.len(), 1);
    assert_eq!(std::fs::read(&list).unwrap(), before);
}

#[test]
fn repo_list_concurrent_adds_keep_both() {
    let (path, first, _) = fixture("dashboard-concurrent");
    let (_other, second, _) = fixture("dashboard-other");
    let list = path.join("repos.json");
    std::thread::scope(|scope| {
        for common in [&first, &second] {
            let list = &list;
            scope.spawn(move || repos::add_at(list, common).unwrap());
        }
    });
    let mut expected = vec![first, second];
    expected.sort();
    assert_eq!(repos::read(&list).unwrap(), expected);
}

#[test]
fn start_registers_repo() {
    let path = support::scratch_repo("dashboard-start");
    let list = path.join("personal/repos.json");
    // A missing base commit is allowed by the fixed fixture schedule.
    let out = support::command()
        .current_dir(&path)
        .args(["start", "Synthetic request"])
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .env("ADLC_NEXT_REPOS", &list)
        .env("HOME", &path)
        .env("USERPROFILE", &path)
        .env("XDG_STATE_HOME", path.join("state"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let common = git::discover(&path).unwrap().common_dir;
    assert_eq!(repos::read(&list).unwrap(), vec![common.clone()]);
    // The persisted run shows from its state, so start removed its starting note.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let view = dashboard::collect(&path, None, false, now).unwrap();
    assert_eq!(view.runs.len(), 1);
    assert_ne!(view.runs[0].state, State::Starting);
    assert!(
        !state::run_dir(&common, &view.runs[0].run)
            .join(dashboard::starting::FILE)
            .exists()
    );
    // Registry failure must not fail a successfully persisted start.
    let other = support::scratch_repo("dashboard-start-no-list");
    let blocked_parent = other.join("blocked");
    std::fs::write(&blocked_parent, "Synthetic non-directory").unwrap();
    let blocked_list = blocked_parent.join("repos.json");
    assert!(
        blocked_list.starts_with(&other) && blocked_list != other.path,
        "the failure fixture must keep the list and its lock inside the scratch folder"
    );
    let out = support::command()
        .current_dir(&other)
        .args(["start", "Synthetic request"])
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .env("ADLC_NEXT_REPOS", &blocked_list)
        .env("HOME", &other)
        .env("USERPROFILE", &other)
        .env("XDG_STATE_HOME", other.join("state"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn classify_each_state() {
    for (age, waiting, status, handover, expected) in [
        (
            0,
            WaitingFor::Agent,
            RunStatus::Open,
            false,
            Some(State::Working),
        ),
        (
            dashboard::IDLE_AFTER,
            WaitingFor::Ci,
            RunStatus::Open,
            false,
            Some(State::Idle),
        ),
        (
            dashboard::STALL_AFTER,
            WaitingFor::Agent,
            RunStatus::Open,
            false,
            Some(State::Stalled),
        ),
        (
            dashboard::ABANDON_AFTER,
            WaitingFor::Ci,
            RunStatus::Open,
            false,
            Some(State::Abandoned),
        ),
        (
            dashboard::ABANDON_AFTER,
            WaitingFor::Owner,
            RunStatus::Open,
            false,
            Some(State::Waiting),
        ),
        (
            0,
            WaitingFor::Engineer,
            RunStatus::Open,
            true,
            Some(State::Failed),
        ),
        (
            0,
            WaitingFor::Agent,
            RunStatus::Finished,
            false,
            Some(State::Done),
        ),
        (
            0,
            WaitingFor::Owner,
            RunStatus::Stopped,
            true,
            Some(State::Stopped),
        ),
    ] {
        let mut st = sample();
        st.waiting_for = waiting;
        st.status = status;
        if handover {
            st.questions.push(
                serde_json::from_value(json!({"id":"handover-build","text":"Retry?","options":[]}))
                    .unwrap(),
            );
        }
        let facts = LogFacts {
            last_event: NOW - age,
            ..Default::default()
        };
        assert_eq!(derive::classify(&st, &facts, NOW), expected);
    }
    // Health: (state, stopped by, refused at step, current step, expected).
    for (state, by, refused, step, expected) in [
        (State::Working, None, None, Some("build"), Health::Ok),
        (
            State::Working,
            None,
            Some("build"),
            Some("build"),
            Health::Warning,
        ),
        (State::Idle, None, Some("plan"), Some("build"), Health::Ok),
        (State::Failed, None, None, Some("build"), Health::Error),
        (
            State::Stopped,
            Some("owner"),
            None,
            Some("build"),
            Health::Ok,
        ),
        (
            State::Stopped,
            Some("leader"),
            None,
            Some("build"),
            Health::Ok,
        ),
        (
            State::Stopped,
            Some("core"),
            None,
            Some("build"),
            Health::Error,
        ),
        (
            State::Stopped,
            Some("policy"),
            None,
            Some("build"),
            Health::Error,
        ),
        (State::Done, None, Some("build"), Some("build"), Health::Ok),
    ] {
        let mut st = sample();
        st.stopped = by.map(|by| json!({"by": by, "reason": "x"}));
        st.counted_refusal = refused.map(|step| {
            serde_json::from_value(
                json!({"step": step, "message": "Tests fail.", "next": "Fix them."}),
            )
            .unwrap()
        });
        assert_eq!(
            derive::health(&st, state, step),
            expected,
            "{state:?} {by:?} {refused:?}"
        );
    }
}

#[test]
fn status_and_why_are_not_events() {
    let st = sample();
    let entries = vec![
        json!({"ts":10,"request":{"op":"start"},"reply":{"ok":true}}),
        json!({"ts":20,"request":{"op":"status"}}),
        json!({"ts":30,"request":{"op":"why"}}),
        json!({"ts":40,"request":{"op":"tool-before"}}),
    ];
    assert_eq!(LogFacts::from_entries(&st, &entries).last_event, 10);
    for entry in [
        json!({"ts":50,"event":"session-adopted"}),
        json!({"ts":50,"type":"certificate"}),
        json!({"ts":50,"request":{"op":"turn-ended"}}),
    ] {
        let mut counted = entries.clone();
        counted.push(entry);
        assert_eq!(LogFacts::from_entries(&st, &counted).last_event, 50);
    }
}

#[test]
fn waiting_since_counts_from_first_ask_after_last_answer() {
    let mut st = sample();
    st.waiting_for = WaitingFor::Owner;
    st.questions =
        vec![serde_json::from_value(json!({"id":"q","text":"Which?","options":[]})).unwrap()];
    let entries = vec![
        json!({"ts":10,"request":{"op":"start"},"reply":{"ok":true,"questions":[{"id":"q"}]}}),
        json!({"ts":20,"request":{"op":"answer"},"reply":{"ok":true}}),
        json!({"ts":30,"request":{"op":"next"},"reply":{"ok":true,"questions":[{"id":"q"}]}}),
        json!({"ts":40,"request":{"op":"next"},"reply":{"ok":true,"questions":[{"id":"q"}]}}),
        json!({"ts":50,"request":{"op":"answer"},"reply":{"ok":false}}),
    ];
    let facts = LogFacts::from_entries(&st, &entries);
    assert_eq!(facts.waiting_since, Some(30));
    assert_eq!(facts.last_event, 50);
}

#[test]
fn groups_sort_by_their_keys() {
    let (path, common, mut st) = fixture("dashboard-order");
    for (n, waiting, age) in [
        (1, WaitingFor::Agent, 10),
        (2, WaitingFor::Owner, 20),
        (3, WaitingFor::Owner, 30),
        (4, WaitingFor::Ci, dashboard::STALL_AFTER),
    ] {
        st.run = format!("T-{n:026}");
        st.waiting_for = waiting;
        save(&common, &st, NOW - age);
    }
    let view = snapshot(&path, false);
    assert_eq!(
        view.runs.iter().map(|r| r.run.clone()).collect::<Vec<_>>(),
        [3, 2, 4, 1].map(|n| format!("T-{n:026}"))
    );
}

#[test]
fn order_is_stable_until_state_changes() {
    let (path, common, mut st) = fixture("dashboard-stable");
    st.run = "T-00000000000000000000000002".into();
    save(&common, &st, NOW - 10);
    let view = snapshot(&path, false);
    let prev: Vec<_> = view.runs.iter().map(|r| r.key()).collect();
    let mut rows = view.runs;
    rows[1].times.last_event = NOW;
    assert_eq!(dashboard::order(&prev, rows.clone())[0].run, st.run);
    let mut same_group = rows.clone();
    same_group[1].state = State::Idle;
    assert_eq!(dashboard::order(&prev, same_group)[0].state, State::Idle);
    rows[1].state = State::Waiting;
    rows[1].times.waiting_since = Some(NOW);
    assert_eq!(dashboard::order(&prev, rows)[0].state, State::Waiting);
}

#[test]
fn done_hides_after_24h_unless_all() {
    let (path, common, mut st) = fixture("dashboard-done");
    st.status = RunStatus::Finished;
    st.open = 3;
    save(&common, &st, NOW - dashboard::DONE_AFTER);
    assert_eq!(snapshot(&path, false).hidden.done, 1);
    let view = snapshot(&path, true);
    assert_eq!(view.runs[0].step.as_ref().unwrap().label, "P5 Review");
    assert_eq!(view.runs[0].progress.done, 3);
    assert_eq!(
        view.runs[0].times.finished,
        Some(NOW - dashboard::DONE_AFTER)
    );
}

#[test]
fn a_starting_note_shows_the_run_until_its_state_exists() {
    const STARTING: &str = "T-00000000000000000000000002";
    // Note age, note text, saved state, expected state of the row.
    for (i, (age, valid, saved, expected)) in [
        (0, true, false, Some(State::Starting)),
        (
            dashboard::STALL_AFTER - 1,
            true,
            false,
            Some(State::Starting),
        ),
        (dashboard::STALL_AFTER, true, false, None),
        (0, false, false, None),
        (0, true, true, Some(State::Working)),
    ]
    .into_iter()
    .enumerate()
    {
        let (path, common, _) = fixture(&format!("dashboard-starting-{i}"));
        let dir = state::run_dir(&common, STARTING);
        std::fs::create_dir_all(&dir).unwrap();
        let note = dashboard::starting::Note {
            request: "Add a synthetic greeting".into(),
            branch: "topic/greeting".into(),
            session: "child".into(),
            started_at: NOW - age,
        };
        if valid {
            dashboard::starting::write(&dir, &note).unwrap();
        } else {
            std::fs::write(dir.join(dashboard::starting::FILE), "{broken").unwrap();
        }
        if saved {
            let mut st = sample();
            st.run = STARTING.into();
            save(&common, &st, NOW);
        }
        let view = snapshot(&path, false);
        let row = view.runs.iter().find(|row| row.run == STARTING);
        assert_eq!(row.map(|row| row.state), expected, "case {i}");
        if expected == Some(State::Starting) {
            let row = row.unwrap();
            assert_eq!(row.group, "active");
            assert_eq!(row.request, note.request);
            assert_eq!(row.branch.as_deref(), Some("topic/greeting"));
            assert_eq!(row.times.started, NOW - age);
            let value = serde_json::to_value(&view).unwrap();
            let json = value["runs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["run"] == STARTING)
                .unwrap();
            assert_eq!(json["state"], "starting", "{json}");
        }
    }
}

#[test]
fn failed_clears_on_stop_and_newer_run_on_branch() {
    let (path, common, mut st) = fixture("dashboard-failed");
    st.questions = vec![
        serde_json::from_value(json!({"id":"handover-build","text":"Retry?","options":[]}))
            .unwrap(),
    ];
    save(&common, &st, NOW - 10);
    assert_eq!(snapshot(&path, false).runs[0].state, State::Failed);
    let mut newer = sample();
    newer.run = "T-00000000000000000000000002".into();
    save(&common, &newer, NOW);
    assert_eq!(snapshot(&path, true).runs.len(), 1);
    // A stopped run shows in its own group, and a newer stopped run still clears the failure.
    newer.status = RunStatus::Stopped;
    save(&common, &newer, NOW);
    let states = |all| {
        snapshot(&path, all)
            .runs
            .iter()
            .map(|row| (row.run.clone(), row.state))
            .collect::<Vec<_>>()
    };
    assert_eq!(states(true), [(newer.run.clone(), State::Stopped)]);
    st.status = RunStatus::Stopped;
    save(&common, &st, NOW);
    assert_eq!(states(true).len(), 2);
    assert!(
        states(true)
            .iter()
            .all(|(_, state)| *state == State::Stopped)
    );
}

#[test]
fn undo_stopped_runs_remain_visible() {
    let (path, common, mut st) = fixture("dashboard-undo-stopped");
    let style = dashboard::render::Style::detect(false, true, true, None, None);
    let open = dashboard::render::table(&snapshot(&path, false), 160, style);
    assert!(open.contains("P4 Build"), "{open}");
    assert!(!open.contains(" stopped "), "{open}");
    st.status = RunStatus::Stopped;
    st.request = "Undo synthetic request".into();
    st.stopped = Some(json!({
        "by": "owner",
        "moment": "start",
        "policy": "undo",
        "question": null,
        "reason": "The starting message was undone."
    }));
    save(&common, &st, NOW - dashboard::ABANDON_AFTER);

    let mut other = sample();
    other.run = format!("T-{:026}", 2);
    other.status = RunStatus::Stopped;
    other.stopped = Some(json!({
        "by": "owner",
        "moment": "build",
        "policy": "stop",
        "question": null,
        "reason": "The owner stopped this run."
    }));
    save(&common, &other, NOW);
    other.run = format!("T-{:026}", 3);
    other.stopped = None;
    save(&common, &other, NOW);
    other.run = format!("T-{:026}", 4);
    other.status = RunStatus::Finished;
    save(&common, &other, NOW - dashboard::DONE_AFTER);
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_millis(NOW - dashboard::DONE_AFTER);
    std::fs::OpenOptions::new()
        .write(true)
        .open(state::run_dir(&common, &other.run).join("state.json"))
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(old))
        .unwrap();

    for all in [false, true] {
        let view = snapshot(&path, all);
        let undo = view.runs.iter().find(|row| row.run == RUN).unwrap();
        assert_eq!(undo.status, RunStatus::Stopped);
        assert_eq!(undo.state, State::Failed);
        // The two runs that the owner stopped are older than a day here, so they show only
        // with all runs, like old done runs. A run stopped to undo its start always shows.
        assert_eq!(view.runs.len(), if all { 4 } else { 1 });
        assert_eq!(view.hidden.done, usize::from(!all));
        assert_eq!(view.hidden.stopped, if all { 0 } else { 2 });
        assert_eq!(view.hidden.abandoned, 0);
        for cols in [40, 60, 80, 160] {
            let table = dashboard::render::table(&view, cols, style);
            assert!(
                table
                    .lines()
                    .any(|line| line.split_whitespace().any(|word| word == "stopped")),
                "{table}"
            );
            let mut live = dashboard::view::View::new(snapshot(&path, all), all);
            let screen = live.draw(cols, 24, style);
            assert!(
                screen
                    .lines()
                    .any(|line| line.split_whitespace().any(|word| word == "stopped")),
                "{screen}"
            );
        }
        if all {
            assert!(
                view.runs
                    .iter()
                    .any(|row| row.status == RunStatus::Finished)
            );
        }
    }

    std::fs::write(state::run_dir(&common, RUN).join("signals.json"), "broken").unwrap();
    let view = snapshot(&path, false);
    assert!(view.runs[0].step.is_none());
    for cols in [40, 80] {
        let table = dashboard::render::table(&view, cols, style);
        assert!(
            table.split_whitespace().any(|word| word == "stopped"),
            "{table}"
        );
        let mut live = dashboard::view::View::new(snapshot(&path, false), false);
        let screen = live.draw(cols, 24, style);
        assert!(
            screen.split_whitespace().any(|word| word == "stopped"),
            "{screen}"
        );
    }
}

#[test]
fn stalled_clears_when_it_moves() {
    let (path, common, st) = fixture("dashboard-stall");
    save(&common, &st, NOW - dashboard::STALL_AFTER);
    assert_eq!(snapshot(&path, false).runs[0].state, State::Stalled);
    state::append_log(
        &state::run_dir(&common, RUN),
        &json!({"ts":NOW,"event":"progress"}),
    )
    .unwrap();
    assert_eq!(snapshot(&path, false).runs[0].state, State::Working);
    save(&common, &st, NOW - dashboard::ABANDON_AFTER);
    assert_eq!(snapshot(&path, false).hidden.abandoned, 1);
    assert_eq!(snapshot(&path, true).runs[0].state, State::Abandoned);
}

#[test]
fn json_shape_has_every_field() {
    let (path, common, _) = fixture("dashboard-json");
    state::record_parent(&common, "child", "root").unwrap();
    let view = serde_json::to_value(snapshot(&path, false)).unwrap();
    for key in ["ok", "version", "now", "repos", "groups", "hidden", "runs"] {
        assert!(view.get(key).is_some(), "{key}");
    }
    let row = &view["runs"][0];
    for key in [
        "n",
        "group",
        "state",
        "repo",
        "commonDir",
        "run",
        "branch",
        "request",
        "status",
        "waitingFor",
        "steps",
        "step",
        "progress",
        "times",
        "questions",
        "handover",
        "harness",
        "session",
        "folder",
        "open",
    ] {
        assert!(row.get(key).is_some(), "{key}");
    }
    assert_eq!(
        row["session"],
        json!({"holder":"child","open":"root","gone":null,"busy":null})
    );
    assert_eq!(
        row["step"],
        json!({"index":1,"label":"P4 Build","id":"build"})
    );
    assert_eq!(
        row["times"],
        json!({"started":NOW-60_000,"lastEvent":NOW-60_000,"stepSince":NOW-60_000,"waitingSince":null,"finished":null})
    );
    let dir = state::run_dir(&common, RUN);
    std::fs::write(dir.join("state.json"), "broken").unwrap();
    let view = snapshot(&path, false);
    assert_eq!(view.runs[0].state, State::Failed);
    assert_eq!(view.runs[0].request, "(state unreadable)");
}

#[test]
fn once_and_json_work_piped_without_escape_bytes() {
    let (path, common, mut st) = fixture("dashboard-pipe");
    st.request = "Synthetic\nrequest\u{1b}[31m".into();
    save(&common, &st, NOW);
    for args in [
        vec!["dashboard", "--once"],
        vec!["dashboard", "--json"],
        vec!["dashboard"],
    ] {
        let out = cli(&path, &args);
        assert!(out.status.success(), "{out:?}");
        assert!(!out.stdout.contains(&27));
        if args.contains(&"--json") {
            assert_eq!(String::from_utf8_lossy(&out.stdout).lines().count(), 1);
            let v: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(v["version"], 1);
        } else {
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(text.lines().next().unwrap().contains("Started at"));
            assert!(text.contains("Working and idle (1)"));
            assert_eq!(text.lines().filter(|l| l.contains("P4")).count(), 1);
        }
    }
    for args in [
        vec!["dashboard", "--open", "1", "--once"],
        vec!["dashboard", "oops"],
        vec!["--run", RUN, "dashboard"],
        vec!["--session", "s", "dashboard"],
    ] {
        let out = cli(&path, &args);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("Use adlc-next dashboard"));
    }
}

#[test]
fn dash_is_dashboard() {
    let (path, _, _) = fixture("dashboard-alias");
    assert_eq!(
        cli(&path, &["dash", "--once"]).stdout,
        cli(&path, &["dashboard", "--once"]).stdout
    );
    assert!(cli(&path, &["dash", "--once"]).status.success());
}

#[test]
fn worktrees_share_one_repo_and_open_the_recorded_root() {
    let (path, common, mut st) = fixture("dashboard-worktree");
    let git = |args: &[&str]| {
        let out = adlc_conformance::test_env::git()
            .current_dir(&path)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    git(&["commit", "--allow-empty", "-qm", "Synthetic base"]);
    let worktree = path.join("linked");
    git(&[
        "worktree",
        "add",
        "-qb",
        "topic",
        worktree.to_str().unwrap(),
    ]);
    let worktree = worktree.canonicalize().unwrap();
    st.branch = Some("topic".into());
    save(&common, &st, NOW);
    state::record_parent(&common, "child", "parent").unwrap();
    state::record_parent(&common, "parent", "root").unwrap();
    let list = path.join("repos.json");
    repos::add_at(&list, &common).unwrap();
    repos::add_at(&list, &git::discover(&worktree).unwrap().common_dir).unwrap();
    let view = dashboard::collect(&worktree, Some(&list), false, NOW).unwrap();
    assert_eq!(view.repos.len(), 1);
    assert_eq!(
        view.repos[0].name,
        path.file_name().unwrap().to_string_lossy()
    );
    let row = &view.runs[0];
    let folder = row.folder.as_ref().unwrap();
    assert!(folder.is_absolute());
    // This prefix check only adds coverage on Windows; on Unix such a path is not absolute.
    assert!(!folder.as_os_str().as_encoded_bytes().starts_with(br"\\?\"));
    let top = adlc_conformance::test_env::git()
        .current_dir(&worktree)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .unwrap();
    assert!(top.status.success(), "{top:?}");
    let top = String::from_utf8(top.stdout).unwrap();
    let top = top.trim_end_matches(['\r', '\n']);
    // Git for Windows prints `/`; the dashboard shows the folder in the native spelling.
    let top = if cfg!(windows) {
        top.replace('/', "\\")
    } else {
        top.to_owned()
    };
    assert_eq!(folder.as_os_str(), top.as_str());
    assert_eq!(folder.canonicalize().unwrap(), worktree);
    let open = row.open.as_ref().unwrap();
    assert_eq!(open.command, ["opencode", "--session", "root"]);
    assert_eq!(open.cwd.as_os_str(), folder.as_os_str());
    assert_eq!(open.cwd.canonicalize().unwrap(), worktree);
}

#[test]
fn claude_code_runs_open_with_resume_and_read_their_own_files() {
    use adlc::claude_code::activity::{Stamp, stamp};
    const ID: &str = "0b9f1c2e-1d2a-4c55-9a77-6f3c2a1b0e9d";
    struct Case {
        label: &'static str,
        /// The name recorded on the run; `None` is a run file from an older core.
        harness_name: Option<&'static str>,
        remote: bool,
        transcript: Option<&'static str>,
        stamps: &'static [(Stamp, u64)],
        open: bool,
        expected: Value,
    }
    let title = r#"{"type":"ai-title","aiTitle":"Synthetic task","sessionId":"0b9f1c2e-1d2a-4c55-9a77-6f3c2a1b0e9d"}
{"type":"assistant","sessionId":"0b9f1c2e-1d2a-4c55-9a77-6f3c2a1b0e9d","message":{"id":"m1","usage":{"input_tokens":1000,"output_tokens":234}}}
{"type":"cost-state","sessionId":"0b9f1c2e-1d2a-4c55-9a77-6f3c2a1b0e9d","totalCostUSD":0.5}
"#;
    let table = [
        Case {
            label: "busy",
            harness_name: Some("claude-code"),
            remote: false,
            transcript: Some(title),
            stamps: &[(Stamp::Stop, NOW - 9), (Stamp::Tool, NOW - 5)],
            open: true,
            expected: json!({"holder":format!("{ID}:agent"),"open":ID,"gone":false,"busy":true,"title":"Synthetic task","tokens":1234}),
        },
        Case {
            label: "idle-old-run",
            harness_name: None,
            remote: false,
            transcript: Some(""),
            stamps: &[(Stamp::Tool, NOW - 9), (Stamp::Stop, NOW - 5)],
            open: true,
            expected: json!({"holder":format!("{ID}:agent"),"open":ID,"gone":false,"busy":false}),
        },
        Case {
            label: "gone",
            harness_name: Some("claude-code"),
            remote: false,
            transcript: None,
            stamps: &[(Stamp::Tool, NOW - 5)],
            open: true,
            expected: json!({"holder":format!("{ID}:agent"),"open":ID,"gone":true,"busy":false}),
        },
        Case {
            label: "cloud",
            harness_name: Some("claude-code"),
            remote: true,
            transcript: Some(""),
            stamps: &[],
            open: false,
            expected: json!({"holder":format!("{ID}:agent"),"open":ID,"gone":false,"busy":null}),
        },
    ];
    for case in table {
        let (path, common, mut st) = fixture(&format!("dashboard-claude-{}", case.label));
        st.branch = git::discover(&path).unwrap().branch;
        st.session = format!("{ID}:agent");
        st.harness_name = case.harness_name.map(str::to_string);
        save(&common, &st, NOW);
        let transcript = path
            .join("home/projects/synthetic")
            .join(format!("{ID}.jsonl"));
        if let Some(text) = case.transcript {
            std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
            std::fs::write(&transcript, text).unwrap();
        }
        adlc::launch_env::record(
            &common,
            ID,
            &adlc::launch_env::Launch {
                grant: None,
                eval: None,
                env_file: None,
                routes: Default::default(),
                project: Some(&path),
                transcript: Some(&transcript),
                remote: case.remote,
            },
        )
        .unwrap();
        for (kind, at) in case.stamps {
            stamp(&common, ID, *kind, *at);
        }
        let value = serde_json::to_value(snapshot(&path, false)).unwrap();
        let row = &value["runs"][0];
        assert_eq!(row["harness"], "claude-code", "{}", case.label);
        assert_eq!(row["session"], case.expected, "{}", case.label);
        if case.open {
            assert_eq!(
                row["open"]["command"],
                json!(["claude", "--resume", ID]),
                "{}",
                case.label
            );
        } else {
            assert!(row["open"].is_null(), "{}", case.label);
        }
    }
}

#[test]
fn snapshot_keeps_unchecked_session_data_but_opening_validates_it() {
    let (path, common, mut st) = fixture("dashboard-open-unchecked");
    st.branch = git::discover(&path).unwrap().branch;
    save(&common, &st, NOW);
    state::record_parent(&common, "child", "-synthetic-root").unwrap();
    let view = snapshot(&path, false);
    let value = serde_json::to_value(&view).unwrap();
    assert_eq!(value["runs"][0]["session"]["open"], "-synthetic-root");
    assert_eq!(
        value["runs"][0]["open"]["command"],
        json!(["opencode", "--session", "-synthetic-root"])
    );
    let mut row = view.runs[0].clone();
    let missing = path.join("missing-worktree");
    assert!(!missing.exists());
    row.open.as_mut().unwrap().cwd = missing;
    assert!(dashboard::live::open_command(&row).is_none());
    assert_eq!(
        dashboard::live::open_session(&row).unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
}

#[test]
fn unreadable_schedule_and_partial_log_are_display_only() {
    let (path, common, _) = fixture("dashboard-partial");
    let dir = state::run_dir(&common, RUN);
    std::fs::write(dir.join("signals.json"), "broken").unwrap();
    state::append_log(&dir, &json!({"ts":NOW,"event":"progress"})).unwrap();
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .open(dir.join("log.jsonl"))
        .unwrap()
        .write_all(b"{unfinished")
        .unwrap();
    let view = snapshot(&path, false);
    assert!(view.runs[0].steps.is_empty());
    assert!(view.runs[0].step.is_none());
    assert_eq!(view.runs[0].times.last_event, NOW);
    assert_eq!(view.runs[0].state, State::Working);
}

#[test]
fn default_test_starts_do_not_register_repositories() {
    const CHILD: &str = "ADLC_TEST_REGISTRY_HOME";
    if let Some(home) = std::env::var_os(CHILD) {
        let home = PathBuf::from(home);
        let path = support::scratch_repo("dashboard-default-process");
        let out = support::command()
            .current_dir(&path)
            .args(["start", "Synthetic subprocess request"])
            .env("ADLC_NEXT_STEP_TABLE", "stubs")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");

        let path = support::scratch_repo("dashboard-default-engine");
        let engine = adlc::engine::Engine::new(path.path.clone(), adlc::steps::stubs());
        let reply = support::handle(
            &engine,
            &json!({"session":"fixture","op":"start","request":"Synthetic in-process request"}),
        );
        assert_eq!(reply["ok"], true, "{reply}");
        for dir in [
            ".local/state/adlc",
            "state/adlc",
            "windows/adlc",
            "override",
        ] {
            assert!(
                !home.join(dir).exists(),
                "default test start wrote {}",
                home.join(dir).display()
            );
        }
        let path = support::scratch_repo("dashboard-explicit-engine-list");
        let common = git::discover(&path).unwrap().common_dir;
        let list = home.join("opt-in/repos.json");
        let engine = adlc::engine::Engine::new(path.path.clone(), adlc::steps::stubs())
            .with_repo_list(Some(list.clone()));
        let reply = support::handle(
            &engine,
            &json!({"session":"fixture","op":"start","request":"Synthetic explicit registration"}),
        );
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(repos::read(&list).unwrap(), vec![common]);
        return;
    }

    // A child test process permits real environment lookup without unsafe global
    // mutation or a chance of reaching the developer's state folder, even red.
    for mode in ["xdg", "home", "override"] {
        let path = support::scratch_repo("dashboard-isolated-home");
        let home = path.join("personal");
        std::fs::create_dir(&home).unwrap();
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "dashboard::default_test_starts_do_not_register_repositories",
                "--nocapture",
            ])
            .env(CHILD, &home)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("LOCALAPPDATA", home.join("windows"))
            .env_remove("ADLC_NEXT_REPOS")
            .env_remove("XDG_STATE_HOME");
        if mode == "xdg" {
            command.env("XDG_STATE_HOME", home.join("state"));
        }
        if mode == "override" {
            command.env("ADLC_NEXT_REPOS", home.join("override/repos.json"));
        }
        let out = command.output().unwrap();
        assert!(out.status.success(), "{mode}: {out:?}");
        adlc_conformance::test_env::assert_ran_one_test(&out);
    }
}

/// The Claude Code session that [`adapter_driver_ignores_the_session_variables_of_the_test_process`]
/// names. The driver test records it in its repository, as a session-start hook of an outer
/// Claude Code session would.
const OUTER_SESSION: &str = "synthetic-outer-session";

#[test]
fn adapter_driver_disables_repository_registration_without_the_rust_harness() {
    use std::{io::Write, process::Stdio};
    // The driver loads the TypeScript adapter, which an older Node cannot read: it would fail
    // as a reply that is not JSON, without the Node version.
    if adlc_conformance::test_env::skip_without_node(
        "adapter_driver_disables_repository_registration_without_the_rust_harness",
    ) {
        return;
    }
    let path = support::scratch_repo("dashboard-driver-home");
    let home = path.join("personal");
    std::fs::create_dir(&home).unwrap();
    // A session-start record of an outer session. A core that sees that session id without the
    // harness marker refuses, so the record shows that no session id reaches the nested core.
    let records = adlc::launch_env::records_dir(&path.join(".git"));
    std::fs::create_dir_all(&records).unwrap();
    let name: String = OUTER_SESSION.bytes().map(|b| format!("{b:02x}")).collect();
    std::fs::write(records.join(format!("{name}.json")), "{}").unwrap();
    let driver =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../adapters/opencode/test/drive.mjs");
    // The driver gives ADLC it starts its whole environment, so it starts with an empty one.
    let mut child = adlc_conformance::core::clean_command("node")
        .arg(driver)
        .current_dir(&path)
        .env("ADLC_NEXT_BIN", support::BIN)
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("LOCALAPPDATA", home.join("windows"))
        .env("XDG_STATE_HOME", home.join("state"))
        // The driver itself must turn repository registration off.
        .env_remove("ADLC_NEXT_REPOS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"id":1,"args":{"action":"start","request":"Synthetic adapter request"}})
    )
    .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["value"]["result"]["ok"], true, "{reply}");
    for dir in [".local/state/adlc", "state/adlc", "windows/adlc"] {
        assert!(
            !home.join(dir).exists(),
            "adapter driver wrote {}",
            home.join(dir).display()
        );
    }
}

/// An agent session sets harness and session variables, and can add git config with
/// `GIT_CONFIG_COUNT`. A test process started in such a session must not hand them to ADLC
/// that the OpenCode driver starts. Each case runs the driver test in a child test process that
/// has one of them set.
#[test]
fn adapter_driver_ignores_the_session_variables_of_the_test_process() {
    const TEST: &str = "adapter_driver_disables_repository_registration_without_the_rust_harness";
    if adlc_conformance::test_env::skip_without_node(
        "adapter_driver_ignores_the_session_variables_of_the_test_process",
    ) {
        return;
    }
    let scratch = support::scratch_repo("dashboard-driver-outer-env");
    // An injected global ignore that covers the run documents: a core that reads it refuses to start.
    let ignore = scratch.join("outer-ignore");
    std::fs::write(&ignore, ".adlc/\n").unwrap();
    let ignore = ignore.to_str().unwrap();
    let cases: [&[(&str, &str)]; 4] = [
        &[("ADLC_NEXT_HARNESS", "claude-code")],
        &[("ADLC_NEXT_SESSION", OUTER_SESSION)],
        &[("CLAUDE_CODE_SESSION_ID", OUTER_SESSION)],
        &[
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "core.excludesFile"),
            ("GIT_CONFIG_VALUE_0", ignore),
        ],
    ];
    for case in cases {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                format!("dashboard::{TEST}").as_str(),
                "--nocapture",
            ])
            .envs(case.iter().copied())
            .output()
            .unwrap();
        assert!(out.status.success(), "{case:?}: {out:?}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("1 passed"),
            "{case:?}: the driver test did not run: {stdout}"
        );
    }
}

#[test]
fn next_after_finish_does_not_move_finish_time_or_sort() {
    let (path, common, mut st) = fixture("dashboard-finish-clock");
    st.status = RunStatus::Finished;
    save(&common, &st, NOW - dashboard::DONE_AFTER - 10);
    let dir = state::run_dir(&common, RUN);
    state::append_log(&dir, &json!({"ts":NOW-dashboard::DONE_AFTER,"request":{"op":"done"},"reply":{"ok":true,"finished":true}})).unwrap();
    state::append_log(
        &dir,
        &json!({"ts":NOW,"request":{"op":"next"},"reply":{"ok":true,"finished":true}}),
    )
    .unwrap();
    state::append_log(
        &dir,
        &json!({"ts":NOW+1,"request":{"op":"done"},"reply":{"ok":true,"finished":true}}),
    )
    .unwrap();
    assert_eq!(
        snapshot(&path, true).runs[0].times.finished,
        Some(NOW - dashboard::DONE_AFTER)
    );
    assert_eq!(snapshot(&path, false).hidden.done, 1);
    st.run = "T-00000000000000000000000002".into();
    save(&common, &st, NOW - 100);
    state::append_log(
        &state::run_dir(&common, &st.run),
        &json!({"ts":NOW-50,"request":{"op":"done"},"reply":{"ok":true,"finished":true}}),
    )
    .unwrap();
    assert_eq!(snapshot(&path, true).runs[0].run, st.run);
}

#[test]
fn only_waiting_rows_have_a_waiting_since() {
    let (path, common, mut st) = fixture("dashboard-done-wait");
    st.status = RunStatus::Finished;
    st.waiting_for = WaitingFor::Owner;
    save(&common, &st, NOW);
    assert_eq!(snapshot(&path, true).runs[0].times.waiting_since, None);
    st.status = RunStatus::Open;
    st.questions = vec![
        serde_json::from_value(json!({"id":"handover-build","text":"Retry?","options":[]}))
            .unwrap(),
    ];
    save(&common, &st, NOW);
    assert_eq!(snapshot(&path, true).runs[0].times.waiting_since, None);
}

#[test]
fn broken_repo_list_warns_but_keeps_the_current_repo() {
    let (path, _, _) = fixture("dashboard-broken-list");
    let list = path.join("repos.json");
    std::fs::write(&list, "broken JSON").unwrap();
    let result = dashboard::collect(&path, Some(&list), false, NOW);
    assert!(result.is_ok(), "{result:?}");
    let view = result.unwrap();
    assert_eq!(view.runs.len(), 1);
    let json = serde_json::to_value(&view).unwrap();
    assert_eq!(json["warnings"][0]["code"], "repos-unreadable");
    assert!(
        json["warnings"][0]["next"]
            .as_str()
            .unwrap()
            .contains("repos.json")
    );
    let plain = dashboard::plain(&view);
    assert!(plain.lines().next().unwrap().starts_with("warning:"));
    assert!(plain.contains("Started at"));
    assert!(plain.contains("Working and idle (1)"));
    assert_eq!(plain.lines().filter(|l| l.contains("P4")).count(), 1);
    assert!(plain.contains("repos-unreadable"));
    assert!(!plain.as_bytes().contains(&27));
    assert_eq!(std::fs::read_to_string(list).unwrap(), "broken JSON");
}

#[test]
fn named_repo_list_never_archives_or_replaces_another_file() {
    let (path, common, _) = fixture("dashboard-named-list");
    // A file that is not a list keeps its bytes and its name; nothing is archived.
    let other = path.join("profile");
    std::fs::write(&other, "export PATH=/usr/bin\n").unwrap();
    let error = repos::add_named(&other, &common).unwrap_err();
    assert!(error.to_string().contains("ADLC_NEXT_REPOS"), "{error}");
    assert_eq!(
        std::fs::read_to_string(&other).unwrap(),
        "export PATH=/usr/bin\n"
    );
    let names: Vec<_> = std::fs::read_dir(&path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("profile"))
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(names.contains(&"profile.lock".to_string()), "{names:?}");
    // A folder is not a regular file.
    let folder = path.join("folder");
    std::fs::create_dir(&folder).unwrap();
    assert!(repos::add_named(&folder, &common).is_err());
    assert!(folder.is_dir());
    #[cfg(unix)]
    {
        let link = path.join("link.json");
        let target = path.join("target.json");
        std::fs::write(&target, json!({"repos":[]}).to_string()).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(repos::add_named(&link, &common).is_err());
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
    // A valid list, or no file yet, is updated.
    let list = path.join("named.json");
    repos::add_named(&list, &common).unwrap();
    assert_eq!(repos::read(&list).unwrap(), vec![common.clone()]);
    // An existing file at the temporary name is never truncated or removed.
    let other_list = path.join("other.json");
    std::fs::write(&other_list, json!({"repos":[]}).to_string()).unwrap();
    std::fs::write(path.join("other.json.tmp"), "kept").unwrap();
    assert!(repos::add_named(&other_list, &common).is_err());
    assert_eq!(
        std::fs::read_to_string(path.join("other.json.tmp")).unwrap(),
        "kept"
    );
    assert!(repos::read(&other_list).unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn a_fifo_run_log_does_not_block_collection() {
    let (path, common, st) = fixture("dashboard-fifo-log");
    let log = state::run_dir(&common, &st.run).join("log.jsonl");
    let _ = std::fs::remove_file(&log);
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&log)
            .status()
            .unwrap()
            .success()
    );
    let (sender, receiver) = std::sync::mpsc::channel();
    let cwd = path.to_path_buf();
    std::thread::spawn(move || {
        let _ = sender.send(
            dashboard::collect(&cwd, None, false, NOW)
                .map(|view| view.runs.len())
                .ok(),
        );
    });
    let runs = receiver
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("a FIFO log must not block the dashboard");
    // The FIFO reads as no log, the same as an empty one.
    std::fs::remove_file(&log).unwrap();
    std::fs::write(&log, "").unwrap();
    let empty = dashboard::collect(&path, None, false, NOW)
        .unwrap()
        .runs
        .len();
    assert_eq!(runs, Some(empty));
}

#[test]
fn unreadable_index_warning_names_the_io_fix_not_json_repair() {
    let (path, _, _) = fixture("dashboard-index-io-warning");
    let list = path.join("repos.json");
    std::fs::create_dir(&list).unwrap();
    let view = dashboard::collect(&path, Some(&list), false, NOW).unwrap();
    assert_eq!(view.runs.len(), 1);
    assert_eq!(view.warnings.len(), 1);
    let warning = &view.warnings[0];
    assert_eq!(warning.code, "repos-unreadable");
    assert!(
        warning.next.contains(list.to_str().unwrap()),
        "{}",
        warning.next
    );
    assert!(warning.next.contains("I/O"), "{}", warning.next);
    assert!(!warning.next.contains("JSON"), "{}", warning.next);
    assert!(!warning.next.contains("start a run"), "{}", warning.next);
    assert!(list.is_dir());
}

#[test]
fn corrupt_index_backups_are_unique_and_preserve_older_files() {
    let (path, common, _) = fixture("dashboard-index-backup-history");
    let list = path.join("repos.json");
    let legacy = path.join("repos.json.bad");
    std::fs::write(&legacy, "Earlier preserved list").unwrap();
    let corrupt = [
        "First broken list",
        "Second broken list",
        "Third broken list",
    ];
    for bytes in corrupt {
        std::fs::write(&list, bytes).unwrap();
        repos::add_at(&list, &common).unwrap();
        assert_eq!(repos::read(&list).unwrap(), vec![common.clone()]);
        assert_eq!(
            std::fs::read_to_string(&legacy).unwrap(),
            "Earlier preserved list"
        );
    }
    let mut archived: Vec<_> = std::fs::read_dir(&path)
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("repos.json.bad-")
        })
        .map(|entry| std::fs::read_to_string(entry.path()).unwrap())
        .collect();
    archived.sort();
    let mut expected = corrupt.map(str::to_owned).to_vec();
    expected.sort();
    assert_eq!(archived, expected);
}

#[test]
fn held_repository_lock_does_not_block_start() {
    use std::{
        fs::OpenOptions,
        time::{Duration, Instant},
    };
    let path = support::scratch_repo("dashboard-held-lock");
    let list = path.join("repos.json");
    let bytes = b"{\"repos\":[]}\n";
    std::fs::write(&list, bytes).unwrap();
    // Hold both names so the retry regression is independent of the lock-name fix.
    let old_lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(list.with_extension("lock"))
        .unwrap();
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.join("repos.json.lock"))
        .unwrap();
    old_lock.lock().unwrap();
    lock.lock().unwrap();
    let mut child = support::command()
        .current_dir(&path)
        .args(["start", "Synthetic locked registration"])
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .env("ADLC_NEXT_REPOS", &list)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let timely = loop {
        if child.try_wait().unwrap().is_some() {
            break true;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            break false;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let out = child.wait_with_output().unwrap();
    assert!(
        timely,
        "start blocked on the optional repository list: {out:?}"
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(std::fs::read(&list).unwrap(), bytes);
}

#[test]
fn repository_lock_name_appends_to_the_full_path() {
    let (path, common, _) = fixture("dashboard-lock-name");
    let list = path.join("custom.index.json");
    repos::add_at(&list, &common).unwrap();
    assert!(path.join("custom.index.json.lock").exists());
    assert!(!path.join("custom.index.lock").exists());
}

#[test]
fn relative_repo_override_is_resolved_when_read() {
    const CHILD: &str = "ADLC_TEST_RELATIVE_REPOS";
    if std::env::var_os(CHILD).is_some() {
        assert_eq!(
            repos::configured_path().unwrap(),
            std::env::current_dir().unwrap().join("personal/repos.json")
        );
        return;
    }
    let path = support::scratch_repo("dashboard-relative-list");
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "dashboard::relative_repo_override_is_resolved_when_read",
            "--nocapture",
        ])
        .current_dir(&path)
        .env(CHILD, "1")
        .env("ADLC_NEXT_REPOS", "personal/repos.json")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    adlc_conformance::test_env::assert_ran_one_test(&out);
}

#[cfg(unix)]
#[test]
fn delete_run_removes_worktree_branch_and_state_folder() {
    let (path, common, mut st) = fixture("dashboard-delete-run");
    let git = |args: &[&str]| {
        let out = adlc_conformance::test_env::git()
            .current_dir(&path)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    git(&["commit", "--allow-empty", "-qm", "Synthetic base"]);
    let worktree = path.join("linked");
    git(&[
        "worktree",
        "add",
        "-qb",
        "topic",
        worktree.to_str().unwrap(),
    ]);
    let worktree = worktree.canonicalize().unwrap();
    st.branch = Some("topic".into());
    st.status = RunStatus::Stopped;
    save(&common, &st, NOW - 60_000);
    let view = dashboard::collect(&worktree, None, true, NOW).unwrap();
    let row = view.runs.iter().find(|row| row.run == RUN).unwrap();
    assert_eq!(row.folder.as_deref(), Some(worktree.as_path()));
    assert!(state::run_dir(&common, RUN).exists());
    dashboard::delete_run(row).unwrap();
    assert!(!worktree.exists());
    assert!(!state::run_dir(&common, RUN).exists());
    assert!(!git(&["branch", "--list", "topic"]).contains("topic"));
    assert!(
        dashboard::collect(&path, None, true, NOW)
            .unwrap()
            .runs
            .is_empty()
    );
}

#[cfg(unix)]
#[test]
fn delete_run_keeps_the_main_checkout_and_its_branch() {
    let (path, common, mut st) = fixture("dashboard-delete-main");
    adlc_conformance::test_env::git()
        .current_dir(&path)
        .args(["commit", "--allow-empty", "-qm", "Synthetic base"])
        .output()
        .unwrap();
    let branch = git::discover(&path).unwrap().branch.unwrap();
    st.branch = Some(branch.clone());
    st.status = RunStatus::Stopped;
    save(&common, &st, NOW - 60_000);
    let view = dashboard::collect(&path, None, true, NOW).unwrap();
    let row = view.runs.iter().find(|row| row.run == RUN).unwrap();
    dashboard::delete_run(row).unwrap();
    assert!(path.join(".git").exists());
    assert!(!state::run_dir(&common, RUN).exists());
    let branches = adlc_conformance::test_env::git()
        .current_dir(&path)
        .args(["branch", "--list", &branch])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&branches.stdout).contains(&branch));
}

#[cfg(unix)]
#[test]
fn stopped_and_old_done_runs_do_not_open_the_log() {
    use std::time::{Duration, Instant};
    const CHILD: &str = "ADLC_TEST_SKIP_LOG";
    if let Ok(mode) = std::env::var(CHILD) {
        let (path, common, mut st) = fixture("dashboard-skipped-log");
        st.status = if mode == "stopped" {
            RunStatus::Stopped
        } else {
            RunStatus::Finished
        };
        save(&common, &st, NOW - 10);
        let dir = state::run_dir(&common, RUN);
        let old = std::time::UNIX_EPOCH + Duration::from_millis(NOW - dashboard::DONE_AFTER);
        std::fs::File::open(dir.join("state.json"))
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(old))
            .unwrap();
        std::fs::remove_file(dir.join("log.jsonl")).unwrap();
        assert!(
            std::process::Command::new("mkfifo")
                .arg(dir.join("log.jsonl"))
                .status()
                .unwrap()
                .success()
        );
        let view = snapshot(&path, false);
        assert!(view.runs.is_empty());
        assert_eq!(view.hidden.done, usize::from(mode == "done"));
        assert_eq!(view.hidden.stopped, usize::from(mode == "stopped"));
        std::fs::remove_file(dir.join("log.jsonl")).unwrap();
        state::append_log(
            &dir,
            &json!({"ts":NOW-10,"request":{"op":"done"},"reply":{"ok":true,"finished":true}}),
        )
        .unwrap();
        // With all runs, an old stopped run shows as well as an old done run.
        assert_eq!(snapshot(&path, true).runs.len(), 1);
        return;
    }
    for mode in ["stopped", "done"] {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "dashboard::stopped_and_old_done_runs_do_not_open_the_log",
                "--nocapture",
            ])
            .env(CHILD, mode)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let timely = loop {
            if child.try_wait().unwrap().is_some() {
                break true;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                break false;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let out = child.wait_with_output().unwrap();
        assert!(timely, "{mode} opened the FIFO log: {out:?}");
        assert!(out.status.success(), "{out:?}");
        adlc_conformance::test_env::assert_ran_one_test(&out);
    }
}

#[cfg(unix)]
#[test]
fn non_utf8_paths_serialize_lossily_and_have_panic_free_keys() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let (path, _, _) = fixture("dashboard-non-utf8");
    let mut view = snapshot(&path, true);
    let invalid = PathBuf::from(OsString::from_vec(b"/synthetic/\xff".to_vec()));
    view.repos[0].common_dir = invalid.clone();
    let row = &mut view.runs[0];
    row.common_dir = invalid.clone();
    row.folder = Some(invalid.clone());
    row.open = Some(dashboard::Open {
        command: vec!["opencode".into(), "--session".into(), "s".into()],
        cwd: invalid.clone(),
    });
    let key = row.key();
    assert!(!key.is_empty());
    let json = serde_json::to_value(&view).unwrap();
    for value in [
        &json["repos"][0]["commonDir"],
        &json["runs"][0]["commonDir"],
        &json["runs"][0]["folder"],
        &json["runs"][0]["open"]["cwd"],
    ] {
        assert_eq!(value, invalid.to_string_lossy().as_ref());
    }
}

mod opencode_data {
    use super::*;
    use adlc::dashboard::opencode;
    use adlc_conformance::test_paths::fixture_path;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        sync::{Arc, Mutex},
        time::Duration,
    };

    /// Limits that no answer of a fake server reaches, so a busy machine cannot end a request.
    const GENEROUS: opencode::Limits = opencode::Limits {
        request: Duration::from_secs(60),
        total: Duration::from_secs(600),
        patient: Duration::from_secs(60),
    };

    /// A request limit that a held reply always passes. Only a request that gets no answer
    /// uses it, so its length changes how long the test takes, never its result.
    const SHORT: Duration = Duration::from_millis(100);

    /// The registered process must exist, so the fakes register this test process.
    fn pid() -> u64 {
        u64::from(std::process::id())
    }

    fn secret() -> String {
        format!("pw-{}-synthetic", std::process::id())
    }

    fn reply(status: &str, body: &Value) -> String {
        let body = body.to_string();
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    /// A loopback server. `route` maps a path to a reply, or `None` to stay silent until the
    /// client hangs up. It returns the port and the request heads it saw.
    fn fake(
        route: impl Fn(&str) -> Option<String> + Send + 'static,
    ) -> (u16, Arc<Mutex<Vec<String>>>) {
        fake_with(move |path, _| route(path))
    }

    /// Like [`fake`], but `route` also gets the request head.
    fn fake_with(
        route: impl Fn(&str, &str) -> Option<String> + Send + 'static,
    ) -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let heads = Arc::new(Mutex::new(Vec::new()));
        let seen = heads.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                    head.push_str(&line);
                    line.clear();
                }
                // A request body follows the head after a blank line.
                let length = head
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|n| n.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                if length > 0 {
                    let mut body = vec![0; length];
                    if std::io::Read::read_exact(&mut reader, &mut body).is_ok() {
                        head.push_str("\r\n");
                        head.push_str(&String::from_utf8_lossy(&body));
                    }
                }
                let path = head.split(' ').nth(1).unwrap_or("").to_owned();
                let answer = route(&path, &head);
                seen.lock().unwrap().push(head);
                match answer {
                    Some(text) => {
                        let _ = stream.write_all(text.as_bytes());
                    }
                    None => {
                        let _ = std::io::copy(&mut reader, &mut std::io::sink());
                    }
                }
            }
        });
        (port, heads)
    }

    fn register(dir: &Path, port: u16, pid: u64, password: Option<&str>) -> PathBuf {
        let file = dir.join("opencode/service.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mut value = json!({"url":format!("http://127.0.0.1:{port}"),"pid":pid});
        if let Some(password) = password {
            value["password"] = json!(password);
        }
        std::fs::write(&file, value.to_string()).unwrap();
        file
    }

    fn healthy() -> impl Fn(&str) -> Option<String> {
        move |path| {
            Some(match path {
                "/api/info" => reply("200 OK", &json!({"version":"2.0.0","pid":pid()})),
                "/api/session/s1" => reply("200 OK", &json!({"data":{}})),
                _ => reply("404 Not Found", &json!({"_tag":"SessionNotFoundError"})),
            })
        }
    }

    /// The JSON body of the request whose head names `method` and `path`.
    fn body_of(heads: &[String], method: &str, path: &str) -> Value {
        let head = heads
            .iter()
            .find(|head| head.starts_with(&format!("{method} {path} ")))
            .unwrap_or_else(|| panic!("no {method} {path}: {heads:?}"));
        let (_, body) = head.split_once("\r\n\r\n").unwrap_or(("", "null"));
        serde_json::from_str(body).unwrap()
    }

    #[test]
    fn owner_actions_send_and_read_the_session_api() {
        let _limits = GENEROUS.install();
        let messages = json!({"data": [
            {"type":"assistant","time":{"created":3000,"completed":4000},
             "content":[{"type":"reasoning","text":"hidden"},{"type":"text","text":"Done with step one."}]},
            {"type":"user","time":{"created":2000},"text":"ETA?"},
            {"type":"synthetic","time":{"created":1500},"text":"plugin note"},
            {"type":"user","time":{"created":1000},"text":"Fix the thing"},
        ]});
        let first = json!({"data":[{"id":"m1"}],"cursor":{"next":"c 2"}});
        let last = json!({"data":[{"id":"m2"}],"cursor":{"next":null}});
        let (port, heads) = fake_with(move |path, head| {
            Some(match path {
                "/api/info" => reply("200 OK", &json!({"version":"2.0.0","pid":pid()})),
                // A repository whose OpenCode has no ADLC plugin gets a session without the command.
                "/api/session" if head.contains("/work/bare") => {
                    reply("200 OK", &json!({"data":{"id":"s8"}}))
                }
                "/api/session/s1/message?limit=12&order=desc" => reply("200 OK", &messages),
                "/api/session/s1" => reply("200 OK", &json!({"data":{"id":"s1","title":"T"}})),
                "/api/session/s1/message?limit=50&order=asc" => reply("200 OK", &first),
                "/api/session/s1/message?limit=50&cursor=c%202" => reply("200 OK", &last),
                "/api/session/s1/prompt" => reply("200 OK", &json!({})),
                "/api/session/s2/prompt" => reply("409 Conflict", &json!({})),
                "/api/session" => reply("200 OK", &json!({"data":{"id":"s9"}})),
                "/api/session/s9/command" => reply("200 OK", &json!({})),
                _ => reply("404 Not Found", &json!({"_tag":"NotFound"})),
            })
        });
        let dir = support::scratch_repo("dashboard-opencode-actions");
        let file = register(&dir, port, pid(), None);
        let mut server = opencode::Server::discover_at(&file).unwrap();

        // The chat comes newest first; it keeps the owner's and the agent's text, oldest first,
        // without the request, synthetic messages or reasoning.
        let chat = server.chat("s1", "Fix the thing").unwrap();
        let shown: Vec<_> = chat
            .messages
            .iter()
            .map(|m| (m.speaker, m.at, m.text.as_str()))
            .collect();
        use adlc::dashboard::chat::Speaker;
        assert_eq!(
            shown,
            [
                (Speaker::You, 2000, "ETA?"),
                (Speaker::Agent, 4000, "Done with step one."),
            ]
        );

        // An export holds the session record and every page of messages, oldest first.
        server.renew();
        let export = server.export("s1").unwrap();
        assert_eq!(
            export,
            json!({"session":{"id":"s1","title":"T"},"messages":[{"id":"m1"},{"id":"m2"}]})
        );

        // A message waits in the session's queue. A busy session refuses it.
        server.renew();
        assert_eq!(server.prompt("s1", "ETA?"), Ok(()));
        assert_eq!(
            body_of(&heads.lock().unwrap(), "POST", "/api/session/s1/prompt"),
            json!({"text":"ETA?","delivery":"queue"})
        );
        server.renew();
        assert!(server.prompt("s2", "ETA?").unwrap_err().contains("busy"));
        // An id that is not plain is never sent.
        assert!(server.prompt("s1/../x", "ETA?").is_err());
        assert!(server.chat("s1?x", "").is_none());

        // A new request opens a session in the repository and runs /adlc-next there.
        server.renew();
        let folder = fixture_path("/work/repo");
        assert_eq!(
            server.start_request(Path::new(&folder), "add a button"),
            Ok("s9".to_owned())
        );
        let heads = heads.lock().unwrap();
        assert_eq!(
            body_of(&heads, "POST", "/api/session"),
            json!({"location":{"directory":folder}})
        );
        assert_eq!(
            body_of(&heads, "POST", "/api/session/s9/command"),
            json!({"command":"adlc-next","arguments":"add a button","delivery":"queue"})
        );
        assert!(
            !heads.iter().any(|head| head.contains("s1/../x")),
            "{heads:?}"
        );
        drop(heads);
        server.renew();
        let error = server
            .start_request(Path::new(&fixture_path("/work/bare")), "add a button")
            .unwrap_err();
        assert!(error.contains("Install the ADLC plugin"), "{error}");
    }

    #[test]
    fn registration_accepts_only_loopback_http() {
        let parse =
            |url: &str| opencode::parse_registration(&json!({"url":url,"pid":1}).to_string());
        for url in [
            "http://127.0.0.1:4096",
            "http://127.0.0.1:4096/",
            "http://localhost:1",
            "http://[::1]:4096",
        ] {
            assert!(parse(url).is_some(), "{url}");
        }
        for url in [
            "https://127.0.0.1:4096",
            "http://192.0.2.1:4096",
            "http://example.test:4096",
            "http://127.0.0.1",
            "http://127.0.0.1:0",
            "http://127.0.0.1:4096/base",
            "http://user@127.0.0.1:4096",
            "http://127.0.0.1:+80",
            "http://::1:4096",
        ] {
            assert!(parse(url).is_none(), "{url}");
        }
        for text in [
            r#"{"url":"http://127.0.0.1:4096"}"#,
            r#"{"url":"http://127.0.0.1:4096","pid":0}"#,
            r#"{"url":"http://127.0.0.1:4096","pid":1,"password":7}"#,
        ] {
            assert!(opencode::parse_registration(text).is_none(), "{text}");
        }
        let text = json!({"url":"http://127.0.0.1:4096","pid":1,"password":secret()}).to_string();
        let shown = format!("{:?}", opencode::parse_registration(&text).unwrap());
        assert!(!shown.contains(&secret()), "{shown}");
    }

    #[test]
    fn registration_path_follows_xdg_state_home() {
        let home = PathBuf::from(fixture_path("/home/example"));
        let home = home.as_path();
        let default = home.join(".local/state/opencode/service.json");
        assert_eq!(
            opencode::registration_path(None, Some(home)),
            Some(default.clone())
        );
        assert_eq!(
            opencode::registration_path(Some(""), Some(home)),
            Some(default)
        );
        assert_eq!(
            opencode::registration_path(Some(&fixture_path("/state")), Some(home)),
            Some(PathBuf::from(fixture_path("/state/opencode/service.json")))
        );
        assert_eq!(
            opencode::registration_path(Some("relative"), Some(home)),
            None
        );
    }

    #[test]
    fn a_matching_server_answers_for_its_sessions_and_gets_the_password() {
        let _limits = GENEROUS.install();
        let (port, heads) = fake(healthy());
        let dir = support::scratch_repo("dashboard-opencode-load");
        let file = register(&dir, port, pid(), Some(&secret()));
        let ids = vec!["s1".to_owned(), "s2".to_owned()];
        let infos = opencode::load_info_at(&file, &ids).unwrap();
        assert_eq!(infos["s1"].gone, Some(false));
        assert_eq!(infos["s2"].gone, Some(true));
        let heads = heads.lock().unwrap();
        // The info request, one request per session and one status request.
        assert_eq!(heads.len(), 4);
        // The first probe carries no password. The server answered it, so it gets the rest.
        assert!(!heads[0].to_lowercase().contains("authorization"));
        assert!(
            heads[1..]
                .iter()
                .all(|h| h.to_lowercase().contains("authorization: basic"))
        );
    }

    /// A server that answers only requests with the password, and 401 to the rest.
    fn guarded() -> impl Fn(&str, &str) -> Option<String> {
        move |path, head| {
            if !head.to_lowercase().contains("authorization: basic") {
                return Some(reply("401 Unauthorized", &json!({})));
            }
            healthy()(path)
        }
    }

    #[test]
    fn a_guarded_server_gets_the_password_only_from_its_own_process() {
        let _limits = GENEROUS.install();
        let dir = support::scratch_repo("dashboard-opencode-guarded");
        let ids = vec!["s1".to_owned()];
        // This test process holds the listener, so it is the registered server.
        let (port, heads) = fake_with(guarded());
        let file = register(&dir, port, pid(), Some(&secret()));
        assert_eq!(
            opencode::load_info_at(&file, &ids).unwrap()["s1"].gone,
            Some(false)
        );
        {
            let heads = heads.lock().unwrap();
            assert!(!heads[0].to_lowercase().contains("authorization"));
            assert!(heads[1].to_lowercase().contains("authorization: basic"));
        }
        if opencode::owns_listener(pid(), port).is_none() {
            return;
        }
        assert_eq!(opencode::owns_listener(pid(), port), Some(true));
        // Another live process that does not hold the port never gets the password.
        let mut other = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let (port, heads) = fake_with(guarded());
        let file = register(&dir, port, u64::from(other.id()), Some(&secret()));
        assert_eq!(opencode::load_info_at(&file, &ids), None);
        let _ = other.kill();
        let _ = other.wait();
        let heads = heads.lock().unwrap();
        assert_eq!(heads.len(), 1, "{heads:?}");
        assert!(!heads[0].to_lowercase().contains("authorization"));
    }

    #[test]
    fn an_open_server_gets_the_password_only_from_its_own_process() {
        let _limits = GENEROUS.install();
        let dir = support::scratch_repo("dashboard-opencode-open-owner");
        let ids = vec!["s1".to_owned()];
        // Another live process that does not hold the port. The fake copies its pid into the
        // info reply, as any program on a reused port can.
        let mut other = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let other_pid = u64::from(other.id());
        let (port, heads) = fake(move |path| {
            Some(match path {
                "/api/info" => reply("200 OK", &json!({"version":"2.0.0","pid":other_pid})),
                "/api/session/s1" => reply("200 OK", &json!({"data":{}})),
                _ => reply("404 Not Found", &json!({"_tag":"SessionNotFoundError"})),
            })
        });
        if opencode::owns_listener(pid(), port).is_none() {
            let _ = other.kill();
            let _ = other.wait();
            return;
        }
        let file = register(&dir, port, other_pid, Some(&secret()));
        let loaded = opencode::load_info_at(&file, &ids);
        let _ = other.kill();
        let _ = other.wait();
        assert_eq!(loaded, None);
        let heads = heads.lock().unwrap();
        assert_eq!(heads.len(), 1, "{heads:?}");
        assert!(
            heads
                .iter()
                .all(|h| !h.to_lowercase().contains("authorization"))
        );
    }

    #[test]
    fn a_wrong_stopped_or_unlinked_server_gets_no_answers() {
        let _limits = GENEROUS.install();
        let dir = support::scratch_repo("dashboard-opencode-refuse");
        let (port, heads) = fake(healthy());
        let ids = vec!["s1".to_owned()];
        let other = register(&dir, port, pid() + 1, None);
        assert_eq!(opencode::load_info_at(&other, &ids), None);
        if Path::new("/proc/self").exists() {
            let stale = register(&dir, port, u64::from(u32::MAX), Some(&secret()));
            let before = heads.lock().unwrap().len();
            assert_eq!(opencode::load_info_at(&stale, &ids), None);
            assert_eq!(
                heads.lock().unwrap().len(),
                before,
                "no request for a dead pid"
            );
        }
        let target = register(&dir, port, pid(), None);
        #[cfg(unix)]
        {
            let link = dir.join("link.json");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert_eq!(opencode::load_info_at(&link, &ids), None);
            let fifo = dir.join("fifo.json");
            let made = std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap();
            assert!(made.success());
            assert_eq!(opencode::load_info_at(&fifo, &ids), None);
        }
        assert!(opencode::load_info_at(&target, &ids).is_some());
    }

    #[test]
    fn a_failing_or_silent_server_leaves_sessions_unknown_within_the_budget() {
        let _limits = GENEROUS.install();
        let dir = support::scratch_repo("dashboard-opencode-fail");
        let ids: Vec<String> = (0..40).map(|i| format!("s{i}")).collect();

        // Each session request spends a third of the total budget on the manual clock and gets
        // no reply. The budget ends the load after three of the 40 sessions, before the status
        // request.
        let clock = adlc_base::clock::Manual::new();
        let _clock = clock.install();
        let spend = clock.clone();
        let (port, heads) = fake(move |path| {
            if path == "/api/info" {
                return Some(reply("200 OK", &json!({"version":"2.0.0","pid":pid()})));
            }
            spend.advance(GENEROUS.total / 3);
            Some(String::new())
        });
        let file = register(&dir, port, pid(), None);
        assert_eq!(
            opencode::load_info_at(&file, &ids),
            Some(Default::default())
        );
        let paths: Vec<String> = heads
            .lock()
            .unwrap()
            .iter()
            .map(|head| head.split(' ').nth(1).unwrap_or("").to_owned())
            .collect();
        assert_eq!(
            paths,
            [
                "/api/info",
                "/api/session/s0",
                "/api/session/s1",
                "/api/session/s2"
            ]
        );

        // A silent server holds a request until its limit ends it.
        let (port, heads) = fake(|path| {
            (path == "/api/info").then(|| reply("200 OK", &json!({"version":"2.0.0","pid":pid()})))
        });
        let file = register(&dir, port, pid(), None);
        let server = opencode::Server::discover_at(&file).unwrap();
        let _short = opencode::Limits {
            request: SHORT,
            ..GENEROUS
        }
        .install();
        assert!(server.chat("s1", "").is_none());
        assert_eq!(heads.lock().unwrap().len(), 2);
        drop(_short);

        let (port, _) = fake(|path| {
            Some(if path == "/api/info" {
                reply("200 OK", &json!({"version":"2.0.0","pid":pid()}))
            } else {
                reply(
                    "500 Internal Server Error",
                    &json!({"data":{"title":"Nine"}}),
                )
            })
        });
        let file = register(&dir, port, pid(), None);
        assert_eq!(
            opencode::load_info_at(&file, &ids),
            Some(Default::default())
        );
    }

    #[test]
    fn cli_shows_no_cost() {
        let (path, _, _) = fixture("dashboard-opencode-cli");
        let open = snapshot(&path, false).runs[0].session.open.clone();
        let wanted = format!("/api/session/{open}");
        let (port, _) = fake(move |p| {
            Some(match p {
                "/api/info" => reply("200 OK", &json!({"version":"2.0.0","pid":pid()})),
                p if p == wanted => reply("200 OK", &json!({"data":{"cost":1200.43}})),
                _ => reply("500 Internal Server Error", &json!({})),
            })
        });
        let dashboard = |args: &[&str]| {
            support::command()
                .current_dir(&path)
                .args(args)
                .env("ADLC_NEXT_REPOS", "")
                .env("HOME", &path)
                .env("USERPROFILE", &path)
                .env("XDG_STATE_HOME", path.join("state"))
                .env("COLUMNS", "160")
                .output()
                .unwrap()
        };
        let none = dashboard(&["dashboard", "--once"]);
        let text = String::from_utf8_lossy(&none.stdout);
        assert!(!text.contains("Cost") && !text.contains("N/A"), "{text}");
        let json = dashboard(&["dashboard", "--json"]);
        let value: Value = serde_json::from_slice(&json.stdout).unwrap();
        let session = value["runs"][0]["session"].as_object().unwrap();
        assert!(!session.contains_key("cost"), "{session:?}");
        assert!(!session.contains_key("costPartial"), "{session:?}");

        register(&path.join("state"), port, pid(), Some(&secret()));
        let table = dashboard(&["dashboard", "--once"]);
        let text = String::from_utf8_lossy(&table.stdout);
        assert!(table.status.success(), "{table:?}");
        assert!(!text.contains("Cost"), "{text}");
        assert!(!text.contains("$1,200.43"), "{text}");
        let json = dashboard(&["dashboard", "--json"]);
        let value: Value = serde_json::from_slice(&json.stdout).unwrap();
        let session = value["runs"][0]["session"].as_object().unwrap();
        assert!(!session.contains_key("cost"), "{session:?}");
        assert!(!session.contains_key("costPartial"), "{session:?}");
        assert!(!String::from_utf8_lossy(&json.stdout).contains("1200.43"));
        for output in [&table.stdout, &json.stdout, &table.stderr, &json.stderr] {
            assert!(!String::from_utf8_lossy(output).contains(&secret()));
        }
    }

    #[test]
    fn session_title_comes_with_the_session_reply() {
        let _limits = GENEROUS.install();
        let (port, heads) = fake(|path| {
            Some(match path {
                "/api/info" => reply("200 OK", &json!({"version":"2.0.0","pid":pid()})),
                "/api/session/s1" => reply(
                    "200 OK",
                    &json!({"data":{"title":"  Fix\u{1b}[2J the\nrows "}}),
                ),
                "/api/session/s2" => reply("200 OK", &json!({"data":{"title":"Only a name"}})),
                "/api/session/s3" => reply("200 OK", &json!({"data":{"title":""}})),
                "/api/session/s4" => reply("200 OK", &json!({"data":{"title":7}})),
                "/api/session/s5" => reply("200 OK", &json!({"data":{}})),
                _ => reply("500 Internal Server Error", &json!({})),
            })
        });
        let dir = support::scratch_repo("dashboard-opencode-title");
        let file = register(&dir, port, pid(), None);
        let ids: Vec<String> = (1..=6).map(|i| format!("s{i}")).collect();
        let infos = opencode::load_info_at(&file, &ids).unwrap();
        // Control characters become spaces, and the name is trimmed.
        assert_eq!(infos["s1"].title.as_deref(), Some("Fix [2J the rows"));
        assert_eq!(infos["s1"].gone, Some(false));
        assert_eq!(infos["s1"].busy, None);
        assert_eq!(infos["s2"].title.as_deref(), Some("Only a name"));
        // An empty or non-text title leaves the name unknown.
        assert_eq!(infos["s3"].title, None);
        assert_eq!(infos["s4"].title, None);
        // A reply without a title gives only that the session exists.
        assert_eq!(
            infos["s5"],
            opencode::Info {
                gone: Some(false),
                ..Default::default()
            }
        );
        // A failed reply gives nothing.
        assert!(!infos.contains_key("s6"));
        assert_eq!(
            opencode::titles(&infos).keys().collect::<Vec<_>>(),
            ["s1", "s2"]
        );
        // One info request, one request per session, then one status request.
        assert_eq!(heads.lock().unwrap().len(), 2 + ids.len());
    }

    #[test]
    fn a_live_refresh_shows_the_server_session_name_after_the_repository() {
        let _limits = GENEROUS.install();
        let (path, _, _) = fixture("dashboard-opencode-live-name");
        let mut snap = snapshot(&path, false);
        let open = snap.runs[0].session.open.clone();
        let wanted = format!("/api/session/{open}");
        let (port, _) = fake(move |p| {
            Some(match p {
                "/api/info" => reply("200 OK", &json!({"version":"2.0.0","pid":pid()})),
                p if p == wanted => reply(
                    "200 OK",
                    &json!({"data":{"title":"Synthetic live name","cost":1200.43}}),
                ),
                _ => reply("500 Internal Server Error", &json!({})),
            })
        });
        let file = register(&path.join("state"), port, pid(), None);
        let ids = opencode::session_ids(&snap.runs);
        assert_eq!(ids, std::slice::from_ref(&open));
        let infos = opencode::load_info_at(&file, &ids).unwrap();
        opencode::apply(&mut snap.runs, &infos);
        let mut view = dashboard::view::View::new(snap, false);
        view.set_titles(opencode::titles(&infos));
        let style = dashboard::render::Style {
            color: false,
            bold: false,
            emoji: false,
            cursor_moves: false,
        };
        let screen = view.draw(200, 24, style);
        let header = screen.lines().find(|l| l.contains("Repo")).unwrap();
        let at = |text: &str, part: &str| {
            text.find(part)
                .unwrap_or_else(|| panic!("{part}: {screen:?}"))
        };
        assert!(at(header, "Repo") < at(header, "Session"), "{screen:?}");
        assert!(at(header, "Session") < at(header, "Phase"), "{screen:?}");
        assert!(
            !screen.contains("Cost") && !screen.contains("1,200"),
            "{screen:?}"
        );
        let line = screen
            .lines()
            .find(|l| l.contains("Synthetic live name"))
            .unwrap_or_else(|| panic!("{screen:?}"));
        // The selected row starts with a reverse-video mark. Drop it to compare columns.
        let line = line.replace("\x1b[7m", "").replace("\x1b[27m", "");
        let line = line.as_str();
        assert_eq!(
            at(line, "Synthetic live name"),
            at(header, "Session"),
            "{screen:?}"
        );
    }

    #[test]
    fn activity_comes_from_the_session_reply_and_the_status_list() {
        let _limits = GENEROUS.install();
        let (port, heads) = fake(|path| {
            Some(match path {
                "/api/info" => reply("200 OK", &json!({"version":"2.0.0","pid":pid()})),
                "/api/session/busy" | "/api/session/retry" | "/api/session/idle"
                | "/api/session/unlisted" | "/api/session/odd" => {
                    reply("200 OK", &json!({"data":{}}))
                }
                "/api/session/gone" => {
                    reply("404 Not Found", &json!({"_tag":"SessionNotFoundError"}))
                }
                "/api/session/gone-classic" => reply(
                    "404 Not Found",
                    &json!({"name":"NotFoundError","data":{"message":"not found"}}),
                ),
                // A 404 that does not name a missing session says nothing.
                "/api/session/route" => reply("404 Not Found", &json!({"error":"no route"})),
                "/api/session/plain" => {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nNot Found"
                        .to_owned()
                }
                "/api/session/broken" => reply("500 Internal Server Error", &json!({})),
                "/session/status" => reply(
                    "200 OK",
                    &json!({
                        "busy":{"type":"busy"},
                        "retry":{"type":"retry","attempt":2,"message":"rate limit","next":1},
                        "idle":{"type":"idle"},
                        "odd":{"type":"sleeping"},
                        "broken":{"type":"busy"},
                        "other":{"type":"busy"}
                    }),
                ),
                _ => reply("500 Internal Server Error", &json!({})),
            })
        });
        let dir = support::scratch_repo("dashboard-opencode-activity");
        let file = register(&dir, port, pid(), None);
        let ids: Vec<String> = [
            "busy",
            "retry",
            "idle",
            "unlisted",
            "odd",
            "gone",
            "gone-classic",
            "route",
            "plain",
            "broken",
        ]
        .map(String::from)
        .into();
        let infos = opencode::load_info_at(&file, &ids).unwrap();
        let activity = |id: &str| infos.get(id).map(|info| (info.gone, info.busy));
        assert_eq!(activity("busy"), Some((Some(false), Some(true))));
        // A session that retries a failed model call is still at work.
        assert_eq!(activity("retry"), Some((Some(false), Some(true))));
        assert_eq!(activity("idle"), Some((Some(false), Some(false))));
        // A session that the status list leaves out, or gives an unknown type, is unknown.
        assert_eq!(activity("unlisted"), Some((Some(false), None)));
        assert_eq!(activity("odd"), Some((Some(false), None)));
        assert_eq!(
            infos["gone"],
            opencode::Info {
                gone: Some(true),
                ..Default::default()
            }
        );
        assert_eq!(activity("gone-classic"), Some((Some(true), None)));
        assert_eq!(activity("route"), None);
        assert_eq!(activity("plain"), None);
        // A failed session reply leaves `gone` unknown, but the status list still counts.
        assert_eq!(activity("broken"), Some((None, Some(true))));
        // Sessions that the dashboard did not ask for do not appear.
        assert!(!infos.contains_key("other"));
        // One status request serves all sessions.
        let heads = heads.lock().unwrap();
        let status = heads
            .iter()
            .filter(|h| h.starts_with("GET /session/status "))
            .count();
        assert_eq!(status, 1);
        assert_eq!(heads.len(), 2 + ids.len());
    }

    #[test]
    fn a_busy_builder_or_planner_makes_an_idle_run_session_busy() {
        let _limits = GENEROUS.install();
        // (open session, builder, expected busy of the row, expected state after a quiet log)
        for (own, builder, expected, state) in [
            (Some("idle"), Some("busy"), Some(true), State::Working),
            (Some("busy"), Some("idle"), Some(true), State::Working),
            (Some("idle"), Some("idle"), Some(false), State::Idle),
            (None, Some("retry"), Some(true), State::Working),
            (None, Some("idle"), Some(false), State::Idle),
            (Some("idle"), None, Some(false), State::Idle),
            (None, None, None, State::Idle),
        ] {
            let (path, common, mut st) = fixture("dashboard-opencode-children");
            st.builder = Some("builder1".into());
            // The log has been quiet past the idle time, as during a long `done` check.
            save(&common, &st, NOW - dashboard::IDLE_AFTER - 60_000);
            let mut snap = snapshot(&path, false);
            assert_eq!(snap.runs[0].session.watch, ["builder1"]);
            let mut statuses = serde_json::Map::new();
            for (id, kind) in [("child", own), ("builder1", builder)] {
                if let Some(kind) = kind {
                    statuses.insert(id.into(), json!({"type": kind}));
                }
            }
            let statuses = Value::Object(statuses);
            let (port, heads) = fake(move |p| {
                Some(match p {
                    "/api/info" => reply("200 OK", &json!({"version":"2.0.0","pid":pid()})),
                    "/api/session/child" => reply("200 OK", &json!({"data":{}})),
                    "/session/status" => reply("200 OK", &statuses),
                    _ => reply("500 Internal Server Error", &json!({})),
                })
            });
            let file = register(&path.join("state"), port, pid(), None);
            let ids = opencode::session_ids(&snap.runs);
            let watched = opencode::watched_ids(&snap.runs, &ids);
            assert_eq!(watched, ["builder1"]);
            let infos = opencode::load_watching_at(&file, &ids, &watched).unwrap();
            opencode::apply(&mut snap.runs, &infos);
            assert_eq!(snap.runs[0].session.busy, expected, "{own:?} {builder:?}");
            assert_eq!(snap.runs[0].state, state, "{own:?} {builder:?}");
            assert_eq!(snap.runs[0].group, state.group(), "{own:?} {builder:?}");
            // The watched session costs no request of its own.
            assert_eq!(heads.lock().unwrap().len(), 3);
        }
    }

    #[test]
    fn activity_is_unknown_when_the_status_list_fails_or_is_not_a_map() {
        let _limits = GENEROUS.install();
        for status in [
            reply("500 Internal Server Error", &json!({})),
            reply("200 OK", &json!(["busy"])),
            reply("200 OK", &json!({"s1":"busy"})),
        ] {
            let (port, _) = fake(move |path| {
                Some(match path {
                    "/api/info" => reply("200 OK", &json!({"version":"2.0.0","pid":pid()})),
                    "/api/session/s1" => reply("200 OK", &json!({"data":{"title":"Kept"}})),
                    "/session/status" => status.clone(),
                    _ => reply("500 Internal Server Error", &json!({})),
                })
            });
            let dir = support::scratch_repo("dashboard-opencode-activity-fail");
            let file = register(&dir, port, pid(), None);
            let infos = opencode::load_info_at(&file, &["s1".to_owned()]).unwrap();
            assert_eq!(infos["s1"].busy, None);
            assert_eq!(infos["s1"].title.as_deref(), Some("Kept"));
        }
        // No session to ask about sends no status request.
        let (port, heads) = fake(healthy());
        let dir = support::scratch_repo("dashboard-opencode-activity-none");
        let file = register(&dir, port, pid(), None);
        assert_eq!(opencode::load_info_at(&file, &[]), Some(Default::default()));
        assert_eq!(heads.lock().unwrap().len(), 1);
    }

    #[test]
    fn openchamber_sessions_and_message_pages() {
        let _limits = GENEROUS.install();
        use adlc::dashboard::web_chat;
        const FIRST: &str = "/api/session/s1/message?limit=200&order=desc";
        const NEXT: &str = "/api/session/s1/message?limit=200&cursor=c%202";
        let page = json!({"data": [
            {"id":"m2","type":"assistant","time":{"created":2000,"completed":3000},
             "content":[{"type":"text","text":"Done."}]},
            {"id":"m1","type":"user","time":{"created":1000},"text":"Fix it"},
        ], "cursor": {"next": "c 2"}});
        let last = json!({"data": [], "cursor": {"next": null}});
        let big = |bytes: usize| {
            reply(
                "200 OK",
                &json!({"data":[{"id":"m1","type":"user","time":{"created":1},"text":"x".repeat(bytes)}]}),
            )
        };
        let slow_requests = std::sync::atomic::AtomicUsize::new(0);
        let (port, heads) = fake(move |path| {
            Some(match path {
                "/api/info" => reply("200 OK", &json!({"version":"2.0.0","pid":pid()})),
                // OpenChamber keeps its notes in an object under the session's metadata.
                "/api/session/s1" => reply(
                    "200 OK",
                    &json!({"data":{"id":"s1","title":"T","metadata":{"openchamber":{"v":1}}}}),
                ),
                "/api/session/s2" => reply("200 OK", &json!({"data":{"id":"s2","title":"U"}})),
                "/api/session/s3" => reply(
                    "200 OK",
                    &json!({"data":{"id":"s3","metadata":{"openchamber":true}}}),
                ),
                "/api/session/s4" => reply(
                    "200 OK",
                    &json!({"data":{"id":"s4","metadata":{"other":{"v":1}}}}),
                ),
                FIRST => reply("200 OK", &page),
                NEXT => reply("200 OK", &last),
                // The first request gets no reply until the client hangs up. The second gets
                // its reply after more than the list reader's limit.
                "/api/session/slow/message?limit=200&order=desc" => {
                    if slow_requests.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                        return None;
                    }
                    std::thread::sleep(SHORT * 2);
                    reply("200 OK", &page)
                }
                // A reply over 1 MiB, and one over 32 MiB.
                "/api/session/big/message?limit=200&order=desc" => big(2 * 1024 * 1024),
                "/api/session/huge/message?limit=200&order=desc" => big(33 * 1024 * 1024),
                "/api/session/quiet/message?limit=200&order=desc" => return None,
                _ => reply("404 Not Found", &json!({"_tag":"NotFound"})),
            })
        });
        let dir = support::scratch_repo("dashboard-opencode-openchamber");
        let file = register(&dir, port, pid(), None);

        // Only an object under `metadata.openchamber` marks a session that OpenChamber used.
        let ids: Vec<String> = ["s1", "s2", "s3", "s4"].map(str::to_owned).to_vec();
        let infos = opencode::load_info_at(&file, &ids).unwrap();
        let marked: Vec<Option<bool>> = ids.iter().map(|id| infos[id].openchamber).collect();
        assert_eq!(marked, [Some(true), None, None, None]);
        assert_eq!(infos["s1"].title.as_deref(), Some("T"));

        // A message page comes newest first, with the cursor of the older page.
        let mut server = opencode::Server::discover_at(&file).unwrap();
        server.patient();
        let value = server.messages_page("s1", 200, None).unwrap();
        let chat = web_chat::from_opencode(&value).unwrap();
        let texts: Vec<&str> = chat.messages.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(texts, ["Fix it", "Done."]);
        assert_eq!(chat.older.as_deref(), Some("c 2"));
        let value = server.messages_page("s1", 200, Some("c 2")).unwrap();
        let chat = web_chat::from_opencode(&value).unwrap();
        assert!(chat.messages.is_empty());
        assert_eq!(chat.older, None);
        // An id that is not plain is never sent.
        assert!(server.messages_page("s1/../x", 200, None).is_none());
        assert!(server.messages_page("", 200, None).is_none());
        assert!(
            !heads
                .lock()
                .unwrap()
                .iter()
                .any(|head| head.contains("/../x")),
            "{:?}",
            heads.lock().unwrap()
        );

        // A page that the owner reads waits longer than the run list does: a reply after the
        // list reader's limit and one over 1 MiB come only to the patient reader.
        let short = opencode::Limits {
            request: SHORT,
            ..GENEROUS
        };
        for session in ["slow", "big"] {
            let mut server = opencode::Server::discover_at(&file).unwrap();
            let guard = short.install();
            assert!(
                server.messages_page(session, 200, None).is_none(),
                "{session}: the list reader gave up"
            );
            server.patient();
            assert!(
                server.messages_page(session, 200, None).is_some(),
                "{session}: the patient reader got no page"
            );
            drop(guard);
        }
        // A reply over 32 MiB gives no page. So does a server that stays silent until the
        // patient reader's limit ends the request.
        for (session, patient) in [("huge", GENEROUS.patient), ("quiet", SHORT)] {
            let mut server = opencode::Server::discover_at(&file).unwrap();
            server.patient();
            let _guard = opencode::Limits {
                patient,
                ..GENEROUS
            }
            .install();
            assert!(
                server.messages_page(session, 200, None).is_none(),
                "{session}"
            );
        }
    }
}

#[test]
fn personal_list_skips_temporary_folders() {
    // scratch: allow: names a path under the system temporary folder; it makes no folder.
    let temporary = std::env::temp_dir().join("synthetic-eval/.git");
    let home = Path::new("/synthetic/home/work/repo/.git");
    assert!(repos::temporary(&temporary));
    assert!(!repos::temporary(home));
    // A list that is not the personal one keeps every repository.
    let other = Path::new("/synthetic/other/repos.json");
    assert!(repos::kept(&temporary, other));
    assert!(repos::kept(home, other));

    // The child process has a temporary folder of its own, which holds both repositories, and a
    // personal state folder that holds the list.
    let scratch = adlc_conformance::target_scratch!("dashboard-temporary-folders");
    let top = adlc_conformance::test_paths::plain_canonical(&scratch);
    let repository = |name: &str| {
        let path = top.join(name);
        std::fs::create_dir(&path).unwrap();
        support::init_repo(&path);
        let common =
            adlc_conformance::test_paths::plain_canonical(git::discover(&path).unwrap().common_dir);
        (path, common)
    };
    let (here, here_common) = repository("here");
    let (_, other_common) = repository("other");
    let (third, third_common) = repository("third");
    let personal = top.join("state/adlc/repos.json");
    let shared = top.join("shared/repos.json");
    for list in [&personal, &shared] {
        std::fs::create_dir_all(list.parent().unwrap()).unwrap();
        std::fs::write(list, json!({"repos": [other_common]}).to_string()).unwrap();
    }
    let child = |dir: &Path, list: Option<&Path>, args: &[&str]| {
        let mut command = support::command();
        command
            .current_dir(dir)
            .args(args)
            .env("ADLC_NEXT_STEP_TABLE", "stubs")
            .env("HOME", &top)
            .env("USERPROFILE", &top)
            .env("XDG_STATE_HOME", top.join("state"))
            .env("LOCALAPPDATA", top.join("state"))
            .env("TMPDIR", &top)
            .env("TMP", &top)
            .env("TEMP", &top);
        match list {
            Some(list) => command.env("ADLC_NEXT_REPOS", list),
            None => command.env_remove("ADLC_NEXT_REPOS"),
        };
        let out = command.output().unwrap();
        assert!(out.status.success(), "{args:?} {out:?}");
        out
    };
    let shown = |list: Option<&Path>| -> Vec<PathBuf> {
        let out = child(&here, list, &["dashboard", "--json"]);
        let view: Value = serde_json::from_slice(&out.stdout).unwrap();
        let mut shown: Vec<PathBuf> = view["repos"]
            .as_array()
            .unwrap()
            .iter()
            .map(|repo| PathBuf::from(repo["commonDir"].as_str().unwrap()))
            .collect();
        shown.sort();
        shown
    };
    let sorted = |mut paths: Vec<PathBuf>| {
        paths.sort();
        paths
    };

    // The personal list skips the repository in a temporary folder. The current repository
    // shows anyway. Another list shows both.
    assert_eq!(shown(None), std::slice::from_ref(&here_common));
    assert_eq!(
        shown(Some(&shared)),
        sorted(vec![here_common.clone(), other_common.clone()])
    );

    // A start in a temporary folder is not registered in the personal list, and it is in
    // another list.
    child(&here, None, &["start", "Synthetic request"]);
    assert_eq!(repos::read(&personal).unwrap(), vec![other_common.clone()]);
    child(&third, Some(&shared), &["start", "Synthetic request"]);
    assert_eq!(
        repos::read(&shared).unwrap(),
        sorted(vec![other_common, third_common])
    );
    // The run that the start made shows: the current repository always does.
    let out = child(&here, None, &["dashboard", "--json"]);
    let view: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(view["runs"].as_array().unwrap().len(), 1, "{view}");
}

#[test]
fn collect_warns_about_heavy_load_as_a_cpu_percentage() {
    use adlc::host_load::{self, Sample};
    let (path, _, _) = fixture("dashboard-heavy-load");
    let rows: [(&str, Option<Sample>, Option<&str>); 4] = [
        ("unknown", None, None),
        (
            "below 100%",
            Some(Sample {
                load1: Some(3.9),
                cpus: Some(4),
                ..Sample::default()
            }),
            None,
        ),
        (
            "at 100%",
            Some(Sample {
                load1: Some(4.0),
                cpus: Some(4),
                ..Sample::default()
            }),
            Some("Your machine is under heavy load (CPU at 100%). ADLC may be slower than usual."),
        ),
        (
            "at 160%",
            Some(Sample {
                load1: Some(6.4),
                cpus: Some(4),
                ..Sample::default()
            }),
            Some("Your machine is under heavy load (CPU at 160%). ADLC may be slower than usual."),
        ),
    ];
    for (name, sample, message) in rows {
        host_load::inject(sample.map(|s| Box::new(move || Some(s)) as Box<dyn Fn() -> _>));
        let view = dashboard::collect(&path, None, false, NOW).unwrap();
        host_load::inject(None);
        let warning = view.warnings.iter().find(|w| w.code == "heavy-load");
        assert_eq!(warning.map(|w| w.message.as_str()), message, "{name}");
        assert_eq!(view.runs.len(), 1, "{name}");
    }
}
