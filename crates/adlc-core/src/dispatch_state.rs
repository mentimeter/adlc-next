//! A dispatch offer is not evidence that the harness started a subagent.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, OpenOptions},
    io,
    path::Path,
};

const FILE: &str = "dispatch.json";
// Holds the `offeredAt` of the offer whose holder made the dispatch call (#613).
const HOLDER_FILE: &str = "dispatch-holder";
// Completion identities must survive replacement or removal of dispatch.json.
const ENDED_TURNS_FILE: &str = "dispatch-ended-turns.json";
const REFRESH_MS: u64 = 30_000;
const TIMEOUT_MS: u64 = 10 * 60_000;
const ENDED_LIMIT: usize = 16;

/// What one record says at one clock reading (#569).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Live,
    Expired,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InFlight {
    pub(crate) step: String,
    open: usize,
    pub(crate) role: String,
    holder: String,
    offered_at: u64,
    started_at: Option<u64>,
    pub(crate) child: Option<String>,
    last_seen: Option<u64>,
    /// Sessions whose turn ended while no child was bound (#613). A late
    /// dispatch report must not bind a child that already returned.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ended: Vec<String>,
    /// The holder made the dispatch call itself, not only a child's tool call
    /// (#613). Only such a dispatch keeps the holder's tries.
    /// Read from `HOLDER_FILE`, which keeps the record's own bytes unchanged.
    #[serde(skip)]
    dispatched: bool,
}

impl InFlight {
    /// A start was recorded for this offer.
    pub(crate) fn started(&self) -> bool {
        self.started_at.is_some()
    }

    pub(crate) fn held_by(&self, session: &str) -> bool {
        self.holder == session
    }

    fn expired(&self, now: u64) -> bool {
        self.last_seen
            .is_some_and(|seen| now.saturating_sub(seen) >= TIMEOUT_MS)
    }

    /// Classifies the record for the open step at `now`. Live and expired
    /// split at one instant, so a caller that holds one record and one clock
    /// reading never sees both or neither. `None`: another open step, or no
    /// start yet.
    pub(crate) fn phase(&self, open: usize, now: u64) -> Option<Phase> {
        if self.open != open {
            None
        } else if self.expired(now) {
            Some(Phase::Expired)
        } else if self.started_at.is_some() {
            Some(Phase::Live)
        } else {
            None
        }
    }

    /// The holder dispatched this child with its own subagent call.
    pub(crate) fn dispatched_by(&self, session: &str) -> bool {
        self.dispatched && self.holder == session
    }

    /// When the record expires without another tool call.
    pub(crate) fn expires_at(&self) -> Option<u64> {
        self.last_seen.map(|seen| seen.saturating_add(TIMEOUT_MS))
    }

    /// The wake to set at `now`: the time until the record expires, never more
    /// than the timeout, and a second of margin (#569). A `lastSeen` in the
    /// future, from a clock step, must not give a delay beyond what a timer
    /// accepts. This changes neither expiry nor liveness.
    pub(crate) fn wake_after_ms(&self, now: u64) -> Option<u64> {
        let remaining = self.expires_at()?.saturating_sub(now).min(TIMEOUT_MS);
        Some(remaining + 1_000)
    }

    pub(crate) fn waiting_packet(&self, packet: &mut Value) {
        packet["dispatch"] = Value::Null;
        packet["waitingFor"] = json!("subagent");
        packet["instruction"] = json!(format!(
            "A {} is already running for {}. Do not dispatch it again. Wait for it to return, then call next.",
            self.role, self.step
        ));
    }

    pub(crate) fn stale_prefix(&self) -> String {
        format!(
            "The earlier {} made no tool call for 10 minutes. Make sure it has stopped, then dispatch it again.",
            self.role
        )
    }
}

fn read(dir: &Path) -> Option<InFlight> {
    let mut record: InFlight = serde_json::from_slice(&fs::read(dir.join(FILE)).ok()?).ok()?;
    record.dispatched = fs::read_to_string(dir.join(HOLDER_FILE))
        .ok()
        .and_then(|text| text.trim().parse::<u64>().ok())
        == Some(record.offered_at);
    Some(record)
}

