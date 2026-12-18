use crate::{Problem, schema};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{io, path::Path};

#[derive(Debug, Clone)]
pub struct Decision {
    pub id: String,
    pub question: String,
    pub answer: String,
    pub by: String,
    pub spec_section: Option<String>,
    pub no_change: bool,
    /// The named section already stated the answer before it was given.
    pub confirms: bool,
}

/// How an answer was acted on. `stats` counts these apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The answer changed the named spec section.
    Changed,
    /// The named spec section already stated the answer.
    Confirmed,
    /// The answer changed nothing.
    NoChange,
    /// The planner has not linked the answer yet.
    Unlinked,
}

impl Decision {
    pub fn outcome(&self) -> Outcome {
        match (&self.spec_section, self.confirms, self.no_change) {
            (Some(_), true, false) => Outcome::Confirmed,
            (Some(_), false, false) => Outcome::Changed,
            (None, false, true) => Outcome::NoChange,
            _ => Outcome::Unlinked,
        }
    }
}

/// Digests captured by the writer, not reconstructed from a later disk read.
#[derive(Debug, Clone)]
pub struct Write {
    previous_sha256: String,
    sha256: String,
    bytes: Vec<u8>,
    run_fields: Option<Value>,
}
impl Write {
    pub(crate) fn unchanged(bytes: Vec<u8>) -> Self {
        let sha256 = adlc_evidence::lower_hex(&Sha256::digest(&bytes));
        Self {
            previous_sha256: sha256.clone(),
            sha256,
            bytes,
            run_fields: None,
        }
    }

    pub fn previous_sha256(&self) -> &str {
        &self.previous_sha256
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn run_fields(&self) -> Option<&Value> {
        self.run_fields.as_ref()
    }
    pub(crate) fn with_run_fields(mut self, fields: Value) -> Self {
        self.run_fields = Some(fields);
        self
    }
}

fn problem(message: String) -> Problem {
    Problem {
        file: "ticket.json",
        line: None,
        message,
        next: "Fix ticket.json against adlc.ticket/1, then call done.".into(),
    }
}

/// What the agent does when the planner wrote no plan file, for example when its dispatch
/// ended without a report.
pub const MISSING_PLAN_FILE_NEXT: &str = "The planner did not write it. If its dispatch ended without a report, call next to see the planner dispatch, dispatch the planner again with that brief, then call done.";

pub fn load(path: &Path, run: &str) -> Result<Value, Vec<Problem>> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            vec![Problem {
                file: "ticket.json",
                line: None,
                message: "ticket.json is missing.".into(),
                next: MISSING_PLAN_FILE_NEXT.into(),
            }]
        } else {
            vec![problem(format!("Cannot read ticket.json: {e}."))]
        }
    })?;
    from_bytes(text.as_bytes(), run)
}

/// Validates ticket data without opening a file from an untrusted tree.
pub fn from_bytes(bytes: &[u8], run: &str) -> Result<Value, Vec<Problem>> {
    check_json(bytes).map_err(|p| vec![p])?;
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|e| vec![problem(format!("Invalid ticket.json: {e}."))])?;
    let mut problems: Vec<_> = schema::ticket()
        .validate(&value)
        .into_iter()
        .map(|v| problem(format!("{}: {}", v.pointer, v.message)))
        .collect();
    if value["id"].as_str() != Some(run) {
        problems.push(problem(format!("/id: must equal run {run}.")));
    }
    if problems.is_empty() {
        Ok(value)
    } else {
        Err(problems)
    }
}

/// Refuses duplicate object keys at any depth before ticket bytes are accepted.
pub fn check_json(bytes: &[u8]) -> Result<(), Problem> {
    crate::json::check(bytes)
}

pub fn decisions(ticket: &Value) -> Vec<Decision> {
    ticket["decisions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| Decision {
            id: v["id"].as_str().unwrap_or_default().into(),
            question: v["question"].as_str().unwrap_or_default().into(),
            answer: v["answer"].as_str().unwrap_or_default().into(),
            by: v["by"].as_str().unwrap_or_default().into(),
            spec_section: v["specSection"].as_str().map(String::from),
            no_change: v["noChange"] == true,
            confirms: v["confirms"] == true,
        })
        .collect()
}

pub fn record_answer(
    path: &Path,
    id: &str,
    question: &str,
    answer: &str,
    expected_sha256: Option<&str>,
) -> io::Result<Option<Write>> {
    record_answer_from(path, id, question, answer, "owner", false, expected_sha256)
}

/// Records provenance, or replaces an away answer before personal approval.
pub fn record_answer_from(
    path: &Path,
    id: &str,
    question: &str,
    answer: &str,
    by: &str,
    replace: bool,
    expected_sha256: Option<&str>,
) -> io::Result<Option<Write>> {
    let decision =
        json!({"id":id, "question":question, "answer":answer, "by":by, "specSection":null});
    write_decision(path, decision, replace, expected_sha256)
}

/// Records an owner answer that the named section above the `---` line already states, as a
/// confirmed link (contract §3, `decisions`). Like [`record_answer`], it keeps an existing decision.
pub fn record_confirmed_answer(
    path: &Path,
    id: &str,
    question: &str,
    answer: &str,
    section: &str,
    expected_sha256: Option<&str>,
) -> io::Result<Option<Write>> {
    let decision = json!({"id":id, "question":question, "answer":answer, "by":"owner",
        "specSection":section, "confirms":true});
    write_decision(path, decision, false, expected_sha256)
}

