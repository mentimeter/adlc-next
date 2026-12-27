//! Human-readable views of core replies. JSON transport and exit codes stay with the caller.
//!
//! `format` returns `None` for an unsupported or malformed reply. The caller should
//! then print the original JSON. Style inputs are explicit, so rendering is pure.
use crate::dashboard::width;
use serde_json::Value;

pub use crate::dashboard::render::Style;

/// Format a status, stop or why reply. The CLI uses refusal formatting only
/// for those verbs; agent verbs keep JSON. Never use this for the JSON protocol.
/// The returned text ends in a newline.
pub fn format(verb: &str, reply: &Value, style: Style) -> Option<String> {
    let object = reply.as_object()?;
    if !reply.get("ok")?.as_bool()? {
        return refusal(reply, style);
    }
    match verb {
        "status" => {
            reply.get("run")?.as_str()?;
            reply.get("status")?.as_str()?;
        }
        "stop" => {
            reply.get("run")?.as_str()?;
            reply.get("status")?.as_str()?;
            reply.get("notice")?.as_str()?;
        }
        "why" => {
            if !["step", "signal", "reviewer"]
                .iter()
                .any(|key| reply.get(key).and_then(Value::as_str).is_some())
            {
                return None;
            }
        }
        _ => return None,
    }

    let mut out = String::new();
    if verb == "status" {
        out.push_str(&width::clean(&status_note(reply).chat()));
        out.push('\n');
    }
    if verb == "why" {
        out.push_str(&width::clean(&why_note(reply).chat()));
        out.push('\n');
    }
    let preferred: &[&str] = match verb {
        "status" => &[
            "run",
            "handle",
            "folder",
            "status",
            "step",
            "stepPhase",
            "waitingFor",
            "session",
            "stopped",
            "timing",
        ],
        "stop" => &["run", "status", "step", "sessions", "notice"],
        _ => &[
            "step",
            "why",
            "signals",
            "signal",
            "present",
            "from",
            "reason",
            "steps",
            "reviewers",
            "reviewer",
            "state",
            "reasons",
        ],
    };
    for key in preferred {
        if let Some(value) = object.get(*key) {
            if verb == "stop" && *key == "notice" {
                notice(&mut out, value.as_str().unwrap_or_default(), style);
            } else if *key == "stepPhase" {
                // The person reads the phase as the session title shows it.
                if let Some(label) = value["label"].as_str() {
                    line(&mut out, 0, key, &width::clean(label), style);
                }
            } else {
                field(&mut out, key, value, 0, style);
            }
        }
    }
    // New and optional fields stay visible rather than silently disappearing. A person reads
    // the phase, not the step position: its total can grow until the plan is approved.
    for (key, value) in object {
        if key != "ok"
            && !(verb == "status" && key == "position")
            && !preferred.contains(&key.as_str())
        {
            field(&mut out, key, value, 0, style);
        }
    }
    Some(out)
}

/// Format the structured fields of the person-only stop confirmation.
/// The request is a preview; the other fields are never shortened.
pub fn stop_summary(
    run: &str,
    branch: &str,
    request: &str,
    step: &str,
    waiting: &str,
    style: Style,
) -> String {
    let mut out = String::new();
    for (label, value) in [
        ("Run", run),
        ("Branch", branch),
        ("Step", step),
        ("Waiting for", waiting),
    ] {
        line(&mut out, 0, label, &width::clean(value), style);
    }
    let request = width::clean(request);
    let mark = if style.emoji { '…' } else { '~' };
    let request = width::cut_end_with(&request, 80, mark);
    line(&mut out, 0, "Request", &request, style);
    out
}

