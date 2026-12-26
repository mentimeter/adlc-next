//! The command that a step check runs now, for `status` and the dashboard.
//!
//! While a run folder is set for the thread ([`super::recording_groups_in`]), each command
//! that starts writes [`FILE`] in the run folder: the running command and the commands that
//! the check has finished. The entry of the running command goes when the command ends. The
//! file goes when the check ends. [`TIMES_FILE`] keeps how long each command text took, so a
//! later check of the same run can give a reference time (contract §7.2, "`status`: a
//! running check").
use super::{Exit, Limits};
use serde_json::{Map, Value, json};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// The running command and the finished commands of the running check.
pub const FILE: &str = "check-command.json";
/// The time of the last finished run of each command text in this run.
pub const TIMES_FILE: &str = "check-command-times.json";
/// The most finished commands that [`FILE`] keeps. Older ones drop first.
const FINISHED_LIMIT: usize = 50;
/// The most command texts that [`TIMES_FILE`] keeps.
const TIMES_LIMIT: usize = 100;

thread_local! {
    static FINISHED: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) };
    static RUNNING: RefCell<Value> = const { RefCell::new(Value::Null) };
    static MUTANTS: RefCell<Option<(usize, usize)>> = const { RefCell::new(None) };
    /// When the check first decided a mutant, in Unix milliseconds, and how many mutants had
    /// an outcome then. The pace of the mutants after it gives the time left.
    static PACE: RefCell<Option<(u64, usize)>> = const { RefCell::new(None) };
}

/// Clears the finished commands of an earlier check on this thread.
pub(super) fn reset() {
    FINISHED.with(|finished| finished.borrow_mut().clear());
    RUNNING.with(|running| *running.borrow_mut() = Value::Null);
    MUTANTS.with(|mutants| *mutants.borrow_mut() = None);
    PACE.with(|pace| *pace.borrow_mut() = None);
}

/// Records how many mutants the mutation check has decided, of `total`, for `status`
/// (contract §7.2, "`status`: a running check"). Best effort, like the rest of [`FILE`].
pub fn mutants(completed: usize, total: usize) {
    let before = MUTANTS.with(|mutants| mutants.borrow().map(|(completed, _)| completed));
    if before.is_some_and(|before| completed > before) {
        PACE.with(|pace| {
            pace.borrow_mut()
                .get_or_insert((super::group::now_millis(), completed));
        });
    }
    MUTANTS.with(|mutants| *mutants.borrow_mut() = Some((completed, total)));
    if let Some(dir) = super::group::run_dir() {
        let running = RUNNING.with(|running| running.borrow().clone());
        write(&dir, running);
    }
}

/// Removes [`FILE`] when the check ends.
pub(super) fn clear(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(FILE));
    reset();
}

/// The entry of one running command. [`Entry::end`] moves it to the finished commands.
pub(super) struct Entry {
    dir: Option<PathBuf>,
    id: String,
    kind: &'static str,
    command: String,
    started: Instant,
    /// How long the command waited for a heavy-check slot before it started.
    waited: Duration,
}

/// Writes the entry of `command`, which waits for a heavy-check slot, one of `total`
/// (contract §7.2, "Heavy checks: slots"). Its time limit has not started.
pub(super) fn waiting(command: &str, limits: &Limits, total: usize) {
    let Some(dir) = super::group::run_dir() else {
        return;
    };
    let now = super::group::now_millis();
    let timeout = u64::try_from(limits.timeout.as_millis()).unwrap_or(u64::MAX);
    write(
        &dir,
        json!({
            "id": limits.id,
            "kind": limits.kind.as_str(),
            "command": command,
            "startedAt": now,
            "deadlineAt": now.saturating_add(timeout),
            "log": limits.log,
            "waiting": {"since": now, "slots": total},
        }),
    );
}

/// Removes the entry of a command that waited for a slot but could not start, so `status`
/// shows no wait that is over.
pub(super) fn not_started() {
    if let Some(dir) = super::group::run_dir() {
        write(&dir, Value::Null);
    }
}

/// Writes the entry of `command`, which starts now with the time limit of `limits`, after it
/// waited `waited` for a heavy-check slot.
pub(super) fn begin(command: &str, limits: &Limits, waited: Duration) -> Entry {
    let dir = super::group::run_dir();
    let entry = Entry {
        dir,
        id: limits.id.clone(),
        kind: limits.kind.as_str(),
        command: command.to_owned(),
        started: adlc_base::clock::now(),
        waited,
    };
    if let Some(dir) = &entry.dir {
        let started_at = super::group::now_millis();
        let timeout = u64::try_from(limits.timeout.as_millis()).unwrap_or(u64::MAX);
        write(
            dir,
            json!({
                "id": entry.id,
                "kind": entry.kind,
                "command": entry.command,
                "startedAt": started_at,
                "deadlineAt": started_at.saturating_add(timeout),
                "log": limits.log,
            }),
        );
    }
    entry
}

