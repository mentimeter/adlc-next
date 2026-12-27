//! Fixture folders that a test binary builds once and that each test copies.
//!
//! nextest runs each test in its own process, so a template lives on disk. It is in a folder
//! under Cargo's temporary target folder, named after the test binary and its build time, so a
//! rebuilt binary builds its templates again. A process that finds no template takes a lock file
//! for it, so other processes wait instead of building it too. It builds the template in a
//! private folder and renames the folder into place, so a reader never sees half a template.
//!
//! Each process holds a shared lock on the use lock file of its build while it runs. A process
//! that builds a template removes the templates of the other builds of its test binary that no
//! process holds, so old templates do not collect on disk.
//!
//! A test never writes into a template. It copies the template with [`copy`] and works in the
//! copy. [`digest`] proves that a test left a template unchanged.
#![allow(dead_code)]
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

/// A prepared fixture folder. Read it or copy it, never write to it.
pub struct Template {
    /// The fixture folder.
    pub path: PathBuf,
    /// The text that the build returned, such as the commit ids that the fixture made.
    pub note: String,
}

/// The template `name` of this test binary, built by `build` on first use.
///
/// `name` must be one plain folder name, and it must name everything that the build depends
/// on, also the files that the build reads at run time: a change to such a file does not
/// rebuild the test binary, so a name without it would give the old template. [`digest`] of
/// a source folder can go into the name. `build` gets an empty folder and fills it. It must not write the folder's own path
/// into a file, because the folder moves after the build. A git repository qualifies: git
/// keeps no absolute path for its own work tree. `build` returns a note that the template
/// keeps. No other process may write a folder that `build` copies. In a git repository, turn
/// off automatic maintenance: a commit starts it, and it goes on in the background.
pub fn prepared(name: &str, build: impl FnOnce(&Path) -> String) -> Template {
    let exe = std::env::current_exe().unwrap();
    let built = std::fs::metadata(&exe)
        .and_then(|meta| meta.modified())
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let binary = exe.file_stem().unwrap().to_string_lossy();
    // scratch: allow; one folder of templates for each test binary build, reused by its test processes.
    let target_tmp = exe
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(|target| target.join("tmp"));
    let tmp = target_tmp
        .as_deref()
        .unwrap_or_else(|| Path::new("target/tmp"));
    // The lock ends when the process ends.
    static USE: OnceLock<File> = OnceLock::new();
    USE.get_or_init(|| in_use(tmp, &binary, built));
    prepared_in(tmp, &binary, built, name, build)
}

/// The template `name` of the build `built` of the test binary `binary`, in the folder `tmp`.
/// The caller holds the lock of [`in_use`] for the build. [`prepared`] gives the values of this
/// test binary.
pub fn prepared_in(
    tmp: &Path,
    binary: &str,
    built: u128,
    name: &str,
    build: impl FnOnce(&Path) -> String,
) -> Template {
    let root = tmp.join(format!("templates-{binary}-{built}"));
    let folder = root.join(name);
    let note = folder.join("note");
    if !note.is_file() {
        std::fs::create_dir_all(&root).unwrap();
        // The lock ends when the file closes, also when the build panics or the process ends.
        // No truncation: Windows can refuse to truncate a file that another process locked.
        let lock = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(root.join(format!(".{name}.lock")))
            .unwrap();
        lock.lock().unwrap();
        if note.is_file() {
            // Another process built the template while this one waited.
            return read(&folder);
        }
        remove_other_builds(tmp, binary, built);
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let staged = Staged(root.join(format!(
            ".{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )));
        // A build that was killed can leave this folder behind, and a later process can get the
        // same id.
        let _ = std::fs::remove_dir_all(&staged.0);
        std::fs::create_dir_all(staged.0.join("tree")).unwrap();
        let text = build(&staged.0.join("tree"));
        std::fs::write(staged.0.join("note"), text).unwrap();
        std::fs::rename(&staged.0, &folder).unwrap();
        std::mem::forget(staged);
    }
    read(&folder)
}

/// A shared lock on the use lock file of the build `built` of the test binary `binary`. While
/// the file stays open, no process of another build removes the templates of this build. Take
/// it before the first read of a template of the build.
pub fn in_use(tmp: &Path, binary: &str, built: u128) -> File {
    let path = tmp.join(format!("templates-{binary}-{built}.lock"));
    std::fs::create_dir_all(tmp).unwrap();
    loop {
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .unwrap();
        file.lock_shared().unwrap();
        // While this process waited, a process of another build can remove this file and the
        // templates. A lock on a removed file keeps nothing, so open the file again.
        if is_named(&file, &path) {
            return file;
        }
    }
}

/// Removes the templates of the other builds of the test binary `binary` that no process uses.
/// A build that a process uses keeps its templates.
fn remove_other_builds(tmp: &Path, binary: &str, built: u128) {
    let prefix = format!("templates-{binary}-");
    let Ok(entries) = std::fs::read_dir(tmp) else {
        return;
    };
    let mut others = std::collections::BTreeSet::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(key) = name.to_str().and_then(|name| name.strip_prefix(&prefix)) else {
            continue;
        };
        let key = key.strip_suffix(".lock").unwrap_or(key);
        // Only digits: the stem of another test binary can start with this prefix.
        if !key.is_empty()
            && key.bytes().all(|byte| byte.is_ascii_digit())
            && key.parse::<u128>().ok() != Some(built)
        {
            others.insert(key.to_owned());
        }
    }
    for key in others {
        let path = tmp.join(format!("{prefix}{key}.lock"));
        let Ok(lock) = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&path)
        else {
            continue;
        };
        // A process of that build holds the lock, or another process removes the build now.
        if lock.try_lock().is_err() || !is_named(&lock, &path) {
            continue;
        }
        match std::fs::remove_dir_all(tmp.join(format!("{prefix}{key}"))) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            // The next build tries again.
            Err(_) => continue,
        }
        // Outside Unix, a process can fail to open a file that another process removes, so
        // the empty lock file stays.
        #[cfg(unix)]
        let _ = std::fs::remove_file(&path);
    }
}

