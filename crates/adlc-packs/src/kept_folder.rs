//! Kept build folders: one private folder per checkout in the system temporary folder.
//!
//! The mutation switched copy and its build live in `switched/` of the kept folder of the
//! checkout. Later stages keep their own folders, such as `base/`, beside it. The folder
//! holds `owner.json` with the checkout (`top`), a `lock` file that one mutation call of
//! the checkout holds, and the folders that the call keeps across calls.
//!
//! A kept folder of another checkout, a link, a folder of another user, or a folder that
//! others can enter is never used. The core rebuilds a kept folder that is not its own
//! before a build uses it. The write guard reads `owner.json`, as for the switched folder.
use crate::mutation::parallel;
use adlc_paths::switched_copy::OWNER_FILE;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
#[cfg(unix)]
use std::fs::{OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

/// The start of the name of a kept folder.
pub const PREFIX: &str = "adlc-next-kept-";

/// The lock file that one mutation call of the checkout holds.
pub const LOCK_FILE: &str = "lock";

/// The switched copy and its build inside a kept folder.
pub const SWITCHED_DIR: &str = "switched";

/// What [`claim`] found.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Claim {
    /// The folder was already the core's own for this checkout.
    Kept,
    /// The folder was not the core's own. The core rebuilt it empty and claimed it.
    Fresh,
    /// The core could not claim the folder.
    Failed,
}

/// A held lock of a kept folder. Dropping the lease closes the lock file and releases the
/// lock, so a later call of this checkout uses the kept folder again.
pub struct Lease {
    pub root: PathBuf,
    /// True when the core rebuilt the folder before this call.
    pub fresh: bool,
    #[allow(dead_code)]
    file: File,
}

/// The real place of the system temporary folder.
fn temp_folder() -> PathBuf {
    // scratch: allow: reads the place of the temp folder to find the core's own folders there.
    let temp = std::env::temp_dir();
    temp.canonicalize().unwrap_or(temp)
}

/// The canonical path of a checkout.
fn canonical(top: &Path) -> PathBuf {
    top.canonicalize().unwrap_or_else(|_| top.to_path_buf())
}

/// The kept folder of the checkout `top`.
pub fn root_for(top: &Path) -> PathBuf {
    let top = canonical(top);
    let digest = Sha256::digest(top.as_os_str().as_encoded_bytes());
    let name = adlc_evidence::lower_hex(&digest);
    // scratch: allow: the step keeps the build folder here at run time, not a test folder; a sweep removes it when the checkout is gone.
    temp_folder().join(format!("{PREFIX}{}", &name[..16]))
}

/// Whether `name` is a kept folder name.
fn named(dir: &Path) -> bool {
    dir.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(PREFIX) && name.len() > PREFIX.len())
}

/// Whether `dir` is a kept folder in `temp`: its name has [`PREFIX`], its parent is `temp`,
/// and it is a folder, not a link.
fn is_kept_folder_in(dir: &Path, temp: &Path) -> bool {
    named(dir)
        && dir
            .parent()
            .is_some_and(|parent| parent.canonicalize().ok() == Some(temp.to_path_buf()))
        && fs::symlink_metadata(dir)
            .is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
}

/// Whether `dir` is a kept folder: its name has [`PREFIX`], its parent is the real system
/// temporary folder, and it is a folder, not a link.
pub(crate) fn is_kept_folder(dir: &Path) -> bool {
    is_kept_folder_in(dir, &temp_folder())
}

/// Whether `dir` is the switched folder of a kept folder: its parent is a kept folder, and
/// it is a folder, not a link.
pub(crate) fn is_kept_switched(dir: &Path) -> bool {
    dir.file_name().and_then(|name| name.to_str()) == Some(SWITCHED_DIR)
        && dir.parent().is_some_and(is_kept_folder)
        && fs::symlink_metadata(dir)
            .is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
}

