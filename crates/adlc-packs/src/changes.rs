//! The diff starts at the commit recorded when the run opened.
use crate::PackError;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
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

fn state_error(message: String) -> PackError {
    PackError::new(
        message,
        "The run's saved state is missing or changed. Ask the owner to restart the run with /adlc-next.",
    )
}

/// Include paths as well as content, including an explicit null for deletions.
pub(crate) fn snapshot(top: &Path, run_dir: &Path) -> Result<Value, PackError> {
    let mut files = Vec::new();
    for path in changed_files(top, &base(run_dir)?)? {
        let full = top.join(&path);
        let content = match std::fs::symlink_metadata(&full) {
            Ok(meta) if meta.file_type().is_symlink() => std::fs::read_link(&full).map(|target| {
                [
                    b"symlink\0".as_slice(),
                    target.as_os_str().as_encoded_bytes(),
                ]
                .concat()
            }),
            // Gitlinks and nested repositories are identified by their commit.
            // An uninitialised repository gets a stable directory marker.
            Ok(meta) if meta.is_dir() => Ok(match git(&full, &["rev-parse", "--verify", "HEAD"]) {
                Ok(out) if out.status.success() => out.stdout,
                _ => b"directory\0".to_vec(),
            }),
            Err(e) => Err(e),
            _ => std::fs::read(&full),
        };
        let sha256 = match content {
            Ok(bytes) => Some(format!("{:x}", Sha256::digest(bytes))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                return Err(PackError::new(
                    format!("Cannot hash changed file `{path}`: {e}."),
                    "Make the changed file readable or remove it from the change, then call done again.",
                ));
            }
        };
        files.push(json!({"path":path, "sha256":sha256}));
    }
    Ok(json!({"files":files}))
}

/// Paths whose content or presence changed, independent of snapshot entry order.
pub fn differ(before: &Value, after: &Value) -> Vec<String> {
    let files = |snapshot: &Value| -> BTreeMap<String, Value> {
        snapshot["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|file| Some((file["path"].as_str()?.into(), file["sha256"].clone())))
            .collect()
    };
    let before = files(before);
    let after = files(after);
    let paths: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    paths
        .into_iter()
        .filter(|path| before.get(*path) != after.get(*path))
        .cloned()
        .collect()
}

pub(crate) fn load_built(run_dir: &Path) -> Result<Value, PackError> {
    let bytes = std::fs::read(run_dir.join("built.json"))
        .map_err(|e| state_error(format!("Cannot read required built.json: {e}.")))?;
    serde_json::from_slice(&bytes).map_err(|e| state_error(format!("Invalid built.json: {e}.")))
}

pub(crate) fn save_built(run_dir: &Path, snapshot: &Value) -> Result<(), PackError> {
    let temp = run_dir.join("built.json.tmp");
    std::fs::write(&temp, format!("{snapshot}\n"))
        .and_then(|()| std::fs::rename(temp, run_dir.join("built.json")))
        .map_err(|e| state_error(format!("Cannot save built.json: {e}.")))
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
        .map_err(|e| state_error(format!("Cannot record the run base: {e}.")))
}
pub fn base(run_dir: &Path) -> Result<String, PackError> {
    let text = std::fs::read_to_string(run_dir.join("base"))
        .map_err(|e| state_error(format!("Cannot read the run base: {e}.")))?;
    let id = text.trim();
    if ![40, 64].contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(state_error("The run base is not a git object id.".into()));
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
/// A tracked file unchanged at build time is absent from the changed snapshot.
pub(crate) fn existed_at_base(top: &Path, base: &str, path: &str) -> Result<bool, PackError> {
    let out = git(top, &["ls-tree", "-z", "--name-only", base, "--", path])?;
    Ok(!success(out)?.is_empty())
}
pub fn changed_lines(
    top: &Path,
    base: &str,
    path: &str,
) -> Result<Option<BTreeSet<usize>>, PackError> {
    if !top.join(path).is_file() {
        return Ok(Some(BTreeSet::new()));
    }
    let untracked = success(git(
        top,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            path,
        ],
    )?)?;
    if !untracked.is_empty() {
        return Ok(None);
    }
    let diff = success(git(
        top,
        &[
            "-c",
            "core.quotepath=off",
            "diff",
            "--unified=0",
            "--inter-hunk-context=0",
            "--text",
            "--no-textconv",
            "--no-color",
            "--no-ext-diff",
            "--no-renames",
            "--diff-algorithm=histogram",
            base,
            "--",
            path,
        ],
    )?)?;
    let text = std::str::from_utf8(&diff).map_err(|_| error("Git diff is not UTF-8.".into()))?;
    let mut lines = BTreeSet::new();
    for header in text.lines().filter(|line| line.starts_with("@@ ")) {
        let range = header
            .split_whitespace()
            .nth(2)
            .and_then(|s| s.strip_prefix('+'))
            .ok_or_else(|| error("Invalid diff hunk header.".into()))?;
        let (start, count) = range.split_once(',').unwrap_or((range, "1"));
        let start = start.parse::<usize>().map_err(|e| error(e.to_string()))?;
        let count = count.parse::<usize>().map_err(|e| error(e.to_string()))?;
        let end = start
            .checked_add(count)
            .ok_or_else(|| error("Diff line number overflow.".into()))?;
        lines.extend(start..end);
    }
    Ok(Some(lines))
}
