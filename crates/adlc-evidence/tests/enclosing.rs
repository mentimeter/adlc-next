#[path = "support/repo.rs"]
mod repo;
use repo::{Repo, git};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

fn child(name: &str) -> bool {
    if std::env::var("ADLC_ENCLOSING_TEST").as_deref() != Ok(name) {
        return false;
    }
    let top = PathBuf::from(std::env::var_os("ADLC_ENCLOSING_REPO").unwrap());
    let planted = PathBuf::from(std::env::var_os("ADLC_ENCLOSING_BIN").unwrap());
    let result = adlc_evidence::git_read_command(&top);
    match name {
        "broken_git_link_refuses_with_next_action" => {
            let error = result.unwrap_err();
            assert!(
                error.message.starts_with("Cannot follow the git link at "),
                "{error:?}"
            );
            assert_eq!(
                error.next,
                "Repair the link (git worktree repair from the main checkout for a worktree, git submodule update --init for a submodule), or remove the stale .git entry, then retry."
            );
        }
        "missing_commondir_target_refuses" => {
            let error = result.unwrap_err();
            assert!(
                error
                    .message
                    .starts_with("Cannot read the shared git folder named in "),
                "{error:?}"
            );
            assert_eq!(
                error.next,
                "Run git worktree repair from the main checkout, or git worktree prune there, then retry."
            );
        }
        "skipped_checkout_entry_is_named" => {
            let error = result.unwrap_err();
            let root = PathBuf::from(std::env::var_os("ADLC_ENCLOSING_ROOT").unwrap());
            assert_eq!(
                error.message,
                format!(
                    "Cannot find a trusted git executable. Skipped git in {}: it is inside the checkout at {}.",
                    planted.canonicalize().unwrap().display(),
                    root.canonicalize().unwrap().display()
                )
            );
            assert!(error.next.contains("Install git"));
            assert!(error.next.contains("write permission"));
            assert!(error.next.contains("A PATH folder inside the clone, an enclosing clone or the main worktree never counts."));
        }
        "unreadable_worktree_entry_refuses" => {
            let error = result.unwrap_err();
            assert!(
                error
                    .message
                    .starts_with("Cannot read the linked worktree entry at "),
                "{error:?}"
            );
            assert_eq!(
                error.next,
                "Make the file readable by you, or run git worktree repair or git worktree prune from the main checkout, then retry."
            );
        }
        "broken_new_workdir_link_refuses" => {
            let error = result.unwrap_err();
            assert!(
                error
                    .message
                    .starts_with("Cannot follow the shared git link at "),
                "{error:?}"
            );
            assert_eq!(
                error.next,
                "Point the link at the main checkout's git folder, or replace the checkout with git worktree add, then retry."
            );
        }
        "separate_git_dir_main_checkout_is_a_known_limit" => {
            // Pin location only. Never execute the planted program, even on Unix.
            assert!(
                Path::new(result.unwrap().get_program())
                    .canonicalize()
                    .unwrap()
                    .starts_with(planted.canonicalize().unwrap())
            );
        }
        _ => {
            let mut command = result.unwrap();
            assert!(
                !Path::new(command.get_program())
                    .canonicalize()
                    .unwrap()
                    .starts_with(planted.canonicalize().unwrap()),
                "resolved a program inside the planted folder"
            );
            #[cfg(unix)]
            assert!(
                command
                    .args(["rev-parse", "HEAD"])
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
            #[cfg(not(unix))]
            let _ = &mut command;
        }
    }
    assert!(!planted.join("planted-used").exists());
    true
}

fn check(name: &str, top: &Path, cwd: &Path, bin: &Path, root: &Path, only: bool) {
    std::fs::create_dir_all(bin).unwrap();
    let program = bin.join(if cfg!(windows) { "git.exe" } else { "git" });
    repo::write_executable(
        &program,
        &format!(
            "#!/bin/sh\n: > '{}'\nexit 1\n",
            bin.join("planted-used").display()
        ),
        0o755,
    );
    let host = adlc_evidence::git_read_command(&std::env::current_dir().unwrap()).unwrap();
    let host = Path::new(host.get_program());
    let paths = if only {
        vec![bin]
    } else {
        vec![bin, host.parent().unwrap()]
    };
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .current_dir(cwd)
        .env("ADLC_ENCLOSING_TEST", name)
        .env("ADLC_ENCLOSING_REPO", top)
        .env("ADLC_ENCLOSING_BIN", bin)
        .env("ADLC_ENCLOSING_ROOT", root)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!bin.join("planted-used").exists());
}

