#![allow(dead_code)]
//! Moves a manual clock forward after a command writes its start marker.
use std::path::PathBuf;
use std::time::Duration;

/// Moves `clock` forward by `by` after `marker` exists, and joins the helper on drop.
/// A command script writes the marker when it starts, so setup time cannot spend a budget.
pub struct AdvanceAfter(std::thread::JoinHandle<()>);

impl AdvanceAfter {
    pub fn new(clock: &adlc_base::clock::Manual, marker: PathBuf, by: Duration) -> Self {
        Self::new_with_release(clock, marker, by, None)
    }

    /// Also writes `release` after advancing the clock.
    pub fn new_with_release(
        clock: &adlc_base::clock::Manual,
        marker: PathBuf,
        by: Duration,
        release: Option<PathBuf>,
    ) -> Self {
        let clock = clock.clone();
        let handle = std::thread::spawn(move || {
            let limit = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while !marker.exists() {
                if std::time::Instant::now() >= limit {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            clock.advance(by);
            if let Some(release) = release {
                let _ = std::fs::write(release, "go");
            }
        });
        Self(handle)
    }
}

impl Drop for AdvanceAfter {
    fn drop(&mut self) {
        let handle = std::mem::replace(&mut self.0, std::thread::spawn(|| {}));
        let _ = handle.join();
    }
}

/// Advances `clock` by `by` once every marker exists, and joins the helper on drop.
pub struct AdvanceAfterAll(std::thread::JoinHandle<()>);

impl AdvanceAfterAll {
    pub fn new(clock: &adlc_base::clock::Manual, markers: Vec<PathBuf>, by: Duration) -> Self {
        let clock = clock.clone();
        let handle = std::thread::spawn(move || {
            let limit = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while !markers.iter().all(|marker| marker.exists()) {
                if std::time::Instant::now() >= limit {
                    return;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            clock.advance(by);
        });
        Self(handle)
    }
}

impl Drop for AdvanceAfterAll {
    fn drop(&mut self) {
        let handle = std::mem::replace(&mut self.0, std::thread::spawn(|| {}));
        let _ = handle.join();
    }
}

/// Advances `clock` by `by` each time a new line appears in `marker`. The helper stops on drop.
pub struct AdvanceEach {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl AdvanceEach {
    pub fn new(clock: &adlc_base::clock::Manual, marker: PathBuf, by: Duration) -> Self {
        use std::sync::atomic::{AtomicBool, Ordering};
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let clock = clock.clone();
        let handle = std::thread::spawn(move || {
            let mut seen = 0usize;
            let limit = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while !stop_flag.load(Ordering::Relaxed) {
                if let Ok(text) = std::fs::read_to_string(&marker) {
                    let lines = text.lines().count();
                    if lines > seen {
                        seen = lines;
                        clock.advance(by);
                    }
                }
                if std::time::Instant::now() >= limit {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        Self {
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for AdvanceEach {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}
