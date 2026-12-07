#[cfg(unix)]
use crate::groups;
use crate::support::repo;
use repo::{Repo, git};
use std::process::Command;

#[test]
fn git_read_command_ignores_graft_file() {
    let repo = Repo::new();
    let parent = git(&repo.0, &["rev-parse", "HEAD"]);
    let head = repo.commit("branch.md", "Branch change\n");
    std::fs::write(repo.0.join(".git/info/grafts"), format!("{head}\n")).unwrap();
    let output = adlc_evidence::git_read_command(&repo.0)
        .unwrap()
        .args(["rev-list", "--parents", "-1", "HEAD"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        format!("{head} {parent}")
    );
}

// Re-exec instead of changing the process environment of parallel Rust tests.
#[cfg(unix)]
#[test]
fn git_resolution_skips_checkout_and_relative_path_entries() {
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
    let actual = real_git();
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
            "#!/bin/sh\n: > '{}'\nexec '{}' \"$@\"\n",
            marker.display(),
            actual.display()
        );
        let exe = folder.join("git");
        repo::write_executable(&exe, &script, 0o755);
    }
    let path = std::env::join_paths([
        repo.0.join("bin"),
        "relative".into(),
        tools.0.clone(),
        actual.parent().unwrap().into(),
        "/bin".into(),
    ])
    .unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .current_dir(&repo.0)
        .args([
            "--exact",
            "git_program::git_resolution_skips_checkout_and_relative_path_entries",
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
    adlc_conformance::test_env::assert_ran_one_test(&out);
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
        .current_dir(&repo.0)
        .args([
            "--exact",
            "git_program::missing_git_names_install_or_path_action",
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
    adlc_conformance::test_env::assert_ran_one_test(&out);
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
        .current_dir(&repo.0)
        .args([
            "--exact",
            "git_program::clone_reads_pass_canonical_safe_directory",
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
    adlc_conformance::test_env::assert_ran_one_test(&out);
}

#[cfg(unix)]
fn real_git() -> std::path::PathBuf {
    // Use the production lookup without spawning git. The first host git may
    // live under writable package-manager folders that child readers reject.
    let cwd = std::env::current_dir().unwrap();
    let command = adlc_evidence::git_read_command(&cwd).unwrap();
    command.get_program().into()
}

#[cfg(unix)]
fn fake_git(folder: &std::path::Path, marker: &std::path::Path, mode: u32) {
    let script = format!(
        "#!/bin/sh\n: > '{}'\nexec '{}' \"$@\"\n",
        marker.display(),
        real_git().display()
    );
    let exe = folder.join("git");
    repo::write_executable(&exe, &script, mode);
}

fn reexec(name: &str, top: &std::path::Path, cwd: &std::path::Path, path: &std::ffi::OsStr) {
    let out = Command::new(std::env::current_exe().unwrap())
        .current_dir(cwd)
        .args(["--exact", &format!("git_program::{name}"), "--nocapture"])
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
    adlc_conformance::test_env::assert_ran_one_test(&out);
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
    for planted in [tools.0.clone(), tools.0.join("git")] {
        assert!(
            groups::refused_group(&planted),
            "ADLC-FIXTURE-NOT-RUN: {} needs a group that the lookup refuses; add the user to a shared group.",
            planted.display()
        );
    }
    let actual = real_git();
    let path = std::env::join_paths([tools.0.as_path(), actual.parent().unwrap()]).unwrap();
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

/// Homebrew makes its folders writable by macOS's `admin` group, whose members can already sudo.
#[cfg(target_os = "macos")]
#[test]
fn git_resolution_keeps_admin_group_writable_path_entry_on_macos() {
    use std::os::unix::fs::PermissionsExt;
    let name = "git_resolution_keeps_admin_group_writable_path_entry_on_macos";
    if let Some(top) = child_repo(name) {
        adlc_evidence::subject(&top, "HEAD", None).unwrap();
        assert!(top.join("admin-group-used").exists());
        return;
    }
    let repo = Repo::new();
    let tools = Repo::empty();
    if let Err(error) = std::os::unix::fs::chown(&tools.0, None, Some(80)) {
        eprintln!("Not run: this user cannot give a folder to the admin group: {error}.");
        return;
    }
    std::fs::set_permissions(&tools.0, std::fs::Permissions::from_mode(0o775)).unwrap();
    fake_git(&tools.0, &repo.0.join("admin-group-used"), 0o755);
    let actual = real_git();
    let path = std::env::join_paths([tools.0.as_path(), actual.parent().unwrap()]).unwrap();
    reexec(name, &repo.0, &repo.0, &path);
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
        if inside_clone(&top) {
            assert!(
                error.contains("The working directory is not inside a git clone."),
                "{error}"
            );
            assert!(
                error.contains("Run from the clone, or from a directory inside it, then retry."),
                "{error}"
            );
        } else {
            assert!(
                error.contains("The repository directory is not inside a git clone."),
                "{error}"
            );
            assert!(
                error.contains(
                    "Use the clone, or a directory inside it, as the repository, then retry."
                ),
                "{error}"
            );
        }
        return;
    }
    let repo = Repo::new();
    let outside = Repo(repo.0.with_extension("outside"));
    std::fs::create_dir(&outside.0).unwrap();
    if inside_clone(&outside.0) {
        adlc_conformance::test_env::skip(
            name,
            "a temporary folder outside any git checkout",
            "Set TMPDIR to a folder outside any git checkout.",
        );
        return;
    }
    let path = std::env::var_os("PATH").unwrap();
    reexec(name, &repo.0, &outside.0, &path);
    reexec(name, &outside.0, &repo.0, &path);
}

fn inside_clone(path: &std::path::Path) -> bool {
    path.canonicalize()
        .unwrap()
        .ancestors()
        .any(|p| p.join(".git").exists() || p.join("HEAD").is_file() && p.join("objects").is_dir())
}

#[cfg(unix)]
#[test]
fn reads_never_run_signature_programs() {
    let name = "reads_never_run_signature_programs";
    if let Some(top) = child_repo(name) {
        assert_eq!(adlc_evidence::actor(&top, "HEAD").unwrap(), "person");
        assert!(!top.join("signature-used").exists());
        return;
    }
    let repo = Repo::new();
    let program = repo.0.join("signature-program");
    repo::write_executable(
        &program,
        &format!(
            "#!/bin/sh\ntouch '{}'\n",
            repo.0.join("signature-used").display()
        ),
        0o755,
    );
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
    let actual = real_git();
    let path = std::env::join_paths([entry.as_path(), actual.parent().unwrap()]).unwrap();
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

#[cfg(unix)]
#[test]
fn git_resolution_skips_git_symlink_into_world_writable_folder() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let name = "git_resolution_skips_git_symlink_into_world_writable_folder";
    if let Some(top) = child_repo(name) {
        adlc_evidence::subject(&top, "HEAD", None).unwrap();
        assert!(!top.join("unsafe-used").exists());
        return;
    }
    let repo = Repo::new();
    let tools = Repo::empty();
    let real_folder = Repo::empty();
    std::fs::set_permissions(&tools.0, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&real_folder.0, std::fs::Permissions::from_mode(0o777)).unwrap();
    fake_git(&real_folder.0, &repo.0.join("unsafe-used"), 0o755);
    symlink(real_folder.0.join("git"), tools.0.join("git")).unwrap();
    let actual = real_git();
    let path = std::env::join_paths([tools.0.as_path(), actual.parent().unwrap()]).unwrap();
    reexec(name, &repo.0, &repo.0, &path);
}

#[cfg(unix)]
#[test]
fn untrusted_git_names_real_folder_not_empty_path_entry() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let name = "untrusted_git_names_real_folder_not_empty_path_entry";
    if let Some(top) = child_repo(name) {
        let error = adlc_evidence::subject(&top, "HEAD", None)
            .expect_err("no trusted git executable is available")
            .to_string();
        let paths: Vec<_> = std::env::split_paths(&std::env::var_os("PATH").unwrap()).collect();
        let real_folder = paths[0].join("git").canonicalize().unwrap();
        assert!(
            error.contains(&real_folder.parent().unwrap().display().to_string()),
            "{error}"
        );
        assert!(!error.contains(&paths[1].display().to_string()), "{error}");
        assert!(
            error.contains("Install git") && error.contains("PATH"),
            "{error}"
        );
        assert!(!top.join("unsafe-used").exists());
        return;
    }
    let repo = Repo::new();
    let tools = Repo::empty();
    let real_folder = Repo::empty();
    let empty_folder = Repo::empty();
    std::fs::set_permissions(&tools.0, std::fs::Permissions::from_mode(0o755)).unwrap();
    for folder in [&real_folder.0, &empty_folder.0] {
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o777)).unwrap();
    }
    fake_git(&real_folder.0, &repo.0.join("unsafe-used"), 0o755);
    symlink(real_folder.0.join("git"), tools.0.join("git")).unwrap();
    let path = std::env::join_paths([&tools.0, &empty_folder.0]).unwrap();
    reexec(name, &repo.0, &repo.0, &path);
}

#[cfg(unix)]
#[test]
fn missing_git_does_not_name_writable_folder_without_git() {
    use std::os::unix::fs::PermissionsExt;
    let name = "missing_git_does_not_name_writable_folder_without_git";
    if let Some(top) = child_repo(name) {
        let error = adlc_evidence::subject(&top, "HEAD", None)
            .expect_err("no git executable is available")
            .to_string();
        let empty_folder = std::env::var_os("PATH").unwrap();
        assert!(!error.contains(empty_folder.to_str().unwrap()), "{error}");
        assert!(
            error.contains("Install git") && error.contains("PATH"),
            "{error}"
        );
        return;
    }
    let repo = Repo::new();
    let empty_folder = Repo::empty();
    std::fs::set_permissions(&empty_folder.0, std::fs::Permissions::from_mode(0o777)).unwrap();
    reexec(name, &repo.0, &repo.0, empty_folder.0.as_os_str());
}
