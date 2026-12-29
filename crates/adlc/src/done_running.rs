//! A `done` call that is still running for a run.
//!
//! `done` holds the run lock while it checks a step. A mutation check can take many minutes,
//! so a harness can move the call to the background and end the agent's turn meanwhile. The
//! Claude Code stop hook then must not wait behind the lock, ask for another `done`, or count
//! the turn end as a reminder (contract §8, "The Claude Code adapter").
//!
//! The marker `<run dir>/done-running.json` names a call. A fresh challenge binds it to
//! that call, so a later run-lock holder cannot make an old marker look live. A later lock
//! holder moves a stale marker aside until a `done` retry acknowledges its uncertain outcome.
use serde_json::{Value, json};
use std::io;
use std::path::{Path, PathBuf};

pub(crate) const FILE: &str = "done-running.json";
const INTERRUPTED_FILE: &str = "done-interrupted.json";

fn path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

fn exists(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// The marker of a `done` call, written while the caller holds the run lock. It stays unless
/// the caller confirms that the outcome, state and request log were saved.
pub(crate) struct Marker {
    path: PathBuf,
    completed: bool,
    liveness: Option<crate::done_liveness::Liveness>,
}

impl Marker {
    /// Writes a marker while the caller holds the run lock. Never replace an existing marker.
    #[cfg(test)]
    pub(crate) fn begin(dir: &Path, session: &str, step: Option<&str>) -> Self {
        Self::begin_call(dir, session, step, None, None).expect("write done marker")
    }

    #[cfg(test)]
    pub(crate) fn begin_at(dir: &Path, session: &str, step: Option<&str>, position: usize) -> Self {
        Self::begin_call(dir, session, step, None, Some(position)).expect("write done marker")
    }

    #[cfg(test)]
    pub(crate) fn begin_call(
        dir: &Path,
        session: &str,
        step: Option<&str>,
        call: Option<&str>,
        position: Option<usize>,
    ) -> io::Result<Self> {
        Self::begin_call_with_tip(dir, session, step, call, position, None)
    }

    /// [`Marker::begin_call`] that also records the certificate chain tip at the start of
    /// the attempt: `Some("")` for an empty chain, `None` to record no tip.
    pub(crate) fn begin_call_with_tip(
        dir: &Path,
        session: &str,
        step: Option<&str>,
        call: Option<&str>,
        position: Option<usize>,
        chain_tip: Option<&str>,
    ) -> io::Result<Self> {
        let path = path(dir);
        if exists(&path)? || exists(&dir.join(INTERRUPTED_FILE))? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "A done marker exists; inspect the run before retrying done",
            ));
        }
        let mut liveness = crate::done_liveness::Liveness::acquire(dir)?;
        write_marker(
            &path,
            session,
            step,
            call,
            position,
            chain_tip,
            &mut liveness,
        )?;
        Ok(Self {
            path,
            completed: false,
            liveness: Some(liveness),
        })
    }

    /// Call only after both the state and the request/reply log have been saved.
    pub(crate) fn complete(&mut self) {
        self.completed = true;
    }

    /// Acknowledges an uncertain call only as a retry is about to run its check. The caller
    /// holds the lock and has completed the retry's safety checks. Replace the interrupted
    /// marker before publishing it as active, so readers never see the old call as running.
    #[cfg(test)]
    pub(crate) fn retry(dir: &Path, session: &str, step: Option<&str>) -> io::Result<Self> {
        Self::retry_call(dir, session, step, None, None)
    }

    pub(crate) fn retry_call(
        dir: &Path,
        session: &str,
        step: Option<&str>,
        call: Option<&str>,
        position: Option<usize>,
    ) -> io::Result<Self> {
        Self::retry_call_with_tip(dir, session, step, call, position, None)
    }

    /// [`Marker::retry_call`] that records the certificate chain tip at the start of the
    /// retry, as [`Marker::begin_call_with_tip`] does.
    pub(crate) fn retry_call_with_tip(
        dir: &Path,
        session: &str,
        step: Option<&str>,
        call: Option<&str>,
        position: Option<usize>,
        chain_tip: Option<&str>,
    ) -> io::Result<Self> {
        clear_stale(dir)?;
        let Some(previous) = interrupted(dir)? else {
            return Self::begin_call_with_tip(dir, session, step, call, position, chain_tip);
        };
        // Save the old identity before replacing it, even when its listener is reachable
        // or its origin record cannot be verified yet.
        crate::done_liveness::retain_cleanup(dir, &previous)?;
        crate::done_liveness::sweep_cleanup(dir);
        let active = path(dir);
        let saved = dir.join(INTERRUPTED_FILE);
        let mut liveness = crate::done_liveness::Liveness::acquire(dir)?;
        // A failed write leaves the old record. If the process stops after this write,
        // the new record still reports an uncertain outcome to the next caller.
        write_marker(
            &saved,
            session,
            step,
            call,
            position,
            chain_tip,
            &mut liveness,
        )?;
        std::fs::rename(saved, &active)?;
        adlc_evidence::sync_dir(dir);
        Ok(Self {
            path: active,
            completed: false,
            liveness: Some(liveness),
        })
    }
}

/// The tip commit of the run's checked certificate chain: an empty string for an empty
/// chain. The caller refuses when the chain cannot be read.
pub(crate) fn chain_tip(top: &Path, run: &str) -> Result<String, adlc_evidence::Error> {
    adlc_evidence::read_chain(top, run).map(|entries| {
        entries
            .last()
            .map(|(commit, _)| commit.clone())
            .unwrap_or_default()
    })
}

/// A bounded UUID used only to correlate a harness call with its status snapshot.
pub(crate) fn call_id(value: Option<&Value>) -> Option<&str> {
    let id = value?.as_str()?;
    (id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        }))
    .then_some(id)
}

fn write_marker(
    path: &Path,
    session: &str,
    step: Option<&str>,
    call: Option<&str>,
    position: Option<usize>,
    chain_tip: Option<&str>,
    liveness: &mut crate::done_liveness::Liveness,
) -> io::Result<()> {
    let mut marker = json!({
        "session": session,
        "step": step,
        "pid": std::process::id(),
        "pidStart": adlc_packs::command::process_start(std::process::id()),
        "startedAt": crate::engine::now_millis(),
        "livenessId": liveness.id(),
    });
    if let Some(start) = liveness.process_start() {
        marker["processStart"] = json!(start);
    }
    if let Some(root) = liveness.socket_root() {
        marker["socketRoot"] = json!(root);
    }
    if let Some(port) = liveness.socket_port() {
        marker["loopbackPort"] = json!(port);
    }
    if let Some(key) = liveness.socket_key() {
        marker["socketKey"] = json!(key);
    }
    if let Some(call) = call {
        marker["callId"] = json!(call);
    }
    if let Some(position) = position {
        marker["stepIndex"] = json!(position);
    }
    if let Some(tip) = chain_tip {
        marker["chainTip"] = json!(tip);
    }
    let bytes = marker.to_string().into_bytes();
    liveness.bind(&bytes)?;
    adlc_evidence::write_atomic(path, &bytes)
}

impl Drop for Marker {
    fn drop(&mut self) {
        // Revoke before filesystem cleanup and before the caller releases the run lock.
        drop(self.liveness.take());
        if self.completed && !std::thread::panicking() {
            let _ = std::fs::remove_file(&self.path);
            if let Some(dir) = self.path.parent() {
                let _ = std::fs::remove_file(dir.join(adlc_packs::command::running::FILE));
            }
        }
    }
}

/// Moves a marker that no running call owns aside, without deciding its outcome. The caller
/// holds the run lock. If both marker files exist, or the move fails, leave both untouched and
/// let the caller report the error. Never touch check group records here.
pub(crate) fn clear_stale(dir: &Path) -> io::Result<()> {
    crate::done_liveness::sweep_cleanup(dir);
    let active = path(dir);
    if exists(&active)? {
        let interrupted = dir.join(INTERRUPTED_FILE);
        if exists(&interrupted)? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Both done marker files exist; inspect the run before retrying done",
            ));
        }
        std::fs::rename(active, interrupted)?;
        adlc_evidence::sync_dir(dir);
        if let Ok(Some(marker)) = self::interrupted(dir) {
            crate::done_liveness::reap(dir, &marker);
        }
    }
    let _ = std::fs::remove_file(dir.join(adlc_packs::command::running::FILE));
    Ok(())
}

/// Reads an uncertain marker while holding the run lock, including a legacy marker not yet
/// moved by [`clear_stale`]. Invalid or unreadable records are errors, not absence or failure.
pub(crate) fn interrupted(dir: &Path) -> io::Result<Option<Value>> {
    let active = path(dir);
    let saved = dir.join(INTERRUPTED_FILE);
    let marker = match (exists(&active)?, exists(&saved)?) {
        (false, false) => return Ok(None),
        (true, false) => active,
        (false, true) => saved,
        (true, true) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Both done marker files exist; inspect the run before retrying done",
            ));
        }
    };
    if !std::fs::symlink_metadata(&marker)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid done marker; inspect the run before retrying done",
        ));
    }
    let value: Value = serde_json::from_slice(&std::fs::read(marker)?).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Invalid done marker ({error}); inspect the run before retrying done"),
        )
    })?;
    let valid = value.is_object()
        && value.get("session").and_then(Value::as_str).is_some()
        && value
            .get("step")
            .is_some_and(|step| step.is_null() || step.is_string())
        && value.get("pid").and_then(Value::as_u64).is_some()
        && value.get("startedAt").and_then(Value::as_u64).is_some()
        && value.get("stepIndex").is_none_or(|index| {
            value.get("step").and_then(Value::as_str).is_some()
                && index
                    .as_u64()
                    .and_then(|index| usize::try_from(index).ok())
                    .is_some()
        });
    if !valid {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid done marker; inspect the run before retrying done",
        ));
    }
    Ok(Some(value))
}

/// Marks the interrupted record as ended by a cancel or a stop. The caller holds the run lock
/// and has moved the marker aside with [`clear_stale`]. While the mark stays, the holder's turn
/// ends get no reminder (contract §8, "Turn ended and nudges").
pub(crate) fn mark_cancelled(dir: &Path) -> io::Result<()> {
    let saved = dir.join(INTERRUPTED_FILE);
    let Some(mut marker) = interrupted(dir)? else {
        return Ok(());
    };
    marker["cancelledAt"] = json!(crate::engine::now_millis());
    adlc_evidence::write_atomic(&saved, marker.to_string().as_bytes())
}

/// The session and the time of the cancel that ended the last `done`, while its interrupted
/// record is left.
pub(crate) fn cancelled_at(dir: &Path) -> Option<(String, u64)> {
    let bytes = read_bounded(&dir.join(INTERRUPTED_FILE), MARKER_READ_LIMIT)?;
    let marker: Value = serde_json::from_slice(&bytes).ok()?;
    Some((
        marker["session"].as_str()?.to_owned(),
        marker["cancelledAt"].as_u64()?,
    ))
}

/// Removes the cancel time of a stop that ended the `done` and was then refused: the run stays
/// open, and no owner decision waits.
pub(crate) fn clear_cancelled(dir: &Path) -> io::Result<()> {
    let saved = dir.join(INTERRUPTED_FILE);
    let Some(mut marker) = read_bounded(&saved, MARKER_READ_LIMIT)
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    else {
        return Ok(());
    };
    let Some(fields) = marker.as_object_mut() else {
        return Ok(());
    };
    if fields.remove("cancelledAt").is_none() {
        return Ok(());
    }
    adlc_evidence::write_atomic(&saved, marker.to_string().as_bytes())
}

/// The `run-busy` refusal of a request that would wait behind a running `done` (contract §8,
/// "Cancel a running done"). `None` when no `done` holds the run lock.
pub(crate) fn busy_refusal(dir: &Path) -> Option<crate::refusal::Refusal> {
    if !lock_busy(dir) || !has_active_marker(dir) {
        return None;
    }
    let marker = marker(dir).unwrap_or(Value::Null);
    let step = marker["step"]
        .as_str()
        .filter(|step| !step.is_empty())
        .map_or_else(String::new, |step| format!(" at step `{step}`"));
    let minutes = marker["startedAt"].as_u64().map_or(0, |since| {
        crate::engine::now_millis().saturating_sub(since) / 60_000
    });
    Some(crate::refusal::Refusal::new(
        "run-busy",
        format!(
            "A done call{step} has run for {minutes} min and holds the run, so ADLC does not take this request now."
        ),
        "Wait for the done call to return, then send this request again. To end the check now, ask the owner to stop the run: call confirm with kind stop. A confirmed stop ends the running check.",
    ))
}

