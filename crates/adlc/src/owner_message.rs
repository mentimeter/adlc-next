//! One short shape for every message that ADLC writes for the owner (contract §7.2,
//! "The owner note"). The chat part holds a headline, at most two short lines and at most one
//! action. Details hold logs, test names, settings, limits and other machinery, folded below
//! the chat part or shown on the run page. Agent instructions never enter the note.

use adlc_ticket::owner_words;
use serde_json::json;
use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The most words of a headline.
pub(crate) const HEADLINE_WORDS_MAX: usize = 8;
/// The most characters of a headline.
pub(crate) const HEADLINE_CHARS_MAX: usize = 60;
/// The most lines below the headline.
pub(crate) const LINES_MAX: usize = 2;
/// The most words of one line.
pub(crate) const LINE_WORDS_MAX: usize = 15;

/// The names of ADLC's builders of owner text. The owner-note vectors hold one row for each.
#[allow(dead_code)]
pub(crate) const BUILDERS: &[&str] = &[
    "handover.question",
    "handover.owner_text",
    "handover.mutation_runaway",
    "handover.immediate",
    "handover.outside_scope",
    "handover.nudge",
    "unresolved.report",
    "restart.stop_notice",
    "size_notice.initial",
    "size_notice.increase",
    "size_notice.loosened",
    "test_report.continued",
    "test_report.report_question",
    "done.blocker",
    "confirm.owner_text",
    "human_output.status",
    "human_output.why",
    "doctor.summary",
];

/// What one action line asks the owner to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActionKind {
    /// A reply word of the open question, such as `retry` or `stop`.
    Reply,
    /// One command that the owner runs.
    Command,
    /// A plain next-step sentence with no reply word and no command.
    Plain,
}

/// The zero-or-one action of an owner note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OwnerAction {
    pub kind: ActionKind,
    /// The reply word or the command, without Markdown.
    pub value: String,
    /// The sentence after `**Next:**`.
    pub sentence: String,
}

impl OwnerAction {
    pub(crate) fn reply(word: impl Into<String>) -> Self {
        let value = word.into();
        let sentence = format!("reply `{value}`.");
        Self {
            kind: ActionKind::Reply,
            value,
            sentence,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn command(command: impl Into<String>, sentence: impl Into<String>) -> Self {
        Self {
            kind: ActionKind::Command,
            value: command.into(),
            sentence: sentence.into(),
        }
    }

    pub(crate) fn plain(sentence: impl Into<String>) -> Self {
        let sentence = sentence.into();
        let value = sentence.replace('`', "");
        Self {
            kind: ActionKind::Plain,
            value,
            sentence,
        }
    }
}

/// The one shape of a message for the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OwnerNote {
    headline: String,
    lines: Vec<String>,
    action: Option<OwnerAction>,
    details: Option<String>,
    blocker_line: bool,
}

impl OwnerNote {
    pub(crate) fn new(headline: impl Into<String>) -> Self {
        Self {
            headline: headline.into(),
            lines: Vec::new(),
            action: None,
            details: None,
            blocker_line: false,
        }
    }

    pub(crate) fn line(mut self, line: impl Into<String>) -> Self {
        self.lines.push(line.into());
        self
    }

    /// Allows the blocker line of the blocker handover to hold up to
    /// [`crate::blocker_report::SENTENCE_WORDS_MAX`] words after its lead. Only the actual blocker
    /// handover sets this, and only for a line that starts with the lead.
    pub(crate) fn allow_blocker_line(mut self) -> Self {
        self.blocker_line = true;
        self
    }

    pub(crate) fn reply(mut self, word: impl Into<String>) -> Self {
        self.action = Some(OwnerAction::reply(word));
        self
    }

    pub(crate) fn action(mut self, action: OwnerAction) -> Self {
        self.action = Some(action);
        self
    }

    /// Replaces the action with a reply word.
    pub(crate) fn set_reply(mut self, word: impl Into<String>) -> Self {
        self.action = Some(OwnerAction::reply(word));
        self
    }

    pub(crate) fn detail(mut self, text: impl Into<String>) -> Self {
        let text = text.into();
        let text = text.trim();
        if text.is_empty() {
            return self;
        }
        self.details = Some(match self.details.take() {
            Some(earlier) => format!("{earlier}\n\n{text}"),
            None => text.to_owned(),
        });
        self
    }

    /// The details part, without the folded block.
    #[allow(dead_code)]
    pub(crate) fn details(&self) -> Option<&str> {
        self.details.as_deref()
    }

