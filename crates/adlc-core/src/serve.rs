//! `adlc-next serve`: JSON Lines in, one final reply per request line out.

use crate::engine::{Engine, ReplyBudget};
use crate::refusal::Refusal;
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

/// Reads requests until the end of `input` and writes each reply, with the
/// request's `id`, to `out`. A line that is not JSON gets a refusal with a
/// null `id`, and serving goes on. Blank lines are skipped.
pub fn serve(engine: &Engine, mut input: impl BufRead, mut out: impl Write) -> io::Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&line);
        if text.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&text) {
            Ok(request) => {
                let id = request.get("id").cloned().unwrap_or(Value::Null);
                let mut written = Ok(());
                let reply = engine.handle_with_budget(&request, &mut |budget| {
                    if written.is_ok() && request["replyBudget"] == true {
                        let frame = match budget {
                            ReplyBudget::Work(limit) => json!({"id": id, "replyTimeoutMs": limit.as_millis()}),
                            ReplyBudget::Publication(limit) => json!({"id": id, "replyTimeoutMs": limit.as_millis(), "phase": "publication"}),
                        };
                        written = writeln!(out, "{frame}").and_then(|()| out.flush());
                    }
                });
                written?;
                with_id(reply, id)
            }
            Err(e) => with_id(
                Refusal::new(
                    "bad-json",
                    format!("The line is not valid JSON: {e}."),
                    "Send one JSON object per line, like {\"id\": \"1\", \"session\": \"s\", \"op\": \"next\"}.",
                )
                .to_json(),
                Value::Null,
            ),
        };
        // Compact JSON has no raw newline, so a reply is always one line.
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
}

fn with_id(mut reply: Value, id: Value) -> Value {
    reply["id"] = id;
    reply
}
