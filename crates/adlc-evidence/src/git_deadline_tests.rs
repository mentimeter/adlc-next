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
