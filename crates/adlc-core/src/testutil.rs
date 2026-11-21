//! Helpers for the unit tests: unique folders and throwaway git repositories.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

static COUNTER: AtomicU32 = AtomicU32::new(0);

pub fn serve_once(
    engine: &crate::engine::Engine,
    request: &serde_json::Value,
) -> serde_json::Value {
    let mut output = Vec::new();
    crate::serve::serve(
        engine,
        std::io::Cursor::new(format!("{request}\n")),
        &mut output,
    )
    .unwrap();
    serde_json::from_slice(&output).unwrap()
}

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

/// A new empty folder, unique to this call, under the system's temporary folder.
///
/// The name adds the time to the process id and counter: each test can run in its
/// own process, and a reused process id must not reach an old test's folder.
/// `create_dir` fails rather than reuse a folder that is already there.
pub fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "adlc-next-{label}-{}-{n}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).expect("cannot make a new temporary folder");
    dir
}

/// A new git repository with no commit in it.
pub fn temp_repo(label: &str) -> PathBuf {
    let dir = temp_dir(label);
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
