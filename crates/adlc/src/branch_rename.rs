//! Follows a renamed run branch from Git's branch reflog.
//!
//! A person or harness can rename an open run's branch (for example, renaming a worktree's
//! placeholder branch to a task branch with `git branch -m`). Git records each rename in
//! the branch's reflog as `Branch: renamed refs/heads/<old> to refs/heads/<new>`.

use crate::{
    git::Repo,
    refusal::Refusal,
    state::{self, RunState, RunStatus},
};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Stdio;

/// Maximum reflog entries inspected when walking a branch's rename chain.
const REFLOG_LIMIT: &str = "500";

/// Previous names of `branch`, newest first, with the Unix timestamp of the rename out of
/// each name. Empty when the reflog is absent, unreadable, or records no renames.
pub(crate) fn rename_ancestors(common_dir: &Path, branch: &str) -> Vec<(String, u64)> {
    let Ok(mut command) = adlc_evidence::git_read_command(common_dir) else {
        return Vec::new();
    };
    let Ok(output) = command
        .arg("--git-dir")
        .arg(common_dir)
        .args([
            "log",
            "-g",
            "--date=unix",
            "-n",
            REFLOG_LIMIT,
            "--format=%gd%x09%gs",
            &format!("refs/heads/{branch}"),
            "--",
        ])
        .stdin(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    parse_rename_chain(branch, &String::from_utf8_lossy(&output.stdout))
}

fn parse_rename_chain(branch: &str, output: &str) -> Vec<(String, u64)> {
    let mut current = branch.to_owned();
    let mut ancestors = Vec::new();
    let mut seen = BTreeSet::from([branch.to_owned()]);
    for line in output.lines() {
        let Some((selector, subject)) = line.split_once('\t') else {
            continue;
        };
        let Some(ts) = selector
            .rsplit_once("@{")
            .and_then(|(_, rest)| rest.strip_suffix('}'))
            .and_then(|digits| digits.parse::<u64>().ok())
        else {
            continue;
        };
        let Some(rest) = subject.strip_prefix("Branch: renamed refs/heads/") else {
            continue;
        };
        let Some((from, to)) = rest.split_once(" to refs/heads/") else {
            continue;
        };
        if to == current && !from.is_empty() {
            if seen.insert(from.to_owned()) {
                ancestors.push((from.to_owned(), ts));
            }
            current = from.to_owned();
        }
    }
    ancestors
}

/// True when `refs/heads/<branch>` exists, or when Git cannot prove it is absent.
fn branch_exists(common_dir: &Path, branch: &str) -> bool {
    let Ok(mut command) = adlc_evidence::git_read_command(common_dir) else {
        return true;
    };
    command
        .arg("--git-dir")
        .arg(common_dir)
        .args([
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_or(true, |status| status.code() != Some(1))
}

fn created_secs(st: &RunState) -> u64 {
    match (
        st.started_at.map(|ms| ms / 1000),
        crate::ids::created_at_secs(&st.run),
    ) {
        (Some(started), Some(created)) => started.min(created),
        (started, created) => started.or(created).unwrap_or(0),
    }
}

fn has_other_open_run(common_dir: &Path, run: &str, branch: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(state::runs_dir(common_dir)) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == run || !crate::ids::is_ticket_id(&name) {
            continue;
        }
        if let Ok(other) = state::load(common_dir, &name)
            && other.status == RunStatus::Open
            && other.branch.as_deref() == Some(branch)
        {
            return true;
        }
    }
    false
}

/// True when `st`'s recorded branch was renamed to `branch` after the run was created and
/// the old branch ref no longer exists.
pub(crate) fn matches_renamed(
    common_dir: &Path,
    branch: &str,
    ancestors: &[(String, u64)],
    st: &RunState,
) -> bool {
    let Some(old) = st.branch.as_deref() else {
        return false;
    };
    if old == branch {
        return false;
    }
    let created = created_secs(st);
    ancestors
        .iter()
        .any(|(name, ts)| name == old && *ts >= created)
        && !branch_exists(common_dir, old)
}

/// Renames a start branch that clashes with a branch-mirror evidence ref, before a run
/// records it. Returns the branch to use and a notice for the start reply.
pub(crate) fn prepare_start(repo: &Repo) -> Result<(Repo, Option<String>), Refusal> {
    let Some(old) = repo.branch.clone() else {
        return Ok((repo.clone(), None));
    };
    if !adlc_evidence::mirror_clash(&old) {
        return Ok((repo.clone(), None));
    }
    let stem = if old == "adlc" {
        "adlc-run".to_owned()
    } else {
        format!("adlc-run/{}", old.trim_start_matches("adlc/"))
    };
    let mut new = stem.clone();
    let mut suffix = 2;
    while branch_exists(&repo.common_dir, &new) {
        new = format!("{stem}-{suffix}");
        suffix += 1;
        if suffix > 100 {
            return Err(Refusal::new(
                "git-failed",
                format!("Could not find a free branch name to replace `{old}`."),
                "Rename the branch with `git branch -m <new name>`, then call start again.",
            ));
        }
    }
    crate::git::git(&repo.top, &["branch", "-m", &old, &new])?;
    let mut renamed = repo.clone();
    renamed.branch = Some(new.clone());
    Ok((
        renamed,
        Some(format!(
            "The branch `{old}` would clash with adlc-next's evidence refs, so start renamed it to `{new}`."
        )),
    ))
}

/// True when `repo.branch` is `st`'s recorded branch, or an open run's renamed branch.
pub(crate) fn is_run_branch(repo: &Repo, st: &RunState) -> bool {
    if repo.branch == st.branch {
        return repo.branch.is_some();
    }
    if st.status != RunStatus::Open {
        return false;
    }
    let (Some(old), Some(new)) = (st.branch.as_deref(), repo.branch.as_deref()) else {
        return false;
    };
    if adlc_evidence::mirror_clash(new) || branch_exists(&repo.common_dir, old) {
        return false;
    }
    let ancestors = rename_ancestors(&repo.common_dir, new);
    let created = created_secs(st);
    ancestors
        .iter()
        .any(|(name, ts)| name == old && *ts >= created)
        && !has_other_open_run(&repo.common_dir, &st.run, new)
}

/// Updates and saves `st.branch` when an open run's branch was renamed to `repo.branch`.
/// Must be called while holding the run lock. Refuses `publication-refused` when the new
/// name lies inside the branch mirror (`refs/heads/adlc/*`).
pub(crate) fn sync(repo: &Repo, dir: &Path, st: &mut RunState) -> Result<bool, Refusal> {
    sync_with(repo, dir, st, false)
}

/// [`sync`] for `stop`, which still stops a run even if its branch moved under `adlc/`.
pub(crate) fn sync_for_stop(repo: &Repo, dir: &Path, st: &mut RunState) -> Result<bool, Refusal> {
    sync_with(repo, dir, st, true)
}

fn sync_with(
    repo: &Repo,
    dir: &Path,
    st: &mut RunState,
    allow_mirror: bool,
) -> Result<bool, Refusal> {
    if st.status != RunStatus::Open {
        return Ok(false);
    }
    let (Some(old), Some(new)) = (st.branch.as_deref(), repo.branch.as_deref()) else {
        return Ok(false);
    };
    if old == new || branch_exists(&repo.common_dir, old) {
        return Ok(false);
    }
    let ancestors = rename_ancestors(&repo.common_dir, new);
    let created = created_secs(st);
    if !ancestors
        .iter()
        .any(|(name, ts)| name == old && *ts >= created)
    {
        return Ok(false);
    }
    if !allow_mirror && adlc_evidence::mirror_clash(new) {
        return Err(Refusal::new(
            "publication-refused",
            format!(
                "The run branch `{}` clashes with the branch mirror refs/heads/adlc/*, which holds run evidence.",
                crate::remote_run::one_line(new)
            ),
            "Rename the branch with `git branch -m <new name>`, then retry.",
        )
        .for_owner());
    }
    if has_other_open_run(&repo.common_dir, &st.run, new) {
        return Ok(false);
    }
    let old = old.to_owned();
    st.branch = Some(new.to_owned());
    st.branch_pushed = None;
    if let Some(state::CloseResult::Pass { branch, .. }) = &mut st.close
        && *branch == old
    {
        *branch = new.to_owned();
    }
    state::save_atomic(dir, st).map_err(|error| state_io(dir, &error))?;
    state::append_log(
        dir,
        &json!({
            "ts": crate::engine::now_millis(),
            "event": "branch-renamed",
            "from": old,
            "to": new,
        }),
    )
    .map_err(|error| state_io(dir, &error))?;
    Ok(true)
}

fn state_io(dir: &Path, error: &std::io::Error) -> Refusal {
    Refusal::new(
        "state-io",
        format!(
            "Could not update the run state in {}: {error}.",
            dir.display()
        ),
        "Check that the folder is writable and the disk is not full, then repeat the request.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_rename_chain_cases() {
        type Case<'a> = (&'a str, &'a str, &'a str, &'a [(&'a str, u64)]);
        let cases: &[Case<'_>] = &[
            (
                "single rename with commits",
                "feat/task",
                "feat/task@{200}\tcommit: add test\n\
                 feat/task@{150}\tBranch: renamed refs/heads/placeholder to refs/heads/feat/task\n\
                 feat/task@{100}\tbranch: Created from main\n",
                &[("placeholder", 150)],
            ),
            (
                "chained renames",
                "c",
                "c@{300}\tBranch: renamed refs/heads/b to refs/heads/c\n\
                 c@{250}\tcommit: mid\n\
                 c@{200}\tBranch: renamed refs/heads/a to refs/heads/b\n",
                &[("b", 300), ("a", 200)],
            ),
            (
                "rename back and forth keeps newest rename per ancestor",
                "b",
                "b@{400}\tBranch: renamed refs/heads/a to refs/heads/b\n\
                 b@{300}\tBranch: renamed refs/heads/b to refs/heads/a\n\
                 b@{200}\tBranch: renamed refs/heads/a to refs/heads/b\n\
                 b@{100}\tBranch: renamed refs/heads/x to refs/heads/a\n",
                &[("a", 400), ("x", 100)],
            ),
            (
                "unrelated rename entry ignored",
                "feat/task",
                "feat/task@{200}\tBranch: renamed refs/heads/other to refs/heads/unrelated\n",
                &[],
            ),
            ("no renames", "main", "main@{100}\tcommit: init\n", &[]),
        ];
        for (name, branch, log, expected) in cases {
            let expected: Vec<(String, u64)> = expected
                .iter()
                .map(|(old, ts)| ((*old).to_owned(), *ts))
                .collect();
            assert_eq!(parse_rename_chain(branch, log), expected, "{name}");
        }
    }

    #[test]
    fn sync_and_find_run_cases() {
        let tmp = crate::testutil::temp_repo("branch-rename");
        let top = tmp.to_path_buf();
        std::fs::write(top.join("a.txt"), "base\n").unwrap();
        crate::testutil::git(&top, &["add", "a.txt"]).unwrap();
        crate::testutil::git(&top, &["commit", "--quiet", "-m", "base"]).unwrap();
        crate::testutil::git(&top, &["checkout", "--quiet", "-b", "placeholder"]).unwrap();
        let common_dir = top.join(".git");

        let save_run = |id: &str, branch: &str, started_at: Option<u64>, status: RunStatus| {
            let dir = state::run_dir(&common_dir, id);
            std::fs::create_dir_all(&dir).unwrap();
            let mut st: RunState = serde_json::from_value(json!({
                "run": id,
                "request": "Synthetic request",
                "branch": branch,
                "session": "s1",
                "open": 0,
                "status": "open",
                "flail": {},
                "waiting_for": "agent",
                "questions": [],
                "answers": [],
            }))
            .unwrap();
            st.started_at = started_at;
            st.status = status;
            st.branch_pushed = Some("abc".into());
            state::save_atomic(&dir, &st).unwrap();
            (dir, st)
        };

        // 1. Single and chained renames after run creation are followed and persisted.
        let id = crate::ids::new_ticket_id();
        let (dir, mut st) = save_run(&id, "placeholder", None, RunStatus::Open);
        crate::testutil::git(&top, &["branch", "-m", "placeholder", "mid-name"]).unwrap();
        crate::testutil::git(&top, &["branch", "-m", "mid-name", "feat/task"]).unwrap();
        let repo = Repo {
            top: top.clone(),
            common_dir: common_dir.clone(),
            branch: Some("feat/task".into()),
        };
        assert_eq!(
            state::find_run(&common_dir, "feat/task").map(|r| r.run),
            Some(id.clone()),
            "find_run follows chained rename"
        );
        assert!(is_run_branch(&repo, &st));
        assert!(sync(&repo, &dir, &mut st).unwrap());
        assert_eq!(st.branch.as_deref(), Some("feat/task"));
        assert_eq!(st.branch_pushed, None);
        assert_eq!(
            state::load(&common_dir, &id).unwrap().branch.as_deref(),
            Some("feat/task")
        );
        let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
        assert!(log.contains("\"event\":\"branch-renamed\""), "{log}");

        // 2. A non-clashing adlc/ branch is followed, while a real mirror clash refuses
        // sync and sync_for_stop still allows it.
        crate::testutil::git(&top, &["branch", "-m", "feat/task", "adlc/bad"]).unwrap();
        let mirror_repo = Repo {
            top: top.clone(),
            common_dir: common_dir.clone(),
            branch: Some("adlc/bad".into()),
        };
        assert!(is_run_branch(&mirror_repo, &st));
        assert!(sync(&mirror_repo, &dir, &mut st).unwrap());
        assert_eq!(st.branch.as_deref(), Some("adlc/bad"));
        crate::testutil::git(&top, &["branch", "-m", "adlc/bad", "adlc/cert/bad"]).unwrap();
        let clash_repo = Repo {
            top: top.clone(),
            common_dir: common_dir.clone(),
            branch: Some("adlc/cert/bad".into()),
        };
        assert!(!is_run_branch(&clash_repo, &st));
        let err = sync(&clash_repo, &dir, &mut st).unwrap_err();
        assert_eq!(err.code, "publication-refused");
        assert!(sync_for_stop(&clash_repo, &dir, &mut st).unwrap());
        assert_eq!(st.branch.as_deref(), Some("adlc/cert/bad"));
        crate::testutil::git(&top, &["branch", "-m", "adlc/cert/bad", "feat/task"]).unwrap();
        assert!(sync(&repo, &dir, &mut st).unwrap());

        // 3. Recreated old branch ref prevents adoption.
        let id2 = crate::ids::new_ticket_id();
        let (dir2, mut st2) = save_run(&id2, "recreated", None, RunStatus::Open);
        crate::testutil::git(&top, &["branch", "recreated"]).unwrap();
        crate::testutil::git(&top, &["branch", "-m", "recreated", "moved-away"]).unwrap();
        crate::testutil::git(&top, &["branch", "recreated"]).unwrap();
        let moved_repo = Repo {
            top: top.clone(),
            common_dir: common_dir.clone(),
            branch: Some("moved-away".into()),
        };
        assert_eq!(
            state::find_run(&common_dir, "moved-away"),
            None,
            "recreated old branch must not be stolen"
        );
        assert!(!sync(&moved_repo, &dir2, &mut st2).unwrap());

        // 4. Rename that predates the run is rejected.
        let future_ms = (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 3600)
            * 1000;
        let id3 = "T-7ZZZZZZZZZ0000000000000001";
        let (dir3, mut st3) = save_run(id3, "old-before", Some(future_ms), RunStatus::Open);
        crate::testutil::git(&top, &["branch", "old-before"]).unwrap();
        crate::testutil::git(&top, &["branch", "-m", "old-before", "new-before"]).unwrap();
        let before_repo = Repo {
            top: top.clone(),
            common_dir: common_dir.clone(),
            branch: Some("new-before".into()),
        };
        assert_eq!(
            state::find_run(&common_dir, "new-before"),
            None,
            "rename predating run must not match"
        );
        assert!(!sync(&before_repo, &dir3, &mut st3).unwrap());

        // 5. Branch already owned by another open run is not stolen.
        let id4 = crate::ids::new_ticket_id();
        let (dir4, mut st4) = save_run(&id4, "dup-old", None, RunStatus::Open);
        let id5 = crate::ids::new_ticket_id();
        let (_dir5, _st5) = save_run(&id5, "dup-new", None, RunStatus::Open);
        crate::testutil::git(&top, &["branch", "dup-old"]).unwrap();
        crate::testutil::git(&top, &["branch", "-m", "dup-old", "dup-new"]).unwrap();
        let dup_repo = Repo {
            top: top.clone(),
            common_dir: common_dir.clone(),
            branch: Some("dup-new".into()),
        };
        assert_eq!(
            state::find_run(&common_dir, "dup-new").map(|r| r.run),
            Some(id5),
            "existing open run on new branch keeps ownership"
        );
        assert!(!sync(&dup_repo, &dir4, &mut st4).unwrap());

        // 6. Rename inside a linked worktree resolves through the shared common_dir.
        let wt = tmp.join("wt-linked");
        crate::testutil::git(
            &top,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "wt-placeholder",
                wt.to_str().unwrap(),
            ],
        )
        .unwrap();
        let id6 = crate::ids::new_ticket_id();
        let (dir6, mut st6) = save_run(&id6, "wt-placeholder", None, RunStatus::Open);
        crate::testutil::git(&wt, &["branch", "-m", "wt-placeholder", "feat/wt-task"]).unwrap();
        let wt_repo = Repo {
            top: wt,
            common_dir: common_dir.clone(),
            branch: Some("feat/wt-task".into()),
        };
        assert_eq!(
            state::find_run(&common_dir, "feat/wt-task").map(|r| r.run),
            Some(id6)
        );
        assert!(sync(&wt_repo, &dir6, &mut st6).unwrap());
        assert_eq!(st6.branch.as_deref(), Some("feat/wt-task"));
    }

    #[test]
    fn prepare_start_allows_adlc_names_and_renames_only_a_mirror_clash() {
        let make = |label: &str, branch: &str| {
            let scratch = crate::testutil::temp_repo(label);
            let top = scratch.to_path_buf();
            std::fs::write(top.join("a.txt"), "base\n").unwrap();
            crate::testutil::git(&top, &["add", "a.txt"]).unwrap();
            crate::testutil::git(&top, &["commit", "--quiet", "-m", "base"]).unwrap();
            crate::testutil::git(&top, &["switch", "--quiet", "-c", branch]).unwrap();
            let repo = Repo {
                top: top.clone(),
                common_dir: top.join(".git"),
                branch: Some(branch.into()),
            };
            (scratch, repo)
        };

        let (_scratch, repo) = make("branch-rename-start-wide", "adlc/repository-checks");
        let (unchanged, notice) = prepare_start(&repo).unwrap();
        assert_eq!(unchanged.branch.as_deref(), Some("adlc/repository-checks"));
        assert_eq!(notice, None);

        let (_scratch, clash) = make("branch-rename-start-clash", "adlc/cert/x");
        let (renamed, notice) = prepare_start(&clash).unwrap();
        assert_eq!(renamed.branch.as_deref(), Some("adlc-run/cert/x"));
        assert!(notice.unwrap().contains("renamed it to `adlc-run/cert/x`"));
        assert_eq!(
            crate::testutil::git(&clash.top, &["branch", "--show-current"])
                .unwrap()
                .trim(),
            "adlc-run/cert/x"
        );

        let (_scratch, bare) = make("branch-rename-start-bare", "adlc");
        crate::testutil::git(&bare.top, &["branch", "adlc-run"]).unwrap();
        let (renamed, notice) = prepare_start(&bare).unwrap();
        assert_eq!(renamed.branch.as_deref(), Some("adlc-run-2"));
        assert!(notice.unwrap().contains("`adlc-run-2`"));
    }
}
