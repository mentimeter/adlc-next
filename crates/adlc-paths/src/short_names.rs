//! Long spellings of Windows short names (contract section 8, "Path spelling and Windows").
//!
//! Windows can give a file or folder a second, short name, such as `RUNNER~1` for
//! `runneradmin`. Both names reach the same place. The path rules compare text, so the
//! core puts the long name in place of each short part before it compares a path with
//! the repository root or a protected path.
//!
//! - Only a part that holds `~` is looked up. A part that does not exist keeps its text.
//! - When a part with `~` exists, or may exist, but the lookup fails, the result is an
//!   error. Callers treat the path as unproven, never as outside and allowed.
//! - On other hosts, [`long_spelling`] changes nothing.

/// The answer of one lookup of a path whose last part holds `~`.
// Only Windows looks names up; tests on other hosts use a model disk.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Lookup {
    /// The path exists. The text is the long name of its last part.
    Long(String),
    /// The path does not exist, so its last part is only text.
    Missing,
    /// The host cannot say. The path stays unproven.
    Failed,
}

/// A part with `~` that the host cannot spell in full.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unproven;

/// The long spelling of the absolute path `path`, with `/` between parts, or `None` when
/// no part changes. A relative path never changes. On hosts other than Windows, this is
/// always `None`.
pub fn long_spelling(path: &str) -> Result<Option<String>, Unproven> {
    #[cfg(windows)]
    {
        expand_with(&path.replace('\\', "/"), &mut os_lookup)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(None)
    }
}

/// [`long_spelling`] with the lookup given. `path` uses `/` between parts. The drive
/// (`C:`) or share (`//server/share`) keeps its text.
// Only Windows looks names up; tests on other hosts use a model disk.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn expand_with(
    path: &str,
    lookup: &mut dyn FnMut(&str) -> Lookup,
) -> Result<Option<String>, Unproven> {
    let Some((prefix, rest)) = split_prefix(path) else {
        return Ok(None);
    };
    if !rest.split('/').any(|part| part.contains('~')) {
        return Ok(None);
    }
    // Windows folds `.` and `..` as text before it reads the disk, so the lookup does too.
    let mut place: Vec<String> = Vec::new();
    let mut out: Vec<String> = Vec::new();
    let mut changed = false;
    for part in rest.split('/') {
        match part {
            "" | "." => out.push(part.into()),
            ".." => {
                place.pop();
                out.push(part.into());
            }
            name if name.contains('~') => {
                let mut query = prefix.to_string();
                for part in place.iter().map(String::as_str).chain([name]) {
                    query.push('/');
                    query.push_str(part);
                }
                let spelled = match lookup(&query) {
                    Lookup::Long(long) if !long.is_empty() => {
                        if long.eq_ignore_ascii_case(name) {
                            name.to_string()
                        } else {
                            changed = true;
                            long
                        }
                    }
                    Lookup::Missing => name.to_string(),
                    Lookup::Long(_) | Lookup::Failed => return Err(Unproven),
                };
                place.push(spelled.clone());
                out.push(spelled);
            }
            name => {
                place.push(name.into());
                out.push(name.into());
            }
        }
    }
    Ok(changed.then(|| format!("{prefix}{}", out.join("/"))))
}

/// Split `C:/a/b` into `C:` and `/a/b`, and `//server/share/a` into `//server/share` and
/// `/a`. A path without a drive or share has no prefix.
// Only Windows looks names up; tests on other hosts use a model disk.
#[cfg_attr(not(windows), allow(dead_code))]
fn split_prefix(path: &str) -> Option<(&str, &str)> {
    let bytes = path.as_bytes();
    if bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes.get(2), None | Some(b'/'))
    {
        return Some(path.split_at(2));
    }
    let share = path.strip_prefix("//")?;
    let mut parts = share.splitn(3, '/');
    let (server, name) = (parts.next()?, parts.next()?);
    if server.is_empty() || name.is_empty() {
        return None;
    }
    Some(path.split_at(2 + server.len() + 1 + name.len()))
}

