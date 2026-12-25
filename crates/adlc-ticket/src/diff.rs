//! LCS line diffs of changed covered fields. Unchanged fields reveal names only.
use crate::approval::Covered;
use std::collections::{BTreeMap, BTreeSet};

fn lines(before: &str, after: &str) -> String {
    let a: Vec<_> = before.lines().collect();
    let b: Vec<_> = after.lines().collect();
    let mut lengths = vec![vec![0; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lengths[i][j] = if a[i] == b[j] {
                1 + lengths[i + 1][j + 1]
            } else {
                lengths[i + 1][j].max(lengths[i][j + 1])
            };
        }
    }
    let mut out = String::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            out.push_str(&format!("  {}\n", a[i]));
            i += 1;
            j += 1;
        } else if i < a.len() && (j == b.len() || lengths[i + 1][j] >= lengths[i][j + 1]) {
            out.push_str(&format!("- {}\n", a[i]));
            i += 1;
        } else {
            out.push_str(&format!("+ {}\n", b[j]));
            j += 1;
        }
    }
    out
}

pub(crate) fn covered(before: &Covered, after: &Covered) -> String {
    let before = before.normalized();
    let after = after.normalized();
    let mut out = String::new();
    let mut unchanged = Vec::new();
    let mut field = |name: String, a: &str, b: &str| {
        if a == b {
            unchanged.push(name.trim_start_matches("## ").to_string());
        } else {
            out.push_str(&format!("{name}\n{}\n", lines(a, b)));
        }
    };
    for ((name, a), (_, b)) in before.sections().into_iter().zip(after.sections()) {
        if name == "Known gaps" && before.known_gaps.is_none() && after.known_gaps.is_none() {
            continue;
        }
        if name == "Quality repairs"
            && before.quality_repairs.is_none()
            && after.quality_repairs.is_none()
        {
            continue;
        }
        if name == "Changed tests"
            && before.changed_tests.is_none()
            && after.changed_tests.is_none()
        {
            continue;
        }
        if name == "Outside states"
            && before.outside_states.is_none()
            && after.outside_states.is_none()
        {
            continue;
        }
        if name == crate::spec::Section::DoneWhen.name() {
            // The owner reads the outcomes that the planner added apart, without the mark.
            field(
                format!("## {name}"),
                &crate::approval::done_when_text(a),
                &crate::approval::done_when_text(b),
            );
            continue;
        }
        field(format!("## {name}"), a, b);
    }
    let a: BTreeMap<_, _> = before.decisions.iter().cloned().collect();
    let b: BTreeMap<_, _> = after.decisions.iter().cloned().collect();
    let ids: BTreeSet<_> = a.keys().chain(b.keys()).collect();
    for id in ids {
        let (a, b) = (
            a.get(id).map_or("", String::as_str),
            b.get(id).map_or("", String::as_str),
        );
        // A changed answer names its question, when the plan knows it, so the owner sees what
        // the answer is about.
        let label = match after.question(id).or_else(|| before.question(id)) {
            Some(question) if a != b => format!("Decision {id}: {question}"),
            _ => format!("Decision {id}"),
        };
        field(label, a, b);
    }
    if before.tests.is_some() || after.tests.is_some() {
        let text = |c: &Covered| c.tests.as_ref().map_or(String::new(), |t| t.text());
        field("## Tests".into(), &text(&before), &text(&after));
    }
    if !before.evidence.is_empty() || !after.evidence.is_empty() {
        field(
            format!("## {}", crate::approval::EVIDENCE),
            &before.evidence_text(),
            &after.evidence_text(),
        );
    }
    if !before.measures.is_empty() || !after.measures.is_empty() {
        field(
            format!("## {}", crate::approval::MEASURES),
            &before.measures_text(),
            &after.measures_text(),
        );
    }
    if !before.retractions.is_empty() || !after.retractions.is_empty() {
        field(
            format!("## {}", crate::approval::RETRACTED),
            &before.retractions_text(),
            &after.retractions_text(),
        );
    }
    if before.retroactive.is_some() || after.retroactive.is_some() {
        field(
            "## Retroactive mode".into(),
            &before.retroactive_text(),
            &after.retroactive_text(),
        );
    }
    if !unchanged.is_empty() {
        out.push_str(&format!("Unchanged: {}.\n", unchanged.join(", ")));
    }
    out
}
