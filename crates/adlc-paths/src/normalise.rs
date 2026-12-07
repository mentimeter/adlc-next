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

/// The text of a [`PathError::NetworkPath`] denial. Guards treat it as [`SHORT_NAME_UNPROVEN`].
pub const NETWORK_PATH_UNPROVEN: &str =
    "is a network or device path that the core cannot place inside the repository";

/// Whether a denial `reason` says that the core cannot place a path. A guard that acts only on
/// a named protected path acts on such a path too, so it fails closed.
pub fn unproven_place(reason: &str) -> bool {
    reason.contains(SHORT_NAME_UNPROVEN) || reason.contains(NETWORK_PATH_UNPROVEN)
}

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
    /// With a Windows root, a network path (`\\server\share`) or a device path (`\\?\`,
    /// `\\.\`) that is not inside the root. It may reach any drive, this one too.
    NetworkPath { raw: String },
    /// With a Windows root, a rooted path such as `/c/x`. Git Bash reads it as the drive path
    /// `C:/x`, which is `relative` inside the root. Other programs read it as `\c\x` on the
    /// current drive.
    GitBashDrive { raw: String, relative: String },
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
            PathError::NetworkPath { raw } => write!(f, "`{raw}` {NETWORK_PATH_UNPROVEN}"),
            PathError::GitBashDrive { raw, relative } => write!(
                f,
                "`{raw}` is `{relative}` in the repository for Git Bash, but another path for other programs"
            ),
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
    let result = place(root, cwd, raw, long);
    if !looks_like_windows(root) || !matches!(result, Err(PathError::OutsideRoot { .. })) {
        return result;
    }
    // A rooted path such as `/c/x` is outside a Windows root as written. Git Bash reads it
    // as a drive path, so check that reading too.
    let Some(drive_path) = git_bash_reading(cwd, raw) else {
        return result;
    };
    match place(root, None, &drive_path, long) {
        Ok(relative) => Err(PathError::GitBashDrive {
            raw: raw.to_string(),
            relative,
        }),
        Err(PathError::OutsideRoot { .. }) => result,
        Err(error) => Err(error),
    }
}

/// [`normalise_with`] without the Git Bash reading.
fn place(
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
    // A `\\?\` or `\\.\` path to a drive or share is first read in its plain form, so a
    // path inside the root stays inside.
    let unify = |text: &str| {
        if windows {
            plain_device(&text.replace('\\', "/"))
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
        match strip_root(&absolute, &root, windows) {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => rest.to_string(),
            // A network or device path, as written, that is not inside the root.
            _ if windows
                && (absolute.starts_with("//")
                    || std::iter::once(raw)
                        .chain(cwd)
                        .any(|path| path.replace('\\', "/").starts_with("//"))) =>
            {
                return Err(PathError::NetworkPath {
                    raw: raw.to_string(),
                });
            }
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
        return match strip_root(&full, &root, windows) {
            Some(rest) => Ok(rest.trim_start_matches('/').to_string()),
            None => Err(short_name()),
        };
    }
    Ok(relative)
}

/// `text` without the prefix `root`. Windows names ignore ASCII letter case, so with a
/// Windows root the prefix does too. The rest keeps its case.
fn strip_root<'a>(text: &'a str, root: &str, windows: bool) -> Option<&'a str> {
    if !windows {
        return text.strip_prefix(root);
    }
    let head = text.get(..root.len())?;
    head.eq_ignore_ascii_case(root).then(|| &text[root.len()..])
}

/// The server and share of a network path such as `//server/share/x`. A device path, such as
/// `//?/C:/x` or `//./C:/x`, is not a network path.
fn share_of(path: &str) -> Option<(&str, &str)> {
    let mut parts = path.strip_prefix("//")?.split('/');
    let (server, share) = (parts.next()?, parts.next()?);
    (!server.is_empty() && !share.is_empty() && !matches!(server, "?" | "."))
        .then_some((server, share))
}

