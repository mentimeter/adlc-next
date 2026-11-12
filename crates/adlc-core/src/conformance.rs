//! JSON Lines for the path-rule conformance checks, without an engine or repository.

use adlc_paths::conformance::{glob_reply, tool_before_reply};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

/// The conformance areas supported by the command line and JSON Lines runner.
pub const AREAS: &[&str] = &["glob", "tool-before"];

/// The next action for a missing or unknown conformance area.
pub fn area_hint() -> String {
    format!(
        "Use {}.",
        AREAS
            .iter()
            .map(|area| format!("`{area}`"))
            .collect::<Vec<_>>()
            .join(" or ")
    )
}

/// The usage error for an unknown conformance area.
pub fn unknown_area(area: &str) -> String {
    format!("`{area}` is not a conformance area. {}", area_hint())
}

/// Answers each non-empty input line in order and flushes each reply.
pub fn run(area: &str, input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    if !AREAS.contains(&area) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            unknown_area(area),
        ));
    }
    let reply = match area {
        "glob" => glob_reply,
        "tool-before" => tool_before_reply,
        _ => unreachable!("every conformance area has a handler"),
    };
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(input) => reply(&input),
            Err(error) => {
                json!({"id": null, "error": format!("Invalid JSON ({error}). Send a JSON object with an `id`.")})
            }
        };
        writeln!(output, "{answer}")?;
        output.flush()?;
    }
    Ok(())
}
