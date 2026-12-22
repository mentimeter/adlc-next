//! Rule controls: optional structured team rules that adjust review findings
//! (contract §11.2, "Rule controls").
//!
//! A control block is a fenced code block with the info string `adlc-review` in
//! a base `REVIEW.md`. Its globs are relative to that file's folder. A block
//! that the core cannot read applies nothing and gets a notice.
//!
//! The security floor is fixed here: no control changes the severity of, excludes
//! or caps a finding that a security or contract reviewer raised.

use crate::findings::{Finding, Severity};
use adlc_paths::glob;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The info string of a control block.
pub const BLOCK: &str = "adlc-review";
/// Reviewers whose findings no control may lower or drop.
pub const FLOOR_REVIEWERS: &[&str] = &["security", "contract"];

/// The controls of one `REVIEW.md`, with globs from the repository root.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Controls {
    /// The `REVIEW.md` that holds the block.
    pub source: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub severity: Vec<SeverityRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    /// The folder that `max_low` counts in, from the repository root.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
    #[serde(default, rename = "maxLow", skip_serializing_if = "Option::is_none")]
    pub max_low: Option<usize>,
}

/// Set the severity of findings on matching paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeverityRule {
    pub paths: Vec<String>,
    pub set: Severity,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Block {
    #[serde(default)]
    severity: Vec<SeverityRule>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default, rename = "maxLow")]
    max_low: Option<usize>,
}

/// Read the control blocks of the `REVIEW.md` files in `guides`. Returns the
/// controls, ordered from the root folder down, and a notice for each block
/// that applies nothing.
pub fn read(guides: &BTreeMap<String, String>) -> (Vec<Controls>, Vec<String>) {
    let mut controls = vec![];
    let mut notices = vec![];
    let mut files: Vec<_> = guides
        .iter()
        .filter(|(path, _)| {
            *path == crate::rules::RULE_FILE
                || path.ends_with(&format!("/{}", crate::rules::RULE_FILE))
        })
        .collect();
    files.sort_by_key(|(path, _)| (path.matches('/').count(), path.to_string()));
    for (path, text) in files {
        let blocks = blocks(text);
        if blocks.len() > 1 {
            notices.push(format!(
                "Ignored the {BLOCK} blocks in {path}: a file may hold one block. Merge them into one."
            ));
            continue;
        }
        let Some(block) = blocks.first() else {
            continue;
        };
        match parse(path, block) {
            Ok(parsed) => controls.push(parsed),
            Err(why) => notices.push(format!(
                "Ignored the {BLOCK} block in {path}: {why}. No control from it applies."
            )),
        }
    }
    (controls, notices)
}

fn blocks(text: &str) -> Vec<String> {
    let mut found = vec![];
    // The open fence, whether it is a control block, and its body.
    let mut open: Option<(&str, bool, String)> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some((fence, control, body)) = open.as_mut() {
            if trimmed == *fence {
                if *control {
                    found.push(std::mem::take(body));
                }
                open = None;
            } else if *control {
                body.push_str(line);
                body.push('\n');
            }
            continue;
        }
        for fence in ["```", "~~~"] {
            if let Some(info) = trimmed.strip_prefix(fence) {
                open = Some((fence, info.trim() == BLOCK, String::new()));
                break;
            }
        }
    }
    found
}

fn parse(path: &str, text: &str) -> Result<Controls, String> {
    let block: Block =
        serde_json::from_str(text).map_err(|_| "it is not a valid control object".to_string())?;
    let folder = path
        .strip_suffix(crate::rules::RULE_FILE)
        .unwrap_or_default()
        .to_string();
    let scope = |pattern: &str| -> Result<String, String> {
        if pattern.is_empty()
            || pattern.starts_with('/')
            || pattern.contains('\\')
            || pattern.split('/').any(|part| part == ".." || part == ".")
        {
            return Err(format!(
                "the glob `{pattern}` must be relative to the folder of its REVIEW.md"
            ));
        }
        Ok(format!("{folder}{pattern}"))
    };
    let mut severity = vec![];
    for rule in block.severity {
        if rule.paths.is_empty() {
            return Err("a severity rule needs at least one path glob".into());
        }
        severity.push(SeverityRule {
            paths: rule
                .paths
                .iter()
                .map(|p| scope(p))
                .collect::<Result<_, _>>()?,
            set: rule.set,
        });
    }
    let exclude = block
        .exclude
        .iter()
        .map(|p| scope(p))
        .collect::<Result<_, _>>()?;
    Ok(Controls {
        source: path.into(),
        severity,
        exclude,
        folder: folder.trim_end_matches('/').into(),
        max_low: block.max_low,
    })
}

