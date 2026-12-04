//! A held file lock that unlocks before its file closes.
//!
//! Closing a file alone does not free its lock while another handle to the same open file
//! exists. A child process that another thread forks holds a copy of every handle until it
//! starts its program. So a guard that only closes its file can leave the lock held after it
//! drops, and the next `lock` or `try_lock` finds the lock busy. Every file lock guard in the
//! core holds a [`Held`], which unlocks explicitly when it drops.
use std::fs::File;

/// A file whose lock this process holds. The drop unlocks the file, then closes it.
pub(crate) struct Held(File);

impl Held {
    /// Wraps a file whose lock the caller has just taken.
    pub(crate) fn new(file: File) -> Self {
        Self(file)
    }

    pub(crate) fn file(&self) -> &File {
        &self.0
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
