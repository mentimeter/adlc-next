mod support;
use adlc_packs::changes::{base, changed_files, record_base};

#[test]
fn changes_include_committed_staged_unstaged_untracked_and_deleted_not_ignored() {
    let top = support::scratch("changes");
    for file in ["committed", "staged", "unstaged", "deleted"] {
        std::fs::write(top.join(file), "before").unwrap();
    }
    std::fs::write(top.join(".gitignore"), "ignored\n").unwrap();
    support::commit(&top);
    let state = top.join(".git/run");
    std::fs::create_dir_all(&state).unwrap();
    record_base(&top, &state).unwrap();
    std::fs::write(top.join("committed"), "after").unwrap();
    support::commit(&top);
    std::fs::write(top.join("staged"), "after").unwrap();
    support::git(&top, &["add", "staged"]);
    std::fs::write(top.join("unstaged"), "after").unwrap();
    std::fs::remove_file(top.join("deleted")).unwrap();
    std::fs::write(top.join("untracked"), "new").unwrap();
    std::fs::write(top.join("ignored"), "no").unwrap();
    assert_eq!(
        changed_files(&top, &base(&state).unwrap()).unwrap(),
        ["committed", "deleted", "staged", "unstaged", "untracked"]
    );
}

#[test]
fn an_unborn_base_includes_new_files() {
    let top = support::scratch("unborn");
    let state = top.join(".git/run");
    std::fs::create_dir_all(&state).unwrap();
    record_base(&top, &state).unwrap();
    std::fs::write(top.join("new"), "new").unwrap();
    assert_eq!(
        changed_files(&top, &base(&state).unwrap()).unwrap(),
        ["new"]
    );
}

#[test]
fn saved_base_errors_ask_the_owner_to_restart_the_run() {
    let top = support::scratch("base-errors");
    let state = top.join(".git/run");
    std::fs::create_dir(&state).unwrap();
    record_base(&top, &state).unwrap();
    std::fs::remove_file(state.join("base")).unwrap();
    let error = base(&state).unwrap_err();
    assert!(error.next.contains("restart the run"), "{error}");
    std::fs::write(state.join("base"), "invalid").unwrap();
    let error = base(&state).unwrap_err();
    assert!(error.next.contains("restart the run"), "{error}");
    let error = record_base(&top, &state.join("missing")).unwrap_err();
    assert!(error.next.contains("restart the run"), "{error}");
}
