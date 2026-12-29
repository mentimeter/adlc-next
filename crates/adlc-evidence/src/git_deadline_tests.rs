#[cfg(unix)]
use std::process::Command;
use std::time::{Duration, Instant};

/// Set in the child test process that stands in for a core that ends while git runs. The value
/// is the folder for the stand-in git's process id files.
#[cfg(unix)]
const ENDING_CORE: &str = "ADLC_TEST_GIT_ENDING_CORE";

/// A stand-in for git. `$0` is the subcommand that the runner sees. It writes its own process id
/// to `$1/git` and the id of a helper that it starts, as `git-remote-https` would be, to
/// `$1/helper`. Both wait for the release file `$1/release`.
#[cfg(unix)]
const STAND_IN: &str = "( while [ ! -e \"$1/release\" ]; do /bin/sleep 0.02; done ) & echo $! > \"$1/helper.tmp\"; mv \"$1/helper.tmp\" \"$1/helper\"; echo $$ > \"$1/git.tmp\"; mv \"$1/git.tmp\" \"$1/git\"; while [ ! -e \"$1/release\" ]; do /bin/sleep 0.02; done";

#[cfg(unix)]
fn stand_in(subcommand: &str, dir: &std::path::Path) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", STAND_IN, subcommand]).arg(dir);
    command
}

