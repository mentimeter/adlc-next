use std::process::Command;
use std::time::{Duration, Instant};

#[cfg(unix)]
#[test]
fn git_deadline_kills_and_reaps_the_child() {
    let dir = adlc_conformance::fixture::Scratch::temp("adlc-git-deadline");
    let marker = dir.join("pid");
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg("echo $$ > \"$1\"; exec sleep 30")
        .arg("sh")
        .arg(&marker);
    let started = Instant::now();
    let error = crate::with_git_deadline(Some(started + Duration::from_millis(300)), || {
        crate::git_output(&mut command, &[])
    })
    .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    // The child sleeps 30 s. The bound leaves room for a loaded host; the kill is checked below.
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
    let pid = std::fs::read_to_string(&marker).unwrap();
    let alive = Command::new("kill")
        .args(["-0", pid.trim()])
        .status()
        .unwrap();
    std::fs::remove_file(marker).unwrap();
    assert!(!alive.success(), "timed-out child {pid} is still alive");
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
    let mut command = Command::new("sh");
    // The background process retains stdin but closes the output pipes. It exits
    // on its own, so this test leaves no long-lived process behind.
    command.args(["-c", "exec 3<&0; sleep 2 >/dev/null 2>&1 & exit 7"]);
    let input = vec![b'x'; 4 * 1024 * 1024];
    let (result, cut_off) =
        crate::with_git_deadline(Some(Instant::now() + Duration::from_millis(250)), || {
            let result = crate::git_output(&mut command, &input);
            (result, crate::git_deadline_expired())
        });
    std::thread::sleep(Duration::from_millis(2200));
    assert!(cut_off, "a timed-out stdin writer must mark the scope");
    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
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
    let init = adlc_conformance::test_env::git()
        .args(["init", "--quiet"])
        .current_dir(&*repo)
        .status()
        .unwrap();
    assert!(init.success());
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
        assert!(
            text.len() > 1 << 20,
            "the answer must outgrow a pipe"
        );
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