/// The path that Git Bash reads for a rooted path with `/`. `/c/x`, `/cygdrive/c/x`,
/// `/proc/cygdrive/c/x` and `/mnt/c/x` are `c:/x`. `/tmp/x` is `x` in the temporary folder
/// `temp`. `None` for other paths.
fn git_bash_drive(path: &str, temp: Option<&str>) -> Option<String> {
    let rest = path.strip_prefix('/')?;
    if let Some(tail) =
        strip_ascii_prefix(rest, "tmp").filter(|tail| tail.is_empty() || tail.starts_with('/'))
        && let Some(temp) = temp
    {
        let temp = temp.replace('\\', "/");
        return Some(format!("{}{tail}", temp.trim_end_matches('/')));
    }
    let rest = ["proc/cygdrive/", "cygdrive/", "mnt/"]
        .iter()
        .find_map(|prefix| {
            let after = rest.get(..prefix.len())?;
            after
                .eq_ignore_ascii_case(prefix)
                .then(|| &rest[prefix.len()..])
        })
        .unwrap_or(rest);
    let (letter, tail) = rest.split_once('/').unwrap_or((rest, ""));
    (letter.len() == 1 && letter.as_bytes()[0].is_ascii_alphabetic())
        .then(|| format!("{letter}:/{tail}"))
}

/// `text` without `prefix`, in any ASCII letter case.
fn strip_ascii_prefix<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// The Git Bash reading of a shell path with a Windows root: the drive path for a rooted
/// `/c/x`, `/cygdrive/c/x`, `/proc/cygdrive/c/x` or `/mnt/c/x`, and the temporary folder for
/// `/tmp`. A relative path counts from a rooted working folder `cwd`. `None` for other paths.
pub(crate) fn git_bash_reading(cwd: Option<&str>, raw: &str) -> Option<String> {
    // Git Bash keeps `/tmp` in the user's temporary folder.
    let temp = std::env::var_os("TEMP")
        .or_else(|| std::env::var_os("TMP"))
        .map(|temp| temp.to_string_lossy().into_owned());
    git_bash_reading_in(cwd, raw, temp.as_deref())
}

/// [`git_bash_reading`] with the temporary folder given.
fn git_bash_reading_in(cwd: Option<&str>, raw: &str, temp: Option<&str>) -> Option<String> {
    let unify = |text: &str| text.replace('\\', "/");
    let rooted = |text: &str| text.starts_with('/') && !text.starts_with("//");
    let written = unify(raw);
    if rooted(&written) {
        git_bash_drive(&written, temp)
    } else {
        cwd.map(unify)
            .filter(|cwd| rooted(cwd) && !has_drive(&written))
            .and_then(|cwd| git_bash_drive(&format!("{cwd}/{written}"), temp))
    }
}

/// The plain form of a device path with `/`: `//?/C:/x` and `//./C:/x` are `C:/x`, and
/// `//?/UNC/server/share` is `//server/share`. Other text is unchanged.
fn plain_device(text: &str) -> String {
    let Some(rest) = text
        .strip_prefix("//?/")
        .or_else(|| text.strip_prefix("//./"))
    else {
        return text.to_string();
    };
    if has_drive(rest) && rest.as_bytes().get(2) == Some(&b'/') {
        return rest.to_string();
    }
    match strip_ascii_prefix(rest, "UNC/") {
        Some(share) if !share.is_empty() && !share.starts_with('/') => format!("//{share}"),
        _ => text.to_string(),
    }
}

/// Whether `root` is a Windows root, such as `C:\work` or `\\server\share\repo`.
pub fn is_windows_root(root: &str) -> bool {
    looks_like_windows(root)
}

