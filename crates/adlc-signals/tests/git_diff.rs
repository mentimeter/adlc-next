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
    assert!(matches!(diff.files[0].status, Status::Renamed { .. }));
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
