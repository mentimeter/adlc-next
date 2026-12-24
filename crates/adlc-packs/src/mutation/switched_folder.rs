//! The switched folder of a run in the system temporary folder, and its cleanup (contract,
//! "Mutation: switched build", "The switched folder").
//!
//! A run's state is in the Git folder, so its switched copy and build are in the system
//! temporary folder. The folder holds `owner.json`, which names the checkout and the state
//! folder of its run. The write guard reads the checkout, so it denies agent writes there.
//! The run folder records the folder in [`RECORD`]. The core removes the folder when the
//! run is stopped or finished, and a mutation call removes each folder whose run folder is
//! gone.
use super::*;
pub use adlc_paths::switched_copy::{OWNER_FILE, PREFIX};

/// The file in the run folder that names the switched folder of the run.
pub const RECORD: &str = "switched-folder.json";

/// What [`claim`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Claim {
    /// The folder was the core's own already: its owner and the run's record name it.
    Kept,
    /// The folder was not the core's own, such as one that an agent made first. The core
    /// made it again, empty, and claimed it.
    Fresh,
    /// The core could not claim the folder. The switched build is not used, because the
    /// guard could not protect it.
    Failed,
}

/// Claims the switched folder `dir` of the run whose mutation state is `state`, in the
/// checkout `top`: `owner.json` in the folder and the record in the run folder. A folder
/// that both do not name already is made again first, so nothing that another program put
/// there before the claim is used.
pub(crate) fn claim(top: &Path, state: &Path, dir: &Path) -> Claim {
    let top = top.canonicalize().unwrap_or_else(|_| top.to_path_buf());
    let owner = json!({"top": top, "state": state});
    let Some(run_dir) = state.parent() else {
        return Claim::Failed;
    };
    let read = |path: &Path| {
        fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    };
    let ours = read(&run_dir.join(RECORD)).is_some_and(|record| record["path"] == json!(dir))
        && read(&dir.join(OWNER_FILE)).is_some_and(|saved| saved == owner)
        && parallel::private_and_ours(dir, state);
    let claim = if ours {
        Claim::Kept
    } else {
        if is_switched_folder(dir) && fs::remove_dir_all(dir).is_err() {
            return Claim::Failed;
        }
        if parallel::private_dir(dir).is_err() || !parallel::private_and_ours(dir, state) {
            return Claim::Failed;
        }
        Claim::Fresh
    };
    let written =
        adlc_evidence::write_atomic(&dir.join(OWNER_FILE), format!("{owner}\n").as_bytes()).is_ok()
            && adlc_evidence::write_atomic(
                &run_dir.join(RECORD),
                format!("{}\n", json!({"path": dir})).as_bytes(),
            )
            .is_ok();
    if written { claim } else { Claim::Failed }
}

/// Whether `dir` is a switched folder of the core in the system temporary folder: its name
/// has [`PREFIX`], its parent is that folder, and it is a folder, not a link. Only such a
/// folder is ever removed.
fn is_switched_folder(dir: &Path) -> bool {
    let named = dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(PREFIX) && name.len() > PREFIX.len());
    named
        && dir
            .parent()
            .is_some_and(|parent| parent.canonicalize().ok() == Some(temp_folder()))
        && fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir())
}

/// The real place of the system temporary folder.
fn temp_folder() -> PathBuf {
    // scratch: allow: reads the place of the temp folder to find the core's own folders there.
    let temp = std::env::temp_dir();
    temp.canonicalize().unwrap_or(temp)
}

/// Removes one switch folder of this run, and never follows a link.
fn remove_switch_part(path: &Path) {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
            let _ = fs::remove_dir_all(path);
        }
        Ok(_) => {
            let _ = fs::remove_file(path);
        }
        Err(_) => {}
    }
}

/// Removes the switched folder of the run in `run_dir`, by its record and by its name, and
/// the record. Nothing else is removed. A kept folder keeps its source copy and build; only
/// the switch folder of this run goes, and only while this call holds the kept folder's
/// lease.
pub fn remove(run_dir: &Path) {
    let record = run_dir.join(RECORD);
    let recorded = fs::read(&record)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| value["path"].as_str().map(PathBuf::from));
    let state = run_dir.join("mutation");
    if let Some(dir) = recorded {
        if crate::kept_folder::is_kept_switched(&dir) {
            if let Some(root) = dir.parent()
                && let Some(top) = crate::kept_folder::owner_top(root)
                && let Some(lease) = crate::kept_folder::acquire(&top)
                && lease.root == root.canonicalize().unwrap_or_else(|_| root.to_path_buf())
            {
                let name = fs::read(state.join("switched.json"))
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                    .and_then(|value| switched::saved_name(&value).map(str::to_owned));
                if let Some(name) = name {
                    remove_switch_part(&dir.join(name));
                }
            }
        } else if is_switched_folder(&dir) {
            let _ = fs::remove_dir_all(&dir);
        }
    }
    let named = switched::work_dir(&state);
    if is_switched_folder(&named) {
        let _ = fs::remove_dir_all(&named);
    }
    let _ = fs::remove_file(record);
}

/// Removes each switched folder of the core whose run folder is gone, such as after a run
/// folder was removed. A folder without a readable owner stays, and so does a folder whose
/// run folder cannot be checked, such as on a drive that is not there now.
pub(crate) fn sweep() {
    let temp = temp_folder();
    let Ok(entries) = fs::read_dir(&temp) else {
        return;
    };
    for entry in entries.flatten() {
        // The name first: the temporary folder can hold many other entries.
        if !entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(PREFIX))
        {
            continue;
        }
        let dir = entry.path();
        if !is_switched_folder(&dir) {
            continue;
        }
        let Some(state) = fs::read(dir.join(OWNER_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|owner| owner["state"].as_str().map(PathBuf::from))
        else {
            continue;
        };
        // Only a folder of a run whose folder is certainly gone. A folder of another user
        // stays, as only its owner can remove it.
        if state
            .parent()
            .is_some_and(|run_dir| matches!(run_dir.try_exists(), Ok(false)))
        {
            let _ = fs::remove_dir_all(&dir);
        }
    }
}
