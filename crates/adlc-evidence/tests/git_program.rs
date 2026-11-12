#[path = "support/repo.rs"]
mod repo;
use repo::{Repo, git};
use std::process::Command;

// Re-exec instead of changing the process environment of parallel Rust tests.
#[cfg(unix)]
#[test]
fn git_resolution_skips_checkout_and_relative_path_entries() {
    use std::os::unix::fs::PermissionsExt;
    if let Some(path) = std::env::var_os("ADLC_GIT_PROGRAM_REPO") {
        let top = std::path::PathBuf::from(path);
        adlc_evidence::subject(&top, "HEAD", None).unwrap();
        assert!(
            top.join("trusted-used").exists(),
            "readers must resolve git from the safe absolute PATH entry"
        );
        assert!(!top.join("unsafe-used").exists());
        return;
    }
    let repo = Repo::new();
    let tools = Repo::empty();
    let actual = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .filter(|p| p.is_absolute())
        .map(|p| p.join("git"))
        .find(|p| p.is_file())
        .unwrap()
        .canonicalize()
        .unwrap();
    std::fs::create_dir_all(repo.0.join("bin")).unwrap();
    std::fs::create_dir_all(repo.0.join("relative")).unwrap();
    for folder in [repo.0.join("bin"), repo.0.join("relative"), tools.0.clone()] {
        let trusted = folder == tools.0;
        let marker = repo.0.join(if trusted {
            "trusted-used"
        } else {
            "unsafe-used"
        });
        let script = format!(
            "#!/bin/sh\ntouch '{}'\nexec '{}' \"$@\"\n",
            marker.display(),
            actual.display()
        );
        let exe = folder.join("git");
        std::fs::write(&exe, script).unwrap();
        std::fs::set_permissions(exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = std::env::join_paths([
        repo.0.join("bin"),
        "relative".into(),
        tools.0.clone(),
        "/usr/bin".into(),
        "/bin".into(),
    ])
    .unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .current_dir(&repo.0)
        .args([
            "--exact",
            "git_resolution_skips_checkout_and_relative_path_entries",
            "--nocapture",
        ])
        .env("ADLC_GIT_PROGRAM_REPO", &repo.0)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn missing_git_names_install_or_path_action() {
    if let Some(path) = std::env::var_os("ADLC_MISSING_GIT_REPO") {
        let result = adlc_evidence::subject(std::path::Path::new(&path), "HEAD", None);
        let error = result
            .expect_err("no git executable is available")
            .to_string();
        assert!(
            error.contains("Install git") && error.contains("PATH"),
            "{error}"
        );
        return;
    }
    let repo = Repo::new();
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "missing_git_names_install_or_path_action",
            "--nocapture",
        ])
        .env("ADLC_MISSING_GIT_REPO", &repo.0)
        .env("PATH", "")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn clone_reads_pass_canonical_safe_directory() {
    if let Some(path) = std::env::var_os("ADLC_SAFE_DIRECTORY_REPO") {
        let top = std::path::PathBuf::from(path);
        adlc_evidence::subject(&top, "HEAD", None).unwrap();
        let trace = std::fs::read_to_string(top.join("trace.jsonl")).unwrap();
        let setting = format!("safe.directory={}", top.canonicalize().unwrap().display());
        assert!(
            trace
                .lines()
                .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                .filter(|v| v["event"] == "start")
                .all(|v| v["argv"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|a| a.as_str() == Some(&setting))),
            "every read must pass the canonical safe.directory setting"
        );
        return;
    }
    let repo = Repo::new();
    git(&repo.0, &["rev-parse", "HEAD"]);
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "clone_reads_pass_canonical_safe_directory",
            "--nocapture",
        ])
        .env("ADLC_SAFE_DIRECTORY_REPO", &repo.0)
        .env("GIT_TRACE2_EVENT", repo.0.join("trace.jsonl"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
