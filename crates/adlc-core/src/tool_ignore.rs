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
    if seen.is_empty() {
        return None;
    }
    let dir = run_dir(repo)?;
    let mut listed: BTreeSet<String> = recorded(&dir).into_iter().collect();
    let new: Vec<&str> = seen
        .iter()
        .filter(|folder| !listed.contains(*folder))
        .map(String::as_str)
        .collect();
    if new.is_empty() {
        return None;
    }
    let notice = owned_notice(&new);
    listed.extend(seen.iter().cloned());
    let bytes = serde_json::to_vec_pretty(&listed).expect("a folder list is plain JSON");
    // The list only feeds the run report. A failed write names the folders again later.
    std::fs::write(dir.join(OWNED_FILE), bytes).ok()?;
    Some(notice)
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

/// The refusal for `changed` at `step` when every change is a new untracked ignore file
/// in the top-level repository, outside `may_write` and outside run files. Saves the files
/// and their hashes for the owner question. `None` leaves the usual refusal.
pub(crate) fn check(
    repo: &Repo,
    step: &str,
    changed: &[String],
    may_write: &[String],
) -> Result<Option<Refusal>, Refusal> {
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
    save(&dir, step, &files)?;
    let paths: Vec<&str> = changed.iter().map(String::as_str).collect();
    Ok(Some(Refusal::new(
        "uncommitted-changes",
        format!(
            "Cannot record `{step}`: ignore files appeared after start, outside this step's write list: {}.",
            crate::statements::list_paths(&paths)
        ),
        NEXT,
    )))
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
