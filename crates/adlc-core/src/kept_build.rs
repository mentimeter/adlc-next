//! The build that `adlc-next update` replaced, kept for the open runs that it started (contract §13,
//! "The kept build").
//!
//! The folder `.adlc-next-builds` beside the installed binary holds one regular file for each kept
//! build. The file is named by the SHA-256 of its bytes, and a sidecar `<sha256>.json` names the
//! build identity, the time it was kept and the runs that use it. A run records the SHA-256 of the
//! build that started it in its `binary.json`. That record, in the run's own folder under the git
//! common directory, is the trust anchor: ADLC never runs a path that a record names. It selects,
//! by hash, a file in the folder beside ADLC's own binary, and it hashes that file at each use.
use serde_json::{Value, json};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// Copies kept at most. Past this, cleanup deletes copies that no open run names, then the oldest.
pub const KEPT_MAX: usize = 5;
/// Days that a copy is kept, counted from the install that kept it.
pub const KEPT_DAYS: u64 = 14;
/// The folder, beside the installed binary, that holds the copies.
pub const FOLDER: &str = ".adlc-next-builds";

const DAY: u64 = 86_400;
const SIDECAR_LIMIT: u64 = 64 * 1024;
const TEMP_PREFIX: &str = ".tmp-";

/// The folder of kept copies for the binary at `binary`. It is always derived from ADLC's own
/// binary, never from saved run data.
pub fn folder_beside(binary: &Path) -> PathBuf {
    binary.parent().unwrap_or(Path::new(".")).join(FOLDER)
}

/// The folder beside the running binary, when ADLC can locate that binary.
pub fn running_folder() -> Option<PathBuf> {
    crate::doctor::running_binary()
        .ok()
        .map(|binary| folder_beside(&binary))
}

/// The SHA-256 of everything that `reader` gives, as 64 lowercase hex digits. It reads in blocks,
/// so a large binary is never held in memory.
pub fn sha256_reader(mut reader: impl Read) -> io::Result<String> {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    let mut block = vec![0u8; 64 * 1024];
    loop {
        match reader.read(&mut block) {
            Ok(0) => break,
            Ok(read) => hasher.update(&block[..read]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(adlc_evidence::lower_hex(&hasher.finalize()))
}

/// The SHA-256 of this process's own program image, or `None` when ADLC cannot read it. A run
/// records it, so the run can name the build that started it. It is hashed once for each process.
///
/// On Linux, `/proc/self/exe` is the image that runs, even after an update renamed another file
/// over its path. Elsewhere the file at the binary's path is read, which an update may have
/// replaced; a run started in that window records the new build's hash.
pub fn running_sha256() -> Option<&'static str> {
    static HASH: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    HASH.get_or_init(|| sha256_reader(running_image()?).ok())
        .as_deref()
}

/// Starts [`running_sha256`] on another thread, so that a caller that needs the hash soon waits
/// for less. The caller that needs it then waits for that thread, not for a second hash.
pub fn start_hashing() {
    let _ = std::thread::Builder::new()
        .name("hash-running-binary".into())
        .spawn(|| {
            running_sha256();
        });
}

fn running_image() -> Option<fs::File> {
    #[cfg(target_os = "linux")]
    if let Ok(file) = fs::File::open("/proc/self/exe") {
        return Some(file);
    }
    fs::File::open(crate::doctor::running_binary().ok()?).ok()
}

/// A kept copy that ADLC may run for a run: its path, hash and build identity.
#[derive(Debug, PartialEq, Eq)]
pub struct KeptBuild {
    pub path: PathBuf,
    pub sha256: String,
    /// The build identity from the sidecar, when it is plain.
    pub build: Option<String>,
}

/// Why ADLC does not use a copy for a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unusable {
    /// The run's `binary.json` has no plain `sha256`.
    NotRecorded,
    /// The folder or the file is not there. Cleanup may have deleted it.
    Missing,
    /// The folder or the file is a link, belongs to another user, or others can write it.
    NotPrivate,
    /// The file's bytes do not have the run's recorded SHA-256.
    HashDiffers,
}

impl Unusable {
    /// The name that vectors use.
    pub fn name(self) -> &'static str {
        match self {
            Self::NotRecorded => "not-recorded",
            Self::Missing => "missing",
            Self::NotPrivate => "not-private",
            Self::HashDiffers => "hash-differs",
        }
    }
}

