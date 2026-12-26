//! New untracked ignore files that a tool writes after `start` (contract §9.2, "Ignore
//! files written after start").
//!
//! A hook manager or a code generator can write a self-ignoring ignore file during a
//! package install, after `start` saved the baseline. The clean check still counts it, so
//! that an agent cannot hide work. When such files are the only changes, and none is in
//! the step's write list, the core does not ask the agent to fix them. It asks the owner
//! once whether to accept them for this run. On `accept`, the core adds them, and the
//! files they hide, to the run's ignore baseline with their hashes.
//!
//! An ignore file in a folder where git tracks no file needs no question either. An install
//! wrote it, and a new or changed file that it hides still counts: the core adds it and the
//! files it hides to the baseline at once, and the reply names it.
//!
//! A folder that a tool owns needs no question (contract §9.2, "Folders that tools own").
//! The clean check drops it and calls [`seen`]. The reply of the request then names each
//! folder once, and the run folder keeps the list for the run report.
use crate::{git::Repo, refusal::Refusal, state};
use adlc_evidence::ignore_baseline::{self as inner, Candidates};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::Path;

/// The core-owned file in the run folder that lists the tool-owned folders of the run.
pub(crate) const OWNED_FILE: &str = "tool-owned.json";

thread_local! {
    /// The tool-owned folders that the clean checks of this request dropped.
    static SEEN: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
    /// The ignore files that the clean checks of this request added to the baseline.
    static ACCEPTED: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
}

/// Notes the tool-owned `folders` that a clean check dropped, for [`take_notice`].
pub(crate) fn seen(folders: &BTreeSet<String>) {
    SEEN.with(|seen| seen.borrow_mut().extend(folders.iter().cloned()));
}

