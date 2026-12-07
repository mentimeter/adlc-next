//! Run list conformance: `adlc-next runs` lists every open run of this repository and only reads.
use crate::support;

use adlc_core::{git, runs, state};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Output,
};

const NOW: u64 = 2_000_000_000_000;
const DAY: u64 = 24 * 60 * 60 * 1000;

fn id(n: usize) -> String {
    format!("T-{n:026}")
}

/// Saves a synthetic run with a three-step schedule and one log entry at `ts`.
fn save(common: &Path, run: &str, extra: Value, ts: u64) {
    let mut value = json!({"run":run,"request":"Add a synthetic note","branch":"topic","session":"child",
        "open":1,"status":"open","flail":{},"waiting_for":"agent","questions":[],"answers":[]});
    for (key, field) in extra.as_object().unwrap() {
        value[key] = field.clone();
    }
    let st: state::RunState = serde_json::from_value(value).unwrap();
    let dir = state::run_dir(common, run);
    std::fs::create_dir_all(&dir).unwrap();
    state::save_atomic(&dir, &st).unwrap();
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

fn repo(label: &str) -> (adlc_conformance::fixture::Scratch, PathBuf) {
    let path = support::scratch_repo(label);
    let common = git::discover(&path).unwrap().common_dir;
    (path, common)
}

fn listed(path: &Path) -> Value {
    serde_json::to_value(runs::list(path, NOW).unwrap()).unwrap()
}

fn by_run(value: &Value) -> BTreeMap<String, Value> {
    value["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| (entry["run"].as_str().unwrap().to_owned(), entry.clone()))
        .collect()
}

fn cli(path: &Path, args: &[&str]) -> Output {
    support::command()
        .current_dir(path)
        .args(args)
        .env("HOME", path)
        .env("XDG_STATE_HOME", path.join("state"))
        .output()
        .unwrap()
}

/// Every path under `dir` with its size and modification time.
fn tree(dir: &Path) -> BTreeMap<PathBuf, (u64, std::time::SystemTime)> {
    let mut found = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in std::fs::read_dir(&next).unwrap().flatten() {
            let meta = std::fs::symlink_metadata(entry.path()).unwrap();
            if meta.is_dir() {
                stack.push(entry.path());
            }
            found.insert(entry.path(), (meta.len(), meta.modified().unwrap()));
        }
    }
    found
}

#[test]
fn lists_every_open_run_that_the_dashboard_hides() {
    let (path, common) = repo("runs-open");
    // Abandoned: no event for more than seven days.
    save(&common, &id(1), json!({"branch":"old"}), NOW - 8 * DAY);
    // Failed, with a newer run on the same branch. The dashboard hides it.
    save(
        &common,
        &id(2),
        json!({"questions":[{"id":"handover-build","text":"The build step failed.","options":[]}]}),
        NOW - 60_000,
    );
    save(
        &common,
        &id(3),
        json!({"waiting_for":"owner","questions":[{"id":"D1","text":"Which format?\nCSV or JSON","options":[]}]}),
        NOW - 30_000,
    );
    // Closed runs are not listed.
    save(&common, &id(4), json!({"status":"finished"}), NOW - 1000);
    save(
        &common,
        &id(5),
        json!({"status":"stopped","stopped":{"policy":"undo"}}),
        NOW - 1000,
    );
    save(&common, &id(6), json!({"status":"stopped"}), NOW - 1000);
    let value = listed(&path);
    assert_eq!(value["ok"], true);
    assert_eq!(value["version"], 1);
    assert_eq!(value["note"], runs::NOTE);
    let ids: Vec<_> = value["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["run"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [id(1), id(2), id(3)]);
    assert_eq!(value["count"], 3);
    let entries = by_run(&value);
    assert_eq!(entries[&id(1)]["state"], "abandoned");
    assert_eq!(entries[&id(1)]["times"]["age"], 8 * DAY);
    assert_eq!(entries[&id(2)]["state"], "failed");
    let waiting = &entries[&id(3)];
    assert_eq!(waiting["state"], "waiting");
    assert_eq!(waiting["waitingFor"], "owner");
    assert_eq!(waiting["status"], "open");
    assert_eq!(waiting["step"]["id"], "build");
    assert_eq!(waiting["progress"], json!({"done":1,"total":3}));
    // The full question text, not a shortened one.
    assert_eq!(
        waiting["questions"],
        json!([{"id":"D1","text":"Which format?\nCSV or JSON"}])
    );
    assert_eq!(waiting["times"]["lastEvent"], NOW - 30_000);
    assert_eq!(waiting["times"]["age"], 30_000);
    assert_eq!(waiting["readable"], true);
    assert_eq!(waiting["issue"], Value::Null);
}

#[test]
fn shows_the_issue_and_the_worktree_folder_and_marks_a_missing_folder() {
    let (path, common) = repo("runs-worktree");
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
    let worktree = adlc_conformance::test_paths::plain_canonical(&worktree);
    save(
        &common,
        &id(1),
        json!({"namedIssue":{"ref":"#7","url":"https://example.invalid/issues/7","read":true}}),
        NOW - 1000,
    );
    save(&common, &id(2), json!({"branch":"gone"}), NOW - 1000);
    // From the linked worktree, the list covers the whole repository.
    let entries = by_run(&listed(&worktree));
    let linked = &entries[&id(1)];
    assert_eq!(
        linked["issue"],
        json!({"ref":"#7","url":"https://example.invalid/issues/7"})
    );
    assert_eq!(linked["branch"], "topic");
    assert_eq!(linked["folder"], worktree.to_string_lossy().as_ref());
    assert_eq!(linked["unknown"], json!([]));
    let missing = &entries[&id(2)];
    assert_eq!(missing["folder"], Value::Null);
    assert_eq!(missing["unknown"], json!(["folder"]));
}

#[test]
fn marks_unreadable_runs_as_unknown_and_lists_large_sets_whole() {
    let (path, common) = repo("runs-unknown");
    for n in 1..=150 {
        save(&common, &id(n), json!({}), NOW - 1000);
    }
    // Invalid state.
    let broken = state::run_dir(&common, &id(151));
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("state.json"), "{not json").unwrap();
    // No state yet.
    std::fs::create_dir_all(state::run_dir(&common, &id(152))).unwrap();
    // Unreadable schedule: the run shows, with an unknown step.
    save(&common, &id(153), json!({}), NOW - 1000);
    std::fs::remove_file(state::run_dir(&common, &id(153)).join("step-table.json")).unwrap();
    // A folder name that is not a run id is not a run.
    std::fs::create_dir_all(state::runs_dir(&common).join("notes")).unwrap();
    let value = listed(&path);
    assert_eq!(value["count"], 153);
    assert_eq!(value["runs"].as_array().unwrap().len(), 153);
    let entries = by_run(&value);
    for run in [id(151), id(152)] {
        let entry = &entries[&run];
        assert_eq!(entry["readable"], false, "{entry}");
        assert_eq!(entry["unknown"], json!(["state"]));
        assert_eq!(entry["state"], Value::Null);
        assert_eq!(entry["request"], Value::Null);
    }
    assert_eq!(entries[&id(153)]["step"], Value::Null);
    assert_eq!(entries[&id(153)]["unknown"], json!(["folder", "step"]));
}

#[cfg(unix)]
#[test]
fn does_not_follow_links_out_of_the_runs_folder() {
    let (path, common) = repo("runs-links");
    // A real run outside the runs folder, reached through a linked run folder.
    let (_other, other_common) = repo("runs-links-other");
    save(&other_common, &id(1), json!({}), NOW - 1000);
    std::fs::create_dir_all(state::runs_dir(&common)).unwrap();
    std::os::unix::fs::symlink(
        state::run_dir(&other_common, &id(1)),
        state::run_dir(&common, &id(1)),
    )
    .unwrap();
    // A run whose state file is a link.
    save(&common, &id(2), json!({}), NOW - 1000);
    let linked_state = state::run_dir(&common, &id(2)).join("state.json");
    std::fs::remove_file(&linked_state).unwrap();
    std::os::unix::fs::symlink(
        state::run_dir(&other_common, &id(1)).join("state.json"),
        &linked_state,
    )
    .unwrap();
    // A run whose log is a link.
    save(&common, &id(3), json!({}), NOW - 1000);
    let log = state::run_dir(&common, &id(3)).join("log.jsonl");
    std::fs::remove_file(&log).unwrap();
    std::os::unix::fs::symlink("/dev/null", &log).unwrap();
    let value = listed(&path);
    let entries = by_run(&value);
    assert_eq!(entries.len(), 3);
    for entry in entries.values() {
        assert_eq!(entry["readable"], false, "{entry}");
        assert_eq!(entry["request"], Value::Null);
    }
    let text = value.to_string();
    assert!(
        !text.contains(other_common.to_string_lossy().as_ref()),
        "{text}"
    );
}

#[test]
fn cli_prints_json_reads_only_this_repository_and_writes_nothing() {
    let (path, common) = repo("runs-cli");
    save(
        &common,
        &id(1),
        json!({"request":"Note \u{1b}[2J with an escape"}),
        NOW - 1000,
    );
    // A registered repository with its own run must not appear.
    let (other, other_common) = repo("runs-cli-other");
    save(&other_common, &id(2), json!({}), NOW - 1000);
    let list = path.join("state/adlc/repos.json");
    std::fs::create_dir_all(list.parent().unwrap()).unwrap();
    std::fs::write(&list, json!({"repos":[other_common]}).to_string()).unwrap();
    let before = tree(&common);
    let out = support::command()
        .current_dir(&path)
        .arg("runs")
        .env("HOME", &path)
        .env("XDG_STATE_HOME", path.join("state"))
        .env("ADLC_NEXT_REPOS", &list)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(!stdout.contains('\u{1b}'), "{stdout}");
    let value: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["count"], 1);
    assert_eq!(value["runs"][0]["run"], id(1));
    assert_eq!(value["runs"][0]["request"], "Note \u{1b}[2J with an escape");
    assert!(
        !stdout.contains(other.to_string_lossy().as_ref()),
        "{stdout}"
    );
    assert_eq!(tree(&common), before);
}