/// The short owner note of a status reply, rendered by the same owner-note renderer.
fn status_note(reply: &Value) -> crate::owner_message::OwnerNote {
    let status = reply["status"].as_str().unwrap_or("open");
    let waiting = reply["waitingFor"].as_str().unwrap_or_default();
    let note = match (status, waiting) {
        ("stopped", _) => crate::owner_message::OwnerNote::new("ADLC stopped the run.")
            .line("Your commits and the run folder stay on the branch.")
            .line("Nothing was removed."),
        ("finished", _) => crate::owner_message::OwnerNote::new("ADLC finished the run.")
            .line("The change passed its checks and its pull request is open.")
            .line("Nothing is needed from you."),
        (_, "owner") => crate::owner_message::OwnerNote::new("ADLC is waiting for you.")
            .line("The run is open and needs your reply.")
            .line(crate::owner_message::safe_line()),
        _ => crate::owner_message::OwnerNote::new("The run is open.")
            .line("ADLC is working on the change.")
            .line("Nothing is needed from you."),
    };
    note.finish("human_output.status")
}

/// The short owner note of a why reply, rendered by the same owner-note renderer.
fn why_note(reply: &Value) -> crate::owner_message::OwnerNote {
    let present = reply["present"].as_bool().unwrap_or(false);
    let line = if reply.get("signal").is_some() {
        if present {
            "The signal is present in this run."
        } else {
            "The signal is not present in this run."
        }
    } else {
        "The reason for this run's checks is below."
    };
    crate::owner_message::OwnerNote::new("ADLC explains this run's checks.")
        .line(line)
        .line("Nothing is needed from you.")
        .finish("human_output.why")
}

fn refusal(reply: &Value, style: Style) -> Option<String> {
    let obj = reply.get("refusal")?.as_object()?;
    let message = width::clean(obj.get("message")?.as_str()?);
    let next = width::clean(obj.get("next")?.as_str()?);
    let code = width::clean(obj.get("code")?.as_str()?);
    let symbol = if style.emoji { "✗" } else { "x" };
    let mut out = format!("{} {}\n", paint(symbol, "31", style.color), message);
    line(&mut out, 0, "Next", &next, style);
    line(&mut out, 0, "Code", &code, style);
    for (key, value) in obj {
        if !["message", "next", "code"].contains(&key.as_str()) {
            field(&mut out, key, value, 0, style);
        }
    }
    if let Some(root) = reply.as_object() {
        for (key, value) in root {
            if key != "ok" && key != "refusal" {
                field(&mut out, key, value, 0, style);
            }
        }
    }
    Some(out)
}

fn notice(out: &mut String, text: &str, style: Style) {
    out.push('\n');
    out.push_str(&paint("What next", "1", style.bold));
    out.push('\n');
    let cleaned = width::clean(text);
    let bullet = if style.emoji { "•" } else { "-" };
    if crate::owner_message::split_rendered(&cleaned).is_some() {
        for line in cleaned.lines() {
            let line = line.trim();
            if !line.is_empty() {
                out.push_str(&format!("  {bullet} {line}\n"));
            }
        }
        return;
    }
    // ADLC writes sentences separated by a period and a space. Keep each
    // sentence verbatim, including paths and the conditional certificate warning.
    for sentence in cleaned.split_inclusive(". ") {
        let sentence = sentence.trim();
        if !sentence.is_empty() {
            out.push_str(&format!("  {bullet} {sentence}\n"));
        }
    }
}

fn field(out: &mut String, name: &str, value: &Value, indent: usize, style: Style) {
    match value {
        Value::Object(map) if !map.is_empty() => {
            line(out, indent, name, "", style);
            for (key, value) in map {
                field(out, key, value, indent + 2, style);
            }
        }
        Value::Array(items) if !items.is_empty() => {
            line(out, indent, name, "", style);
            for item in items {
                field(out, "-", item, indent + 2, style);
            }
        }
        _ => {
            let text = match value {
                Value::Null => "unknown".to_owned(),
                Value::String(text) => width::clean(text),
                Value::Array(_) | Value::Object(_) => "none".to_owned(),
                _ => value.to_string(),
            };
            let text = if name == "status" || name == "state" {
                let color = match text.as_str() {
                    "stopped" | "not-chosen" => "33",
                    "finished" | "chosen" => "32",
                    _ => "36",
                };
                paint(&text, color, style.color)
            } else {
                text
            };
            line(out, indent, name, &text, style);
        }
    }
}

