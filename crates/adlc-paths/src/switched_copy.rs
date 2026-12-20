//! The switched folder of mutation in the system temporary folder (contract section 8,
//! "Writes outside the worktree", and "Mutation: switched build").
//!
//! A run builds its mutants behind switches in a folder outside the Git folder, whose name
//! starts with [`PREFIX`]. The folder holds [`OWNER_FILE`], which names the checkout of its
//! run. The guard denies a write into such a folder of the checkout that it guards, so an
//! agent cannot change the copy or its build between two `done` calls. The folder of
//! another checkout, such as a copy whose own tests run the guard, keeps the rules of any
//! path outside the worktree.

use std::path::Path;

/// The start of the name of a switched folder.
pub const PREFIX: &str = "adlc-next-switched-";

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
            .is_some_and(|name| name.to_ascii_lowercase().starts_with(PREFIX))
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
/// the checkout `root`. A home path names no such folder.
pub fn denies(root: &str, cwd: Option<&str>, raw: &str) -> bool {
    if raw.starts_with('~') {
        return false;
    }
    let path = Path::new(raw);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        Path::new(root).join(cwd.unwrap_or("")).join(path)
    };
    // The real place of the deepest existing folder, then the rest as written.
    let mut existing = absolute.as_path();
    let mut rest = Vec::new();
    let real = loop {
        if let Ok(real) = std::fs::canonicalize(existing) {
            break rest
                .iter()
                .rev()
                .fold(real, |path: std::path::PathBuf, part| path.join(part));
        }
        match (existing.file_name(), existing.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name.to_os_string());
                existing = parent;
            }
            _ => return false,
        }
    };
    denied(root, &real) || denied(root, &absolute)
}
