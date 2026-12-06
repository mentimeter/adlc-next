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
pub const WAIT_NUDGE: &str = "A subagent you dispatched is still working. To wait for it, end your turn now: this hook lets the next turn end pass, and the subagent's return wakes you. Do not poll it with a shell loop. When it returns, call done.";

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
fn output_for(step: &str, run: &str) -> Option<String> {
    (step == "premortem").then(|| crate::premortem_step::answer_path(run))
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
            output: output_for(step, run),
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
/// first call starts the wait window. Returns the step and the role of the holder's offer,
/// for each such call.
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
    if wait.issued_at.is_none() {
        wait.issued_at = Some(now);
        write(dir, &wait)?;
    }
    Ok(Some(offer))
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
                && started_by(common_dir, session, parent, &wait.holder) =>
        {
            wait.returned = true;
            write(dir, &wait)
        }
        _ => Ok(()),
    }
}

/// Whether `holder` started `session`, directly or through its recorded ancestors.
fn started_by(common_dir: &Path, session: &str, parent: Option<&str>, holder: &str) -> bool {
    crate::state::is_self_or_ancestor(common_dir, session, holder)
        || parent.is_some_and(|parent| {
            parent != session && crate::state::is_self_or_ancestor(common_dir, parent, holder)
        })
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
    fn an_offer_waits_only_after_the_holders_call() {
        let (top, dir) = setup("wait-offer");
        record_offer(&dir, "T-1", "premortem", 2, "premortem", "h").unwrap();
        assert_eq!(state(&dir, &top, "h", 2, "premortem", 10), State::None);
        record_issue(&dir, "other", 10).unwrap();
        assert_eq!(state(&dir, &top, "h", 2, "premortem", 10), State::None);
        record_issue(&dir, "h", 10).unwrap();
        assert!(matches!(
            state(&dir, &top, "h", 2, "premortem", 20),
            State::Outstanding { told: false, .. }
        ));
        // A repeated offer and a second call keep the first window.
        record_offer(&dir, "T-1", "premortem", 2, "premortem", "h").unwrap();
        record_issue(&dir, "h", 1_000).unwrap();
        assert_eq!(
            state(&dir, &top, "h", 2, "premortem", 10 + WAIT_LIMIT_MS),
            State::Expired
        );
        assert_eq!(state(&dir, &top, "other", 2, "premortem", 20), State::None);
        assert_eq!(state(&dir, &top, "h", 3, "premortem", 20), State::None);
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
    }

    #[test]
    fn the_output_file_or_a_child_turn_end_ends_the_wait() {
        let (top, dir) = setup("wait-return");
        record_offer(&dir, "T-1", "premortem", 1, "premortem", "h").unwrap();
        record_issue(&dir, "h", 100).unwrap();
        let output = top.join(".adlc/changes/T-1/premortem.json");
        fs::create_dir_all(output.parent().unwrap()).unwrap();
        fs::write(&output, "{}").unwrap();
        assert_eq!(state(&dir, &top, "h", 1, "premortem", 200), State::Returned);
        fs::remove_file(&output).unwrap();
        record_turn_end(&dir, &top, "h", None).unwrap();
        assert!(matches!(
            state(&dir, &top, "h", 1, "premortem", 200),
            State::Outstanding { .. }
        ));
        crate::state::record_parent(&top, "child", "h").unwrap();
        record_turn_end(&dir, &top, "child", None).unwrap();
        assert_eq!(state(&dir, &top, "h", 1, "premortem", 200), State::Returned);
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