/// One `GetLongPathNameW` call. This is a boundary with the operating system: the standard
/// library has no safe form of it, so only this call uses `unsafe`.
#[cfg(windows)]
#[allow(unsafe_code)]
fn os_lookup(path: &str) -> Lookup {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    // Windows error codes for a place that does not exist or cannot be a name.
    const MISSING: [i32; 5] = [
        2,   // ERROR_FILE_NOT_FOUND
        3,   // ERROR_PATH_NOT_FOUND
        123, // ERROR_INVALID_NAME, such as a glob character
        161, // ERROR_BAD_PATHNAME
        267, // ERROR_DIRECTORY: a part is a file, not a folder
    ];
    if path.contains('\0') {
        return Lookup::Failed;
    }
    let wide: Vec<u16> = OsStr::new(&path.replace('/', "\\"))
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut buffer = vec![0u16; 512];
    for _ in 0..4 {
        let Ok(capacity) = u32::try_from(buffer.len()) else {
            return Lookup::Failed;
        };
        // SAFETY: a call across the boundary with the Windows API. `wide` ends with NUL,
        // and `buffer` holds `capacity` UTF-16 units, which the call does not exceed.
        let written =
            unsafe { GetLongPathNameW(wide.as_ptr(), buffer.as_mut_ptr(), capacity) } as usize;
        if written == 0 {
            let code = std::io::Error::last_os_error().raw_os_error();
            return if code.is_some_and(|code| MISSING.contains(&code)) {
                Lookup::Missing
            } else {
                Lookup::Failed
            };
        }
        if written >= buffer.len() {
            // The return value is the size needed, with the closing NUL.
            buffer.resize(written + 1, 0);
            continue;
        }
        let Ok(long) = String::from_utf16(&buffer[..written]) else {
            return Lookup::Failed;
        };
        return match long.rsplit(['\\', '/']).next() {
            Some(name) if !name.is_empty() => Lookup::Long(name.to_string()),
            _ => Lookup::Failed,
        };
    }
    Lookup::Failed
}

#[cfg(windows)]
#[allow(unsafe_code)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLongPathNameW(short: *const u16, long: *mut u16, length: u32) -> u32;
}

#[cfg(test)]
mod tests {
    use super::{Lookup, Unproven, expand_with};

    /// A disk where `C:/Users/RUNNER~1` is `C:/Users/runneradmin` and
    /// `C:/Users/runneradmin/repo/.git/ADLC-N~1` is `.../.git/adlc-next`.
    fn disk(path: &str) -> Lookup {
        match path.to_ascii_lowercase().as_str() {
            "c:/users/runner~1" => Lookup::Long("runneradmin".into()),
            "c:/users/runneradmin/repo/.git/adlc-n~1" => Lookup::Long("adlc-next".into()),
            "c:/users/locked~1" => Lookup::Failed,
            _ => Lookup::Missing,
        }
    }

    #[test]
    fn short_parts_get_their_long_names() {
        let long = |path: &str| expand_with(path, &mut disk);
        assert_eq!(
            long("C:/Users/RUNNER~1/repo/x").unwrap().as_deref(),
            Some("C:/Users/runneradmin/repo/x")
        );
        assert_eq!(
            long("c:/Users/RUNNER~1/repo/.git/ADLC-N~1/judge")
                .unwrap()
                .as_deref(),
            Some("c:/Users/runneradmin/repo/.git/adlc-next/judge")
        );
        assert_eq!(
            long("C:/Users/x/../RUNNER~1/repo").unwrap().as_deref(),
            Some("C:/Users/x/../runneradmin/repo")
        );
    }

    #[test]
    fn missing_and_plain_parts_keep_their_text() {
        let long = |path: &str| expand_with(path, &mut disk);
        for path in [
            "C:/Users/runneradmin/repo/x",
            "C:/Users/new~1/x",
            "C:/Users/runner~1",
            "src/RUNNER~1/x",
            "/work/RUNNER~1",
            "//server/share/a~1",
        ] {
            let expected =
                (path == "C:/Users/runner~1").then(|| "C:/Users/runneradmin".to_string());
            assert_eq!(long(path).unwrap(), expected, "{path}");
        }
    }

    #[test]
    fn a_failed_lookup_is_unproven() {
        assert_eq!(expand_with("C:/Users/LOCKED~1/x", &mut disk), Err(Unproven));
        assert_eq!(
            expand_with("C:/a~1", &mut |_| Lookup::Long(String::new())),
            Err(Unproven)
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_host_spells_a_generated_short_name_in_full() {
        let base = std::env::temp_dir().join(format!("adlc-long-names-{}", std::process::id()));
        let folder = base.join("a-folder-with-a-long-name");
        std::fs::create_dir_all(&folder).unwrap();
        let long_base = super::long_spelling(&base.to_string_lossy())
            .unwrap()
            .unwrap_or_else(|| base.to_string_lossy().replace('\\', "/"));
        let short = format!("{long_base}/A-FOLD~1/file");
        match super::long_spelling(&short).unwrap() {
            Some(long) => assert_eq!(long, format!("{long_base}/a-folder-with-a-long-name/file")),
            // The volume may not make short names. Then the part is plain text.
            None => assert!(!std::path::Path::new(&format!("{long_base}/A-FOLD~1")).exists()),
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
