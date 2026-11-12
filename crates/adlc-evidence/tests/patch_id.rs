mod support;
use adlc_evidence::*;
use support::*;

#[test]
fn patch_id_ignores_diff_display_configuration_and_file_order() {
    let repo = Repo::new();
    let original: String = (0..40).map(|n| format!("line {n}\n")).collect();
    repo.commit("a.txt", &original);
    let base = repo.commit("z.txt", &original);
    let changed = original
        .replace("line 4\n", "changed four\n")
        .replace("line 16\n", "changed sixteen\n");
    repo.commit("a.txt", &changed);
    repo.commit("z.txt", &changed.replace("four", "FOUR"));
    let before = subject(&repo.0, "HEAD", Some(&base)).unwrap();
    std::fs::write(repo.0.join(".git/reverse-order"), "z.txt\na.txt\n").unwrap();
    git(&repo.0, &["config", "diff.noprefix", "true"]);
    git(&repo.0, &["config", "diff.interHunkContext", "10"]);
    git(&repo.0, &["config", "diff.orderFile", ".git/reverse-order"]);
    git(&repo.0, &["config", "diff.indentHeuristic", "false"]);
    assert_eq!(
        before.patch_id,
        subject(&repo.0, "HEAD", Some(&base)).unwrap().patch_id
    );
}

#[test]
fn patch_id_uses_merge_base_when_main_moves_without_rebase() {
    let repo = Repo::new();
    git(&repo.0, &["checkout", "-q", "-b", "change"]);
    repo.commit("change.txt", "change\n");
    let before = subject(&repo.0, "change", Some("main")).unwrap();
    assert!(before.patch_id.is_some());
    git(&repo.0, &["checkout", "-q", "main"]);
    repo.commit("independent.txt", "new base\n");
    assert_eq!(
        before.patch_id,
        subject(&repo.0, "change", Some("main")).unwrap().patch_id
    );
}

#[test]
fn patch_id_survives_clean_rebase() {
    let repo = Repo::new();
    git(&repo.0, &["checkout", "-q", "-b", "change"]);
    repo.commit("change.txt", "new behavior\n");
    let before = subject(&repo.0, "HEAD", Some("main")).unwrap();
    assert!(before.patch_id.is_some());
    git(&repo.0, &["checkout", "-q", "main"]);
    repo.commit("unrelated.txt", "independent\n");
    git(&repo.0, &["checkout", "-q", "change"]);
    git(&repo.0, &["rebase", "main"]);
    let after = subject(&repo.0, "HEAD", Some("main")).unwrap();
    assert_ne!(before.git_commit, after.git_commit);
    assert_eq!(before.patch_id, after.patch_id);
}

#[test]
fn different_change_different_patch_id() {
    let repo = Repo::new();
    let base = git(&repo.0, &["rev-parse", "HEAD"]);
    repo.commit("change.txt", "first\n");
    let one = subject(&repo.0, "HEAD", Some(&base)).unwrap();
    repo.commit("change.txt", "second\n");
    let two = subject(&repo.0, "HEAD", Some(&base)).unwrap();
    assert!(one.patch_id.is_some());
    assert_ne!(one.patch_id, two.patch_id);
    let empty = subject(&repo.0, &base, Some(&base)).unwrap();
    assert!(empty.patch_id.is_none());
    let no_base = subject(&repo.0, "HEAD", None).unwrap();
    assert!(no_base.patch_id.is_none());
    assert!(
        serde_json::to_value(no_base)
            .unwrap()
            .get("patchId")
            .is_none()
    );
}