/// The top of the checkout that a kept folder names, when `owner.json` is a regular file
/// with a top field.
pub(crate) fn owner_top(root: &Path) -> Option<PathBuf> {
    let owner = root.join(OWNER_FILE);
    let meta = fs::symlink_metadata(&owner).ok()?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return None;
    }
    let value = serde_json::from_slice::<Value>(&fs::read(owner).ok()?).ok()?;
    value["top"].as_str().map(PathBuf::from)
}

#[cfg(unix)]
fn owner_matches(root: &Path, top: &Path) -> bool {
    let owner = root.join(OWNER_FILE);
    let Ok(meta) = fs::symlink_metadata(&owner) else {
        return false;
    };
    if !meta.is_file() || meta.file_type().is_symlink() {
        return false;
    }
    fs::read(owner)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|saved| saved == json!({"top": top}))
}

#[cfg(unix)]
fn same_uid(meta: &fs::Metadata, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).is_ok_and(|other| meta.uid() == other.uid())
}

/// Makes sure the root is a real folder that this user owns, and not a link or a file.
/// A link or another kind of entry with the kept name is removed first and is never used.
#[cfg(unix)]
fn prepare_root(root: &Path, top: &Path) -> Option<()> {
    match fs::symlink_metadata(root) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
            if !same_uid(&meta, top) {
                return None;
            }
            fs::remove_file(root).ok()?;
            private_dir(root).ok()?;
            if !parallel::private_and_ours(root, top) {
                return None;
            }
        }
        Ok(meta) => {
            if !same_uid(&meta, top) {
                return None;
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match private_dir(root) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return None,
            }
            // Another call may have made the folder first. Use it only when it is ours
            // and private; otherwise the claim below fails and this call uses no folder.
            if !parallel::private_and_ours(root, top) {
                return None;
            }
        }
        Err(_) => return None,
    }
    Some(())
}

#[cfg(unix)]
fn private_dir(dir: &Path) -> std::io::Result<()> {
    parallel::private_dir(dir)
}

