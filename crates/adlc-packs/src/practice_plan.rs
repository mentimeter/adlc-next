//! The records of a practice that has a `plan` section, and the one rendering of them that the
//! spec shows (contract §4, "Practice sections").
//!
//! The core checks and renders the records when it plans and measures. The gate renders the
//! same records again at the certified commit and compares them with the approved section, so
//! both read the rendering from this module.
use serde_json::Value;
use std::collections::BTreeSet;

/// The schema of `practices.json`.
pub const SCHEMA: &str = "adlc.practices/1";

/// One planned item of a practice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub id: String,
    pub outcome: usize,
    pub action: String,
    /// Empty when the record names only a path.
    pub target: String,
    pub path: Option<String>,
    pub expect: Option<String>,
    pub reason: Option<String>,
}

fn cell(text: &str) -> String {
    text.replace('\\', "\\\\").replace('|', "\\|")
}

/// The section of a practice: the table of its records, ending with a line break. `files` is
/// whether the practice has a `files` section, which adds the `File` column.
pub fn render(files: bool, records: &[Record]) -> String {
    let mut out = String::from("| Id | Outcome | Action | Target |");
    if files {
        out.push_str(" File |");
    }
    out.push_str(" Expectation or reason |\n|---|---|---|---|");
    if files {
        out.push_str("---|");
    }
    out.push_str("---|\n");
    for record in records {
        out.push_str(&format!(
            "| {} | {} | {} |",
            record.id, record.outcome, record.action
        ));
        if record.target.is_empty() {
            out.push_str(" |");
        } else {
            out.push_str(&format!(" `{}` |", record.target));
        }
        if files {
            match &record.path {
                Some(path) => out.push_str(&format!(" `{path}` |")),
                None => out.push_str(" |"),
            }
        }
        let last = match (&record.expect, &record.reason) {
            (Some(expect), Some(reason)) => format!("{expect} Reason: {reason}"),
            (Some(expect), None) => expect.clone(),
            (None, Some(reason)) => format!("Reason: {reason}"),
            (None, None) => String::new(),
        };
        if last.is_empty() {
            out.push_str(" |\n");
        } else {
            out.push_str(&format!(" {} |\n", cell(&last)));
        }
    }
    out
}

/// The canonical records of a practice: its rendered section, after the same clean-up as the
/// covered text. A step that uses the records stores this text as evidence, so the SHA-256 of
/// the records is in its statement.
pub fn canonical_text(files: bool, records: &[Record]) -> String {
    adlc_ticket::approval::canonical(&render(files, records))
}

/// The targets that the records give a measurement, as (added, extra). The targets of `create`
/// records are the added targets. Those of `reuse` and `update` records are extra targets. A
/// `delete` record and a record with another action add none.
pub fn targets(records: &[Record]) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut added = BTreeSet::new();
    let mut extra = BTreeSet::new();
    for record in records {
        if record.target.is_empty() {
            continue;
        }
        match record.action.as_str() {
            "create" => {
                added.insert(record.target.clone());
            }
            "reuse" | "update" => {
                extra.insert(record.target.clone());
            }
            _ => {}
        }
    }
    (added, extra)
}

/// The entries of a `practices.json` file as `(<pack id>/<practice id>, records)`, in file
/// order. It checks the shape only. The rules of the records are the core's checks at the time
/// of planning, and the approval covers their rendering. `Err` says why the file is not
/// readable.
pub fn read(bytes: &[u8]) -> Result<Vec<(String, Vec<Record>)>, String> {
    if adlc_ticket::json::duplicate_key(bytes).is_some() {
        return Err("it repeats a key in one object".into());
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|e| format!("it is not JSON: {e}"))?;
    if value.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
        return Err(format!("it has no `\"schema\": \"{SCHEMA}\"`"));
    }
    let list = value
        .get("practices")
        .and_then(Value::as_array)
        .ok_or("it has no `practices` list")?;
    let mut out = Vec::new();
    for item in list {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .ok_or("an entry has no `id`")?;
        let records = item
            .get("records")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("practice `{id}` has no `records` list"))?;
        let mut parsed = Vec::new();
        for record in records {
            let text = |key: &str| record.get(key).and_then(Value::as_str).map(str::to_owned);
            let field = |key: &str| {
                text(key).ok_or_else(|| format!("a record of practice `{id}` has no `{key}`"))
            };
            let action = field("action")?;
            let path = text("path");
            let target = match record.get("target") {
                Some(value) => value
                    .as_str()
                    .filter(|target| !target.is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| format!("a record of practice `{id}` has no valid `target`"))?,
                None if matches!(action.as_str(), "create" | "update" | "delete")
                    && path.as_deref().is_some_and(|path| !path.is_empty()) =>
                {
                    String::new()
                }
                None => return Err(format!("a record of practice `{id}` has no `target`")),
            };
            parsed.push(Record {
                id: field("id")?,
                outcome: record
                    .get("outcome")
                    .and_then(Value::as_u64)
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(|| format!("a record of practice `{id}` has no `outcome`"))?,
                action,
                target,
                path,
                expect: text("expect"),
                reason: text("reason"),
            });
        }
        out.push((id.to_owned(), parsed));
    }
    Ok(out)
}
