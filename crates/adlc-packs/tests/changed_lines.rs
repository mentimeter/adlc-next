mod support;
use adlc_packs::changes;
use std::process::Command;
fn git(top: &std::path::Path, args: &[&str]) -> String {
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
    String::from_utf8(out.stdout).unwrap().trim().into()
}
#[test]
fn added_edited_deleted_untracked_and_zero_count_hunks() {
    let top = support::scratch("changed-lines");
    std::fs::create_dir_all(top.join("src")).unwrap();
    for file in ["src/a.txt", "src/deleted.txt"] {
        std::fs::write(top.join(file), "one\ntwo\nthree\n").unwrap();
    }
    git(&top, &["add", "."]);
    git(
        &top,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "fixture",
        ],
    );
    let base = git(&top, &["rev-parse", "HEAD"]);
    std::fs::write(top.join("src/a.txt"), "one\nchanged\nthree\nfour\n").unwrap();
    assert_eq!(
        changes::changed_lines(&top, &base, "src/a.txt")
            .unwrap()
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        [2, 4]
    );
    std::fs::write(top.join("src/a.txt"), "one\nthree\n").unwrap();
    assert!(
        changes::changed_lines(&top, &base, "src/a.txt")
            .unwrap()
            .unwrap()
            .is_empty()
    );
    std::fs::write(top.join("src/new.txt"), "new\n").unwrap();
    assert!(
        changes::changed_lines(&top, &base, "src/new.txt")
            .unwrap()
            .is_none()
    );
    git(&top, &["add", "src/new.txt"]);
    assert_eq!(
        changes::changed_lines(&top, &base, "src/new.txt")
            .unwrap()
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        [1]
    );
    std::fs::remove_file(top.join("src/deleted.txt")).unwrap();
    assert!(
        changes::changed_lines(&top, &base, "src/deleted.txt")
            .unwrap()
            .unwrap()
            .is_empty()
    );
}
