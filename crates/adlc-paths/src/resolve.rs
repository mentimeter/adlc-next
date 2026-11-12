//! Resolve paths on disk before applying repository-relative rules.

use crate::normalise::{PathError, normalise};

/// Keep the text spelling for frozen rules, and check both written paths.
pub(crate) struct Paths {
    pub text: Option<String>,
    pub link: String,
    pub target: String,
}

pub(crate) enum ResolveError {
    Path(PathError),
    #[cfg(unix)]
    Disk(String),
}

impl From<PathError> for ResolveError {
    fn from(error: PathError) -> Self {
        Self::Path(error)
    }
}

/// Synthetic roots and Windows paths keep their text-only behaviour.
pub(crate) fn resolve(root: &str, cwd: Option<&str>, raw: &str) -> Result<Paths, ResolveError> {
    #[cfg(unix)]
    if !root.starts_with("\\\\")
        && !has_drive(root)
        && let Ok(canonical_root) = std::fs::canonicalize(root)
    {
        return physical(root, &canonical_root, cwd, raw);
    }
    let path = normalise(root, cwd, raw)?;
    Ok(Paths {
        text: Some(path.clone()),
        link: path.clone(),
        target: path,
    })
}

#[cfg(unix)]
fn has_drive(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

#[cfg(unix)]
fn physical(
    root: &str,
    canonical_root: &std::path::Path,
    cwd: Option<&str>,
    raw: &str,
) -> Result<Paths, ResolveError> {
    use std::path::Path;

    let outside = || PathError::OutsideRoot { raw: raw.into() };
    let cwd = cwd.filter(|cwd| !cwd.is_empty());
    if raw.starts_with('~')
        || (!Path::new(raw).is_absolute() && cwd.is_some_and(|cwd| cwd.starts_with('~')))
    {
        return Err(PathError::Home { raw: raw.into() }.into());
    }
    let drive_absolute =
        |text: &str| has_drive(text) && matches!(text.as_bytes().get(2), None | Some(b'/'));
    if drive_absolute(raw) || (!Path::new(raw).is_absolute() && cwd.is_some_and(drive_absolute)) {
        return Err(outside().into());
    }
    let absolute = if Path::new(raw).is_absolute() {
        Path::new(raw).to_path_buf()
    } else {
        Path::new(root).join(cwd.unwrap_or("")).join(raw)
    };
    let disk_error = |error: std::io::Error| {
        ResolveError::Disk(format!("Cannot resolve `{raw}` on disk: {error}."))
    };
    let relative = |path: &Path| -> Result<String, ResolveError> {
        let path = path.strip_prefix(canonical_root).map_err(|_| outside())?;
        path.to_str().map(str::to_string).ok_or_else(|| {
            ResolveError::Disk(format!(
                "Cannot read the resolved path of `{raw}` as UTF-8."
            ))
        })
    };
    // A tool may replace the link itself or write through it. Both must be safe.
    let link = match (absolute.parent(), absolute.file_name()) {
        (Some(parent), Some(name)) => walk(parent).map_err(disk_error)?.join(name),
        _ => walk(&absolute).map_err(disk_error)?,
    };
    let link = relative(&link)?;
    let target = relative(&walk(&absolute).map_err(disk_error)?)?;
    let canonical_text = canonical_root.to_str().ok_or_else(|| {
        ResolveError::Disk(format!(
            "Cannot read the repository root of `{raw}` as UTF-8."
        ))
    })?;
    let text = normalise(root, cwd, raw)
        .or_else(|_| normalise(canonical_text, cwd, raw))
        .ok();
    Ok(Paths { text, link, target })
}

/// Walk before folding `..`: a symlink changes the physical parent.
#[cfg(unix)]
fn walk(path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    use std::collections::VecDeque;
    use std::ffi::OsString;
    use std::fs;
    use std::io::{Error, ErrorKind};
    use std::path::{Path, PathBuf};

    let mut pending: VecDeque<OsString> = path
        .components()
        .map(|part| part.as_os_str().to_os_string())
        .collect();
    let mut resolved = PathBuf::new();
    let mut hops = 0;
    let mut missing = false;
    while let Some(part) = pending.pop_front() {
        if part == "/" {
            resolved.push(Path::new("/"));
        } else if part == ".." {
            resolved.pop();
        } else if part != "." {
            let candidate = resolved.join(&part);
            if missing {
                resolved = candidate;
                continue;
            }
            match fs::symlink_metadata(&candidate) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    hops += 1;
                    if hops > 40 {
                        return Err(Error::other(
                            "more than 40 symlink hops; fix the symlink chain",
                        ));
                    }
                    let target = fs::read_link(&candidate)?;
                    for part in target.components().rev() {
                        pending.push_front(part.as_os_str().to_os_string());
                    }
                }
                Ok(_) => resolved = fs::canonicalize(candidate)?,
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    resolved = candidate;
                    missing = true;
                }
                Err(error) => return Err(error),
            }
        }
    }
    Ok(resolved)
}
