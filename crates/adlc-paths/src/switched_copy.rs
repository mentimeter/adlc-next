//! The switched folder of mutation in the system temporary folder (contract section 8,
//! "Writes outside the worktree", and "Mutation: switched build").
//!
//! A run builds its mutants behind switches in a folder outside the Git folder, whose name
//! starts with [`PREFIX`]. The folder holds [`OWNER_FILE`], which names the checkout of its
//! run. The guard denies a write into such a folder of the checkout that it guards, so an
//! agent cannot change the copy or its build between two `done` calls. The folder of
//! another checkout, such as a copy whose own tests run the guard, keeps the rules of any
//! path outside the worktree.

use std::path::{Component, Path, PathBuf};

/// The start of the name of a switched folder.
pub const PREFIX: &str = "adlc-next-switched-";

/// The start of the name of a kept build folder, which holds the switched folder of the
/// checkout in its `switched` folder.
pub const KEPT_PREFIX: &str = "adlc-next-kept-";

/// The file in a switched folder that names its checkout, as JSON with `top`.
pub const OWNER_FILE: &str = "owner.json";

/// Whether `real`, the real place of a written path, lies in a switched folder whose owner
/// is the checkout `root`. A folder without a readable owner names no checkout.
pub fn denied(root: &str, real: &Path) -> bool {
    let roots = [
        Some(std::path::PathBuf::from(root)),
        std::fs::canonicalize(root).ok(),
    ];
    real.ancestors().any(|folder| {
        folder
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                let name = name.to_ascii_lowercase();
                name.starts_with(PREFIX) || name.starts_with(KEPT_PREFIX)
            })
            && std::fs::read(folder.join(OWNER_FILE))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                .and_then(|owner| owner["top"].as_str().map(std::path::PathBuf::from))
                .is_some_and(|top| roots.iter().flatten().any(|root| *root == top))
    })
}

/// The reason of a denied write into a switched folder of this checkout.
pub const REASON: &str = "This path is in the switched copy of a mutation run of this checkout: the core builds and runs mutants there, so no agent writes there (contract section 8, \"Writes outside the worktree\").";

/// The next action of that denial.
pub const NEXT: &str = "Leave the switched copy as it is. Change the source in the repository, then call done; the core updates the copy itself.";

/// Whether a write of `raw`, read from `cwd` under `root`, lands in a switched folder of
/// the checkout `root`. A home path starts at the home folder, as for any write outside the
/// worktree.
pub fn denies(root: &str, cwd: Option<&str>, raw: &str) -> bool {
    let path = match raw.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            let Some(home) = crate::decide::home_folder() else {
                return false;
            };
            home.join(rest.trim_start_matches(['/', '\\']))
        }
        Some(_) => return false,
        None => Path::new(root).join(cwd.unwrap_or("")).join(raw),
    };
    denied(root, &lexical(&path)) || denied(root, &real_place(&path))
}

/// `path` with each `.` part left out and each `..` part taking away the part before it.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// The real place of `path`: the deepest folder that exists, through its links, then the
/// other parts. A `..` part among those other parts takes away the part before it.
fn real_place(path: &Path) -> PathBuf {
    let mut existing = path;
    let mut rest = Vec::new();
    loop {
        if let Ok(real) = std::fs::canonicalize(existing) {
            let joined = rest
                .iter()
                .rev()
                .fold(real, |path: PathBuf, part| path.join(part));
            return lexical(&joined);
        }
        match (existing.file_name(), existing.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name.to_os_string());
                existing = parent;
            }
            // A part such as `..` has no name: the rest stays as written.
            _ => return lexical(path),
        }
    }
}