/// Whether ADLC may run the kept copy for the run in `run_dir`. It reads only: it never deletes
/// or repairs a copy. The copy is hashed at each call.
///
/// All of these must hold: the run records a plain `sha256`; `folder` is a real folder that the
/// effective user owns and that only that user can write; the file named by the hash is a regular
/// file with the same owner and write rule; its bytes hash to the recorded value.
pub fn usable(folder: &Path, run_dir: &Path) -> Result<KeptBuild, Unusable> {
    let sha256 = crate::steps::recorded_sha256(run_dir).ok_or(Unusable::NotRecorded)?;
    usable_hash(folder, &sha256)
}

/// [`usable`] for a hash that the caller already read from a run's record. `sha256` must be 64
/// lowercase hex digits: it becomes a file name in `folder`.
pub fn usable_hash(folder: &Path, sha256: &str) -> Result<KeptBuild, Unusable> {
    if !is_sha256(sha256) {
        return Err(Unusable::NotRecorded);
    }
    match fs::symlink_metadata(folder) {
        Ok(meta) if private(&meta, true) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(Unusable::Missing),
        _ => return Err(Unusable::NotPrivate),
    }
    let path = folder.join(sha256);
    match fs::symlink_metadata(&path) {
        Ok(meta) if private(&meta, false) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(Unusable::Missing),
        _ => return Err(Unusable::NotPrivate),
    }
    let file = fs::File::open(&path).map_err(|_| Unusable::Missing)?;
    if sha256_reader(file).map_err(|_| Unusable::Missing)? != sha256 {
        return Err(Unusable::HashDiffers);
    }
    let build = read_sidecar(folder, sha256)
        .and_then(|sidecar| sidecar.build)
        .filter(|build| crate::steps::plain_build(build));
    Ok(KeptBuild {
        path,
        sha256: sha256.to_owned(),
        build,
    })
}

/// A real folder or file, owned by the effective user, that group and others cannot write.
#[cfg(unix)]
fn private(meta: &fs::Metadata, folder: bool) -> bool {
    use std::os::unix::fs::MetadataExt;
    let kind = if folder {
        meta.file_type().is_dir()
    } else {
        meta.file_type().is_file()
    };
    kind && meta.uid() == euid() && meta.mode() & 0o022 == 0
}

#[cfg(not(unix))]
fn private(_meta: &fs::Metadata, _folder: bool) -> bool {
    false
}

/// The effective user id. This is a call into the C library, a boundary with the operating
/// system; the standard library has no safe form of it.
#[cfg(unix)]
#[allow(unsafe_code)]
fn euid() -> u32 {
    // SAFETY: `geteuid` takes no arguments, cannot fail and touches no memory.
    unsafe { libc::geteuid() }
}

struct Sidecar {
    build: Option<String>,
    kept_at: u64,
    runs: Vec<PathBuf>,
}

fn sidecar_path(folder: &Path, sha256: &str) -> PathBuf {
    folder.join(format!("{sha256}.json"))
}

/// The sidecar of a copy. It is saved data that another process may have changed, so a field
/// that is not in the expected shape counts as missing.
fn read_sidecar(folder: &Path, sha256: &str) -> Option<Sidecar> {
    let path = sidecar_path(folder, sha256);
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() || meta.len() > SIDECAR_LIMIT {
        return None;
    }
    let value: Value = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
    let runs = value
        .get("runs")
        .and_then(Value::as_array)
        .map(|runs| {
            runs.iter()
                .filter_map(Value::as_str)
                .filter(|run| Path::new(run).is_absolute() && run.len() <= 4096)
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default();
    Some(Sidecar {
        build: value
            .get("build")
            .and_then(Value::as_str)
            .map(str::to_owned),
        kept_at: value.get("keptAt").and_then(Value::as_u64)?,
        runs,
    })
}

pub(crate) fn is_sha256(name: &str) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Keeps the file at `target` in the folder beside it, named by its SHA-256, and records in its
/// sidecar the build identity, the time `now` and `runs`, the folders of the open runs that use it.
/// It returns the hash. A copy that is already there and has the right bytes is not written again.
///
/// Call it before the file at `target` is replaced. It refuses to write into a folder that is a
/// link, that another user owns, or that others can write.
pub fn keep(target: &Path, build: Option<&str>, now: u64, runs: &[PathBuf]) -> io::Result<String> {
    let bytes = fs::read(target)?;
    let sha256 = sha256_reader(bytes.as_slice())?;
    let folder = folder_beside(target);
    make_folder(&folder)?;
    let copy = folder.join(&sha256);
    let present = fs::symlink_metadata(&copy)
        .ok()
        .filter(|meta| meta.file_type().is_file())
        .and_then(|_| fs::File::open(&copy).ok())
        .and_then(|file| sha256_reader(file).ok())
        .is_some_and(|found| found == sha256);
    if !present {
        write_new(&folder, &copy, &bytes)?;
    }
    let mut named: Vec<PathBuf> = read_sidecar(&folder, &sha256)
        .map(|sidecar| sidecar.runs)
        .unwrap_or_default();
    for run in runs {
        if !named.contains(run) {
            named.push(run.clone());
        }
    }
    let sidecar = json!({
        "build": build,
        "keptAt": now,
        "runs": named.iter().filter_map(|run| run.to_str()).collect::<Vec<_>>(),
    });
    write_atomic(
        &folder,
        &sidecar_path(&folder, &sha256),
        format!("{sidecar}\n").as_bytes(),
        0o600,
    )?;
    Ok(sha256)
}

#[cfg(unix)]
fn make_folder(folder: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    match fs::DirBuilder::new().mode(0o700).create(folder) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    // An existing folder is used only when it is a real folder that others cannot write.
    let meta = fs::symlink_metadata(folder)?;
    if private(&meta, true) {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{} is a link, belongs to another user or can be written by others",
            folder.display()
        )))
    }
}

