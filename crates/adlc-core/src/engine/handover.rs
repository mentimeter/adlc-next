//! The text of a handover question (contract 7.2) and the problem fingerprints
//! that decide whether a plan refusal adds a try.

use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

/// The owner's text for a handover question.
///
/// `problems` and `fixes` hold one item per line. When both have the same
/// number of lines and no fix repeats, each problem gets its own fix. One fix
/// for a message of several lines, such as a program's output, keeps the
/// message whole in a text block. Otherwise the text lists the problems, then
/// each different fix once. `retry` says what the `retry` reply does.
pub(crate) fn owner_text(intro: &str, problems: &str, fixes: &str, retry: &str) -> String {
    let lines_of_problems = lines(problems);
    let fixes = lines(fixes);
    let mut unique: Vec<&str> = Vec::new();
    for fix in &fixes {
        if !unique.contains(fix) {
            unique.push(fix);
        }
    }
    let mut text = format!("{intro}\n");
    if !lines_of_problems.is_empty()
        && lines_of_problems.len() == fixes.len()
        && fixes.len() == unique.len()
    {
        text.push('\n');
        for (problem, fix) in lines_of_problems.iter().zip(&fixes) {
            text.push_str(&format!("- {problem}\n  Fix: {fix}\n"));
        }
    } else if lines_of_problems.len() > 1 && fixes.len() == 1 {
        let fence = "`".repeat(longest_backtick_run(problems).max(2) + 1);
        text.push_str(&format!(
            "\nProblem:\n\n{fence}text\n{}\n{fence}\n\nFix: {}\n",
            problems.trim_matches('\n'),
            fixes[0]
        ));
    } else {
        if !lines_of_problems.is_empty() {
            text.push_str("\nProblems:\n\n");
            for problem in &lines_of_problems {
                text.push_str(&format!("- {problem}\n"));
            }
        }
        if !unique.is_empty() {
            text.push_str("\nFixes:\n\n");
            for fix in &unique {
                text.push_str(&format!("- {fix}\n"));
            }
        }
    }
    text.push_str(&format!(
        "\nReply with one choice:\n\n- `retry`: {retry}\n- `stop`: end the run."
    ));
    text
}

/// The message and next action of the latest refused `done` at `step` in the run log.
///
/// A refusal before the core counts a try, such as `uncommitted-changes`, saves no state, but
/// its request and reply reach `log.jsonl`. The read looks back from the end of the log and
/// stops at the first accepted reply that names another step and at the owner's last answer to
/// this step's handover, so only a refusal since then counts. An
/// unreadable log reads as no refusal.
pub(crate) fn latest_done_refusal(dir: &Path, step: &str) -> Option<(String, String)> {
    let log = crate::state::read_log_tail(dir).ok()?;
    for line in log.lines().rev() {
        let Ok(line) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let (request, reply) = (&line["request"], &line["reply"]);
        if reply["ok"] == true
            && let Some(other) = reply["step"].as_str()
            && other != step
        {
            return None;
        }
        // The owner's last `retry` starts new reminders: refusals before it are settled.
        if request["op"] == "answer"
            && request["question"].as_str() == Some(&format!("handover-{step}"))
        {
            return None;
        }
        if request["op"] != "done" {
            continue;
        }
        let refusal = &reply["refusal"];
        if let (Some(message), Some(next)) = (refusal["message"].as_str(), refusal["next"].as_str())
        {
            return Some((message.to_owned(), next.to_owned()));
        }
        // An accepted `done` at this step: any earlier refusal is settled.
        return None;
    }
    None
}

/// Refusal causes that wait for a decision that only the owner can make, such as a rebase that
/// came too late or a base whose own tests fail. While the latest verb at the step refused with
/// one, the agent's turn ends get no reminder (contract §8, "Turn ended and nudges").
pub(crate) const OWNER_DECISIONS: [&str; 5] = [
    "rebase-too-late",
    "rebase-approved",
    "base-proof-base-red",
    "move-step",
    "rebase-rules-changed",
];

