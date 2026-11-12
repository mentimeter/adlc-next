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
) -> std::io::Result<Option<ticket::Write>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut ticket: serde_json::Value =
        serde_json::from_str(&text).map_err(std::io::Error::other)?;
    if !ticket.is_object() {
        return Err(std::io::Error::other(
            "Fix ticket.json: it must hold an object.",
        ));
    }
    let reject = |requirement: String| {
        std::io::Error::other(format!(
            "Core rewrite would remove {requirement}. Restore ticket.json and keep all scheduled steps, signals and required tests; restart the run to remove a requirement."
        ))
    };
    let next_signals = signals
        .as_array()
        .ok_or_else(|| reject("the signals array".into()))?;
    for signal in ticket["signals"].as_array().into_iter().flatten() {
        if !next_signals.iter().any(|next| next["id"] == signal["id"]) {
            return Err(reject(format!("signal {}", signal["id"])));
        }
    }
    let mut remaining = steps.iter().collect::<Vec<_>>();
    for step in ticket["steps"].as_array().into_iter().flatten() {
        let Some(index) = remaining
            .iter()
            .position(|next| step.as_str() == Some(next.as_str()))
        else {
            return Err(reject(format!("scheduled step {step}")));
        };
        remaining.remove(index);
    }
    if ticket["tests"]["required"] == true && !behavior {
        return Err(reject("tests.required = true".into()));
    }
    ticket["signals"] = signals.clone();
    ticket["steps"] = serde_json::json!(steps);
    ticket["size"] = serde_json::json!(size);
    ticket["tests"] = if behavior {
        serde_json::json!({"required":true,"skipReason":null})
    } else {
        serde_json::json!({"required":false,"skipReason":"No behavior-change signal"})
    };
    ticket::write_ticket(path, &ticket, &text).map(Some)
}
