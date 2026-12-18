//! Changes that a person makes to origin's run branch on the host while a run is open, such
//! as GitHub's "Update branch" button (contract §9.3, "The run branch"). Each one works in a
//! separate clone of origin, so the run's own clone gets no object of it.

use crate::fixture::{Repo, git};
use std::path::Path;

/// What happens to origin's run branch on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OriginChange {
    /// "Update branch": a clean merge of origin's default branch into the run branch.
    UpdateMerge,
    /// "Update branch" pressed twice, with a new default-branch commit between the presses.
    TwoUpdateMerges,
    /// A merge of the default branch with an edit of its own.
    HandEditedMerge,
    /// A clean merge of a branch that is not the default branch.
    OtherBranchMerge,
    /// "Update with rebase": the run branch's commits replayed onto the default branch.
    Rebase,
}

/// A clone of origin at `remote`, on origin's `branch`.
pub fn host(remote: &Path, branch: &str) -> Repo {
    let host = Repo::empty();
    git(
        &host.0,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(&host.0, &["fetch", "--quiet", "origin"]);
    git(
        &host.0,
        &[
            "checkout",
            "--quiet",
            "-B",
            branch,
            &format!("origin/{branch}"),
        ],
    );
    host
}

/// A new commit on origin's `main` that changes only `file`.
pub fn advance_main(remote: &Path, file: &str, text: &str) -> String {
    let host = host(remote, "main");
    let commit = host.commit(file, text);
    git(&host.0, &["push", "--quiet", "origin", "main"]);
    commit
}

/// Applies `change` to origin's `branch` and returns origin's new tip.
pub fn change_origin(remote: &Path, branch: &str, change: OriginChange) -> String {
    advance_main(remote, "main-update.txt", "main update\n");
    let host = host(remote, branch);
    let merge = |host: &Repo, from: &str| {
        git(
            &host.0,
            &[
                "merge",
                "--quiet",
                "--no-ff",
                "--no-edit",
                "--no-gpg-sign",
                from,
            ],
        );
    };
    match change {
        OriginChange::UpdateMerge => merge(&host, "origin/main"),
        OriginChange::TwoUpdateMerges => {
            merge(&host, "origin/main");
            git(&host.0, &["push", "--quiet", "origin", branch]);
            advance_main(remote, "main-second.txt", "second main update\n");
            git(&host.0, &["fetch", "--quiet", "origin"]);
            merge(&host, "origin/main");
        }
        OriginChange::HandEditedMerge => {
            git(
                &host.0,
                &["merge", "--quiet", "--no-ff", "--no-commit", "origin/main"],
            );
            std::fs::write(host.0.join("hand-edit.txt"), "not from main\n").unwrap();
            git(&host.0, &["add", "hand-edit.txt"]);
            git(
                &host.0,
                &["commit", "--quiet", "--no-gpg-sign", "--no-edit"],
            );
        }
        OriginChange::OtherBranchMerge => {
            git(
                &host.0,
                &["checkout", "--quiet", "-b", "side", "origin/main"],
            );
            host.commit("side.txt", "a side branch\n");
            git(&host.0, &["checkout", "--quiet", branch]);
            merge(&host, "side");
        }
        OriginChange::Rebase => {
            git(
                &host.0,
                &["rebase", "--quiet", "--no-gpg-sign", "origin/main"],
            );
        }
    }
    git(
        &host.0,
        &[
            "push",
            "--quiet",
            "--force",
            "origin",
            &format!("HEAD:refs/heads/{branch}"),
        ],
    );
    host.head()
}

/// The merge commits in `range` of the clone at `repo`.
pub fn merges(repo: &Path, range: &str) -> Vec<String> {
    git(repo, &["rev-list", "--merges", range])
        .lines()
        .map(str::to_owned)
        .collect()
}