/// The verbs whose refusal can open an owner decision, and whose later request closes it.
/// `next` only reads the refusal, so it does not close the decision.
const DECIDING_VERBS: [&str; 5] = ["done", "answer", "approve", "rebase", "start"];

/// The verbs that show that the agent acted. Turn ends and adapter reports are not verbs.
const VERBS: [&str; 8] = [
    "done", "answer", "approve", "rebase", "start", "next", "confirm", "stop",
];

fn log_lines(log: &str) -> impl Iterator<Item = Value> + '_ {
    log.lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
}

/// The log time of the refusal, when the latest deciding verb in the run log refused with a
/// cause of [`OWNER_DECISIONS`]. A later request of a deciding verb closes it.
pub(crate) fn owner_refusal_open(log: &str) -> Option<u64> {
    for line in log_lines(log) {
        let Some(op) = line["request"]["op"].as_str() else {
            continue;
        };
        if !DECIDING_VERBS.contains(&op) {
            continue;
        }
        let open = line["reply"]["ok"] == false
            && line["cause"]
                .as_str()
                .is_some_and(|cause| OWNER_DECISIONS.contains(&cause));
        return open.then(|| line["ts"].as_u64().unwrap_or_default());
    }
    None
}

/// Whether `session` sent a verb that reached the run log after `since`.
pub(crate) fn acted_since(log: &str, session: &str, since: u64) -> bool {
    for line in log_lines(log) {
        if line["ts"].as_u64().is_some_and(|ts| ts <= since) {
            return false;
        }
        let request = &line["request"];
        if request["session"].as_str() == Some(session)
            && request["op"].as_str().is_some_and(|op| VERBS.contains(&op))
        {
            return true;
        }
    }
    false
}

/// The time since the last reminder to `session`, when the run log holds no verb of `session`
/// after it. `None` when the session sent a verb after its last reminder, or got none.
pub(crate) fn since_last_nudge(log: &str, session: &str, now: u64) -> Option<u64> {
    for line in log_lines(log) {
        let request = &line["request"];
        if request["session"].as_str() != Some(session) {
            continue;
        }
        if request["op"].as_str().is_some_and(|op| VERBS.contains(&op)) {
            return None;
        }
        if request["op"] == "turn-ended" && line["reply"]["nudge"].is_string() {
            return Some(now.saturating_sub(line["ts"].as_u64()?));
        }
    }
    None
}

/// `text` in a fenced text block that no backtick run inside it can close.
pub(crate) fn text_block(text: &str) -> String {
    let fence = "`".repeat(longest_backtick_run(text).max(2) + 1);
    format!("{fence}text\n{}\n{fence}", text.trim_matches('\n'))
}

