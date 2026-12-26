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
            let limit = std::time::Instant::now() + Duration::from_secs(20);
            while !marker.exists() {
                if std::time::Instant::now() >= limit {
                    return;
                }
                std::thread::sleep(Duration::from_millis(2));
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
