//! A dispatch offer is not evidence that the harness started a subagent.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io,
    path::Path,
};

const FILE: &str = "dispatch.json";
// Holds the `offeredAt` of the offer whose holder made the dispatch call (#613).
const HOLDER_FILE: &str = "dispatch-holder";
// Completion identities must survive replacement or removal of dispatch.json.
const ENDED_TURNS_FILE: &str = "dispatch-ended-turns.json";
// Children whose dispatch was released by their own hand-back. A late turn end of one of
// them belongs to the ended dispatch, not to a new offer. Kept for the whole run so a late
// end after more hand-backs still cannot touch a later offer.
const RETURNED_FILE: &str = "dispatch-returned.json";
const REFRESH_MS: u64 = 30_000;
const TIMEOUT_MS: u64 = 10 * 60_000;
const ENDED_LIMIT: usize = 16;
/// How long one open tool call of the bound child keeps the record live, such as a long test
/// run in one shell call. The adapter reports the call's end with `tool-after`.
pub(crate) const CALL_LIMIT_MS: u64 = 60 * 60_000;
const CALLS_LIMIT: usize = 32;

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
    /// The bound child's tool calls that started and have not ended, by call id, with their
    /// start time. Only an adapter that reports `tool-after` sends call ids.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    calls: BTreeMap<String, u64>,
    /// The holder made the dispatch call itself, not only a child's tool call
    /// (#613). Only such a dispatch keeps the holder's tries.
    /// Read from `HOLDER_FILE`, which keeps the record's own bytes unchanged.
    #[serde(skip)]
    dispatched: bool,
}

impl InFlight {
    pub(crate) fn held_by(&self, session: &str) -> bool {
        self.holder == session
    }

    fn expired(&self, now: u64) -> bool {
        self.expires_at().is_some_and(|at| now >= at)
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

    /// The time of the offer. It names one dispatch: a later offer has a later time.
    pub(crate) fn offer(&self) -> u64 {
        self.offered_at
    }

    /// The holder dispatched this child with its own subagent call.
    pub(crate) fn dispatched_by(&self, session: &str) -> bool {
        self.dispatched && self.holder == session
    }

    /// When the record expires without another tool call.
    pub(crate) fn expires_at(&self) -> Option<u64> {
        let seen = self.last_seen?.saturating_add(TIMEOUT_MS);
        let call = self
            .calls
            .values()
            .map(|start| start.saturating_add(CALL_LIMIT_MS))
            .max();
        Some(call.map_or(seen, |call| call.max(seen)))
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
        waiting_packet(&self.role, &self.step, packet);
    }

    pub(crate) fn stale_prefix(&self) -> String {
        format!(
            "The earlier {} made no tool call for 10 minutes. Make sure it has stopped, then dispatch it again.",
            self.role
        )
    }
}

/// Turns `packet` into a wait for the `role` that already runs for `step`.
pub(crate) fn waiting_packet(role: &str, step: &str, packet: &mut Value) {
    packet["dispatch"] = Value::Null;
    packet["waitingFor"] = json!("subagent");
    // Nothing changed since the dispatch, so the agent tells the owner nothing (contract
    // §7.2, "Packet field: `quiet`").
    packet["quiet"] = json!(true);
    let next_action = if role == "fixer" {
        "Wait for it to return, then call done. If it already returned, failed to start, or stopped, commit any fix and call done."
    } else {
        "Wait for it to return, then call next."
    };
    packet["instruction"] = json!(format!(
        "A {role} is already running for {step}. Do not dispatch it again. {} {next_action}",
        crate::next_step::QUIET
    ));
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
            calls: BTreeMap::new(),
            dispatched: false,
        },
    )
}

#[cfg(test)]
pub(crate) fn record_start(
    dir: &Path,
    session: &str,
    parent: Option<&str>,
    tool: &str,
) -> io::Result<()> {
    record_start_at(dir, session, parent, tool, crate::engine::now_millis())
}

