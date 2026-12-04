//! One way to replace a file so that a reader sees the whole old file or the whole new one.
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

/// Replace `path` with `bytes` through `<name>.tmp` in the same folder.
///
/// - A leftover `<name>.tmp` is removed first, then the temporary file is opened with
///   `create_new`, so a link planted at its name is never followed.
/// - The bytes are synced before the rename, and the folder is synced after it where the
///   platform allows.
/// - On an error, `path` keeps its old content. A temporary file left behind names the failed
///   write, and the next write removes it.
///
/// Two writers of the same file must hold a lock: they share the temporary name.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} names no file in a folder", path.display()),
        ));
    };
    let mut temp = name.to_os_string();
    temp.push(".tmp");
    let temp = dir.join(temp);
    match std::fs::remove_file(&temp) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    // Windows needs the handle closed before a rename.
    drop(file);
    // `rename` replaces an existing file on every platform Rust supports.
    std::fs::rename(&temp, path)?;
    sync_dir(dir);
    Ok(())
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
}