fn longest_backtick_run(text: &str) -> usize {
    text.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

/// The agent's next action for an open handover. It holds the owner's text
/// unchanged, apart from the agent's own instruction.
pub(crate) fn agent_next(id: &str, owner_text: &str) -> String {
    agent_next_with(id, owner_text, "retry or stop")
}

/// [`agent_next`] for a handover whose options are `options`, such as `accept or stop`.
pub(crate) fn agent_next_with(id: &str, owner_text: &str, options: &str) -> String {
    format!(
        "Show the owner the text below, word for word. Then submit their reply ({options}) with: answer {id} <text>.\n\n{owner_text}"
    )
}

/// True when `text` lists `problem` as one of its problems.
pub(crate) fn lists_problem(text: &str, problem: &str) -> bool {
    text.lines()
        .any(|line| line.strip_prefix("- ") == Some(problem))
}

/// One fingerprint for each problem line of a refusal message: the file and
/// the message, without the line number. `spec.md:16: Text` becomes
/// `spec.md: Text`.
pub(crate) fn fingerprints(message: &str) -> BTreeSet<String> {
    lines(message)
        .into_iter()
        .map(|line| {
            line.split_once(':')
                .and_then(|(file, rest)| {
                    let (number, text) = rest.split_once(':')?;
                    (!file.is_empty()
                        && !number.is_empty()
                        && number.bytes().all(|byte| byte.is_ascii_digit()))
                    .then(|| format!("{file}:{text}"))
                })
                .unwrap_or_else(|| line.to_string())
        })
        .collect()
}

fn lines(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_each_problem_with_its_fix() {
        let text = owner_text(
            "The agent could not finish step `plan` after 3 tries.",
            "spec.md:4: Title is long.\nticket.json: Field `x` is unknown.",
            "Shorten the title.\nRemove `x`.",
            "give the agent 3 more tries.",
        );
        assert_eq!(
            text,
            "The agent could not finish step `plan` after 3 tries.\n\n\
             - spec.md:4: Title is long.\n  Fix: Shorten the title.\n\
             - ticket.json: Field `x` is unknown.\n  Fix: Remove `x`.\n\n\
             Reply with one choice:\n\n\
             - `retry`: give the agent 3 more tries.\n\
             - `stop`: end the run."
        );
    }

    #[test]
    fn lists_problems_then_each_fix_once_when_lines_do_not_pair() {
        let text = owner_text(
            "Intro.",
            "a.md:1: One.\na.md:2: Two.\na.md:3: Three.",
            "Fix it.\nFix it.\nCall done.",
            "try again.",
        );
        assert_eq!(
            text,
            "Intro.\n\nProblems:\n\n- a.md:1: One.\n- a.md:2: Two.\n- a.md:3: Three.\n\n\
             Fixes:\n\n- Fix it.\n- Call done.\n\n\
             Reply with one choice:\n\n- `retry`: try again.\n- `stop`: end the run."
        );
        let uneven = owner_text("Intro.", "One.", "Fix one.\nFix two.", "try again.");
        assert!(uneven.contains("Problems:\n\n- One.\n\nFixes:\n\n- Fix one.\n- Fix two.\n"));
    }

    #[test]
    fn keeps_program_output_whole_under_one_fix() {
        let output = "git push failed: error.\n ! [rejected] main\nhint: use ``` here";
        let text = owner_text("Intro.", output, "Fix the git error.", "try again.");
        assert_eq!(
            text,
            "Intro.\n\nProblem:\n\n````text\ngit push failed: error.\n ! [rejected] main\nhint: use ``` here\n````\n\n\
             Fix: Fix the git error.\n\n\
             Reply with one choice:\n\n- `retry`: try again.\n- `stop`: end the run."
        );
    }

    #[test]
    fn finds_a_listed_problem() {
        let text = owner_text("Intro.", "No command.", "Add one.", "try again.");
        assert!(lists_problem(&text, "No command."));
        assert!(!lists_problem(&text, "No"));
        assert!(!lists_problem(&text, "Add one."));
    }

    #[test]
    fn a_missing_test_command_handover_is_found_in_both_texts() {
        let missing = adlc_packs::config::MISSING_TEST_COMMAND;
        let question = |text: String| crate::state::Question {
            id: "handover-test-first".into(),
            text,
            options: vec!["retry".into(), "stop".into()],
            recommended: None,
            reason: None,
            ..Default::default()
        };
        let current = owner_text("Intro.", missing, "Add a command.", "try again.");
        let earlier = format!("Intro. The last problem: {missing}\nTo fix it: x");
        for text in [current, earlier] {
            assert!(crate::test_command::is_legacy_handover(&question(text)));
        }
        let other = owner_text("Intro.", "Other problem.", "Fix it.", "try again.");
        assert!(!crate::test_command::is_legacy_handover(&question(other)));
    }

    #[test]
    fn fingerprints_drop_the_line_number_only() {
        let prints = fingerprints(
            "spec.md:16: Sentence is long.\nspec.md:20: Sentence is long.\nticket.json: Bad: field.\nPlain text.",
        );
        assert_eq!(
            prints.into_iter().collect::<Vec<_>>(),
            [
                "Plain text.",
                "spec.md: Sentence is long.",
                "ticket.json: Bad: field."
            ]
        );
    }
}
