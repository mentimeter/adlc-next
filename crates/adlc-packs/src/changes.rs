//! The diff starts at the commit recorded when the run opened.
use crate::PackError;
use std::{
    collections::BTreeSet,
    path::Path,
    process::{Command, Output, Stdio},
};

fn git(top: &Path, args: &[&str]) -> Result<Output, PackError> {
    Command::new("git")
        .args(args)
        .current_dir(top)
        .stdin(Stdio::null())
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .map_err(|e| error(format!("Cannot run git: {e}.")))
}
fn error(message: String) -> PackError {
    PackError::new(
        message,
        "Check git and the run folder, restore the run's base file if needed, then repeat the request.",
    )
}
fn success(out: Output) -> Result<Vec<u8>, PackError> {
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(error(format!(
            "Git failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )))
    }
}
pub fn record_base(top: &Path, run_dir: &Path) -> Result<(), PackError> {
    let head = git(top, &["rev-parse", "--verify", "-q", "HEAD^{commit}"])?;
    let bytes = if head.status.code() == Some(1) {
        // Write the empty tree too, so diff works in an otherwise empty object store.
        success(git(top, &["hash-object", "-w", "-t", "tree", "--stdin"])?)?
    } else {
        success(head)?
    };
    std::fs::write(run_dir.join("base"), bytes)
        .map_err(|e| error(format!("Cannot record the run base: {e}.")))
}
pub fn base(run_dir: &Path) -> Result<String, PackError> {
    let text = std::fs::read_to_string(run_dir.join("base"))
        .map_err(|e| error(format!("Cannot read the run base: {e}.")))?;
    let id = text.trim();
    if ![40, 64].contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(error("The run base is not a git object id.".into()));
    }
    Ok(id.into())
}
pub fn changed_files(top: &Path, base: &str) -> Result<Vec<String>, PackError> {
    let diff = success(git(
        top,
        &["diff", "--name-only", "-z", "--no-renames", base, "--"],
    )?)?;
    let untracked = success(git(
        top,
        &["ls-files", "--others", "--exclude-standard", "-z"],
    )?)?;
    let mut paths = BTreeSet::new();
    for bytes in [diff, untracked] {
        for file in bytes.split(|b| *b == 0).filter(|s| !s.is_empty()) {
            let path = std::str::from_utf8(file).map_err(|_| {
                error("A changed path is not UTF-8. Rename it to a UTF-8 path.".into())
            })?;
            paths.insert(path.into());
        }
    }
    Ok(paths.into_iter().collect())
}
