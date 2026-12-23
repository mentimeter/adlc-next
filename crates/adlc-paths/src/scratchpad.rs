//! The harness's per-session scratchpad folder (contract section 8, "Agent notes").
//!
//! The harness names the folder in its own hook input, so an agent cannot choose
//! it. The guard allows a plain write there only when the write's real place on
//! disk stays inside that exact folder. Every check fails closed: a path that
//! the guard cannot place, a link out, a hard link, a `..` part or a git folder
//! keeps the normal denial for a path outside the repository.

use std::path::{Component, Path, PathBuf};

/// The real place of the scratchpad that `raw` names, or `None` when the guard
/// must not use it. `root` is the repository root.
///
/// The folder must exist as a real folder, not a link. Others must not be able
/// to write it. It must not hold the repository, and the repository must not
/// hold it.
#[cfg(unix)]
pub fn folder(root: &str, raw: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    let path = Path::new(raw);
    if !path.is_absolute() {
        return None;
    }
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if !metadata.is_dir() || metadata.permissions().mode() & 0o002 != 0 {
        return None;
    }
    let real = real_place(path)?;
    if real.parent().is_none() || has_git_part(&real) || has_mutant_workers_part(&real) {
        return None;
    }
    for root in [Some(PathBuf::from(root)), std::fs::canonicalize(root).ok()]
        .into_iter()
        .flatten()
    {
        if real.starts_with(&root) || root.starts_with(&real) {
            return None;
        }
    }
    Some(real)
}

/// Windows has no physical path check in the guard, so it never uses the folder.
#[cfg(not(unix))]
pub fn folder(_root: &str, _raw: &str) -> Option<PathBuf> {
    None
}

/// Whether a plain write of `raw`, read from `cwd` under `root`, lands inside the
/// scratchpad `raw_folder`. With `directory`, the folder itself counts too, as
/// `mkdir -p` of it changes nothing.
pub fn allows(
    root: &str,
    raw_folder: Option<&str>,
    cwd: Option<&str>,
    raw: &str,
    directory: bool,
) -> bool {
    let Some(folder) = raw_folder.and_then(|raw| folder(root, raw)) else {
        return false;
    };
    if raw.starts_with('~') || cwd.is_some_and(|cwd| cwd.starts_with('~')) {
        return false;
    }
    let path = Path::new(raw);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        Path::new(root).join(cwd.unwrap_or("")).join(path)
    };
    let Some(real) = real_place(&absolute) else {
        return false;
    };
    let inside = real.starts_with(&folder) && (real != folder || directory);
    inside && !has_git_part(&real) && !has_mutant_workers_part(&real) && !hard_linked(&real)
}

/// The start of the names of the core's own files and folders in the system temp folder,
/// such as its locks, signer folders and mutant worker copies. The temp rule never allows
/// a path with such a part.
#[cfg(unix)]
const CORE_TEMP_PREFIX: &str = "adlc-";

/// The system temp folders that the guard knows: the one that the core process sees
/// (`TMPDIR`) and `/tmp`, at their real places on disk.
#[cfg(unix)]
fn temp_folders() -> Vec<PathBuf> {
    let mut folders = Vec::new();
    // scratch: allow: reads the temp folder's place; makes no folder.
    for raw in [std::env::temp_dir(), PathBuf::from("/tmp")] {
        if let Ok(real) = std::fs::canonicalize(&raw)
            && real.is_dir()
            && real.parent().is_some()
            && !folders.contains(&real)
        {
            folders.push(real);
        }
    }
    folders
}

/// Whether a plain write of `raw`, read from `cwd` under `root`, lands inside the system
/// temp folder, outside the repository, any git checkout and the core's own files
/// (contract section 8, "Agent notes"). Such a write is work outside the run. With
/// `directory`, the temp folder itself counts too.
#[cfg(unix)]
pub fn temp_allows(root: &str, cwd: Option<&str>, raw: &str, directory: bool) -> bool {
    if raw.starts_with('~') || cwd.is_some_and(|cwd| cwd.starts_with('~')) {
        return false;
    }
    let path = Path::new(raw);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        Path::new(root).join(cwd.unwrap_or("")).join(path)
    };
    let Some(real) = real_place(&absolute) else {
        return false;
    };
    let roots: Vec<PathBuf> = [Some(PathBuf::from(root)), std::fs::canonicalize(root).ok()]
        .into_iter()
        .flatten()
        .collect();
    let Some(folder) = temp_folders().into_iter().find(|folder| {
        real.starts_with(folder)
            && (&real != folder || directory)
            && !roots.iter().any(|root| folder.starts_with(root))
    }) else {
        return false;
    };
    if roots.iter().any(|root| real.starts_with(root)) || has_git_part(&real) || hard_linked(&real)
    {
        return false;
    }
    let below = real.strip_prefix(&folder).unwrap_or(Path::new(""));
    let core_or_run_part = below.components().any(|component| {
        component.as_os_str().to_str().is_none_or(|part| {
            let part = part.to_ascii_lowercase();
            part.starts_with(CORE_TEMP_PREFIX) || part == ".adlc"
        })
    });
    // A folder that holds a `.git` entry is a checkout, maybe another worktree of this
    // repository: it keeps the normal rules.
    let in_checkout = real
        .ancestors()
        .take_while(|ancestor| ancestor.starts_with(&folder) && *ancestor != folder)
        .any(|ancestor| std::fs::symlink_metadata(ancestor.join(".git")).is_ok());
    !core_or_run_part && !in_checkout
}

/// Windows has no physical path check in the guard, so it never uses the temp folder.
#[cfg(not(unix))]
pub fn temp_allows(_root: &str, _cwd: Option<&str>, _raw: &str, _directory: bool) -> bool {
    false
}

