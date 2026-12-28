//! The "Done when" table of the run report: one row for each Done-when line, each outside state
//! and the premortem, with what backs it and what the records show (contract §6, "The Done-when
//! table"). It reads records only: it runs nothing and calls no model.
use serde_json::Value;
use std::path::Path;

/// The longest record text in a row, in characters. A promise is never cut.
const MAX_RECORD_CHARS: usize = 160;

/// One row of the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EvidenceRow {
    /// "1", "2", … for a Done-when line; empty for an outside state or the premortem.
    pub number: String,
    /// The Done-when text, the outside state label, or "Premortem".
    pub promise: String,
    /// `Check`, `Test`, `Assumed`, `Not checked`, or empty for the premortem row.
    pub backed_by: &'static str,
    /// What a record shows. Never more than the record says.
    pub record: String,
}

const CHECK: &str = "Check";
const TEST: &str = "Test";
const ASSUMED: &str = "Assumed";
const NOT_CHECKED: &str = "Not checked";
const PREMORTEM_NOT_RUN: &str = "Premortem: not run";

/// `text` on one line, with each run of white space as one space.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `text` on one line, cut to [`MAX_RECORD_CHARS`] characters with `…`.
fn cut(text: &str) -> String {
    let text = one_line(text);
    if text.chars().count() <= MAX_RECORD_CHARS {
        return text;
    }
    let mut short: String = text.chars().take(MAX_RECORD_CHARS - 1).collect();
    short.push('…');
    short
}

/// The text of a Done-when line without its list marker, such as `1.`, `1)` or `-`.
fn without_marker(text: &str) -> &str {
    let text = text.trim_start();
    let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let rest = if digits > 0 {
        text[digits..]
            .strip_prefix('.')
            .or_else(|| text[digits..].strip_prefix(')'))
    } else {
        text.strip_prefix('-').or_else(|| text.strip_prefix('*'))
    };
    match rest {
        Some(rest) if rest.starts_with(char::is_whitespace) => rest.trim_start(),
        _ => text,
    }
}

/// Whether the last statement of `step` in the chain passed.
fn last_passed(steps: &[(String, String)], step: &str) -> bool {
    steps
        .iter()
        .rfind(|(name, _)| name == step)
        .is_some_and(|(_, result)| result.starts_with("pass"))
}

/// The kind recorded for the command check `number` with `command` on the run base, when
/// `base` is the record of the build.
fn base_kind<'a>(base: Option<&'a Value>, number: usize, command: &str) -> Option<&'a str> {
    let base = base?;
    if base["schema"] != adlc_packs::done_when::BASE_SCHEMA {
        return None;
    }
    base["checks"].as_array()?.iter().find_map(|entry| {
        (entry["check"].as_u64() == Some(number as u64)
            && entry["command"].as_str() == Some(command))
        .then(|| entry["kind"].as_str())
        .flatten()
    })
}

/// The rows of the table. It reads only its arguments: the text of `spec.md`, the `(step,
/// result)` pairs of the chain in order, and the run folder's `premortem.json`,
/// `premortem-cover.json` and done-when base record. A spec that does not parse gives no
/// rows.
pub(crate) fn rows(
    spec: &str,
    steps: &[(String, String)],
    premortem: Option<&Value>,
    cover: Option<&Value>,
    base: Option<&Value>,
) -> Vec<EvidenceRow> {
    let Ok(spec) = adlc_ticket::spec::parse(spec) else {
        return Vec::new();
    };
    let commands = spec.checks();
    let measures = spec.measure_checks();
    let evidence = spec.evidence_checks();
    let mut rows: Vec<EvidenceRow> = spec
        .done_when()
        .into_iter()
        .map(|line| {
            let n = line.number;
            let (backed_by, record) =
                if let Some(check) = commands.iter().find(|check| check.number == n) {
                    let record = if last_passed(steps, "build") {
                        match base_kind(base, n, &check.command) {
                            Some("passes-ran") => "Passed before the change",
                            Some("passes-vacuous") => "Ran no test before the change",
                            _ => "Passed at build",
                        }
                    } else {
                        "No passing build"
                    };
                    (CHECK, record.to_owned())
                } else if measures.iter().any(|check| check.number == n) {
                    let record = if last_passed(steps, "measure") {
                        "Passed at measure"
                    } else {
                        "No passing measurement"
                    };
                    (CHECK, record.to_owned())
                } else if let Some(check) = evidence.iter().find(|check| check.number == n) {
                    (
                        NOT_CHECKED,
                        format!("The description records: {}", cut(&check.record)),
                    )
                } else {
                    (NOT_CHECKED, "No check line".to_owned())
                };
            EvidenceRow {
                number: n.to_string(),
                promise: one_line(without_marker(&line.text)),
                backed_by,
                record,
            }
        })
        .collect();
    rows.extend(spec.outside_states().into_iter().map(|state| {
        let (backed_by, record) = match state.backing {
            adlc_ticket::spec::OutsideBacking::Test(path) => (TEST, path),
            adlc_ticket::spec::OutsideBacking::CannotHappen(reason) => (ASSUMED, cut(&reason)),
        };
        EvidenceRow {
            number: String::new(),
            promise: one_line(&state.label),
            backed_by,
            record,
        }
    }));
    let has_premortem_step = steps.iter().any(|(step, _)| step == "premortem");
    if let Some(record) = premortem_record(premortem, cover, has_premortem_step) {
        rows.push(EvidenceRow {
            number: String::new(),
            promise: "Premortem".into(),
            backed_by: "",
            record,
        });
    }
    rows
}

