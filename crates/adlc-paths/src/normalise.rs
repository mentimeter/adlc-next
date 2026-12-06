//! Turns the path of a tool call into a path relative to the repository root.
//!
//! This is text work only. It never asks the file system and never uses
//! `std::path`, which reads `/work/repo` as a relative path on Windows. So a
//! path means the same on every platform. Disk paths go through `resolve` too.

use std::fmt;

// A sibling file, so tests that include this file by path find it too.
#[path = "short_names.rs"]
pub mod short_names;

/// The text of a [`PathError::ShortName`] denial. Guards that act only on a named
/// protected path also act on a path with this text, so they fail closed.
pub const SHORT_NAME_UNPROVEN: &str =
    "has a part with `~` that the core cannot spell with its long Windows name";

/// Why a path cannot be made relative to the root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathError {
    /// The path leads outside the repository.
    OutsideRoot { raw: String },
    /// The path starts with `~`, which the core does not expand.
    Home { raw: String },
    /// A part consists only of dots and spaces, but is not `.` or `..`.
    DotsOnly { raw: String },
    /// A Windows drive's current folder is not known.
    DriveRelative { raw: String },
    /// A part with `~` may be a Windows short name, and the host cannot spell it in full.
    ShortName { raw: String },
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PathError::OutsideRoot { raw } => {
                write!(f, "`{raw}` is outside the repository")
            }
            PathError::Home { raw } => {
                write!(f, "`{raw}` starts with `~`, which is not expanded")
            }
            PathError::DotsOnly { raw } => {
                write!(f, "`{raw}` has a part made only of dots and spaces")
            }
            PathError::DriveRelative { raw } => {
                write!(
                    f,
                    "`{raw}` is drive-relative, and the drive's current folder is not known"
                )
            }
            PathError::ShortName { raw } => write!(f, "`{raw}` {SHORT_NAME_UNPROVEN}"),
        }
    }
}

impl std::error::Error for PathError {}

/// An extra Windows spelling, not a replacement for the name as written.
/// Patterns use this too: stars survive trimming, including the dot in `a.*`.
pub(crate) fn fold_windows_names(path: &str) -> Result<Option<String>, PathError> {
    fold_path_names(path, false)
}

/// Go runner words may contain a package wildcard segment, spelled exactly `...`.
pub(crate) fn fold_path_names(path: &str, go_pattern: bool) -> Result<Option<String>, PathError> {
    let mut changed = false;
    let mut parts = Vec::new();
    for part in path.split('/') {
        if matches!(part, "" | "." | "..") || (go_pattern && part == "...") {
            parts.push(part);
            continue;
        }
        let folded = part.trim_end_matches(['.', ' ']);
        if folded.is_empty() {
            return Err(PathError::DotsOnly { raw: path.into() });
        }
        changed |= folded != part;
        parts.push(folded);
    }
    Ok(changed.then(|| parts.join("/")))
}

/// The path `raw`, as seen from the working directory `cwd` (the root when
/// `None`), as a path relative to `root` with `/` separators and no `.` or
/// `..` parts. The root itself is the empty string.
///
/// With a Windows root on a Windows host, a part with `~` gets its long name
/// first, in the root and in the path (see [`short_names`]). This is the only
/// disk read.
pub fn normalise(root: &str, cwd: Option<&str>, raw: &str) -> Result<String, PathError> {
    normalise_with(root, cwd, raw, &mut short_names::long_spelling)
}

