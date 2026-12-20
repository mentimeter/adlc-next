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

/// Writes `owner.json` in the switched folder `dir` and the record in the run folder of
/// `state`. `top` is the checkout. A failed write gives `false`: then the switched build is
/// not used, because the guard could not protect its folder.
pub(crate) fn claim(top: &Path, state: &Path, dir: &Path) -> bool {
    let top = top.canonicalize().unwrap_or_else(|_| top.to_path_buf());
    let owner = json!({"top": top, "state": state});
    let Some(run_dir) = state.parent() else {
        return false;
    };
    adlc_evidence::write_atomic(&dir.join(OWNER_FILE), format!("{owner}\n").as_bytes()).is_ok()
        && adlc_evidence::write_atomic(
            &run_dir.join(RECORD),
            format!("{}\n", json!({"path": dir})).as_bytes(),
        )
        .is_ok()
}

/// Whether `dir` is a switched folder of the core in the system temporary folder: its name
/// has [`PREFIX`] and its parent is that folder. Only such a folder is ever removed.
fn is_switched_folder(dir: &Path) -> bool {
    let temp = std::env::temp_dir();
    let temp = temp.canonicalize().unwrap_or(temp);
    let parent = dir.parent().map(|parent| {
        parent
            .canonicalize()
            .unwrap_or_else(|_| parent.to_path_buf())
    });
    dir.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(PREFIX) && name.len() > PREFIX.len())
        && parent.as_deref() == Some(temp.as_path())
        && fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir())
}

/// Removes the switched folder of the run in `run_dir`, by its record and by its name, and
/// the record. Nothing else is removed.
pub fn remove(run_dir: &Path) {
    let record = run_dir.join(RECORD);
    let recorded = fs::read(&record)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| value["path"].as_str().map(PathBuf::from));
    let named = switched::work_dir(&run_dir.join("mutation"));
    for dir in recorded.into_iter().chain([named]) {
        if is_switched_folder(&dir) {
            let _ = fs::remove_dir_all(&dir);
        }
    }
    let _ = fs::remove_file(record);
}

/// Removes each switched folder of the core whose run folder is gone, such as after a run
/// folder was removed. A folder without a readable owner whose state folder exists stays.
pub(crate) fn sweep() {
    let Ok(entries) = fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten() {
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
        // Only a folder of a run whose folder is gone. A folder of another user stays, as
        // only its owner can remove it.
        if state.parent().is_some_and(|run_dir| !run_dir.exists()) {
            let _ = fs::remove_dir_all(&dir);
        }
    }
}
