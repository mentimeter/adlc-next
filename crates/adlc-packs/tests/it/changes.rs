use crate::support;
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

#[test]
fn edited_flagged_files_are_refused_with_the_update_index_fix() {
    for (flag, undo) in [
        ("--assume-unchanged", "--no-assume-unchanged"),
        ("--skip-worktree", "--no-skip-worktree"),
    ] {
        let top = support::scratch("flagged-edited");
        std::fs::write(top.join("file"), "before").unwrap();
        support::commit(&top);
        let base = support::git(&top, &["rev-parse", "HEAD"]);
        support::git(&top, &["update-index", flag, "file"]);
        std::fs::write(top.join("file"), "after").unwrap();
        let error = changed_files(&top, &base).unwrap_err();
        assert!(error.to_string().contains("git update-index"), "{error}");
        assert!(error.to_string().contains(undo), "{error}");
    }
}

#[test]
fn flagged_files_matching_the_index_still_count_against_the_base() {
    for flag in ["--assume-unchanged", "--skip-worktree"] {
        let top = support::scratch("flagged-matches-index");
        std::fs::write(top.join("file"), "before").unwrap();
        support::commit(&top);
        let base = support::git(&top, &["rev-parse", "HEAD"]);
        std::fs::write(top.join("file"), "after").unwrap();
        support::commit(&top);
        support::git(&top, &["update-index", flag, "file"]);
        assert_eq!(changed_files(&top, &base).unwrap(), ["file"]);
    }
}

#[test]
fn absent_sparse_entry_passes() {
    let top = support::scratch("sparse-absent");
    support::git(&top, &["config", "core.sparseCheckout", "true"]);
    std::fs::write(top.join("file"), "before").unwrap();
    support::commit(&top);
    let base = support::git(&top, &["rev-parse", "HEAD"]);
    support::git(&top, &["update-index", "--skip-worktree", "file"]);
    std::fs::remove_file(top.join("file")).unwrap();
    assert!(changed_files(&top, &base).unwrap().is_empty());
}