impl Entry {
    /// Records the result of the command and removes its running entry.
    pub(super) fn end(self, exit: Exit, took: Option<Duration>, build: Option<Duration>) {
        let Some(dir) = &self.dir else { return };
        let ms = u64::try_from(
            took.unwrap_or_else(|| adlc_base::clock::since(self.started))
                .as_millis(),
        )
        .unwrap_or(u64::MAX);
        let exit = match exit {
            Exit::Code(code) => json!(code),
            Exit::Signal => json!("signal"),
            Exit::TimedOut => json!("timeout"),
        };
        FINISHED.with(|finished| {
            let mut finished = finished.borrow_mut();
            if finished.len() == FINISHED_LIMIT {
                finished.remove(0);
            }
            let mut entry = json!({
                "id": self.id,
                "kind": self.kind,
                "ms": ms,
                "exit": exit,
                "key": key(&self.command),
            });
            if !self.waited.is_zero() {
                entry["waitedMs"] =
                    json!(u64::try_from(self.waited.as_millis()).unwrap_or(u64::MAX));
            }
            if matches!(self.kind, "test" | "baseline")
                && let Some(build) = build
            {
                let build_ms = u64::try_from(build.as_millis()).unwrap_or(u64::MAX);
                entry["buildMs"] = json!(build_ms);
                entry["testMs"] = json!(ms.saturating_sub(build_ms));
            }
            if let Some(tree) = crate::trace::current_tree() {
                entry["tree"] = json!(tree);
            }
            if crate::trace::is_rerun() {
                entry["rerun"] = json!(true);
            }
            finished.push(entry);
        });
        write(dir, Value::Null);
        remember(dir, &self.command, ms, &exit);
    }
}

/// The key of a command text: the first 12 hex digits of the 64-bit FNV-1a hash of the text
/// after the secret scrub. It tells two command texts apart without holding either, so
/// `check-times.json` can match earlier checks that ran the same commands.
pub fn key(text: &str) -> String {
    let known = adlc_evidence::known_from_env();
    let known: Vec<&str> = known.iter().map(|value| value.trim()).collect();
    let scrubbed = adlc_evidence::scrub(text, &known);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in scrubbed.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{:012x}", hash >> 16)
}

/// Best effort: a file that cannot be written leaves `status` without the field.
fn write(dir: &Path, running: Value) {
    RUNNING.with(|slot| *slot.borrow_mut() = running.clone());
    let finished = FINISHED.with(|finished| finished.borrow().clone());
    let mut body = json!({"running": running, "finished": finished});
    if let Some((completed, total)) = MUTANTS.with(|mutants| *mutants.borrow()) {
        body["mutants"] = json!({"completed": completed, "total": total});
        if let Some((at, from)) = PACE.with(|pace| *pace.borrow()) {
            body["mutants"]["paceFrom"] = json!({"at": at, "completed": from});
        }
    }
    let _ = std::fs::write(dir.join(FILE), format!("{body}\n"));
}

/// Keeps how long `command` took, under its text, in [`TIMES_FILE`].
fn remember(dir: &Path, command: &str, ms: u64, exit: &Value) {
    let path = dir.join(TIMES_FILE);
    let mut times = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Map<String, Value>>(&bytes).ok())
        .unwrap_or_default();
    times.remove(command);
    while times.len() >= TIMES_LIMIT {
        let oldest = times
            .iter()
            .min_by_key(|(_, time)| time["at"].as_u64().unwrap_or(0))
            .map(|(text, _)| text.clone());
        match oldest {
            Some(text) => times.remove(&text),
            None => break,
        };
    }
    times.insert(
        command.to_owned(),
        json!({"ms": ms, "exit": exit, "at": super::group::now_millis()}),
    );
    let _ = std::fs::write(&path, format!("{}\n", Value::Object(times)));
}

/// How long `command` took when a finished check of this run last ran it: its milliseconds
/// and its exit.
pub fn earlier(dir: &Path, command: &str) -> Option<(u64, Value)> {
    let bytes = std::fs::read(dir.join(TIMES_FILE)).ok()?;
    let times: Map<String, Value> = serde_json::from_slice(&bytes).ok()?;
    let time = times.get(command)?;
    Some((time["ms"].as_u64()?, time["exit"].clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_keeps_the_mutant_progress_until_the_check_ends() {
        let scratch = adlc_conformance::fixture::Scratch::temp("running-mutants");
        let dir = scratch.path.clone();
        let read = || -> Value {
            serde_json::from_slice(&std::fs::read(dir.join(FILE)).unwrap()).unwrap()
        };
        super::super::recording_groups_in(&dir, || {
            mutants(0, 14);
            assert_eq!(read()["mutants"], json!({"completed": 0, "total": 14}));
            // The first decided mutant sets the start of the pace, and later ones keep it.
            for completed in [4, 14] {
                mutants(completed, 14);
                let record = read()["mutants"].clone();
                assert_eq!(record["completed"], completed);
                assert_eq!(record["total"], 14);
                assert_eq!(record["paceFrom"]["completed"], 4);
                assert!(record["paceFrom"]["at"].as_u64().is_some_and(|at| at > 0));
            }
        });
        assert!(
            !dir.join(FILE).exists(),
            "the record goes when the check ends"
        );
        // A new check starts without the progress of the last one.
        super::super::recording_groups_in(&dir, || {
            write(&dir, Value::Null);
            assert!(read().get("mutants").is_none());
        });
    }

    #[test]
    fn a_key_tells_command_texts_apart_without_holding_them() {
        let texts = [
            "cargo test -p small",
            "cargo test -p large",
            "cargo test -p small ",
        ];
        let keys: Vec<String> = texts.iter().map(|text| key(text)).collect();
        for (text, key) in texts.iter().zip(&keys) {
            assert_eq!(key.len(), 12, "{text}");
            assert!(key.chars().all(|c| c.is_ascii_hexdigit()), "{text}");
            assert!(!key.contains("cargo"), "{text}");
        }
        assert_eq!(keys[0], super::key(texts[0]), "the key is stable");
        assert_ne!(keys[0], keys[1]);
        assert_ne!(keys[0], keys[2]);
    }
}
