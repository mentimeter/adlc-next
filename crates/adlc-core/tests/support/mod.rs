//! Shared helpers for the integration tests.
//! Each new test file links another binary on Linux. See [disk measurements](README.md).
#![allow(dead_code)]

pub mod model;
pub mod notifier;
pub mod planning;
pub mod signing;

pub const BUILDER_RUNNING: &str = "A builder was already dispatched for this step. If it is still running, wait for it to return, then call next. Dispatch again only if it ended without finishing.";

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn write_executable(path: &std::path::Path, contents: &str, mode: u32) {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::process::Stdio;

        // A concurrent spawn can inherit a writer until exec and cause ETXTBSY on Linux.
        // Keep the executable's write fd in a child and wait for it to close before use.
        let mut child = Command::new("/bin/sh")
            .args(["-c", "cat > \"$1\" && chmod \"$2\" \"$1\"", "sh"])
            .arg(path)
            .arg(format!("{mode:o}"))
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(contents.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        std::fs::write(path, contents).unwrap();
    }
}

/// The binary under test.
pub const BIN: &str = env!("CARGO_BIN_EXE_adlc-next");

/// A binary call with provider settings removed and repository registration
/// disabled before explicit test overrides.
pub fn command() -> Command {
    let mut command = adlc_conformance::core::isolated_command(BIN);
    // Existing scenarios stop at certification. Full lifecycle tests opt in to
    // their own settings and switchable pull-request host through Serve.
    static SETTINGS: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let settings = SETTINGS.get_or_init(|| {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("held-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, r#"{"pullRequest":{"hold":true}}"#).unwrap();
        path
    });
    command.env("ADLC_NEXT_SETTINGS", settings);
    command
}

pub fn handle(
    engine: &adlc_core::engine::Engine,
    request: &serde_json::Value,
) -> serde_json::Value {
    adlc_models::stub::without_provider_env(|| engine.handle(request))
}

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// A new git repository with no commit, in a folder unique to this call.
pub fn scratch_repo(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("{label}-{}-{n}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("cannot make a scratch folder");
    let status = Command::new("git")
        .args(["init", "--quiet", "--initial-branch=master"])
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

/// Commit a valid test command for fixtures that start a signal-driven run.
pub fn configure_test_command(repo: &std::path::Path) {
    std::fs::create_dir_all(repo.join(".adlc")).unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"test":{"command":"git --version"}}"#,
    )
    .unwrap();
    for args in [
        &["add", "--", ".adlc/config.json"][..],
        &["commit", "--quiet", "-m", "Configure test command"],
    ] {
        let output = Command::new("git")
            .current_dir(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    }
}

/// The same file-existence check without requiring POSIX tools on Windows.
pub fn file_check(path: &str) -> String {
    if cfg!(windows) {
        format!("git diff --no-index --quiet -- {path} {path}")
    } else {
        format!("test -f {path}")
    }
}
pub mod scenario;
