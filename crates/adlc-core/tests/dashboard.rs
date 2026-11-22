//! Dashboard conformance: synthetic runs, explicit paths and subprocess isolation.
mod support;

use adlc_core::{
    dashboard::{
        self, State,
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

fn sample() -> RunState {
    serde_json::from_value(json!({"run":RUN,"request":"Add a synthetic note","branch":"topic","session":"child","open":1,"status":"open","flail":{},"waiting_for":"agent","questions":[],"answers":[]})).unwrap()
}
fn fixture(label: &str) -> (PathBuf, PathBuf, RunState) {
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
    let (_, second, _) = fixture("dashboard-other");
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
        .env("XDG_STATE_HOME", path.join("state"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        repos::read(&list).unwrap(),
        vec![git::discover(&path).unwrap().common_dir]
    );
    // Registry failure must not fail a successfully persisted start.
    let other = support::scratch_repo("dashboard-start-no-list");
    let blocked_parent = other.join("blocked");
    std::fs::write(&blocked_parent, "Synthetic non-directory").unwrap();
    let blocked_list = blocked_parent.join("repos.json");
    assert!(
        blocked_list.starts_with(&other) && blocked_list != other,
        "the failure fixture must keep the list and its lock inside the scratch folder"
    );
    let out = support::command()
        .current_dir(&other)
        .args(["start", "Synthetic request"])
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .env("ADLC_NEXT_REPOS", &blocked_list)
        .env("HOME", &other)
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
        (0, WaitingFor::Owner, RunStatus::Stopped, true, None),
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
    assert_eq!(view.runs[0].step.as_ref().unwrap().label, "P5 (Review)");
    assert_eq!(view.runs[0].progress.done, 3);
    assert_eq!(
        view.runs[0].times.finished,
        Some(NOW - dashboard::DONE_AFTER)
    );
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
    newer.status = RunStatus::Stopped;
    save(&common, &newer, NOW);
    assert!(snapshot(&path, true).runs.is_empty());
    st.status = RunStatus::Stopped;
    save(&common, &st, NOW);
    assert!(snapshot(&path, true).runs.is_empty());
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
        "session",
        "folder",
        "open",
    ] {
        assert!(row.get(key).is_some(), "{key}");
    }
    assert_eq!(
        row["session"],
        json!({"holder":"child","open":"root","gone":null,"busy":null,"cost":null})
    );
    assert_eq!(
        row["step"],
        json!({"index":1,"label":"P4 (Build)","id":"build"})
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
            assert!(text.lines().next().unwrap().contains("Step"));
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
fn piped_table_shows_the_open_command_for_a_known_session() {
    let (path, common, mut st) = fixture("dashboard-piped-open");
    st.branch = git::discover(&path).unwrap().branch;
    st.session = "example-session".into();
    save(&common, &st, NOW);
    let output = cli(&path, &["dashboard", "--once"]);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("#1 Open:"), "{text}");
    assert!(
        text.contains("'opencode' '--session' 'example-session'"),
        "{text}"
    );
    assert!(!text.contains('\u{1b}'), "{text:?}");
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
        let out = std::process::Command::new("git")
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
    let top = std::process::Command::new("git")
        .current_dir(&worktree)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .unwrap();
    assert!(top.status.success(), "{top:?}");
    let top = String::from_utf8(top.stdout).unwrap();
    assert_eq!(folder.as_os_str(), top.trim_end_matches(['\r', '\n']));
    assert_eq!(folder.canonicalize().unwrap(), worktree);
    let open = row.open.as_ref().unwrap();
    assert_eq!(open.command, ["opencode", "--session", "root"]);
    assert_eq!(open.cwd.as_os_str(), folder.as_os_str());
    assert_eq!(open.cwd.canonicalize().unwrap(), worktree);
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
        let engine = adlc_core::engine::Engine::new(path, adlc_core::steps::stubs());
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
        let engine = adlc_core::engine::Engine::new(path, adlc_core::steps::stubs())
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
                "default_test_starts_do_not_register_repositories",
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
    }
}

#[test]
fn adapter_driver_disables_repository_registration_without_the_rust_harness() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let path = support::scratch_repo("dashboard-driver-home");
    let home = path.join("personal");
    std::fs::create_dir(&home).unwrap();
    let driver =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../adapters/opencode/test/drive.mjs");
    let mut child = Command::new("node")
        .arg(driver)
        .current_dir(&path)
        .env("ADLC_NEXT_BIN", support::BIN)
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .env("ADLC_NEXT_SETTINGS", "")
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("LOCALAPPDATA", home.join("windows"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env_remove("ADLC_NEXT_REPOS")
        .env_remove("AI_GATEWAY_API_KEY")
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
    assert!(plain.contains("Step"));
    assert!(plain.contains("Working and idle (1)"));
    assert_eq!(plain.lines().filter(|l| l.contains("P4")).count(), 1);
    assert!(plain.contains("repos-unreadable"));
    assert!(!plain.as_bytes().contains(&27));
    assert_eq!(std::fs::read_to_string(list).unwrap(), "broken JSON");
}

#[test]
fn registration_preserves_a_broken_list_and_starts_fresh() {
    let (path, common, _) = fixture("dashboard-repair-list");
    let list = path.join("repos.json");
    std::fs::write(&list, "broken JSON").unwrap();
    repos::add_at(&list, &common).unwrap();
    let backups: Vec<_> = std::fs::read_dir(&path)
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("repos.json.bad-")
        })
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(
        std::fs::read_to_string(backups[0].path()).unwrap(),
        "broken JSON"
    );
    assert_eq!(repos::read(&list).unwrap(), vec![common]);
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
    let deadline = Instant::now() + Duration::from_secs(2);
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
            "relative_repo_override_is_resolved_when_read",
            "--nocapture",
        ])
        .current_dir(&path)
        .env(CHILD, "1")
        .env("ADLC_NEXT_REPOS", "personal/repos.json")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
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
        std::fs::remove_file(dir.join("log.jsonl")).unwrap();
        state::append_log(
            &dir,
            &json!({"ts":NOW-10,"request":{"op":"done"},"reply":{"ok":true,"finished":true}}),
        )
        .unwrap();
        assert_eq!(
            snapshot(&path, true).runs.len(),
            usize::from(mode == "done")
        );
        return;
    }
    for mode in ["stopped", "done"] {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "stopped_and_old_done_runs_do_not_open_the_log",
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
