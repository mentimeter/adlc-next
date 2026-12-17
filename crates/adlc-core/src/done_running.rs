//! A `done` call that is still running for a run.
//!
//! `done` holds the run lock while it checks a step. A mutation check can take many minutes,
//! so a harness can move the call to the background and end the agent's turn meanwhile. The
//! Claude Code stop hook then must not wait behind the lock, ask for another `done`, or count
//! the turn end as a reminder (contract §8, "The Claude Code adapter").
//!
//! The marker `<run dir>/done-running.json` says which call holds the lock. Only the run lock
//! proves that its writer still runs: a marker beside a free lock is stale, and every reader
//! ignores it. So a marker from a process that died never holds a turn end back.
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const FILE: &str = "done-running.json";

fn path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

/// The marker of a `done` call, written while the caller holds the run lock. The drop removes
/// it, before the caller releases the lock.
pub(crate) struct Marker {
    path: PathBuf,
}

impl Marker {
    /// Writes the marker for a `done` call of `session` at `step`. The caller holds the run
    /// lock. A marker that cannot be written leaves the old behaviour: the stop hook waits for
    /// the lock.
    pub(crate) fn begin(dir: &Path, session: &str, step: Option<&str>) -> Self {
        let path = path(dir);
        let marker = json!({
            "session": session,
            "step": step,
            "pid": std::process::id(),
            "pidStart": adlc_packs::command::process_start(std::process::id()),
            "startedAt": crate::engine::now_millis(),
        });
        let _ = std::fs::write(&path, marker.to_string());
        Self { path }
    }
}

impl Drop for Marker {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::remove_file(dir.join(adlc_packs::command::running::FILE));
        }
    }
}

/// Removes a marker that no running call owns, with the command record of its check. The
/// caller holds the run lock, so no `done` runs.
pub(crate) fn clear_stale(dir: &Path) {
    for path in [path(dir), dir.join(adlc_packs::command::running::FILE)] {
        if std::fs::symlink_metadata(&path).is_ok() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Whether another process holds the run lock now. It never creates the lock file, and it
/// holds the lock only for the probe when it is free.
pub(crate) fn lock_busy(dir: &Path) -> bool {
    let Ok(file) = std::fs::File::open(dir.join("state.lock")) else {
        return false;
    };
    matches!(
        file.try_lock_shared(),
        Err(std::fs::TryLockError::WouldBlock)
    )
}

/// The most bytes of a command log that [`running_check`] reads for Cargo progress.
const LOG_READ_LIMIT: u64 = 2 * 1024 * 1024;

/// What the running `done` call checks now, from its marker and the command record of its
/// check (contract §7.2, "`status`: a running check"). The caller found the run lock busy.
/// `None` when no marker exists: another operation holds the lock.
pub(crate) fn running_check(dir: &Path, now: u64) -> Option<Value> {
    let bytes = std::fs::read(path(dir)).ok()?;
    let marker: Value = serde_json::from_slice(&bytes).ok()?;
    if !marker.is_object() {
        return None;
    }
    let record: Value = std::fs::read(dir.join(adlc_packs::command::running::FILE))
        .ok()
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
    // How many mutants the mutation check has run, of how many.
    if let (Some(completed), Some(total)) = (
        record["mutants"]["completed"].as_u64(),
        record["mutants"]["total"].as_u64(),
    ) {
        check["mutants"] = json!({"completed": completed, "total": total});
    }
    Some(check)
}

fn running_command(
    dir: &Path,
    running: &serde_json::Map<String, Value>,
    now: u64,
) -> Option<Value> {
    let text = running.get("command")?.as_str()?;
    let started = running.get("startedAt")?.as_u64()?;
    let deadline = running.get("deadlineAt")?.as_u64()?;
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
        "earlier": adlc_packs::command::running::earlier(dir, text)
            .map(|(ms, exit)| json!({"ms": ms, "exit": exit})),
    });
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

/// How far a Cargo test command got, from its log in the run folder.
fn cargo_progress(dir: &Path, log: &Path) -> Option<adlc_packs::test_targets::CargoProgress> {
    use std::io::Read;
    if !log.starts_with(dir) || !std::fs::symlink_metadata(log).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(log)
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

/// The step of the running `done`, from its marker. The caller found the run lock busy, so
/// the marker's writer holds it. `None` when no marker exists: another operation holds the
/// lock.
pub(crate) fn running_step(dir: &Path) -> Option<String> {
    let bytes = std::fs::read(path(dir)).ok()?;
    let marker: Value = serde_json::from_slice(&bytes).ok()?;
    marker
        .is_object()
        .then(|| marker["step"].as_str().unwrap_or_default().to_owned())
}

/// The file of the mutant that the running mutation check applied, from the mutation step's
/// restore journal. `None` when no mutant is applied.
pub(crate) fn applied_mutant(dir: &Path) -> Option<String> {
    let bytes = std::fs::read(dir.join("mutation/restore.json")).ok()?;
    let journal: Value = serde_json::from_slice(&bytes).ok()?;
    journal["file"]
        .as_str()
        .filter(|file| !file.trim().is_empty())
        .map(str::to_owned)
}

/// The nudge of a turn end while a `done` call for `step` runs. It never asks for `done` or a
/// commit. While a mutant is applied, it names the file and says that the core restores it.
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
            " The uncommitted change in `{file}` is the core's own mutant, and the running done call restores it. Do not commit, stash, revert or push it, even when another hook asks you to commit."
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(label: &str) -> crate::testutil::Scratch {
        crate::testutil::temp_dir(&format!("done-running-{label}"))
    }

    #[test]
    fn the_marker_lives_as_long_as_its_guard() {
        let dir = dir("guard");
        assert_eq!(running_step(&dir), None);
        let marker = Marker::begin(&dir, "s-1", Some("mutation"));
        assert_eq!(running_step(&dir).as_deref(), Some("mutation"));
        drop(marker);
        assert_eq!(running_step(&dir), None);
    }

    #[test]
    fn a_stale_marker_is_cleared() {
        let dir = dir("stale");
        std::mem::forget(Marker::begin(&dir, "s-1", Some("build")));
        assert!(running_step(&dir).is_some());
        clear_stale(&dir);
        assert_eq!(running_step(&dir), None);
    }

    fn marker_started(dir: &Path) -> u64 {
        let marker: Value = serde_json::from_slice(&std::fs::read(path(dir)).unwrap()).unwrap();
        marker["startedAt"].as_u64().unwrap()
    }

    #[test]
    fn the_running_check_carries_the_mutant_progress_and_the_time_since_it_began() {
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
        ] {
            let dir = dir("mutants");
            let _marker = Marker::begin(&dir, "s-1", Some("mutation"));
            std::fs::write(
                dir.join(adlc_packs::command::running::FILE),
                record.to_string(),
            )
            .unwrap();
            let since = marker_started(&dir);
            let check = running_check(&dir, since + 252 * 60_000).unwrap();
            assert_eq!(check["mutants"], expected, "{record}");
            assert_eq!(check["since"], since);
            assert_eq!(check["elapsedMs"], 252 * 60_000);
            assert_eq!(check["step"], "mutation");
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
            with.contains("`src/stats.rs` is the core's own mutant"),
            "{with}"
        );
        assert!(with.contains("Do not commit"), "{with}");
        let without = nudge("mutation", None);
        assert!(without.starts_with("A done call for step `mutation` is still running."));
        assert!(!without.contains("commit"), "{without}");
        assert!(!without.contains("Call adlc_next with action done when"));
    }
}