/// [`normalise`] with the long-name lookup given, so tests can model a Windows disk.
pub(crate) fn normalise_with(
    root: &str,
    cwd: Option<&str>,
    raw: &str,
    long: &mut dyn FnMut(&str) -> Result<Option<String>, short_names::Unproven>,
) -> Result<String, PathError> {
    let windows = looks_like_windows(root);
    let short_name = || PathError::ShortName {
        raw: raw.to_string(),
    };
    let mut long_text = |text: String| -> Result<String, PathError> {
        if !windows {
            return Ok(text);
        }
        Ok(long(&text).map_err(|_| short_name())?.unwrap_or(text))
    };
    let unify = |text: &str| {
        if windows {
            text.replace('\\', "/")
        } else {
            text.to_string()
        }
    };

    if windows {
        for path in std::iter::once(raw).chain(cwd) {
            if has_drive(path) && !matches!(path.as_bytes().get(2), Some(b'/' | b'\\')) {
                return Err(PathError::DriveRelative { raw: path.into() });
            }
        }
    }
    let own = unify(raw);
    let joined = match cwd.filter(|c| !c.is_empty()) {
        Some(cwd) if !is_absolute(&own) && !own.starts_with('~') => {
            format!("{}/{own}", unify(cwd))
        }
        _ => own,
    };
    if joined.starts_with('~') {
        return Err(PathError::Home {
            raw: raw.to_string(),
        });
    }

    let outside = || PathError::OutsideRoot {
        raw: raw.to_string(),
    };
    let root_text = || fold_drive(unify(root).trim_end_matches('/'), windows);
    let rest = if is_absolute(&joined) {
        let root = long_text(root_text())?;
        let absolute = long_text(fold_drive(&joined, windows))?;
        match absolute.strip_prefix(&root) {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => rest.to_string(),
            _ => return Err(outside()),
        }
    } else {
        joined
    };

    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop().ok_or_else(outside)?;
            }
            name => parts.push(name),
        }
    }
    let relative = parts.join("/");
    // A short part inside the root, such as `.git/ADLC-N~1`, needs the root's disk.
    if windows && parts.iter().any(|part| part.contains('~')) {
        let root = long_text(root_text())?;
        let full = long_text(format!("{root}/{relative}"))?;
        return match full.strip_prefix(&root) {
            Some(rest) => Ok(rest.trim_start_matches('/').to_string()),
            None => Err(short_name()),
        };
    }
    Ok(relative)
}

/// True for a root such as `C:\work` or `\\server\share`, where `\` also
/// separates folders.
fn looks_like_windows(root: &str) -> bool {
    root.starts_with("\\\\") || has_drive(root)
}

/// True when the text starts with a drive letter and a colon, as in `C:`.
fn has_drive(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes.get(2) != Some(&b':')
}

/// True for `/…` and for `C:` followed by `/` or the end.
fn is_absolute(text: &str) -> bool {
    text.starts_with('/')
        || (has_drive(text) && matches!(text.as_bytes().get(2), None | Some(b'/')))
}

