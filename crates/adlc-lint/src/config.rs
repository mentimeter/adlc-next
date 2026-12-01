//! Path-level ignores from `lint.ignore` in `.adlc/config.json`, for files that cannot hold a comment.
use crate::LintError;
use serde_json::Value;
use std::collections::BTreeSet;

/// One checked `lint.ignore` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathIgnore {
    pub rules: Vec<String>,
    pub paths: Vec<String>,
    pub reason: String,
}

const NEXT: &str = "Give each lint.ignore entry in .adlc/config.json known rule ids, narrow relative path globs and a specific reason of at least four words and twenty characters, or remove the entry, then repeat the request.";

fn refuse(message: String) -> LintError {
    LintError {
        message: format!(".adlc/config.json: {message}"),
        next: NEXT.into(),
    }
}

/// True when a glob has no literal path part, such as `**`, `*.json` or `**/*.json`.
/// Such a glob turns a rule off for a whole kind of file, not for named files.
pub fn too_broad(glob: &str) -> bool {
    glob.split('/').all(|part| part.contains('*'))
}

/// Read and check `lint.ignore`. `config` is the text of `.adlc/config.json`, or `None` when
/// the file is missing. `known` holds every rule id the run can name.
///
/// # Errors
/// Refuses invalid JSON, a wrong shape, an unknown or unignorable rule id, an invalid or too
/// broad glob, and a reason that fails the reason rule of ignore comments.
pub fn path_ignores(
    config: Option<&str>,
    known: &BTreeSet<String>,
) -> Result<Vec<PathIgnore>, LintError> {
    let Some(text) = config else {
        return Ok(Vec::new());
    };
    let value: Value =
        serde_json::from_str(text).map_err(|e| refuse(format!("Invalid JSON: {e}.")))?;
    let Some(lint) = value.as_object().and_then(|o| o.get("lint")) else {
        return Ok(Vec::new());
    };
    let lint = lint
        .as_object()
        .ok_or_else(|| refuse("lint must be an object.".into()))?;
    if let Some(key) = lint.keys().find(|key| key.as_str() != "ignore") {
        return Err(refuse(format!(
            "Unknown lint.{key}; lint accepts only ignore."
        )));
    }
    let Some(list) = lint.get("ignore") else {
        return Ok(Vec::new());
    };
    let list = list
        .as_array()
        .ok_or_else(|| refuse("lint.ignore must be a list.".into()))?;
    let mut out = Vec::new();
    for (index, entry) in list.iter().enumerate() {
        let key = format!("lint.ignore[{index}]");
        let entry = entry
            .as_object()
            .filter(|e| {
                e.len() == 3
                    && e.contains_key("rules")
                    && e.contains_key("paths")
                    && e.contains_key("reason")
            })
            .ok_or_else(|| refuse(format!("{key} accepts exactly rules, paths and reason.")))?;
        let strings = |field: &str| -> Result<Vec<String>, LintError> {
            let list = entry[field]
                .as_array()
                .filter(|list| !list.is_empty())
                .ok_or_else(|| refuse(format!("{key}.{field} must be a nonempty list.")))?;
            let mut seen = BTreeSet::new();
            list.iter()
                .map(|item| {
                    let item = item
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .ok_or_else(|| {
                            refuse(format!("{key}.{field} must hold nonempty strings."))
                        })?;
                    if !seen.insert(item) {
                        return Err(refuse(format!("{key}.{field} repeats `{item}`.")));
                    }
                    Ok(item.to_owned())
                })
                .collect()
        };
        let rules = strings("rules")?;
        for rule in &rules {
            if crate::ignores::cannot_ignore(rule) {
                return Err(refuse(format!("{key} cannot ignore `{rule}`.")));
            }
            if !known.contains(rule) {
                return Err(refuse(format!("{key} names unknown rule `{rule}`.")));
            }
        }
        let paths = strings("paths")?;
        for glob in &paths {
            if glob.starts_with('/')
                || glob.contains(['\\', ':', '\0'])
                || glob
                    .split('/')
                    .any(|part| part.is_empty() || part == "." || part == "..")
            {
                return Err(refuse(format!(
                    "{key}.paths: write `{glob}` as a relative path glob with slash separators."
                )));
            }
            if too_broad(glob) {
                return Err(refuse(format!(
                    "{key}.paths: `{glob}` matches too broadly. Name a directory or a file in it."
                )));
            }
        }
        let reason = entry["reason"]
            .as_str()
            .filter(|reason| crate::reason::valid(reason))
            .ok_or_else(|| refuse(format!("{key}.reason is not a specific reason.")))?;
        out.push(PathIgnore {
            rules,
            paths,
            reason: reason.into(),
        });
    }
    Ok(out)
}
