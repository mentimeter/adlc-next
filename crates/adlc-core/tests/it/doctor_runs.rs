//! The `runs:` section of `adlc-next doctor`: open runs that need attention.
use crate::support;

use adlc_core::{
    git,
    run_attention::{lines, scan},
    state::{self, RunState},
};
use serde_json::json;
use std::path::{Path, PathBuf};

const RUN: &str = "T-00000000000000000000000001";

fn fixture(label: &str) -> (adlc_conformance::fixture::Scratch, PathBuf, PathBuf) {
    let path = support::scratch_repo(label);
    let common = git::discover(&path).unwrap().common_dir;
    let st: RunState = serde_json::from_value(json!({"run":RUN,"request":"Add a synthetic note","branch":"master","session":"child","open":1,"status":"open","flail":{},"waiting_for":"agent","questions":[],"answers":[]})).unwrap();
    let dir = state::run_dir(&common, RUN);
    std::fs::create_dir_all(&dir).unwrap();
    state::save_atomic(&dir, &st).unwrap();
    (path, common, dir)
}

fn sha(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn journal(top: &Path, dir: &Path) -> (&'static [u8], &'static [u8]) {
    let original: &[u8] = b"fn note() -> bool { 1 < 2 }\n";
    let mutant: &[u8] = b"fn note() -> bool { 1 <= 2 }\n";
    std::fs::create_dir_all(top.join("src")).unwrap();
    std::fs::write(top.join("src/note.rs"), mutant).unwrap();
    std::fs::create_dir_all(dir.join("mutation")).unwrap();
    std::fs::write(dir.join("mutation/restore.bin"), original).unwrap();
    std::fs::write(
        dir.join("mutation/restore.json"),
        json!({"file":"src/note.rs","originalSha256":sha(original),"mutantSha256":sha(mutant)})
            .to_string(),
    )
    .unwrap();
    (original, mutant)
}

#[test]
fn a_clean_open_run_reports_ok() {
    let (path, common, _) = fixture("doctor-runs-ok");
    let out = lines(&path, &common, Some("master"));
    assert_eq!(out, ["runs: ok (1 open)"]);
}

#[test]
fn a_leftover_mutant_is_named_with_the_next_action() {
    let (path, common, dir) = fixture("doctor-runs-mutant");
    let (original, _) = journal(&path, &dir);
    let out = lines(&path, &common, Some("master"));
    assert_eq!(out.len(), 1, "{out:?}");
    assert!(out[0].starts_with(&format!("runs: {RUN}: ")), "{out:?}");
    assert!(out[0].contains("src/note.rs"), "{out:?}");
    assert!(
        out[0].contains("Fix: Call done, or run adlc-next stop"),
        "{out:?}"
    );
    // Once the file holds the original, the run needs nothing.
    std::fs::write(path.join("src/note.rs"), original).unwrap();
    assert_eq!(lines(&path, &common, Some("master")), ["runs: ok (1 open)"]);
}

#[test]
fn a_closed_run_is_not_listed() {
    let (path, common, dir) = fixture("doctor-runs-closed");
    journal(&path, &dir);
    let mut st = state::load(&common, RUN).unwrap();
    st.status = state::RunStatus::Stopped;
    state::save_atomic(&dir, &st).unwrap();
    assert_eq!(lines(&path, &common, Some("master")), ["runs: ok (0 open)"]);
}

#[test]
fn a_check_group_of_a_dead_core_is_named() {
    let (path, common, dir) = fixture("doctor-runs-group");
    let groups = dir.join(adlc_packs::command::GROUPS_DIR);
    std::fs::create_dir_all(&groups).unwrap();
    // A child that has exited stands for a core that is gone.
    let mut gone = std::process::Command::new("true").spawn().unwrap();
    gone.wait().unwrap();
    let record = json!({"pgid": 4_000_001, "token": "synthetic", "started": 0, "core": gone.id(), "coreStart": null});
    std::fs::write(groups.join("4000001.json"), record.to_string()).unwrap();
    let (_, findings) = scan(&path, &common, Some("master"));
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(findings[0].problem.contains("left by a core that is gone"));
    assert!(findings[0].next.contains("done"));
    // The scan only reads: the record stays.
    assert!(groups.join("4000001.json").exists());
}