/// Drive letters are not case sensitive; the rest of a Windows path is left
/// as it is.
fn fold_drive(text: &str, windows: bool) -> String {
    if windows && has_drive(text) {
        let mut out = text.to_string();
        out[..1].make_ascii_lowercase();
        out
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::short_names::{Lookup, Unproven, expand_with};
    use super::{PathError, normalise, normalise_with};

    /// A model Windows disk: `RUNNER~1` is `runneradmin`, and the repository's
    /// `.git/ADLC-N~1` is `.git/adlc-next`. `LOCKED~1` cannot be read.
    fn long(path: &str) -> Result<Option<String>, Unproven> {
        expand_with(
            path,
            &mut |query: &str| match query.to_ascii_lowercase().as_str() {
                "c:/users/runner~1" => Lookup::Long("runneradmin".into()),
                "c:/users/runneradmin/repo/.git/adlc-n~1" => Lookup::Long("adlc-next".into()),
                "c:/users/runneradmin/repo/locked~1" => Lookup::Failed,
                _ => Lookup::Missing,
            },
        )
    }

    fn on_model_disk(root: &str, cwd: Option<&str>, raw: &str) -> Result<String, PathError> {
        normalise_with(root, cwd, raw, &mut long)
    }

    #[test]
    fn windows_short_names_match_the_long_root() {
        let long_root = r"C:\Users\runneradmin\repo";
        let short_root = r"C:\Users\RUNNER~1\repo";
        for (root, raw) in [
            (
                long_root,
                r"C:\Users\RUNNER~1\repo\.git/adlc-next/judge/x.txt",
            ),
            (
                short_root,
                r"C:\Users\runneradmin\repo\.git/adlc-next/judge/x.txt",
            ),
            (
                long_root,
                "C:/Users/RUNNER~1/repo/src/../.git/ADLC-N~1/judge/x.txt",
            ),
            (long_root, ".git/ADLC-N~1/judge/x.txt"),
            (short_root, ".git/ADLC-N~1/judge/x.txt"),
        ] {
            assert_eq!(
                on_model_disk(root, None, raw).unwrap(),
                ".git/adlc-next/judge/x.txt",
                "{root} {raw}"
            );
        }
        assert_eq!(
            on_model_disk(
                long_root,
                Some(r"C:\Users\RUNNER~1\repo\tests"),
                "expected.rs"
            )
            .unwrap(),
            "tests/expected.rs"
        );
        assert_eq!(
            on_model_disk(long_root, None, r"C:\Users\RUNNER~1\other\x"),
            Err(PathError::OutsideRoot {
                raw: r"C:\Users\RUNNER~1\other\x".into()
            })
        );
    }

    #[test]
    fn windows_short_names_that_do_not_exist_keep_their_text() {
        let root = r"C:\Users\runneradmin\repo";
        for raw in ["src/new~1.rs", r"C:\Users\runneradmin\repo\src\new~1.rs"] {
            assert_eq!(on_model_disk(root, None, raw).unwrap(), "src/new~1.rs");
        }
    }

    #[test]
    fn windows_short_names_that_cannot_be_read_are_unproven() {
        let root = r"C:\Users\runneradmin\repo";
        for raw in ["locked~1/x", r"C:\Users\runneradmin\repo\LOCKED~1\x"] {
            let error = on_model_disk(root, None, raw).expect_err(raw);
            assert_eq!(error, PathError::ShortName { raw: raw.into() });
            assert!(error.to_string().contains(super::SHORT_NAME_UNPROVEN));
        }
    }

    #[test]
    fn unix_roots_never_look_short_names_up() {
        let mut never =
            |path: &str| -> Result<Option<String>, Unproven> { panic!("looked up {path}") };
        assert_eq!(
            normalise_with("/work/repo", None, "RUNNER~1/x", &mut never).unwrap(),
            "RUNNER~1/x"
        );
        assert_eq!(
            normalise_with("/work/repo", None, "/work/repo/A~1/x", &mut never).unwrap(),
            "A~1/x"
        );
    }

    #[test]
    fn review_double_colons_are_not_drive_prefixes() {
        for raw in ["a::b", "x::y"] {
            assert_eq!(normalise(r"C:\work\repo", None, raw).unwrap(), raw);
        }
    }

    #[test]
    fn windows_drive_relative_paths_and_folders_are_unknown() {
        for root in [r"C:\work\repo", "C:/work/repo", r"\\server\share"] {
            for raw in ["C:tests", r"C:..\x", "C:../x", "D:x", "C:"] {
                let error = normalise(root, None, raw).expect_err(raw);
                assert!(
                    error.to_string().contains("drive-relative"),
                    "{raw}: {error}"
                );
                let error = normalise(root, Some(raw), "src/x").expect_err(raw);
                assert!(
                    error.to_string().contains("drive-relative"),
                    "{raw}: {error}"
                );
            }
        }
        assert_eq!(normalise("/work/repo", None, "D:x").unwrap(), "D:x");
        assert_eq!(normalise("/work/repo", Some("D:x"), "a").unwrap(), "D:x/a");
        assert_eq!(
            normalise("C:/work/repo", None, "C:/work/repo/x").unwrap(),
            "x"
        );
    }
}