    #[allow(dead_code)]
    pub(crate) fn headline(&self) -> &str {
        &self.headline
    }

    #[allow(dead_code)]
    pub(crate) fn lines(&self) -> &[String] {
        &self.lines
    }

    #[allow(dead_code)]
    pub(crate) fn action_ref(&self) -> Option<&OwnerAction> {
        self.action.as_ref()
    }

    /// The chat part: headline, at most two lines and the one action. This is the only text
    /// that goes to a question, an `ownerText`, a notice or a refusal message.
    pub(crate) fn chat(&self) -> String {
        let mut out = format!("**{}**", self.headline.trim());
        for line in &self.lines {
            out.push_str(&format!("\n- {}", line.trim()));
        }
        if let Some(action) = &self.action {
            out.push_str(&format!("\n**Next:** {}", action.sentence.trim()));
        }
        out
    }

    /// The chat part and the folded details, for a message that a person can open.
    pub(crate) fn render(&self) -> String {
        let mut out = self.chat();
        if let Some(details) = &self.details
            && !details.trim().is_empty()
        {
            out.push_str(&format!(
                "\n\n<details>\n<summary>Details</summary>\n\n{}\n\n</details>",
                details.trim()
            ));
        }
        out
    }

    /// The reasons that this note breaks the owner-note rules. Empty when the note is valid.
    pub(crate) fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let headline = self.headline.trim();
        if headline.is_empty() {
            problems.push("headline-empty".to_owned());
        }
        if self.headline.contains('\n') || self.headline.contains('\r') {
            problems.push("headline-multiline".to_owned());
        }
        if words(headline) > HEADLINE_WORDS_MAX {
            problems.push(format!("headline-too-many-words: {}", words(headline)));
        }
        if headline.chars().count() > HEADLINE_CHARS_MAX {
            problems.push(format!("headline-too-long: {}", headline.chars().count()));
        }
        if headline.contains('`') {
            problems.push("headline-code".to_owned());
        }
        if self.lines.len() > LINES_MAX {
            problems.push(format!("too-many-lines: {}", self.lines.len()));
        }
        for line in &self.lines {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                problems.push("line-empty".to_owned());
            }
            if line.contains('\n') || line.contains('\r') {
                problems.push("line-multiline".to_owned());
            }
            let blocker_tail = self
                .blocker_line
                .then(|| trimmed.strip_prefix(crate::blocker_report::LINE_LEAD))
                .flatten();
            let too_long = match blocker_tail {
                Some(tail) => words(tail) > crate::blocker_report::SENTENCE_WORDS_MAX,
                None => words(trimmed) > LINE_WORDS_MAX,
            };
            if too_long {
                problems.push(format!("line-too-many-words: {}", words(trimmed)));
            }
            if line.contains('`') {
                problems.push("line-code".to_owned());
            }
        }
        if let Some(action) = &self.action {
            if action.sentence.trim().is_empty() {
                problems.push("action-empty".to_owned());
            }
            if action.value.trim().is_empty() {
                problems.push("action-value-empty".to_owned());
            }
            let spans = code_spans(&action.sentence);
            if spans.len() > 1 || action.sentence.matches('`').count() % 2 != 0 {
                problems.push("action-more-than-one-command".to_owned());
            }
            if action.kind == ActionKind::Command && spans.len() != 1 {
                problems.push("action-command-missing".to_owned());
            }
            if action.kind == ActionKind::Reply && spans.len() > 1 {
                problems.push("action-reply-more-than-one-word".to_owned());
            }
        }
        let chat = self.chat();
        let lower = chat.to_lowercase();
        let mut checked = format!("{}\n{}", self.headline.trim(), self.lines.join("\n"));
        if let Some(action) = &self.action {
            let mut sentence = action.sentence.clone();
            for span in code_spans(&action.sentence) {
                sentence = sentence.replace(&format!("`{span}`"), "");
            }
            checked.push('\n');
            checked.push_str(&sentence);
        }
        for word in owner_words::violations_raw(&checked) {
            if word.starts_with("bare path") {
                problems.push(format!("bare-path: {word}"));
            } else {
                problems.push(format!("banned-word: {word}"));
            }
        }
        for marker in [
            "show the owner",
            "word for word",
            "reply with one choice",
            "call confirm",
            "call done",
            "answer handover-",
            "wait for no reply",
            "do no more work",
        ] {
            if lower.contains(marker) {
                problems.push(format!("agent-text: {marker}"));
            }
        }
        for marker in [
            "```",
            "exit code",
            "full log",
            "stack backtrace",
            "panicked at",
            "test result:",
            " ... ok",
            "log file",
        ] {
            if lower.contains(marker) {
                problems.push(format!("log-in-chat: {marker}"));
            }
        }
        if lower.contains("::") {
            problems.push("code-in-chat".to_owned());
        }
        problems
    }

    #[allow(dead_code)]
    pub(crate) fn is_valid(&self) -> bool {
        self.validate().is_empty()
    }

    /// Validates the note at construction. An invalid note logs its builder and becomes a
    /// short generic note, so a person never sees a broken shape.
    pub(crate) fn finish(self, builder: &'static str) -> Self {
        let problems = self.validate();
        if problems.is_empty() {
            return self;
        }
        log_invalid(builder, &problems);
        OwnerNote::new("ADLC needs your attention.")
            .line("ADLC could not write the message for this step.")
            .detail(format!(
                "ADLC replaced an invalid owner note from builder `{builder}`. Problems: {}.",
                problems.join("; ")
            ))
    }
}