/// Makes sure `path`, inside a kept folder, is a real private folder that this user owns,
/// and not a link or a file. A link or other entry is removed first, without following it,
/// and the folder is made private again. Returns `Some(fresh)` where `fresh` is true when
/// the folder had to be removed or created, and `None` when it cannot be used.
#[cfg(unix)]
pub(crate) fn ensure_private_dir(path: &Path) -> Option<bool> {
    let parent = path.parent()?;
    if !parallel::private_and_ours(parent, parent) {
        return None;
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
            if parallel::private_and_ours(path, parent) {
                return Some(false);
            }
            if !same_uid(&meta, parent) {
                return None;
            }
            fs::remove_dir_all(path).ok()?;
        }
        Ok(_) => {
            fs::remove_file(path).ok()?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    private_dir(path).ok()?;
    if !parallel::private_and_ours(path, parent) {
        return None;
    }
    Some(true)
}

/// On platforms without Unix folder ownership, a kept folder is never used.
#[cfg(not(unix))]
pub(crate) fn ensure_private_dir(_: &Path) -> Option<bool> {
    None
}

/// Makes sure the lock path is a regular file or absent, so it is never opened through a
/// link or a folder.
#[cfg(unix)]
fn prepare_lock(lock: &Path) -> Option<()> {
    match fs::symlink_metadata(lock) {
        Ok(meta) if meta.file_type().is_file() => Some(()),
        Ok(meta) => {
            if meta.is_dir() && !meta.file_type().is_symlink() {
                fs::remove_dir_all(lock).ok()?;
            } else {
                fs::remove_file(lock).ok()?;
            }
            Some(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(()),
        Err(_) => None,
    }
}

/// Rebuilds the root empty while its lock is held. The open lock file stays; every other
/// entry is removed, the folder is made private, and `owner.json` is written again.
#[cfg(unix)]
fn rebuild(root: &Path, top: &Path) -> Claim {
    use std::os::unix::fs::PermissionsExt;
    if fs::set_permissions(root, fs::Permissions::from_mode(0o700)).is_err() {
        return Claim::Failed;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return Claim::Failed;
    };
    for entry in entries.flatten() {
        if entry.file_name() == LOCK_FILE {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            return Claim::Failed;
        };
        let removed = if meta.is_dir() && !meta.file_type().is_symlink() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        if removed.is_err() {
            return Claim::Failed;
        }
    }
    if !parallel::private_and_ours(root, top) {
        return Claim::Failed;
    }
    let owner = json!({"top": top});
    if adlc_evidence::write_atomic(&root.join(OWNER_FILE), format!("{owner}\n").as_bytes()).is_err()
    {
        return Claim::Failed;
    }
    Claim::Fresh
}

/// Claims the root for the checkout `top` while the lock is held.
#[cfg(unix)]
fn claim(root: &Path, top: &Path) -> Claim {
    if !is_kept_folder(root) {
        return Claim::Failed;
    }
    let Ok(meta) = fs::symlink_metadata(root) else {
        return Claim::Failed;
    };
    if !same_uid(&meta, top) {
        return Claim::Failed;
    }
    if parallel::private_and_ours(root, top) && owner_matches(root, top) {
        return Claim::Kept;
    }
    rebuild(root, top)
}

/// Acquires the kept folder of `top` for one mutation call. `None` when another call of
/// the checkout holds its lock, or when the folder cannot be claimed. The caller then uses
/// a cold folder of its own for this call.
///
/// On platforms without Unix folder ownership, a kept folder is never used: `None` makes
/// the caller use the legacy cold folder.
pub fn acquire(top: &Path) -> Option<Lease> {
    #[cfg(not(unix))]
    {
        let _ = top;
        None
    }
    #[cfg(unix)]
    {
        let top = canonical(top);
        let root = root_for(&top);
        prepare_root(&root, &top)?;
        let lock = root.join(LOCK_FILE);
        prepare_lock(&lock)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock)
            .ok()?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock | TryLockError::Error(_)) => return None,
        }
        // The lock stays in the folder through a rebuild. Its file handle keeps the lock,
        // so no other call of this checkout can claim the folder while it is cleared.
        let fresh = match claim(&root, &top) {
            Claim::Kept => false,
            Claim::Fresh => true,
            Claim::Failed => return None,
        };
        Some(Lease { root, fresh, file })
    }
}

/// Removes each kept folder of this user whose checkout is gone. A folder without a
/// readable owner, whose checkout cannot be checked, or that is not private stays.
pub(crate) fn sweep() {
    sweep_in(&temp_folder());
}

fn sweep_in(temp: &Path) {
    let Ok(entries) = fs::read_dir(temp) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(PREFIX))
        {
            continue;
        }
        let root = entry.path();
        if !is_kept_folder_in(&root, temp) || !parallel::private_and_ours(&root, &root) {
            continue;
        }
        let Some(top) = owner_top(&root) else {
            continue;
        };
        if !top.is_absolute() {
            continue;
        }
        if matches!(top.try_exists(), Ok(false)) {
            remove_tree(&root);
        }
    }
}

/// Removes a folder tree, and retries briefly when another sweep of the same folder removes
/// an entry at the same time. A missing folder is gone.
fn remove_tree(root: &Path) {
    for _ in 0..10 {
        match fs::remove_dir_all(root) {
            Ok(()) => return,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(2)),
        }
    }
}

/// One kept folder of this user, for doctor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptInfo {
    pub top: PathBuf,
    /// The bytes of the `switched/` folder, without following links.
    pub switched: u64,
    /// The bytes of the `base/` folder, without following links.
    pub base: u64,
    /// True when the checkout folder is gone.
    pub gone: bool,
}

