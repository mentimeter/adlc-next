//! Bounded test children. Files avoid pipe-buffer and inherited-pipe deadlocks.
use std::{
    fs::{self, File},
    io::{self, Read},
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
// Approved #144 addendum fallback, after the two-full-attempt heavy-group trial:
// https://github.com/mentimeter/adlc-next/issues/144#issuecomment-6895233352
// Its ~133 s planning peak gave ~1.8x at 240 s. Our selected no-group pair
// peaked at 157.491 s (~1.52x); the 180 s goal remains open.
// Windows hosted runners need more time for the same work: a moved-run test timed out at
// 240 s in a manual Windows run. Keep the Unix limit and give Windows more room.
pub const ISOLATED_TIMEOUT: Duration = Duration::from_secs(if cfg!(windows) { 600 } else { 240 });

struct Capture(PathBuf);
impl Capture {
    #[expect(
        clippy::disallowed_methods,
        reason = "a unique temporary folder name reads the system clock"
    )]
    fn new() -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // scratch: allow: Capture removes this folder in Drop, also on Windows.
        let path = std::env::temp_dir().join(format!(
            "adlc-test-command-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }

    fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        let file = File::open(self.0.join(name))?;
        // A descendant may still be writing after its parent was killed.
        // Read a finite snapshot rather than waiting for its end of output.
        let mut bytes = Vec::new();
        let length = file.metadata()?.len();
        file.take(length).read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        // A timed-out descendant can still hold these files open on Windows.
        // Cleanup must not hide the command's timeout with another panic.
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn output(command: &mut Command, input: &[u8], timeout: Duration) -> io::Result<Output> {
    let capture = Capture::new()?;
    fs::write(capture.0.join("stdin"), input)?;
    command
        .stdin(Stdio::from(File::open(capture.0.join("stdin"))?))
        .stdout(Stdio::from(File::create(capture.0.join("stdout"))?))
        .stderr(Stdio::from(File::create(capture.0.join("stderr"))?));
    let label = std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|s| s.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ");
    let spawned = command.spawn();
    // Close the parent's file handles even when spawning fails.
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = spawned?;
    let started = adlc_base::clock::now();
    let deadline = started + timeout;
    let (status, timed_out) = loop {
        match child.try_wait() {
            Ok(Some(status)) => break (status, false),
            Ok(None) if adlc_base::clock::since(started) >= timeout => {
                child.kill()?;
                break (child.wait()?, true);
            }
            Ok(None) => {
                let remaining = deadline.saturating_duration_since(adlc_base::clock::now());
                let pause = adlc_base::clock::poll_slice(Duration::from_millis(10).min(remaining));
                thread::sleep(pause);
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        }
    };
    let stdout = capture.read("stdout")?;
    let stderr = capture.read("stderr")?;
    if timed_out {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "Command `{label}` exceeded its {timeout:?} timeout; killed and reaped the child."
            ),
        ));
    }
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}