fn nested(name: &str, working: bool, submodule: bool) {
    if child(name) {
        return;
    }
    let outer = Repo::new();
    let source = Repo::new();
    let inner = outer.0.join("inner");
    if submodule {
        git(
            &outer.0,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                source.0.to_str().unwrap(),
                "inner",
            ],
        );
    } else {
        git(
            &outer.0,
            &["clone", source.0.to_str().unwrap(), inner.to_str().unwrap()],
        );
    }
    let top = if working { &source.0 } else { &inner };
    check(name, top, &inner, &outer.0.join("bin"), &outer.0, false);
}

#[test]
fn submodule_skips_git_in_outer_clone() {
    nested("submodule_skips_git_in_outer_clone", false, true);
}
#[test]
fn nested_clone_skips_git_in_outer_clone() {
    nested("nested_clone_skips_git_in_outer_clone", false, false);
}
#[test]
fn nested_working_folder_skips_git_in_outer_clone() {
    nested(
        "nested_working_folder_skips_git_in_outer_clone",
        true,
        false,
    );
}

fn linked(name: &str, bare: bool, relative: bool, missing: bool, separate: bool) {
    if child(name) {
        return;
    }
    let main = Repo::new();
    let scratch = Repo::empty();
    // A plain folder, so only the shared-folder rule can exclude the planted program.
    std::fs::remove_dir_all(scratch.0.join(".git")).unwrap();
    let common = scratch.0.join("common.git");
    let source = if bare {
        git(
            &scratch.0,
            &[
                "clone",
                "--bare",
                main.0.to_str().unwrap(),
                common.to_str().unwrap(),
            ],
        );
        common.clone()
    } else if separate {
        git(
            &main.0,
            &["init", "--separate-git-dir", common.to_str().unwrap()],
        );
        main.0.clone()
    } else {
        main.0.clone()
    };
    let work = scratch.0.join("linked");
    git(
        &source,
        &[
            "worktree",
            "add",
            "--detach",
            work.to_str().unwrap(),
            "HEAD",
        ],
    );
    let gitdir = PathBuf::from(git(&work, &["rev-parse", "--absolute-git-dir"]))
        .canonicalize()
        .unwrap();
    if relative {
        // Move the link target below the worktree, so the relative spelling is portable.
        let local = work.join("metadata");
        std::fs::rename(&gitdir, &local).unwrap();
        let shared = PathBuf::from(git(&source, &["rev-parse", "--git-common-dir"]));
        let shared = if shared.is_absolute() {
            shared
        } else {
            source.join(shared)
        }
        .canonicalize()
        .unwrap();
        std::fs::write(local.join("commondir"), shared.to_str().unwrap()).unwrap();
        std::fs::write(work.join(".git"), "gitdir: metadata\r\n").unwrap();
    }
    if missing {
        std::fs::write(gitdir.join("commondir"), "missing-shared-folder\n").unwrap();
    }
    let bin = if bare {
        common.join("bin")
    } else {
        main.0.join("bin")
    };
    check(name, &work, &work, &bin, &source, false);
}

#[test]
fn linked_worktree_skips_git_in_main_worktree() {
    linked(
        "linked_worktree_skips_git_in_main_worktree",
        false,
        false,
        false,
        false,
    );
}
#[test]
fn bare_worktree_skips_git_in_common_dir() {
    linked(
        "bare_worktree_skips_git_in_common_dir",
        true,
        false,
        false,
        false,
    );
}
#[test]
fn relative_git_link_is_followed() {
    linked("relative_git_link_is_followed", false, true, false, false);
}
#[test]
fn missing_commondir_target_refuses() {
    linked(
        "missing_commondir_target_refuses",
        false,
        false,
        true,
        false,
    );
}
#[test]
fn separate_git_dir_main_checkout_is_a_known_limit() {
    linked(
        "separate_git_dir_main_checkout_is_a_known_limit",
        false,
        false,
        false,
        true,
    );
}

#[test]
fn broken_git_link_refuses_with_next_action() {
    let name = "broken_git_link_refuses_with_next_action";
    if child(name) {
        return;
    }
    let outer = Repo::new();
    let top = outer.0.join("inner");
    std::fs::create_dir(&top).unwrap();
    for contents in ["gitdir: missing\n", "not a git link\n"] {
        std::fs::write(top.join(".git"), contents).unwrap();
        check(name, &top, &top, &outer.0.join("bin"), &outer.0, false);
    }
}