fn line(out: &mut String, indent: usize, label: &str, value: &str, style: Style) {
    let label = match label {
        "run" => "Run",
        "folder" => "Run folder",
        "handle" => "Handle",
        "status" => "Status",
        "step" => "Step",
        "stepPhase" => "Phase",
        "waitingFor" => "Waiting for",
        "session" => "Session",
        "sessions" => "Sessions no longer guarded by this run",
        "stopped" => "Stop details",
        "timing" => "Timing",
        "wallMs" => "Wall time (ms)",
        "adlcMs" | "coreMs" => "Core time (ms)",
        "machineWaitMs" => "Machine lock wait (ms)",
        "startAdlcMs" | "startCoreMs" => "Start core time (ms)",
        "done" => "Done calls",
        "refused" => "Refused calls",
        "causes" => "Causes",
        "commands" => "Commands",
        "why" => "Why",
        "signals" => "Signals",
        "signal" => "Signal",
        "present" => "Present",
        "from" => "From",
        "reason" => "Reason",
        "steps" => "Steps",
        "reviewers" => "Reviewers",
        "reviewer" => "Reviewer",
        "state" => "State",
        "reasons" => "Reasons",
        _ => label,
    };
    let label = width::clean(label);
    let label = paint(&label, "1", style.bold);
    out.push_str(&" ".repeat(indent));
    out.push_str(&label);
    out.push(':');
    if !value.is_empty() {
        out.push(' ');
        out.push_str(value);
    }
    out.push('\n');
}

