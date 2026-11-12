mod support;
use adlc_evidence::*;
use support::*;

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
