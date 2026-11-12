//! Helpers for the unit tests: unique folders and throwaway git repositories.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// A new empty folder, unique to this call, under the system's temporary folder.
pub fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("adlc-next-{label}-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("cannot make a temporary folder");
    dir
}

/// A new git repository with no commit in it.
pub fn temp_repo(label: &str) -> PathBuf {
    let dir = temp_dir(label);
    let status = Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&dir)
        .status()
        .expect("git is needed for these tests");
    assert!(status.success(), "git init failed in {}", dir.display());
    for (key, value) in [
        ("user.name", "Fixture"),
        ("user.email", "fixture@example.test"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        let status = Command::new("git")
            .args(["config", "--local", key, value])
            .current_dir(&dir)
            .status()
            .unwrap();
        assert!(status.success(), "cannot set {key} in {}", dir.display());
    }
    dir
}