fn paint(text: &str, code: &str, enabled: bool) -> String {
    if enabled && !text.is_empty() {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plain() -> Style {
        Style::detect(false, true, false, Some("xterm"), Some("en_US.UTF-8"))
    }

    #[test]
    fn status_keeps_stopped_context_and_nested_details() {
        let reply = json!({"ok":true,"run":"T-example","status":"stopped","step":null,
            "stepPhase":{"number":1,"name":"Plan","label":"P1 Plan"},
            "position":[1,9],"waitingFor":"owner","session":"session-1",
            "stopped":{"by":"owner","moment":"plan","reason":"Owner stopped"},
            "timing":{"plan":{"wallMs":1860000,"adlcMs":8700,"done":2,"refused":2,
                "causes":{"plan-rules":2},"commands":{}}},
            "notice":"Extra notice", "usage":null});
        let output = format("status", &reply, plain()).unwrap();
        for text in [
            "T-example",
            "Phase: P1 Plan",
            "stopped",
            "plan",
            "owner",
            "session-1",
            "1860000",
            "8700",
            "plan-rules",
            "Extra notice",
            "unknown",
        ] {
            assert!(output.contains(text), "missing {text}: {output}");
        }
        assert!(!output.contains("Position"), "{output}");
    }

    #[test]
    fn stop_notice_is_split_without_losing_any_sentence_or_sessions() {
        let notice = "Stopping keeps the folder `.adlc/changes/T-example/`. It removes nothing and certifies nothing. Remove it in a commit. A certificate check fails until certified.";
        let reply = json!({"ok":true,"run":"T-example","status":"stopped","step":"plan","sessions":["root","child"],"notice":notice});
        let output = format("stop", &reply, plain()).unwrap();
        assert!(output.contains("What next"));
        for sentence in [
            "Stopping keeps the folder `.adlc/changes/T-example/`.",
            "It removes nothing and certifies nothing.",
            "Remove it in a commit.",
            "A certificate check fails until certified.",
            "root",
            "child",
        ] {
            assert!(output.contains(sentence), "{output}");
        }
        assert!(
            output
                .lines()
                .filter(|line| line.trim_start().starts_with('•'))
                .count()
                >= 4
        );
    }

    #[test]
    fn refusal_keeps_message_action_and_code_and_scrubs_untrusted_text() {
        let reply = json!({"ok":false,"refusal":{"code":"bad","message":"Wrong\u{1b}[31m\ntext", "next":"Try\u{202e} again"}});
        let output = format("status", &reply, plain()).unwrap();
        assert!(output.contains("✗ Wrong"));
        assert!(output.contains("Next: Try"));
        assert!(output.contains("bad"));
        assert!(!output.contains('\u{1b}'));
        assert!(!output.contains('\u{202e}'));
    }

    #[test]
    fn style_respects_terminal_environment_and_ascii_fallback() {
        let reply = json!({"ok":false,"refusal":{"code":"bad","message":"No.","next":"Retry."}});
        let dumb = Style::detect(true, false, false, Some("dumb"), Some("en_US.UTF-8"));
        let output = format("why", &reply, dumb).unwrap();
        assert!(output.starts_with("x "));
        assert!(!output.contains('\u{1b}'));
        // NO_COLOR keeps the ASCII symbol unpainted so the text match is exact.
        let ascii = Style::detect(true, true, false, Some("xterm"), Some("C"));
        assert!(format("why", &reply, ascii).unwrap().contains("x No."));
        let no_color = Style::detect(true, true, false, Some("xterm"), Some("en_US.UTF-8"));
        assert!(!no_color.color);
        let pipe = Style::detect(false, false, false, Some("xterm"), Some("en_US.UTF-8"));
        assert!(!format("why", &reply, pipe).unwrap().contains('\u{1b}'));
    }

    #[test]
    fn confirmation_truncates_only_request_and_scrubs_controls() {
        let request = format!("{}\u{1b}[2J", "a".repeat(200));
        let output = stop_summary("T-example", "topic", &request, "plan", "owner", plain());
        assert!(output.contains("T-example"));
        assert!(output.contains("topic"));
        assert!(output.contains("plan"));
        assert!(output.contains("owner"));
        assert!(output.contains("…"));
        assert!(!output.contains(&request));
        assert!(!output.contains('\u{1b}'));
    }

    #[test]
    fn every_status_note_fits_the_owner_note_shape() {
        for reply in [
            json!({"ok":true,"status":"open","waitingFor":"agent"}),
            json!({"ok":true,"status":"open","waitingFor":"owner"}),
            json!({"ok":true,"status":"finished","waitingFor":"agent"}),
            json!({"ok":true,"status":"stopped","waitingFor":"agent"}),
        ] {
            let note = status_note(&reply);
            assert!(note.is_valid(), "{reply}: {:?}", note.validate());
            assert!(crate::owner_message::validate_rendered(&note.render()).is_empty());
        }
    }

    #[test]
    fn a_why_note_fits_the_owner_note_shape() {
        for reply in [
            json!({"ok":true,"step":"build","why":"Checks ran."}),
            json!({"ok":true,"signal":"behavior-change","present":true,"why":"Why."}),
            json!({"ok":true,"signal":"behavior-change","present":false,"why":"Why."}),
        ] {
            let note = why_note(&reply);
            assert!(note.is_valid(), "{reply}: {:?}", note.validate());
        }
    }

    #[test]
    fn malformed_or_unknown_replies_are_not_silently_reinterpreted() {
        assert!(format("why", &json!({"ok":true,"something":"else"}), plain()).is_none());
        assert!(format("status", &json!({"ok":true}), plain()).is_none());
        assert!(
            format(
                "stop",
                &json!({"ok":false,"refusal":{"message":"No"}}),
                plain()
            )
            .is_none()
        );
        assert!(format("next", &json!({"ok":true,"step":"plan"}), plain()).is_none());
    }
}