/// The tool-owned folders that the run folder `dir` lists, in order.
pub(crate) fn recorded(dir: &Path) -> Vec<String> {
    std::fs::read(dir.join(OWNED_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<String>>(&bytes).ok())
        .unwrap_or_default()
}

/// The run notice for the tool-owned folders that this request found and that the open
/// run of `repo` did not list yet. Adds them to the run's list. Without an open run, or
/// without a new folder, it gives `None`.
pub(crate) fn take_notice(repo: &Repo) -> Option<String> {
    let seen = SEEN.with(|seen| std::mem::take(&mut *seen.borrow_mut()));
    let accepted = ACCEPTED.with(|accepted| std::mem::take(&mut *accepted.borrow_mut()));
    let accepted = (!accepted.is_empty()).then(|| {
        let files: Vec<&str> = accepted.iter().map(String::as_str).collect();
        accepted_notice(&files)
    });
    if seen.is_empty() {
        return accepted;
    }
    let Some(dir) = run_dir(repo) else {
        return accepted;
    };
    let mut listed: BTreeSet<String> = recorded(&dir).into_iter().collect();
    let new: Vec<&str> = seen
        .iter()
        .filter(|folder| !listed.contains(*folder))
        .map(String::as_str)
        .collect();
    if new.is_empty() {
        return accepted;
    }
    let notice = owned_notice(&new);
    listed.extend(seen.iter().cloned());
    let bytes = serde_json::to_vec_pretty(&listed).expect("a folder list is plain JSON");
    // The list only feeds the run report. A failed write names the folders again later.
    if std::fs::write(dir.join(OWNED_FILE), bytes).is_err() {
        return accepted;
    }
    Some(match accepted {
        Some(accepted) => format!("{notice} {accepted}"),
        None => notice,
    })
}

/// The notice that names ignore files that the core added to the run's baseline.
pub(crate) fn accepted_notice(files: &[&str]) -> String {
    format!(
        "These ignore files do not count as the run's changes, because they appeared after start in a folder where git tracks no file: {}. The core keeps them, and the files they hide, out of this run's changes while their bytes stay the same. A new or changed file that they hide still counts.",
        crate::statements::list_paths(files)
    )
}

/// The notice that names tool-owned folders.
pub(crate) fn owned_notice(folders: &[&str]) -> String {
    format!(
        "These folders do not count as the run's changes, because a tool owns them: {}. Each one holds an untracked .gitignore that ignores the whole folder, and git tracks no file in it. Committed code that needs a file from them fails in CI, because the file is not in the commit.",
        crate::statements::list_paths(folders)
    )
}

/// The core-owned file in the run folder that holds the files the owner is asked about.
pub(crate) const FILE: &str = "ignore-accept.json";
/// The next action of the refusal. The engine opens the owner question for it.
pub(crate) const NEXT: &str = "Do not commit, change or delete these ignore files or their folders. The core asks the owner whether to accept them for this run.";
/// The answer that accepts the files.
pub(crate) const ACCEPT: &str = "accept";

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Pending {
    step: String,
    #[serde(flatten)]
    files: Candidates,
}

fn refusal(error: inner::Error) -> Refusal {
    Refusal::new(error.code, error.message, error.next)
}

fn run_dir(repo: &Repo) -> Option<std::path::PathBuf> {
    let run = repo
        .branch
        .as_deref()
        .and_then(|branch| state::find_run(&repo.common_dir, branch))
        .filter(|run| run.status == state::RunStatus::Open)?;
    Some(state::run_dir(&repo.common_dir, &run.run))
}

/// What [`check`] found.
#[derive(Debug)]
pub(crate) enum Found {
    /// The owner is asked: the refusal for the step.
    Ask(Refusal),
    /// The core added the files to the run's baseline. The caller checks the tree again.
    Accepted,
}

/// What to do for `changed` at `step` when every change is a new untracked ignore file in the
/// top-level repository, outside `may_write` and outside run files. When git tracks no file in
/// the folder of each one, the core adds the files and the files they hide to the run's
/// baseline. Otherwise it saves the files and their hashes for the owner question. `None`
/// leaves the usual refusal.
pub(crate) fn check(
    repo: &Repo,
    step: &str,
    changed: &[String],
    may_write: &[String],
) -> Result<Option<Found>, Refusal> {
    if changed.is_empty() || matches!(step, "start" | "rebase" | "reopen") {
        return Ok(None);
    }
    let is_candidate = |path: &String| {
        let name = path.rsplit('/').next().unwrap_or_default();
        name.eq_ignore_ascii_case(".gitignore")
            && !path
                .get(..".adlc/changes/".len())
                .is_some_and(|start| start.eq_ignore_ascii_case(".adlc/changes/"))
            && !may_write
                .iter()
                .any(|glob| adlc_paths::glob::matches(glob, path))
    };
    if !changed.iter().all(is_candidate) {
        return Ok(None);
    }
    let Some(dir) = run_dir(repo) else {
        return Ok(None);
    };
    // A tracked ignore file with changes, or a file inside a submodule, keeps the strict rule.
    let untracked = adlc_evidence::GitReader::open(&repo.top)
        .and_then(|reader| reader.untracked())
        .map_err(|error| Refusal::new("evidence", error.message, error.next))?;
    if !changed.iter().all(|path| untracked.contains(path)) {
        return Ok(None);
    }
    let files = inner::candidates(&repo.top, changed).map_err(refusal)?;
    if in_untracked_folders(repo, changed)? {
        let mut baseline = inner::saved(&dir).unwrap_or_else(inner::Baseline::empty);
        baseline.accept(&repo.top, &files).map_err(refusal)?;
        inner::save(&dir, &baseline).map_err(refusal)?;
        let _ = state::append_log(
            &dir,
            &serde_json::json!({
                "ts": crate::engine::now_millis(),
                "event": "ignore-accepted",
                "step": step,
                "files": changed,
            }),
        );
        ACCEPTED.with(|accepted| accepted.borrow_mut().extend(changed.iter().cloned()));
        return Ok(Some(Found::Accepted));
    }
    save(&dir, step, &files)?;
    let paths: Vec<&str> = changed.iter().map(String::as_str).collect();
    Ok(Some(Found::Ask(Refusal::new(
        "uncommitted-changes",
        format!(
            "Cannot record `{step}`: ignore files appeared after start, outside this step's write list: {}.",
            crate::statements::list_paths(&paths)
        ),
        NEXT,
    ))))
}

/// Whether each ignore file of `paths` is in a folder below the top where git tracks no file.
/// Such a file cannot hide a change to a tracked file.
fn in_untracked_folders(repo: &Repo, paths: &[String]) -> Result<bool, Refusal> {
    let reader = adlc_evidence::GitReader::open(&repo.top)
        .map_err(|error| Refusal::new("evidence", error.message, error.next))?;
    for path in paths {
        let Some((folder, _)) = path.rsplit_once('/') else {
            return Ok(false);
        };
        let out = reader
            .command()
            .args(["ls-files", "-z", "--cached", "--", &format!("{folder}/")])
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|error| {
                Refusal::new(
                    "evidence",
                    format!("Cannot list the tracked files in {folder}: {error}."),
                    "Check that git runs in this checkout, then call done again.",
                )
            })?;
        if !out.status.success() || !out.stdout.is_empty() {
            return Ok(false);
        }
    }
    Ok(true)
}

