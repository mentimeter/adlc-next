//! Check command groups that a killed core leaves behind (contract §13).
#![cfg(target_os = "linux")]
use crate::evidence_repo;
use crate::support;
use adlc_packs::command::{
    GROUP_TOKEN_ENV, GROUPS_DIR, Limits, end_recorded_groups, recording_groups_in, run,
};
use serde_json::json;
use std::{
    os::unix::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

const CORE_ENV: &str = "ADLC_PACKS_TEST_CORE";

/// Dead, or a zombie that no parent reaps.
fn gone(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => true,
        Ok(stat) => stat[stat.rfind(')').unwrap() + 1..]
            .trim_start()
            .starts_with('Z'),
    }
}

/// Whether `SIGKILL` is pending for `pid`, so it ends as soon as it runs. A missing process
/// counts as pending.
fn kill_pending(pid: u32) -> bool {
    const SIGKILL_BIT: u64 = 1 << 8;
    let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status")) else {
        return true;
    };
    status.lines().any(|line| {
        ["SigPnd:", "ShdPnd:"].iter().any(|name| {
            line.strip_prefix(name).is_some_and(|mask| {
                u64::from_str_radix(mask.trim(), 16).is_ok_and(|mask| mask & SIGKILL_BIT != 0)
            })
        })
    })
}

fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = adlc_base::clock::now() + Duration::from_secs(20);
    while !ready() {
        assert!(adlc_base::clock::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn read_pid(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn records(run_dir: &Path) -> usize {
    std::fs::read_dir(run_dir.join(GROUPS_DIR)).map_or(0, |entries| entries.count())
}

#[test]
fn killing_the_core_during_a_check_leaves_no_child() {
    if let Some(top) = std::env::var_os(CORE_ENV) {
        // The core: run one long check command, then wait to be killed.
        let top = Path::new(&top);
        let limits = Limits {
            timeout: Duration::from_secs(120),
            ..Limits::default()
        };
        let _ = recording_groups_in(&top.join("run"), || run(top, "./long", &limits));
        return;
    }
    let top = support::scratch("core-killed");
    evidence_repo::write_executable(
        &top.join("long"),
        "#!/bin/sh\nsleep 120 &\necho $! > background.tmp && mv background.tmp background\necho $$ > leader.tmp && mv leader.tmp leader\nwait\n",
        0o755,
    );
    let run_dir = top.join("run");
    let mut core = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "process_groups::killing_the_core_during_a_check_leaves_no_child",
            "--nocapture",
        ])
        .env(CORE_ENV, &*top)
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    wait_until("the check command started", || {
        top.join("leader").exists() && top.join("background").exists()
    });
    let leader = read_pid(&top.join("leader")).unwrap();
    let background = read_pid(&top.join("background")).unwrap();
    assert_eq!(records(&run_dir), 1, "the run folder records the group");

    core.kill().unwrap();
    core.wait().unwrap();

    // The parent-death signal ends the command that the core started.
    wait_until("the leader ended with the core", || gone(leader));
    // The group's watchdog ends a process that the command started, with no
    // later request.
    wait_until("the background process ended with the core", || {
        gone(background)
    });

    // The next done or stop finds no living group and removes the record.
    assert!(end_recorded_groups(&run_dir).is_empty());
    assert_eq!(records(&run_dir), 0);
}

#[test]
fn killing_the_core_ends_the_background_children_of_a_check() {
    if let Some(top) = std::env::var_os(CORE_ENV) {
        // The core: run one check command, then wait to be killed.
        let limits = Limits {
            timeout: Duration::from_secs(120),
            ..Limits::default()
        };
        let _ = run(Path::new(&top), "./check", &limits);
        return;
    }
    let top = support::scratch("core-killed-background");
    evidence_repo::write_executable(
        &top.join("check"),
        "#!/bin/sh\nsh -c 'echo $$ > first.tmp && mv first.tmp first; exec sleep 312' &\nsh -c 'echo $$ > second.tmp && mv second.tmp second; exec sleep 313' &\nwait\n",
        0o755,
    );
    let mut core = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "process_groups::killing_the_core_ends_the_background_children_of_a_check",
            "--nocapture",
        ])
        .env(CORE_ENV, &*top)
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    wait_until("the check started both sleeps", || {
        top.join("first").exists() && top.join("second").exists()
    });
    let first = read_pid(&top.join("first")).unwrap();
    let second = read_pid(&top.join("second")).unwrap();

    core.kill().unwrap();
    core.wait().unwrap();

    // No run folder and no later request: only the watchdog can end them.
    wait_until("the first sleep ended with the core", || gone(first));
    wait_until("the second sleep ended with the core", || gone(second));
}