/// Checks the chat part of a rendered note. Used by tests of ADLC's builders.
#[allow(dead_code)]
pub(crate) fn validate_rendered(text: &str) -> Vec<String> {
    let chat = text
        .split_once("\n\n<details>\n<summary>Details</summary>")
        .map_or(text, |(chat, _)| chat);
    let mut lines = chat.lines();
    let Some(first) = lines.next() else {
        return vec!["empty-chat".to_owned()];
    };
    let headline = first
        .strip_prefix("**")
        .and_then(|line| line.strip_suffix("**"))
        .unwrap_or(first)
        .to_owned();
    let mut note_lines = Vec::new();
    let mut action = None;
    for line in lines {
        if let Some(sentence) = line.strip_prefix("**Next:** ") {
            let kind = if sentence.starts_with("reply ") {
                ActionKind::Reply
            } else if sentence.contains("`adlc-next ") {
                ActionKind::Command
            } else {
                ActionKind::Plain
            };
            action = Some(OwnerAction {
                kind,
                value: String::new(),
                sentence: sentence.to_owned(),
            });
        } else if let Some(line) = line.strip_prefix("- ") {
            note_lines.push(line.to_owned());
        } else if !line.trim().is_empty() {
            return vec![format!("unexpected-chat-line: {line}")];
        }
    }
    // The sentence carries the word or command; give the check a value to compare.
    if let Some(action) = &mut action {
        action.value = match action.kind {
            ActionKind::Reply => "reply".to_owned(),
            ActionKind::Command => code_spans(&action.sentence)
                .into_iter()
                .next()
                .unwrap_or_default(),
            ActionKind::Plain => action.sentence.replace('`', ""),
        };
    }
    let blocker_line = headline == crate::blocker_report::HEADLINE
        && note_lines
            .first()
            .is_some_and(|line| line.starts_with(crate::blocker_report::LINE_LEAD));
    OwnerNote {
        headline,
        lines: note_lines,
        action,
        details: None,
        blocker_line,
    }
    .validate()
}

fn words(text: &str) -> usize {
    text.split_whitespace().count()
}

/// The contents of each backtick code span on one line.
fn code_spans(text: &str) -> Vec<String> {
    let mut spans = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('`') {
        let body = &rest[start + 1..];
        if let Some(end) = body.find('`') {
            spans.push(body[..end].to_owned());
            rest = &body[end + 1..];
        } else {
            break;
        }
    }
    spans
}

/// Splits a rendered note into its chat part and its details. `None` when the text is not a
/// rendered note.
pub(crate) fn split_rendered(text: &str) -> Option<(String, String)> {
    let marker = "\n\n<details>\n<summary>Details</summary>\n\n";
    let (chat, rest) = text.split_once(marker)?;
    let details = rest.strip_suffix("\n\n</details>")?;
    Some((chat.to_owned(), details.to_owned()))
}

/// Joins a chat part and details, folding the details when they are not empty.
pub(crate) fn fold(chat: &str, details: &str) -> String {
    let details = details.trim();
    if details.is_empty() {
        return chat.trim().to_owned();
    }
    format!(
        "{}\n\n<details>\n<summary>Details</summary>\n\n{details}\n\n</details>",
        chat.trim()
    )
}