/// A finding that a security or contract reviewer raised, alone or merged.
pub fn on_floor(finding: &Finding) -> bool {
    finding
        .reviewers()
        .any(|reviewer| FLOOR_REVIEWERS.contains(&reviewer))
}

fn in_folder(folder: &str, path: &str) -> bool {
    folder.is_empty() || path.starts_with(&format!("{folder}/"))
}

/// Apply `controls` to `findings` in order: severity rules, then exclusions,
/// then the cap on low findings. No control changes a finding on the floor. Returns the findings and one line for each
/// finding that a control changed.
pub fn apply(controls: &[Controls], findings: Vec<Finding>) -> (Vec<Finding>, Vec<String>) {
    let mut actions = vec![];
    let mut kept = vec![];
    for mut finding in findings {
        let floor = on_floor(&finding);
        for control in controls {
            for rule in &control.severity {
                if !floor
                    && rule.paths.iter().any(|g| glob::matches(g, &finding.path))
                    && rule.set != finding.severity
                {
                    actions.push(format!(
                        "{}: severity {} -> {} by {}.",
                        finding.id,
                        name(finding.severity),
                        name(rule.set),
                        control.source
                    ));
                    finding.severity = rule.set;
                }
            }
        }
        if !floor
            && let Some(control) = controls
                .iter()
                .find(|c| c.exclude.iter().any(|g| glob::matches(g, &finding.path)))
        {
            actions.push(format!("{}: excluded by {}.", finding.id, control.source));
            continue;
        }
        kept.push(finding);
    }
    for control in controls {
        let Some(max) = control.max_low else {
            continue;
        };
        let mut count = 0;
        kept.retain(|finding| {
            if finding.severity != Severity::Low
                || on_floor(finding)
                || !in_folder(&control.folder, &finding.path)
            {
                return true;
            }
            count += 1;
            if count > max {
                actions.push(format!(
                    "{}: over the cap of {max} low findings by {}.",
                    finding.id, control.source
                ));
                return false;
            }
            true
        });
    }
    (kept, actions)
}

fn name(severity: Severity) -> &'static str {
    match severity {
        Severity::Low => "low",
        Severity::Medium => "medium",
        Severity::High => "high",
        Severity::Critical => "critical",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(reviewer: &str, severity: Severity, merged: &[&str]) -> Finding {
        serde_json::from_value(serde_json::json!({
            "id":"F1","reviewer":reviewer,"severity":severity,"path":"src/a.rs","line":1,"text":"Synthetic.",
            "merged":merged.iter().map(|r| serde_json::json!({"id":"F2","reviewer":r})).collect::<Vec<_>>()
        }))
        .unwrap()
    }

    #[test]
    fn no_control_lowers_or_drops_a_floor_finding() {
        let all = [
            Severity::Low,
            Severity::Medium,
            Severity::High,
            Severity::Critical,
        ];
        for set in all {
            let controls = [Controls {
                source: "REVIEW.md".into(),
                severity: vec![SeverityRule {
                    paths: vec!["**".into()],
                    set,
                }],
                exclude: vec!["**".into()],
                folder: String::new(),
                max_low: Some(0),
            }];
            for before in all {
                for (reviewer, merged) in [
                    ("security", &[][..]),
                    ("contract", &[][..]),
                    ("correctness", &["security"][..]),
                    ("tests", &["contract"][..]),
                    // A practice reviewer never is the floor, but a finding that the security
                    // reviewer also raised stays on it.
                    ("sample.layers", &["security"][..]),
                ] {
                    let (kept, _) = apply(&controls, vec![finding(reviewer, before, merged)]);
                    assert_eq!(kept.len(), 1, "{reviewer} {before:?} {set:?}");
                    assert_eq!(kept[0].severity, before, "{reviewer}");
                }
                for reviewer in ["correctness", "sample.layers"] {
                    let (kept, _) = apply(&controls, vec![finding(reviewer, before, &[])]);
                    assert!(kept.is_empty(), "{reviewer} {before:?} {set:?}");
                }
            }
        }
    }
}
