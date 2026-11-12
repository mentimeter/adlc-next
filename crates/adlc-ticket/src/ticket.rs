use crate::{Problem, schema};
use serde_json::{Value, json};
use std::{io, path::Path};

#[derive(Debug, Clone)]
pub struct Decision {
    pub id: String,
    pub question: String,
    pub answer: String,
    pub by: String,
    pub spec_section: Option<String>,
    pub no_change: bool,
}

fn problem(message: String) -> Problem {
    Problem {
        file: "ticket.json",
        line: None,
        message,
        next: "Fix ticket.json against adlc.ticket/1, then call done.".into(),
    }
}

pub fn load(path: &Path, run: &str) -> Result<Value, Vec<Problem>> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| vec![problem(format!("Cannot read ticket.json: {e}."))])?;
    from_bytes(text.as_bytes(), run)
}

/// Validates ticket data without opening a file from an untrusted tree.
pub fn from_bytes(bytes: &[u8], run: &str) -> Result<Value, Vec<Problem>> {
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
        })
        .collect()
}

pub fn record_answer(path: &Path, id: &str, question: &str, answer: &str) -> io::Result<bool> {
    let mut value: Value =
        serde_json::from_str(&std::fs::read_to_string(path)?).map_err(io::Error::other)?;
    let decisions = value["decisions"]
        .as_array_mut()
        .ok_or_else(|| io::Error::other("Fix /decisions to be an array in ticket.json."))?;
    if decisions.iter().any(|v| v["id"] == id) {
        return Ok(false);
    }
    decisions.push(
        json!({"id":id, "question":question, "answer":answer, "by":"owner", "specSection":null}),
    );
    write_json(path, &value)?;
    Ok(true)
}

pub(crate) fn write_json(path: &Path, value: &Value) -> io::Result<()> {
    let mut text = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
    text.push('\n');
    // Same-directory rename leaves readers with a complete old or new document.
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, path)
}