fn mark_dispatched(dir: &Path, record: &InFlight) -> io::Result<()> {
    fs::write(dir.join(HOLDER_FILE), record.offered_at.to_string())
}

const LOCK_TRIES: u32 = 5;
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_millis(20);

// Serialize only dispatch writers. A tool hook must not wait for an engine
// operation to release state.lock. Readers see the old record or the new one.
// The lock is never awaited without bound: a hung holder must not stall a hook.
// When it stays busy the caller gets `WouldBlock` and skips tracking.
fn lock(dir: &Path) -> io::Result<crate::file_lock::Held> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("dispatch.lock"))?;
    for attempt in 1..=LOCK_TRIES {
        match file.try_lock() {
            Ok(()) => return Ok(crate::file_lock::Held::new(file)),
            Err(std::fs::TryLockError::Error(error)) => return Err(error),
            Err(std::fs::TryLockError::WouldBlock) if attempt < LOCK_TRIES => {
                std::thread::sleep(LOCK_WAIT);
            }
            Err(std::fs::TryLockError::WouldBlock) => {}
        }
    }
    Err(io::Error::new(
        io::ErrorKind::WouldBlock,
        format!(
            "{} is held by another process; dispatch tracking was skipped",
            dir.join("dispatch.lock").display()
        ),
    ))
}

fn write(dir: &Path, record: &InFlight) -> io::Result<()> {
    crate::state::save_json_atomic(dir, FILE, record)
}

