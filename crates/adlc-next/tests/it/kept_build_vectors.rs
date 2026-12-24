//! The kept build of a run, checked against the conformance vectors: when ADLC may use a kept
//! copy (`usable`), and which copies cleanup deletes (`prune`).
#![cfg(unix)]

use adlc_conformance::{fixture::Scratch, vectors};
use adlc_core::kept_build;
use serde_json::json;
use sha2::Digest;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

/// The run id of every run in the cases.
const RUN: &str = "T-0000000000000000000000000A";
const DAY: u64 = 86_400;
const NOW: u64 = 1_800_000_000;

fn hash(bytes: &[u8]) -> String {
    adlc_evidence::lower_hex(&sha2::Sha256::digest(bytes))
}

fn mode(path: &Path, bits: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits)).unwrap();
}

fn folder(path: &Path) {
    std::fs::create_dir_all(path).unwrap();
    mode(path, 0o700);
}

/// A copy file as an install writes it: read-only for its owner.
fn put_copy(folder: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = folder.join(name);
    std::fs::write(&path, bytes).unwrap();
    mode(&path, 0o500);
    path
}

/// A run folder with the state of an open run, or of a finished run.
fn run_dir(parent: &Path, status: &str) -> PathBuf {
    let dir = parent.join(RUN);
    std::fs::create_dir_all(&dir).unwrap();
    let state = json!({
        "run": RUN, "request": "change the greeting", "session": "s-1", "open": 0,
        "status": status, "flail": {}, "rounds": {}, "waiting_for": "agent",
        "questions": [], "answers": [],
    });
    std::fs::write(dir.join("state.json"), state.to_string()).unwrap();
    dir
}

#[test]
fn kept_build_vectors_pass() {
    let file = "run-state/kept-build.jsonl";
    let cases = vectors::load(file).unwrap();
    assert!(!cases.is_empty(), "add vectors to {file}");
    let root = Scratch::temp("adlc-kept-build");
    let mut failures = Vec::new();
    for case in &cases {
        adlc_conformance::schema::check_vector(file, &case.value)
            .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let dir = root.join(case.id());
        std::fs::create_dir_all(&dir).unwrap();
        if case.value.get("copies").is_some() {
            prune_case(case, &dir, &mut failures);
        } else {
            use_case(case, &dir, &mut failures);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The run records the build's hash (or not), and the folder holds the copy (or not).
fn use_case(case: &vectors::Case, dir: &Path, failures: &mut Vec<String>) {
    let started = b"the build that started the run";
    let sha = hash(started);
    let run = run_dir(&dir.join("runs"), "open");
    let recorded = match case.str("recorded") {
        "hash" => json!({"build": "0.1.0-alpha.5+commit.0a1b2c3", "sha256": sha}),
        "not-hex" => json!({"build": "0.1.0-alpha.5+commit.0a1b2c3", "sha256": "NOT-A-HASH"}),
        _ => json!({"build": "0.1.0-alpha.5+commit.0a1b2c3"}),
    };
    std::fs::write(run.join("binary.json"), recorded.to_string()).unwrap();
    let builds = dir.join("builds");
    folder(&builds);
    match case.str("copy") {
        "match" => {
            put_copy(&builds, &sha, started);
        }
        "other-bytes" => {
            put_copy(&builds, &sha, b"another program");
        }
        "missing" => {}
        "link" => {
            folder(&dir.join("elsewhere"));
            let real = put_copy(&dir.join("elsewhere"), &sha, started);
            symlink(real, builds.join(&sha)).unwrap();
        }
        "group-writable" => {
            let path = put_copy(&builds, &sha, started);
            mode(&path, 0o770);
        }
        "folder-link" => {
            let real = dir.join("real");
            folder(&real);
            put_copy(&real, &sha, started);
            std::fs::remove_dir_all(&builds).unwrap();
            symlink(&real, &builds).unwrap();
        }
        other => panic!("add the `{other}` copy to this runner"),
    }
    // The check reads only: the run's record stays as it was.
    let before = std::fs::read(run.join("binary.json")).unwrap();
    let answer = match kept_build::usable(&builds, &run) {
        Ok(kept) => {
            if kept.path != builds.join(&sha) || kept.sha256 != sha {
                failures.push(format!("{}: wrong copy {kept:?}", case.at()));
            }
            "usable"
        }
        Err(why) => why.name(),
    };
    if answer != case.str("expect") {
        failures.push(format!("{}: got {answer}", case.at()));
    }
    if std::fs::read(run.join("binary.json")).unwrap() != before {
        failures.push(format!("{}: the check changed the run", case.at()));
    }
}

/// Each copy has its own bytes, so its name is the hash of its label. Cleanup answers with the
/// hashes, and this maps them back to the labels.
fn prune_case(case: &vectors::Case, dir: &Path, failures: &mut Vec<String>) {
    let builds = dir.join("builds");
    folder(&builds);
    let mut labels = std::collections::BTreeMap::new();
    for copy in case.value["copies"].as_array().unwrap() {
        let label = copy["name"].as_str().unwrap();
        let sha = hash(label.as_bytes());
        labels.insert(sha.clone(), label.to_owned());
        put_copy(&builds, &sha, label.as_bytes());
        let runs: Vec<PathBuf> = match copy["runs"].as_str().unwrap() {
            "none" => vec![],
            "open" => vec![run_dir(&dir.join(format!("open-{label}")), "open")],
            "closed" => vec![run_dir(&dir.join(format!("closed-{label}")), "finished")],
            _ => vec![dir.join(format!("gone-{label}")).join(RUN)],
        };
        let kept_at = NOW - copy["ageDays"].as_u64().unwrap() * DAY;
        let sidecar = json!({"build": null, "keptAt": kept_at, "runs": runs});
        std::fs::write(builds.join(format!("{sha}.json")), sidecar.to_string()).unwrap();
    }
    // The folder may be a link to the real one, or open to others; cleanup must still leave it alone.
    match case.value.get("folder").and_then(|v| v.as_str()) {
        Some("link") => {
            let real = dir.join("real");
            std::fs::rename(&builds, &real).unwrap();
            symlink(&real, &builds).unwrap();
        }
        Some("group-writable") => mode(&builds, 0o770),
        _ => {}
    }
    let deleted = kept_build::prune(&builds, NOW, kept_build::run_is_open);
    let mut left: Vec<String> = std::fs::read_dir(&builds)
        .unwrap()
        .filter_map(|entry| {
            let name = entry.unwrap().file_name().into_string().unwrap();
            labels.get(&name).cloned()
        })
        .collect();
    left.sort();
    let mut want: Vec<String> = serde_json::from_value(case.value["kept"].clone()).unwrap();
    want.sort();
    if left != want {
        failures.push(format!("{}: left {left:?}", case.at()));
    }
    // Each deleted copy takes its sidecar, and nothing else goes.
    let sidecars = std::fs::read_dir(&builds)
        .unwrap()
        .filter(|entry| {
            let name = entry.as_ref().unwrap().file_name();
            name.to_string_lossy().ends_with(".json")
        })
        .count();
    if sidecars != left.len() {
        failures.push(format!("{}: {sidecars} sidecars for {left:?}", case.at()));
    }
    for (sha, _why) in &deleted {
        if !labels.contains_key(sha) {
            failures.push(format!("{}: deleted {sha}, which is no copy", case.at()));
        }
    }
}
