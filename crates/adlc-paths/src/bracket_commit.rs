//! Prove that bracket characters in a scoped commit name one file, not a glob.

use std::path::{Path, PathBuf};

/// The shell and git each expand patterns. Both must leave only the named path.
pub(crate) fn is_single_path(root: &str, path: &str, shell_glob: bool) -> bool {
    if shell_glob && !shell_has_no_other_match(Path::new(root), path) {
        return false;
    }
    let Ok(expected) = crate::normalise::normalise(root, None, path) else {
        return false;
    };
    let mut found = false;
    // The index and untracked files cover `add`. A staged deletion no longer
    // appears in the index, but `commit -- <path>` can still include it.
    for args in [
        vec!["ls-files", "-z", "--cached", "--others", "--", path],
        vec![
            "diff",
            "--cached",
            "--name-only",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=none",
            "-z",
            "--",
            path,
        ],
    ] {
        let Ok(output) = std::process::Command::new("git")
            .args(["-C", root])
            .args(args)
            .output()
        else {
            return false;
        };
        if !output.status.success() {
            return false;
        }
        for entry in output
            .stdout
            .split(|byte| *byte == 0)
            .filter(|s| !s.is_empty())
        {
            if entry != expected.as_bytes() {
                return false;
            }
            found = true;
        }
    }
    found
}

/// Over-approximate shell globbing, including case and locale rules. Include
/// ignored files too.
fn shell_has_no_other_match(root: &Path, path: &str) -> bool {
    const MAX_ENTRIES: usize = 16_384;
    let mut places = vec![(root.to_path_buf(), false)];
    let mut seen = 0;
    for part in path
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
    {
        let mut next: Vec<(PathBuf, bool)> = Vec::new();
        for (folder, different) in places {
            if part.contains('[') {
                let entries = match std::fs::read_dir(&folder) {
                    Ok(entries) => entries,
                    Err(error) if missing(&error) => continue,
                    Err(_) => return false,
                };
                for entry in entries {
                    seen += 1;
                    if seen > MAX_ENTRIES {
                        return false;
                    }
                    let Ok(entry) = entry else { return false };
                    let name = entry.file_name();
                    // A simple bracket expression matches one character. Keep
                    // the literal spelling too, and over-match non-ASCII names.
                    if let Some(chars) = simple_class(part)
                        && let Some(name) = name.to_str()
                        && name != part
                        && name.is_ascii()
                        && name.len() != chars
                    {
                        continue;
                    }
                    next.push((entry.path(), different || name != part));
                }
            } else {
                next.push((folder.join(part), different));
            }
        }
        places = next;
    }
    places.into_iter().all(|(path, different)| {
        if !different {
            return true;
        }
        match std::fs::symlink_metadata(path) {
            Ok(_) => false,
            Err(error) => missing(&error),
        }
    })
}

fn simple_class(part: &str) -> Option<usize> {
    let class = part.strip_prefix('[')?.strip_suffix(']')?;
    (!class.is_empty() && class.bytes().all(|byte| byte.is_ascii_alphanumeric())).then_some(1)
}

fn missing(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}