#[cfg(not(unix))]
fn make_folder(_folder: &Path) -> io::Result<()> {
    Err(io::Error::other("ADLC keeps builds on Unix only"))
}

#[expect(
    clippy::disallowed_methods,
    reason = "a unique temporary file name reads the system clock"
)]
fn temp_name(folder: &Path) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos());
    folder.join(format!("{TEMP_PREFIX}{}-{nanos:x}", std::process::id()))
}

/// A copy, written to a new file and renamed into place. It is read-only for its owner.
fn write_new(folder: &Path, copy: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic(folder, copy, bytes, 0o500)
}

#[cfg(unix)]
fn write_atomic(folder: &Path, path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let staged = temp_name(folder);
    let result = (|| {
        // A new file with an unpredictable name: create_new refuses an existing file or link.
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&staged)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&staged, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&staged);
    }
    result
}

#[cfg(not(unix))]
fn write_atomic(_folder: &Path, _path: &Path, _bytes: &[u8], _mode: u32) -> io::Result<()> {
    Err(io::Error::other("ADLC keeps builds on Unix only"))
}

/// Why cleanup deleted a copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pruned {
    /// The copy is older than [`KEPT_DAYS`].
    Age,
    /// The sidecar names runs, and none of them is open.
    NoOpenRun,
    /// More than [`KEPT_MAX`] copies were left.
    Cap,
    /// The bytes do not hash to the name, or the name is not a regular file.
    Corrupt,
}

/// Whether the run in `run_dir` is open: its folder is there and its `state.json` says so.
pub fn run_is_open(run_dir: &Path) -> bool {
    run_dir
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|run| crate::state::load_from_dir(run_dir, run).ok())
        .is_some_and(|state| state.status == crate::state::RunStatus::Open)
}

struct Held {
    name: String,
    kept_at: u64,
    names_runs: bool,
    has_open_run: bool,
}

