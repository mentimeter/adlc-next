use crate::Result;
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, Default)]
pub struct Rules {
    pub paths: Vec<String>,
    pub files: Option<u64>,
    pub modules: Option<u64>,
}
#[derive(Debug)]
pub struct Settings {
    pub rounds: u8,
    pub reviewers: BTreeMap<String, Rules>,
}
fn invalid(key: &str, fix: &str) -> String {
    format!("Invalid {key}. {fix} in .adlc/config.json and retry.")
}
pub fn parse(value: &Value) -> Result<Settings> {
    let mut settings = Settings {
        rounds: 2,
        reviewers: BTreeMap::new(),
    };
    let root = value
        .as_object()
        .ok_or_else(|| invalid("review settings", "Use a JSON object"))?;
    let Some(review) = root.get("review") else {
        return Ok(settings);
    };
    let review = review
        .as_object()
        .ok_or_else(|| invalid("review", "Use an object"))?;
    for key in review.keys() {
        if !["rounds", "reviewers"].contains(&key.as_str()) {
            return Err(invalid(&format!("review.{key}"), "Remove the unknown key"));
        }
    }
    if let Some(rounds) = review.get("rounds") {
        settings.rounds = rounds
            .as_u64()
            .filter(|n| (1..=5).contains(n))
            .ok_or_else(|| invalid("review.rounds", "Use an integer from 1 to 5"))?
            as u8;
    }
    let Some(reviewers) = review.get("reviewers") else {
        return Ok(settings);
    };
    let reviewers = reviewers
        .as_object()
        .ok_or_else(|| invalid("review.reviewers", "Use an object"))?;
    for (id, rules) in reviewers {
        let key = format!("review.reviewers.{id}");
        let when = crate::reviewers::all()
            .iter()
            .find(|s| s.id == *id)
            .and_then(|s| s.when.as_ref())
            .ok_or_else(|| invalid(&key, "Use a reviewer with path or size rules"))?;
        let rules = rules
            .as_object()
            .ok_or_else(|| invalid(&key, "Use an object"))?;
        let mut parsed = Rules::default();
        for (field, value) in rules {
            let key = format!("{key}.{field}");
            match field.as_str() {
                "paths" if when.repo_paths => {
                    let paths = value
                        .as_array()
                        .ok_or_else(|| invalid(&key, "Use an array of relative glob strings"))?;
                    for path in paths {
                        let path = path.as_str().filter(|p| adlc_signals::reviewers::valid_pattern(p)).ok_or_else(|| invalid(&key, "Use nonempty relative glob strings without dot components or backslashes"))?;
                        parsed.paths.push(path.into());
                    }
                }
                "files" | "modules"
                    if (field == "files" && when.files.is_some())
                        || (field == "modules" && when.modules.is_some()) =>
                {
                    let n = value
                        .as_u64()
                        .filter(|n| (1..=10000).contains(n))
                        .ok_or_else(|| invalid(&key, "Use an integer from 1 to 10000"))?;
                    if field == "files" {
                        parsed.files = Some(n);
                    } else {
                        parsed.modules = Some(n);
                    }
                }
                _ => return Err(invalid(&key, "Remove the unsupported key")),
            }
        }
        settings.reviewers.insert(id.clone(), parsed);
    }
    Ok(settings)
}
pub fn rounds(top: &Path) -> Result<u8> {
    let text = match std::fs::read_to_string(top.join(".adlc/config.json")) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(2),
        Err(_) => return Err(invalid("review settings", "Make the config readable")),
    };
    let value =
        serde_json::from_str(&text).map_err(|_| invalid("review settings", "Fix the JSON"))?;
    Ok(parse(&value)?.rounds)
}

/// Read the exact snapshot. Missing and unreadable base settings are distinct.
pub fn at_tree(top: &Path, tree: &str) -> Result<Value> {
    crate::snapshot::object(tree)?;
    let directory = crate::snapshot::text(top, &["ls-tree", tree, "--", ".adlc"])?;
    if directory.is_empty() {
        return Ok(serde_json::json!({}));
    }
    let parts = directory.split_whitespace().collect::<Vec<_>>();
    if parts.len() != 4 || parts[0] != "040000" || parts[1] != "tree" {
        return Err(invalid(
            "review settings",
            "Restore .adlc as a regular directory at the review base",
        ));
    }
    let entry = crate::snapshot::text(top, &["ls-tree", parts[2], "--", "config.json"])?;
    if entry.is_empty() {
        return Ok(serde_json::json!({}));
    }
    let parts = entry.split_whitespace().collect::<Vec<_>>();
    if parts.len() != 4 || !["100644", "100755"].contains(&parts[0]) || parts[1] != "blob" {
        return Err(invalid(
            "review settings",
            "Restore the config as a regular file at the review base",
        ));
    }
    let text = crate::snapshot::text(top, &["cat-file", "blob", parts[2]])?;
    serde_json::from_str(&text)
        .map_err(|_| invalid("review settings", "Fix the JSON at the review base"))
}
