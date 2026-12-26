//! Labelled calibration sets for review findings (contract §11.2, "Review calibration set").
//!
//! Each case holds findings as the review reported them before and after a change, with a
//! label for each finding. [`score`] measures each side with ADLC's finding merge and the
//! lint repeat rule. It calls no model and reads no file.

use crate::{
    Result,
    findings::{Finding, Severity, merge_duplicates},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A labelled change with the findings that review reported before and after a change.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Case {
    pub id: String,
    /// Each issue key and the severity tier that its label expects.
    pub issues: BTreeMap<String, Severity>,
    /// Issues that the lint already reports at the given path and line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lint_advice: Vec<Advice>,
    pub before: Vec<Labelled>,
    pub after: Vec<Labelled>,
}

/// One issue that the lint already reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Advice {
    pub path: String,
    pub line: u32,
    pub rule: String,
}

/// One reported finding with its label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Labelled {
    pub reviewer: String,
    pub severity: Severity,
    pub path: String,
    pub line: u32,
    pub text: String,
    /// The issue key that the finding reports, or `null` for a false positive.
    pub label: Option<String>,
}

/// The counts of one side, `before` or `after`. Each pair is a numerator and a denominator.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Score {
    pub raw: u32,
    pub delivered: u32,
    pub severity: (u32, u32),
    pub defect_class: (u32, u32),
    pub inflated: u32,
    pub duplicates: (u32, u32),
    pub false_positives: (u32, u32),
    pub found: (u32, u32),
}

/// The score of the `before` and the `after` findings of `cases`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub before: Score,
    pub after: Score,
}

impl Report {
    /// The summary line, such as `severity right 2/4 → 4/4 · …`.
    pub fn line(&self) -> String {
        let pair = |a: (u32, u32), b: (u32, u32)| format!("{}/{} → {}/{}", a.0, a.1, b.0, b.1);
        format!(
            "severity right {} · defect or suggestion right {} · severity too high {} → {} · duplicates {} · false positives {} · issues found {}",
            pair(self.before.severity, self.after.severity),
            pair(self.before.defect_class, self.after.defect_class),
            self.before.inflated,
            self.after.inflated,
            pair(self.before.duplicates, self.after.duplicates),
            pair(self.before.false_positives, self.after.false_positives),
            pair(self.before.found, self.after.found),
        )
    }
}

/// Score the `before` and the `after` findings of `cases`.
pub fn score(cases: &[Case]) -> Result<Report> {
    let mut before = Tally::default();
    let mut after = Tally::default();
    for case in cases {
        before.add(case, &case.before)?;
        after.add(case, &case.after)?;
    }
    Ok(Report {
        before: before.0,
        after: after.0,
    })
}

#[derive(Default)]
struct Tally(Score);

impl Tally {
    fn add(&mut self, case: &Case, labelled: &[Labelled]) -> Result<()> {
        let mut raw = Vec::with_capacity(labelled.len());
        let mut labels = BTreeMap::new();
        for (index, finding) in labelled.iter().enumerate() {
            if let Some(label) = &finding.label
                && !case.issues.contains_key(label)
            {
                return Err(format!(
                    "Calibration case {}: finding {} names label {label}, which is not in issues. Add it to issues or set label to null.",
                    case.id,
                    index + 1
                ));
            }
            let id = format!("F{}", index + 1);
            labels.insert(id.clone(), finding.label.clone());
            raw.push(Finding {
                id,
                reviewer: finding.reviewer.clone(),
                severity: finding.severity,
                path: finding.path.clone(),
                line: finding.line,
                text: finding.text.clone(),
                problem: None,
                impact: None,
                fix: None,
                risk: None,
                tag: None,
                merged: vec![],
            });
        }
        let delivered = merge_duplicates(raw);
        self.0.raw += labelled.len() as u32;
        self.0.delivered += delivered.len() as u32;
        self.0.duplicates.1 += delivered.len() as u32;
        self.0.false_positives.1 += delivered.len() as u32;
        let mut seen = BTreeSet::new();
        for finding in &delivered {
            if case
                .lint_advice
                .iter()
                .any(|advice| advice.path == finding.path && advice.line == finding.line)
            {
                self.0.duplicates.0 += 1;
                continue;
            }
            let Some(issue) = labels.get(&finding.id).cloned().flatten() else {
                self.0.false_positives.0 += 1;
                continue;
            };
            if !seen.insert(issue.clone()) {
                self.0.duplicates.0 += 1;
                continue;
            }
            let expected = case.issues[&issue];
            self.0.severity.1 += 1;
            if finding.severity == expected {
                self.0.severity.0 += 1;
            }
            self.0.defect_class.1 += 1;
            if finding.severity.is_defect() == expected.is_defect() {
                self.0.defect_class.0 += 1;
            }
            if finding.severity > expected {
                self.0.inflated += 1;
            }
        }
        self.0.found.0 += seen.len() as u32;
        self.0.found.1 += case.issues.len() as u32;
        Ok(())
    }
}
