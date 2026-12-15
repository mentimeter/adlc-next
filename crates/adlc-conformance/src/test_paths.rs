//! Path spellings that hold on every platform that the tests run on.
//!
//! - [`fixture_path`] gives an absolute path for a synthetic file that no test creates, such as a
//!   home folder in a doctor test. `/synthetic/home` is absolute on Unix, but not on Windows, where
//!   an absolute path also needs a drive.
//! - [`plain_canonical`] gives the canonical form of an existing path in the spelling that the
//!   product prints and that git accepts. On Windows, [`std::fs::canonicalize`] returns a verbatim
//!   path that starts with `\\?\`, which git for Windows refuses.

use std::path::{Path, PathBuf};

/// The prefix that makes a `/`-rooted fixture path absolute on this platform: empty on Unix and a
/// drive (`C:`) on Windows.
pub const FIXTURE_ROOT: &str = if cfg!(windows) { "C:" } else { "" };

/// Makes the Unix-style absolute fixture path `unix` absolute on this platform.
///
/// The path keeps its `/` separators, so a shell-word parser and a hook command accept it on every
/// platform. On Unix, the path does not change. On Windows, `/synthetic/home` becomes
/// `C:/synthetic/home`.
///
/// # Panics
///
/// Panics when `unix` does not start with `/`. A relative fixture path needs no change.
pub fn fixture_path(unix: &str) -> String {
    assert!(
        unix.starts_with('/'),
        "fixture path {unix} must start with `/`; pass a Unix-style absolute path"
    );
    format!("{FIXTURE_ROOT}{unix}")
}

/// [`std::fs::canonicalize`] of `path`, without the Windows verbatim prefix.
///
/// On Windows, a `\\?\C:\…` path becomes `C:\…` and a `\\?\UNC\server\share\…` path becomes
/// `\\server\share\…`. Other verbatim forms, such as a volume path, do not change. On other
/// platforms, the result is the canonical path.
///
/// # Panics
///
/// Panics when the path cannot be made canonical, for example because it does not exist.
pub fn plain_canonical(path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    let canonical = std::fs::canonicalize(path)
        .unwrap_or_else(|e| panic!("cannot canonicalize {}: {e}", path.display()));
    plain(canonical)
}

/// Removes the Windows verbatim prefix from a drive or UNC path. Other paths do not change.
pub fn plain(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let mut components = path.components();
        let Some(Component::Prefix(prefix)) = components.next() else {
            return path;
        };
        let mut plain = match prefix.kind() {
            Prefix::VerbatimDisk(drive) => PathBuf::from(format!("{}:", char::from(drive))),
            Prefix::VerbatimUNC(server, share) => {
                let mut root = std::ffi::OsString::from(r"\\");
                root.push(server);
                root.push(r"\");
                root.push(share);
                PathBuf::from(root)
            }
            _ => return path,
        };
        plain.push(components.as_path());
        plain
    }
    #[cfg(not(windows))]
    {
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fixture_path_is_absolute_on_this_platform() {
        let path = fixture_path("/synthetic/home");
        assert!(Path::new(&path).is_absolute(), "{path}");
        assert!(path.ends_with("/synthetic/home"), "{path}");
        assert!(!path.contains('\\'), "{path}");
        #[cfg(unix)]
        assert_eq!(path, "/synthetic/home");
        #[cfg(windows)]
        assert_eq!(path, "C:/synthetic/home");
    }

    #[test]
    #[should_panic(expected = "must start with `/`")]
    fn a_relative_fixture_path_is_refused() {
        fixture_path("synthetic/home");
    }

    #[test]
    fn a_plain_canonical_path_names_the_same_folder_without_a_verbatim_prefix() {
        // scratch: allow: this reads the temporary folder, and makes no folder.
        let dir = std::env::temp_dir();
        let plain = plain_canonical(&dir);
        assert!(plain.is_absolute(), "{}", plain.display());
        assert!(
            !plain.as_os_str().to_string_lossy().starts_with(r"\\?\"),
            "{}",
            plain.display()
        );
        assert_eq!(
            std::fs::canonicalize(&plain).unwrap(),
            std::fs::canonicalize(&dir).unwrap()
        );
        #[cfg(not(windows))]
        assert_eq!(plain, std::fs::canonicalize(&dir).unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn plain_strips_only_drive_and_unc_verbatim_prefixes() {
        for (input, expected) in [
            (r"\\?\C:\sample\.git", r"C:\sample\.git"),
            (r"\\?\UNC\host\share\sample", r"\\host\share\sample"),
            (
                r"\\?\Volume{synthetic}\sample",
                r"\\?\Volume{synthetic}\sample",
            ),
            (r"C:\sample", r"C:\sample"),
        ] {
            assert_eq!(plain(PathBuf::from(input)), PathBuf::from(expected));
        }
    }
}
