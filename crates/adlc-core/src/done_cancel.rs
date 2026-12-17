//! Cancel a running `done` of the same session (contract §8, "Cancel a running done").
//!
//! A harness that cancels a tool call sends `cancel` on a second core process while the first
//! one runs `done` with the run lock. The second process ends the process that holds the
//! lock, so the watchdog of each check command ends that command's group. Then it takes the
//! lock, ends any recorded group that is left, restores a mutant from the mutation journal
//! and replies. So no check keeps running and no mutated file stays in the tree.
use crate::{done_running, refusal::Refusal, state};
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};

/// How long a cancel waits for the run lock after it ended the `done` process. The adapter
/// gives a reply 10 s.
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// What a cancel did.
pub(crate) enum Cancelled {
    /// No `done` of this session runs, so nothing changed. The text says why.
    Nothing(&'static str),
    /// The `done` process was ended, its check groups too, and the lock is held again.
    Ended {
        groups: Vec<u32>,
        _lock: state::RunLock,
    },
}

/// Ends the running `done` of `session` in the run folder `dir`. It ends only a process that
/// its marker names, for the same session, that is not this process and still runs.
pub(crate) fn end(dir: &Path, session: &str) -> Result<Cancelled, Refusal> {
    if !done_running::lock_busy(dir) {
        return Ok(Cancelled::Nothing("No done call runs for this run."));
    }
    let Some(marker) = done_running::marker(dir) else {
        return Ok(Cancelled::Nothing(
            "Another operation holds the run lock, not a done call.",
        ));
    };
    if marker["session"].as_str() != Some(session) {
        return Ok(Cancelled::Nothing(
            "The running done call belongs to another session.",
        ));
    }
    let Some(pid) = marker["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|&pid| pid > 1 && pid != std::process::id())
    else {
        return Ok(Cancelled::Nothing(
            "The running done call runs in this process, so it cannot be ended from here.",
        ));
    };
    let start = marker["pidStart"].as_u64();
    if !adlc_packs::command::process_lives(pid, start) {
        return Ok(Cancelled::Nothing(
            "The process of the running done call has ended.",
        ));
    }
    kill(pid);
    let waited = Instant::now();
    while done_running::lock_busy(dir) {
        if waited.elapsed() >= LOCK_WAIT {
            return Err(Refusal::new(
                "cancel-timeout",
                format!(
                    "The done call in process {pid} did not end within {} s.",
                    LOCK_WAIT.as_secs()
                ),
                "Call status to see whether the done call still runs, then send cancel again.",
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let lock = state::lock(dir)?;
    // A record names its core, and a group whose core still lives stays. The parent of the
    // ended process reaps it soon after the lock is free.
    while adlc_packs::command::process_lives(pid, start) && waited.elapsed() < LOCK_WAIT {
        std::thread::sleep(Duration::from_millis(20));
    }
    // The watchdogs end the groups when the process ends. A group that is left ends here.
    let groups = adlc_packs::command::end_recorded_groups(dir);
    done_running::clear_stale(dir).map_err(|error| {
        Refusal::new(
            "state-io",
            format!(
                "Cannot update the done marker at {}: {error}.",
                dir.display()
            ),
            "Check that the run folder is writable, then retry.",
        )
    })?;
    Ok(Cancelled::Ended {
        groups,
        _lock: lock,
    })
}

/// The reply to `cancel`. `restored` is the file that the mutant restore gave back, and
/// `leftover` a refusal that kept the mutant because the source changed after it.
pub(crate) fn reply(cancelled: &Cancelled, restored: Result<Option<String>, Refusal>) -> Value {
    match cancelled {
        Cancelled::Nothing(text) => json!({"ok": true, "cancelled": false, "text": text}),
        Cancelled::Ended { groups, .. } => {
            let mut reply = json!({
                "ok": true,
                "cancelled": true,
                "endedGroups": groups,
                "text": "The running done call was ended, with its check commands. Call next to resume.",
            });
            match restored {
                Ok(file) => reply["restored"] = json!(file),
                Err(refusal) => {
                    reply["restored"] = Value::Null;
                    reply["leftover"] = refusal.to_json()["refusal"].take();
                }
            }
            reply
        }
    }
}

#[cfg(unix)]
fn kill(pid: u32) {
    let _ = std::process::Command::new("/bin/kill")
        .args(["-s", "KILL", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

#[cfg(windows)]
fn kill(pid: u32) {
    let _ = std::process::Command::new("taskkill")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const HOLDER_ENV: &str = "ADLC_NEXT_TEST_CANCEL_HOLDER";

    /// A `done` in another process: it holds the run lock, writes the marker and runs a check
    /// command in a recorded group until it is ended. Runs only when the cancel test starts it.
    #[test]
    fn done_holder_for_the_cancel_test() {
        let Some(dir) = std::env::var_os(HOLDER_ENV).map(PathBuf::from) else {
            return;
        };
        let _lock = state::lock(&dir).unwrap();
        let session = std::fs::read_to_string(dir.join("holder-session")).unwrap();
        let _marker = done_running::Marker::begin(&dir, &session, Some("mutation"));
        let limits = adlc_packs::command::Limits {
            timeout: Duration::from_secs(120),
            ..Default::default()
        };
        adlc_packs::command::recording_groups_in(&dir, || {
            let _ = adlc_packs::command::run(&dir, "sleep 120", &limits);
        });
    }

    fn holder(dir: &Path, session: &str) -> std::process::Child {
        std::fs::write(dir.join("holder-session"), session).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "done_cancel::tests::done_holder_for_the_cancel_test",
                "--nocapture",
            ])
            .env(HOLDER_ENV, dir)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let waited = Instant::now();
        while recorded_groups(dir).is_empty() {
            assert!(
                waited.elapsed() < Duration::from_secs(60),
                "no check started"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        child
    }

    fn recorded_groups(dir: &Path) -> Vec<u32> {
        std::fs::read_dir(dir.join(adlc_packs::command::GROUPS_DIR))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let record: Value =
                    serde_json::from_slice(&std::fs::read(entry.path()).ok()?).ok()?;
                record["pgid"]
                    .as_u64()
                    .and_then(|pgid| u32::try_from(pgid).ok())
            })
            .collect()
    }

    fn group_lives(pgid: u32) -> bool {
        std::process::Command::new("/bin/kill")
            .args(["-s", "0", "--", &format!("-{pgid}")])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    /// Only the same session ends the done process. The cancel ends the check command's
    /// group, frees and takes the lock and clears the marker before it restores a mutant.
    #[test]
    fn cancel_ends_the_done_of_the_same_session_and_its_check_commands() {
        let dir = crate::testutil::temp_dir("done-cancel");
        assert!(matches!(end(&dir, "s-1").unwrap(), Cancelled::Nothing(_)));
        let mut child = holder(&dir, "s-1");
        let pid = child.id();
        let groups = recorded_groups(&dir);
        assert!(groups.iter().all(|&pgid| group_lives(pgid)), "{groups:?}");

        let other = end(&dir, "s-2").unwrap();
        assert!(matches!(other, Cancelled::Nothing(_)));
        assert!(done_running::lock_busy(&dir));
        assert!(child.try_wait().unwrap().is_none());

        // The harness that started the core reaps it when it ends.
        let reaped = std::thread::spawn(move || child.wait());
        let cancelled = end(&dir, "s-1").unwrap();
        assert!(matches!(cancelled, Cancelled::Ended { .. }));
        assert!(reaped.join().unwrap().is_ok());
        assert!(!adlc_packs::command::process_lives(pid, None));
        let waited = Instant::now();
        while groups.iter().any(|&pgid| group_lives(pgid)) {
            assert!(waited.elapsed() < Duration::from_secs(10), "{groups:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(recorded_groups(&dir).is_empty());
        assert_eq!(done_running::running_step(&dir), None);

        let restored = reply(&cancelled, Ok(Some("src/lib.rs".into())));
        assert_eq!(restored["cancelled"], true, "{restored}");
        assert_eq!(restored["restored"], "src/lib.rs", "{restored}");
        let kept = reply(
            &cancelled,
            Err(Refusal::new("mutant-leftover", "Changed.", "Restore it.")),
        );
        assert_eq!(kept["leftover"]["code"], "mutant-leftover", "{kept}");
        assert_eq!(kept["restored"], Value::Null, "{kept}");
        drop(cancelled);
        assert!(matches!(end(&dir, "s-1").unwrap(), Cancelled::Nothing(_)));
    }
}