/// A child's tool call, as [`record_start`]. With `call`, the call stays open until
/// [`record_call_end`], and keeps the record live for up to [`CALL_LIMIT_MS`].
pub(crate) fn record_child_call(
    dir: &Path,
    session: &str,
    parent: Option<&str>,
    call: Option<&str>,
) -> io::Result<()> {
    record_start_inner(
        dir,
        session,
        parent,
        "",
        crate::engine::now_millis(),
        StartKind {
            call,
            ..StartKind::default()
        },
    )
}

/// A call id that the core keeps: not blank, and at most 256 bytes. The id is kept as sent.
pub(crate) fn call_id(call: Option<&str>) -> Option<&str> {
    call.filter(|call| !call.trim().is_empty() && call.len() <= 256)
}

/// The end of a tool call that [`record_child_call`] opened. The bound child's call ending also
/// shows that the child still works.
pub(crate) fn record_call_end(dir: &Path, session: &str, call: &str) -> io::Result<()> {
    record_call_end_at(dir, session, call, crate::engine::now_millis())
}

fn record_call_end_at(dir: &Path, session: &str, call: &str, now: u64) -> io::Result<()> {
    if !dir.join(FILE).try_exists()? {
        return Ok(());
    }
    let _lock = lock(dir)?;
    let Some(mut record) = read(dir).filter(|r| r.child.as_deref() == Some(session)) else {
        return Ok(());
    };
    if record.calls.remove(call).is_none() {
        return Ok(());
    }
    record.last_seen = Some(record.last_seen.map_or(now, |seen| seen.max(now)));
    write(dir, &record)
}

pub(crate) fn record_holder_start(dir: &Path, session: &str, tool: &str) -> io::Result<()> {
    record_start_inner(
        dir,
        session,
        None,
        tool,
        crate::engine::now_millis(),
        StartKind {
            holder_only: true,
            ..StartKind::default()
        },
    )
}

/// Binds `session` as a child of the dispatch offered at `offer`, as a usage report that the
/// core received at `now`. A record of another offer stays as it is, so a late report never
/// binds a newer dispatch.
pub(crate) fn record_child_of_offer(
    dir: &Path,
    session: &str,
    parent: &str,
    offer: u64,
    now: u64,
) -> io::Result<()> {
    record_start_inner(
        dir,
        session,
        Some(parent),
        "",
        now,
        StartKind {
            offer: Some(offer),
            ..StartKind::default()
        },
    )
}

fn record_start_at(
    dir: &Path,
    session: &str,
    parent: Option<&str>,
    tool: &str,
    now: u64,
) -> io::Result<()> {
    record_start_inner(dir, session, parent, tool, now, StartKind::default())
}

/// How [`record_start_inner`] treats one report.
#[derive(Default)]
struct StartKind<'a> {
    /// Only the holder's own dispatch call counts.
    holder_only: bool,
    /// The report binds only the record of this offer.
    offer: Option<u64>,
    /// The id of a child tool call that stays open until its `tool-after`.
    call: Option<&'a str>,
}