/// The total size of the regular files under `path`, without following links.
fn dir_bytes(path: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                stack.push(entry.path());
            } else if kind.is_file()
                && let Ok(meta) = entry.metadata()
            {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

/// The kept folders of this user under the real system temporary folder, ordered by
/// checkout path. Never fails: an entry that cannot be read is left out.
pub fn folders() -> Vec<KeptInfo> {
    folders_in(&temp_folder())
}

fn folders_in(temp: &Path) -> Vec<KeptInfo> {
    let Ok(entries) = fs::read_dir(temp) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(PREFIX))
        {
            continue;
        }
        let root = entry.path();
        if !is_kept_folder_in(&root, temp) || !parallel::private_and_ours(&root, &root) {
            continue;
        }
        let Some(top) = owner_top(&root) else {
            continue;
        };
        let gone = matches!(top.try_exists(), Ok(false));
        found.push(KeptInfo {
            top,
            switched: dir_bytes(&root.join(SWITCHED_DIR)),
            base: dir_bytes(&root.join("base")),
            gone,
        });
    }
    found.sort_by(|a, b| a.top.cmp(&b.top));
    found
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn scratch(name: &str) -> adlc_conformance::fixture::Scratch {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        adlc_conformance::fixture::Scratch::new(&root.join("target/tmp"), name).unwrap()
    }

    fn wait_until_lock_free(path: &Path) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let file = match OpenOptions::new().read(true).write(true).open(path) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
                Err(error) => panic!("cannot open {}: {error}", path.display()),
            };
            match file.try_lock() {
                Ok(()) => {
                    let _ = file.unlock();
                    return;
                }
                Err(TryLockError::WouldBlock) => {}
                Err(TryLockError::Error(error)) => {
                    panic!("cannot lock {}: {error}", path.display())
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the lock at {} must be free",
                path.display()
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn a_lease_reports_fresh_once_then_keeps_the_folder() {
        let scratch = scratch("kept-fresh-kept");
        let top = scratch.path.join("repo");
        fs::create_dir_all(&top).unwrap();
        let top = canonical(&top);
        let root = root_for(&top);
        let _ = fs::remove_dir_all(&root);
        {
            let lease = acquire(&top).unwrap();
            assert_eq!(lease.root, root);
            assert!(lease.fresh);
            assert_eq!(
                fs::metadata(&root).unwrap().permissions().mode() & 0o777,
                0o700
            );
            let owner: Value =
                serde_json::from_slice(&fs::read(root.join(OWNER_FILE)).unwrap()).unwrap();
            assert_eq!(owner, json!({"top": top}));
        }
        {
            wait_until_lock_free(&root.join(LOCK_FILE));
            let lease = acquire(&top).unwrap();
            assert!(!lease.fresh);
        }
        // Another call while the lock is held gets no lease.
        wait_until_lock_free(&root.join(LOCK_FILE));
        let held = acquire(&top).unwrap();
        assert!(acquire(&top).is_none());
        drop(held);
        wait_until_lock_free(&root.join(LOCK_FILE));
        assert!(acquire(&top).is_some());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_root_that_is_not_the_cores_own_is_rebuilt_empty() {
        let scratch = scratch("kept-rebuild");
        let top = scratch.path.join("repo");
        fs::create_dir_all(&top).unwrap();
        let top = canonical(&top);
        let root = root_for(&top);
        type Case = (&'static str, fn(&Path, &Path));
        let cases: [Case; 4] = [
            ("another owner in owner.json", |root, _| {
                fs::write(root.join(OWNER_FILE), json!({"top": "/other"}).to_string()).unwrap();
            }),
            ("no owner.json", |root, _| {
                let _ = fs::remove_file(root.join(OWNER_FILE));
            }),
            ("others can enter the folder", |root, _| {
                fs::set_permissions(root, fs::Permissions::from_mode(0o755)).unwrap();
            }),
            ("an agent made the folder first", |root, _| {
                let _ = fs::remove_file(root.join(OWNER_FILE));
                fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
            }),
        ];
        for (name, change) in cases {
            let _ = fs::remove_dir_all(&root);
            let lease = acquire(&top).unwrap();
            drop(lease);
            change(&root, &top);
            fs::create_dir_all(root.join("switched/build/planted")).unwrap();
            wait_until_lock_free(&root.join(LOCK_FILE));
            let lease = acquire(&top).unwrap_or_else(|| panic!("{name}: no lease"));
            assert!(lease.fresh, "{name}");
            assert!(!root.join("switched/build/planted").exists(), "{name}");
            assert_eq!(
                fs::metadata(&root).unwrap().permissions().mode() & 0o777,
                0o700,
                "{name}"
            );
            let owner: Value =
                serde_json::from_slice(&fs::read(root.join(OWNER_FILE)).unwrap()).unwrap();
            assert_eq!(owner, json!({"top": top}), "{name}");
        }
        // A link at the kept root is removed and rebuilt as a folder, never followed.
        let _ = fs::remove_dir_all(&root);
        let elsewhere = scratch.path.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::write(elsewhere.join("keep"), "x").unwrap();
        std::os::unix::fs::symlink(&elsewhere, &root).unwrap();
        let lease = acquire(&top).unwrap();
        assert!(lease.fresh);
        assert!(
            fs::symlink_metadata(&root).unwrap().is_dir()
                && !fs::symlink_metadata(&root)
                    .unwrap()
                    .file_type()
                    .is_symlink()
        );
        assert!(elsewhere.join("keep").is_file());
        drop(lease);
        fs::remove_dir_all(&root).unwrap();
    }

    fn fake_kept(temp: &Path, name: &str, top: &Path) -> PathBuf {
        let root = temp.join(format!("{PREFIX}{name}"));
        fs::create_dir_all(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(root.join(OWNER_FILE), json!({"top": top}).to_string()).unwrap();
        root
    }

    #[test]
    fn sweep_removes_only_kept_folders_whose_checkout_is_gone() {
        let scratch = scratch("kept-sweep");
        let temp = scratch.path.join("temp");
        fs::create_dir_all(&temp).unwrap();
        let temp = canonical(&temp);
        let live = scratch.path.join("live");
        let dead = scratch.path.join("dead");
        for top in [&live, &dead] {
            fs::create_dir_all(top).unwrap();
        }
        let live = canonical(&live);
        let dead = canonical(&dead);
        let live_root = fake_kept(&temp, "live", &live);
        let dead_root = fake_kept(&temp, "dead", &dead);
        fs::remove_dir_all(&dead).unwrap();
        sweep_in(&temp);
        assert!(live_root.is_dir(), "a live checkout keeps its folder");
        assert!(!dead_root.exists(), "a gone checkout loses its folder");
        // A folder that others can enter is not removed by a sweep.
        fs::set_permissions(&live_root, fs::Permissions::from_mode(0o755)).unwrap();
        fs::remove_dir_all(&live).unwrap();
        sweep_in(&temp);
        assert!(live_root.is_dir(), "a folder that others can enter stays");
        fs::remove_dir_all(&live_root).unwrap();
    }

    #[test]
    fn a_kept_switched_folder_loses_only_its_own_run_folder_while_the_lease_is_held() {
        let scratch = scratch("kept-clean-run");
        let top = scratch.path.join("repo");
        fs::create_dir_all(&top).unwrap();
        let top = canonical(&top);
        let root = root_for(&top);
        let _ = fs::remove_dir_all(&root);
        drop(acquire(&top).unwrap());
        let switched = root.join(SWITCHED_DIR);
        let this = "ADLC_SWITCH_0123456789ABCDEF";
        let other = "ADLC_SWITCH_FEDCBA9876543210";
        for path in [
            "src/lib.rs",
            "build/debug/it",
            &format!("{this}/active"),
            &format!("{other}/reach/0"),
        ] {
            let path = switched.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        let run_dir = scratch.path.join("run");
        fs::create_dir_all(run_dir.join("mutation")).unwrap();
        fs::write(
            run_dir.join("mutation/switched.json"),
            json!({"name": this}).to_string(),
        )
        .unwrap();
        let record = crate::mutation::switched_folder::RECORD;
        record_switched(&run_dir, &switched);
        // Another call holds the lease: neither switch folder goes, and the record does.
        wait_until_lock_free(&root.join(LOCK_FILE));
        let held = acquire(&top).unwrap();
        crate::mutation::switched_folder::remove(&run_dir);
        assert!(switched.join(this).exists(), "another call holds the lease");
        assert!(switched.join(other).exists(), "another run's folder stays");
        assert!(!run_dir.join(record).exists());
        drop(held);
        record_switched(&run_dir, &switched);
        wait_until_lock_free(&root.join(LOCK_FILE));
        crate::mutation::switched_folder::remove(&run_dir);
        assert!(switched.join("src/lib.rs").is_file());
        assert!(switched.join("build/debug/it").is_file());
        assert!(!switched.join(this).exists(), "this run's folder goes");
        assert!(
            switched.join(other).exists(),
            "another run's switch folder stays"
        );
        assert!(!run_dir.join(record).exists());
        fs::remove_dir_all(&root).unwrap();
    }

    fn record_switched(run_dir: &Path, switched: &Path) {
        let record = crate::mutation::switched_folder::RECORD;
        fs::write(run_dir.join(record), json!({"path": switched}).to_string()).unwrap();
    }

    #[test]
    fn folders_report_the_switched_and_base_sizes_and_a_gone_checkout() {
        let scratch = scratch("kept-folders");
        let top = scratch.path.join("repo");
        fs::create_dir_all(&top).unwrap();
        let top = canonical(&top);
        let root = root_for(&top);
        let _ = fs::remove_dir_all(&root);
        drop(acquire(&top).unwrap());
        fs::create_dir_all(root.join("switched/build")).unwrap();
        fs::create_dir_all(root.join("base")).unwrap();
        fs::write(root.join("switched/build/out"), vec![0u8; 2048]).unwrap();
        fs::write(root.join("switched/src.rs"), vec![0u8; 10]).unwrap();
        fs::write(root.join("base/out"), vec![0u8; 512]).unwrap();
        // A link is not followed by the size walk.
        std::os::unix::fs::symlink("/dev/null", root.join("switched/link")).unwrap();
        let info = folders()
            .into_iter()
            .find(|info| info.top == top)
            .expect("the fixture's kept folder");
        assert_eq!(info.switched, 2058, "{info:?}");
        assert_eq!(info.base, 512, "{info:?}");
        assert!(!info.gone);
        fs::remove_dir_all(&root).unwrap();
        // An isolated temporary folder, so a parallel test's sweep cannot remove the fixture
        // between the calls.
        let temp = scratch.path.join("temp");
        fs::create_dir_all(&temp).unwrap();
        let temp = canonical(&temp);
        let gone_top = scratch.path.join("gone-repo");
        fs::create_dir_all(&gone_top).unwrap();
        let gone_top = canonical(&gone_top);
        let gone_root = fake_kept(&temp, "gone", &gone_top);
        fs::create_dir_all(gone_root.join("switched")).unwrap();
        fs::create_dir_all(gone_root.join("base")).unwrap();
        fs::write(gone_root.join("switched/out"), vec![0u8; 1024]).unwrap();
        fs::write(gone_root.join("base/out"), vec![0u8; 256]).unwrap();
        let info = folders_in(&temp)
            .into_iter()
            .find(|info| info.top == gone_top)
            .expect("the fixture's kept folder");
        assert_eq!((info.switched, info.base, info.gone), (1024, 256, false));
        fs::remove_dir_all(&gone_top).unwrap();
        let info = folders_in(&temp)
            .into_iter()
            .find(|info| info.top == gone_top)
            .expect("the gone fixture's kept folder");
        assert!(info.gone);
        sweep_in(&temp);
        assert!(!gone_root.exists());
    }
}
