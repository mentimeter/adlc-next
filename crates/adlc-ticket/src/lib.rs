//! Ticket, spec and approval checks, independent of the workflow engine.
pub mod approval;
mod diff;
mod evidence_files;
pub mod json;
pub mod owner_words;
mod pattern;
pub mod plan;
pub mod program;
pub mod schema;
pub mod spec;
pub mod ticket;

pub const TICKET_SCHEMA: &str = include_str!("../schema/adlc.ticket-1.schema.json");

/// Canonical run size, including names recorded by older cores.
pub fn canonical_size(size: &str) -> Option<&'static str> {
    match size {
        "quick" | "small" | "minimal" => Some("quick"),
        "light" | "bounded" => Some("light"),
        "full" | "standard" => Some("full"),
        "deep" => Some("deep"),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub file: &'static str,
    pub line: Option<usize>,
    pub message: String,
    pub next: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    pub expected: String,
    pub actual: String,
}
impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "The ticket changed before the core's rewrite (expected {}, read {}). Restore the core's sealed copy, then call done again.",
            self.expected, self.actual
        )
    }
}
impl std::error::Error for Changed {}

/// Updates only the run-owned ticket fields. Planning prose and decisions stay intact.
/// `last_core_fields` comes from protected run state, never the planner's draft.
/// `None` initializes fields before the core has recorded a baseline.
pub fn set_run_fields(
    path: &std::path::Path,
    signals: &serde_json::Value,
    steps: &[String],
    size: &str,
    behavior: bool,
    last_core_fields: Option<&serde_json::Value>,
    expected_sha256: Option<&str>,
) -> std::io::Result<Option<ticket::Write>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && expected_sha256.is_none() => {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    ticket::check_digest(&bytes, expected_sha256)?;
    ticket::check_json(&bytes)
        .map_err(|p| std::io::Error::other(format!("{} {}", p.message, p.next)))?;
    let mut ticket: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
    if !ticket.is_object() {
        return Err(std::io::Error::other(
            "Fix ticket.json: it must hold an object.",
        ));
    }
    let draft = ticket.clone();
    let reject = |requirement: String| {
        std::io::Error::other(format!(
            "Core rewrite would remove {requirement}. Restore the last core-sealed run fields; keep all scheduled steps, signals and required tests."
        ))
    };
    let next_signals = signals
        .as_array()
        .ok_or_else(|| reject("the signals array".into()))?;
    let baseline = last_core_fields.unwrap_or(&serde_json::Value::Null);
    for signal in baseline["signals"].as_array().into_iter().flatten() {
        if !next_signals.iter().any(|next| next["id"] == signal["id"]) {
            return Err(reject(format!("signal {}", signal["id"])));
        }
    }
    let mut remaining = steps.iter().collect::<Vec<_>>();
    for step in baseline["steps"].as_array().into_iter().flatten() {
        let Some(index) = remaining
            .iter()
            .position(|next| step.as_str() == Some(next.as_str()))
        else {
            return Err(reject(format!("scheduled step {step}")));
        };
        remaining.remove(index);
    }
    if baseline["tests"]["required"] == true && !behavior {
        return Err(reject("tests.required = true".into()));
    }
    let size = canonical_size(size)
        .ok_or_else(|| std::io::Error::other("Use a known run size before updating the ticket."))?;
    ticket["signals"] = signals.clone();
    ticket["steps"] = serde_json::json!(steps);
    ticket["size"] = serde_json::json!(size);
    if let Some(retroactive) = baseline.get("retroactive") {
        ticket["retroactive"] = retroactive.clone();
    } else {
        ticket.as_object_mut().unwrap().remove("retroactive");
        if let Some(issue) = baseline.get("namedIssue") {
            let invalid =
                || std::io::Error::other("Fix /request and /links to be objects in ticket.json.");
            ticket["request"]
                .as_object_mut()
                .ok_or_else(invalid)?
                .insert(
                    "source".into(),
                    serde_json::json!({"kind":"issue", "ref":issue["ref"]}),
                );
            ticket["links"]
                .as_object_mut()
                .ok_or_else(invalid)?
                .insert("issue".into(), issue["url"].clone());
        }
        // The core records the stack parent; a planner's draft cannot set it.
        if let Some(parent) = baseline.get("stackParent") {
            let mut stack = serde_json::json!({"parent": parent});
            // A run on an unmerged parent branch: the branch and its tip (contract §3, "The
            // stack base").
            if let (Some(branch), Some(base)) = (
                baseline["stackBase"]["branch"].as_str(),
                baseline["stackBase"]["tip"].as_str(),
            ) {
                stack["branch"] = serde_json::json!(branch);
                stack["base"] = serde_json::json!(base);
            }
            ticket["links"]
                .as_object_mut()
                .ok_or_else(|| std::io::Error::other("Fix /links to be an object in ticket.json."))?
                .insert("stack".into(), stack);
        }
    }
    // The core records a missing judge once; a planner's draft cannot set or drop it.
    if let Some(judge) = baseline.get("judge") {
        ticket["judge"] = judge.clone();
    } else {
        ticket.as_object_mut().unwrap().remove("judge");
    }
    ticket["tests"] = if behavior {
        serde_json::json!({"required":true,"skipReason":null})
    } else if size == "light" {
        serde_json::json!({"required":false,"skipReason":"light change"})
    } else {
        serde_json::json!({"required":false,"skipReason":"No behavior-change signal"})
    };
    let mut fields = serde_json::json!({"signals":ticket["signals"],"steps":ticket["steps"],"tests":{"required":behavior}});
    if let Some(retroactive) = ticket.get("retroactive") {
        fields["retroactive"] = retroactive.clone();
    }
    if ticket == draft {
        return Ok(Some(
            ticket::Write::unchanged(bytes).with_run_fields(fields),
        ));
    }
    ticket::write_ticket(path, &ticket, &bytes).map(|written| Some(written.with_run_fields(fields)))
}