/// A positive busy result is needed before reporting a running check.
pub(crate) fn lock_busy(dir: &Path) -> bool {
    matches!(probe_run_lock(dir), Ok(true))
}

/// A view must not fall through to mutating pre-checks when the lock cannot be probed.
pub(crate) fn lock_busy_or_unknown(dir: &Path) -> bool {
    !matches!(probe_run_lock(dir), Ok(false))
}

fn probe_run_lock(dir: &Path) -> io::Result<bool> {
    let lock = dir.join("state.lock");
    let file = match open_regular(&lock) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    match file.try_lock_shared() {
        Ok(()) => {
            file.unlock()?;
            Ok(false)
        }
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

fn open_regular(path: &Path) -> io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    let file = options.open(path)?;
    let opened = file.metadata()?;
    let current = std::fs::symlink_metadata(path)?;
    if !opened.is_file() || !current.is_file() {
        return Err(io::Error::other("The done record is not a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (opened.dev(), opened.ino()) != (current.dev(), current.ino()) {
            return Err(io::Error::other("The done record changed while opening it"));
        }
    }
    Ok(file)
}

/// The most bytes of a command log that [`running_check`] reads for Cargo progress.
const LOG_READ_LIMIT: u64 = 2 * 1024 * 1024;
const MARKER_READ_LIMIT: u64 = 64 * 1024;

#[cfg(test)]
thread_local! {
    static AFTER_LIVE_MARKER_READ: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
    static AFTER_LIVE_LOCK_PROBE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
    static AFTER_COMMAND_RECORD: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
type CommandRead = Box<dyn FnOnce(&std::fs::Metadata)>;

#[cfg(test)]
thread_local! {
    static BEFORE_COMMAND_OPEN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    static AFTER_COMMAND_CLOSE: std::cell::RefCell<Option<CommandRead>> = const { std::cell::RefCell::new(None) };
}

/// Read one whole active marker without following a link or waiting on a replaced FIFO.
fn active_marker(dir: &Path) -> Option<(Vec<u8>, Value)> {
    use std::io::Read;
    let path = path(dir);
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    let mut file = options.open(&path).ok()?;
    let opened = file.metadata().ok()?;
    let current = std::fs::symlink_metadata(&path).ok()?;
    if !opened.is_file() || !current.file_type().is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (opened.dev(), opened.ino()) != (current.dev(), current.ino()) {
            return None;
        }
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(MARKER_READ_LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MARKER_READ_LIMIT {
        return None;
    }
    let current = std::fs::symlink_metadata(&path).ok()?;
    if !current.file_type().is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (opened.dev(), opened.ino()) != (current.dev(), current.ino()) {
            return None;
        }
    }
    let marker: Value = serde_json::from_slice(&bytes).ok()?;
    if !marker.is_object()
        || marker.get("session").and_then(Value::as_str).is_none()
        || !marker
            .get("step")
            .is_some_and(|step| step.is_null() || step.is_string())
        || marker.get("startedAt").and_then(Value::as_u64).is_none()
        || !marker.get("stepIndex").is_none_or(|index| {
            marker.get("step").and_then(Value::as_str).is_some()
                && index
                    .as_u64()
                    .and_then(|index| usize::try_from(index).ok())
                    .is_some()
        })
    {
        return None;
    }
    Some((bytes, marker))
}

/// The liveness probe and full marker are checked twice. A later call cannot lend its lock
/// to an earlier marker, even if it starts while this read is in progress.
fn live_marker(dir: &Path) -> Option<(Vec<u8>, Value)> {
    let (first, marker) = active_marker(dir)?;
    let id = marker.get("livenessId")?.as_str()?;
    let pid = u32::try_from(marker.get("pid")?.as_u64()?).ok()?;
    #[cfg(test)]
    AFTER_LIVE_MARKER_READ.with(|slot| {
        if let Some(f) = slot.borrow_mut().take() {
            f();
        }
    });
    let start = marker.get("processStart").and_then(Value::as_u64);
    let root = marker
        .get("socketRoot")
        .and_then(Value::as_str)
        .map(Path::new);
    let port = marker
        .get("loopbackPort")
        .and_then(Value::as_u64)
        .and_then(|port| u16::try_from(port).ok())
        .filter(|port| *port != 0);
    let public = marker.get("socketKey").and_then(Value::as_str);
    let proof =
        crate::done_liveness::Probe::open(dir, id, pid, start, root, (port, public), &first)?;
    if !proof.is_live() {
        return None;
    }
    #[cfg(test)]
    AFTER_LIVE_LOCK_PROBE.with(|slot| {
        if let Some(f) = slot.borrow_mut().take() {
            f();
        }
    });
    if active_marker(dir)?.0 != first || !proof.is_live() {
        return None;
    }
    if active_marker(dir)?.0 != first {
        return None;
    }
    drop(proof);
    Some((first, marker))
}

/// The time that the mutants of the running check have left at the pace of the mutants that
/// it decided since `pace`, the first decided mutant: the time since then for each mutant
/// decided after it, times the pending mutants. `None` without such a mutant.
fn mutants_left(pace: &Value, completed: u64, total: u64, now: u64) -> Option<u64> {
    let (at, from) = (pace["at"].as_u64()?, pace["completed"].as_u64()?);
    let decided = completed.checked_sub(from).filter(|n| *n > 0)?;
    if completed > total || at > now {
        return None;
    }
    let each = (now - at) / decided;
    Some(each.saturating_mul(total - completed))
}

/// What the running `done` checks, from its marker and command record. The caller found the
/// run lock busy. Legacy, malformed, stale or unverifiable markers return `None`.
pub(crate) fn running_check(dir: &Path, now: u64) -> Option<Value> {
    let (identity, marker) = live_marker(dir)?;
    let record: Value = read_command_record(dir)
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    let command = record["running"]
        .as_object()
        .and_then(|running| running_command(dir, running, now));
    let finished = record["finished"].as_array().cloned().unwrap_or_default();
    let mut check = json!({
        "step": marker["step"],
        "since": marker["startedAt"],
        "elapsedMs": marker["startedAt"].as_u64().map(|since| now.saturating_sub(since)),
        "command": command,
        "finished": finished,
    });
    if let Some(call) = call_id(marker.get("callId")) {
        check["callId"] = json!(call);
    }
    if let Some(position) = marker.get("stepIndex").and_then(Value::as_u64) {
        check["stepIndex"] = json!(position);
    }
    // The commands that the check has run or runs now, by key.
    let keys: Vec<String> = finished
        .iter()
        .filter_map(|command| command["key"].as_str().map(str::to_owned))
        .chain(
            record["running"]["command"]
                .as_str()
                .map(adlc_packs::command::running::key),
        )
        .collect();
    if let (Some(step), Some(elapsed)) = (marker["step"].as_str(), check["elapsedMs"].as_u64())
        && let Some(estimate) = crate::check_times::estimate_for(dir, step, elapsed, &keys)
    {
        check["estimate"] = estimate;
    }
    // How many mutants the mutation check has run, of how many.
    if let (Some(completed), Some(total)) = (
        record["mutants"]["completed"].as_u64(),
        record["mutants"]["total"].as_u64(),
    ) {
        check["mutants"] = json!({"completed": completed, "total": total});
        if let Some(left) = mutants_left(&record["mutants"]["paceFrom"], completed, total, now) {
            check["mutants"]["leftMs"] = json!(left);
        }
    }
    #[cfg(test)]
    AFTER_COMMAND_RECORD.with(|slot| {
        if let Some(f) = slot.borrow_mut().take() {
            f();
        }
    });
    if live_marker(dir)?.0 != identity {
        return None;
    }
    Some(check)
}

fn read_command_record(dir: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    #[cfg(test)]
    BEFORE_COMMAND_OPEN.with(|slot| {
        if let Some(f) = slot.take() {
            f();
        }
    });
    let file = open_regular(&dir.join(adlc_packs::command::running::FILE)).ok()?;
    #[cfg(test)]
    let metadata = file.metadata().ok()?;
    let mut bytes = Vec::new();
    file.take(LOG_READ_LIMIT + 1).read_to_end(&mut bytes).ok()?;
    #[cfg(test)]
    AFTER_COMMAND_CLOSE.with(|slot| {
        if let Some(f) = slot.take() {
            f(&metadata);
        }
    });
    (bytes.len() as u64 <= LOG_READ_LIMIT).then_some(bytes)
}

fn running_command(
    dir: &Path,
    running: &serde_json::Map<String, Value>,
    now: u64,
) -> Option<Value> {
    let text = running.get("command")?.as_str()?;
    let started = running.get("startedAt")?.as_u64()?;
    let deadline = running.get("deadlineAt")?.as_u64()?;
    // A command that waits for a heavy-check slot has not started, and its time limit has not
    // either (contract §7.2, "Heavy checks: slots").
    let waiting = running
        .get("waiting")
        .and_then(|waiting| Some((waiting["since"].as_u64()?, waiting["slots"].as_u64()?)));
    let (started, deadline) = match waiting {
        Some(_) => (now, now.saturating_add(deadline.saturating_sub(started))),
        None => (started, deadline),
    };
    let known = adlc_evidence::known_from_env();
    let known: Vec<_> = known.iter().map(|value| value.trim()).collect();
    let mut command = json!({
        "id": running.get("id"),
        "kind": running.get("kind"),
        "text": adlc_evidence::scrub(text, &known),
        "startedAt": started,
        "elapsedMs": now.saturating_sub(started),
        "deadlineAt": deadline,
        "leftMs": deadline.saturating_sub(now),
        "earlier": earlier_command(dir, text)
            .map(|(ms, exit)| json!({"ms": ms, "exit": exit})),
    });
    if let Some((since, slots)) = waiting {
        command["waiting"] = json!({
            "since": since,
            "waitedMs": now.saturating_sub(since),
            "slots": slots,
        });
    }
    if adlc_packs::command::is_cargo_command(text)
        && let Some(progress) = running
            .get("log")
            .and_then(Value::as_str)
            .and_then(|log| cargo_progress(dir, Path::new(log)))
    {
        command["progress"] = json!({
            "lastStarted": progress.last_started,
            "started": progress.started,
            "finished": progress.finished,
            "failed": progress.failed,
        });
    }
    Some(command)
}

fn read_bounded(path: &Path, limit: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    open_regular(path)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

fn earlier_command(dir: &Path, command: &str) -> Option<(u64, Value)> {
    let bytes = read_bounded(
        &dir.join(adlc_packs::command::running::TIMES_FILE),
        LOG_READ_LIMIT,
    )?;
    let times: serde_json::Map<String, Value> = serde_json::from_slice(&bytes).ok()?;
    let time = times.get(command)?;
    Some((time["ms"].as_u64()?, time["exit"].clone()))
}

/// How far a Cargo test command got, from its log in the run folder.
fn cargo_progress(dir: &Path, log: &Path) -> Option<adlc_packs::test_targets::CargoProgress> {
    use std::io::Read;
    if !log.starts_with(dir) || !std::fs::symlink_metadata(log).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    open_regular(log)
        .ok()?
        .take(LOG_READ_LIMIT)
        .read_to_end(&mut bytes)
        .ok()?;
    let mut progress = adlc_packs::test_targets::CargoProgress::default();
    for line in String::from_utf8_lossy(&bytes).lines() {
        progress.line(line);
    }
    Some(progress)
}

/// The marker of the running `done`, as [`Marker::begin`] wrote it. `None` when no marker
/// exists or it cannot be read.
pub(crate) fn marker(dir: &Path) -> Option<Value> {
    let bytes = std::fs::read(path(dir)).ok()?;
    let marker: Value = serde_json::from_slice(&bytes).ok()?;
    marker.is_object().then_some(marker)
}

/// Whether `done-running.json` exists in `dir`. Used beside a busy run lock to tell a long
/// `done` check (live or uncertain) apart from a short non-`done` lock holder.
pub(crate) fn has_active_marker(dir: &Path) -> bool {
    std::fs::symlink_metadata(path(dir)).is_ok()
}

/// Explain why the view fell back to uncertainty, without treating the marker as proof.
pub(crate) fn unavailable_hint(dir: &Path) -> &'static str {
    if cfg!(not(any(target_os = "linux", target_os = "macos"))) {
        return " This platform cannot verify a check in a separate process.";
    }
    match active_marker(dir).map(|(_, marker)| marker) {
        Some(marker) if marker["processStart"].as_u64().is_none() => {
            " The marker has no verifiable process-start metadata."
        }
        #[cfg(target_os = "linux")]
        Some(marker) if marker["socketRoot"].as_str().is_none() => {
            " The marker has no usable socket directory."
        }
        #[cfg(target_os = "macos")]
        Some(marker)
            if marker["loopbackPort"]
                .as_u64()
                .and_then(|p| u16::try_from(p).ok())
                .is_none_or(|p| p == 0) =>
        {
            " The marker has no usable loopback endpoint."
        }
        #[cfg(target_os = "linux")]
        Some(marker)
            if marker["pid"]
                .as_u64()
                .and_then(|pid| u32::try_from(pid).ok())
                .is_none_or(|pid| crate::done_liveness::owner_start(pid).is_none()) =>
        {
            " The process-start metadata is unavailable."
        }
        _ => " A separate process could not verify a live check.",
    }
}

/// The step of a proven live `done`. The caller found the run lock busy. A missing,
/// interrupted, legacy or unverifiable marker returns `None`.
pub(crate) fn running_step(dir: &Path) -> Option<String> {
    let (_, marker) = live_marker(dir)?;
    Some(marker["step"].as_str().unwrap_or_default().to_owned())
}

/// The file of the mutant that the running mutation check applied, from the mutation step's
/// restore journal. `None` when no mutant is applied.
pub(crate) fn applied_mutant(dir: &Path) -> Option<String> {
    let bytes = read_bounded(&dir.join("mutation/restore.json"), MARKER_READ_LIMIT)?;
    let journal: Value = serde_json::from_slice(&bytes).ok()?;
    journal["file"]
        .as_str()
        .filter(|file| !file.trim().is_empty())
        .map(str::to_owned)
}

/// The OpenChamber wait of a `next` reply while a `done` call runs (contract §8, "Harness read
/// tools"): a timer for the mutants left, else for 5 minutes. A wait only wakes this session.
pub(crate) fn openchamber_wait(check: &Value) -> String {
    let minutes = check["mutants"]["leftMs"]
        .as_u64()
        .map_or(5, |ms| ms.div_ceil(60_000).clamp(1, 1440));
    format!(
        " In OpenChamber, to wake this session when it ends, call the openchamber tool with action wait.start and parameters {{\"source\":\"timer\",\"args\":{{\"minutes\":{minutes}}}}}, then end your turn; do not poll."
    )
}

/// The nudge of a turn end while a `done` call for `step` runs. It never asks for `done` or a
/// commit. While a mutant is applied, it names the file and says that ADLC restores it.
pub(crate) fn nudge(step: &str, mutant: Option<&str>) -> String {
    let step = if step.is_empty() {
        String::new()
    } else {
        format!(" for step `{step}`")
    };
    let mut text = format!(
        "A done call{step} is still running. Wait for its reply, and do not start another done meanwhile. If the adlc_next tool replied that done is still running, call it with action done and the same fields to wait for that reply. If done runs in the background, end your turn: its return wakes you. To tell the owner what runs and how long it takes, call status: its runningCheck names the command, its elapsed time and the time left."
    );
    if let Some(file) = mutant {
        text.push_str(&format!(
            " The uncommitted change in `{file}` is ADLC's own mutant, and the running done call restores it. Do not commit, stash, revert or push it, even when another hook asks you to commit."
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if ready() {
                return;
            }
            assert!(std::time::Instant::now() < deadline, "{what} after 5 s");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn dir(label: &str) -> crate::testutil::Scratch {
        crate::testutil::temp_dir(&format!("done-running-{label}"))
    }

    #[cfg(unix)]
    #[allow(unsafe_code)] // The test owns the fresh process group it terminates.
    fn kill_test_group(pid: u32) {
        if let Ok(pid) = i32::try_from(pid) {
            // SAFETY: the child was started as the leader of this fresh process group.
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[allow(unsafe_code)] // The fixture owns the listener passed as standard input.
    fn inherited_echo(dir: &Path) {
        use std::io::{Read, Write};
        use std::os::fd::FromRawFd;
        // SAFETY: the parent passed a unique listener descriptor as the child's stdin.
        #[cfg(target_os = "linux")]
        let listener = unsafe { std::os::unix::net::UnixListener::from_raw_fd(0) };
        #[cfg(target_os = "macos")]
        // SAFETY: the parent passed a unique TCP listener as stdin.
        let listener = unsafe { std::net::TcpListener::from_raw_fd(0) };
        while !dir.join("inherited-serve").exists() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut echoed = 0u64;
        #[cfg(target_os = "macos")]
        let wrong_signature = crate::done_liveness::wrong_socket_signer();
        loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let mut request = [0u8; 64];
                    if stream.read_exact(&mut request).is_err() {
                        continue;
                    }
                    #[cfg(target_os = "linux")]
                    let reply = request.to_vec();
                    #[cfg(target_os = "macos")]
                    let reply = if echoed == 0 {
                        request.to_vec()
                    } else {
                        wrong_signature(&request)
                    };
                    if stream.write_all(&reply).is_ok() {
                        echoed += 1;
                        std::fs::write(dir.join("inherited-echoed"), echoed.to_string()).unwrap();
                        stream.set_nonblocking(true).unwrap();
                        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
                        while std::time::Instant::now() < until {
                            match stream.read(&mut [0u8; 1]) {
                                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                                    std::thread::sleep(std::time::Duration::from_millis(5))
                                }
                                _ => break,
                            }
                        }
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(10))
                }
                Err(error) => panic!("inherited listener: {error}"),
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(unsafe_code)] // The fixture queries its own listener through libproc.
    fn listener_queue(fd: std::os::fd::RawFd) -> (i16, i16) {
        // Darwin's socket_fdinfo has these fields at offsets 194 and 198 in its
        // stable libproc ABI (sys/proc_info.h). Keep the full buffer for copyout.
        #[repr(C)]
        struct SocketInfo {
            prefix: [u8; 194],
            length: i16,
            incomplete: i16,
            limit: i16,
            suffix: [u8; 592],
        }
        let mut info = SocketInfo {
            prefix: [0; 194],
            length: 0,
            incomplete: 0,
            limit: 0,
            suffix: [0; 592],
        };
        let size = std::mem::size_of_val(&info);
        // SAFETY: info is writable for size bytes; fd belongs to this process.
        let n = unsafe {
            libc::proc_pidfdinfo(
                std::process::id() as i32,
                fd,
                3,
                (&mut info as *mut SocketInfo).cast(),
                size as i32,
            )
        };
        assert_eq!(n, size as i32, "could not inspect the listener queue");
        (info.length, info.limit)
    }

    #[cfg(target_os = "macos")]
    #[allow(unsafe_code)] // The fixture owns the listener passed as standard input.
    fn inherited_loopback(dir: &Path) {
        use std::os::fd::FromRawFd;
        // SAFETY: the process was started with a single inherited TcpListener on fd 0.
        let listener = unsafe { std::net::TcpListener::from_raw_fd(0) };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while std::time::Instant::now() < deadline && !dir.join("inherited-drain").exists() {
            let (length, limit) = listener_queue(0);
            if limit > 0 && length >= limit && !dir.join("inherited-full").exists() {
                adlc_evidence::write_atomic(
                    &dir.join("inherited-full"),
                    format!("{length}/{limit}").as_bytes(),
                )
                .unwrap();
            }
            if dir.join("inherited-check").exists() && !dir.join("inherited-checked").exists() {
                adlc_evidence::write_atomic(
                    &dir.join("inherited-checked"),
                    format!("{length}/{limit}").as_bytes(),
                )
                .unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        while std::time::Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    use std::io::Write;
                    stream.write_all(&[0x5a]).unwrap();
                    std::fs::write(dir.join("inherited-accepted"), "yes").unwrap();
                    break;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(10))
                }
                Err(error) => panic!("inherited loopback: {error}"),
            }
        }
        while std::time::Instant::now() < deadline && !dir.join("inherited-close").exists() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        drop(listener);
        std::fs::write(dir.join("inherited-closed"), "yes").unwrap();
    }

    #[cfg(target_os = "macos")]
    #[allow(unsafe_code)] // Only the test changes the backlog of its own listener.
    fn short_backlog(listener: &std::net::TcpListener) {
        use std::os::fd::AsRawFd;
        // SAFETY: the listener keeps this valid TCP socket descriptor open for listen.
        assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 1) }, 0);
    }

    #[cfg(target_os = "macos")]
    fn assert_done_without_endpoint(label: &str) {
        let top = crate::testutil::temp_repo(label);
        let engine = crate::engine::Engine::new(top.to_path_buf(), crate::steps::stubs());
        let ask = |request: Value| engine.handle(&request);
        let started = ask(json!({"op":"start","session":"s-1","request":"Add a note"}));
        let run = started["run"].as_str().expect("run");
        let repo = crate::git::discover(&top).unwrap();
        let run_dir = crate::state::run_dir(&repo.common_dir, run);
        let notes = top
            .join(".adlc/changes")
            .join(crate::state::folder_in_dir(&run_dir, run));
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::write(notes.join("stub-one.md"), "done\n").unwrap();
        let reply = ask(json!({"op":"done","session":"s-1"}));
        assert_eq!(reply["step"], "stub-two", "{reply}");
    }

    #[cfg(target_os = "macos")]
    fn loopback_addr(marker: &Value) -> std::net::SocketAddr {
        let port = u16::try_from(marker["loopbackPort"].as_u64().expect("loopback port")).unwrap();
        std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, port).into()
    }

    #[test]
    fn the_marker_lives_as_long_as_its_guard() {
        const CHILD_DIR: &str = "ADLC_TEST_DONE_LIVENESS_DIR";
        const PROBE_DIR: &str = "ADLC_TEST_DONE_LIVENESS_PROBE";
        const INHERITED: &str = "ADLC_TEST_DONE_INHERITED";
        const TEST: &str = "done_running::tests::the_marker_lives_as_long_as_its_guard";
        const LIMITS_VAR: &str = "ADLC_NEXT_TEST_LIMITS";
        const LIVE_LIMITS: &str = "liveness-probe=60000,liveness-start=60000,liveness-stop=60000";
        #[cfg(target_os = "linux")]
        if let Some(dir) = std::env::var_os("ADLC_TEST_DONE_CRASH_ORIGIN_DIR") {
            let dir = PathBuf::from(dir);
            let _lock = crate::state::lock(&dir).unwrap();
            let _marker = Marker::begin(&dir, "s-1", Some("build"));
            panic!("the synthetic origin crash did not occur");
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(dir) = std::env::var_os("ADLC_TEST_DONE_INHERITED_ECHO") {
            inherited_echo(Path::new(&dir));
            return;
        }
        if let Some(dir) = std::env::var_os(INHERITED) {
            #[cfg(target_os = "macos")]
            inherited_loopback(Path::new(&dir));
            #[cfg(not(target_os = "macos"))]
            {
                let _ = dir;
                std::thread::sleep(std::time::Duration::from_secs(60));
            }
            return;
        }
        if let Some(dir) = std::env::var_os(PROBE_DIR) {
            let dir = PathBuf::from(dir);
            let step = running_step(&dir).unwrap_or_default();
            std::fs::write(dir.join("probe-result"), step).unwrap();
            let busy = lock_busy(&dir);
            std::fs::write(
                dir.join("probe-lock-busy"),
                if busy { "busy" } else { "free" },
            )
            .unwrap();
            return;
        }
        if let Some(dir) = std::env::var_os(CHILD_DIR) {
            let dir = PathBuf::from(dir);
            let _lock = crate::state::lock(&dir).unwrap();
            let marker = Marker::begin_at(&dir, "s-1", Some("build"), 0);
            #[cfg(target_os = "macos")]
            short_backlog(marker.liveness.as_ref().unwrap().listener.as_ref().unwrap());
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            let mut inherited = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--nocapture"])
                .env(INHERITED, dir.as_os_str())
                .stdin(std::process::Stdio::from(std::os::fd::OwnedFd::from(
                    marker
                        .liveness
                        .as_ref()
                        .unwrap()
                        .listener
                        .as_ref()
                        .unwrap()
                        .try_clone()
                        .unwrap(),
                )))
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            assert_eq!(running_step(&dir).as_deref(), Some("build"));
            let _marker = marker;
            std::fs::write(dir.join("child-ready"), "ready").unwrap();
            loop {
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                if inherited.try_wait().unwrap().is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
        // The liveness limits are 250 ms, and a busy machine can pass them. Run the checks in
        // a process with limits that no answer reaches. Each process that it starts inherits them.
        if std::env::var(LIMITS_VAR).as_deref() != Ok(LIVE_LIMITS) {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--nocapture"])
                .env(LIMITS_VAR, LIVE_LIMITS)
                .status()
                .unwrap();
            assert!(status.success(), "the liveness checks failed: {status}");
            return;
        }
        #[cfg(target_os = "linux")]
        {
            crate::done_liveness::with_socket_roots(vec![], || {
                let fixture = dir("no-socket-root");
                let mut marker = Marker::begin(&fixture, "s-1", Some("build"));
                assert!(
                    active_marker(&fixture)
                        .unwrap()
                        .1
                        .get("socketRoot")
                        .is_none()
                );
                assert_eq!(running_step(&fixture).as_deref(), Some("build"));
                assert!(unavailable_hint(&fixture).contains("socket directory"));
                let probe = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", TEST, "--nocapture"])
                    .env(PROBE_DIR, fixture.as_os_str())
                    .status()
                    .unwrap();
                assert!(probe.success());
                assert_eq!(
                    std::fs::read_to_string(fixture.join("probe-result")).unwrap(),
                    ""
                );
                marker.complete();
            });
            let fixture = dir("socket-availability");
            let mut marker = Marker::begin(&fixture, "s-1", Some("build"));
            let available = active_marker(&fixture)
                .unwrap()
                .1
                .get("socketRoot")
                .is_some();
            marker.complete();
            drop(marker);
            if !available {
                adlc_conformance::test_env::skip(
                    TEST,
                    "a Unix socket endpoint and process-start metadata",
                    "provide /proc and a writable short XDG_RUNTIME_DIR or /tmp",
                );
                return;
            }
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            // Keep the process that called listen alive, but give the actual response to a
            // different process. Linux SO_PEERCRED alone would accept this echo.
            // Another process can take the freed loopback port before the test binds it again.
            // When that happens, the test starts again with a new marker.
            const REBIND_ATTEMPTS: u32 = 20;
            let mut attempts = 0;
            let (echo, _lock, bytes, live, listener) = loop {
                attempts += 1;
                let echo = dir("inherited-echo");
                let lock = crate::state::lock(&echo).unwrap();
                let marker = Marker::begin(&echo, "s-1", Some("build"));
                let (bytes, body) = active_marker(&echo).unwrap();
                #[cfg(target_os = "linux")]
                let live = crate::done_liveness::socket_path(&body);
                #[cfg(target_os = "macos")]
                let live = loopback_addr(&body);
                drop(marker);
                #[cfg(target_os = "linux")]
                std::fs::create_dir(live.parent().unwrap()).unwrap();
                #[cfg(target_os = "linux")]
                let bound = std::os::unix::net::UnixListener::bind(&live);
                // Reuse the very same port while the old marker and original PID still exist.
                #[cfg(target_os = "macos")]
                let bound = std::net::TcpListener::bind(live);
                match bound {
                    Ok(listener) => break (echo, lock, bytes, live, listener),
                    Err(error)
                        if cfg!(target_os = "macos")
                            && error.kind() == io::ErrorKind::AddrInUse
                            && attempts < REBIND_ATTEMPTS => {}
                    Err(error) => {
                        panic!("could not bind {live:?} again after {attempts} attempt(s): {error}")
                    }
                }
            };
            std::fs::write(path(&echo), bytes).unwrap();
            struct Inheritor(std::process::Child);
            impl Drop for Inheritor {
                fn drop(&mut self) {
                    let _ = self.0.kill();
                    let _ = self.0.wait();
                }
            }
            let inheritor = Inheritor(
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", TEST, "--nocapture"])
                    .env("ADLC_TEST_DONE_INHERITED_ECHO", echo.as_os_str())
                    .stdin(std::process::Stdio::from(std::os::fd::OwnedFd::from(
                        listener,
                    )))
                    .spawn()
                    .unwrap(),
            );
            std::fs::write(echo.join("inherited-serve"), "yes").unwrap();
            // Prove the other process really accepts and echoes on the inherited listener.
            {
                use std::io::{Read, Write};
                #[cfg(target_os = "linux")]
                let mut stream = std::os::unix::net::UnixStream::connect(&live).unwrap();
                #[cfg(target_os = "macos")]
                let mut stream =
                    std::net::TcpStream::connect_timeout(&live, std::time::Duration::from_secs(2))
                        .unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let challenge = crate::forward::random().unwrap();
                stream.write_all(&challenge).unwrap();
                stream.write_all(&challenge).unwrap();
                let mut response = [0u8; 64];
                stream.read_exact(&mut response).unwrap();
                assert_eq!(&response[..32], &challenge);
                assert_eq!(&response[32..], &challenge);
            }
            let mut probe = std::process::Command::new(std::env::current_exe().unwrap());
            probe
                .args(["--exact", TEST, "--nocapture"])
                .env(PROBE_DIR, echo.as_os_str());
            #[cfg(target_os = "macos")]
            probe.env(
                "ADLC_TEST_DONE_SIGNATURE_RECEIVED",
                echo.join("signature-received"),
            );
            let result = probe.status();
            {
                let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
                while std::fs::read_to_string(echo.join("inherited-echoed"))
                    .ok()
                    .as_deref()
                    != Some("2")
                    && std::time::Instant::now() < until
                {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            drop(inheritor);
            #[cfg(target_os = "linux")]
            {
                std::fs::remove_file(&live).unwrap();
                std::fs::remove_dir(live.parent().unwrap()).unwrap();
            }
            assert!(result.unwrap().success());
            #[cfg(target_os = "macos")]
            assert!(
                echo.join("signature-received").exists(),
                "the child signature did not reach the verifier"
            );
            assert!(
                echo.join("inherited-echoed").exists(),
                "the inherited listener never sent a reply"
            );
            assert_eq!(
                std::fs::read_to_string(echo.join("inherited-echoed")).unwrap(),
                "2",
                "the probe did not receive the inherited child's response"
            );
            assert_eq!(
                std::fs::read_to_string(echo.join("probe-result")).unwrap(),
                ""
            );
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::ffi::OsStrExt;
            use std::os::unix::fs::DirBuilderExt;
            let name = adlc_evidence::lower_hex(&crate::forward::random().unwrap());
            let candidates = std::env::var_os("XDG_RUNTIME_DIR")
                .map(PathBuf::from)
                .into_iter()
                .chain([
                    // scratch: allow: short socket root required by sun_path limit and removed by the test.
                    std::env::temp_dir(),
                    PathBuf::from("/var/tmp"),
                    PathBuf::from("/tmp"),
                ]);
            let root = candidates
                .filter_map(|candidate| candidate.canonicalize().ok())
                .map(|candidate| candidate.join(format!("dt-{}", &name[..8])))
                .find(|candidate| {
                    // Leave space for the actual 32-digit endpoint component and NUL.
                    candidate.as_os_str().as_bytes().len() + 1 + "adlc-live-".len() + 32 + 2 < 104
                        && std::fs::DirBuilder::new()
                            .mode(0o700)
                            .create(candidate)
                            .is_ok()
                });
            let root = root.and_then(|root| {
                let probe = root.join("socket-probe");
                if let Ok(listener) = std::os::unix::net::UnixListener::bind(&probe) {
                    drop(listener);
                    std::fs::remove_file(probe).unwrap();
                    Some(root)
                } else {
                    std::fs::remove_dir(root).unwrap();
                    None
                }
            });
            if let Some(root) = root {
                let missing = root.join("a-missing-synthetic-runtime");
                let long = root.join("long-runtime".repeat(10));
                std::fs::create_dir(&long).unwrap();
                crate::done_liveness::with_socket_roots(
                    vec![missing, long.clone(), root.clone()],
                    || {
                        let fixture = dir("runtime-root-fallback");
                        let mut marker = Marker::begin(&fixture, "s-1", Some("build"));
                        let body = active_marker(&fixture).unwrap().1;
                        assert_eq!(body["socketRoot"], json!(root));
                        assert_eq!(running_step(&fixture).as_deref(), Some("build"));
                        marker.complete();
                    },
                );
                std::fs::remove_dir(long).unwrap();
                std::fs::remove_dir(&root).unwrap();
            } else {
                adlc_conformance::test_env::skip(
                    "runtime root fallback",
                    "a writable short nested socket root",
                    "provide a writable short XDG_RUNTIME_DIR or /tmp",
                );
            }
        }
        #[cfg(target_os = "macos")]
        crate::done_liveness::without_liveness_random(|| {
            let fixture = dir("random-source-unavailable");
            let mut marker = Marker::begin(&fixture, "s-1", Some("build"));
            let body = active_marker(&fixture).unwrap().1;
            assert!(body.get("loopbackPort").is_none());
            assert!(
                running_step(&fixture).is_none(),
                "untrusted fallback identity proved live"
            );
            marker.complete();
            assert_done_without_endpoint("random-source-unavailable-done");
        });
        #[cfg(target_os = "macos")]
        crate::done_liveness::without_loopback(|| {
            let fixture = dir("loopback-denied");
            let mut marker = Marker::begin(&fixture, "s-1", Some("build"));
            let body = active_marker(&fixture).unwrap().1;
            assert!(body.get("loopbackPort").is_none());
            assert!(body.get("socketKey").is_none());
            assert_eq!(running_step(&fixture).as_deref(), Some("build"));
            assert!(unavailable_hint(&fixture).contains("loopback endpoint"));
            let probe = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--nocapture"])
                .env(PROBE_DIR, fixture.as_os_str())
                .status()
                .unwrap();
            assert!(probe.success());
            assert_eq!(
                std::fs::read_to_string(fixture.join("probe-result")).unwrap(),
                ""
            );
            marker.complete();

            assert_done_without_endpoint("loopback-denied-done");
        });
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let missing_after = dir("process-start-disappears");
            let mut marker = Marker::begin(&missing_after, "s-1", Some("build"));
            crate::done_liveness::without_process_start(|| {
                assert_eq!(running_step(&missing_after).as_deref(), Some("build"));
            });
            marker.complete();
        }
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::ffi::OsStrExt;
            use std::os::unix::fs::DirBuilderExt;
            let fixture = dir("legacy-socket-artifacts");
            let id = adlc_evidence::lower_hex(&crate::forward::random().unwrap());
            let roots = std::env::var_os("XDG_RUNTIME_DIR")
                .map(PathBuf::from)
                .into_iter()
                .chain([
                    // scratch: allow: short socket root required by sun_path limit and removed by the test.
                    std::env::temp_dir(),
                    PathBuf::from("/var/tmp"),
                    PathBuf::from("/tmp"),
                ]);
            let (root, artifacts) = roots
                .filter_map(|root| root.canonicalize().ok())
                .find_map(|root| {
                    let artifacts = root.join(format!("adlc-live-{}", &id[..32]));
                    if artifacts.join("s").as_os_str().as_bytes().len() < 104
                        && std::fs::DirBuilder::new()
                            .mode(0o700)
                            .create(&artifacts)
                            .is_ok()
                    {
                        Some((root, artifacts))
                    } else {
                        None
                    }
                })
                .expect("short writable root for the legacy socket fixture");
            let socket_path = artifacts.join("s");
            let listener = std::os::unix::net::UnixListener::bind(&socket_path).unwrap();
            let origin = artifacts.join("origin");
            std::fs::write(&origin, "leave legacy origin alone").unwrap();
            let cleanup = fixture.join("done-liveness-cleanup");
            std::fs::create_dir(&cleanup).unwrap();
            let pending = cleanup.join("old.json");
            std::fs::write(&pending, "leave legacy cleanup record alone").unwrap();
            let _lock = crate::state::lock(&fixture).unwrap();
            let old = json!({"session":"s-1", "step":"build", "pid":std::process::id(),
                "startedAt":1, "livenessId":id, "processStart":1, "socketRoot":root});
            std::fs::write(path(&fixture), old.to_string()).unwrap();
            assert!(running_step(&fixture).is_none());
            let mut replacement = Marker::retry(&fixture, "s-1", Some("build")).unwrap();
            assert_eq!(running_step(&fixture).as_deref(), Some("build"));
            assert_eq!(
                std::fs::read_to_string(&origin).unwrap(),
                "leave legacy origin alone"
            );
            assert_eq!(
                std::fs::read_to_string(pending).unwrap(),
                "leave legacy cleanup record alone"
            );
            assert!(
                std::os::unix::net::UnixStream::connect(&socket_path).is_ok(),
                "retry removed the legacy listener"
            );
            replacement.complete();
            drop(replacement);
            drop(listener);
            std::fs::remove_file(socket_path).unwrap();
            std::fs::remove_file(origin).unwrap();
            std::fs::remove_dir(artifacts).unwrap();
        }
        for (name, start, expected) in [
            ("no-start", None, "process-start metadata"),
            (
                "no-root",
                Some(1),
                if cfg!(target_os = "macos") {
                    "loopback endpoint"
                } else {
                    "socket directory"
                },
            ),
        ] {
            let top = crate::testutil::temp_repo(name);
            let engine = crate::engine::Engine::new(top.to_path_buf(), crate::steps::stubs());
            let ask = |request: Value| engine.handle(&request);
            let started = ask(json!({"op":"start","session":"s-1","request":"Add a note"}));
            let run = started["run"].as_str().expect("run");
            let repo = crate::git::discover(&top).unwrap();
            let run_dir = crate::state::run_dir(&repo.common_dir, run);
            let mut marker = json!({"session":"s-1", "step":"stub-one", "pid":std::process::id(),
                "startedAt":1, "livenessId":adlc_evidence::lower_hex(&crate::forward::random().unwrap())});
            if let Some(start) = start {
                marker["processStart"] = json!(start);
            }
            std::fs::write(path(&run_dir), marker.to_string()).unwrap();
            let _lock = crate::state::lock(&run_dir).unwrap();
            for op in ["status", "status-snapshot", "next", "next-snapshot"] {
                let reply = ask(json!({"op":op,"session":"s-1"}));
                let expected = if cfg!(any(target_os = "linux", target_os = "macos")) {
                    expected
                } else {
                    "platform"
                };
                assert!(
                    reply["instruction"].as_str().unwrap().contains(expected),
                    "{name} {op}: {reply}"
                );
                assert!(reply.get("runningCheck").is_none(), "{name} {op}: {reply}");
            }
        }
        #[cfg(target_os = "linux")]
        for failure in ["before", "write-failure"] {
            let crashed = dir(failure);
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--nocapture"])
                .env("ADLC_TEST_DONE_CRASH_ORIGIN_DIR", crashed.as_os_str())
                .env("ADLC_TEST_DONE_CRASH_ORIGIN", failure)
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(17));
            let pending = crashed.join("done-liveness-cleanup");
            let records = std::fs::read_dir(&pending)
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert_eq!(
                records.len(),
                1,
                "the cleanup identity was not durable before the socket"
            );
            let candidate: Value =
                serde_json::from_slice(&std::fs::read(records[0].path()).unwrap()).unwrap();
            let live = crate::done_liveness::socket_path(&candidate);
            let origin = live.parent().unwrap().join("origin");
            assert!(live.exists());
            assert_eq!(origin.is_dir(), failure == "write-failure");
            let _lock = crate::state::lock(&crashed).unwrap();
            for malformed in [false, true] {
                if malformed {
                    if origin.is_dir() {
                        std::fs::remove_dir(&origin).unwrap();
                    }
                    std::fs::write(&origin, "damaged").unwrap();
                }
                clear_stale(&crashed).unwrap();
                assert!(live.exists(), "unverified endpoint was removed");
                assert!(
                    records[0].path().exists(),
                    "unresolved cleanup identity was discarded"
                );
            }
            let bad_pending = pending.join("corrupt.json");
            std::fs::write(&bad_pending, "{").unwrap();
            clear_stale(&crashed).unwrap();
            assert!(
                bad_pending.exists(),
                "corrupt cleanup metadata was discarded"
            );
            assert!(
                live.exists(),
                "corrupt cleanup metadata removed an endpoint"
            );
            std::fs::remove_file(bad_pending).unwrap();
            // A full queue refuses a new identity instead of evicting unresolved work.
            for n in 0..63 {
                std::fs::write(pending.join(format!("unknown-{n}")), "?").unwrap();
            }
            let mut another = candidate.clone();
            another["livenessId"] =
                json!(adlc_evidence::lower_hex(&crate::forward::random().unwrap()));
            assert!(crate::done_liveness::retain_cleanup(&crashed, &another).is_err());
            assert!(records[0].path().exists());
            for n in 0..63 {
                std::fs::remove_file(pending.join(format!("unknown-{n}"))).unwrap();
            }
            let mut next = Marker::begin(&crashed, "s-1", Some("build"));
            next.complete();
            drop(next);
            clear_stale(&crashed).unwrap();
            assert!(
                records[0].path().exists(),
                "a new call discarded the unresolved cleanup"
            );
            // The synthetic fixture owns these files; normal recovery must leave them alone.
            std::fs::remove_file(origin).unwrap();
            std::fs::remove_file(&live).unwrap();
            std::fs::remove_dir(live.parent().unwrap()).unwrap();
        }
        crate::done_liveness::without_process_start(|| {
            let no_process_start = dir("no-process-start");
            let mut marker = Marker::begin(&no_process_start, "s-1", Some("build"));
            assert!(
                active_marker(&no_process_start)
                    .unwrap()
                    .1
                    .get("processStart")
                    .is_none()
            );
            assert_eq!(running_step(&no_process_start).as_deref(), Some("build"));
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            assert!(unavailable_hint(&no_process_start).contains("process-start"));
            marker.complete();
        });
        for (name, unwind, complete) in [
            ("normal", false, true),
            ("unfinished", false, false),
            ("unwind", true, true),
        ] {
            let dir = dir(name);
            assert_eq!(running_step(&dir), None, "{name}");
            let result = std::panic::catch_unwind(|| {
                let mut marker = Marker::begin(&dir, "s-1", Some("mutation"));
                assert_eq!(running_step(&dir).as_deref(), Some("mutation"), "{name}");
                if complete {
                    marker.complete();
                }
                if unwind {
                    panic!("test interruption");
                }
            });
            assert_eq!(result.is_err(), unwind, "{name}");
            if unwind || !complete {
                assert!(
                    path(&dir).exists(),
                    "{name}: the interrupted marker was lost"
                );
                assert_eq!(
                    running_step(&dir),
                    None,
                    "{name}: the old marker still proves life"
                );
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                if unwind {
                    // The process and marker are still present. A foreign reader cannot rely
                    // on our local registry and must not get proof from the old responder.
                    let probe = std::process::Command::new(std::env::current_exe().unwrap())
                        .args(["--exact", TEST, "--nocapture"])
                        .env(PROBE_DIR, dir.as_os_str())
                        .status()
                        .unwrap();
                    assert!(probe.success());
                    assert_eq!(
                        std::fs::read_to_string(dir.join("probe-result")).unwrap(),
                        ""
                    );
                }
                assert_eq!(
                    interrupted(&dir).unwrap().unwrap()["step"],
                    "mutation",
                    "{name}"
                );
                clear_stale(&dir).unwrap();
                assert!(interrupted(&dir).unwrap().is_some(), "{name}");
            } else {
                assert!(interrupted(&dir).unwrap().is_none(), "{name}");
            }
            assert_eq!(running_step(&dir), None, "{name}");
        }
        let id = format!(
            "{}-{}-{}-{}-{}",
            "a".repeat(8),
            "b".repeat(4),
            "c".repeat(4),
            "d".repeat(4),
            "e".repeat(12)
        );
        for (name, supplied, expected) in [
            ("valid", Some(id.as_str()), Some(id.as_str())),
            ("missing", None, None),
            ("invalid", Some("not-a-call-id"), None),
        ] {
            let dir = dir(name);
            let value = supplied.map(|text| json!(text));
            let _marker =
                Marker::begin_call(&dir, "s-1", Some("build"), call_id(value.as_ref()), None)
                    .unwrap();
            let check = running_check(&dir, 0).unwrap();
            assert_eq!(
                check.get("callId").and_then(Value::as_str),
                expected,
                "{name}"
            );
        }
        let retry_dir = dir("retry-call");
        drop(Marker::begin(&retry_dir, "s-1", Some("build")));
        let mut marker =
            Marker::retry_call(&retry_dir, "s-1", Some("build"), Some(&id), None).unwrap();
        assert_eq!(running_check(&retry_dir, 0).unwrap()["callId"], id);
        marker.complete();
        drop(marker);

        // A legacy or malformed marker cannot borrow another call's live lock.
        let unverifiable = dir("unverifiable");
        let mut marker =
            Marker::begin_call(&unverifiable, "s-1", Some("build"), Some(&id), Some(0)).unwrap();
        let valid = std::fs::read(path(&unverifiable)).unwrap();
        let mut forged_pid: Value = serde_json::from_slice(&valid).unwrap();
        forged_pid["pid"] = json!(std::process::id().saturating_add(1));
        for (name, body) in [
            (
                "legacy",
                json!({"session":"s-1","step":"build","pid":std::process::id(),"startedAt":1}),
            ),
            (
                "bad-id",
                json!({"session":"s-1","step":"build","pid":std::process::id(),"startedAt":1,"livenessId":"bad"}),
            ),
            (
                "other-id",
                json!({"session":"s-1","step":"build","pid":std::process::id(),"startedAt":1,"livenessId":"0".repeat(64)}),
            ),
            (
                "bad-step",
                json!({"session":"s-1","step":17,"pid":std::process::id(),"startedAt":1,"livenessId":"0".repeat(64)}),
            ),
            ("forged-pid", forged_pid),
        ] {
            std::fs::write(path(&unverifiable), body.to_string()).unwrap();
            assert_eq!(running_step(&unverifiable), None, "{name}");
            assert!(running_check(&unverifiable, 0).is_none(), "{name}");
        }
        for (field, value) in [
            ("session", json!("s-2")),
            ("step", json!("review")),
            ("stepIndex", json!(1)),
            ("processStart", json!(0)),
            ("loopbackPort", json!(0)),
            ("startedAt", json!(1)),
            ("callId", json!("different")),
        ] {
            let mut changed: Value = serde_json::from_slice(&valid).unwrap();
            changed[field] = value;
            std::fs::write(path(&unverifiable), changed.to_string()).unwrap();
            assert_eq!(running_step(&unverifiable), None, "{field}");
            assert!(running_check(&unverifiable, 0).is_none(), "{field}");
        }
        #[cfg(target_os = "linux")]
        {
            let mut linked_marker: Value = serde_json::from_slice(&valid).unwrap();
            let real_socket = crate::done_liveness::socket_path(&linked_marker);
            let fake_id = adlc_evidence::lower_hex(&crate::forward::random().unwrap());
            let mut fake_marker = linked_marker.clone();
            fake_marker["livenessId"] = json!(fake_id);
            let fake_socket = crate::done_liveness::socket_path(&fake_marker);
            std::fs::create_dir(fake_socket.parent().unwrap()).unwrap();
            std::fs::hard_link(&real_socket, &fake_socket).unwrap();
            linked_marker["livenessId"] = json!(fake_id);
            linked_marker["pid"] = json!(std::process::id().saturating_add(1));
            std::fs::write(path(&unverifiable), linked_marker.to_string()).unwrap();
            assert_eq!(running_step(&unverifiable), None);
            std::fs::remove_file(&fake_socket).unwrap();
            std::thread::scope(|scope| {
                let (arrived_tx, arrived_rx) = std::sync::mpsc::channel();
                let (resume_tx, resume_rx) = std::sync::mpsc::channel();
                let dir = unverifiable.to_path_buf();
                let worker = scope.spawn(move || {
                    AFTER_LIVE_MARKER_READ.with(|slot| {
                        *slot.borrow_mut() = Some(Box::new(move || {
                            arrived_tx.send(()).unwrap();
                            resume_rx.recv().unwrap();
                        }))
                    });
                    running_step(&dir)
                });
                arrived_rx
                    .recv_timeout(std::time::Duration::from_secs(20))
                    .unwrap();
                std::fs::rename(&real_socket, &fake_socket).unwrap();
                resume_tx.send(()).unwrap();
                assert_eq!(worker.join().unwrap(), None);
                std::fs::rename(&fake_socket, &real_socket).unwrap();
            });
            std::fs::remove_dir(fake_socket.parent().unwrap()).unwrap();
        }
        std::fs::write(path(&unverifiable), &valid).unwrap();
        assert_eq!(running_step(&unverifiable).as_deref(), Some("build"));
        let copied = dir("copied-marker");
        std::fs::write(path(&copied), &valid).unwrap();
        assert_eq!(
            running_step(&copied),
            None,
            "a marker copied to another run"
        );
        crate::done_liveness::while_registry_busy(|| {
            assert_eq!(running_step(&unverifiable), None);
        });
        assert_eq!(running_step(&unverifiable).as_deref(), Some("build"));
        let probe = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env(PROBE_DIR, unverifiable.as_os_str())
            .status()
            .unwrap();
        assert!(probe.success());
        assert_eq!(
            std::fs::read_to_string(unverifiable.join("probe-result")).unwrap(),
            if cfg!(any(target_os = "linux", target_os = "macos")) {
                "build"
            } else {
                ""
            }
        );
        // An answer after the probe limit is no proof.
        let late = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env(PROBE_DIR, unverifiable.as_os_str())
            .env(LIMITS_VAR, "liveness-probe=0")
            .status()
            .unwrap();
        assert!(late.success());
        assert_eq!(
            std::fs::read_to_string(unverifiable.join("probe-result")).unwrap(),
            "",
            "a late answer proved life"
        );
        marker.complete();
        drop(marker);

        let released = dir("released");
        let mut marker = Marker::begin(&released, "s-1", Some("build"));
        #[cfg(target_os = "linux")]
        let live = crate::done_liveness::socket_path(&active_marker(&released).unwrap().1);
        #[cfg(target_os = "macos")]
        let live = loopback_addr(&active_marker(&released).unwrap().1);
        marker.complete();
        drop(marker);
        assert!(!path(&released).exists());
        #[cfg(target_os = "linux")]
        assert!(
            !live.exists(),
            "the socket was not removed before guard drop returned"
        );
        #[cfg(target_os = "macos")]
        {
            wait_until("the released marker listener must stop", || {
                matches!(
                    std::net::TcpStream::connect_timeout(
                        &live,
                        std::time::Duration::from_millis(100)
                    ),
                    Err(error) if error.kind() == io::ErrorKind::ConnectionRefused
                )
            });
            assert_eq!(
                std::net::TcpStream::connect_timeout(&live, std::time::Duration::from_millis(100))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::ConnectionRefused,
                "normal guard drop left a listener"
            );
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let linked = dir("liveness-link");
            let mut marker = Marker::begin(&linked, "s-1", Some("build"));
            let (_, body) = active_marker(&linked).unwrap();
            #[cfg(target_os = "linux")]
            let live = crate::done_liveness::socket_path(&body);
            #[cfg(target_os = "macos")]
            let live = loopback_addr(&body);
            let liveness = marker.liveness.as_ref().unwrap();
            #[cfg(target_os = "macos")]
            liveness.hold_idle_clients(true);
            let idle = (0..8)
                .map(|_| {
                    #[cfg(target_os = "linux")]
                    {
                        std::os::unix::net::UnixStream::connect(&live).unwrap()
                    }
                    #[cfg(target_os = "macos")]
                    {
                        std::net::TcpStream::connect_timeout(
                            &live,
                            std::time::Duration::from_secs(2),
                        )
                        .unwrap()
                    }
                })
                .collect::<Vec<_>>();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while liveness.socket_counts().0 != 8 {
                assert!(
                    std::time::Instant::now() < until,
                    "idle clients were not accepted"
                );
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            liveness
                .challenge_socket()
                .expect("eight idle clients blocked another probe");
            assert!(
                liveness.socket_counts().1 > 0,
                "the test never exercised eviction"
            );
            #[cfg(target_os = "macos")]
            liveness.hold_idle_clients(false);
            drop(idle);
            #[cfg(target_os = "linux")]
            {
                let saved = live.with_file_name("saved");
                let outside = linked.join("outside");
                std::fs::write(&outside, "keep").unwrap();
                std::fs::rename(&live, &saved).unwrap();
                std::os::unix::fs::symlink(&outside, &live).unwrap();
                assert_eq!(running_step(&linked), None);
                assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
                std::fs::remove_file(&live).unwrap();
                let stalled = std::os::unix::net::UnixListener::bind(&live).unwrap();
                let started = std::time::Instant::now();
                // The replacement inode must not be accepted even by the local fast path.
                assert_eq!(running_step(&linked), None, "a peer that never answers");
                assert!(
                    started.elapsed() < std::time::Duration::from_secs(2),
                    "the socket probe blocked"
                );
                drop(stalled);
                std::fs::remove_file(&live).unwrap();
                std::fs::rename(&saved, &live).unwrap();
                assert_eq!(running_step(&linked).as_deref(), Some("build"));
            }
            marker.complete();
            drop(marker);
        }

        // A different process serves the socket. Its child deliberately inherits the
        // listener: a retained descriptor cannot answer when the owning core is killed.
        let cross = dir("cross-process");
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", TEST, "--nocapture"])
            .env(CHILD_DIR, cross.as_os_str());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        struct ChildGuard(std::process::Child);
        impl Drop for ChildGuard {
            fn drop(&mut self) {
                #[cfg(unix)]
                kill_test_group(self.0.id());
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut child = ChildGuard(command.spawn().unwrap());
        let started = std::time::Instant::now();
        while !cross.join("child-ready").exists() {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "liveness child exited early"
            );
            assert!(
                started.elapsed() < std::time::Duration::from_secs(60),
                "liveness child did not start"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            assert_eq!(running_step(&cross).as_deref(), Some("build"));
            assert_eq!(running_check(&cross, 0).unwrap()["step"], "build");
            let local_dir = dir("concurrent-local-owner");
            let mut local = Marker::begin(&local_dir, "s-1", Some("local"));
            assert_eq!(running_step(&cross).as_deref(), Some("build"));
            local.complete();
            drop(local);
            assert_eq!(running_step(&cross).as_deref(), Some("build"));
            let valid = std::fs::read(path(&cross)).unwrap();
            #[cfg(target_os = "linux")]
            {
                let body: Value = serde_json::from_slice(&valid).unwrap();
                let socket = crate::done_liveness::socket_path(&body);
                let saved = socket.with_file_name("saved");
                std::fs::rename(&socket, &saved).unwrap();
                let replacement_socket = std::os::unix::net::UnixListener::bind(&socket).unwrap();
                replacement_socket.set_nonblocking(true).unwrap();
                assert_eq!(
                    running_step(&cross),
                    None,
                    "an unchanged marker with a different peer"
                );
                let (mut client, _) = replacement_socket.accept().unwrap();
                client.set_nonblocking(true).unwrap();
                use std::io::Read;
                #[cfg(target_os = "linux")]
                assert!(
                    !matches!(client.read(&mut [0u8; 1]), Ok(n) if n > 0),
                    "the probe challenged a wrong peer"
                );
                drop(replacement_socket);
                std::fs::remove_file(&socket).unwrap();
                std::fs::rename(&saved, &socket).unwrap();
                assert_eq!(running_step(&cross).as_deref(), Some("build"));
            }
            for (field, value) in [
                ("session", json!("other")),
                ("step", json!("review")),
                ("stepIndex", json!(1)),
                ("startedAt", json!(1)),
                ("callId", json!("different")),
            ] {
                let mut changed: Value = serde_json::from_slice(&valid).unwrap();
                changed[field] = value;
                std::fs::write(path(&cross), changed.to_string()).unwrap();
                assert_eq!(running_step(&cross), None, "{field}");
            }
            std::fs::write(path(&cross), &valid).unwrap();
            assert_eq!(running_step(&cross).as_deref(), Some("build"));
            let blocked = dir("foreign-probe-held");
            std::thread::scope(|scope| {
                let (arrived_tx, arrived_rx) = std::sync::mpsc::channel();
                let (resume_tx, resume_rx) = std::sync::mpsc::channel();
                let cross_path = cross.to_path_buf();
                let worker = scope.spawn(move || {
                    AFTER_LIVE_LOCK_PROBE.with(|slot| {
                        *slot.borrow_mut() = Some(Box::new(move || {
                            arrived_tx.send(()).unwrap();
                            resume_rx.recv().unwrap();
                        }));
                    });
                    running_step(&cross_path)
                });
                arrived_rx
                    .recv_timeout(std::time::Duration::from_secs(20))
                    .unwrap();
                let mut unrelated =
                    Marker::begin_call(&blocked, "s-1", Some("build"), None, Some(0)).unwrap();
                assert!(path(&blocked).exists());
                assert_eq!(running_step(&blocked).as_deref(), Some("build"));
                resume_tx.send(()).unwrap();
                assert_eq!(worker.join().unwrap().as_deref(), Some("build"));
                unrelated.complete();
            });
        }
        #[cfg(windows)]
        {
            assert_eq!(running_step(&cross), None);
            assert!(running_check(&cross, 0).is_none());
        }
        #[cfg(target_os = "linux")]
        let old_live = {
            let (_, marker) = active_marker(&cross).unwrap();
            crate::done_liveness::socket_path(&marker)
        };
        #[cfg(target_os = "macos")]
        let old_live = loopback_addr(&active_marker(&cross).unwrap().1);
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        // A connection can still succeed: the proof must not rely on connect alone.
        #[cfg(target_os = "linux")]
        assert!(std::os::unix::net::UnixStream::connect(&old_live).is_ok());
        let lock = crate::state::try_lock(&cross).unwrap();
        assert_eq!(running_step(&cross), None);
        assert!(running_check(&cross, 0).is_none());
        #[cfg(target_os = "macos")]
        let mut queued = {
            let full = cross.join("inherited-full");
            let _ = std::fs::remove_file(&full);
            let mut queued = Vec::new();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !full.exists() || queued.is_empty() {
                assert!(
                    std::time::Instant::now() < until,
                    "the kernel never reported a full inherited listener queue"
                );
                if let Ok(stream) = std::net::TcpStream::connect_timeout(
                    &old_live,
                    std::time::Duration::from_millis(100),
                ) {
                    stream.set_nonblocking(true).unwrap();
                    queued.push(stream);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let counts = std::fs::read_to_string(&full).unwrap();
            let (length, limit) = counts.split_once('/').unwrap();
            let (length, limit): (u16, u16) = (length.parse().unwrap(), limit.parse().unwrap());
            assert!(
                limit > 0 && length >= limit,
                "listener queue was not full: {counts}"
            );
            queued
        };
        clear_stale(&cross).unwrap();
        let old_marker = interrupted(&cross).unwrap().unwrap();
        assert_eq!(old_marker["step"], "build");
        #[cfg(target_os = "linux")]
        assert!(
            old_live.exists(),
            "cleanup removed a socket still held by another process"
        );
        #[cfg(target_os = "linux")]
        let old_origin = std::fs::read(old_live.parent().unwrap().join("origin")).unwrap();
        #[cfg(target_os = "linux")]
        {
            // A marker from an older writer has no preregistered cleanup candidate.
            let pending = cross.join("done-liveness-cleanup");
            for entry in std::fs::read_dir(pending).unwrap() {
                std::fs::remove_file(entry.unwrap().path()).unwrap();
            }
        }
        // Retry while the inherited listener is still reachable. It must keep the old
        // identity even though its interrupted marker will be replaced.
        let mut replacement = Marker::retry(&cross, "s-2", Some("next")).unwrap();
        #[cfg(target_os = "linux")]
        {
            assert!(old_live.exists(), "retry deleted a reachable listener");
            let kept = std::fs::read_dir(cross.join("done-liveness-cleanup"))
                .unwrap()
                .flatten()
                .any(|entry| {
                    std::fs::read(entry.path())
                        .ok()
                        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                        .is_some_and(|candidate| {
                            candidate["livenessId"] == old_marker["livenessId"]
                        })
                });
            assert!(
                kept,
                "retry did not retain the previous identity before replacing the marker"
            );
        }
        assert_eq!(running_step(&cross).as_deref(), Some("next"));
        #[cfg(target_os = "macos")]
        {
            assert!(!cross.join("done-liveness-cleanup").exists());
            // Re-read the queue after retry, before the inherited listener accepts.
            std::fs::write(cross.join("inherited-check"), "yes").unwrap();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !cross.join("inherited-checked").exists() {
                assert!(
                    std::time::Instant::now() < until,
                    "the inheritor did not inspect its queue"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let counts = std::fs::read_to_string(cross.join("inherited-checked")).unwrap();
            let (length, limit) = counts.split_once('/').unwrap();
            let (length, limit): (u16, u16) = (length.parse().unwrap(), limit.parse().unwrap());
            assert!(
                limit > 0 && length >= limit,
                "retry did not preserve a full listener queue: {counts}"
            );
            // A connection queued before retry must receive the inheritor's byte.
            std::fs::write(cross.join("inherited-drain"), "yes").unwrap();
            while !cross.join("inherited-accepted").exists() {
                assert!(
                    std::time::Instant::now() < until,
                    "retry did not preserve the inherited listener"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            use std::io::Read;
            let mut delivered = false;
            for stream in &mut queued {
                stream.set_nonblocking(true).unwrap();
            }
            while !delivered && std::time::Instant::now() < until {
                for stream in &mut queued {
                    let mut byte = [0u8; 1];
                    if matches!(stream.read(&mut byte), Ok(1)) && byte == [0x5a] {
                        delivered = true;
                    }
                }
                if !delivered {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            assert!(
                delivered,
                "the inherited listener did not answer a connection queued before retry"
            );
            std::fs::write(cross.join("inherited-close"), "yes").unwrap();
            while !cross.join("inherited-closed").exists() {
                assert!(
                    std::time::Instant::now() < until,
                    "the inheritor did not close its listener"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_eq!(
                std::net::TcpStream::connect_timeout(
                    &old_live,
                    std::time::Duration::from_millis(100)
                )
                .unwrap_err()
                .kind(),
                io::ErrorKind::ConnectionRefused,
                "last listener close did not make the port unreachable"
            );
            drop(queued);
        }
        drop(child);
        #[cfg(target_os = "linux")]
        {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while std::os::unix::net::UnixStream::connect(&old_live).is_ok() {
                assert!(
                    std::time::Instant::now() < until,
                    "inherited listener did not exit"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        replacement.complete();
        drop(replacement);
        clear_stale(&cross).unwrap();
        #[cfg(target_os = "linux")]
        assert!(
            !old_live.exists(),
            "retained identity was not cleaned after retry"
        );
        #[cfg(target_os = "linux")]
        {
            assert!(!old_live.parent().unwrap().exists());
            assert!(
                !std::fs::read_dir(cross.join("done-liveness-cleanup"))
                    .unwrap()
                    .flatten()
                    .any(|entry| {
                        std::fs::read(entry.path())
                            .ok()
                            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                            .is_some_and(|candidate| {
                                candidate["livenessId"] == old_marker["livenessId"]
                            })
                    }),
                "completed cleanup left its pending record"
            );
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(old_live.parent().unwrap())
                .unwrap();
            let unrelated = std::os::unix::net::UnixListener::bind(&old_live).unwrap();
            drop(unrelated);
            for provenance in [
                None,
                Some(b"damaged".as_slice()),
                Some(old_origin.as_slice()),
            ] {
                let origin = old_live.parent().unwrap().join("origin");
                if let Some(provenance) = provenance {
                    use std::os::unix::fs::OpenOptionsExt;
                    let mut file = std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .mode(0o600)
                        .open(&origin)
                        .unwrap();
                    use std::io::Write;
                    file.write_all(provenance).unwrap();
                }
                crate::done_liveness::reap(&cross, &old_marker);
                assert!(
                    old_live.exists(),
                    "a stale marker deleted a socket without matching core provenance"
                );
                if provenance.is_some() {
                    std::fs::remove_file(origin).unwrap();
                }
            }
            std::fs::remove_file(&old_live).unwrap();

            // Recreate the recorded partial-drop state: the socket is gone, but
            // the verified origin and durable candidate still need cleanup.
            let parent = old_live.parent().unwrap();
            let origin = parent.join("origin");
            crate::done_liveness::retain_cleanup(&cross, &old_marker).unwrap();
            let outside = cross.join("unverified-origin");
            std::fs::write(&outside, &old_origin).unwrap();
            std::os::unix::fs::symlink(&outside, &origin).unwrap();
            crate::done_liveness::sweep_cleanup(&cross);
            assert!(std::fs::symlink_metadata(&origin).unwrap().is_symlink());
            assert_eq!(std::fs::read(&outside).unwrap(), old_origin);
            std::fs::remove_file(&origin).unwrap();
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&origin)
                .unwrap();
            file.write_all(b"damaged").unwrap();
            drop(file);
            crate::done_liveness::sweep_cleanup(&cross);
            assert_eq!(std::fs::read(&origin).unwrap(), b"damaged");
            std::fs::write(&origin, &old_origin).unwrap();
            use std::os::unix::fs::PermissionsExt;
            if !adlc_conformance::test_env::skip_when_permissions_are_ignored(
                "partial done endpoint cleanup",
            ) {
                std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o500)).unwrap();
                crate::done_liveness::sweep_cleanup(&cross);
                assert!(
                    origin.exists(),
                    "cleanup unexpectedly removed an inaccessible origin"
                );
                assert!(parent.exists());
                assert!(
                    std::fs::read_dir(cross.join("done-liveness-cleanup"))
                        .unwrap()
                        .flatten()
                        .any(|entry| {
                            std::fs::read(entry.path())
                                .ok()
                                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                                .is_some_and(|candidate| {
                                    candidate["livenessId"] == old_marker["livenessId"]
                                })
                        }),
                    "pending cleanup was lost"
                );
                std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            crate::done_liveness::sweep_cleanup(&cross);
            assert!(!parent.exists(), "partial endpoint cleanup did not finish");
            assert!(
                !std::fs::read_dir(cross.join("done-liveness-cleanup"))
                    .unwrap()
                    .flatten()
                    .any(|entry| {
                        std::fs::read(entry.path())
                            .ok()
                            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                            .is_some_and(|candidate| {
                                candidate["livenessId"] == old_marker["livenessId"]
                            })
                    }),
                "completed partial cleanup left its pending record"
            );
            assert_eq!(std::fs::read(&outside).unwrap(), old_origin);
        }
        drop(lock);

        // Replace the first call around the lock probe and after reading command progress.
        for (name, stage) in [
            ("before-probe", 0),
            ("after-probe", 1),
            ("after-command", 2),
        ] {
            let dir = dir(name);
            let mut old = Marker::begin(&dir, "s-1", Some("first"));
            std::thread::scope(|scope| {
                let (arrived_tx, arrived_rx) = std::sync::mpsc::channel();
                let (resume_tx, resume_rx) = std::sync::mpsc::channel();
                let path = dir.to_path_buf();
                let worker = scope.spawn(move || {
                    let hook = move || {
                        arrived_tx.send(()).unwrap();
                        resume_rx.recv().unwrap();
                    };
                    match stage {
                        0 => AFTER_LIVE_MARKER_READ
                            .with(|slot| *slot.borrow_mut() = Some(Box::new(hook))),
                        1 => AFTER_LIVE_LOCK_PROBE
                            .with(|slot| *slot.borrow_mut() = Some(Box::new(hook))),
                        _ => AFTER_COMMAND_RECORD
                            .with(|slot| *slot.borrow_mut() = Some(Box::new(hook))),
                    }
                    if stage == 2 {
                        running_check(&path, 0)
                            .and_then(|check| check["step"].as_str().map(str::to_owned))
                    } else {
                        running_step(&path)
                    }
                });
                arrived_rx
                    .recv_timeout(std::time::Duration::from_secs(20))
                    .unwrap();
                old.complete();
                drop(old);
                let mut new = Marker::begin(&dir, "s-2", Some("second"));
                resume_tx.send(()).unwrap();
                assert_eq!(worker.join().unwrap(), None, "{name}");
                assert_eq!(running_step(&dir).as_deref(), Some("second"), "{name}");
                new.complete();
                drop(new);
            });
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use std::os::unix::fs::MetadataExt;
            // Exercise an actual open and close of the held production lock inode. Rename
            // only around the command read, after the first successful challenge.
            let renamed = dir("renamed-command-record");
            let lock = crate::state::lock(&renamed).unwrap();
            let mut marker = Marker::begin(&renamed, "s-1", Some("build"));
            let lock_path = renamed.join("state.lock");
            let command = renamed.join(adlc_packs::command::running::FILE);
            let expected = std::fs::metadata(&lock_path).unwrap();
            BEFORE_COMMAND_OPEN.with(|slot| {
                let (lock_path, command) = (lock_path.clone(), command.clone());
                slot.replace(Some(Box::new(move || {
                    std::fs::rename(lock_path, command).unwrap()
                })));
            });
            AFTER_COMMAND_CLOSE.with(|slot| {
                slot.replace(Some(Box::new(move |opened| {
                    assert_eq!(
                        (opened.dev(), opened.ino()),
                        (expected.dev(), expected.ino())
                    );
                    std::fs::rename(command, lock_path).unwrap();
                })));
            });
            assert_eq!(running_check(&renamed, 0).unwrap()["step"], "build");
            assert!(
                AFTER_COMMAND_CLOSE.with(|slot| slot.borrow().is_none()),
                "command record was not opened and closed"
            );
            let probe = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--nocapture"])
                .env(PROBE_DIR, renamed.as_os_str())
                .status()
                .unwrap();
            assert!(probe.success());
            assert_eq!(
                std::fs::read_to_string(renamed.join("probe-result")).unwrap(),
                "build",
                "reading a renamed run lock released its liveness proof"
            );
            assert_eq!(
                std::fs::read_to_string(renamed.join("probe-lock-busy")).unwrap(),
                "busy"
            );
            marker.complete();
            drop(marker);
            drop(lock);
        }
    }

    #[test]
    fn a_stale_marker_is_cleared() {
        for (name, step) in [("step", Some("build")), ("no-step", None)] {
            let dir = dir(name);
            drop(Marker::begin(&dir, "s-1", step));
            let before = interrupted(&dir).unwrap().unwrap();
            assert_eq!(before["session"], "s-1", "{name}");
            assert_eq!(before["step"], json!(step), "{name}");
            assert_eq!(before["pid"], std::process::id(), "{name}");
            assert!(before["startedAt"].as_u64().is_some(), "{name}");
            assert!(
                crate::done_liveness::valid_id(before["livenessId"].as_str().unwrap()),
                "{name}"
            );
            // Even before the stale marker moves, another guard cannot own or remove it.
            assert!(Marker::begin_call(&dir, "s-2", Some("other"), None, None).is_err());
            assert_eq!(interrupted(&dir).unwrap(), Some(before.clone()), "{name}");
            let command = dir.join(adlc_packs::command::running::FILE);
            std::fs::write(&command, "{}").unwrap();
            let groups = dir.join("check-groups");
            std::fs::create_dir(&groups).unwrap();
            std::fs::write(groups.join("1.json"), "{}").unwrap();
            assert!(path(&dir).exists(), "{name}");
            assert_eq!(running_step(&dir), None, "{name}");
            // A later active responder cannot lend proof to this marker.
            let later = crate::done_liveness::Liveness::acquire(&dir).unwrap();
            later.bind(b"different call").unwrap();
            assert_eq!(running_step(&dir), None, "{name}");
            assert!(running_check(&dir, 0).is_none(), "{name}");
            drop(later);
            for _ in 0..2 {
                clear_stale(&dir).unwrap();
                assert_eq!(running_step(&dir), None, "{name}");
                assert_eq!(interrupted(&dir).unwrap(), Some(before.clone()), "{name}");
                assert!(!command.exists(), "{name}");
                assert!(groups.join("1.json").exists(), "{name}");
            }
            // A caller that forgets to acknowledge must not overwrite or remove the record.
            assert!(Marker::begin_call(&dir, "s-2", Some("other"), None, None).is_err());
            assert_eq!(interrupted(&dir).unwrap(), Some(before.clone()), "{name}");
            let mut marker = Marker::retry(&dir, "s-2", Some("other")).unwrap();
            assert_eq!(running_step(&dir).as_deref(), Some("other"), "{name}");
            let retried = interrupted(&dir).unwrap().unwrap();
            assert_eq!(retried["session"], "s-2", "{name}");
            assert_ne!(retried["livenessId"], before["livenessId"], "{name}");
            marker.complete();
            drop(marker);
            assert!(interrupted(&dir).unwrap().is_none(), "{name}");
        }
        for (name, bytes) in [
            ("broken-json", "{"),
            ("not-object", "[]"),
            ("missing-fields", r#"{"step":"build"}"#),
            (
                "wrong-field-type",
                r#"{"session":"s-1","step":"build","pid":"1","startedAt":1}"#,
            ),
            (
                "bad-index",
                r#"{"session":"s-1","step":"build","pid":1,"startedAt":1,"stepIndex":"0"}"#,
            ),
            (
                "index-without-step",
                r#"{"session":"s-1","step":null,"pid":1,"startedAt":1,"stepIndex":0}"#,
            ),
        ] {
            let dir = dir(name);
            std::fs::write(path(&dir), bytes).unwrap();
            clear_stale(&dir).unwrap();
            assert_eq!(running_step(&dir), None, "{name}");
            assert_eq!(
                interrupted(&dir).unwrap_err().kind(),
                io::ErrorKind::InvalidData,
                "{name}"
            );
            assert!(Marker::retry(&dir, "s-2", Some("other")).is_err(), "{name}");
            assert!(Marker::begin_call(&dir, "s-2", Some("other"), None, None).is_err());
            assert_eq!(
                std::fs::read_to_string(dir.join(INTERRUPTED_FILE)).unwrap(),
                bytes,
                "{name}"
            );
        }
        let not_file = dir("not-a-file");
        std::fs::create_dir(path(&not_file)).unwrap();
        clear_stale(&not_file).unwrap();
        assert_eq!(
            interrupted(&not_file).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(Marker::retry(&not_file, "s-2", Some("other")).is_err());
        assert!(not_file.join(INTERRUPTED_FILE).is_dir());

        // A failed rewrite before publishing the retry marker keeps the old bytes.
        let retry = dir("retry-write-fails");
        drop(Marker::begin(&retry, "s-1", Some("build")));
        let original = interrupted(&retry).unwrap();
        clear_stale(&retry).unwrap();
        let failed_write = retry.join("done-interrupted.json.tmp");
        std::fs::create_dir(&failed_write).unwrap();
        assert!(Marker::retry(&retry, "s-2", Some("other")).is_err());
        assert_eq!(interrupted(&retry).unwrap(), original);
        clear_stale(&retry).unwrap();
        assert_eq!(interrupted(&retry).unwrap(), original);
        std::fs::remove_dir(failed_write).unwrap();
        let mut marker = Marker::retry(&retry, "s-2", Some("other")).unwrap();
        marker.complete();
        drop(marker);
        assert!(interrupted(&retry).unwrap().is_none());

        let dir = dir("both");
        std::fs::write(path(&dir), "first").unwrap();
        std::fs::write(dir.join(INTERRUPTED_FILE), "second").unwrap();
        assert_eq!(
            clear_stale(&dir).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(interrupted(&dir).is_err());
        assert!(Marker::retry(&dir, "s-2", Some("other")).is_err());
        assert_eq!(std::fs::read_to_string(path(&dir)).unwrap(), "first");
        assert_eq!(
            std::fs::read_to_string(dir.join(INTERRUPTED_FILE)).unwrap(),
            "second"
        );
    }

    fn marker_started(dir: &Path) -> u64 {
        let marker: Value = serde_json::from_slice(&std::fs::read(path(dir)).unwrap()).unwrap();
        marker["startedAt"].as_u64().unwrap()
    }

    #[test]
    fn the_running_check_carries_the_mutant_progress_the_time_since_it_began_and_the_estimate() {
        for (record, expected) in [
            (
                json!({"running": null, "finished": [], "mutants": {"completed": 4, "total": 14}}),
                json!({"completed": 4, "total": 14}),
            ),
            (json!({"running": null, "finished": []}), Value::Null),
            (
                json!({"running": null, "finished": [], "mutants": {"completed": "4"}}),
                Value::Null,
            ),
            // The pace: 6 mutants since the first one 60 minutes ago, 4 pending.
            (
                json!({"running": null, "finished": [], "mutants": {"completed": 10, "total": 14, "paceFrom": {"at": "SINCE_PLUS_192", "completed": 4}}}),
                json!({"completed": 10, "total": 14, "leftMs": 40 * 60_000}),
            ),
            (
                json!({"running": null, "finished": [], "mutants": {"completed": 4, "total": 14, "paceFrom": {"at": "SINCE_PLUS_192", "completed": 4}}}),
                json!({"completed": 4, "total": 14}),
            ),
            (
                json!({"running": null, "finished": [], "mutants": {"completed": 14, "total": 14, "paceFrom": {"at": "SINCE_PLUS_192", "completed": 4}}}),
                json!({"completed": 14, "total": 14, "leftMs": 0}),
            ),
        ] {
            let scratch = dir("mutants");
            let dir = scratch.join("adlc-next/runs/T-1");
            std::fs::create_dir_all(&dir).unwrap();
            // An earlier passing mutation check of this repository took 300 minutes.
            crate::check_times::record(&dir, "mutation", 300 * 60_000, false);
            let _marker = Marker::begin(&dir, "s-1", Some("mutation"));
            let since = marker_started(&dir);
            let mut record = record;
            if record["mutants"]["paceFrom"]["at"].is_string() {
                record["mutants"]["paceFrom"]["at"] = json!(since + 192 * 60_000);
            }
            std::fs::write(
                dir.join(adlc_packs::command::running::FILE),
                record.to_string(),
            )
            .unwrap();
            let check = running_check(&dir, since + 252 * 60_000).unwrap();
            assert_eq!(check["mutants"], expected, "{record}");
            assert_eq!(check["since"], since);
            assert_eq!(check["elapsedMs"], 252 * 60_000);
            assert_eq!(check["step"], "mutation");
            assert_eq!(
                check["estimate"],
                json!({"ms": 300 * 60_000, "leftMs": 48 * 60_000, "samples": 1})
            );
        }
        // The estimate takes the earlier checks that ran the commands of this one: the finished
        // commands by their key, and the running command by its text.
        let key = adlc_packs::command::running::key;
        // (name, finished keys, running text, expected ms)
        for (name, finished, running, ms) in [
            ("nothing run yet", vec![], None, 50),
            ("a finished command", vec![key("cargo test -p a")], None, 10),
            ("the running command", vec![], Some("cargo test -p b"), 90),
        ] {
            let scratch = dir("keys");
            let dir = scratch.join("adlc-next/runs/T-1");
            std::fs::create_dir_all(&dir).unwrap();
            for (ms, text) in [(10, "cargo test -p a"), (90, "cargo test -p b"), (50, "")] {
                let commands = if text.is_empty() {
                    vec![]
                } else {
                    vec![key(text)]
                };
                crate::check_times::record_time(
                    &dir,
                    "build",
                    &crate::check_times::Time {
                        ms,
                        busy: false,
                        commands,
                    },
                );
            }
            let _marker = Marker::begin(&dir, "s-1", Some("build"));
            let finished: Vec<Value> = finished.iter().map(|k| json!({"key": k})).collect();
            let running =
                running.map(|text| json!({"command": text, "startedAt": 1, "deadlineAt": 2}));
            std::fs::write(
                dir.join(adlc_packs::command::running::FILE),
                json!({"running": running, "finished": finished}).to_string(),
            )
            .unwrap();
            let check = running_check(&dir, marker_started(&dir)).unwrap();
            assert_eq!(check["estimate"]["ms"], ms, "{name}");
        }
        // A command that waits for a heavy-check slot shows the wait, and its time limit has
        // not started. Each record began 4 s ago with a 600 ms limit.
        // (name, waits, expected startedAt before now, elapsedMs, leftMs)
        for (name, waits, started_before, elapsed, left) in [
            ("waiting for a slot", true, 0, 0, 600),
            ("running", false, 4_000, 4_000, 0),
        ] {
            let scratch = dir("slot-wait");
            let dir = scratch.join("adlc-next/runs/T-1");
            std::fs::create_dir_all(&dir).unwrap();
            let _marker = Marker::begin(&dir, "s-1", Some("build"));
            let now = marker_started(&dir) + 10_000;
            let mut running = json!({"command": "cargo test", "kind": "test", "startedAt": now - 4_000, "deadlineAt": now - 3_400});
            if waits {
                running["waiting"] = json!({"since": now - 4_000, "slots": 3});
            }
            std::fs::write(
                dir.join(adlc_packs::command::running::FILE),
                json!({"running": running, "finished": []}).to_string(),
            )
            .unwrap();
            let command = running_check(&dir, now).unwrap()["command"].clone();
            assert_eq!(command["startedAt"], now - started_before, "{name}");
            assert_eq!(command["elapsedMs"], elapsed, "{name}");
            assert_eq!(command["leftMs"], left, "{name}");
            let waiting =
                waits.then(|| json!({"since": now - 4_000, "waitedMs": 4_000, "slots": 3}));
            assert_eq!(command.get("waiting"), waiting.as_ref(), "{name}");
        }
    }

    #[test]
    fn the_nudge_names_the_mutant_only_while_one_is_applied() {
        let dir = dir("mutant");
        assert_eq!(applied_mutant(&dir), None);
        std::fs::create_dir_all(dir.join("mutation")).unwrap();
        std::fs::write(
            dir.join("mutation/restore.json"),
            json!({"file":"src/stats.rs"}).to_string(),
        )
        .unwrap();
        let file = applied_mutant(&dir);
        assert_eq!(file.as_deref(), Some("src/stats.rs"));
        let with = nudge("mutation", file.as_deref());
        assert!(
            with.contains("`src/stats.rs` is ADLC's own mutant"),
            "{with}"
        );
        assert!(with.contains("Do not commit"), "{with}");
        let without = nudge("mutation", None);
        assert!(without.starts_with("A done call for step `mutation` is still running."));
        assert!(!without.contains("commit"), "{without}");
        assert!(!without.contains("Call adlc_next with action done when"));
    }

    #[test]
    fn the_openchamber_wait_lasts_for_the_mutants_left() {
        // The running check, and the minutes of the wait.
        for (check, minutes) in [
            (json!({"step":"build"}), 5),
            (
                json!({"step":"mutation","mutants":{"completed":1,"total":9,"leftMs":61_000}}),
                2,
            ),
            (
                json!({"step":"mutation","mutants":{"completed":8,"total":9,"leftMs":1}}),
                1,
            ),
            (
                json!({"step":"mutation","mutants":{"leftMs":u64::MAX}}),
                1440,
            ),
        ] {
            let text = openchamber_wait(&check);
            assert!(text.contains("action wait.start"), "{text}");
            let args: Value = serde_json::from_str(
                text.split("parameters ")
                    .nth(1)
                    .unwrap()
                    .split(", then")
                    .next()
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(
                args,
                json!({"source":"timer","args":{"minutes":minutes}}),
                "{check}"
            );
        }
    }
}