fn save(dir: &Path, step: &str, files: &Candidates) -> Result<(), Refusal> {
    let pending = Pending {
        step: step.to_owned(),
        files: files.clone(),
    };
    let bytes = serde_json::to_vec_pretty(&pending).expect("the pending files are plain JSON");
    let path = dir.join(FILE);
    std::fs::write(&path, bytes).map_err(|error| {
        Refusal::new(
            "state-io",
            format!(
                "Could not write the run state at {}: {error}.",
                path.display()
            ),
            "Check that the folder is writable and the disk is not full, then repeat the request.",
        )
    })
}

fn load(dir: &Path, step: &str) -> Option<Candidates> {
    let bytes = std::fs::read(dir.join(FILE)).ok()?;
    let pending: Pending = serde_json::from_slice(&bytes).ok()?;
    (pending.step == step).then_some(pending.files)
}

/// The owner question for the files that [`check`] saved for `step`, or `None`.
pub(crate) fn question_text(dir: &Path, step: &str) -> Option<String> {
    let files = load(dir, step)?;
    let ignore: Vec<&str> = files.ignore_files.keys().map(String::as_str).collect();
    let hidden: Vec<&str> = files.hidden.keys().map(String::as_str).collect();
    let hides = match hidden.len() {
        0 => "They hide no other files.".to_owned(),
        1 => format!("They hide 1 file: {}.", hidden[0]),
        count => format!(
            "They hide {count} files: {}.",
            crate::statements::list_paths(&hidden)
        ),
    };
    Some(format!(
        "Step `{step}` found ignore files that appeared after the run started: {}. {hides} A tool usually writes these, for example a hook manager during a package install. The agent's write list for this step does not include them. Reply accept if you expect these files: the core keeps them out of this run's changes while their bytes stay the same, and a new or changed file that they hide still counts. Reply stop to end the run.",
        crate::statements::list_paths(&ignore)
    ))
}

/// Adds the saved files of `step` to the run's ignore baseline, when they are unchanged.
pub(crate) fn accept(repo: &Repo, run: &str, step: &str) -> Result<(), Refusal> {
    let dir = state::run_dir(&repo.common_dir, run);
    let Some(files) = load(&dir, step) else {
        return Err(Refusal::new(
            "unknown-question",
            format!("There are no ignore files to accept at `{step}`."),
            "Relay the open question's options to the owner.",
        ));
    };
    let mut baseline = inner::saved(&dir).unwrap_or_else(inner::Baseline::empty);
    baseline.accept(&repo.top, &files).map_err(refusal)?;
    inner::save(&dir, &baseline).map_err(refusal)?;
    clear(&dir);
    Ok(())
}