fn clear(dir: &Path) -> io::Result<()> {
    match fs::remove_file(dir.join(HOLDER_FILE)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    match fs::remove_file(dir.join(FILE)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub(crate) fn record_offer(
    dir: &Path,
    step: &str,
    open: usize,
    role: &str,
    holder: &str,
) -> io::Result<()> {
    record_offer_at(dir, step, open, role, holder, crate::engine::now_millis())
}

fn record_offer_at(
    dir: &Path,
    step: &str,
    open: usize,
    role: &str,
    holder: &str,
    now: u64,
) -> io::Result<()> {
    if !matches!(role, "planner" | "builder") {
        return Ok(());
    }
    let _lock = lock(dir)?;
    if read(dir).is_some_and(|old| {
        old.open == open
            && old.step == step
            && old.role == role
            && !old.expired(now)
            && (old.holder == holder || old.started_at.is_some())
    }) {
        return Ok(());
    }
    write(
        dir,
        &InFlight {
            step: step.into(),
            open,
            role: role.into(),
            holder: holder.into(),
            offered_at: now,
            started_at: None,
            child: None,
            last_seen: None,
            ended: Vec::new(),
            dispatched: false,
        },
    )
}

pub(crate) fn record_start(
    dir: &Path,
    session: &str,
    parent: Option<&str>,
    tool: &str,
) -> io::Result<()> {
    record_start_at(dir, session, parent, tool, crate::engine::now_millis())
}

pub(crate) fn record_holder_start(dir: &Path, session: &str, tool: &str) -> io::Result<()> {
    record_start_inner(dir, session, None, tool, crate::engine::now_millis(), true)
}

fn record_start_at(
    dir: &Path,
    session: &str,
    parent: Option<&str>,
    tool: &str,
    now: u64,
) -> io::Result<()> {
    record_start_inner(dir, session, parent, tool, now, false)
}

fn record_start_inner(
    dir: &Path,
    session: &str,
    parent: Option<&str>,
    tool: &str,
    now: u64,
    holder_only: bool,
) -> io::Result<()> {
    if !dir.join(FILE).try_exists()? {
        return Ok(());
    }
    let _lock = lock(dir)?;
    let Some(mut record) = read(dir).filter(|r| !r.expired(now)) else {
        return Ok(());
    };
    let mut changed = false;
    if session != record.holder {
        if holder_only {
            return Ok(());
        }
        if let Some(child) = &record.child {
            if session != child || parent.is_some_and(|parent| parent != record.holder) {
                return Ok(());
            }
        } else if parent == Some(record.holder.as_str())
            && !record.ended.iter().any(|s| s == session)
        {
            record.child = Some(session.into());
            changed = true;
        } else {
            return Ok(());
        }
    } else if !matches!(tool, "task" | "subagent") {
        return Ok(());
    } else if record.started_at.is_some() {
        // A new dispatch call may resume a child that returned before.
        if record.child.is_none() && !record.ended.is_empty() {
            record.ended.clear();
            write(dir, &record)?;
        }
        if !record.dispatched {
            mark_dispatched(dir, &record)?;
        }
        return Ok(());
    } else {
        mark_dispatched(dir, &record)?;
    }
    if record.started_at.is_none() {
        record.started_at = Some(now);
    }
    if record
        .last_seen
        .is_none_or(|seen| now.saturating_sub(seen) >= REFRESH_MS)
    {
        record.last_seen = Some(now);
        changed = true;
    }
    if changed {
        write(dir, &record)?;
    }
    Ok(())
}

/// The record as it is now, for a caller that classifies it with `phase`.
pub(crate) fn snapshot(dir: &Path) -> Option<InFlight> {
    read(dir)
}

/// The offer of the packet that `holder` got for `role` at `step` and `open`, while it
/// has not expired. The core writes it only when that packet dispatches the role.
pub(crate) fn offer_for(
    dir: &Path,
    step: &str,
    open: usize,
    role: &str,
    holder: &str,
    now: u64,
) -> Option<InFlight> {
    read(dir).filter(|r| {
        r.open == open && r.step == step && r.role == role && r.holder == holder && !r.expired(now)
    })
}

pub(crate) fn in_flight(dir: &Path, open: usize, now: u64) -> Option<InFlight> {
    read(dir).filter(|r| r.open == open && r.started_at.is_some() && !r.expired(now))
}

// Keep an expired record only to explain the retry; it cannot be revived by
// a late heartbeat. The next offer replaces it.
pub(crate) fn stale(dir: &Path, open: usize, now: u64) -> Option<InFlight> {
    read(dir).filter(|r| r.open == open && r.expired(now))
}

pub(crate) fn clear_for_open(dir: &Path, open: usize) -> io::Result<()> {
    clear_if(dir, |r| r.open != open)
}

/// Clear a dispatch record of the step at `open`, when another step takes its place.
pub(crate) fn clear_at_open(dir: &Path, open: usize) -> io::Result<()> {
    clear_if(dir, |r| r.open == open)
}

pub(crate) fn record_turn_end(dir: &Path, session: &str) -> io::Result<()> {
    record_turn_end_with_id(dir, session, None)
}

/// Records a completion once per session and identity, even across offers.
/// An unidentified completion keeps the legacy behavior.
pub(crate) fn record_turn_end_with_id(
    dir: &Path,
    session: &str,
    turn_id: Option<&str>,
) -> io::Result<()> {
    if read(dir).is_none() {
        return Ok(());
    }
    let _lock = lock(dir)?;
    let Some(mut record) = read(dir) else {
        return Ok(());
    };
    let clears = record.child.as_deref() == Some(session)
        || (record.child.is_none() && record.started_at.is_some() && record.holder == session);
    // Any other session ending while no child is bound may be a child whose
    // dispatch report has not arrived yet (#613).
    let possibly_child = record.child.is_none() && record.started_at.is_some() && !clears;
    if !clears && !possibly_child {
        return Ok(());
    }

    if let Some(id) = turn_id.filter(|id| !id.trim().is_empty()) {
        // Do not persist session or event text. JSON gives the pair an
        // unambiguous encoding; the history belongs to the run directory.
        let pair = serde_json::to_vec(&(session, id)).map_err(io::Error::other)?;
        let digest = adlc_evidence::lower_hex(&Sha256::digest(pair));
        let mut ended: BTreeSet<String> = match fs::read(dir.join(ENDED_TURNS_FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeSet::new(),
            Err(error) => return Err(error),
        };
        if !ended.insert(digest) {
            return Ok(());
        }
        // Save first: a replay must not clear a later offer if the process
        // stops after the current record is removed.
        crate::state::save_json_atomic(dir, ENDED_TURNS_FILE, &ended)?;
    }

    if clears {
        clear(dir)?;
    } else if !record.ended.iter().any(|s| s == session) {
        record.ended.push(session.into());
        let excess = record.ended.len().saturating_sub(ENDED_LIMIT);
        record.ended.drain(..excess);
        write(dir, &record)?;
    }
    Ok(())
}

fn clear_if(dir: &Path, matches: impl Fn(&InFlight) -> bool) -> io::Result<()> {
    if read(dir).as_ref().is_some_and(&matches) {
        let _lock = lock(dir)?;
        if read(dir).as_ref().is_some_and(matches) {
            return clear(dir);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_matching_tool_call_starts_an_offer() {
        let dir = crate::testutil::temp_dir("dispatch-start");
        record_offer_at(&dir, "plan", 1, "reviewer", "holder", 100).unwrap();
        assert!(!dir.join(FILE).exists());
        record_offer_at(&dir, "plan", 1, "planner", "holder", 100).unwrap();
        assert!(in_flight(&dir, 1, 100).is_none());
        assert!(stale(&dir, 1, 100 + TIMEOUT_MS).is_none());
        record_start_at(&dir, "holder", None, "read", 110).unwrap();
        record_start_at(&dir, "stranger", None, "task", 120).unwrap();
        assert!(in_flight(&dir, 1, 120).is_none());
        record_start_at(&dir, "holder", None, "task", 130).unwrap();
        let started = in_flight(&dir, 1, 130).unwrap();
        assert_eq!(started.step, "plan");
        assert_eq!(started.role, "planner");
        assert!(started.child.is_none());
        record_offer_at(&dir, "plan", 1, "planner", "another", 140).unwrap();
        record_start_at(&dir, "child", Some("holder"), "read", 150).unwrap();
        let started = in_flight(&dir, 1, 150).unwrap();
        assert_eq!(started.holder, "holder");
        assert_eq!(started.offered_at, 100);
        assert_eq!(started.started_at, Some(130));
        assert_eq!(started.last_seen, Some(130));
        assert_eq!(started.child.as_deref(), Some("child"));
        let record: Value = serde_json::from_slice(&fs::read(dir.join(FILE)).unwrap()).unwrap();
        assert_eq!(
            record,
            json!({
                "step":"plan", "open":1, "role":"planner", "holder":"holder",
                "offeredAt":100, "startedAt":130, "child":"child", "lastSeen":130
            })
        );
        assert!(!dir.join("state.json").exists());
        assert!(!dir.join("state.lock").exists());
    }

    #[test]
    fn child_calls_start_and_refresh_but_expire_at_ten_minutes() {
        let dir = crate::testutil::temp_dir("dispatch-stale");
        record_offer_at(&dir, "build", 2, "builder", "holder", 5).unwrap();
        record_start_at(&dir, "child", Some("holder"), "write", 10).unwrap();
        record_start_at(&dir, "child", None, "read", 10 + REFRESH_MS - 1).unwrap();
        assert_eq!(
            in_flight(&dir, 2, 10 + REFRESH_MS - 1).unwrap().last_seen,
            Some(10)
        );
        let refreshed = 10 + REFRESH_MS;
        record_start_at(&dir, "child", None, "read", refreshed).unwrap();
        assert_eq!(
            in_flight(&dir, 2, refreshed).unwrap().last_seen,
            Some(refreshed)
        );
        let expires = refreshed + TIMEOUT_MS;
        record_start_at(&dir, "holder", None, "subagent", expires - 2).unwrap();
        record_start_at(&dir, "sibling", Some("holder"), "read", expires - 1).unwrap();
        assert!(in_flight(&dir, 2, expires - 1).is_some());
        assert!(in_flight(&dir, 2, expires).is_none());
        record_start_at(&dir, "child", None, "read", expires + 1).unwrap();
        let expired = stale(&dir, 2, expires + 1).unwrap();
        assert_eq!(
            expired.stale_prefix(),
            "The earlier builder made no tool call for 10 minutes. Make sure it has stopped, then dispatch it again."
        );
        record_offer_at(&dir, "build", 2, "builder", "holder", expires + 2).unwrap();
        assert!(stale(&dir, 2, expires + 2).is_none());
        assert!(in_flight(&dir, 2, expires + 2).is_none());
        record_start_at(&dir, "holder", None, "subagent", expires + 3).unwrap();
        assert!(in_flight(&dir, 2, expires + 3).is_some());
    }

    #[test]
    fn phase_splits_live_and_expired_at_one_instant() {
        let dir = crate::testutil::temp_dir("dispatch-phase");
        record_offer_at(&dir, "build", 2, "builder", "holder", 5).unwrap();
        let offered = snapshot(&dir).unwrap();
        assert_eq!(offered.phase(2, 5), None, "an offer alone is not a start");
        record_start_at(&dir, "holder", None, "subagent", 10).unwrap();
        let record = snapshot(&dir).unwrap();
        let expires = record.expires_at().unwrap();
        assert_eq!(expires, 10 + TIMEOUT_MS);
        assert_eq!(record.phase(2, 10), Some(Phase::Live));
        assert_eq!(record.phase(2, expires - 1), Some(Phase::Live));
        assert_eq!(record.phase(2, expires), Some(Phase::Expired));
        assert_eq!(record.phase(2, expires + 1), Some(Phase::Expired));
        for now in [0, 10, expires - 1, expires, expires + 1] {
            let live = in_flight(&dir, 2, now).is_some();
            let expired = stale(&dir, 2, now).is_some();
            assert_eq!(record.phase(2, now) == Some(Phase::Live), live, "now {now}");
            assert_eq!(
                record.phase(2, now) == Some(Phase::Expired),
                expired,
                "now {now}"
            );
            assert!(!(live && expired), "now {now}");
        }
        assert_eq!(record.phase(3, 10), None, "another open step");
    }

    #[test]
    fn wake_delay_is_the_time_left_and_never_more_than_the_timeout() {
        let day = 24 * 3_600_000;
        let dir = crate::testutil::temp_dir("dispatch-wake");
        record_offer_at(&dir, "build", 2, "builder", "holder", 5).unwrap();
        assert_eq!(snapshot(&dir).unwrap().wake_after_ms(5), None);
        record_start_at(&dir, "holder", None, "subagent", 1_000).unwrap();
        let record = snapshot(&dir).unwrap();
        let expires = 1_000 + TIMEOUT_MS;
        assert_eq!(record.wake_after_ms(1_000), Some(TIMEOUT_MS + 1_000));
        assert_eq!(
            record.wake_after_ms(1_000 + 5 * 60_000),
            Some(5 * 60_000 + 1_000)
        );
        assert_eq!(record.wake_after_ms(expires - 1), Some(1 + 1_000));
        assert_eq!(record.wake_after_ms(expires), Some(1_000));
        assert_eq!(record.wake_after_ms(expires + day), Some(1_000));
        // A clock that moved back: the record looks as if it is from the future.
        assert_eq!(record.wake_after_ms(0), Some(TIMEOUT_MS + 1_000));

        for (label, seen) in [("30 days", 30 * day), ("u64 maximum", u64::MAX)] {
            let dir = crate::testutil::temp_dir("dispatch-wake-future");
            record_offer_at(&dir, "build", 2, "builder", "holder", 5).unwrap();
            record_start_at(&dir, "holder", None, "subagent", seen).unwrap();
            let record = snapshot(&dir).unwrap();
            assert_eq!(record.last_seen, Some(seen), "{label}");
            for now in [0, 1_000, seen / 2] {
                assert_eq!(
                    record.wake_after_ms(now),
                    Some(TIMEOUT_MS + 1_000),
                    "{label} {now}"
                );
                assert_eq!(record.phase(2, now), Some(Phase::Live), "{label} {now}");
            }
        }
    }

    #[test]
    fn identified_ends_survive_replacement_and_are_scoped_to_the_session() {
        let dir = crate::testutil::temp_dir("dispatch-identified-end");
        record_offer(&dir, "build", 1, "builder", "holder").unwrap();
        record_start(&dir, "child", Some("holder"), "read").unwrap();
        record_turn_end_with_id(&dir, "child", Some("event-a")).unwrap();
        assert!(!dir.join(FILE).exists());
        let history = fs::read_to_string(dir.join(ENDED_TURNS_FILE)).unwrap();
        assert!(!history.contains("child") && !history.contains("event-a"));

        record_offer(&dir, "build", 2, "builder", "holder").unwrap();
        record_start(&dir, "child", Some("holder"), "read").unwrap();
        record_turn_end_with_id(&dir, "child", Some("event-a")).unwrap();
        assert_eq!(snapshot(&dir).unwrap().child.as_deref(), Some("child"));
        record_turn_end_with_id(&dir, "child", Some("event-b")).unwrap();
        assert!(!dir.join(FILE).exists());
        record_offer(&dir, "build", 3, "builder", "holder").unwrap();
        record_start(&dir, "other-child", Some("holder"), "read").unwrap();
        record_turn_end_with_id(&dir, "other-child", Some("event-a")).unwrap();
        assert!(!dir.join(FILE).exists());
    }

    #[test]
    fn early_unbound_end_survives_a_cleared_offer() {
        let dir = crate::testutil::temp_dir("dispatch-early-end");
        record_offer(&dir, "build", 1, "builder", "holder").unwrap();
        record_start(&dir, "holder", None, "task").unwrap();
        record_turn_end_with_id(&dir, "child", Some("event-a")).unwrap();
        record_turn_end(&dir, "holder").unwrap();
        record_offer(&dir, "build", 2, "builder", "holder").unwrap();
        record_start(&dir, "child", Some("holder"), "read").unwrap();
        record_turn_end_with_id(&dir, "child", Some("event-a")).unwrap();
        assert_eq!(snapshot(&dir).unwrap().child.as_deref(), Some("child"));
        record_turn_end_with_id(&dir, "child", Some("event-b")).unwrap();
        assert!(!dir.join(FILE).exists());
    }

    #[test]
    fn history_write_failure_does_not_clear_the_dispatch() {
        let dir = crate::testutil::temp_dir("dispatch-end-write-error");
        record_offer(&dir, "build", 1, "builder", "holder").unwrap();
        record_start(&dir, "child", Some("holder"), "read").unwrap();
        fs::create_dir(dir.join(format!("{ENDED_TURNS_FILE}.tmp"))).unwrap();
        assert!(record_turn_end_with_id(&dir, "child", Some("event-a")).is_err());
        assert_eq!(snapshot(&dir).unwrap().child.as_deref(), Some("child"));
        fs::remove_dir(dir.join(format!("{ENDED_TURNS_FILE}.tmp"))).unwrap();
        record_turn_end_with_id(&dir, "child", Some("event-a")).unwrap();
        assert!(!dir.join(FILE).exists());
    }

    #[test]
    fn unmatched_completions_do_not_create_history() {
        let dir = crate::testutil::temp_dir("dispatch-unmatched-end");
        record_turn_end_with_id(&dir, "child", Some("event-a")).unwrap();
        record_offer(&dir, "build", 1, "builder", "holder").unwrap();
        record_turn_end_with_id(&dir, "stranger", Some("event-a")).unwrap();
        record_start(&dir, "child", Some("holder"), "read").unwrap();
        record_turn_end_with_id(&dir, "stranger", Some("event-a")).unwrap();
        assert!(!dir.join(ENDED_TURNS_FILE).exists());
    }

    // A worker for `concurrent_processes_share_completion_history`. A busy
    // lock is the documented skip (see `a_busy_lock_skips_tracking_without_waiting`),
    // so the worker exits cleanly then. It leaves a mark only when it handled
    // the completion, so the parent can prove that at least one worker did.
    #[test]
    fn dispatch_end_process_worker() {
        let (Some(dir), Some(marks)) = (
            std::env::var_os("ADLC_DISPATCH_TEST_DIR"),
            std::env::var_os("ADLC_DISPATCH_TEST_MARKS"),
        ) else {
            return;
        };
        match record_turn_end_with_id(Path::new(&dir), "child", Some("event-a")) {
            Ok(()) => {
                fs::write(Path::new(&marks).join(std::process::id().to_string()), b"").unwrap()
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => panic!("{error}"),
        }
    }

    #[test]
    fn concurrent_processes_share_completion_history() {
        fn replay_from_processes(dir: &Path, round: &str) {
            let marks = dir.join(format!("worker-marks-{round}"));
            fs::create_dir(&marks).unwrap();
            let mut processes: Vec<_> = (0..8)
                .map(|_| {
                    std::process::Command::new(std::env::current_exe().unwrap())
                        .args([
                            "--exact",
                            "dispatch_state::tests::dispatch_end_process_worker",
                        ])
                        .env("ADLC_DISPATCH_TEST_DIR", dir)
                        .env("ADLC_DISPATCH_TEST_MARKS", &marks)
                        .stdout(std::process::Stdio::null())
                        .spawn()
                        .unwrap()
                })
                .collect();
            for process in &mut processes {
                assert!(process.wait().unwrap().success());
            }
            let handled = fs::read_dir(&marks).unwrap().count();
            assert!(handled >= 1, "no worker handled the completion");
        }

        let dir = crate::testutil::temp_dir("dispatch-process-end");
        record_offer(&dir, "build", 1, "builder", "holder").unwrap();
        record_start(&dir, "child", Some("holder"), "read").unwrap();
        replay_from_processes(&dir, "first");
        assert!(!dir.join(FILE).exists());
        record_offer(&dir, "build", 2, "builder", "holder").unwrap();
        record_start(&dir, "child", Some("holder"), "read").unwrap();
        replay_from_processes(&dir, "second");
        assert_eq!(snapshot(&dir).unwrap().child.as_deref(), Some("child"));
        record_turn_end_with_id(&dir, "child", Some("event-b")).unwrap();
        assert!(!dir.join(FILE).exists());
    }

    #[test]
    fn a_busy_lock_skips_tracking_without_waiting() {
        let dir = crate::testutil::temp_dir("dispatch-busy-lock");
        record_offer_at(&dir, "build", 1, "builder", "holder", 5).unwrap();
        let before = fs::read(dir.join(FILE)).unwrap();
        let held = lock(&dir).unwrap();
        let started = std::time::Instant::now();
        let error = record_start_at(&dir, "holder", None, "task", 10).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(record_turn_end(&dir, "holder").is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(fs::read(dir.join(FILE)).unwrap(), before);
        drop(held);
        record_start_at(&dir, "holder", None, "task", 10).unwrap();
        assert!(in_flight(&dir, 1, 10).is_some());
    }

    #[test]
    fn child_turn_end_and_open_index_change_clear_the_record() {
        let dir = crate::testutil::temp_dir("dispatch-end");
        record_offer(&dir, "build", 3, "builder", "holder").unwrap();
        record_start(&dir, "child", Some("holder"), "read").unwrap();
        let active = in_flight(&dir, 3, crate::engine::now_millis()).unwrap();
        let mut packet = json!({"dispatch":{"brief":"Do work"},"instruction":"Dispatch","waitingFor":"agent","step":"build"});
        active.waiting_packet(&mut packet);
        assert_eq!(
            packet,
            json!({
                "dispatch":null,"waitingFor":"subagent","step":"build",
                "instruction":"A builder is already running for build. Do not dispatch it again. Wait for it to return, then call next."
            })
        );
        record_turn_end(&dir, "holder").unwrap();
        clear_for_open(&dir, 3).unwrap();
        assert!(in_flight(&dir, 3, crate::engine::now_millis()).is_some());
        assert!(in_flight(&dir, 4, crate::engine::now_millis()).is_none());
        record_turn_end(&dir, "child").unwrap();
        assert!(!dir.join(FILE).exists());
        record_offer_at(&dir, "build", 3, "builder", "holder", 150).unwrap();
        clear_for_open(&dir, 4).unwrap();
        assert!(!dir.join(FILE).exists());
    }
}
