//! Helpers for the unit tests: unique folders and throwaway git repositories.

#[cfg(unix)]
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

/// Report a Windows test that cannot run because the volume of `folder` makes no short 8.3
/// names. GitHub-hosted runners make them, so there the test fails instead.
#[cfg(windows)]
pub fn skip_without_short_names(folder: &std::path::Path) {
    let hosted = std::env::var("RUNNER_ENVIRONMENT").is_ok_and(|kind| kind == "github-hosted");
    assert!(
        !hosted,
        "The volume of {} makes no short 8.3 names, but GitHub-hosted runners make them. Check the runner's temporary folder.",
        folder.display()
    );
    eprintln!(
        "SKIP: the volume of {} makes no short 8.3 names, so the short-name check did not run.",
        folder.display()
    );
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
pub use adlc_conformance::test_env::git_in as git;

pub use adlc_conformance::test_env::init_repo;
