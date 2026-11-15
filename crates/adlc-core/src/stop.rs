//! Person-only run stopping. No engine or serve operation calls this module.
use crate::{
    engine::persist,
    git::Repo,
    refusal::Refusal,
    state::{self, RunState, RunStatus},
};
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub trait Confirm {
    /// Show the run summary; return true only when the person types `stop`.
    fn confirm(&mut self, text: &str) -> bool;
}

/// Stop by id from any worktree, or stop this branch's run. Confirmation belongs
/// to the caller, so other person-facing clients can use the same state change.
pub fn stop(repo: &Repo, run: Option<&str>, confirm: &mut dyn Confirm) -> Result<Value, Refusal> {
    let st = match run {
        Some(id) => {
            if !crate::ids::is_ticket_id(id) {
                return Err(Refusal::new(
                    "bad-request",
                    "The run id is not a ticket id.",
                    "Use the run id returned by start, then run adlc-next stop --run ID again.",
                ));
            }
            state::load(&repo.common_dir, id)?
        }
        None => repo
            .branch
            .as_deref()
            .and_then(|branch| state::find_run(&repo.common_dir, branch))
            .ok_or_else(|| {
                Refusal::new(
                    "no-run",
                    "No run on this branch.",
                    "Check out the run's branch, or run `adlc-next stop --run T-…`.",
                )
            })?,
    };
    require_open(&st)?;
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let step = open_step(&dir, &st)?;
    let waiting = serde_json::to_value(st.waiting_for).expect("serializable waitingFor");
    let summary = format!(
        "Run: {}\nBranch: {}\nRequest: {}\nStep: {}\nwaitingFor: {}",
        st.run,
        st.branch.as_deref().unwrap_or("(detached)"),
        st.request,
        step,
        waiting.as_str().unwrap_or_default()
    );
    if !confirm.confirm(&summary) {
        return Err(Refusal::new(
            "stop-cancelled",
            "The run was not stopped.",
            "Run adlc-next stop again and type stop to confirm.",
        ));
    }
    // Never hold the lock while the person reads. Reload under the engine's
    // lock so a concurrent operation cannot be overwritten by stale state.
    let deadline = Instant::now() + Duration::from_secs(3);
    let _lock = loop {
        match state::try_lock(&dir) {
            Ok(lock) => break lock,
            Err(error) if error.code == "run-busy" && Instant::now() < deadline => {
                std::thread::sleep(
                    Duration::from_millis(25)
                        .min(deadline.saturating_duration_since(Instant::now())),
                );
            }
            Err(mut error) => {
                if error.code == "run-busy" {
                    error.next =
                        "Wait for the running operation to finish, then run adlc-next stop again."
                            .into();
                }
                return Err(error);
            }
        }
    };
    let mut st = state::load(&repo.common_dir, &st.run)?;
    require_open(&st)?;
    let step = open_step(&dir, &st)?;
    let sessions = st.session_members(&mut |session| state::parent_of(&repo.common_dir, session));
    st.status = RunStatus::Stopped;
    st.questions.clear();
    let reply = json!({"ok":true,"run":st.run,"status":"stopped","step":step,"sessions":sessions});
    let request = json!({"op":"stop","session":"cli","run":st.run,"source":"terminal"});
    persist(&dir, &st, &request, &reply, None)?;
    Ok(reply)
}

fn require_open(st: &RunState) -> Result<(), Refusal> {
    let (code, message) = match st.status {
        RunStatus::Open => return Ok(()),
        RunStatus::Finished => (
            "run-finished",
            format!("Run {} is finished; there is nothing to stop.", st.run),
        ),
        RunStatus::Stopped => ("run-stopped", format!("Run {} is already stopped.", st.run)),
    };
    Err(Refusal::new(
        code,
        message,
        "Call start <request> to begin a new run.",
    ))
}

// Read the run's recorded schedule, not the caller's step-table environment.
fn open_step(dir: &Path, st: &RunState) -> Result<String, Refusal> {
    if let Some(signals) = crate::signals::load(dir)? {
        return signals
            .derived
            .steps
            .get(st.open)
            .cloned()
            .ok_or_else(|| unreadable_step(dir));
    }
    let table: Value = std::fs::read(dir.join("step-table.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .ok_or_else(|| unreadable_step(dir))?;
    table["steps"][st.open]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| unreadable_step(dir))
}

fn unreadable_step(dir: &Path) -> Refusal {
    Refusal::new(
        "state-unreadable",
        "Cannot read the run's open step.",
        format!(
            "Restore the recorded schedule in {}, then run adlc-next stop again.",
            dir.display()
        ),
    )
}
