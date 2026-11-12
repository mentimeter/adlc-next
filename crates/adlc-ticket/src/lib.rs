//! Ticket, spec and approval checks, independent of the workflow engine.
pub mod approval;
mod diff;
mod pattern;
pub mod plan;
pub mod program;
pub mod schema;
pub mod spec;
pub mod ticket;

pub const TICKET_SCHEMA: &str = include_str!("../schema/adlc.ticket-1.schema.json");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub file: &'static str,
    pub line: Option<usize>,
    pub message: String,
    pub next: String,
}
/// Updates only the run-owned ticket fields. Planning prose and decisions stay intact.
pub fn set_run_fields(
    path: &std::path::Path,
    signals: &serde_json::Value,
    steps: &[String],
    size: &str,
    behavior: bool,
) -> std::io::Result<()> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut ticket: serde_json::Value =
        serde_json::from_str(&text).map_err(std::io::Error::other)?;
    if !ticket.is_object() {
        return Err(std::io::Error::other(
            "Fix ticket.json: it must hold an object.",
        ));
    }
    ticket["signals"] = signals.clone();
    ticket["steps"] = serde_json::json!(steps);
    ticket["size"] = serde_json::json!(size);
    ticket["tests"] = if behavior {
        serde_json::json!({"required":true,"skipReason":null})
    } else {
        serde_json::json!({"required":false,"skipReason":"No behavior-change signal"})
    };
    let temp = path.with_extension("json.signals.tmp");
    std::fs::write(
        &temp,
        format!("{}\n", serde_json::to_string_pretty(&ticket)?),
    )?;
    std::fs::rename(temp, path)
}
