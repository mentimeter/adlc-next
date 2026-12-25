//! Large source files that a change adds or makes longer (contract §6, "Review: large files
//! that grow").
//!
//! The result is an advisory note for the reviewers and the owner. It never blocks a step.
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The default limit of non-blank lines. `review.largeFileLines` in the run base's
/// `.adlc/config.json` changes it.
pub const LINES: u64 = 1000;

/// The words of the note. The files and the limit are in their own fields.
pub const NOTE: &str = "Advisory: each listed source file is new or longer, and is over the limit of non-blank lines. Split each large new file into smaller files. This note never blocks the run.";

/// One source file that the change adds or makes longer, with its non-blank lines before and
/// after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grown {
    pub path: String,
    pub before: u64,
    pub after: u64,
}

/// The advisory note: the limit and each file that grew past it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Advisory {
    pub note: String,
    pub limit: u64,
    pub files: Vec<Grown>,
}

/// Whether `bytes` is a real Git LFS pointer: the spec version line first, then `key value`
/// lines that hold a `sha256` oid and a size. A file that only has the `lfs` filter, but holds
/// its own content, is not a pointer.
pub fn lfs_pointer(bytes: &[u8]) -> bool {
    const VERSION: &str = "version https://git-lfs.github.com/spec/v1";
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    if bytes.len() > 1024 {
        return false;
    }
    let mut lines = text.lines();
    if lines.next() != Some(VERSION) {
        return false;
    }
    let (mut oid, mut size) = (false, false);
    for line in lines {
        let Some((key, value)) = line.split_once(' ') else {
            return false;
        };
        match key {
            "oid" => {
                oid = value.strip_prefix("sha256:").is_some_and(|hex| {
                    hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())
                });
            }
            "size" => size = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()),
            _ => {}
        }
    }
    oid && size
}

/// The non-blank lines of a text file. `None` for a file that is not text: a NUL byte or bytes
/// that are not UTF-8.
pub fn non_blank_lines(bytes: &[u8]) -> Option<u64> {
    if bytes.contains(&0) {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    Some(text.lines().filter(|line| !line.trim().is_empty()).count() as u64)
}

/// The file at `path` when the change adds it over `limit` or makes a file over `limit`
/// longer.
///
/// `marked` is true when the run base marks the path `linguist-generated` or
/// `linguist-vendored`. The check measures only source files of a known code type, so it
/// leaves out lockfiles, prose and data files. It skips a real Git LFS pointer on either side.
pub fn grown(path: &str, old: &[u8], new: &[u8], marked: bool, limit: u64) -> Option<Grown> {
    if marked || !adlc_signals::code_file(path) || lfs_pointer(old) || lfs_pointer(new) {
        return None;
    }
    let before = non_blank_lines(old)?;
    let after = non_blank_lines(new)?;
    ((before > limit && after > before) || (before == 0 && after > limit)).then(|| Grown {
        path: path.into(),
        before,
        after,
    })
}

/// The limit of the run base: `review.largeFileLines`, else [`LINES`].
pub fn limit_at(top: &Path, base: &str) -> u64 {
    crate::config::at_tree(top, base, "base")
        .ok()
        .and_then(|settings| settings.large_file_lines)
        .unwrap_or(LINES)
}

/// The advisory note for the change from `from` to `to`, each a tree or a commit, with the
/// marks and the limit of the run base `base`. `None` when no file grows past the limit. A
/// part that git cannot read adds nothing, so the note never blocks.
pub fn advisory(top: &Path, base: &str, from: &str, to: &str) -> Option<Advisory> {
    let limit = limit_at(top, base);
    let raw = crate::snapshot::read(
        top,
        &[
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--end-of-options",
            from,
            to,
        ],
    )
    .ok()?;
    // Each entry is `:<old mode> <new mode> <old id> <new id> <status>` and then the path.
    let mut modified = vec![];
    let mut fields = raw.split(|b| *b == 0).filter(|f| !f.is_empty());
    while let (Some(meta), Some(path)) = (fields.next(), fields.next()) {
        let meta = String::from_utf8_lossy(meta);
        let parts: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        let Ok(path) = String::from_utf8(path.to_vec()) else {
            continue;
        };
        let regular = |mode: &str| mode == "100644" || mode == "100755";
        if let Some((old, new)) = match parts[..] {
            [old_mode, new_mode, old, new, "M"]
                if regular(old_mode) && regular(new_mode) && adlc_signals::code_file(&path) =>
            {
                Some((Some(old.to_string()), new.to_string()))
            }
            [old_mode, new_mode, _, new, "A"]
                if old_mode == "000000" && regular(new_mode) && adlc_signals::code_file(&path) =>
            {
                Some((None, new.to_string()))
            }
            _ => None,
        } {
            modified.push((path, old, new));
        }
    }
    if modified.is_empty() {
        return None;
    }
    let paths: Vec<String> = modified.iter().map(|(path, _, _)| path.clone()).collect();
    // If the core cannot read the marks, no path is marked.
    let marked = adlc_signals::generated_or_vendored(top, base, &paths).unwrap_or_default();
    let blob = |id: &str| crate::snapshot::read(top, &["cat-file", "blob", id]).ok();
    let files: Vec<Grown> = modified
        .into_iter()
        .filter_map(|(path, old, new)| {
            let old = match old {
                Some(id) => blob(&id)?,
                None => Vec::new(),
            };
            grown(&path, &old, &blob(&new)?, marked.contains(&path), limit)
        })
        .collect();
    (!files.is_empty()).then(|| Advisory {
        note: NOTE.into(),
        limit,
        files,
    })
}
