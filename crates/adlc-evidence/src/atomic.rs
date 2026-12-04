//! One way to replace a file so that a reader sees the whole old file or the whole new one.
use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// The start of every temporary file name. The name does not hold the target's name, so a
/// target name of up to 255 bytes still gets a temporary file.
const TEMP_PREFIX: &str = ".adlc-write-";
const TEMP_SUFFIX: &str = ".tmp";

/// A temporary file older than this belongs to a writer that stopped. A live writer holds its
/// temporary file for the time of one write and sync.
const STALE_AFTER: Duration = Duration::from_secs(60 * 60);

/// Replace `path` with `bytes` through a new temporary file in the same folder.
///
/// - The temporary file is `.adlc-write-<pid>-<n>.tmp`, where `<n>` counts the writes of this
///   process. It is opened with `create_new`, so a link planted at its name is never followed,
///   and two writers never share one. Concurrent writers of one file do not need a lock: the
///   last rename wins and each reader sees one whole file.
/// - A leftover `<name>.tmp` from a failed write is removed first. A path there that cannot be
///   removed, such as a folder, fails the write.
/// - The bytes are synced before the rename, and the folder is synced after it where the
///   platform allows.
/// - On an error, `path` keeps its old content. The temporary file moves to `<name>.tmp` to
///   name the failed write, and the next write removes it. Where that move fails, the temporary
///   file is removed.
/// - Once per folder and process, temporary files older than one hour are removed. They belong
///   to a writer that stopped before its rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} names no file in a folder", path.display()),
        ));
    };
    let mut failed = name.to_os_string();
    failed.push(TEMP_SUFFIX);
    let failed = dir.join(failed);
    match std::fs::remove_file(&failed) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let (temp, mut file) = create_temp(dir)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        // Windows needs the handle closed before a rename.
        drop(file);
        // `rename` replaces an existing file on every platform Rust supports.
        std::fs::rename(&temp, path)
    })();
    if let Err(error) = result {
        // `rename` does not follow a link at `failed`; it replaces the link itself.
        if std::fs::rename(&temp, &failed).is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        return Err(error);
    }
    sync_dir(dir);
    sweep_once(dir);
    Ok(())
}

/// A new temporary file in `dir` with a name no other writer uses.
fn create_temp(dir: &Path) -> io::Result<(PathBuf, File)> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    loop {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = dir.join(format!("{TEMP_PREFIX}{pid}-{n}{TEMP_SUFFIX}"));
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => return Ok((temp, file)),
            // A stopped process with the same id left this name. Take the next one.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
}

/// Removes stale temporary files in `dir`, at most once per folder and process. Best effort.
fn sweep_once(dir: &Path) {
    static SWEPT: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
    let first = SWEPT
        .lock()
        .map(|mut swept| swept.insert(dir.to_path_buf()))
        .unwrap_or(false);
    if first {
        sweep(dir, SystemTime::now());
    }
}