/// Removes the saved question files. A later refusal saves them again.
pub(crate) fn clear(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(FILE));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retroactive::entry::{DIRTY_HIDDEN_NEXT, DIRTY_NEXT};
    use crate::statements::{DONE_CLEAN_NEXT, require_clean_with_baseline};

    fn write(dir: &Path, path: &str, text: &str) {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn plain_repo(label: &str, tracked: &[(&str, &str)]) -> (crate::testutil::Scratch, Repo) {
        let tmp = crate::testutil::temp_repo(label);
        write(&tmp, "README.md", "Base docs\n");
        for (path, text) in tracked {
            write(&tmp, path, text);
        }
        crate::testutil::git(&tmp, &["add", "."]).unwrap();
        crate::testutil::git(&tmp, &["commit", "--quiet", "-m", "base"]).unwrap();
        let repo = crate::git::discover(&tmp).unwrap();
        (tmp, repo)
    }

    fn open_run(repo: &Repo) -> String {
        let run = "T-01J0000000000000000000000A".to_owned();
        let dir = state::run_dir(&repo.common_dir, &run);
        std::fs::create_dir_all(&dir).unwrap();
        let st: state::RunState = serde_json::from_value(serde_json::json!({
            "run": run,
            "request": "Edit README.md",
            "branch": repo.branch.clone(),
            "session": "s",
            "open": 0,
            "status": "open",
            "waiting_for": "agent",
            "questions": [],
            "answers": [],
            "flail": {},
        }))
        .unwrap();
        state::save_atomic(&dir, &st).unwrap();
        run
    }

    /// The tool-owned and new-ignore-file rows of `planning/start-ignore.jsonl`, checked where
    /// the rule lives, without a `serve` process for each row.
    #[test]
    fn ignore_vector_cases_hold_their_rules() {
        // A new tool-owned folder does not count and is named once.
        let (_tmp, repo) = plain_repo("tool-owned-new", &[]);
        let run = open_run(&repo);
        write(&repo.top, ".husky/_/.gitignore", "*\n");
        write(&repo.top, ".husky/_/h", "synthetic hook\n");
        require_clean_with_baseline(&repo, "build", DONE_CLEAN_NEXT).unwrap();
        let notice = take_notice(&repo).unwrap();
        assert!(notice.contains(".husky/_/"), "{notice}");
        assert_eq!(
            recorded(&state::run_dir(&repo.common_dir, &run)),
            [".husky/_/"]
        );
        assert!(take_notice(&repo).is_none());

        // A tool-owned folder before start is named in the start reply; later changes in it do
        // not count.
        let (_tmp, repo) = plain_repo("tool-owned-before", &[]);
        write(
            &repo.top,
            ".pytest_cache/.gitignore",
            "# Created by pytest automatically.\n*\n",
        );
        write(&repo.top, ".pytest_cache/seed", "seed\n");
        open_run(&repo);
        require_clean_with_baseline(&repo, "start", (DIRTY_NEXT, DIRTY_HIDDEN_NEXT)).unwrap();
        let notice = take_notice(&repo).unwrap();
        assert!(notice.contains(".pytest_cache/"), "{notice}");
        write(&repo.top, ".pytest_cache/seed", "changed\n");
        write(&repo.top, ".pytest_cache/v/cache/lastfailed", "{}\n");
        require_clean_with_baseline(&repo, "build", DONE_CLEAN_NEXT).unwrap();
        assert!(take_notice(&repo).is_none());

        // A tracked ignore file keeps the strict rule.
        let (_tmp, repo) = plain_repo("tool-owned-tracked", &[]);
        write(&repo.top, ".cache/.gitignore", "*\n");
        crate::testutil::git(&repo.top, &["add", "--force", ".cache/.gitignore"]).unwrap();
        crate::testutil::git(&repo.top, &["commit", "--quiet", "-m", "Tracked ignore"]).unwrap();
        open_run(&repo);
        write(&repo.top, ".cache/.gitignore", "*\n# edited\n");
        let error = require_clean_with_baseline(&repo, "build", DONE_CLEAN_NEXT).unwrap_err();
        assert_eq!(error.code, "uncommitted-changes");
        assert!(error.message.contains(".cache/.gitignore"), "{error:?}");
        let _ = take_notice(&repo);

        // A new self-ignoring ignore file in a folder with a tracked file asks the owner, keeps
        // the files, and a committed ignore rule clears the refusal.
        let (_tmp, repo) = plain_repo("ignore-file-kept", &[(".hooks/_/run.sh", "tracked\n")]);
        let run = open_run(&repo);
        write(&repo.top, ".hooks/_/.gitignore", "*\n");
        write(&repo.top, ".hooks/_/hook", "synthetic hook\n");
        let error = require_clean_with_baseline(&repo, "build", DONE_CLEAN_NEXT).unwrap_err();
        assert_eq!(error.code, "uncommitted-changes");
        assert!(error.message.contains(".hooks/_/.gitignore"), "{error:?}");
        assert_eq!(error.next, NEXT);
        let dir = state::run_dir(&repo.common_dir, &run);
        let text = question_text(&dir, "build").unwrap();
        assert!(text.contains(".hooks/_/.gitignore"), "{text}");
        assert!(text.contains("They hide 1 file: .hooks/_/hook."), "{text}");
        assert!(
            text.contains("Reply accept if you expect these files"),
            "{text}"
        );
        assert!(repo.top.join(".hooks/_/.gitignore").is_file());
        assert!(repo.top.join(".hooks/_/hook").is_file());
        write(&repo.top, ".gitignore", "/.hooks/_/\n");
        crate::testutil::git(&repo.top, &["add", ".gitignore"]).unwrap();
        crate::testutil::git(&repo.top, &["commit", "--quiet", "-m", "Ignore hooks"]).unwrap();
        require_clean_with_baseline(&repo, "build", DONE_CLEAN_NEXT).unwrap();
        let _ = take_notice(&repo);

        // An accepted ignore file and its hidden files join the baseline; a later hidden file
        // still counts and passes when removed.
        let (_tmp, repo) = plain_repo("ignore-file-accepted", &[(".hooks/_/run.sh", "tracked\n")]);
        let run = open_run(&repo);
        write(&repo.top, ".hooks/_/.gitignore", "*\n");
        write(&repo.top, ".hooks/_/hook", "synthetic hook\n");
        let error = require_clean_with_baseline(&repo, "build", DONE_CLEAN_NEXT).unwrap_err();
        assert_eq!(error.next, NEXT, "{error:?}");
        accept(&repo, &run, "build").unwrap();
        let dir = state::run_dir(&repo.common_dir, &run);
        assert!(!dir.join(FILE).exists());
        let baseline: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("ignore-baseline.json")).unwrap())
                .unwrap();
        assert!(
            baseline["ignoreFiles"][".hooks/_/.gitignore"].is_string(),
            "{baseline}"
        );
        assert!(
            baseline["hidden"][".hooks/_/hook"].is_string(),
            "{baseline}"
        );
        write(&repo.top, ".hooks/_/late-hook", "late hook\n");
        let error = require_clean_with_baseline(&repo, "build", DONE_CLEAN_NEXT).unwrap_err();
        assert_eq!(error.code, "uncommitted-changes");
        assert!(error.message.contains(".hooks/_/late-hook"), "{error:?}");
        std::fs::remove_file(repo.top.join(".hooks/_/late-hook")).unwrap();
        require_clean_with_baseline(&repo, "build", DONE_CLEAN_NEXT).unwrap();
        let _ = take_notice(&repo);

        // A non-self-ignoring or negated ignore file in a tracked folder is kept for the owner,
        // and a committed rule clears the refusal.
        for (label, content, hidden) in [
            ("ignore-not-self-ignoring", "deps/\n", "deps/lib.js"),
            ("ignore-negated", "*\n!keep.txt\n", "hook"),
        ] {
            let (_tmp, repo) = plain_repo(label, &[(".tool/run.sh", "tracked\n")]);
            let run = open_run(&repo);
            write(&repo.top, ".tool/.gitignore", content);
            write(&repo.top, &format!(".tool/{hidden}"), "synthetic\n");
            let error = require_clean_with_baseline(&repo, "build", DONE_CLEAN_NEXT).unwrap_err();
            assert_eq!(error.code, "uncommitted-changes", "{label}: {error:?}");
            assert!(
                error.message.contains(".tool/.gitignore"),
                "{label}: {error:?}"
            );
            assert_eq!(error.next, NEXT, "{label}: {error:?}");
            let dir = state::run_dir(&repo.common_dir, &run);
            let text = question_text(&dir, "build").unwrap();
            assert!(
                text.contains(&format!("They hide 1 file: .tool/{hidden}.")),
                "{label}: {text}"
            );
            assert!(repo.top.join(".tool/.gitignore").is_file());
            assert!(repo.top.join(format!(".tool/{hidden}")).is_file());
            write(&repo.top, ".gitignore", "/.tool/\n");
            crate::testutil::git(&repo.top, &["add", ".gitignore"]).unwrap();
            crate::testutil::git(&repo.top, &["commit", "--quiet", "-m", "Ignore tool"]).unwrap();
            require_clean_with_baseline(&repo, "build", DONE_CLEAN_NEXT).unwrap();
            let _ = take_notice(&repo);
        }

        // An ignore file that a tool writes in a folder with no tracked file joins the baseline
        // at once, and the reply names it.
        let (_tmp, repo) = plain_repo("ignore-install-untracked", &[]);
        let run = open_run(&repo);
        write(&repo.top, ".tool/.gitignore", "deps/\n");
        write(&repo.top, ".tool/deps/lib.js", "synthetic\n");
        require_clean_with_baseline(&repo, "build", DONE_CLEAN_NEXT).unwrap();
        let notice = take_notice(&repo).unwrap();
        assert!(notice.contains(".tool/.gitignore"), "{notice}");
        let dir = state::run_dir(&repo.common_dir, &run);
        let baseline: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("ignore-baseline.json")).unwrap())
                .unwrap();
        assert!(
            baseline["ignoreFiles"][".tool/.gitignore"].is_string(),
            "{baseline}"
        );
        assert!(
            baseline["hidden"][".tool/deps/lib.js"].is_string(),
            "{baseline}"
        );
    }
}
