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
//! - On other hosts, [`long_spelling`] changes nothing. Tests can set a model disk with
//!   `with_model_disk` (the `model-disk` feature).

/// The answer of one lookup of a path whose last part holds `~`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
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
    let path = path.replace('\\', "/");
    #[cfg(any(test, feature = "model-disk"))]
    if let Some(answer) =
        MODEL.with(|model| Some(expand_with(&path, &mut **model.borrow_mut().as_mut()?)))
    {
        return answer;
    }
    #[cfg(windows)]
    {
        expand_with(&path, &mut os_lookup)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(None)
    }
}

#[cfg(any(test, feature = "model-disk"))]
type ModelDisk = Box<dyn FnMut(&str) -> Lookup>;

#[cfg(any(test, feature = "model-disk"))]
thread_local! {
    static MODEL: std::cell::RefCell<Option<ModelDisk>> = const { std::cell::RefCell::new(None) };
}

/// Run `run` with `disk` in place of the host's lookup, on this thread only. Tests use it to
/// check the fail-closed answers on any host. Only test builds have it.
#[cfg(any(test, feature = "model-disk"))]
pub fn with_model_disk<R>(
    disk: impl FnMut(&str) -> Lookup + 'static,
    run: impl FnOnce() -> R,
) -> R {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            MODEL.with(|model| model.borrow_mut().take());
        }
    }
    MODEL.with(|model| *model.borrow_mut() = Some(Box::new(disk)));
    let _reset = Reset;
    run()
}

/// [`long_spelling`] with the lookup given. `path` uses `/` between parts. The drive
/// (`C:`) or share (`//server/share`) keeps its text.
// Normal builds on other hosts never look names up.
#[cfg_attr(not(any(windows, test, feature = "model-disk")), allow(dead_code))]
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
// Normal builds on other hosts never look names up.
#[cfg_attr(not(any(windows, test, feature = "model-disk")), allow(dead_code))]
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

    // Windows error codes that say the place does not exist. Any other code is unproven.
    const MISSING: [i32; 3] = [
        2,   // ERROR_FILE_NOT_FOUND
        3,   // ERROR_PATH_NOT_FOUND
        267, // ERROR_DIRECTORY: a part is a file, not a folder
    ];
    // ERROR_INVALID_NAME means a missing place only when the name cannot exist.
    const INVALID_NAME: i32 = 123;
    // Without `\\?\`, Windows reads at most this many UTF-16 units, so a longer path can
    // give "not found" for a place that exists.
    const MAX_PATH: usize = 260;
    if path.contains('\0') {
        return Lookup::Failed;
    }
    let wide: Vec<u16> = OsStr::new(&path.replace('/', "\\"))
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    if wide.len() > MAX_PATH {
        return Lookup::Failed;
    }
    let last = path.rsplit('/').next().unwrap_or_default();
    let impossible_name = last.contains(['*', '?', '"', '<', '>', '|', ':']);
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
            return if code.is_some_and(|code| {
                MISSING.contains(&code) || (code == INVALID_NAME && impossible_name)
            }) {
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

/// Report a Windows test that cannot run because the volume of `folder` makes no short
/// names. GitHub-hosted runners make them, so there the test fails instead.
#[cfg(all(windows, any(test, feature = "model-disk")))]
pub fn skip_without_short_names(folder: &std::path::Path) {
    let hosted = std::env::var("RUNNER_ENVIRONMENT").is_ok_and(|kind| kind == "github-hosted");
    assert!(
        !hosted,
        "The volume of {} makes no short 8.3 names, but GitHub-hosted runners make them. Check the runner's temporary folder.",
        folder.display()
    );
    eprintln!(
        "SKIP: the volume of {} makes no short 8.3 names, so the short-name check did not run.",
        folder.display()
    );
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

    #[test]
    fn a_model_disk_replaces_the_host_lookup_on_this_thread() {
        let model = |path: &str| {
            if path.ends_with("~1") {
                Lookup::Long("long-name".into())
            } else {
                Lookup::Missing
            }
        };
        let answer = super::with_model_disk(model, || super::long_spelling(r"C:\a\SHORT~1\b"));
        assert_eq!(answer, Ok(Some("C:/a/long-name/b".into())));
        let failed = super::with_model_disk(|_| Lookup::Failed, || super::long_spelling("C:/x~2"));
        assert_eq!(failed, Err(Unproven));
        // The model ends with the call.
        #[cfg(not(windows))]
        assert_eq!(super::long_spelling("C:/a/SHORT~1"), Ok(None));
    }

    #[cfg(windows)]
    #[test]
    fn the_host_spells_a_generated_short_name_in_full() {
        let scratch = adlc_conformance::fixture::Scratch::temp("long-names");
        let base = scratch.path.clone();
        let folder = base.join("a-folder-with-a-long-name");
        std::fs::create_dir_all(&folder).unwrap();
        let long_base = super::long_spelling(&base.to_string_lossy())
            .unwrap()
            .unwrap_or_else(|| base.to_string_lossy().replace('\\', "/"));
        let short = format!("{long_base}/A-FOLD~1/file");
        match super::long_spelling(&short).unwrap() {
            Some(long) => assert_eq!(long, format!("{long_base}/a-folder-with-a-long-name/file")),
            // The volume may not make short names. Then the part is plain text.
            None => {
                assert!(!std::path::Path::new(&format!("{long_base}/A-FOLD~1")).exists());
                super::skip_without_short_names(&base);
            }
        }
    }
}