fn record_start_inner(
    dir: &Path,
    session: &str,
    parent: Option<&str>,
    tool: &str,
    now: u64,
    kind: StartKind<'_>,
) -> io::Result<()> {
    let StartKind {
        holder_only,
        offer,
        call,
    } = kind;
    if !dir.join(FILE).try_exists()? {
        return Ok(());
    }
    let _lock = lock(dir)?;
    // The bound child's own call proves that it still works, so it also renews an expired
    // record. Any other late call does not.
    let Some(mut record) = read(dir).filter(|r| {
        (!r.expired(now) || r.child.as_deref() == Some(session))
            && offer.is_none_or(|offer| offer == r.offered_at)
    }) else {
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
    if let Some(call) = call_id(call)
        && record.child.as_deref() == Some(session)
    {
        record.calls.insert(call.to_owned(), now);
        while record.calls.len() > CALLS_LIMIT {
            let oldest = record
                .calls
                .iter()
                .min_by_key(|(_, start)| **start)
                .map(|(id, _)| id.clone())
                .expect("a call");
            record.calls.remove(&oldest);
        }
        changed = true;
    }
    if changed {
        write(dir, &record)?;
    }
    Ok(())
}

/// A core request from `session`, such as its `done`, renews the record when `session` is
/// its bound child. A long `done` makes no tool call, so without this the record could expire
/// while the child still works.
pub(crate) fn record_child_request(dir: &Path, session: &str) -> io::Result<()> {
    record_start_at(dir, session, None, "", crate::engine::now_millis())
}

/// The record as it is now, for a caller that classifies it with `phase`.
pub(crate) fn snapshot(dir: &Path) -> Option<InFlight> {
    read(dir)
}

pub(crate) fn in_flight(dir: &Path, open: usize, now: u64) -> Option<InFlight> {
    read(dir).filter(|r| r.open == open && r.started_at.is_some() && !r.expired(now))
}

// Keep an expired record to explain the retry. Only a call or request from its bound
// child renews it. The next offer replaces it.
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

/// The dispatch record after a bound child hands its role back.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BuilderHandover {
    Released,
    Absent,
    Other,
}

fn returned_sessions(dir: &Path) -> io::Result<Vec<String>> {
    match fs::read(dir.join(RETURNED_FILE)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// Release only a dispatch bound to this exact child of `role` at `open`.
/// An unbound offer is ambiguous.
pub(crate) fn record_child_handback(
    dir: &Path,
    open: usize,
    session: &str,
    role: &str,
) -> io::Result<BuilderHandover> {
    let _lock = lock(dir)?;
    if !dir.join(FILE).try_exists()? {
        return Ok(BuilderHandover::Absent);
    }
    let record = read(dir).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Cannot read the dispatch record",
        )
    })?;
    if record.open != open || record.role != role || record.child.as_deref() != Some(session) {
        return Ok(BuilderHandover::Other);
    }
    let mut returned = returned_sessions(dir)?;
    if !returned.iter().any(|s| s == session) {
        returned.push(session.into());
        crate::state::save_json_atomic(dir, RETURNED_FILE, &returned)?;
    }
    clear(dir)?;
    Ok(BuilderHandover::Released)
}

/// Release only a dispatch bound to this exact builder. An unbound offer is ambiguous.
pub(crate) fn record_builder_handover(
    dir: &Path,
    open: usize,
    session: &str,
) -> io::Result<BuilderHandover> {
    record_child_handback(dir, open, session, "builder")
}

#[cfg(test)]
pub(crate) fn record_turn_end(dir: &Path, session: &str) -> io::Result<()> {
    record_turn_end_with_id(dir, session, None)
}

#[cfg(test)]
/// Records a completion once per session and identity, even across offers.
/// An unidentified completion keeps the legacy behavior.
pub(crate) fn record_turn_end_with_id(
    dir: &Path,
    session: &str,
    turn_id: Option<&str>,
) -> io::Result<()> {
    record_turn_end_as(dir, session, turn_id, TurnEnd::default())
}

/// What a turn end says about the harness and the session.
#[derive(Clone, Copy, Default)]
pub(crate) struct TurnEnd<'a> {
    /// The harness runs subagents in the background: the holder's turn ends right after its
    /// dispatch call, before the child binds. Then the holder's turn end keeps the record.
    pub(crate) background: bool,
    /// The Git common directory, to read the recorded parents of sessions that ended earlier.
    pub(crate) common_dir: Option<&'a Path>,
}