/// Replaces the action line of a rendered note with a reply word, and marks the matching
/// details line as recommended when it has one. Used when ADLC learns the recommended
/// option after it built the note.
pub(crate) fn replace_reply_action(rendered: &str, word: &str) -> String {
    let action = format!("**Next:** reply `{word}`.");
    let mut lines: Vec<String> = rendered.lines().map(str::to_owned).collect();
    if let Some(index) = lines.iter().position(|line| line.starts_with("**Next:**")) {
        lines[index] = action;
    } else if let Some(index) = lines.iter().position(|line| line.starts_with("<details>")) {
        lines.insert(index, action);
    } else {
        lines.push(action);
    }
    let bullet = format!("- `{word}`: ");
    if let Some(line) = lines.iter_mut().find(|line| line.starts_with(&bullet))
        && !line.contains("(recommended)")
    {
        line.push_str(" (recommended)");
    }
    lines.join("\n")
}

thread_local! {
    static COMMON_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// Marks the common directory for the current request, so an invalid owner note can be
/// logged next to the run store. The guard restores the previous value.
pub(crate) struct CommonDirGuard(Option<PathBuf>);

impl Drop for CommonDirGuard {
    fn drop(&mut self) {
        COMMON_DIR.with(|slot| *slot.borrow_mut() = self.0.take());
    }
}

pub(crate) fn set_common_dir(common_dir: &Path) -> CommonDirGuard {
    let previous = COMMON_DIR.with(|slot| slot.borrow_mut().replace(common_dir.to_path_buf()));
    CommonDirGuard(previous)
}

fn log_invalid(builder: &'static str, problems: &[String]) {
    let entry = json!({
        "ts": crate::engine::now_millis(),
        "event": "owner-note-invalid",
        "builder": builder,
        "problems": problems,
    });
    if let Some(common) = COMMON_DIR.with(|slot| slot.borrow().clone()) {
        let dir = common.join("adlc-next");
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("owner-note-invalid.jsonl"))
        {
            let _ = writeln!(file, "{entry}");
        }
    }
}

/// The headline for a refusal cause, in plain words.
pub(crate) fn headline_for_cause(cause: Option<&str>) -> &'static str {
    match cause {
        Some(
            "test-failed"
            | "test-failed-outside-run"
            | "test-failed-before-change"
            | "test-failed-on-unchanged-tree"
            | "tests-changed",
        ) => "ADLC needs your decision: the tests still fail.",
        Some(
            "test-command-timed-out"
            | "test-timed-out"
            | "environment-timed-out"
            | "budget-exhausted"
            | "base-proof-timeout"
            | "mutation-runaway",
        ) => "ADLC stopped the run: a check timed out.",
        Some(
            "static-check-failed"
            | "static-check-failed-on-base"
            | "static-failed"
            | "static-failed-on-base",
        ) => "ADLC stopped the run: the static checks failed.",
        Some("lint-failed" | "format-failed") => "ADLC stopped the run: the style checks failed.",
        Some(
            "mutants-survived" | "mutants-pending" | "baseline-failed" | "check-failed"
            | "check-ran-no-test",
        ) => "ADLC stopped the run: the extra checks failed.",
        Some("base-proof-base-red") => "ADLC needs your decision: the base tests fail.",
        Some("evidence") => "ADLC stopped the run: publishing failed.",
        Some("plan-rules") => "ADLC needs your decision: the plan fails.",
        _ => "ADLC needs your decision.",
    }
}

/// One plain line for a refusal cause, at most 15 words.
pub(crate) fn cause_line(cause: Option<&str>) -> &'static str {
    match cause {
        Some(
            "test-failed"
            | "test-failed-outside-run"
            | "test-failed-before-change"
            | "test-failed-on-unchanged-tree"
            | "tests-changed",
        ) => "The tests still fail after the agent's tries.",
        Some(
            "test-command-timed-out"
            | "test-timed-out"
            | "environment-timed-out"
            | "budget-exhausted"
            | "base-proof-timeout",
        ) => "The checks stopped at their time limit.",
        Some(
            "static-check-failed"
            | "static-check-failed-on-base"
            | "static-failed"
            | "static-failed-on-base",
        ) => "The static checks still fail without your change.",
        Some("lint-failed" | "format-failed") => "The style checks still fail.",
        Some("mutants-survived" | "mutants-pending" | "baseline-failed" | "check-ran-no-test") => {
            "The extra checks did not pass."
        }
        Some("base-proof-base-red") => "The tests fail without your change.",
        Some("evidence") => "ADLC could not publish the run's records.",
        Some("plan-rules") => "The plan needs a small change.",
        Some("mutation-runaway") => "The extra checks need too much time.",
        _ => "The agent could not go on without you.",
    }
}