/// The text of the premortem row, or `None` when the run has no premortem.
fn premortem_record(
    premortem: Option<&Value>,
    cover: Option<&Value>,
    has_step: bool,
) -> Option<String> {
    let Some(premortem) = premortem else {
        return has_step.then(|| "Premortem: no record".to_owned());
    };
    match premortem["source"].as_str() {
        Some("not-run") => Some(match premortem["reason"].as_str() {
            Some(reason) if !reason.trim().is_empty() => {
                format!("{PREMORTEM_NOT_RUN}: {}", cut(reason))
            }
            _ => PREMORTEM_NOT_RUN.to_owned(),
        }),
        Some("harness") => {
            let items = premortem["items"].as_array().map_or(0, Vec::len);
            if items == 0 {
                return Some("Premortem: no item".to_owned());
            }
            let valid =
                cover.is_some_and(|record| crate::premortem_step::covered(record, items).is_ok());
            let entries = cover
                .filter(|_| valid)
                .and_then(|record| record["items"].as_array());
            Some(match entries {
                Some(entries) => {
                    let count = |status: &str| {
                        entries
                            .iter()
                            .filter(|entry| entry["status"] == status)
                            .count()
                    };
                    format!(
                        "Premortem: {items} items, {} covered, {} dismissed",
                        count("covered"),
                        count("dismissed")
                    )
                }
                None => format!("Premortem: {items} items, no cover record"),
            })
        }
        _ => Some("Premortem: no record".to_owned()),
    }
}

/// One JSON file of the run folder, or `None` when it is absent or cannot be read.
pub(crate) fn state_json(dir: &Path, name: &str) -> Option<Value> {
    let bytes = std::fs::read(dir.join(name)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `conformance/vectors/run-state/evidence-table.jsonl`. Each line is a synthetic spec,
    /// the chain's steps and the premortem records, with the rows they give.
    #[test]
    fn evidence_table_vectors_pass() {
        let cases = adlc_conformance::vectors::load("run-state/evidence-table.jsonl")
            .unwrap_or_else(|e| panic!("{e}"));
        let mut failures = Vec::new();
        for case in &cases {
            let steps: Vec<(String, String)> = case
                .get("steps")
                .as_array()
                .into_iter()
                .flatten()
                .map(|pair| {
                    let text = |i: usize| pair[i].as_str().unwrap_or_default().to_owned();
                    (text(0), text(1))
                })
                .collect();
            let optional = |key: &str| case.value.get(key).filter(|v| !v.is_null());
            let rows = rows(
                case.str("spec"),
                &steps,
                optional("premortem"),
                optional("cover"),
                optional("base"),
            );
            let got: Vec<Value> = rows
                .iter()
                .map(|row| serde_json::json!([row.number, row.backed_by, row.record]))
                .collect();
            let expect = case.get("expect");
            if Value::Array(got.clone()) != expect["rows"] {
                failures.push(format!(
                    "{}: rows should be {}, not {}",
                    case.at(),
                    expect["rows"],
                    Value::Array(got)
                ));
            }
            if let Some(promises) = expect.get("promises") {
                let got: Vec<&str> = rows.iter().map(|row| row.promise.as_str()).collect();
                if serde_json::json!(got) != *promises {
                    failures.push(format!(
                        "{}: promises should be {promises}, not {got:?}",
                        case.at()
                    ));
                }
            }
            let words = rows
                .iter()
                .flat_map(|row| [row.backed_by, row.record.as_str()])
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase();
            if words.contains("proven") || words.contains("verified") {
                failures.push(format!("{}: a row claims proof", case.at()));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
