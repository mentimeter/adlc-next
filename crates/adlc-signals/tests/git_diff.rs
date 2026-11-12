use adlc_signals::*;
use std::sync::atomic::{AtomicU32, Ordering};
use std::{path::Path, process::Command};
static N: AtomicU32 = AtomicU32::new(0);
fn git(top: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(top)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
fn repo(label: &str) -> std::path::PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "{label}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&path).unwrap();
    git(&path, &["init", "--quiet"]);
    path
}
fn commit(top: &Path) {
    git(top, &["add", "."]);
    git(
        top,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "Fixture",
        ],
    );
}
#[test]
fn untracked_files_in_unborn_repository_are_in_the_diff() {
    let top = repo("signals-unborn");
    std::fs::write(top.join("README.md"), "Docs\n").unwrap();
    let diff = read_diff(&top, None).unwrap();
    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].status, Status::Added);
    assert!(diff_rules(&diff, &RepoRules::default()).raised.is_empty());
}
#[test]
fn staged_rename_checks_both_paths() {
    let top = repo("signals-rename");
    std::fs::create_dir_all(top.join(".github/workflows")).unwrap();
    std::fs::write(top.join(".github/workflows/ci.yml"), "run: true\n").unwrap();
    commit(&top);
    git(&top, &["mv", ".github/workflows/ci.yml", "README.md"]);
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert!(diff.files[0].status.renamed_from().is_some());
    let signals = diff_rules(&diff, &RepoRules::default()).raised;
    assert!(signals.iter().any(|s| s.id == SignalId::TrustRootChange));
    assert!(signals.iter().any(|s| s.id == SignalId::BehaviorChange));
}
#[test]
fn deletion_and_untracked_binary_are_changes() {
    let top = repo("signals-delete");
    std::fs::write(top.join("x.rs"), "fn x() {}\n").unwrap();
    commit(&top);
    std::fs::remove_file(top.join("x.rs")).unwrap();
    std::fs::write(top.join("asset.bin"), [0, 1, 2]).unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert!(diff.files.iter().any(|f| f.status == Status::Deleted));
    assert!(diff.files.iter().any(|f| f.binary));
    assert_eq!(
        diff_rules(&diff, &RepoRules::default()).raised[0].id,
        SignalId::BehaviorChange
    );
}
#[cfg(unix)]
#[test]
fn executable_bit_change_is_not_formatting() {
    use std::os::unix::fs::PermissionsExt;
    let top = repo("signals-mode");
    std::fs::write(top.join("run.sh"), "true\n").unwrap();
    commit(&top);
    std::fs::set_permissions(top.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert_eq!(diff.files[0].status, Status::ModeOnly);
    assert_eq!(
        diff_rules(&diff, &RepoRules::default()).raised[0].id,
        SignalId::BehaviorChange
    );
}
fn oid(top: &Path) -> String {
    let out = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(top)
        .output()
        .unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim().into()
}
#[test]
fn gitlink_add_move_and_nested_repo_are_binary_changes() {
    let top = repo("signals-gitlink");
    commit(&top);
    let nested = top.join("module");
    std::fs::create_dir(&nested).unwrap();
    git(&nested, &["init", "--quiet"]);
    commit(&nested);
    let sha = oid(&nested);
    let untracked = read_diff(&top, Some("HEAD")).unwrap();
    assert!(
        untracked
            .files
            .iter()
            .any(|f| f.binary && f.path.trim_end_matches('/') == "module")
    );
    git(
        &top,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{sha},module"),
        ],
    );
    let added = read_diff(&top, Some("HEAD")).unwrap();
    assert!(
        added
            .files
            .iter()
            .any(|f| f.binary && f.new.as_deref() == Some(&sha))
    );
    commit(&top);
    git(&top, &["config", "diff.ignoreSubmodules", "all"]);
    std::fs::write(nested.join("x.rs"), "fn x() {}\n").unwrap();
    commit(&nested);
    let changed = read_diff(&top, Some("HEAD")).unwrap();
    let nested_head = oid(&nested);
    let changed_gitlink = changed.files.iter().any(|file| {
        file.binary
            && file.old.as_deref() == Some(&sha)
            && file.new.as_deref() == Some(&nested_head)
    });
    assert!(changed_gitlink);
    git(&nested, &["checkout", "--quiet", "--detach", &sha]);
    git(&top, &["update-index", "--force-remove", "module"]);
    std::fs::rename(&nested, top.join("moved")).unwrap();
    git(
        &top,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{sha},moved"),
        ],
    );
    let moved = read_diff(&top, Some("HEAD")).unwrap();
    assert!(
        moved
            .files
            .iter()
            .any(|file| file.binary && file.status.renamed_from() == Some("module"))
    );
    for diff in [untracked, added, changed, moved] {
        assert!(
            diff_rules(&diff, &RepoRules::default())
                .raised
                .iter()
                .any(|s| s.id == SignalId::BehaviorChange)
        );
    }
}
#[test]
fn git_errors_name_command_repository_and_next_action() {
    let top = repo("signals-diff-error");
    commit(&top);
    let error = read_diff(&top, Some("not-a-base")).unwrap_err().to_string();
    assert!(
        error.contains("git") && error.contains("diff") && error.contains(top.to_str().unwrap()),
        "{error}"
    );
    assert!(error.contains("Check"), "{error}");
}
#[cfg(unix)]
#[test]
fn making_a_docs_named_file_executable_is_a_behavior_change() {
    use std::os::unix::fs::PermissionsExt;
    let top = repo("signals-docs-mode");
    std::fs::write(top.join("README.md"), "execute\n").unwrap();
    commit(&top);
    std::fs::set_permissions(
        top.join("README.md"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert_eq!(diff.files[0].status, Status::ModeOnly);
    let outcome = diff_rules(&diff, &RepoRules::default());
    assert!(outcome.undecided.is_empty());
    assert!(
        outcome
            .raised
            .iter()
            .any(|s| s.id == SignalId::BehaviorChange)
    );
}
#[cfg(unix)]
#[test]
fn docs_content_and_executable_modes_are_detected_for_all_git_states() {
    use std::os::unix::fs::PermissionsExt;
    for kind in ["modified", "staged", "untracked"] {
        let top = repo("signals-executable-docs");
        let path = top.join(if kind == "modified" {
            "README.md"
        } else {
            "notes.md"
        });
        if kind == "modified" {
            std::fs::write(&path, "before\n").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        commit(&top);
        std::fs::write(&path, "after\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        if kind == "staged" {
            git(&top, &["add", "notes.md"]);
        }
        let diff = read_diff(&top, Some("HEAD")).unwrap();
        let outcome = diff_rules(&diff, &RepoRules::default());
        assert!(outcome.undecided.is_empty(), "{kind}");
        assert!(
            outcome
                .raised
                .iter()
                .any(|s| s.id == SignalId::BehaviorChange),
            "{kind}"
        );
    }
}
#[test]
fn deletions_do_not_turn_missing_modes_into_mode_changes() {
    for (path, sensitive, behavior) in [
        ("README.md", false, false),
        ("auth/x.md", true, false),
        ("src/x.rs", false, true),
    ] {
        let top = repo("signals-deletion-modes");
        let file = top.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "synthetic content\n").unwrap();
        commit(&top);
        std::fs::remove_file(file).unwrap();
        let diff = read_diff(&top, Some("HEAD")).unwrap();
        assert_eq!(diff.files[0].status, Status::Deleted);
        assert!(!diff.files[0].mode_changed, "{path}");
        let rules = RepoRules {
            sensitive: vec!["auth/**".into()],
            trust_root: vec![],
        };
        let outcome = diff_rules(&diff, &rules);
        assert!(outcome.undecided.is_empty());
        assert_eq!(
            outcome
                .raised
                .iter()
                .any(|s| s.id == SignalId::BehaviorChange),
            behavior,
            "{path}"
        );
        assert_eq!(
            outcome
                .raised
                .iter()
                .any(|s| s.id == SignalId::SensitiveCode),
            sensitive,
            "{path}"
        );
    }
}
#[cfg(unix)]
#[test]
fn deleting_executable_or_symlink_docs_preserves_behavior_detection() {
    use std::os::unix::{fs::PermissionsExt, fs::symlink};

    for kind in ["executable", "symlink", "plain"] {
        for staged in [false, true] {
            let top = repo("signals-deleted-executable-docs");
            let path = if kind == "plain" {
                "README.md"
            } else {
                "tools/run.md"
            };
            let file = top.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            if kind == "symlink" {
                symlink("missing-target", &file).unwrap();
            } else {
                std::fs::write(&file, "synthetic content\n").unwrap();
                let mode = if kind == "executable" { 0o755 } else { 0o644 };
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
            }
            commit(&top);
            if staged {
                git(&top, &["rm", path]);
            } else {
                std::fs::remove_file(&file).unwrap();
            }
            let diff = read_diff(&top, Some("HEAD")).unwrap();
            assert_eq!(diff.files.len(), 1);
            assert_eq!(diff.files[0].status, Status::Deleted);
            let outcome = diff_rules(&diff, &RepoRules::default());
            assert!(outcome.undecided.is_empty());
            assert_eq!(
                outcome
                    .raised
                    .iter()
                    .any(|signal| signal.id == SignalId::BehaviorChange),
                kind != "plain",
                "{kind}, staged={staged}"
            );
        }
    }
}