/// The plain line that says the work is safe.
pub(crate) fn safe_line() -> &'static str {
    "Your commits and the run folder stay on the branch."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_has_one_headline_two_lines_one_action_and_folded_details() {
        let note = OwnerNote::new("ADLC stopped the run: the static checks failed.")
            .line("The agent could not get past the static checks.")
            .line("Your commits and the run folder stay on the branch.")
            .action(OwnerAction::command(
                "adlc-next resume --run T-EXAMPLE",
                "to give the agent another try, run `adlc-next resume --run T-EXAMPLE` in a terminal.",
            ))
            .detail("Failed tests: `a`, `b`.\nWhy: `rounds.perCause: 2`.");
        assert!(note.is_valid(), "{:?}", note.validate());
        let chat = note.chat();
        assert!(chat.starts_with("**ADLC stopped the run: the static checks failed.**\n- "));
        assert!(chat.contains("**Next:** to give the agent another try, run `adlc-next resume --run T-EXAMPLE` in a terminal."));
        assert!(!chat.contains("Failed tests"));
        assert!(!chat.contains("<details>"));
        let rendered = note.render();
        assert!(rendered.contains("<details>\n<summary>Details</summary>"));
        assert!(rendered.contains("rounds.perCause"));
    }

    #[test]
    fn invalid_notes_report_each_broken_rule() {
        let long = OwnerNote::new("This headline has far too many words for the owner to read quickly.")
            .line("one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen")
            .line("second line")
            .line("third line")
            .reply("retry")
            .detail("details may hold src/a.rs and rounds.perCause");
        let problems = long.validate();
        for expected in [
            "headline-too-many-words",
            "line-too-many-words",
            "too-many-lines",
        ] {
            assert!(
                problems.iter().any(|problem| problem.contains(expected)),
                "{expected}: {problems:?}"
            );
        }
        assert!(!problems.iter().any(|problem| problem.contains("src/a.rs")));
        let banned = OwnerNote::new("The gate failed at src/a.rs.")
            .line("Show the owner the text word for word.")
            .reply("retry");
        let problems = banned.validate();
        for expected in ["banned-word", "bare-path", "agent-text"] {
            assert!(
                problems.iter().any(|problem| problem.contains(expected)),
                "{expected}: {problems:?}"
            );
        }
        let command = OwnerNote::new("ADLC needs your decision.")
            .line("Run `cargo test` and `cargo build` now.")
            .reply("retry");
        assert!(
            command
                .validate()
                .iter()
                .any(|problem| problem.contains("line-code"))
        );
        let two = OwnerNote::new("ADLC needs your decision.")
            .action(OwnerAction::command("a", "run `a` or `b` now."));
        assert!(
            two.validate()
                .iter()
                .any(|problem| problem.contains("action-more-than-one-command"))
        );
        let words50 = "word ".repeat(50).trim_end().to_owned();
        let blocker = OwnerNote::new(crate::blocker_report::HEADLINE)
            .line(format!("{}{words50}.", crate::blocker_report::LINE_LEAD))
            .line(safe_line())
            .reply("retry")
            .allow_blocker_line();
        assert!(blocker.is_valid(), "{:?}", blocker.validate());
        assert_eq!(validate_rendered(&blocker.render()), Vec::<String>::new());
        let ordinary = OwnerNote::new("ADLC needs your decision.")
            .line(format!("{}{words50}.", crate::blocker_report::LINE_LEAD))
            .reply("retry");
        assert!(
            ordinary
                .validate()
                .iter()
                .any(|problem| problem.contains("line-too-many-words"))
        );
        let other_line = OwnerNote::new(crate::blocker_report::HEADLINE)
            .line("one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen")
            .reply("retry")
            .allow_blocker_line();
        assert!(
            other_line
                .validate()
                .iter()
                .any(|problem| problem.contains("line-too-many-words"))
        );
    }

    #[test]
    fn finish_replaces_an_invalid_note_and_logs_its_builder() {
        let invalid = OwnerNote::new("The gate failed at src/a.rs with rounds.perCause.");
        let fixed = invalid.finish("test.builder");
        assert!(fixed.is_valid(), "{:?}", fixed.validate());
        assert_eq!(fixed.headline(), "ADLC needs your attention.");
        assert!(fixed.details().unwrap().contains("test.builder"));
    }

    #[test]
    fn owner_note_vectors_hold_one_row_per_builder_and_old_forms_fail() {
        let text = include_str!("../../../conformance/vectors/run-state/owner-note.jsonl");
        let mut seen_builders = Vec::new();
        let mut old_failures = 0;
        let mut new_passes = 0;
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let row: serde_json::Value = serde_json::from_str(line).unwrap();
            let id = row["id"].as_str().unwrap();
            let builder = row["builder"].as_str().unwrap();
            if !seen_builders.iter().any(|known| known == builder) {
                seen_builders.push(builder.to_owned());
            }
            let action = row
                .get("action")
                .and_then(|action| action.as_object())
                .map(|value| {
                    let kind = match value["kind"].as_str().unwrap() {
                        "reply" => ActionKind::Reply,
                        "command" => ActionKind::Command,
                        "plain" => ActionKind::Plain,
                        other => panic!("{id}: unknown action kind {other}"),
                    };
                    OwnerAction {
                        kind,
                        value: value["value"].as_str().unwrap().to_owned(),
                        sentence: value["sentence"].as_str().unwrap().to_owned(),
                    }
                });
            let note = OwnerNote {
                headline: row["headline"].as_str().unwrap().to_owned(),
                lines: row["lines"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|line| line.as_str().unwrap().to_owned())
                    .collect(),
                action,
                details: row
                    .get("details")
                    .and_then(|details| details.as_str())
                    .map(str::to_owned),
                blocker_line: false,
            };
            let problems = note.validate();
            let valid = row["expect"]["valid"].as_bool().unwrap();
            assert_eq!(
                problems.is_empty(),
                valid,
                "{id}: expected valid={valid}, problems={problems:?}"
            );
            if valid {
                new_passes += 1;
                assert!(note.is_valid(), "{id}");
            } else {
                old_failures += 1;
                for expected in row["expect"]["reasons"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|reason| reason.as_str())
                {
                    assert!(
                        problems.iter().any(|problem| problem.contains(expected)),
                        "{id}: expected reason `{expected}` in {problems:?}"
                    );
                }
            }
            if builder.starts_with("size_notice.")
                || matches!(
                    builder,
                    "test_report.continued"
                        | "restart.stop_notice"
                        | "human_output.status"
                        | "doctor.summary"
                )
            {
                assert!(
                    note.action_ref().is_none(),
                    "{id}: a notice needs no action"
                );
            }
            if !valid {
                assert!(
                    !note.chat().contains("rounds.perCause") || !note.chat().contains("<details>"),
                    "{id}"
                );
            }
        }
        for builder in BUILDERS {
            assert!(
                seen_builders.iter().any(|known| known == builder),
                "owner-note vectors miss builder {builder}"
            );
        }
        assert!(old_failures >= 2, "{old_failures}");
        assert!(new_passes >= 14, "{new_passes}");
    }

    #[test]
    fn every_cause_headline_and_line_fits_the_note_shape() {
        for cause in [
            None,
            Some("test-failed"),
            Some("test-failed-outside-run"),
            Some("test-failed-before-change"),
            Some("test-failed-on-unchanged-tree"),
            Some("test-command-timed-out"),
            Some("test-timed-out"),
            Some("environment-timed-out"),
            Some("budget-exhausted"),
            Some("static-check-failed"),
            Some("static-check-failed-on-base"),
            Some("lint-failed"),
            Some("format-failed"),
            Some("mutants-survived"),
            Some("mutants-pending"),
            Some("baseline-failed"),
            Some("check-failed"),
            Some("check-ran-no-test"),
            Some("base-proof-base-red"),
            Some("evidence"),
            Some("plan-rules"),
            Some("mutation-runaway"),
        ] {
            let note = OwnerNote::new(headline_for_cause(cause))
                .line(cause_line(cause))
                .line(safe_line())
                .reply("retry")
                .finish("handover.question");
            assert!(note.is_valid(), "{cause:?}: {:?}", note.validate());
            assert_eq!(validate_rendered(&note.render()), Vec::<String>::new());
        }
    }

    #[test]
    fn the_action_of_a_rendered_note_can_be_replaced_with_a_recommended_reply() {
        let note = OwnerNote::new("ADLC needs your decision.")
            .line("The tests still fail.")
            .reply("retry")
            .detail("- `continue`: go on.\n- `retry`: try again.");
        let text = replace_reply_action(&note.render(), "continue");
        assert!(text.contains("**Next:** reply `continue`."), "{text}");
        assert!(
            text.contains("- `continue`: go on. (recommended)"),
            "{text}"
        );
        assert!(text.contains("<details>"), "{text}");
    }
}