/// Cleanup of the folder, at each install. In order, it deletes:
///
/// 1. a copy whose bytes do not hash to its name, a link or other non-file with a copy's name,
///    and orphan sidecars and temp files;
/// 2. each copy older than [`KEPT_DAYS`];
/// 3. each copy whose sidecar names runs when none of them is open (`is_open` tells);
/// 4. while more than [`KEPT_MAX`] copies are left: first the copies that no open run names,
///    oldest first, then the oldest copy.
///
/// A copy that names no run yet stays until it is too old or the cap needs it: an install sees
/// only the runs of one repository. Cleanup deletes only in a real folder that the user owns and
/// that others cannot write, as `keep` does; in a link or any other folder it deletes nothing.
/// It returns each deleted copy with its reason.
pub fn prune(folder: &Path, now: u64, is_open: impl Fn(&Path) -> bool) -> Vec<(String, Pruned)> {
    let mut deleted = Vec::new();
    if !fs::symlink_metadata(folder).is_ok_and(|meta| private(&meta, true)) {
        return deleted;
    }
    let Ok(entries) = fs::read_dir(folder) else {
        return deleted;
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    let remove = |name: &str| {
        let _ = fs::remove_file(folder.join(name));
        let _ = fs::remove_file(sidecar_path(folder, name));
    };
    let mut copies: Vec<Held> = Vec::new();
    for name in &names {
        let path = folder.join(name);
        if name.starts_with(TEMP_PREFIX) {
            let _ = fs::remove_file(&path);
        } else if let Some(stem) = name.strip_suffix(".json").filter(|stem| is_sha256(stem)) {
            if !names.iter().any(|other| other == stem) {
                let _ = fs::remove_file(&path);
            }
        } else if is_sha256(name) {
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            let sound = meta.file_type().is_file()
                && fs::File::open(&path)
                    .ok()
                    .and_then(|file| sha256_reader(file).ok())
                    .is_some_and(|found| found == *name);
            if !sound {
                if !meta.file_type().is_dir() {
                    remove(name);
                    deleted.push((name.clone(), Pruned::Corrupt));
                }
                continue;
            }
            let sidecar = read_sidecar(folder, name);
            let kept_at = sidecar.as_ref().map_or_else(
                || modified_secs(&meta).unwrap_or(0),
                |sidecar| sidecar.kept_at,
            );
            let runs = sidecar.map(|sidecar| sidecar.runs).unwrap_or_default();
            copies.push(Held {
                name: name.clone(),
                kept_at,
                names_runs: !runs.is_empty(),
                has_open_run: runs.iter().any(|run| is_open(run)),
            });
        }
    }
    copies.retain(|copy| {
        let reason = if now.saturating_sub(copy.kept_at) > KEPT_DAYS * DAY {
            Some(Pruned::Age)
        } else if copy.names_runs && !copy.has_open_run {
            Some(Pruned::NoOpenRun)
        } else {
            None
        };
        if let Some(reason) = reason {
            remove(&copy.name);
            deleted.push((copy.name.clone(), reason));
        }
        reason.is_none()
    });
    while copies.len() > KEPT_MAX {
        // The oldest copy that no open run names; else the oldest copy.
        let victim = copies
            .iter()
            .enumerate()
            .min_by_key(|(_, copy)| (copy.has_open_run, copy.kept_at))
            .map(|(index, _)| index);
        let Some(index) = victim else { break };
        let copy = copies.remove(index);
        remove(&copy.name);
        deleted.push((copy.name, Pruned::Cap));
    }
    deleted
}

fn modified_secs(meta: &fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|time| time.as_secs())
}

/// The open runs of the repository that holds `cwd` whose `binary.json` records `sha256`, as
/// run folders. Outside a repository the answer is empty. It reads only.
pub fn open_runs_of(cwd: &Path, sha256: &str) -> Vec<PathBuf> {
    let Ok(repo) = crate::git::discover(cwd) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(crate::state::runs_dir(&repo.common_dir)) else {
        return Vec::new();
    };
    let mut runs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|dir| run_is_open(dir))
        .filter(|dir| crate::steps::recorded_sha256(dir).as_deref() == Some(sha256))
        .collect();
    runs.sort();
    runs
}

/// What update does about the replaced build at `target`: it keeps the build, then cleans up the
/// folder. It never fails the update. The answer is the lines that update prints: one for each
/// open run of the working folder's repository that cannot fall back, when the build could not be
/// kept. `now` is the time in seconds since the epoch.
pub fn keep_replaced(target: &Path, cwd: Option<&Path>, now: u64) -> Vec<String> {
    if !target.exists() {
        return Vec::new();
    }
    let build = crate::doctor::running_binary()
        .ok()
        .zip(target.canonicalize().ok())
        .filter(|(running, target)| running == target)
        .map(|_| adlc_packs::binary_version());
    let hash = fs::File::open(target).and_then(sha256_reader).ok();
    let runs = match (hash.as_deref(), cwd) {
        (Some(hash), Some(cwd)) => open_runs_of(cwd, hash),
        _ => Vec::new(),
    };
    let kept = keep(target, build, now, &runs);
    let folder = folder_beside(target);
    // The new build is not yet in place, so this cleanup keeps the copy that was just written.
    prune(&folder, now, run_is_open);
    match kept {
        Ok(_) => Vec::new(),
        Err(error) => {
            let why = format!(
                "ADLC could not keep the build that is replaced ({error}). A run that the new build cannot read then cannot fall back to the build that started it."
            );
            if runs.is_empty() {
                vec![why]
            } else {
                runs.iter()
                    .filter_map(|run| run.file_name().and_then(|name| name.to_str()))
                    .map(|run| format!("Open run {run}: {why} Finish it before the update, or free the folder `{}` and update again.", folder.display()))
                    .collect()
            }
        }
    }
}
