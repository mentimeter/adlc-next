//! Reject extra worktree files in the current run's planning folder.
use crate::refusal::Refusal;
use crate::run_record::Written;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// `written` is the run record that the core last committed. A `run-record.json` with its bytes
/// is the core's own and not extra: a passing `done` from plan approval on folds the run files
/// into it, and a planning step can run again after that.
pub(crate) fn check(top: &Path, folder: &str, written: Option<&Written>) -> Result<(), Refusal> {
    let mut relative = PathBuf::new();
    for component in [".adlc", "changes", folder] {
        relative.push(component);
        match fs::symlink_metadata(top.join(&relative)) {
            Ok(metadata) if metadata.file_type().is_dir() => {}
            Ok(_) => return Err(extras(&[relative])),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(unreadable(&relative, &error)),
        }
    }

    let mut paths = Vec::new();
    collect(top, &relative, &relative, written, &mut paths)?;
    paths.sort();
    if paths.is_empty() {
        Ok(())
    } else {
        Err(extras(&paths))
    }
}

fn collect(
    top: &Path,
    root: &Path,
    dir: &Path,
    written: Option<&Written>,
    extras: &mut Vec<PathBuf>,
) -> Result<(), Refusal> {
    let entries = fs::read_dir(top.join(dir)).map_err(|error| unreadable(dir, &error))?;
    let mut entries = entries
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| unreadable(dir, &error))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = dir.join(entry.file_name());
        let kind = entry
            .file_type()
            .map_err(|error| unreadable(&path, &error))?;
        let name = path.strip_prefix(root).expect("entry is under run folder");
        // Only the core writes the run record, so any other copy is extra.
        let allowed = name.to_str().is_some_and(|name| {
            adlc_evidence::run_data::listed(name)
                && (name != adlc_evidence::run_data::RUN_RECORD
                    || (kind.is_file() && own_record(&top.join(&path), written)))
        });
        if kind.is_dir() {
            if allowed {
                extras.push(path.clone());
            }
            collect(top, root, &path, written, extras)?;
        } else if !kind.is_file() || !allowed {
            extras.push(path);
        }
    }
    Ok(())
}

/// Whether the file at `path` holds the bytes of the record that the core last committed.
fn own_record(path: &Path, written: Option<&Written>) -> bool {
    written.is_some_and(|written| {
        fs::read(path).is_ok_and(|bytes| adlc_evidence::sha256(&bytes) == written.sha256)
    })
}

fn extras(paths: &[PathBuf]) -> Refusal {
    let names = paths
        .iter()
        .map(|path| format!("{:?}", crate::path_text::relative(path)))
        .collect::<Vec<_>>()
        .join(", ");
    Refusal::new(
        "plan-extra-files",
        format!("The run folder contains extra files or non-regular artifacts: {names}."),
        "Move the listed extras outside the run folder or remove them. Keep ticket.json, spec.md and questions.json; restore any that are not regular files. For checks, use an existing unit test case, a repository script or a tracked file instead, then call done again.",
    )
}

fn unreadable(path: &Path, error: &io::Error) -> Refusal {
    Refusal::new(
        "plan-folder-unreadable",
        format!(
            "Cannot inspect {:?}: {error}.",
            crate::path_text::relative(path)
        ),
        "Make the run folder readable, then call done.",
    )
}