/// The process ids that the stand-in wrote to `dir`, once both files are there.
#[cfg(unix)]
fn stand_in_ids(dir: &std::path::Path) -> Vec<(&'static str, String)> {
    let started = Instant::now();
    loop {
        let read = |name| std::fs::read_to_string(dir.join(name)).ok();
        if let (Some(git), Some(helper)) = (read("git"), read("helper")) {
            return vec![("git", git.trim().into()), ("helper", helper.trim().into())];
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the stand-in git did not start"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Whether process `pid` has ended within a few seconds. With `reaped`, it must also be reaped:
/// the runner reaps the git that it started. An orphan may stay a zombie, because in a container
/// nothing may reap it.
#[cfg(unix)]
fn ends(pid: &str, reaped: bool) -> bool {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(5) {
        let state = Command::new("ps")
            .args(["-o", "stat=", "-p", pid])
            .output()
            .unwrap();
        let state = String::from_utf8_lossy(&state.stdout);
        if state.trim().is_empty() || !reaped && state.trim_start().starts_with('Z') {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// When ADLC stops waiting for git, or ends, git ends. A network git (`ls-remote`, `fetch` or
/// `push`) ends with every helper that it started. A local git keeps the plain kill of git.
#[cfg(unix)]
#[test]
fn a_git_that_the_core_stops_waiting_for_leaves_no_process() {
    if let Some(dir) = std::env::var_os(ENDING_CORE) {
        // The ending core: run the stand-in until the parent test kills this process.
        let mut command = stand_in("ls-remote", std::path::Path::new(&dir));
        let deadline = Instant::now() + Duration::from_secs(60);
        let _ = crate::with_git_deadline(Some(deadline), || crate::git_output(&mut command, &[]));
        unreachable!("the parent test kills this core");
    }
    enum Stop {
        Deadline,
        CoreEnds,
    }
    // (name, subcommand that the runner sees, how ADLC stops waiting, processes that must end)
    let rows = [
        (
            "a local git at the deadline",
            "cat-file",
            Stop::Deadline,
            &["git"][..],
        ),
        (
            "a fetch at the deadline",
            "fetch",
            Stop::Deadline,
            &["git", "helper"],
        ),
        (
            "a push at the deadline",
            "push",
            Stop::Deadline,
            &["git", "helper"],
        ),
        (
            "an ls-remote whose core ends",
            "ls-remote",
            Stop::CoreEnds,
            &["git", "helper"],
        ),
    ];
    for (name, subcommand, stop, ending) in rows {
        let dir = adlc_conformance::fixture::Scratch::temp("adlc-git-stop");
        match stop {
            Stop::Deadline => {
                let clock = adlc_base::clock::Manual::new();
                let _guard = clock.install();
                let deadline = adlc_base::clock::now() + Duration::from_secs(60);
                let mut command = stand_in(subcommand, &dir);
                let advance = {
                    let clock = clock.clone();
                    let dir = dir.path.clone();
                    std::thread::spawn(move || {
                        let _ = stand_in_ids(&dir);
                        clock.advance(Duration::from_secs(60));
                    })
                };
                let started = Instant::now();
                let error = crate::with_git_deadline(Some(deadline), || {
                    crate::git_output(&mut command, &[])
                })
                .unwrap_err();
                advance.join().unwrap();
                assert_eq!(error.kind(), std::io::ErrorKind::TimedOut, "{name}");
                // The stand-in waits for a release that this row never writes.
                assert!(
                    started.elapsed() < Duration::from_secs(20),
                    "{name}: {:?}",
                    started.elapsed()
                );
            }
            Stop::CoreEnds => {
                let mut core = Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "git_deadline_tests::a_git_that_the_core_stops_waiting_for_leaves_no_process",
                        "--nocapture",
                    ])
                    .env(ENDING_CORE, &dir.path)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .unwrap();
                stand_in_ids(&dir);
                core.kill().unwrap();
                core.wait().unwrap();
            }
        }
        for (process, pid) in stand_in_ids(&dir) {
            if !ending.contains(&process) {
                // Not this row's check. Leave nothing behind for the next test.
                let _ = Command::new("kill").args(["-9", &pid]).status();
                continue;
            }
            // The runner reaps git when it stops waiting; after ADLC ends, nothing may.
            let reaped = process == "git" && matches!(stop, Stop::Deadline);
            let ended = ends(&pid, reaped);
            if !ended {
                let _ = Command::new("kill").args(["-9", &pid]).status();
            }
            assert!(ended, "{name}: the {process} process {pid} still runs");
        }
    }
}

#[cfg(unix)]
#[test]
fn git_cutoff_is_sticky_across_frames_and_resets_with_scope() {
    crate::with_git_deadline(Some(Instant::now() + Duration::from_millis(150)), || {
        let mut command = Command::new("sh");
        command.args(["-c", "exec sleep 5"]);
        let _ = crate::git_output(&mut command, &[]);
        assert!(crate::git_deadline_expired());
        crate::set_git_deadline(Some(Instant::now() + Duration::from_secs(2)));
        assert!(
            crate::git_deadline_expired(),
            "a later frame must not hide a cutoff"
        );
    });
    crate::with_git_deadline(None, || assert!(!crate::git_deadline_expired()));
}

#[cfg(unix)]
#[test]
fn git_writer_timeout_after_unsuccessful_child_is_an_error() {
    let dir = adlc_conformance::fixture::Scratch::temp("git-writer-timeout");
    let ready = dir.join("ready");
    let release = dir.join("release");
    let done = dir.join("done");
    let pid_file = dir.join("pid");
    let mut command = Command::new("sh");
    // The child writes its pid, then starts a background process that retains stdin but
    // closes the output pipes. The background process writes `ready`, waits for `release`,
    // then exits and closes stdin, leaving nothing behind.
    command
        .args([
            "-c",
            "echo $$ > \"$1/pid.tmp\"; mv \"$1/pid.tmp\" \"$1/pid\"; exec 3<&0; ( : > \"$1/ready\"; while [ ! -e \"$1/release\" ]; do /bin/sleep 0.02; done; exec 0<&- 3<&-; : > \"$1/done\" ) >/dev/null 2>&1 & exit 7",
            "sh",
        ])
        .arg(&dir);
    let input = vec![b'x'; 4 * 1024 * 1024];
    let clock = adlc_base::clock::Manual::new();
    let _guard = clock.install();
    let deadline = adlc_base::clock::now() + Duration::from_secs(60);
    let advance = {
        let clock = clock.clone();
        let pid_file = pid_file.clone();
        std::thread::spawn(move || {
            let started = Instant::now();
            let pid = loop {
                if let Some(pid) = std::fs::read_to_string(&pid_file)
                    .ok()
                    .map(|text| text.trim().to_owned())
                    .filter(|pid| !pid.is_empty())
                {
                    break pid;
                }
                assert!(
                    started.elapsed() < Duration::from_secs(60),
                    "the child did not write its pid"
                );
                std::thread::sleep(Duration::from_millis(5));
            };
            while Command::new("kill")
                .args(["-0", &pid])
                .status()
                .is_ok_and(|status| status.success())
            {
                assert!(
                    started.elapsed() < Duration::from_secs(60),
                    "the child was not reaped"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            clock.advance(Duration::from_secs(60));
        })
    };
    let (result, cut_off) = crate::with_git_deadline(Some(deadline), || {
        let result = crate::git_output(&mut command, &input);
        (result, crate::git_deadline_expired())
    });
    advance.join().unwrap();
    assert!(cut_off, "a timed-out stdin writer must mark the scope");
    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
    let limit = Instant::now() + Duration::from_secs(60);
    while !ready.exists() && Instant::now() < limit {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(ready.exists(), "the background process did not start");
    std::fs::write(&release, "go").unwrap();
    while !done.exists() && Instant::now() < limit {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(done.exists(), "the background process did not end");
}

#[test]
fn git_deadline_scopes_restore_on_unwind_and_are_thread_local() {
    let outer = Instant::now() + Duration::from_secs(10);
    crate::with_git_deadline(Some(outer), || {
        assert_eq!(crate::git_deadline(), Some(outer));
        assert_eq!(
            std::thread::spawn(crate::git_deadline).join().unwrap(),
            None
        );
        let result = std::panic::catch_unwind(|| {
            crate::with_git_deadline(None, || {
                assert_eq!(crate::git_deadline(), None);
                panic!("synthetic unwind");
            });
        });
        assert!(result.is_err());
        assert_eq!(crate::git_deadline(), Some(outer));
    });
    assert_eq!(crate::git_deadline(), None);
}

#[cfg(unix)]
#[test]
fn git_output_disables_optional_locks_only_with_a_deadline() {
    let run = |deadline| {
        let mut command = Command::new("sh");
        command
            .args(["-c", "printf %s \"$GIT_OPTIONAL_LOCKS\""])
            .env("GIT_OPTIONAL_LOCKS", "fixture");
        crate::with_git_deadline(deadline, || crate::git_output(&mut command, &[]))
            .unwrap()
            .stdout
    };
    assert_eq!(run(None), b"fixture");
    assert_eq!(run(Some(Instant::now() + Duration::from_secs(2))), b"0");
}

#[cfg(unix)]
#[test]
fn git_output_without_deadline_preserves_output_and_status() {
    let mut command = Command::new("sh");
    command.args(["-c", "printf out; printf err >&2; exit 7"]);
    let output = crate::with_git_deadline(None, || crate::git_output(&mut command, &[])).unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(output.stdout, b"out");
    assert_eq!(output.stderr, b"err");
}

#[cfg(unix)]
#[test]
fn limited_output_kills_and_reaps_a_child_that_writes_too_much() {
    for deadline in [None, Some(Instant::now() + Duration::from_secs(20))] {
        let dir = adlc_conformance::fixture::Scratch::temp("adlc-git-limit");
        let marker = dir.join("pid");
        let mut command = Command::new("sh");
        command
            .arg("-c")
            .arg("echo $$ > \"$1\"; exec yes synthetic")
            .arg("sh")
            .arg(&marker);
        let started = Instant::now();
        let (error, cut_off) = crate::with_git_deadline(deadline, || {
            let error = crate::git_output_limited(&mut command, &[], 4096).unwrap_err();
            (error, crate::git_deadline_expired())
        });
        assert_eq!(error.kind(), std::io::ErrorKind::FileTooLarge);
        assert!(!cut_off, "a size limit is not a timeout");
        assert!(started.elapsed() < Duration::from_secs(10));
        let pid = std::fs::read_to_string(&marker).unwrap();
        let alive = Command::new("kill")
            .args(["-0", pid.trim()])
            .status()
            .unwrap();
        std::fs::remove_file(marker).unwrap();
        assert!(!alive.success(), "child {pid} is still alive");
    }
}

#[cfg(unix)]
#[test]
fn limited_output_keeps_output_within_the_limit_and_feeds_input() {
    for deadline in [None, Some(Instant::now() + Duration::from_secs(20))] {
        let mut command = Command::new("sh");
        command.args(["-c", "cat; printf err >&2; exit 3"]);
        let output = crate::with_git_deadline(deadline, || {
            crate::git_output_limited(&mut command, b"exactly", 7)
        })
        .unwrap();
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(output.stdout, b"exactly");
        assert_eq!(output.stderr, b"err");
    }
}

/// Runs `run` on a thread and fails, instead of hanging, when it does not finish in time.
fn finishes<T: Send + 'static>(run: impl FnOnce() -> T + Send + 'static) -> T {
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(run());
    });
    receive
        .recv_timeout(Duration::from_secs(120))
        .expect("git stalled on a large stdin batch: both pipes filled")
}

/// A batch much larger than a pipe buffer, which answers one line per input line. Writing
/// all input before reading any output stalls once both pipes are full.
#[test]
fn a_large_stdin_batch_does_not_stall_with_or_without_a_deadline() {
    let repo = adlc_conformance::fixture::Scratch::temp("git-large-batch");
    adlc_conformance::test_env::git_in(&repo, &["init", "--quiet"]).unwrap();
    const LINES: usize = 50_000;
    let mut input = Vec::with_capacity(LINES * 41);
    for n in 0..LINES {
        input.extend_from_slice(format!("{n:040x}\n").as_bytes());
    }
    let input = std::sync::Arc::new(input);
    for (timed, untimed) in [(false, false), (true, false), (true, true)] {
        let (repo, input) = (repo.to_path_buf(), input.clone());
        let output = finishes(move || {
            let mut command = crate::git_read_command(&repo).unwrap();
            command.args(["cat-file", "--batch-check"]);
            let deadline = timed.then(|| Instant::now() + Duration::from_secs(90));
            crate::with_git_deadline(deadline, || {
                if untimed {
                    crate::git_output_untimed(&mut command, &input)
                } else {
                    crate::git_output(&mut command, &input)
                }
            })
        })
        .unwrap();
        assert!(output.status.success(), "{:?}", output.status);
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(text.lines().count(), LINES);
        assert!(text.lines().all(|line| line.ends_with(" missing")));
        assert!(text.len() > 1 << 20, "the answer must outgrow a pipe");
    }
}

/// A child that exits without reading its input returns its own output and status.
#[cfg(unix)]
#[test]
fn a_child_that_ignores_a_large_input_keeps_its_own_answer() {
    let output = finishes(|| {
        let mut command = Command::new("sh");
        command.args(["-c", "printf no >&2; exit 5"]);
        crate::with_git_deadline(None, || {
            crate::git_output(&mut command, &vec![b'x'; 4 << 20])
        })
    })
    .unwrap();
    assert_eq!(output.status.code(), Some(5));
    assert_eq!(output.stderr, b"no");
}