/// Removes the temporary files in `dir` that were last written before `now - STALE_AFTER`.
fn sweep(dir: &Path, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_str().is_some_and(is_temp_name) {
            continue;
        }
        let stale = entry
            .metadata()
            .ok()
            .filter(std::fs::Metadata::is_file)
            .and_then(|meta| meta.modified().ok())
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > STALE_AFTER);
        if stale {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Whether `name` has the form `.adlc-write-<pid>-<n>.tmp`.
fn is_temp_name(name: &str) -> bool {
    let Some(middle) = name
        .strip_prefix(TEMP_PREFIX)
        .and_then(|rest| rest.strip_suffix(TEMP_SUFFIX))
    else {
        return false;
    };
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    middle
        .split_once('-')
        .is_some_and(|(pid, n)| digits(pid) && digits(n))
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

    use adlc_conformance::fixture::Scratch;

    fn scratch(label: &str) -> Scratch {
        Scratch::temp(&format!("atomic-{label}"))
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
    }

    #[test]
    fn a_failed_rename_keeps_the_old_target_and_the_next_write_clears_the_leftover() {
        let dir = scratch("fail");
        // A folder at the target makes the rename fail.
        std::fs::create_dir_all(dir.join("value.json").join("inner")).unwrap();
        assert!(write_atomic(&dir.join("value.json"), b"new").is_err());
        assert!(dir.join("value.json/inner").is_dir());
        assert_eq!(names(&dir), ["value.json", "value.json.tmp"]);
        std::fs::remove_dir_all(dir.join("value.json")).unwrap();
        write_atomic(&dir.join("value.json"), b"new").unwrap();
        assert_eq!(names(&dir), ["value.json"]);
        let missing = dir.join("missing").join("value.json");
        assert_eq!(
            write_atomic(&missing, b"x").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn concurrent_writers_without_a_lock_never_fail_or_mix_their_bytes() {
        let dir = scratch("concurrent");
        let path = dir.join("value.json");
        let bodies: Vec<Vec<u8>> = (0..4u8).map(|t| vec![b'a' + t; 64 * 1024]).collect();
        std::thread::scope(|scope| {
            let workers: Vec<_> = bodies
                .iter()
                .map(|body| {
                    let path = &path;
                    scope.spawn(move || {
                        (0..300)
                            .filter_map(|_| write_atomic(path, body).err())
                            .map(|error| error.to_string())
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            let readers = scope.spawn(|| {
                for _ in 0..300 {
                    if let Ok(read) = std::fs::read(&path) {
                        assert!(bodies.contains(&read), "a reader saw mixed bytes");
                    }
                }
            });
            let errors: Vec<String> = workers
                .into_iter()
                .flat_map(|worker| worker.join().unwrap())
                .collect();
            readers.join().unwrap();
            assert!(
                errors.is_empty(),
                "{} errors: {:?}",
                errors.len(),
                &errors[..1]
            );
        });
        assert!(bodies.contains(&std::fs::read(&path).unwrap()));
        assert_eq!(names(&dir), ["value.json"]);
    }

    #[test]
    fn a_folder_at_the_failed_write_name_fails_the_write_and_keeps_the_target() {
        let dir = scratch("failed-name-folder");
        write_atomic(&dir.join("value.json"), b"new").unwrap();
        std::fs::create_dir(dir.join("value.json.tmp")).unwrap();
        assert!(write_atomic(&dir.join("value.json"), b"newer").is_err());
        assert_eq!(std::fs::read(dir.join("value.json")).unwrap(), b"new");
        assert_eq!(names(&dir), ["value.json", "value.json.tmp"]);
    }

    #[test]
    fn a_long_target_name_still_gets_a_temporary_file() {
        let dir = scratch("long-name");
        let path = dir.join("a".repeat(250));
        write_atomic(&path, b"x").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"x");
    }

    #[test]
    fn sweep_removes_only_stale_temporary_files() {
        let dir = scratch("sweep");
        let stale = dir.join(".adlc-write-123-4.tmp");
        let fresh = dir.join(".adlc-write-123-5.tmp");
        let other = dir.join(".adlc-write-x-1.tmp");
        for path in [&stale, &fresh, &other] {
            std::fs::write(path, "partial").unwrap();
        }
        let old = SystemTime::now() - STALE_AFTER - Duration::from_secs(60);
        for path in [&stale, &other] {
            let file = OpenOptions::new().write(true).open(path).unwrap();
            file.set_modified(old).unwrap();
        }
        sweep(&dir, SystemTime::now());
        assert_eq!(
            names(&dir),
            [".adlc-write-123-5.tmp", ".adlc-write-x-1.tmp"]
        );
        // A write sweeps its folder once.
        std::fs::OpenOptions::new()
            .write(true)
            .open(&fresh)
            .unwrap()
            .set_modified(old)
            .unwrap();
        write_atomic(&dir.join("value.json"), b"x").unwrap();
        assert_eq!(names(&dir), [".adlc-write-x-1.tmp", "value.json"]);
    }
}
