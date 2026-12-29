//! The shape of a blocker report: the `reason` of a `done` that asks the owner after planning
//! (contract §7.2, "Refusals"). The owner must be able to act on it, so it names a command or a
//! decision and uses plain words.

/// What a blocker report holds, in order. The builder briefs and the refusal both say it.
pub(crate) const PARTS: &str = "Report a blocker only when the owner must run a command or make a decision; when the work is done, call done without `reason`, and adlc-next runs the checks. Write the blocker report for the owner in plain words, in this order: what stopped the run, in one sentence of at most 50 words; what you tried; one command for the owner in a ```bash block, with the folder to run it in, or a line that starts with `Decide:` and names the choice; what the command changes and how to undo it; and which reply to send next, `retry` or `stop`. Then call done again.";

/// The headline of the blocker question, in the owner note.
pub(crate) const HEADLINE: &str = "ADLC needs your decision: the agent is blocked.";
/// The lead of the blocker line in the chat part of the blocker question.
pub(crate) const LINE_LEAD: &str = "The agent found a blocker: ";
/// The most words of the report that the blocker line shows after the lead.
pub(crate) const SENTENCE_WORDS_MAX: usize = 50;

/// The part of the report's first sentence that the blocker chat line shows, without its final
/// full stop. It keeps the part before a colon when at least three words come before it, so
/// "X: why" shows only X. `None` when the report has no prose.
pub(crate) fn shown_sentence(report: &str) -> Option<String> {
    let first = report
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("```") && !line.starts_with("~~~"))?
        .replace('`', "");
    let sentence = first
        .split_once(". ")
        .map_or(first.as_str(), |(head, _)| head);
    let clause = match sentence.split_once(": ") {
        Some((head, _)) if head.split_whitespace().count() >= 3 => head,
        Some((_, tail)) => tail,
        None => sentence,
    };
    let clause = clause.trim().trim_end_matches(['.', ':', ';', ',']).trim();
    (!clause.is_empty()).then(|| clause.to_owned())
}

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

/// The first command in `report`'s `bash`, `sh` or `shell` code block, when it has one.
pub(crate) fn command(report: &str) -> Option<String> {
    let mut open: Option<bool> = None;
    for line in report.lines() {
        match (open, fence(line)) {
            (None, Some(info)) => {
                let lang = info.split_whitespace().next().unwrap_or("");
                open = Some(matches!(lang, "bash" | "sh" | "shell"));
            }
            (Some(_), Some(_)) => open = None,
            (Some(true), None) => {
                let command = line.trim();
                if !command.is_empty() {
                    return Some(command.to_owned());
                }
            }
            _ => {}
        }
    }
    None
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
    if let Some(sentence) = shown_sentence(report) {
        let count = sentence.split_whitespace().count();
        if count > SENTENCE_WORDS_MAX {
            return Err((
                format!(
                    "The blocker report's first sentence has {count} words, and the owner chat line holds at most {SENTENCE_WORDS_MAX} words."
                ),
                format!(
                    "Shorten the first sentence to {SENTENCE_WORDS_MAX} words or fewer, then call done again."
                ),
            ));
        }
    }
    Ok(())
}

/// [`check`], after the saved refusal `saved` of the open step. A done-when check whose program
/// is in a package folder fails because ADLC runs it from the repository root. The agent
/// can rewrite the check, so ADLC refuses a report about it and names the package
/// (contract §7.2, "Refusals").
pub(crate) fn check_after(saved: Option<&str>, report: &str) -> Result<(), (String, String)> {
    if let Some(line) = saved.and_then(|saved| {
        saved
            .lines()
            .find(|line| line.starts_with(adlc_packs::check_tool::LINE_START))
    }) {
        return Err((
            format!(
                "The owner has nothing to resolve: a done-when check failed because it runs from the repository root. {line}"
            ),
            "Rewrite that check in spec.md under ### Checks so that it selects the package from the repository root, commit, then call done without `reason`.".into(),
        ));
    }
    check(report)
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
            if cfg!(windows) && v["failedCheck"]["namesPackage"] == true {
                eprintln!(
                    "Skipping {id}: workspace package hints run only on Linux and macOS; the Windows folder lookup fails."
                );
                continue;
            }
            let expect = &v["expect"];
            // A failed check runs in a scratch repository with the vector's files. Its refusal
            // is the saved refusal of the open step.
            let failed = &v["failedCheck"];
            let saved = failed.is_object().then(|| {
                let top = crate::testutil::temp_dir("blocker-report-check");
                for (path, text) in failed["files"].as_object().unwrap() {
                    let path = top.join(path);
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(path, text.as_str().unwrap()).unwrap();
                }
                let command = failed["command"].as_str().unwrap();
                let output = failed["output"].as_str().unwrap();
                let hint = adlc_packs::check_tool::missing_tool(output)
                    .and_then(|tool| adlc_packs::check_tool::hint(&top, command, &tool));
                assert_eq!(hint.is_some(), failed["namesPackage"], "{id}: {hint:?}");
                format!(
                    "Check 1 (`{command}`) failed with exit code 1.\n{output}\n{}",
                    hint.unwrap_or_default()
                )
            });
            let result = super::check_after(saved.as_deref(), v["reason"].as_str().unwrap());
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