/// [`record_turn_end_with_id`] with what the turn end says.
pub(crate) fn record_turn_end_as(
    dir: &Path,
    session: &str,
    turn_id: Option<&str>,
    end: TurnEnd<'_>,
) -> io::Result<()> {
    if read(dir).is_none() {
        return Ok(());
    }
    let _lock = lock(dir)?;
    let Some(mut record) = read(dir) else {
        return Ok(());
    };
    // A returned session's late end belongs to the ended dispatch, not to a new offer.
    // When this record is still bound to it, the hand-back did not finish clearing the
    // record, so its end must clear the record as usual.
    if record.child.as_deref() != Some(session)
        && returned_sessions(dir)?.iter().any(|s| s == session)
    {
        return Ok(());
    }
    let unbound = record.child.is_none() && record.started_at.is_some();
    // A background holder's turn end keeps an unbound record: its child may not have bound
    // yet. When a child of the holder already ended before it bound, the holder's turn end is
    // the return, also when the core learned that child's parent only after its turn end. The
    // end of an unbound session alone never clears the record: only the bound child's does.
    let clears = record.child.as_deref() == Some(session)
        || (unbound
            && record.holder == session
            && (!end.background
                || record.ended.iter().any(|ended| {
                    end.common_dir.is_some_and(|common| {
                        crate::state::parent_of(common, ended).as_deref()
                            == Some(record.holder.as_str())
                    })
                })));
    // Any other session ending while no child is bound may be a child whose
    // dispatch report has not arrived yet (#613).
    let possibly_child = unbound && !clears && record.holder != session;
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

/// A `cancel` ended the `done` of `session`. When `session` is the record's bound child, the
/// child ended with it, so the record ends (contract §7.2, "Running planners and builders").
pub(crate) fn record_cancel(dir: &Path, session: &str) -> io::Result<()> {
    if read(dir).is_none_or(|r| r.child.as_deref() != Some(session)) {
        return Ok(());
    }
    let _lock = lock(dir)?;
    if read(dir).is_some_and(|r| r.child.as_deref() == Some(session)) {
        clear(dir)?;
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

    /// An open child call keeps the record live past the timeout, up to the call limit. Its
    /// `tool-after` ends it and counts as a sign of life. A call without an id, or with a
    /// blank one, keeps the plain timeout. A cancel of the child's `done` ends the record. The
    /// record keeps at most `CALLS_LIMIT` calls and drops the oldest.
    #[test]
    fn open_child_calls_hold_the_record_up_to_the_call_limit() {
        let start = 1_000;
        let late = start + TIMEOUT_MS + 1;
        let newest = start + CALLS_LIMIT as u64;
        // (row, call id, more calls after it, call end time, cancel by, live at, expired at)
        type Row<'a> = (
            &'a str,
            Option<&'a str>,
            usize,
            Option<u64>,
            Option<&'a str>,
            u64,
            u64,
        );
        let rows: [Row<'_>; 7] = [
            (
                "open call",
                Some("c-1"),
                0,
                None,
                None,
                late,
                start + CALL_LIMIT_MS,
            ),
            (
                "ended call",
                Some("c-1"),
                0,
                Some(late),
                None,
                late + TIMEOUT_MS - 1,
                late + TIMEOUT_MS,
            ),
            ("no call id", None, 0, None, None, start, start + TIMEOUT_MS),
            (
                "blank call id",
                Some("  "),
                0,
                None,
                None,
                start,
                start + TIMEOUT_MS,
            ),
            (
                "cancel by a stranger",
                Some("c-1"),
                0,
                None,
                Some("stranger"),
                late,
                start + CALL_LIMIT_MS,
            ),
            (
                "cancel by the child",
                Some("c-1"),
                0,
                None,
                Some("child"),
                0,
                0,
            ),
            (
                "over the limit",
                Some("c-1"),
                CALLS_LIMIT,
                None,
                None,
                late,
                newest + CALL_LIMIT_MS,
            ),
        ];
        for (row, call, more, end_at, cancel_by, live_at, expired_at) in rows {
            let dir = crate::testutil::temp_dir("dispatch-calls");
            record_offer_at(&dir, "build", 1, "builder", "holder", start).unwrap();
            record_start_at(&dir, "holder", None, "task", start).unwrap();
            let kind = StartKind {
                call,
                ..StartKind::default()
            };
            record_start_inner(&dir, "child", Some("holder"), "bash", start, kind).unwrap();
            for n in 1..=more {
                let id = format!("x-{n}");
                let kind = StartKind {
                    call: Some(&id),
                    ..StartKind::default()
                };
                record_start_inner(
                    &dir,
                    "child",
                    Some("holder"),
                    "bash",
                    start + n as u64,
                    kind,
                )
                .unwrap();
            }
            // A call of another session is not the child's.
            let kind = StartKind {
                call: Some("stranger-call"),
                ..StartKind::default()
            };
            record_start_inner(&dir, "stranger", None, "bash", start, kind).unwrap();
            let calls = snapshot(&dir).unwrap().calls;
            assert!(calls.len() <= CALLS_LIMIT, "{row}");
            assert!(!calls.contains_key("stranger-call"), "{row}");
            assert_eq!(
                calls.contains_key("c-1"),
                call == Some("c-1") && more < CALLS_LIMIT,
                "{row}"
            );
            if let Some(at) = end_at {
                record_call_end_at(&dir, "stranger", "c-1", at).unwrap();
                record_call_end_at(&dir, "child", "c-2", at).unwrap();
                assert_eq!(snapshot(&dir).unwrap().calls.len(), 1, "{row}");
                record_call_end_at(&dir, "child", "c-1", at).unwrap();
                assert!(snapshot(&dir).unwrap().calls.is_empty(), "{row}");
            }
            if let Some(session) = cancel_by {
                record_cancel(&dir, session).unwrap();
            }
            if expired_at == 0 {
                assert!(!dir.join(FILE).exists(), "{row}");
                continue;
            }
            assert!(in_flight(&dir, 1, live_at).is_some(), "{row}");
            assert!(in_flight(&dir, 1, expired_at - 1).is_some(), "{row}");
            assert!(in_flight(&dir, 1, expired_at).is_none(), "{row}");
            assert!(stale(&dir, 1, expired_at).is_some(), "{row}");
        }
    }

    /// An unbound record and a turn end: the bound child's end clears it, another session's
    /// end only notes it. A holder's turn end clears it unless the harness runs subagents in
    /// the background; there, it clears only when a session that ended earlier has the holder
    /// as its recorded parent, also when the core learned that parent after its turn end.
    /// A released child's late end is ignored, so it cannot clear a later offer.
    #[test]
    fn turn_ends_of_an_unbound_record() {
        for (row, background, ended, parent_of_ended, clears, released) in [
            ("foreground holder", false, None, None, true, None),
            ("background holder", true, None, None, false, None),
            (
                "background, a child ended",
                true,
                Some("child"),
                Some("holder"),
                true,
                None,
            ),
            (
                "background, an unrelated session ended",
                true,
                Some("other"),
                Some("someone"),
                false,
                None,
            ),
            (
                "background, parent unknown",
                true,
                Some("child"),
                None,
                false,
                None,
            ),
            (
                "background, a released child ended",
                true,
                Some("child"),
                Some("holder"),
                false,
                Some("planner"),
            ),
        ] {
            let top = crate::testutil::temp_repo("dispatch-unbound-turn-end");
            let common = top.join(".git");
            let dir = crate::testutil::temp_dir("dispatch-unbound-record");
            if let Some(role) = released {
                record_offer(&dir, "plan", 1, "planner", "holder").unwrap();
                record_start(&dir, "holder", None, "task").unwrap();
                record_start(&dir, "child", Some("holder"), "read").unwrap();
                assert_eq!(
                    record_child_handback(&dir, 1, "child", role).unwrap(),
                    BuilderHandover::Released,
                    "{row}"
                );
                // Many later hand-backs must not evict the released child.
                for n in 0..=ENDED_LIMIT {
                    let later = format!("later-{n}");
                    record_offer(&dir, "plan", 1, "planner", "holder").unwrap();
                    record_start(&dir, "holder", None, "task").unwrap();
                    record_start(&dir, &later, Some("holder"), "read").unwrap();
                    assert_eq!(
                        record_child_handback(&dir, 1, &later, role).unwrap(),
                        BuilderHandover::Released,
                        "{row}"
                    );
                }
                // The answer offers the planner again, and the holder starts it.
                record_offer(&dir, "plan", 1, "planner", "holder").unwrap();
                record_start(&dir, "holder", None, "task").unwrap();
            } else {
                record_offer(&dir, "build", 1, "builder", "holder").unwrap();
                record_start(&dir, "holder", None, "task").unwrap();
            }
            let end = |session: &str| {
                record_turn_end_as(
                    &dir,
                    session,
                    None,
                    TurnEnd {
                        background,
                        common_dir: Some(&common),
                    },
                )
                .unwrap()
            };
            if let Some(ended) = ended {
                end(ended);
                assert!(
                    dir.join(FILE).exists(),
                    "{row}: an unbound session's end clears nothing"
                );
                assert_eq!(
                    snapshot(&dir).unwrap().ended.iter().any(|s| s == ended),
                    released.is_none(),
                    "{row}"
                );
            }
            if let (Some(ended), Some(parent)) = (ended, parent_of_ended) {
                crate::state::record_parent(&common, ended, parent).unwrap();
            }
            end("holder");
            assert_eq!(!dir.join(FILE).exists(), clears, "{row}");
        }
    }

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
                "dispatch":null,"waitingFor":"subagent","step":"build","quiet":true,
                "instruction":"A builder is already running for build. Do not dispatch it again. Nothing changed for the owner, so write no message to the owner about it, unless they asked you something. Wait for it to return, then call next."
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

        // An unrelated descendant cannot release an unbound dispatch. Once bound, only
        // the matching builder at the matching step can release it.
        record_offer(&dir, "build", 3, "builder", "holder").unwrap();
        record_start(&dir, "holder", None, "task").unwrap();
        crate::state::record_parent(&dir, "other", "holder").unwrap();
        assert_eq!(
            record_builder_handover(&dir, 3, "other").unwrap(),
            BuilderHandover::Other
        );
        assert!(snapshot(&dir).unwrap().child.is_none());
        record_start(&dir, "child", Some("holder"), "read").unwrap();
        for (open, session) in [(4, "child"), (3, "other")] {
            assert_eq!(
                record_builder_handover(&dir, open, session).unwrap(),
                BuilderHandover::Other
            );
            assert_eq!(snapshot(&dir).unwrap().child.as_deref(), Some("child"));
        }
        assert_eq!(
            record_builder_handover(&dir, 3, "child").unwrap(),
            BuilderHandover::Released
        );
        assert!(!dir.join(FILE).exists());
        assert_eq!(
            record_builder_handover(&dir, 3, "child").unwrap(),
            BuilderHandover::Absent
        );
        record_offer(&dir, "plan", 3, "planner", "holder").unwrap();
        record_start(&dir, "child", Some("holder"), "read").unwrap();
        assert_eq!(
            record_builder_handover(&dir, 3, "child").unwrap(),
            BuilderHandover::Other
        );
        assert_eq!(snapshot(&dir).unwrap().role, "planner");

        // A planner's hand-back releases only the bound planner at the same step.
        for (open, session, role) in [
            (4, "child", "planner"),
            (3, "other", "planner"),
            (3, "child", "builder"),
        ] {
            assert_eq!(
                record_child_handback(&dir, open, session, role).unwrap(),
                BuilderHandover::Other
            );
            assert_eq!(snapshot(&dir).unwrap().child.as_deref(), Some("child"));
        }
        assert_eq!(
            record_child_handback(&dir, 3, "child", "planner").unwrap(),
            BuilderHandover::Released
        );
        assert!(!dir.join(FILE).exists());
        assert_eq!(
            record_child_handback(&dir, 3, "child", "planner").unwrap(),
            BuilderHandover::Absent
        );

        // A hand-back that saved the returned child but did not finish clearing the
        // record leaves the record bound to that child. Its turn end still clears it.
        record_offer(&dir, "plan", 3, "planner", "holder").unwrap();
        record_start(&dir, "child", Some("holder"), "read").unwrap();
        record_turn_end(&dir, "child").unwrap();
        assert!(!dir.join(FILE).exists());
    }
}
