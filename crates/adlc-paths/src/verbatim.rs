//! Windows paths with the `\\?\` prefix.
//!
//! Windows names one folder in more than one way. `\\?\C:\work` and `C:\work` are the same
//! folder, and `\\?\UNC\server\share` is the share `\\server\share`. A `\\?\` path reads `/`
//! as part of a name, not as a separator. The standard library gives this form for
//! canonical paths. A shell gives the plain form. These helpers let the guard compare the
//! two forms. The guard calls them only on Windows.

/// The text after `\\?\` when it starts with a drive letter, a colon and `\`, as in
/// `\\?\C:\work`. `None` for every other text. A drive letter with no separator after it
/// is relative to that drive's current folder, so it does not count.
fn verbatim_drive(text: &str) -> Option<&str> {
    let rest = text.strip_prefix(r"\\?\")?;
    let bytes = rest.as_bytes();
    (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\')
        .then_some(rest)
}

/// True for a `\\?\` path on a drive, such as `\\?\C:\work`. It names one exact folder.
pub(crate) fn is_verbatim_drive(text: &str) -> bool {
    verbatim_drive(text).is_some()
}

/// The plain spelling of a `\\?\` path: `C:\work` for `\\?\C:\work`, and
/// `\\server\share` for `\\?\UNC\server\share`. `None` for every other text.
pub(crate) fn without_verbatim_prefix(text: &str) -> Option<String> {
    if let Some(rest) = verbatim_drive(text) {
        return Some(rest.to_string());
    }
    let rest = text.strip_prefix(r"\\?\")?;
    let share = rest
        .get(..4)
        .filter(|unc| unc.eq_ignore_ascii_case(r"UNC\"))
        .map(|_| &rest[4..])?;
    (!share.is_empty() && !share.starts_with('\\')).then(|| format!(r"\\{share}"))
}

/// A `\\?\` path with each `/` written as `\`. Windows reads `/` as a separator in every
/// other path, so a folder joined to a `\\?\` path with `/` means this path. `None` when
/// the text does not start with `\\?\`.
pub(crate) fn with_backslashes(text: &str) -> Option<String> {
    text.starts_with(r"\\?\").then(|| text.replace('/', "\\"))
}

/// The home folder as a shell on Windows writes it in place of `~` and `$HOME`: the plain
/// spelling, with `/` separators.
pub(crate) fn shell_home(home: &str) -> String {
    without_verbatim_prefix(home)
        .as_deref()
        .unwrap_or(home)
        .replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_verbatim_drive_path_loses_only_its_prefix() {
        for (text, plain) in [
            (r"\\?\C:\work", r"C:\work"),
            (r"\\?\d:\a\b c", r"d:\a\b c"),
            (r"\\?\UNC\server\share\x", r"\\server\share\x"),
            (r"\\?\unc\server\share", r"\\server\share"),
        ] {
            assert_eq!(
                without_verbatim_prefix(text).as_deref(),
                Some(plain),
                "{text}"
            );
        }
        for text in [
            r"C:\work",
            r"\\server\share",
            r"\\?\C:",
            r"\\?\C:work",
            r"\\?\Volume{x}\a",
            r"\\?\UNC\",
            r"\\?\UNC\\x",
            r"\\.\C:\work",
            "//?/C:/work",
            "/home/u",
        ] {
            assert_eq!(without_verbatim_prefix(text), None, "{text}");
        }
    }

    #[test]
    fn only_a_verbatim_path_on_a_drive_is_one_exact_folder() {
        assert!(is_verbatim_drive(r"\\?\C:\work"));
        for text in [r"\\?\C:", r"\\?\UNC\s\x", r"\a", "/a", r"C:\a", r"\\s\x"] {
            assert!(!is_verbatim_drive(text), "{text}");
        }
    }

    #[test]
    fn a_verbatim_path_reads_slashes_as_separators() {
        assert_eq!(
            with_backslashes(r"\\?\C:\work/src/a").as_deref(),
            Some(r"\\?\C:\work\src\a")
        );
        assert_eq!(with_backslashes("C:/work/src"), None);
        assert_eq!(with_backslashes("/work/src"), None);
    }

    #[test]
    fn the_shell_home_is_plain_with_forward_slashes() {
        for (home, shell) in [
            (r"\\?\D:\a\_temp\home", "D:/a/_temp/home"),
            (r"C:\Users\x", "C:/Users/x"),
            (r"\\?\UNC\server\share\x", "//server/share/x"),
            ("C:/Users/x", "C:/Users/x"),
        ] {
            assert_eq!(shell_home(home), shell, "{home}");
        }
    }
}
