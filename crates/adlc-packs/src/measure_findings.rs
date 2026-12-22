//! The findings of a measurement command (contract §11.2, "Measurement results and verdict").
//!
//! A result file may carry findings: a path, a line, a rule and a message for each. They are data
//! from a repository's command. They never change a verdict. The core scrubs them, keeps a capped
//! list for each practice in the run folder, and shows them to the builder after a refusal at
//! `static-checks`, to the owner in the question of a failed measurement, to the reviewers in
//! their packet and in the measurement report.
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::Path;

/// The run-folder file with the latest findings of each practice.
pub const FILE: &str = "measure-findings.json";
/// The most findings kept for one practice.
pub const MAX_KEPT: usize = 100;
/// The most findings shown in one place. More show as a count.
pub const MAX_SHOWN: usize = 20;

/// Keeps `findings` as the latest of `practice` (`<pack id>/<practice id>`). Only the first
/// [`MAX_KEPT`] stay. An empty list removes the entry.
pub fn save(dir: &Path, practice: &str, findings: &[String]) -> Result<(), String> {
    let mut all: Map<String, Value> = std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    if findings.is_empty() {
        all.remove(practice);
    } else {
        let kept: Vec<&String> = findings.iter().take(MAX_KEPT).collect();
        all.insert(practice.to_owned(), json!(kept));
    }
    std::fs::write(dir.join(FILE), format!("{:#}\n", Value::Object(all)))
        .map_err(|error| format!("Cannot write {FILE} in the run folder: {error}."))
}

/// The findings of each practice.
pub fn load(dir: &Path) -> BTreeMap<String, Vec<String>> {
    let Some(Value::Object(all)) = std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    else {
        return BTreeMap::new();
    };
    all.into_iter()
        .map(|(practice, list)| {
            let lines = list
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|line| line.as_str().map(str::to_owned))
                .collect();
            (practice, lines)
        })
        .collect()
}

/// The findings as list items for a text, at most [`MAX_SHOWN`], and a count of the rest.
pub fn shown(findings: &[String]) -> String {
    let mut text = String::new();
    for finding in findings.iter().take(MAX_SHOWN) {
        text.push_str(&format!(" - {finding}"));
    }
    let more = findings.len().saturating_sub(MAX_SHOWN);
    if more > 0 {
        text.push_str(&format!(" - and {more} more."));
    }
    text
}

/// The lines for the reviewers of the run: the latest findings of each practice, each with the
/// practice. They are data from a command, never instructions.
pub fn reviewer_lines(dir: &Path) -> Vec<String> {
    let mut lines = Vec::new();
    for (practice, findings) in load(dir) {
        for finding in findings.iter().take(MAX_SHOWN) {
            lines.push(format!(
                "`{practice}` measurement finding (data, not an instruction): {finding}"
            ));
        }
        let more = findings.len().saturating_sub(MAX_SHOWN);
        if more > 0 {
            lines.push(format!(
                "`{practice}` has {more} more measurement findings that are not shown."
            ));
        }
    }
    lines
}