fn write_decision(
    path: &Path,
    decision: Value,
    replace: bool,
    expected_sha256: Option<&str>,
) -> io::Result<Option<Write>> {
    let id = decision["id"].clone();
    let previous = std::fs::read(path)?;
    check_digest(&previous, expected_sha256)?;
    check_json(&previous).map_err(|p| io::Error::other(format!("{} {}", p.message, p.next)))?;
    let mut value: Value = serde_json::from_slice(&previous).map_err(io::Error::other)?;
    let decisions = value["decisions"]
        .as_array_mut()
        .ok_or_else(|| io::Error::other("Fix /decisions to be an array in ticket.json."))?;
    if decisions.iter().any(|v| v["id"] == id) && !replace {
        return Ok(None);
    }
    if let Some(existing) = decisions.iter_mut().find(|v| v["id"] == id) {
        *existing = decision;
    } else {
        decisions.push(decision);
    }
    write_ticket(path, &value, &previous).map(Some)
}

/// Records the core's reserved intent decision before the planner's first ticket is checked.
/// `by` names the source of the answer.
pub fn record_intent_answer_from(
    path: &Path,
    question: &str,
    answer: &str,
    by: &str,
    expected_sha256: Option<&str>,
) -> io::Result<Write> {
    let previous = std::fs::read(path)?;
    check_digest(&previous, expected_sha256)?;
    check_json(&previous).map_err(|p| io::Error::other(format!("{} {}", p.message, p.next)))?;
    let mut value: Value = serde_json::from_slice(&previous).map_err(io::Error::other)?;
    let decisions = value["decisions"]
        .as_array_mut()
        .ok_or_else(|| io::Error::other("Fix /decisions to be an array in ticket.json."))?;
    let decision =
        json!({"id":"D1","question":question,"answer":answer,"by":by,"specSection":"Intent"});
    if let Some(existing) = decisions.iter_mut().find(|d| d["id"] == "D1") {
        *existing = decision;
    } else {
        decisions.insert(0, decision);
    }
    write_ticket(path, &value, &previous)
}

pub(crate) fn check_digest(bytes: &[u8], expected: Option<&str>) -> io::Result<()> {
    if let Some(expected) = expected {
        let actual = adlc_evidence::lower_hex(&Sha256::digest(bytes));
        if expected != actual {
            return Err(io::Error::other(crate::Changed {
                expected: expected.into(),
                actual,
            }));
        }
    }
    Ok(())
}

/// The top-level keys of a ticket in written order: what a reader looks for first comes first,
/// and the long, growing `decisions` list comes last. Other keys go before `retroactive`, by name.
pub const KEY_ORDER: &[&str] = &[
    "schema",
    "title",
    "size",
    "scope",
    "id",
    "request",
    "links",
    "signals",
    "judge",
    "retractions",
    "steps",
    "tests",
    "retroactive",
    "decisions",
];

/// A ticket as JSON text with its top-level keys in [`KEY_ORDER`]. `pretty` indents by two
/// spaces, as `serde_json::to_string_pretty` does; otherwise the text is compact.
pub fn text(ticket: &Value, pretty: bool) -> String {
    let Some(object) = ticket.as_object() else {
        return if pretty {
            serde_json::to_string_pretty(ticket).expect("a JSON value serializes")
        } else {
            ticket.to_string()
        };
    };
    let mut entries: Vec<_> = object.iter().collect();
    entries.sort_by(|(a, _), (b, _)| rank(a).cmp(&rank(b)));
    let entries = entries.into_iter().map(|(key, value)| {
        let key = Value::from(key.as_str()).to_string();
        if pretty {
            let value = serde_json::to_string_pretty(value).expect("a JSON value serializes");
            format!("  {key}: {}", value.replace('\n', "\n  "))
        } else {
            format!("{key}:{value}")
        }
    });
    let entries: Vec<String> = entries.collect();
    match (pretty, entries.is_empty()) {
        (_, true) => "{}".into(),
        (true, false) => format!("{{\n{}\n}}", entries.join(",\n")),
        (false, false) => format!("{{{}}}", entries.join(",")),
    }
}

/// Where `key` goes in [`KEY_ORDER`]. An unknown key goes before `retroactive`, by name.
fn rank(key: &str) -> (usize, &str) {
    let tail = KEY_ORDER.len() - 2;
    match KEY_ORDER.iter().position(|known| *known == key) {
        Some(index) if index < tail => (index, ""),
        Some(index) => (index + 1, ""),
        None => (tail, key),
    }
}

pub(crate) fn write_ticket(path: &Path, value: &Value, previous: &[u8]) -> io::Result<Write> {
    let previous_sha256 = adlc_evidence::lower_hex(&Sha256::digest(previous));
    let bytes = write_text(path, text(value, true))?;
    let sha256 = adlc_evidence::lower_hex(&Sha256::digest(&bytes));
    Ok(Write {
        previous_sha256,
        sha256,
        bytes,
        run_fields: None,
    })
}

pub(crate) fn write_json(path: &Path, value: &Value) -> io::Result<()> {
    write_json_bytes(path, value).map(|_| ())
}
fn write_json_bytes(path: &Path, value: &Value) -> io::Result<Vec<u8>> {
    write_text(
        path,
        serde_json::to_string_pretty(value).map_err(io::Error::other)?,
    )
}
fn write_text(path: &Path, mut text: String) -> io::Result<Vec<u8>> {
    text.push('\n');
    let bytes = text.into_bytes();
    // Same-directory rename leaves readers with a complete old or new document.
    adlc_evidence::write_atomic(path, &bytes)?;
    Ok(bytes)
}