#[test]
fn cli_refuses_arguments_and_lists_an_empty_repository() {
    let (path, _) = repo("runs-usage");
    for args in [
        &["runs", "--all"][..],
        &["runs", "extra"],
        &["--run", "T-00000000000000000000000001", "runs"],
        &["--session", "s", "runs"],
    ] {
        let out = cli(&path, args);
        assert_eq!(out.status.code(), Some(2), "{args:?} {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("Use adlc-next runs"),
            "{out:?}"
        );
    }
    // A repository with no runs folder lists nothing.
    let out = cli(&path, &["runs"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["count"], 0);
    assert_eq!(value["runs"], json!([]));
}

#[test]
fn runs_is_not_a_serve_op() {
    let (path, common) = repo("runs-serve");
    save(&common, &id(1), json!({}), NOW - 1000);
    let before = tree(&common);
    let engine = adlc_core::engine::Engine::new(path.to_path_buf(), adlc_core::steps::stubs());
    let reply = support::handle(&engine, &json!({"session":"s","op":"runs"}));
    assert_eq!(reply["refusal"]["code"], "unknown-op", "{reply}");
    assert_eq!(tree(&common), before);
}

#[cfg(unix)]
#[test]
fn pipes_session_files_and_large_files_do_not_hang_the_list() {
    let (path, common) = repo("runs-pipes");
    let fifo = |at: &Path| {
        let status = std::process::Command::new("mkfifo")
            .arg(at)
            .status()
            .unwrap();
        assert!(status.success());
    };
    // A session file that is a pipe: the list does not read session files.
    save(&common, &id(1), json!({"session":"x"}), NOW - 1000);
    let sessions = common.join("adlc-next/sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    fifo(&sessions.join("78"));
    // A log that is a pipe.
    save(&common, &id(2), json!({}), NOW - 1000);
    let log = state::run_dir(&common, &id(2)).join("log.jsonl");
    std::fs::remove_file(&log).unwrap();
    fifo(&log);
    // A log larger than the limit. The file is sparse, so it takes no disk.
    save(&common, &id(3), json!({}), NOW - 1000);
    std::fs::OpenOptions::new()
        .write(true)
        .open(state::run_dir(&common, &id(3)).join("log.jsonl"))
        .unwrap()
        .set_len(runs::MAX_FILE + 1)
        .unwrap();
    let entries = by_run(&listed(&path));
    assert_eq!(entries[&id(1)]["readable"], true);
    assert_eq!(entries[&id(2)]["readable"], false);
    assert_eq!(entries[&id(3)]["readable"], false);
}

#[cfg(unix)]
#[test]
fn a_linked_runs_folder_is_refused() {
    let (path, common) = repo("runs-linked-folder");
    let (_other, other_common) = repo("runs-linked-folder-other");
    save(&other_common, &id(1), json!({}), NOW - 1000);
    std::os::unix::fs::symlink(other_common.join("adlc-next"), common.join("adlc-next")).unwrap();
    let refusal = runs::list(&path, NOW).unwrap_err();
    assert_eq!(refusal.code, "runs-unreadable");
    assert!(
        !refusal
            .message
            .contains(other_common.to_string_lossy().as_ref())
    );
}

#[test]
fn display_escapes_cover_c1_and_bidirectional_controls() {
    let json = json!({"t":"a\u{9b}b\u{202e}c\u{2066}d\u{200b}e\u{2028}f"}).to_string();
    let escaped = runs::escape_display(&json);
    let expected = [
        "{\"t\":\"a",
        "u009bb",
        "u202ec",
        "u2066d",
        "u200be",
        "u2028f\"}",
    ]
    .join("\\");
    assert_eq!(escaped, expected);
    let back: Value = serde_json::from_str(&escaped).unwrap();
    assert_eq!(serde_json::to_string(&back).unwrap(), json);
}