/// Whether `path` names the open `file`. On Unix, a lock file can be removed while a process
/// holds it open. Elsewhere no lock file is removed.
fn is_named(file: &File, path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (Ok(open), Ok(named)) = (file.metadata(), std::fs::metadata(path)) else {
            return false;
        };
        open.dev() == named.dev() && open.ino() == named.ino()
    }
    #[cfg(not(unix))]
    {
        let _ = (file, path);
        true
    }
}

/// The template in `folder`.
fn read(folder: &Path) -> Template {
    let note = std::fs::read_to_string(folder.join("note")).unwrap_or_else(|error| {
        panic!(
            "Cannot read the note of the test template {}: {error}. Remove the folder and run the tests again.",
            folder.display()
        )
    });
    Template {
        path: folder.join("tree"),
        note,
    }
}

/// Removes a private build folder when the build panics.
struct Staged(PathBuf);
impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Copies the folder `from` into the existing empty folder `to`, with a plain copy of each file,
/// so no file of the copy shares storage with `from`. Only regular files and folders are copied;
/// a symbolic link panics.
///
/// A copy keeps the mode of each file, so a copied program can run. On Linux, a program that
/// this process copies while another thread of it starts a process can fail to start for a
/// moment (`ETXTBSY`). nextest runs each test in its own process, so this does not happen there.
pub fn copy(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            std::fs::create_dir(&target).unwrap();
            copy(&entry.path(), &target);
        } else {
            assert!(kind.is_file(), "cannot copy {:?}", entry.path());
            std::fs::copy(entry.path(), &target).unwrap_or_else(|error| {
                panic!(
                    "Cannot copy {} to {}: {error}. Make sure that no process still writes the source folder.",
                    entry.path().display(),
                    target.display()
                )
            });
        }
    }
}

/// The modification time of the file at `path`, in nanoseconds since the Unix epoch. A template
/// whose build runs a program can hold this time of the program in its name, so a rebuilt
/// program builds the template again.
pub fn modified(path: &Path) -> u128 {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

/// Replaces the old folder name `from` of a copied fixture with the folder name of `top`, in
/// each text file under `top`. A copy of a run repository keeps its old folder in text files:
/// the git config names the signing key, the allowed signers and origin by their full path, and
/// a run's logs name its files. Git object stores and Cargo's `target` folder of `top` are left
/// as they are; Cargo builds again what it needs. `from` must be a name that no other text in
/// the fixture holds, such as the name of a scratch folder.
pub fn relocate(top: &Path, from: &str) {
    fn walk(top: &Path, dir: &Path, from: &str, to: &str) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                let skip = entry.file_name() == "objects" || path == top.join("target");
                if !skip {
                    walk(top, &path, from, to);
                }
            } else if let Ok(text) = std::fs::read_to_string(&path)
                && text.contains(from)
            {
                std::fs::write(&path, text.replace(from, to)).unwrap();
            }
        }
    }
    walk(top, top, from, top.file_name().unwrap().to_str().unwrap());
}

/// A digest of the names, modes and contents of every entry under `path`. Two calls in one test
/// process give the same value only when nothing under `path` changed between them.
pub fn digest(path: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    fn walk(path: &Path, relative: &Path, hasher: &mut impl Hasher) {
        let mut entries = std::fs::read_dir(path)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let name = relative.join(entry.file_name());
            let meta = std::fs::symlink_metadata(entry.path()).unwrap();
            name.hash(hasher);
            #[cfg(unix)]
            std::os::unix::fs::PermissionsExt::mode(&meta.permissions()).hash(hasher);
            if meta.is_dir() {
                walk(&entry.path(), &name, hasher);
            } else if meta.is_symlink() {
                std::fs::read_link(entry.path()).unwrap().hash(hasher);
            } else {
                std::fs::read(entry.path()).unwrap().hash(hasher);
            }
        }
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    walk(path, Path::new(""), &mut hasher);
    hasher.finish()
}
