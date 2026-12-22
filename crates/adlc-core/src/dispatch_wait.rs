//! A dispatch that the packet asked for and the holder issued, for any role.
//!
//! Harnesses can run a subagent in the background, so the holder's turn ends
//! while the subagent works. While the dispatch is outstanding, such a turn end
//! is no reminder. The wait has a fixed limit, so a hung subagent still reaches
//! the owner.
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};

const FILE: &str = "dispatch-wait.json";
/// Serializes each read-modify-write of [`FILE`] across sessions and processes.
const LOCK: &str = "dispatch-wait.lock";

/// How long after the holder's dispatch call turn ends stop counting.
pub const WAIT_LIMIT_MS: u64 = 30 * 60_000;

/// The nudge of the first turn end while the dispatch is outstanding.
pub const WAIT_NUDGE: &str = "A subagent you dispatched is still working. To wait for it, write one short line that says what you wait for, then end your turn: this hook lets the next turn end pass, and the subagent's return wakes you. Do not poll it with a shell loop. When it returns, call done.";

/// What a Claude Code stop adds to [`WAIT_NUDGE`] while the subagent still works: it owns the
/// working tree, so another Stop hook's request to commit or push waits for the run's order.
pub const HOLD_ORDER: &str = "The subagent may still be editing the working tree. Until it returns, do not commit, stash or push, even when another hook asks you to: the run's steps decide commits and pushes, and done's reply names what to commit.";

/// The nudge of a Claude Code stop while a subagent that the holder dispatched for the open
/// step still works.
pub fn hold_nudge() -> String {
    format!("{WAIT_NUDGE} {HOLD_ORDER}")
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Wait {
    pub(crate) step: String,
    open: usize,
    pub(crate) role: String,
    holder: String,
    /// The file the subagent writes, relative to the worktree, when the step names one.
    output: Option<String>,
    issued_at: Option<u64>,
    /// The holder already got the wait nudge for this dispatch.
    #[serde(default)]
    told: bool,
    /// Another session of the run reported a turn end: the subagent returned.
    #[serde(default)]
    returned: bool,
}

/// What a turn end of the holder finds.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum State {
    /// No issued dispatch of this session for the open step.
    None,
    /// The dispatch is outstanding. `told` says whether the holder had the nudge.
    Outstanding { told: bool, wake_after_ms: u64 },
    /// The step's output is there: the dispatch returned.
    Returned,
    /// The wait limit passed without a return.
    Expired,
}

/// The output file a step's subagent writes, when the core knows it.
fn output_for(dir: &Path, step: &str, run: &str) -> Option<String> {
    (step == "premortem")
        .then(|| crate::premortem_step::answer_path(&crate::state::folder_in_dir(dir, run)))
}

fn read(dir: &Path) -> Option<Wait> {
    serde_json::from_slice(&fs::read(dir.join(FILE)).ok()?).ok()
}

fn write(dir: &Path, wait: &Wait) -> io::Result<()> {
    crate::state::save_json_atomic(dir, FILE, wait)
}

/// Holds the record's lock. Every change reads and writes the record under it,
/// so two sessions never lose each other's flags.
fn guard(dir: &Path) -> io::Result<crate::file_lock::Held> {
    crate::file_lock::exclusive(&dir.join(LOCK))
}

pub(crate) fn clear(dir: &Path) -> io::Result<()> {
    let _guard = guard(dir)?;
    remove(dir)
}