/// For a Windows root below a drive or a network share, that drive root (`C:\`) or share
/// (`\\server\share`), and the root's path below it with long names. Guards use it to read
/// every path on the same drive. `None` for other roots, and for a root that is the drive.
pub fn volume_of(root: &str) -> Option<(String, String)> {
    let unified = root.replace('\\', "/");
    let volume = if has_drive(&unified) && unified.as_bytes().get(2) == Some(&b'/') {
        format!("{}\\", &unified[..2])
    } else {
        let (server, share) = share_of(&unified)?;
        format!("\\\\{server}\\{share}")
    };
    let below = normalise(&volume, None, root).ok()?;
    (!below.is_empty()).then_some((volume, below))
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
    fn windows_roots_match_in_any_ascii_case() {
        let root = r"C:\Users\runneradmin\repo";
        for raw in [
            r"C:\USERS\runneradmin\repo\.git\adlc-next\judge\x.txt",
            r"C:\Users\RunnerAdmin\repo\.git/adlc-next/judge/x.txt",
            r"c:/users/RUNNER~1/REPO/.git/adlc-next/judge/x.txt",
        ] {
            assert_eq!(
                on_model_disk(root, None, raw).unwrap(),
                ".git/adlc-next/judge/x.txt",
                "{raw}"
            );
        }
        // Only the root ignores case. The rest keeps its spelling.
        assert_eq!(
            on_model_disk(root, None, r"C:\USERS\runneradmin\repo\Src\A.rs").unwrap(),
            "Src/A.rs"
        );
        // A name that only starts like the root is still outside.
        assert!(matches!(
            on_model_disk(root, None, r"C:\Users\runneradmin\REPO2\x"),
            Err(PathError::OutsideRoot { .. })
        ));
    }

    #[test]
    fn windows_network_and_device_paths_are_unproven() {
        let root = r"C:\Users\runneradmin\repo";
        for raw in [
            r"\\localhost\C$\Users\runneradmin\repo\.git\adlc-next\judge\x.txt",
            r"\\127.0.0.1\share\x",
            r"\\server\share\x",
            r"\\.\D:\x",
            r"\\?\C:\Users\runneradmin\other\x",
            r"\\?\UNC\localhost\C$\Users\runneradmin\repo\x",
            r"\\.\UNC\localhost\C$\Users\runneradmin\repo\x",
            r"\\?\GLOBALROOT\Device\HarddiskVolume1\x",
            "//server/share/x",
        ] {
            let error = on_model_disk(root, None, raw).expect_err(raw);
            assert_eq!(error, PathError::NetworkPath { raw: raw.into() });
            assert!(super::unproven_place(&error.to_string()), "{error}");
        }
        // A device path to a drive or share inside the root is read in its plain form first.
        for raw in [
            r"\\.\C:\Users\runneradmin\repo\.git\adlc-next\judge\x.txt",
            r"\\?\C:\Users\runneradmin\repo\.git\adlc-next\judge\x.txt",
            r"\\?\c:\USERS\runneradmin\repo\.git/adlc-next/judge/x.txt",
        ] {
            assert_eq!(
                on_model_disk(root, None, raw).as_deref(),
                Ok(".git/adlc-next/judge/x.txt"),
                "{raw}"
            );
        }
        assert_eq!(
            on_model_disk(
                r"\\?\C:\Users\runneradmin\repo",
                None,
                r"C:\Users\runneradmin\repo\a.rs"
            )
            .as_deref(),
            Ok("a.rs")
        );
        assert_eq!(
            on_model_disk(
                r"\\server\share\repo",
                None,
                r"\\?\UNC\server\share\repo\a.rs"
            )
            .as_deref(),
            Ok("a.rs")
        );
        // A network root still holds its own paths.
        assert_eq!(
            on_model_disk(
                r"\\server\share\repo",
                None,
                r"\\SERVER\share\repo\src\a.rs"
            )
            .unwrap(),
            "src/a.rs"
        );
        // On a Unix root these are plain relative text.
        assert_eq!(
            normalise("/work/repo", None, r"\\localhost\C$\x").unwrap(),
            r"\\localhost\C$\x"
        );
    }

    #[test]
    fn git_bash_readings_of_mounts() {
        use super::git_bash_reading_in;
        let temp = Some(r"C:\Users\runneradmin\AppData\Local\Temp");
        for (cwd, raw, reading) in [
            (None, "/c/x", Some("c:/x")),
            (None, "/proc/cygdrive/d/x", Some("d:/x")),
            (None, "/CYGDRIVE/c/x", Some("c:/x")),
            (None, "/mnt/c", Some("c:/")),
            (
                None,
                "/tmp/a/b",
                Some("C:/Users/runneradmin/AppData/Local/Temp/a/b"),
            ),
            (
                None,
                "/tmp",
                Some("C:/Users/runneradmin/AppData/Local/Temp"),
            ),
            (
                Some("/tmp/repo"),
                "a.rs",
                Some("C:/Users/runneradmin/AppData/Local/Temp/repo/a.rs"),
            ),
            (None, "/tmpx/a", None),
            (None, "/usr/bin/x", None),
            (None, "//server/x", None),
            (None, "C:/x", None),
            (Some("/c/x"), "D:/y", None),
            (None, "a/b", None),
        ] {
            assert_eq!(
                git_bash_reading_in(cwd, raw, temp).as_deref(),
                reading,
                "{cwd:?} {raw}"
            );
        }
        assert_eq!(git_bash_reading_in(None, "/tmp/a", None), None);
    }

    #[test]
    fn git_bash_drive_paths_name_the_drive_path() {
        let root = r"C:\Users\runneradmin\repo";
        for raw in [
            "/c/Users/runneradmin/repo/.git/adlc-next/judge/x.txt",
            "/C/users/RUNNER~1/repo/.git/adlc-next/judge/x.txt",
            "/cygdrive/c/Users/runneradmin/repo/.git/adlc-next/judge/x.txt",
            "/mnt/c/Users/runneradmin/repo/.git/adlc-next/judge/x.txt",
            "/proc/cygdrive/c/Users/runneradmin/repo/.git/adlc-next/judge/x.txt",
        ] {
            assert_eq!(
                on_model_disk(root, None, raw),
                Err(PathError::GitBashDrive {
                    raw: raw.into(),
                    relative: ".git/adlc-next/judge/x.txt".into()
                }),
                "{raw}"
            );
        }
        assert_eq!(
            on_model_disk(root, Some("/c/Users/runneradmin/repo/src"), "a.rs"),
            Err(PathError::GitBashDrive {
                raw: "a.rs".into(),
                relative: "src/a.rs".into()
            })
        );
        // A drive path outside the root, or a rooted path that is no drive, stays outside.
        for raw in [
            "/c/Users/other/x",
            "/d/Users/runneradmin/repo/x",
            "/work/x",
            "/cygdrive/x",
        ] {
            assert!(
                matches!(
                    on_model_disk(root, None, raw),
                    Err(PathError::OutsideRoot { .. })
                ),
                "{raw}"
            );
        }
        // A Unix root reads the same text as a plain path.
        assert_eq!(normalise("/c/repo", None, "/c/repo/x").unwrap(), "x");
    }

    #[test]
    fn volumes_of_windows_roots() {
        use super::{is_windows_root, volume_of};
        assert!(is_windows_root(r"C:\work") && is_windows_root(r"\\server\share"));
        assert!(!is_windows_root("/work/repo"));
        assert_eq!(
            volume_of(r"C:\Users\runneradmin\repo"),
            Some((r"C:\".into(), "Users/runneradmin/repo".into()))
        );
        assert_eq!(volume_of("c:/work"), Some((r"c:\".into(), "work".into())));
        assert_eq!(
            volume_of(r"\\server\share\repo"),
            Some((r"\\server\share".into(), "repo".into()))
        );
        for root in [
            r"C:\",
            "C:",
            "/work/repo",
            r"\\?\C:\repo",
            r"\\server\share",
        ] {
            assert_eq!(volume_of(root), None, "{root}");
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
