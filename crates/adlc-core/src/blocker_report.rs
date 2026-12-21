//! The shape of a blocker report: the `reason` of a `done` that asks the owner after planning
//! (contract §7.2, "Refusals"). The owner must be able to act on it, so it names a command or a
//! decision and uses plain words.

/// What a blocker report holds, in order. The builder briefs and the refusal both say it.
pub(crate) const PARTS: &str = "Write the blocker report for the owner in plain words, in this order: what stopped the run, in one sentence; what you tried; one command for the owner in a ```bash block, with the folder to run it in, or a line that starts with `Decide:` and names the choice; what the command changes and how to undo it; and which reply to send next, `retry` or `stop`. Then call done again.";

/// Whether a line opens or closes a code fence, and its info string.
fn fence(line: &str) -> Option<&str> {
    let line = line.trim_start();
    ["```", "~~~"]
        .into_iter()
        .find(|mark| line.starts_with(mark))
        .map(|mark| line.trim_start_matches(&mark[..1]).trim())
}

/// Whether `report` has a `bash` or `sh` code block with a nonblank line.
fn has_command(report: &str) -> bool {
    let mut open: Option<bool> = None;
    for line in report.lines() {
        match (open, fence(line)) {
            (None, Some(info)) => {
                let lang = info.split_whitespace().next().unwrap_or("");
                open = Some(matches!(lang, "bash" | "sh" | "shell"));
            }
            (Some(_), Some(_)) => open = None,
            (Some(true), None) if !line.trim().is_empty() => return true,
            _ => {}
        }
    }
    false
}

/// Whether `report` has a line that starts with `Decide:`, after an optional list marker.
fn has_decision(report: &str) -> bool {
    report.lines().any(|line| {
        let line = line.trim_start().trim_start_matches(['-', '*', ' ']);
        line.get(..7)
            .is_some_and(|start| start.eq_ignore_ascii_case("decide:"))
    })
}

/// Refuse a report that the owner cannot act on: one with no command and no decision, or one
/// that uses the internal words of [`adlc_ticket::owner_words`] outside code. Returns the
/// refusal's message and next action.
pub(crate) fn check(report: &str) -> Result<(), (String, String)> {
    if !has_command(report) && !has_decision(report) {
        return Err((
            "The blocker report names no command and no decision for the owner.".into(),
            PARTS.into(),
        ));
    }
    let hints = adlc_ticket::owner_words::hints([report]);
    if !hints.is_empty() {
        let words: Vec<String> = hints.iter().map(|(word, _)| format!("`{word}`")).collect();
        let pairs: Vec<String> = hints
            .iter()
            .map(|(word, phrase)| format!("for `{word}` say {phrase}"))
            .collect();
        return Err((
            format!(
                "The blocker report uses adlc-next's internal words: {}.",
                words.join(", ")
            ),
            format!(
                "Use plain words: {}. Put a name from the code or the product in backticks. Then call done again.",
                pairs.join("; ")
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    /// The blocker-report vectors (contract §7.2, "Refusals").
    #[test]
    fn blocker_report_vectors() {
        let text = include_str!("../../../conformance/vectors/run-state/blocker-report.jsonl");
        for line in text.lines() {
            let v: Value = serde_json::from_str(line).unwrap();
            let id = v["id"].as_str().unwrap();
            let expect = &v["expect"];
            let result = super::check(v["reason"].as_str().unwrap());
            assert_eq!(result.is_ok(), expect["accepted"], "{id}: {result:?}");
            let (message, next) = result.err().unwrap_or_default();
            for (key, text) in [("messageIncludes", &message), ("nextIncludes", &next)] {
                for part in expect[key].as_array().into_iter().flatten() {
                    let part = part.as_str().unwrap();
                    assert!(text.contains(part), "{id}: {part}\n{text}");
                }
            }
        }
    }
}