/// The place on disk that `path` names: the real place of its longest existing
/// part, then the parts that do not exist yet. `None` when the path has a `..`
/// part, or when an existing part cannot be followed, such as a broken link.
fn real_place(path: &Path) -> Option<PathBuf> {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::ParentDir => return None,
            Component::CurDir => {}
            other => parts.push(other),
        }
    }
    let mut existing = parts.len();
    while existing > 0 {
        let prefix: PathBuf = parts[..existing].iter().collect();
        if std::fs::symlink_metadata(&prefix).is_ok() {
            break;
        }
        existing -= 1;
    }
    let prefix: PathBuf = parts[..existing].iter().collect();
    let mut real = std::fs::canonicalize(&prefix).ok()?;
    for part in &parts[existing..] {
        real.push(part);
    }
    Some(real)
}

/// Whether a part of `path` names a git folder, such as `.git` or `repo.git`.
/// The start of the name of the folder that holds a run's mutant worker copies (contract,
/// "Mutation: parallel workers"). An agent never writes there, so the scratchpad rule never
/// allows a path with such a part.
pub const MUTANT_WORKERS_PREFIX: &str = "adlc-next-mutants-";

fn has_mutant_workers_part(path: &Path) -> bool {
    path.components().any(|component| {
        component
            .as_os_str()
            .to_str()
            .is_none_or(|part| part.to_ascii_lowercase().starts_with(MUTANT_WORKERS_PREFIX))
    })
}

fn has_git_part(path: &Path) -> bool {
    path.components().any(|component| {
        component.as_os_str().to_str().is_none_or(|part| {
            let part = part.trim_end_matches(['.', ' ']).to_ascii_lowercase();
            part == ".git" || part.ends_with(".git")
        })
    })
}

/// Whether `path` is an existing file with more than one name. A write to it
/// would change the other names too, which can be files in the repository.
fn hard_linked(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::symlink_metadata(path).is_ok_and(|file| !file.is_dir() && file.nlink() > 1)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        true
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A test folder with a repository, a scratchpad and a folder beside them.
    /// The guard removes the folder at the end of the test.
    fn scratch(label: &str) -> (adlc_conformance::fixture::Scratch, PathBuf) {
        let guard = adlc_conformance::fixture::Scratch::temp(&format!("scratchpad-{label}"));
        std::fs::create_dir_all(guard.join("repo/src")).unwrap();
        std::fs::create_dir_all(guard.join("pad")).unwrap();
        std::fs::create_dir_all(guard.join("other")).unwrap();
        let base = std::fs::canonicalize(&*guard).unwrap();
        (guard, base)
    }

    fn check(base: &Path, raw: &str) -> bool {
        let root = base.join("repo");
        let pad = base.join("pad");
        allows(
            root.to_str().unwrap(),
            Some(pad.to_str().unwrap()),
            None,
            raw,
            false,
        )
    }

    #[test]
    fn a_plain_write_inside_the_folder_passes() {
        let (_guard, base) = scratch("plain");
        assert!(check(&base, base.join("pad/notes.md").to_str().unwrap()));
        assert!(check(&base, base.join("pad/new/deep.md").to_str().unwrap()));
        assert!(!check(&base, base.join("pad").to_str().unwrap()));
    }

    #[test]
    fn escapes_and_other_folders_stay_out() {
        let (_guard, base) = scratch("escape");
        let text = |rel: &str| base.join(rel).to_string_lossy().into_owned();
        assert!(!check(&base, &text("other/notes.md")));
        assert!(!check(&base, &text("pad/../other/notes.md")));
        assert!(!check(&base, &text("pad/../repo/src/a.rs")));
        assert!(!check(&base, &text("pad/.git/config")));
        assert!(!check(&base, "~/notes.md"));
        assert!(!check(&base, "notes.md"));
        std::os::unix::fs::symlink(base.join("repo/src"), base.join("pad/src")).unwrap();
        assert!(!check(&base, &text("pad/src/a.rs")));
        std::os::unix::fs::symlink(base.join("repo/src/a.rs"), base.join("pad/link.rs")).unwrap();
        assert!(!check(&base, &text("pad/link.rs")));
        std::os::unix::fs::symlink(base.join("gone"), base.join("pad/broken")).unwrap();
        assert!(!check(&base, &text("pad/broken")));
        std::fs::write(base.join("repo/src/b.rs"), "x").unwrap();
        std::fs::hard_link(base.join("repo/src/b.rs"), base.join("pad/b.rs")).unwrap();
        assert!(!check(&base, &text("pad/b.rs")));
    }

    #[test]
    fn an_unsafe_folder_is_not_used() {
        use std::os::unix::fs::PermissionsExt;
        let (_guard, base) = scratch("unsafe");
        let root = base.join("repo");
        let root = root.to_str().unwrap();
        // Relative, missing, the repository, a folder that holds it, or one below it.
        for raw in [
            "pad".to_string(),
            base.join("missing").to_string_lossy().into_owned(),
            root.to_string(),
            base.to_string_lossy().into_owned(),
            base.join("repo/src").to_string_lossy().into_owned(),
            "/".to_string(),
        ] {
            assert_eq!(folder(root, &raw), None, "{raw}");
        }
        // A link to a folder, and a folder that others may write.
        std::os::unix::fs::symlink(base.join("other"), base.join("alias")).unwrap();
        assert_eq!(folder(root, base.join("alias").to_str().unwrap()), None);
        std::fs::set_permissions(base.join("other"), std::fs::Permissions::from_mode(0o777))
            .unwrap();
        assert_eq!(folder(root, base.join("other").to_str().unwrap()), None);
        assert_eq!(
            folder(root, base.join("pad").to_str().unwrap()),
            Some(base.join("pad"))
        );
    }
}
