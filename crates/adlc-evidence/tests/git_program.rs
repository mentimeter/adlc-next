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
        let starts: Vec<serde_json::Value> = trace
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .filter(|v: &serde_json::Value| v["event"] == "start")
            .collect();
        assert!(!starts.is_empty(), "read commands must be traced");
        assert!(
            starts.iter().all(|v| v["argv"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a.as_str() == Some("log.showSignature=false"))),
            "every read must disable signature programs"
        );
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

#[cfg(unix)]
fn fake_git(folder: &std::path::Path, marker: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let script = format!(
        "#!/bin/sh\ntouch '{}'\nexec /usr/bin/git \"$@\"\n",
        marker.display()
    );
    let exe = folder.join("git");
    std::fs::write(&exe, script).unwrap();
    std::fs::set_permissions(exe, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn reexec(name: &str, top: &std::path::Path, cwd: &std::path::Path, path: &std::ffi::OsStr) {
    let out = Command::new(std::env::current_exe().unwrap())
        .current_dir(cwd)
        .args(["--exact", name, "--nocapture"])
        .env("ADLC_TRUSTED_GIT_TEST", name)
        .env("ADLC_TRUSTED_GIT_REPO", top)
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

fn child_repo(name: &str) -> Option<std::path::PathBuf> {
    (std::env::var("ADLC_TRUSTED_GIT_TEST").as_deref() == Ok(name))
        .then(|| std::env::var_os("ADLC_TRUSTED_GIT_REPO").unwrap().into())
}

#[cfg(unix)]
fn skips_planted_git(name: &str, directory_mode: u32, git_mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    if let Some(top) = child_repo(name) {
        adlc_evidence::subject(&top, "HEAD", None).unwrap();
        assert!(!top.join("unsafe-used").exists());
        return;
    }
    let repo = Repo::new();
    let tools = Repo::empty();
    std::fs::set_permissions(&tools.0, std::fs::Permissions::from_mode(directory_mode)).unwrap();
    fake_git(&tools.0, &repo.0.join("unsafe-used"), git_mode);
    let path = std::env::join_paths([tools.0.as_path(), std::path::Path::new("/usr/bin")]).unwrap();
    reexec(name, &repo.0, &repo.0, &path);
}

#[cfg(unix)]
#[test]
fn git_resolution_skips_world_writable_path_entry() {
    skips_planted_git(
        "git_resolution_skips_world_writable_path_entry",
        0o777,
        0o755,
    );
}

#[cfg(unix)]
#[test]
fn git_resolution_skips_group_writable_path_entry() {
    skips_planted_git(
        "git_resolution_skips_group_writable_path_entry",
        0o775,
        0o755,
    );
}

#[cfg(unix)]
#[test]
fn untrusted_git_names_skipped_directory_and_next_action() {
    use std::os::unix::fs::PermissionsExt;
    let name = "untrusted_git_names_skipped_directory_and_next_action";
    if let Some(top) = child_repo(name) {
        let error = adlc_evidence::subject(&top, "HEAD", None)
            .expect_err("no trusted git executable is available")
            .to_string();
        let skipped = std::env::var_os("PATH").unwrap();
        assert!(error.contains(skipped.to_str().unwrap()), "{error}");
        assert!(
            error.contains("Install git") && error.contains("PATH"),
            "{error}"
        );
        assert!(!top.join("unsafe-used").exists());
        return;
    }
    let repo = Repo::new();
    let tools = Repo::empty();
    std::fs::set_permissions(&tools.0, std::fs::Permissions::from_mode(0o777)).unwrap();
    fake_git(&tools.0, &repo.0.join("unsafe-used"), 0o755);
    reexec(name, &repo.0, &repo.0, tools.0.as_os_str());
}

#[cfg(unix)]
#[test]
fn git_resolution_skips_world_writable_git_file() {
    skips_planted_git("git_resolution_skips_world_writable_git_file", 0o755, 0o777);
}

#[cfg(unix)]
#[test]
fn git_resolution_skips_group_writable_git_file() {
    skips_planted_git("git_resolution_skips_group_writable_git_file", 0o755, 0o775);
}

#[test]
fn reads_refuse_outside_a_clone() {
    let name = "reads_refuse_outside_a_clone";
    if let Some(top) = child_repo(name) {
        let error = adlc_evidence::subject(&top, "HEAD", None)
            .expect_err("reads must refuse a working directory outside a clone")
            .to_string();
        assert!(error.contains("not inside a git clone"), "{error}");
        assert!(
            error.contains("Run from the clone, or from a directory inside it, then retry."),
            "{error}"
        );
        return;
    }
    let repo = Repo::new();
    let path = std::env::var_os("PATH").unwrap();
    reexec(name, &repo.0, &std::env::temp_dir(), &path);
    reexec(name, &std::env::temp_dir(), &repo.0, &path);
}

#[cfg(unix)]
#[test]
fn reads_never_run_signature_programs() {
    use std::os::unix::fs::PermissionsExt;
    let name = "reads_never_run_signature_programs";
    if let Some(top) = child_repo(name) {
        assert_eq!(adlc_evidence::actor(&top, "HEAD").unwrap(), "person");
        assert!(!top.join("signature-used").exists());
        return;
    }
    let repo = Repo::new();
    let program = repo.0.join("signature-program");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\ntouch '{}'\n",
            repo.0.join("signature-used").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(&repo.0, &["config", "log.showSignature", "true"]);
    git(
        &repo.0,
        &["config", "gpg.program", program.to_str().unwrap()],
    );
    let tree = git(&repo.0, &["rev-parse", "HEAD^{tree}"]);
    let begin = format!("-----{} PGP {}-----", "BEGIN", "SIGNATURE");
    let end = format!("-----{} PGP {}-----", "END", "SIGNATURE");
    let commit = format!(
        "tree {tree}\nauthor Test Author <author@example.org> 1 +0000\ncommitter Test Author <author@example.org> 1 +0000\ngpgsig {begin}\n \n c3ludGhldGlj\n {end}\n\nSynthetic commit\n\nAdlc-Actor: person\n"
    );
    let oid = String::from_utf8(repo::git_bytes(
        &repo.0,
        &["hash-object", "-t", "commit", "-w", "--stdin"],
        commit.as_bytes(),
    ))
    .unwrap();
    git(&repo.0, &["update-ref", "HEAD", oid.trim()]);
    reexec(name, &repo.0, &repo.0, &std::env::var_os("PATH").unwrap());
}

#[cfg(unix)]
fn skips_linked_git(name: &str, link_directory: bool) {
    use std::os::unix::fs::symlink;
    if let Some(top) = child_repo(name) {
        adlc_evidence::subject(&top, "HEAD", None).unwrap();
        assert!(!top.join("unsafe-used").exists());
        return;
    }
    let repo = Repo::new();
    let tools = Repo::empty();
    let bin = repo.0.join("bin");
    std::fs::create_dir(&bin).unwrap();
    fake_git(&bin, &repo.0.join("unsafe-used"), 0o755);
    let entry = if link_directory {
        let entry = tools.0.join("linked-bin");
        symlink(&bin, &entry).unwrap();
        entry
    } else {
        symlink(bin.join("git"), tools.0.join("git")).unwrap();
        tools.0.clone()
    };
    let path = std::env::join_paths([entry.as_path(), std::path::Path::new("/usr/bin")]).unwrap();
    reexec(name, &repo.0, &repo.0, &path);
}

#[cfg(unix)]
#[test]
fn git_resolution_skips_symlinked_path_entry_into_repo() {
    skips_linked_git("git_resolution_skips_symlinked_path_entry_into_repo", true);
}

#[cfg(unix)]
#[test]
fn git_resolution_skips_git_symlink_into_repo() {
    skips_linked_git("git_resolution_skips_git_symlink_into_repo", false);
}
