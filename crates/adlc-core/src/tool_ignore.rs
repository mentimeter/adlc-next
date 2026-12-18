//! New untracked ignore files that a tool writes after `start` (contract §9.2, "Ignore
//! files written after start").
//!
//! A hook manager or a code generator can write a self-ignoring ignore file during a
//! package install, after `start` saved the baseline. The clean check still counts it, so
//! that an agent cannot hide work. When such files are the only changes, and none is in
//! the step's write list, the core does not ask the agent to fix them. It asks the owner
//! once whether to accept them for this run. On `accept`, the core adds them, and the
//! files they hide, to the run's ignore baseline with their hashes.
use crate::{git::Repo, refusal::Refusal, state};
use adlc_evidence::ignore_baseline::{self as inner, Candidates};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The core-owned file in the run folder that holds the files the owner is asked about.
pub(crate) const FILE: &str = "ignore-accept.json";
/// The next action of the refusal. The engine opens the owner question for it.
pub(crate) const NEXT: &str = "Do not commit, change or delete these ignore files or their folders. The core asks the owner whether to accept them for this run.";
/// The answer that accepts the files.
pub(crate) const ACCEPT: &str = "accept";
/// The routes on when the core cannot count `accept`: the native prompt, a signed remote
/// answer, or `stop`.
const ROUTES: &str = "Ask the owner to answer in the harness's native prompt: call next, then call the tool in the packet's nativeQuestion with its args exactly. A harness without a native prompt has two other routes: the owner sends a signed `adlc-next answer --remote` from their own clone, or the owner replies stop.";

/// The next action when `accept` comes from a route where the core cannot show that a person
/// gave it: an agent's relayed or own answer, an away answer, a policy or a proxy.
pub(crate) fn person_next(id: &str) -> String {
    format!("{ROUTES} Relay a stop reply with: answer {id} stop.")
}

/// The agent's instruction for the handover that asks about the files.
pub(crate) fn handover_next(id: &str, owner_text: &str) -> String {
    format!(
        "Show the owner the text below, word for word. The core counts accept only from the owner's native prompt or a signed remote answer, never from a relayed answer. {}\n\n{owner_text}",
        person_next(id)
    )
}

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
