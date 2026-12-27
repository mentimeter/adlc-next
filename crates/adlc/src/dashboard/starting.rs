//! The note that `start` writes in a new run folder before the run has a `state.json`, so the
//! dashboard can show the run as `starting` (contract §13, "Dashboard").
use super::{Progress, Repository, Row, STALL_AFTER, Session, State, Times};
use crate::state::{RunStatus, WaitingFor};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The file name of the note in the run folder.
pub const FILE: &str = "starting.json";

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub request: String,
    pub branch: String,
    pub session: String,
    /// Unix milliseconds.
    pub started_at: u64,
}

/// Write the note in the run folder `dir`. A failed write only hides the run until `start`
/// persists it, so the caller ignores the error.
pub fn write(dir: &Path, note: &Note) -> std::io::Result<()> {
    let text = serde_json::to_vec(note).map_err(std::io::Error::other)?;
    std::fs::write(dir.join(FILE), text)
}

/// Delete the note in the run folder `dir`, if it is there.
pub fn remove(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(FILE));
}

/// The `starting` row of the run folder `dir`, which has no `state.json`. `None` when the
/// folder has no readable note, or when the note is [`STALL_AFTER`] old or older: a start that
/// crashed leaves its note.
pub(super) fn row(repo: &Repository, dir: &Path, run: String, now: u64) -> Option<Row> {
    let text = std::fs::read(dir.join(FILE)).ok()?;
    let note: Note = serde_json::from_slice(&text).ok()?;
    if now.saturating_sub(note.started_at) >= STALL_AFTER {
        return None;
    }
    Some(Row {
        eval: false,
        n: 0,
        group: State::Starting.group(),
        state: State::Starting,
        repo: repo.name.clone(),
        common_dir: repo.common_dir.clone(),
        run,
        branch: Some(note.branch),
        request: note.request,
        status: RunStatus::Open,
        waiting_for: WaitingFor::Agent,
        steps: vec![],
        step: None,
        progress: Progress { done: 0, total: 0 },
        times: Times {
            started: note.started_at,
            last_event: note.started_at,
            step_since: 0,
            step_owner_wait: 0,
            waiting_since: None,
            finished: None,
            stopped: None,
        },
        questions: vec![],
        away_answers: vec![],
        plan_review: None,
        running_check: None,
        mutant_leftover: None,
        handover: None,
        harness: None,
        session: Session {
            holder: note.session.clone(),
            open: note.session,
            ..Session::default()
        },
        folder: None,
        open: None,
        branch_url: None,
        pull_request: None,
        base: None,
        head_sha: None,
        run_part: None,
        placeholder: None,
        health: super::Health::Ok,
    })
}
