//! Resolve paths on disk before applying repository-relative rules.

// `super`, not `crate`: tests/it/windows_names.rs includes this file beside `normalise`.
use super::normalise::{PathError, fold_path_names, normalise};

/// Keep the text spelling for protected rules and every possible written path.
pub(crate) struct Paths {
    pub text: Option<String>,
    pub written: Vec<String>,
    pub visited: Vec<String>,
}

pub(crate) enum ResolveError {
    Path(PathError),
    #[cfg(unix)]
    Disk(String),
    #[cfg(unix)]
    NotDirectory(String),
}

impl From<PathError> for ResolveError {
    fn from(error: PathError) -> Self {
        Self::Path(error)
    }
}

/// Synthetic roots and Windows paths keep their text-only behaviour.
pub(crate) fn resolve(root: &str, cwd: Option<&str>, raw: &str) -> Result<Paths, ResolveError> {
    resolve_path(root, cwd, raw, false)
}

/// Keep every path and disk check, allowing only Go's exact `...` segment.
pub(crate) fn resolve_path(
    root: &str,
    cwd: Option<&str>,
    raw: &str,
    go_pattern: bool,
) -> Result<Paths, ResolveError> {
    #[cfg(unix)]
    if !root.starts_with("\\\\")
        && !has_drive(root)
        && let Ok(canonical_root) = std::fs::canonicalize(root)
    {
        return physical(root, &canonical_root, cwd, raw, go_pattern);
    }
    let path = normalise(root, cwd, raw)?;
    windows_spellings(
        Paths {
            text: Some(path.clone()),
            written: vec![path],
            visited: text_visits(root, cwd, raw),
        },
        go_pattern,
    )
}

fn windows_spellings(mut paths: Paths, go_pattern: bool) -> Result<Paths, ResolveError> {
    // Check the text too: a physical alias must not erase its protected spelling.
    if let Some(text) = &paths.text
        && let Some(folded) = fold_path_names(text, go_pattern)?
    {
        paths.written.push(folded);
    }
    for at in 0..paths.written.len() {
        if let Some(folded) = fold_path_names(&paths.written[at], go_pattern)? {
            paths.written.push(folded);
        }
    }
    for at in 0..paths.visited.len() {
        if let Some(folded) = fold_path_names(&paths.visited[at], go_pattern)? {
            paths.visited.push(folded);
        }
    }
    Ok(paths)
}

/// Keep prefixes seen before a later `..` removes them.
fn text_visits(root: &str, cwd: Option<&str>, raw: &str) -> Vec<String> {
    let windows = root.starts_with("\\\\") || has_drive(root);
    let raw = if windows {
        raw.replace('\\', "/")
    } else {
        raw.into()
    };
    let joined = if raw.starts_with('/') || has_drive(&raw) {
        raw
    } else {
        format!("{}/{raw}", cwd.unwrap_or("."))
    };
    let joined = if windows {
        joined.replace('\\', "/")
    } else {
        joined
    };
    let mut visited = Vec::new();
    for (at, _) in joined
        .match_indices('/')
        .chain(std::iter::once((joined.len(), "")))
    {
        if let Ok(path) = normalise(root, None, &joined[..at]) {
            visited.push(path);
        }
    }
    visited
}

fn has_drive(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes.get(2) != Some(&b':')
}

#[cfg(unix)]
fn physical(
    root: &str,
    canonical_root: &std::path::Path,
    cwd: Option<&str>,
    raw: &str,
    go_pattern: bool,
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
        let reason = format!("Cannot resolve `{raw}` on disk: {error}.");
        if error.kind() == std::io::ErrorKind::NotADirectory {
            ResolveError::NotDirectory(reason)
        } else {
            ResolveError::Disk(reason)
        }
    };
    let absolute = std::path::absolute(absolute).map_err(disk_error)?;
    let relative = |path: &Path| -> Result<String, ResolveError> {
        let path = path.strip_prefix(canonical_root).map_err(|_| outside())?;
        path.to_str().map(str::to_string).ok_or_else(|| {
            ResolveError::Disk(format!(
                "Cannot read the resolved path of `{raw}` as UTF-8."
            ))
        })
    };
    // Tools may fold `..` as text or follow the physical parent. Check both.
    let mut folded = std::path::PathBuf::new();
    for part in absolute.components() {
        match part {
            std::path::Component::ParentDir => {
                folded.pop();
            }
            std::path::Component::CurDir => {}
            _ => folded.push(part.as_os_str()),
        }
    }
    let mut written = Vec::with_capacity(4);
    let mut disk_visits = Vec::new();
    for path in [&absolute, &folded] {
        // A tool may replace the link itself or write through it.
        let link = match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => walk(parent, &mut disk_visits)
                .map_err(disk_error)?
                .join(name),
            _ => walk(path, &mut disk_visits).map_err(disk_error)?,
        };
        written.push(relative(&link)?);
        written.push(relative(
            &walk(path, &mut disk_visits).map_err(disk_error)?,
        )?);
    }
    let canonical_text = canonical_root.to_str().ok_or_else(|| {
        ResolveError::Disk(format!(
            "Cannot read the repository root of `{raw}` as UTF-8."
        ))
    })?;
    let text = normalise(root, cwd, raw)
        .or_else(|_| normalise(canonical_text, cwd, raw))
        .ok();
    let mut visited = text_visits(root, cwd, raw);
    visited.extend(disk_visits.iter().filter_map(|path| relative(path).ok()));
    windows_spellings(
        Paths {
            text,
            written,
            visited,
        },
        go_pattern,
    )
}

/// Walk before folding `..`: a symlink changes the physical parent.
#[cfg(unix)]
fn walk(
    path: &std::path::Path,
    visited: &mut Vec<std::path::PathBuf>,
) -> std::io::Result<std::path::PathBuf> {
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
            if missing {
                match fs::symlink_metadata(&resolved) {
                    Ok(_) => missing = false,
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
        } else if part != "." {
            let candidate = resolved.join(&part);
            visited.push(candidate.clone());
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
        visited.push(resolved.clone());
    }
    Ok(resolved)
}