#[test]
fn skipped_checkout_entry_is_named() {
    let name = "skipped_checkout_entry_is_named";
    if child(name) {
        return;
    }
    let repo = Repo::new();
    check(name, &repo.0, &repo.0, &repo.0.join("bin"), &repo.0, true);
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn other_case_path_entry_counts_as_inside() {
    let name = "other_case_path_entry_counts_as_inside";
    if child(name) {
        return;
    }
    let repo = Repo::new();
    let bin = repo.0.join("MixedCaseBin");
    std::fs::create_dir(&bin).unwrap();
    let changed = repo.0.join("mixedcasebin");
    if !changed.exists() {
        eprintln!("skipped: case-changed PATH folder does not exist");
        return;
    }
    check(name, &repo.0, &repo.0, &changed, &repo.0, false);
}

#[test]
fn bare_layout_ancestor_is_skipped() {
    let name = "bare_layout_ancestor_is_skipped";
    if child(name) {
        return;
    }
    let source = Repo::new();
    let holder = Repo::empty();
    std::fs::remove_dir_all(holder.0.join(".git")).unwrap();
    let outer = holder.0.join("outer.git");
    git(
        &holder.0,
        &[
            "clone",
            "--bare",
            source.0.to_str().unwrap(),
            outer.to_str().unwrap(),
        ],
    );
    let inner = outer.join("inner");
    git(
        &holder.0,
        &["clone", source.0.to_str().unwrap(), inner.to_str().unwrap()],
    );
    check(name, &inner, &inner, &outer.join("bin"), &outer, false);
}

#[cfg(unix)]
#[test]
fn symlinked_path_folder_inside_clone_is_skipped() {
    let name = "symlinked_path_folder_inside_clone_is_skipped";
    if child(name) {
        return;
    }
    let repo = Repo::new();
    let tools = Repo::empty();
    std::fs::remove_dir_all(tools.0.join(".git")).unwrap();
    let bin = repo.0.join("bin");
    std::os::unix::fs::symlink(&tools.0, &bin).unwrap();
    let scratch = Repo::empty();
    std::fs::remove_dir_all(scratch.0.join(".git")).unwrap();
    let alias = scratch.0.join("alias");
    std::os::unix::fs::symlink(&repo.0, &alias).unwrap();
    check(name, &repo.0, &repo.0, &alias.join("bin"), &repo.0, false);
}

#[cfg(unix)]
#[test]
fn unsearchable_enclosing_git_folder_keeps_the_checkout_root() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let name = "unsearchable_enclosing_git_folder_keeps_the_checkout_root";
    if child(name) {
        return;
    }
    let outer = Repo::new();
    if outer.0.metadata().unwrap().uid() == 0 {
        eprintln!("skipped: {name}: root ignores permission modes");
        return;
    }
    let source = Repo::new();
    let inner = outer.0.join("inner");
    git(
        &outer.0,
        &["clone", source.0.to_str().unwrap(), inner.to_str().unwrap()],
    );
    struct RestorePermissions(PathBuf, std::fs::Permissions);
    impl Drop for RestorePermissions {
        fn drop(&mut self) {
            std::fs::set_permissions(&self.0, self.1.clone()).unwrap();
        }
    }
    let folder = outer.0.join(".git");
    let _restore = RestorePermissions(folder.clone(), folder.metadata().unwrap().permissions());
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o000)).unwrap();
    check(name, &inner, &inner, &outer.0.join("bin"), &outer.0, false);
}

#[cfg(unix)]
#[test]
fn git_folder_link_to_worktree_metadata_is_followed() {
    let name = "git_folder_link_to_worktree_metadata_is_followed";
    if child(name) {
        return;
    }
    let main = Repo::new();
    let scratch = Repo::empty();
    std::fs::remove_dir_all(scratch.0.join(".git")).unwrap();
    let work = scratch.0.join("linked");
    git(
        &main.0,
        &[
            "worktree",
            "add",
            "--detach",
            work.to_str().unwrap(),
            "HEAD",
        ],
    );
    let gitdir = PathBuf::from(git(&work, &["rev-parse", "--absolute-git-dir"]))
        .canonicalize()
        .unwrap();
    std::fs::remove_file(work.join(".git")).unwrap();
    std::os::unix::fs::symlink(gitdir, work.join(".git")).unwrap();
    check(name, &work, &work, &main.0.join("bin"), &main.0, false);
}

