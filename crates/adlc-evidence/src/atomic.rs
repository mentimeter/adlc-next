//! One way to replace a file so that a reader sees the whole old file or the whole new one.
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Replace `path` with `bytes` through a temporary file in the same folder.
///
/// - A leftover `<name>.tmp` from an older writer is removed first.
/// - The temporary file is new (`create_new`), so a link planted at its name is never followed.
///   Its name holds the process id and a counter, so two writers never share one.
/// - The bytes are synced before the rename, and the folder is synced after it where the
///   platform allows.
/// - On an error, the temporary file is removed and `path` keeps its old content.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} names no file in a folder", path.display()),
        ));
    };
    let mut leftover = name.to_os_string();
    leftover.push(".tmp");
    match std::fs::remove_file(dir.join(&leftover)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let temp = temp_path(dir, name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    // Windows needs the handle closed before a rename or a removal.
    drop(file);
    // `rename` replaces an existing file on every platform Rust supports.
    let result = written.and_then(|()| std::fs::rename(&temp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
        return result;
    }
    sync_dir(dir);
    Ok(())
}

fn temp_path(dir: &Path, name: &std::ffi::OsStr) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut temp = name.to_os_string();
    temp.push(format!(
        ".{}-{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    dir.join(temp)
}

/// Make a rename durable where the platform allows it. Best effort: a folder cannot be
/// opened this way on Windows.
pub fn sync_dir(dir: &Path) {
    if let Ok(handle) = File::open(dir) {
        let _ = handle.sync_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "adlc-atomic-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn replaces_the_file_and_leaves_no_temporary_file() {
        let dir = scratch("replace");
        let path = dir.join("value.json");
        write_atomic(&path, b"one").unwrap();
        write_atomic(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        assert_eq!(names(&dir), ["value.json"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_a_link_at_the_temporary_name() {
        let dir = scratch("link");
        let outside = dir.join("outside.json");
        std::fs::write(&outside, "keep").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("value.json.tmp")).unwrap();
        write_atomic(&dir.join("value.json"), b"new").unwrap();
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
        let meta = std::fs::symlink_metadata(dir.join("value.json")).unwrap();
        assert!(meta.file_type().is_file());
        assert_eq!(names(&dir), ["outside.json", "value.json"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failed_rename_keeps_the_old_file_and_removes_the_temporary_file() {
        let dir = scratch("fail");
        // A folder at the target makes the rename fail.
        std::fs::create_dir_all(dir.join("value.json").join("inner")).unwrap();
        assert!(write_atomic(&dir.join("value.json"), b"new").is_err());
        assert!(dir.join("value.json/inner").is_dir());
        assert_eq!(names(&dir), ["value.json"]);
        let missing = dir.join("missing").join("value.json");
        assert_eq!(
            write_atomic(&missing, b"x").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn concurrent_writers_each_leave_a_whole_file() {
        let dir = scratch("concurrent");
        let path = dir.join("value.json");
        let writers: Vec<_> = (0..8u8)
            .map(|n| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for _ in 0..20 {
                        write_atomic(&path, &[n; 4096]).unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 4096);
        assert!(bytes.iter().all(|b| *b == bytes[0]));
        assert_eq!(names(&dir), ["value.json"]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