#[test]
fn a_command_that_ends_leaves_its_background_children() {
    // The watchdog acts only when the core ends. A command that ends under the
    // core's control keeps its old effect on the processes it started.
    let top = support::scratch("command-ends-background");
    evidence_repo::write_executable(
        &top.join("check"),
        "#!/bin/sh\nsleep 120 </dev/null >/dev/null 2>&1 &\necho $! > background\n",
        0o755,
    );
    let ran = run(&top, "./check", &Limits::default()).unwrap();
    assert!(ran.passed(), "{}", ran.tail);
    let background = read_pid(&top.join("background")).unwrap();
    // `run` waits for the watchdog to exit, so a kill from it is already sent: the process is
    // gone, or the kill is pending.
    let alive = !gone(background) && !kill_pending(background);
    let _ = Command::new("/bin/kill")
        .args(["-s", "KILL", &background.to_string()])
        .status();
    assert!(alive, "the watchdog ended a group whose command ended");
}

/// A group of its own with a token, as a check command has.
fn group_with_token(token: &str) -> Child {
    Command::new("sleep")
        .arg("120")
        .env(GROUP_TOKEN_ENV, token)
        .process_group(0)
        .stdin(Stdio::null())
        .spawn()
        .unwrap()
}

fn dead_pid() -> u32 {
    let mut child = Command::new("true").spawn().unwrap();
    child.wait().unwrap();
    child.id()
}

fn write_record(run_dir: &Path, pgid: u32, token: &str, core: u32) {
    let groups = run_dir.join(GROUPS_DIR);
    std::fs::create_dir_all(&groups).unwrap();
    let record =
        json!({"pgid": pgid, "token": token, "started": 0, "core": core, "coreStart": null});
    std::fs::write(groups.join(format!("{pgid}.json")), record.to_string()).unwrap();
}

struct Reap(Child);
impl Drop for Reap {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_group_that_the_run_did_not_record_stays() {
    let top = support::scratch("group-not-recorded");
    let run_dir = top.join("run");
    let mut other = Reap(group_with_token("another-token"));
    write_record(&run_dir, other.0.id(), "the-recorded-token", dead_pid());
    assert!(end_recorded_groups(&run_dir).is_empty());
    assert!(
        other.0.try_wait().unwrap().is_none(),
        "an unrecorded group ended"
    );
    assert_eq!(
        records(&run_dir),
        0,
        "the record that names no group is removed"
    );
}

#[test]
fn a_group_whose_core_still_runs_stays_with_its_record() {
    let top = support::scratch("group-core-runs");
    let run_dir = top.join("run");
    let mut group = Reap(group_with_token("live-core-token"));
    write_record(
        &run_dir,
        group.0.id(),
        "live-core-token",
        std::process::id(),
    );
    assert!(end_recorded_groups(&run_dir).is_empty());
    assert!(
        group.0.try_wait().unwrap().is_none(),
        "a living core's group ended"
    );
    assert_eq!(records(&run_dir), 1);
}

#[test]
fn a_command_that_ends_removes_its_record() {
    let top = support::scratch("group-record-removed");
    let run_dir = top.join("run");
    // The core writes the record after the command starts, because the record holds the
    // command's process id. Inside a run folder the command waits briefly for its record,
    // then lists it while the command still runs. Outside a run folder it waits for nothing.
    evidence_repo::write_executable(
        &top.join("check"),
        &format!(
            "#!/bin/sh\nif [ -n \"${GROUP_TOKEN_ENV}\" ]; then\n  i=0\n  while [ -z \"$(ls run/{GROUPS_DIR} 2>/dev/null)\" ] && [ $i -lt 200 ]; do sleep 0.005; i=$((i + 1)); done\n  ls run/{GROUPS_DIR} > seen\nfi\nprintenv {GROUP_TOKEN_ENV}\n"
        ),
        0o755,
    );
    let ran = recording_groups_in(&run_dir, || run(&top, "./check", &Limits::default())).unwrap();
    assert!(ran.passed(), "{}", ran.tail);
    assert!(!ran.tail.trim().is_empty(), "the command has no token");
    let seen = std::fs::read_to_string(top.join("seen")).unwrap();
    assert!(seen.trim().ends_with(".json"), "{seen}");
    assert_eq!(records(&run_dir), 0);
    // Outside a run folder, a command has no record and no token.
    let ran = run(&top, "./check", &Limits::default()).unwrap();
    assert!(ran.tail.trim().is_empty(), "{}", ran.tail);
}