fn remove(dir: &Path) -> io::Result<()> {
    match fs::remove_file(dir.join(FILE)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Whether `issued` is at or before `now` and still inside the wait limit.
/// A call time later than `now` is outside the window.
fn within_window(issued: u64, now: u64) -> bool {
    now.checked_sub(issued)
        .is_some_and(|elapsed| elapsed < WAIT_LIMIT_MS)
}

/// Records a packet's dispatch offer. The same offer keeps its record, so one
/// offer has one wait window.
pub(crate) fn record_offer(
    dir: &Path,
    run: &str,
    step: &str,
    open: usize,
    role: &str,
    holder: &str,
) -> io::Result<()> {
    let _guard = guard(dir)?;
    if read(dir).is_some_and(|old| {
        old.open == open && old.step == step && old.role == role && old.holder == holder
    }) {
        return Ok(());
    }
    write(
        dir,
        &Wait {
            step: step.into(),
            open,
            role: role.into(),
            holder: holder.into(),
            output: output_for(dir, step, run),
            issued_at: None,
            told: false,
            returned: false,
        },
    )
}

/// Clears a record of another open step.
pub(crate) fn clear_for_open(dir: &Path, open: usize) -> io::Result<()> {
    let _guard = guard(dir)?;
    if read(dir).is_some_and(|wait| wait.open != open) {
        remove(dir)?;
    }
    Ok(())
}

/// The holder's allowed subagent call issues the offered dispatch. Only the
/// first call starts the wait window; for a `builder`, `fixer` or `judge`, a call after a
/// return, past the wait limit, or after a future-dated call time starts a new window.
/// Returns the step and the role of the holder's offer, for each such call.
pub(crate) fn record_issue(
    dir: &Path,
    session: &str,
    now: u64,
) -> io::Result<Option<(String, String)>> {
    let _guard = guard(dir)?;
    let Some(mut wait) = read(dir) else {
        return Ok(None);
    };
    if wait.holder != session {
        return Ok(None);
    }
    let offer = (wait.step.clone(), wait.role.clone());
    let rearm = matches!(wait.role.as_str(), "builder" | "fixer" | "judge")
        && (wait.returned
            || wait
                .issued_at
                .is_some_and(|issued| !within_window(issued, now)));
    if wait.issued_at.is_none() || rearm {
        wait.issued_at = Some(now);
        wait.returned = false;
        wait.told = false;
        write(dir, &wait)?;
    }
    Ok(Some(offer))
}

/// Marks an issued dispatch of `role` at `open` as returned, when `done` runs for the step.
/// Harnesses that report no child turn end (such as Claude Code) and launches that failed or
/// stopped still release the packet guard on `done`.
pub(crate) fn mark_role_returned(dir: &Path, open: usize, role: &str) -> io::Result<()> {
    let _guard = guard(dir)?;
    match read(dir) {
        Some(mut wait)
            if wait.open == open
                && wait.role == role
                && wait.issued_at.is_some()
                && !wait.returned =>
        {
            wait.returned = true;
            write(dir, &wait)
        }
        _ => Ok(()),
    }
}

/// The holder's allowed subagent call while a saved counted refusal is open at `step`. No
/// packet offers that dispatch: the holder starts or resumes a subagent to fix the refusal.
/// Unless the holder's record for the step is already outstanding, the call starts a new wait
/// window, so the holder's turn ends while the subagent works are no reminders.
pub(crate) fn record_refusal_fix(
    dir: &Path,
    run: &str,
    step: &str,
    open: usize,
    holder: &str,
    role: Option<&str>,
    now: u64,
) -> io::Result<()> {
    let _guard = guard(dir)?;
    let old = read(dir);
    let same = old
        .as_ref()
        .filter(|old| old.holder == holder && old.open == open && old.step == step);
    if same.is_some_and(|old| old.issued_at.is_some() && !old.returned) {
        return Ok(());
    }
    write(
        dir,
        &Wait {
            step: step.into(),
            open,
            role: same
                .map(|old| old.role.clone())
                .or_else(|| role.map(str::to_string))
                .unwrap_or_else(|| "subagent".into()),
            holder: holder.into(),
            output: output_for(dir, step, run),
            issued_at: Some(now),
            told: false,
            returned: false,
        },
    )
}

/// A turn end of a session that the holder started is the subagent's return. The
/// session's recorded parent chain, or the chain of the parent that the turn end names,
/// must reach the holder. A session with no known link to the holder is not the return,
/// so the wait goes on until its limit. The holder's next turn end reads it.
pub(crate) fn record_turn_end(
    dir: &Path,
    common_dir: &Path,
    session: &str,
    parent: Option<&str>,
) -> io::Result<()> {
    let _guard = guard(dir)?;
    match read(dir) {
        Some(mut wait)
            if wait.issued_at.is_some()
                && wait.holder != session
                && !wait.returned
                && started_by(common_dir, session, parent, &wait.holder)
                && !related_builder_return(dir, common_dir, session, parent, &wait) =>
        {
            wait.returned = true;
            write(dir, &wait)
        }
        _ => Ok(()),
    }
}

/// A late builder turn end is not the return of the main agent's selection judge.
fn related_builder_return(
    dir: &Path,
    common_dir: &Path,
    session: &str,
    parent: Option<&str>,
    wait: &Wait,
) -> bool {
    if wait.role != "judge"
        || !crate::related_handoff::pending(dir, &wait.step, wait.open).unwrap_or(false)
    {
        return false;
    }
    let handed_back_by = crate::related_handoff::handback_holder(dir, &wait.step, wait.open);
    if handed_back_by.as_deref().is_some_and(|builder| {
        builder != wait.holder && started_by(common_dir, session, parent, builder)
    }) {
        return true;
    }
    let Some(run) = dir.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let Ok(st) = crate::state::load(common_dir, run) else {
        return false;
    };
    st.builder.as_deref().is_some_and(|builder| {
        builder != wait.holder && started_by(common_dir, session, parent, builder)
    })
}

/// Whether `holder` started `session`, directly or through its recorded ancestors.
fn started_by(common_dir: &Path, session: &str, parent: Option<&str>, holder: &str) -> bool {
    crate::state::is_self_or_ancestor(common_dir, session, holder)
        || parent.is_some_and(|parent| {
            parent != session && crate::state::is_self_or_ancestor(common_dir, parent, holder)
        })
}

/// Whether a dispatch of `role` for the open step is outstanding, whoever holds it: issued,
/// not returned, its output not there, and less than the wait limit since the call. A packet
/// then offers that role to no session. A missing or unreadable record, or a call time after
/// `now`, is not outstanding, so the packet offers the dispatch as before.
pub(crate) fn outstanding(
    dir: &Path,
    top: &Path,
    open: usize,
    step: &str,
    role: &str,
    now: u64,
) -> bool {
    read(dir).is_some_and(|wait| {
        wait.role == role
            && wait.open == open
            && wait.step == step
            && !wait.returned
            && wait
                .issued_at
                .is_some_and(|issued| within_window(issued, now))
            && !wait
                .output
                .as_deref()
                .is_some_and(|path| top.join(path).exists())
    })
}

/// Whether the record is for this role at the open step, including a returned or expired call.
pub(crate) fn has_role(dir: &Path, open: usize, step: &str, role: &str) -> bool {
    read(dir).is_some_and(|wait| wait.open == open && wait.step == step && wait.role == role)
}

/// Classifies the record for a turn end of `session` at the open step.
pub(crate) fn state(
    dir: &Path,
    top: &Path,
    session: &str,
    open: usize,
    step: &str,
    now: u64,
) -> State {
    let Some(wait) = read(dir) else {
        return State::None;
    };
    let Some(issued) = wait.issued_at else {
        return State::None;
    };
    if wait.holder != session || wait.open != open || wait.step != step {
        return State::None;
    }
    if wait.returned
        || wait
            .output
            .as_deref()
            .is_some_and(|path| top.join(path).exists())
    {
        return State::Returned;
    }
    let elapsed = now.saturating_sub(issued);
    if elapsed >= WAIT_LIMIT_MS {
        return State::Expired;
    }
    State::Outstanding {
        told: wait.told,
        // A clock step back must not give a delay past the limit.
        wake_after_ms: (WAIT_LIMIT_MS - elapsed).min(WAIT_LIMIT_MS) + 1_000,
    }
}

/// Notes that the holder got the wait nudge.
pub(crate) fn mark_told(dir: &Path) -> io::Result<()> {
    let _guard = guard(dir)?;
    match read(dir) {
        Some(mut wait) if !wait.told => {
            wait.told = true;
            write(dir, &wait)
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(name: &str) -> (crate::testutil::Scratch, std::path::PathBuf) {
        let top = crate::testutil::temp_dir(name);
        let dir = top.join("run");
        fs::create_dir_all(&dir).unwrap();
        (top, dir)
    }

    #[test]
    fn the_wake_is_the_time_left_plus_a_second() {
        let (top, dir) = setup("wait-wake");
        record_offer(&dir, "T-1", "review", 1, "reviewer", "h").unwrap();
        record_issue(&dir, "h", 100).unwrap();
        assert_eq!(
            state(&dir, &top, "h", 1, "review", 100 + 60_000),
            State::Outstanding {
                told: false,
                wake_after_ms: WAIT_LIMIT_MS - 60_000 + 1_000
            }
        );
        // A clock before the call never gives more than the limit.
        assert_eq!(
            state(&dir, &top, "h", 1, "review", 0),
            State::Outstanding {
                told: false,
                wake_after_ms: WAIT_LIMIT_MS + 1_000
            }
        );
        mark_told(&dir).unwrap();
        assert!(matches!(
            state(&dir, &top, "h", 1, "review", 200),
            State::Outstanding { told: true, .. }
        ));
        // The fallback wait must track the replacement even when dispatch.json was never
        // written. The same offer is issued again after the prior worker returned.
        for role in ["builder", "fixer", "judge"] {
            let (top, dir) = setup(&format!("wait-replacement-{role}"));
            record_offer(&dir, "T-1", "build", 1, role, "h").unwrap();
            record_issue(&dir, "h", 100).unwrap();
            mark_told(&dir).unwrap();
            mark_role_returned(&dir, 1, role).unwrap();
            assert_eq!(
                state(&dir, &top, "h", 1, "build", 200),
                State::Returned,
                "{role}"
            );
            assert!(!dir.join("dispatch.json").exists(), "{role}");
            record_offer(&dir, "T-1", "build", 1, role, "h").unwrap();
            record_issue(&dir, "h", 300).unwrap();
            assert!(
                matches!(
                    state(&dir, &top, "h", 1, "build", 301),
                    State::Outstanding { told: false, .. }
                ),
                "{role}"
            );
        }
    }

    #[test]
    fn only_a_session_that_the_holder_started_returns() {
        let (top, dir) = setup("wait-unrelated");
        record_offer(&dir, "T-1", "review", 1, "reviewer", "h").unwrap();
        record_issue(&dir, "h", 100).unwrap();
        let outstanding = |dir: &Path| {
            matches!(
                state(dir, &top, "h", 1, "review", 200),
                State::Outstanding { .. }
            )
        };
        // Another session in the repository, with no parent or another root.
        record_turn_end(&dir, &top, "unrelated", None).unwrap();
        assert!(outstanding(&dir));
        crate::state::record_parent(&top, "other-child", "other-root").unwrap();
        record_turn_end(&dir, &top, "other-child", None).unwrap();
        assert!(outstanding(&dir));
        record_turn_end(&dir, &top, "other-child", Some("other-root")).unwrap();
        assert!(outstanding(&dir));
        // A turn end that names itself as its parent proves nothing.
        record_turn_end(&dir, &top, "self", Some("self")).unwrap();
        assert!(outstanding(&dir));
        // A grandchild of the holder, through its recorded chain.
        crate::state::record_parent(&top, "child", "h").unwrap();
        crate::state::record_parent(&top, "grandchild", "child").unwrap();
        record_turn_end(&dir, &top, "grandchild", None).unwrap();
        assert_eq!(state(&dir, &top, "h", 1, "review", 200), State::Returned);
    }

    #[test]
    fn a_named_parent_that_reaches_the_holder_returns() {
        let (top, dir) = setup("wait-named-parent");
        record_offer(&dir, "T-1", "review", 1, "reviewer", "h").unwrap();
        record_issue(&dir, "h", 100).unwrap();
        record_turn_end(&dir, &top, "child", Some("h")).unwrap();
        assert_eq!(state(&dir, &top, "h", 1, "review", 200), State::Returned);
    }

    #[test]
    fn a_new_open_step_clears_the_record() {
        let (top, dir) = setup("wait-open");
        record_offer(&dir, "T-1", "premortem", 1, "premortem", "h").unwrap();
        record_issue(&dir, "h", 100).unwrap();
        clear_for_open(&dir, 1).unwrap();
        assert!(dir.join(FILE).exists());
        clear_for_open(&dir, 2).unwrap();
        assert!(!dir.join(FILE).exists());
        assert_eq!(state(&dir, &top, "h", 1, "premortem", 200), State::None);
    }

    #[test]
    fn concurrent_changes_keep_both_flags() {
        let (top, dir) = setup("wait-race");
        crate::state::record_parent(&top, "child", "h").unwrap();
        for round in 0..50 {
            clear(&dir).unwrap();
            record_offer(&dir, "T-1", "review", round, "reviewer", "h").unwrap();
            record_issue(&dir, "h", 100).unwrap();
            let barrier = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    barrier.wait();
                    mark_told(&dir).unwrap();
                });
                scope.spawn(|| {
                    barrier.wait();
                    record_turn_end(&dir, &top, "child", None).unwrap();
                });
            });
            let wait = read(&dir).unwrap();
            assert!(wait.told && wait.returned, "round {round}: {wait:?}");
            assert_eq!(
                state(&dir, &top, "h", round, "review", 200),
                State::Returned
            );
        }
    }
}
