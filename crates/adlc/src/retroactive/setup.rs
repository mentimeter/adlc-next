//! Setup changes are what `init` writes; a branch with only those has no unchecked commits.
use super::local::output;
use crate::refusal::Refusal;
use serde_json::{Map, Value};
use std::path::Path;

const CONFIG: &str = ".adlc/config.json";
const IGNORE: &str = ".gitignore";
const INIT_KEYS: &[&str] = &["test", "signing", "models"];

/// True when the net diff `base..head` holds only setup changes.
pub(crate) fn only(top: &Path, base: &str, head: &str) -> Result<bool, Refusal> {
    let out = output(
        top,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--name-only",
            "-z",
            base,
            head,
            "--",
        ],
    )?;
    if !out.status.success() {
        return Ok(false);
    }
    let paths: Vec<&[u8]> = out
        .stdout
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .collect();
    if paths.is_empty() {
        return Ok(false);
    }
    for path in paths {
        let setup = match path {
            p if p == CONFIG.as_bytes() => config(top, base, head)?,
            p if p == IGNORE.as_bytes() => ignore(top, base, head)?,
            _ => false,
        };
        if !setup {
            return Ok(false);
        }
    }
    Ok(true)
}

enum Side {
    Absent,
    File(Vec<u8>),
    Other,
}

fn side(top: &Path, rev: &str, path: &str) -> Result<Side, Refusal> {
    let out = output(top, &["ls-tree", "-z", rev, "--", path])?;
    if !out.status.success() {
        return Ok(Side::Other);
    }
    let Some(entry) = out.stdout.split(|b| *b == 0).find(|e| !e.is_empty()) else {
        return Ok(Side::Absent);
    };
    let entry = String::from_utf8_lossy(entry);
    let mut fields = entry.split(['\t', ' ']);
    let (Some("100644"), Some("blob"), Some(sha)) = (fields.next(), fields.next(), fields.next())
    else {
        return Ok(Side::Other);
    };
    let blob = output(top, &["cat-file", "blob", sha])?;
    Ok(if blob.status.success() {
        Side::File(blob.stdout)
    } else {
        Side::Other
    })
}

fn object(bytes: &[u8]) -> Option<Map<String, Value>> {
    match serde_json::from_slice(bytes) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

fn config(top: &Path, base: &str, head: &str) -> Result<bool, Refusal> {
    let Side::File(after) = side(top, head, CONFIG)? else {
        return Ok(false);
    };
    let before = match side(top, base, CONFIG)? {
        Side::Absent => Some(Map::new()),
        Side::File(bytes) => object(&bytes),
        Side::Other => None,
    };
    let (Some(before), Some(after)) = (before, object(&after)) else {
        return Ok(false);
    };
    Ok(before
        .iter()
        .all(|(key, value)| after.get(key) == Some(value))
        && after
            .keys()
            .all(|key| before.contains_key(key) || INIT_KEYS.contains(&key.as_str())))
}

fn ignore(top: &Path, base: &str, head: &str) -> Result<bool, Refusal> {
    let Side::File(after) = side(top, head, IGNORE)? else {
        return Ok(false);
    };
    let before = match side(top, base, IGNORE)? {
        Side::Absent => Vec::new(),
        Side::File(bytes) => bytes,
        Side::Other => return Ok(false),
    };
    Ok(kept_lines(&before) == kept_lines(&after))
}

/// Lines other than `init`'s run-document lines; blank lines do not change what git ignores.
fn kept_lines(text: &[u8]) -> Vec<&[u8]> {
    text.split(|b| *b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
        .filter(|line| {
            !line.is_empty()
                && !crate::run_documents::LONG
                    .iter()
                    .any(|repair| repair.as_bytes() == *line)
        })
        .collect()
}