/// Add linked worktrees `first` and `second` of a new main clone, below a plain folder.
fn worktrees() -> (Repo, Repo, PathBuf, PathBuf) {
    let main = Repo::new();
    let scratch = Repo::empty();
    std::fs::remove_dir_all(scratch.0.join(".git")).unwrap();
    let first = scratch.0.join("first");
    let second = scratch.0.join("second");
    for work in [&first, &second] {
        git(
            &main.0,
            &[
                "worktree",
                "add",
                "--detach",
                work.to_str().unwrap(),
                "HEAD",
            ],
        );
    }
    (main, scratch, first, second)
}

#[test]
fn sibling_worktree_skips_git_in_sibling() {
    let name = "sibling_worktree_skips_git_in_sibling";
    if child(name) {
        return;
    }
    let (_main, _scratch, first, second) = worktrees();
    check(name, &first, &first, &second.join("bin"), &second, false);
}

#[test]
fn main_checkout_skips_git_in_linked_worktree() {
    let name = "main_checkout_skips_git_in_linked_worktree";
    if child(name) {
        return;
    }
    let (main, _scratch, first, _second) = worktrees();
    check(name, &main.0, &main.0, &first.join("bin"), &first, false);
}

#[test]
fn pruned_worktree_entry_is_skipped() {
    let name = "pruned_worktree_entry_is_skipped";
    if child(name) {
        return;
    }
    let (_main, _scratch, first, second) = worktrees();
    // The checkout is gone, but its entry stays until git worktree prune.
    std::fs::remove_dir_all(&second).unwrap();
    let gitdir = PathBuf::from(git(&first, &["rev-parse", "--git-common-dir"]));
    let gitdir = if gitdir.is_absolute() {
        gitdir
    } else {
        first.join(gitdir)
    };
    assert!(gitdir.join("worktrees/second/gitdir").is_file());
    check(name, &first, &first, &first.join("bin"), &first, false);
}

#[cfg(unix)]
#[test]
fn unreadable_worktree_entry_refuses() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let name = "unreadable_worktree_entry_refuses";
    if child(name) {
        return;
    }
    let (main, _scratch, first, _second) = worktrees();
    if main.0.metadata().unwrap().uid() == 0 {
        eprintln!("skipped: {name}: root ignores permission modes");
        return;
    }
    let entry = main.0.join(".git/worktrees/second/gitdir");
    std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o000)).unwrap();
    check(name, &first, &first, &main.0.join("bin"), &main.0, false);
}

#[cfg(unix)]
#[test]
fn new_workdir_skips_git_in_main_checkout() {
    let name = "new_workdir_skips_git_in_main_checkout";
    if child(name) {
        return;
    }
    let main = Repo::new();
    let scratch = Repo::empty();
    std::fs::remove_dir_all(scratch.0.join(".git")).unwrap();
    let work = scratch.0.join("new-workdir");
    git(
        &main.0,
        &["clone", main.0.to_str().unwrap(), work.to_str().unwrap()],
    );
    // git-new-workdir shares these entries without a commondir file.
    for entry in ["objects", "refs"] {
        std::fs::remove_dir_all(work.join(".git").join(entry)).unwrap();
        std::os::unix::fs::symlink(
            main.0.join(".git").join(entry),
            work.join(".git").join(entry),
        )
        .unwrap();
    }
    std::fs::remove_file(work.join(".git/config")).unwrap();
    std::os::unix::fs::symlink(main.0.join(".git/config"), work.join(".git/config")).unwrap();
    assert!(!work.join(".git/commondir").exists());
    check(name, &work, &work, &main.0.join("bin"), &main.0, false);
}

#[cfg(unix)]
#[test]
fn broken_new_workdir_link_refuses() {
    let name = "broken_new_workdir_link_refuses";
    if child(name) {
        return;
    }
    let outer = Repo::new();
    let source = Repo::new();
    let work = outer.0.join("inner");
    git(
        &outer.0,
        &["clone", source.0.to_str().unwrap(), work.to_str().unwrap()],
    );
    std::fs::remove_dir_all(work.join(".git/refs")).unwrap();
    std::os::unix::fs::symlink(outer.0.join("missing/refs"), work.join(".git/refs")).unwrap();
    check(name, &work, &work, &outer.0.join("bin"), &outer.0, false);
}
