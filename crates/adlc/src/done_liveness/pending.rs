//! Durable, bounded cleanup candidates. A candidate is not authority to remove a socket.
use serde_json::{Value, json};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const FOLDER: &str = "done-liveness-cleanup";
const LIMIT: usize = 64;
const BYTES: u64 = 16 * 1024;

fn folder(dir: &Path, create: bool) -> io::Result<PathBuf> {
    let path = dir.join(FOLDER);
    if create {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        File::open(dir)?.sync_all()?;
    }
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_dir() {
        return Err(io::Error::other(
            "The done cleanup folder is not a directory; ask the owner to inspect it",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other(
                "The done cleanup folder is not private; ask the owner to inspect it",
            ));
        }
    }
    Ok(path)
}

fn read(path: &Path) -> io::Result<Value> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Invalid done cleanup record"));
    }
    let mut bytes = Vec::new();
    file.take(BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > BYTES {
        return Err(io::Error::other("Done cleanup record is too large"));
    }
    serde_json::from_slice(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// Save before an endpoint is made or a previous marker is replaced. A partial write
/// cannot replace an existing record; the run lock serializes changes.
pub(super) fn record(dir: &Path, marker: &Value) -> io::Result<()> {
    let Some(root) = marker.get("socketRoot") else {
        return Ok(());
    };
    let id = marker
        .get("livenessId")
        .and_then(Value::as_str)
        .filter(|id| super::valid_id(id))
        .ok_or_else(|| {
            io::Error::other("Invalid done cleanup identity; ask the owner to inspect the marker")
        })?;
    let pid = marker
        .get("pid")
        .and_then(Value::as_u64)
        .filter(|&pid| pid > 0 && u32::try_from(pid).is_ok())
        .ok_or_else(|| {
            io::Error::other("Invalid done cleanup process; ask the owner to inspect the marker")
        })?;
    let start = marker
        .get("processStart")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            io::Error::other(
                "Missing done cleanup process identity; ask the owner to inspect the marker",
            )
        })?;
    let root = root
        .as_str()
        .filter(|root| !root.is_empty() && root.len() < 104)
        .ok_or_else(|| {
            io::Error::other("Invalid done cleanup root; ask the owner to inspect the marker")
        })?;
    let mut value =
        json!({"socketRoot": root, "livenessId": id, "pid": pid, "processStart": start});
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(meta) = fs::metadata(root) {
            value["rootDevice"] = json!(meta.dev());
            value["rootInode"] = json!(meta.ino());
        }
    }
    let bytes = serde_json::to_vec(&value)?;
    let name = adlc_evidence::sha256(&bytes);
    let name = name.strip_prefix("sha256:").unwrap_or(&name);
    let folder = folder(dir, true)?;
    let path = folder.join(format!("{name}.json"));
    match read(&path) {
        Ok(existing) if existing == value => return File::open(&folder)?.sync_all(),
        Ok(_) => {
            return Err(io::Error::other(
                "Conflicting done cleanup record; ask the owner to inspect it",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    if fs::read_dir(&folder)?.take(LIMIT).count() >= LIMIT {
        return Err(io::Error::other(
            "Too many pending done cleanup records; ask the owner to inspect them",
        ));
    }
    adlc_evidence::write_atomic(&path, &bytes)?;
    // Failure keeps the interrupted marker and prevents socket creation, so an
    // unpersisted cleanup identity cannot be lost on a host crash.
    File::open(&folder)?.sync_all()
}

/// Retry only a bounded set. Corrupt records and unverified endpoints stay for inspection.
pub(super) fn sweep(dir: &Path) {
    let Ok(folder) = folder(dir, false) else {
        return;
    };
    let Ok(entries) = fs::read_dir(&folder) else {
        return;
    };
    for entry in entries.take(LIMIT).flatten() {
        let path = entry.path();
        let Ok(value) = read(&path) else { continue };
        let Some(object) = value.as_object() else {
            continue;
        };
        let valid = object
            .get("socketRoot")
            .and_then(Value::as_str)
            .is_some_and(|root| Path::new(root).is_absolute() && root.len() < 104)
            && object
                .get("livenessId")
                .and_then(Value::as_str)
                .is_some_and(super::valid_id)
            && object
                .get("pid")
                .and_then(Value::as_u64)
                .is_some_and(|pid| pid > 0 && u32::try_from(pid).is_ok())
            && object.get("processStart").and_then(Value::as_u64).is_some();
        let Ok(bytes) = serde_json::to_vec(&value) else {
            continue;
        };
        let digest = adlc_evidence::sha256(&bytes);
        let expected = format!("{}.json", digest.strip_prefix("sha256:").unwrap_or(&digest));
        if !valid
            || entry.file_name() != std::ffi::OsStr::new(&expected)
            || !super::root_matches(&value)
        {
            continue;
        }
        super::reap(dir, &value);
        if super::endpoint_gone(&value) {
            let _ = fs::remove_file(path);
            adlc_evidence::sync_dir(&folder);
        }
    }
}
