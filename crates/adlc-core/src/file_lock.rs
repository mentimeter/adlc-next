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

/// Opens or creates the lock file at `path` and waits for its exclusive lock.
/// Never follows a link at `path`.
pub(crate) fn exclusive(path: &std::path::Path) -> std::io::Result<Held> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    file.lock()?;
    Ok(Held::new(file))
}
