//! Helpers for the unit tests: unique folders and throwaway git repositories.

use std::process::Command;

pub use adlc_conformance::fixture::Scratch;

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
/// The folder is removed when the returned guard drops, so keep it alive for the whole test.
pub fn temp_dir(label: &str) -> Scratch {
    Scratch::temp(label)
}

/// A new git repository with no commit in it.
pub fn temp_repo(label: &str) -> Scratch {
    let dir = temp_dir(label);
    init_repo(&dir);
    dir
}

/// Runs a fixture git command in `dir` through [`adlc_conformance::test_env::git`] and returns its
/// output. It has the shape of [`crate::git::git`], which runs the person's git with their config, so a
/// test uses this one to build its repository.
pub fn git(dir: &std::path::Path, args: &[&str]) -> Result<String, String> {
    let out = adlc_conformance::test_env::git()
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|error| {
            format!("cannot run git {args:?}: {error}. Install git and put it on PATH.")
        })?;
    if !out.status.success() {
        return Err(format!(
            "git {args:?} failed in {}: {}",
            dir.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Makes `dir`, an existing folder, a git repository with no commit in it.
pub fn init_repo(dir: &std::path::Path) {
    let status = adlc_conformance::test_env::git()
        .args(["init", "--quiet", "--initial-branch=master"])
        .current_dir(dir)
        .status()
        .expect("git is needed for these tests");
    assert!(status.success(), "git init failed in {}", dir.display());
    for (key, value) in [
        ("user.name", "Fixture"),
        ("user.email", "fixture@example.test"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        let status = adlc_conformance::test_env::git()
            .args(["config", "--local", key, value])
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "cannot set {key} in {}", dir.display());
    }
}
