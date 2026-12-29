//! The text of a handover question (contract 7.2) and the problem fingerprints
//! that decide whether a plan refusal adds a try.

use crate::state::RefusalFacts;
use adlc_packs::config::OnFailureSetting;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

/// The refusal causes of a failed check command. Under `test.onFailure: "flag"` ADLC
/// settles each of these instead of asking the owner about the check.
pub(crate) const CHECK_CAUSES: &[&str] = &[
    adlc_packs::steps::TIMED_OUT_CAUSE,
    "test-timed-out",
    "environment-timed-out",
    "budget-exhausted",
    adlc_packs::steps::BEFORE_CHANGE_CAUSE,
    adlc_packs::steps::UNCHANGED_FAILURE_CAUSE,
    adlc_packs::steps::OWNER_AFTER_CAUSE,
    adlc_packs::steps::STATIC_BASE_CAUSE,
    "base-proof-base-red",
    "base-proof-command-failed",
    "base-proof-no-test-ran",
    "base-proof-timeout",
    "base-proof-signal",
    "test-failed",
    "test-failed-outside-run",
    "check-failed",
    adlc_packs::done_when::CHECK_RAN_NO_TEST_CAUSE,
    "static-check-failed",
    "static-failed",
    "lint-failed",
    "format-failed",
    "baseline-failed",
    "mutants-survived",
    "mutants-pending",
];

/// A check cause that the agent cannot repair: ADLC flags it and continues at once.
const FLAG_AT_ONCE_CAUSES: &[&str] = &[
    adlc_packs::steps::TIMED_OUT_CAUSE,
    "test-timed-out",
    "environment-timed-out",
    "budget-exhausted",
    adlc_packs::steps::BEFORE_CHANGE_CAUSE,
    adlc_packs::steps::UNCHANGED_FAILURE_CAUSE,
    adlc_packs::steps::OWNER_AFTER_CAUSE,
    adlc_packs::steps::STATIC_BASE_CAUSE,
    "base-proof-base-red",
    "base-proof-command-failed",
    "base-proof-no-test-ran",
    "base-proof-timeout",
    "base-proof-signal",
];

/// Whether `cause` is the cause of a failed check command.
pub(crate) fn check_cause(cause: &str) -> bool {
    CHECK_CAUSES.contains(&cause)
}

/// What ADLC does with a failed check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Settlement {
    /// Keep the repair path: tries, automatic rounds, or the owner question under `ask`.
    Repair,
    /// Record the failure as `fail` with `build-failure-continued` evidence and go on.
    ContinueFlagged,
}

/// The one decision for a failed check after plan approval.
///
/// Under `ask`, every check keeps the earlier path. Under `flag`, a check cause that the
/// agent cannot repair, a check that has used more than the allowed time, and a check whose
/// tries or rounds are spent (`exhausted`) are flagged and the run goes on. `mutation-runaway`
/// is a cost decision, not a check cause, so it keeps its owner question.
pub(crate) fn settle(
    cause: Option<&str>,
    elapsed: Duration,
    limit: Duration,
    exhausted: bool,
    setting: OnFailureSetting,
) -> Settlement {
    let Some(cause) = cause.filter(|cause| check_cause(cause)) else {
        return Settlement::Repair;
    };
    if setting != OnFailureSetting::Flag {
        return Settlement::Repair;
    }
    if exhausted
        || FLAG_AT_ONCE_CAUSES.contains(&cause)
        || (limit > Duration::ZERO && elapsed > limit)
    {
        Settlement::ContinueFlagged
    } else {
        Settlement::Repair
    }
}

/// The refusal causes that the handover text names, most specific first, each with the
/// clause that says what went wrong. A request can note several causes: the first one in
/// this list wins.
const CAUSES: [(&str, &str); 25] = [
    // The build checks passed, and only the proof files do not match the approved records.
    (
        crate::file_reconcile::CAUSE,
        "the proof files do not match the approved records",
    ),
    (
        crate::round_scope::PLAN_EDITED_CAUSE,
        "the builder changed the approved plan files in this feedback round",
    ),
    (
        crate::round_scope::PLAN_CAUSE,
        "this feedback round needs a change to the approved plan",
    ),
    (
        adlc_packs::steps::TIMED_OUT_CAUSE,
        "ADLC stopped the test command at its time limit before any test failed",
    ),
    (
        adlc_packs::steps::BEFORE_CHANGE_CAUSE,
        "the only failed tests also failed before the change",
    ),
    (
        adlc_packs::steps::UNCHANGED_FAILURE_CAUSE,
        "the same tests outside the change failed again on the unchanged tree",
    ),
    (
        adlc_packs::steps::OWNER_AFTER_CAUSE,
        "the failed build checks took longer than the owner wait limit",
    ),
    (
        adlc_packs::steps::STATIC_BASE_CAUSE,
        "the only failed static checks also fail on the run base",
    ),
    (
        "base-proof-base-red",
        "the tests of the base commit fail without the change",
    ),
    (
        "base-proof-passes-on-base",
        "the changed tests pass on the base",
    ),
    (
        "test-timed-out",
        "tests of this run ran until their own time limit",
    ),
    (
        "environment-timed-out",
        "tests outside this run ran until their own time limit",
    ),
    (
        "test-failed-outside-run",
        "only tests outside this run failed",
    ),
    ("test-failed", "the test command failed"),
    ("static-check-failed", "a static check failed"),
    ("check-failed", "a done-when check failed"),
    (
        adlc_packs::done_when::CHECK_RAN_NO_TEST_CAUSE,
        "a done-when check ran no test",
    ),
    ("lint-failed", "the lint failed"),
    ("baseline-failed", "the test command fails without mutants"),
    (
        "mutants-pending",
        "mutants were still pending when the step time limit ran out",
    ),
    (
        "budget-exhausted",
        "the step time limit ran out before the checks finished",
    ),
    ("tests-changed", "the tests changed while the checks ran"),
    (
        "code-changed",
        "the change touched files that this step must not change",
    ),
    ("plan-rules", "the plan files break the plan rules"),
    // The code of a refusal from the run's evidence, such as a failed push of its refs.
    (
        "evidence",
        "ADLC could not publish the run's evidence to origin",
    ),
];

/// The causes whose refusal holds the output of a failed command. Their handover shows the
/// failed tests, a short excerpt and the log, not every line of the message.
const OUTPUT_CAUSES: [&str; 14] = [
    adlc_packs::steps::TIMED_OUT_CAUSE,
    adlc_packs::steps::BEFORE_CHANGE_CAUSE,
    adlc_packs::steps::UNCHANGED_FAILURE_CAUSE,
    adlc_packs::steps::OWNER_AFTER_CAUSE,
    adlc_packs::steps::STATIC_BASE_CAUSE,
    "base-proof-base-red",
    "test-timed-out",
    "environment-timed-out",
    "test-failed-outside-run",
    "test-failed",
    "static-check-failed",
    "check-failed",
    "lint-failed",
    "baseline-failed",
];

/// The causes whose result depends only on the checkout. A repeat on the same checkout
/// gives the same result, so ADLC does not run it again (contract §7.2, "Rules for
/// `done`: an unchanged repeat").
pub(crate) const REPEAT_CAUSES: [&str; 4] = [
    adlc_packs::steps::TIMED_OUT_CAUSE,
    "budget-exhausted",
    "test-failed",
    "check-failed",
];

/// Whether a repeat of `cause` at `step` runs the checks again, although the cause is one of
/// [`REPEAT_CAUSES`]. A failed test at `build` can be a flake or a failure that the run base
/// has too, so only the rerun rules can tell (contract §7.2, "Rules for `done`: an unchanged
/// repeat").
pub(crate) fn reruns_on_repeat(step: &str, cause: &str) -> bool {
    step == "build" && cause == "test-failed"
}

/// The most failed tests that a handover names.
const TESTS_SHOWN: usize = 10;
/// The most output lines that a handover shows.
const EXCERPT_LINES: usize = 20;

/// The cause of a refusal with `code` at `step`. A request notes the causes of every check
/// that it ran, so only a `not-ready` refusal of the step's own checks takes a noted one,
/// and the plan rules count only at a plan step. An `evidence` refusal, such as a failed
/// push, has its own cause. Any other refusal has no known cause.
pub(crate) fn refusal_cause(step: &str, code: &str) -> Option<&'static str> {
    if code == "evidence" {
        return Some("evidence");
    }
    if code != "not-ready" {
        return None;
    }
    let plan_step = matches!(step, "plan" | "questions" | "plan-approval");
    // The causes of [`CAUSES`] come first, most specific first. Every other cause of
    // [`CHECK_CAUSES`] follows, so the settler sees each failed check cause.
    CAUSES
        .iter()
        .map(|(cause, _)| *cause)
        .chain(CHECK_CAUSES.iter().copied())
        .filter(|cause| *cause != "evidence" && (plan_step || *cause != "plan-rules"))
        .find(|cause| adlc_packs::trace::noted(cause))
}

/// What went wrong, as a clause for the owner, for a cause of [`CAUSES`].
pub(crate) fn cause_clause(cause: Option<&str>) -> Option<&'static str> {
    let cause = cause?;
    CAUSES
        .iter()
        .find(|(known, _)| *known == cause)
        .map(|(_, clause)| *clause)
}

/// The first sentence of a handover after the step's last try: the step and why it stopped.
pub(crate) fn tries_sentence(step: &str, cause: Option<&str>, tries: u32) -> String {
    match cause_clause(cause) {
        Some(clause) => {
            format!("The agent could not finish step `{step}` after {tries} tries: {clause}.")
        }
        None => format!("The agent could not finish step `{step}` after {tries} tries."),
    }
}

/// The facts of the refusal of the current request at `step`, for the owner's handover.
/// `owner_fix` is what only the owner can do about it.
pub(crate) fn facts_now(
    top: &Path,
    run_dir: &Path,
    step: &str,
    code: &str,
    owner_fix: Option<String>,
    now: u64,
) -> RefusalFacts {
    let cause = refusal_cause(step, code);
    let runs = adlc_packs::trace::failed_runs();
    let mut logs: Vec<String> = Vec::new();
    for run in &runs {
        let Some(log) = run.log.as_deref().filter(|log| log.is_file()) else {
            continue;
        };
        let shown = log
            .strip_prefix(top)
            .unwrap_or(log)
            .display()
            .to_string()
            .replace('\\', "/");
        if !logs.contains(&shown) {
            logs.push(shown);
        }
    }
    let longest = runs
        .iter()
        .filter(|run| plain(&run.command))
        .max_by_key(|run| run.took);
    let tests = if cause.is_some_and(|cause| OUTPUT_CAUSES.contains(&cause)) {
        failed_tests_on_head(top, run_dir, step)
    } else {
        Vec::new()
    };
    RefusalFacts {
        cause: cause.map(str::to_owned),
        at: now,
        tree: adlc_packs::changes::checkout_fingerprint_in(top, Some(run_dir)),
        ignored: ignored_digest(top, run_dir),
        owner_fix,
        tests,
        logs,
        command: longest.map(|run| run.command.clone()),
        command_ms: longest.map(|run| u64::try_from(run.took.as_millis()).unwrap_or(u64::MAX)),
    }
}

/// A digest of the local files that git ignores in the checkout at `top`, without the run
/// files, the packs' dependency and cache folders, tool-owned folders and the entries of the
/// run's ignore baseline. A test command can read such files, so the repeat guards compare it
/// with the checkout (contract §7.2, "Rules for `done`: an unchanged repeat"). `None` when
/// ADLC cannot read them: the guards then run the checks.
pub(crate) fn ignored_digest(top: &Path, run_dir: &Path) -> Option<String> {
    adlc_evidence::ignore_baseline::local_ignored_digest(
        top,
        Some(run_dir),
        &adlc_packs::manifest::local_caches(),
    )
}

/// The failed tests that the run folder's record names for `step` on the current HEAD.
fn failed_tests_on_head(top: &Path, run_dir: &Path, step: &str) -> Vec<String> {
    let Some(record) = adlc_packs::failed_tests::last(run_dir) else {
        return Vec::new();
    };
    let head = adlc_evidence::subject(top, "HEAD", None)
        .ok()
        .map(|subject| subject.git_tree);
    if record["step"] != step || head.is_none() || record["tree"].as_str() != head.as_deref() {
        return Vec::new();
    }
    let mut tests: Vec<String> = Vec::new();
    for name in record["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|command| command["tests"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
    {
        if !tests.iter().any(|known| known == name) {
            tests.push(name.to_owned());
        }
    }
    tests
}

/// A command or name that fits in backticks on one line.
pub(crate) fn plain(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 300
        && !text.contains('`')
        && !text.chars().any(char::is_control)
}

/// A duration for the owner: seconds under a minute, else whole minutes.
fn took_text(ms: u64) -> String {
    let secs = ms / 1000;
    if secs < 60 {
        format!("{secs} s")
    } else {
        format!("{} min", (secs + 30) / 60)
    }
}

/// How long ago `at` was, for the owner.
pub(crate) fn ago_text(at: u64, now: u64) -> String {
    let secs = now.saturating_sub(at) / 1000;
    if secs < 60 {
        "less than a minute ago".into()
    } else {
        format!("{} min ago", secs / 60)
    }
}

/// The owner's handover question for a refusal with `message` and `facts`, as a shaped note.
/// `intro` is the cause sentence. `retry` says what the `retry` reply does; the details add
/// the command that it runs again and how long that took last time. Agent text is never part
/// of the note.
pub(crate) fn question_note(
    intro: &str,
    message: &str,
    facts: &RefusalFacts,
    retry: &str,
) -> crate::owner_message::OwnerNote {
    let cause = facts.cause.as_deref();
    crate::owner_message::OwnerNote::new(crate::owner_message::headline_for_cause(cause))
        .line(crate::owner_message::cause_line(cause))
        .line(crate::owner_message::safe_line())
        .reply("retry")
        .detail(legacy_question(intro, message, facts, retry))
        .finish("handover.question")
}

/// The owner's handover question for a refusal with `message` and `facts`.
pub(crate) fn question(intro: &str, message: &str, facts: &RefusalFacts, retry: &str) -> String {
    question_note(intro, message, facts, retry).render()
}

/// The old handover text, kept as the details of a shaped owner note.
fn legacy_question(intro: &str, message: &str, facts: &RefusalFacts, retry: &str) -> String {
    let retry = match (&facts.command, facts.command_ms) {
        (Some(command), Some(ms)) if plain(command) => format!(
            "{retry} Retry runs `{command}` again. It took {} last time.",
            took_text(ms)
        ),
        _ => retry.to_owned(),
    };
    let output = facts
        .cause
        .as_deref()
        .is_some_and(|cause| OUTPUT_CAUSES.contains(&cause));
    let fix = facts.owner_fix.as_deref().unwrap_or_default();
    if !output {
        return legacy_owner_text(intro, message, fix, &retry);
    }
    let mut text = format!("{intro}\n");
    let names: Vec<&String> = facts.tests.iter().filter(|name| plain(name)).collect();
    if !names.is_empty() {
        let shown: Vec<String> = names
            .iter()
            .take(TESTS_SHOWN)
            .map(|name| format!("`{name}`"))
            .collect();
        let more = names.len().saturating_sub(TESTS_SHOWN);
        let more = if more > 0 {
            format!(", and {more} more")
        } else {
            String::new()
        };
        text.push_str(&format!("\nFailed tests: {}{more}.\n", shown.join(", ")));
    }
    let (lines, left_out) = excerpt(message);
    if !lines.is_empty() {
        let heading = if left_out > 0 {
            format!("The last {} lines of the output:", lines.len())
        } else {
            "Output:".to_owned()
        };
        text.push_str(&format!(
            "\n{heading}\n\n{}\n",
            text_block(&lines.join("\n"))
        ));
    }
    for log in facts.logs.iter().filter(|log| plain(log)) {
        text.push_str(&format!("\nFull log: `{log}`.\n"));
    }
    if fix.contains('\n') {
        text.push_str(&format!("\nFix:\n\n{fix}\n"));
    } else if !fix.is_empty() {
        text.push_str(&format!("\nFix: {fix}\n"));
    }
    text.push_str(&format!(
        "\nReply with one choice:\n\n- `retry`: {retry}\n- `stop`: end the run."
    ));
    text
}

/// A shaped note for a refusal, with no action, and the old report as its details.
pub(crate) fn report_note(
    intro: &str,
    message: &str,
    facts: &RefusalFacts,
) -> crate::owner_message::OwnerNote {
    let cause = facts.cause.as_deref();
    crate::owner_message::OwnerNote::new(crate::owner_message::headline_for_cause(cause))
        .line(crate::owner_message::cause_line(cause))
        .line(crate::owner_message::safe_line())
        .detail(legacy_report(intro, message, facts))
        .finish("unresolved.report")
}

/// The text of [`question`] without its choices, for a failure that the owner reads but does
/// not answer.
fn legacy_report(intro: &str, message: &str, facts: &RefusalFacts) -> String {
    let text = legacy_question(intro, message, facts, "");
    match text.find(CHOICES) {
        Some(at) => text[..at].trim_end().to_owned(),
        None => text,
    }
}

/// The line that starts the choices of a handover text.
const CHOICES: &str = "\nReply with one choice:";

/// The last [`EXCERPT_LINES`] lines of a refusal message that say something about the
/// failure, and how many such lines are left out. Passing tests, slow-test notes, signing
/// notes and the lines that only list failed tests or point to their record are left out.
pub(crate) fn excerpt(message: &str) -> (Vec<&str>, usize) {
    let kept: Vec<&str> = message
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .filter(|line| {
            let trimmed = line.trim();
            let passed = trimmed.starts_with("test ") && trimmed.ends_with(" ... ok");
            let noise = trimmed.contains("has been running for over 60 seconds")
                || [
                    "Signing file ",
                    "[Left out ",
                    "Failed tests of `",
                    "ADLC saved the failed tests",
                ]
                .iter()
                .any(|start| trimmed.starts_with(start));
            !trimmed.is_empty() && !passed && !noise
        })
        .collect();
    let left_out = kept.len().saturating_sub(EXCERPT_LINES);
    (kept[left_out..].to_vec(), left_out)
}

/// The sentence that dates a quoted refusal and says whether the checkout changed since.
pub(crate) fn since_text(facts: &RefusalFacts, current: Option<&str>, now: u64) -> String {
    let when = format!("ADLC refused it {}.", ago_text(facts.at, now));
    match (facts.tree.as_deref(), current) {
        (Some(then), Some(now)) if then == now => {
            format!("{when} HEAD and the working tree did not change since then.")
        }
        (Some(_), Some(_)) => format!("{when} HEAD or the working tree changed since then."),
        _ => when,
    }
}

/// The owner's text for a handover question, as a shaped note.
///
/// `problems` and `fixes` hold one item per line. When both have the same
/// number of lines and no fix repeats, each problem gets its own fix. One fix
/// for a message of several lines, such as a program's output, keeps the
/// message whole in a text block. Otherwise the text lists the problems, then
/// each different fix once. `retry` says what the `retry` reply does.
pub(crate) fn owner_text(intro: &str, problems: &str, fixes: &str, retry: &str) -> String {
    owner_text_note(intro, problems, fixes, retry).render()
}

/// The shaped owner note of [`owner_text`].
pub(crate) fn owner_text_note(
    intro: &str,
    problems: &str,
    fixes: &str,
    retry: &str,
) -> crate::owner_message::OwnerNote {
    crate::owner_message::OwnerNote::new("ADLC needs your decision.")
        .line(crate::owner_message::cause_line(None))
        .line(crate::owner_message::safe_line())
        .reply("retry")
        .detail(legacy_owner_text(intro, problems, fixes, retry))
        .finish("handover.owner_text")
}

/// The old owner text, kept as the details of a shaped owner note.
fn legacy_owner_text(intro: &str, problems: &str, fixes: &str, retry: &str) -> String {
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
    } else if fixes.is_empty() {
        // Only the owner's fix is shown. Without one, the problems stand alone.
        if !lines_of_problems.is_empty() {
            text.push('\n');
            for problem in &lines_of_problems {
                text.push_str(&format!("- {problem}\n"));
            }
        }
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
/// A refusal before ADLC counts a try, such as `uncommitted-changes`, saves no state, but
/// its request and reply reach `log.jsonl`. The read looks back from the end of the log and
/// stops at the first accepted reply that names another step and at the owner's last answer to
/// this step's handover, so only a refusal since then counts. An
/// unreadable log reads as no refusal.
pub(crate) fn latest_done_refusal(dir: &Path, step: &str) -> Option<(String, String, u64)> {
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
            return Some((
                message.to_owned(),
                next.to_owned(),
                line["ts"].as_u64().unwrap_or_default(),
            ));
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

/// The adapter's reply limit for a request without a work frame (§8, "Reply limits").
pub(crate) const REPLY_LIMIT_MS: u64 = 10_000;

/// Whether the agent of `session` was blocked since its last reminder: ADLC refused one of
/// its calls other than `done` for a cause that is not an owner decision, or one such call took longer than the adapter's reply limit.
/// Such a turn end spends no reminder (contract §7.2, "Rules for `done`: turn end"). A refused
/// `done` keeps its own try count.
pub(crate) fn blocked_since_last_nudge(log: &str, session: &str) -> bool {
    for line in log_lines(log) {
        let request = &line["request"];
        if request["session"].as_str() != Some(session) {
            continue;
        }
        let op = request["op"].as_str().unwrap_or_default();
        if op == "turn-ended" && line["reply"]["nudge"].is_string() {
            return false;
        }
        if !VERBS.contains(&op) || op == "done" {
            continue;
        }
        // An owner decision has its own timed hold, so it does not block here.
        let refused = line["reply"]["ok"] == false
            && !line["cause"]
                .as_str()
                .is_some_and(|cause| OWNER_DECISIONS.contains(&cause));
        let missed = line["ms"].as_u64().is_some_and(|ms| ms > REPLY_LIMIT_MS);
        if refused || missed {
            return true;
        }
    }
    false
}

/// `text` in a fenced text block that no backtick run inside it can close.
pub(crate) fn text_block(text: &str) -> String {
    let fence = "`".repeat(longest_backtick_run(text).max(2) + 1);
    format!("{fence}text\n{}\n{fence}", text.trim_matches('\n'))
}

fn longest_backtick_run(text: &str) -> usize {
    text.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

/// The owner's handover text for the mutation runaway pause, as a shaped note.
#[allow(dead_code)]
pub(crate) fn mutation_runaway(
    intro: &str,
    message: &str,
    retry: &str,
    continue_text: &str,
) -> String {
    mutation_runaway_note(intro, message, retry, continue_text).render()
}

/// The shaped owner note of [`mutation_runaway`].
pub(crate) fn mutation_runaway_note(
    intro: &str,
    message: &str,
    retry: &str,
    continue_text: &str,
) -> crate::owner_message::OwnerNote {
    crate::owner_message::OwnerNote::new("ADLC needs your decision: the checks are slow.")
        .line(crate::owner_message::cause_line(Some("mutation-runaway")))
        .line(crate::owner_message::safe_line())
        .reply("retry")
        .detail(legacy_mutation_runaway(
            intro,
            message,
            retry,
            continue_text,
        ))
        .finish("handover.mutation_runaway")
}

fn legacy_mutation_runaway(intro: &str, message: &str, retry: &str, continue_text: &str) -> String {
    let mut summary = Vec::new();
    let mut reasons = Vec::new();
    let mut in_reasons = false;
    for line in message
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        if line == "Why it is slow:" {
            in_reasons = true;
            continue;
        }
        let item = line.strip_prefix("- ").unwrap_or(line).trim();
        if item.is_empty() {
            continue;
        }
        if in_reasons {
            reasons.push(item);
        } else {
            summary.push(item);
        }
    }
    let mut text = format!("{intro}\n");
    if !summary.is_empty() {
        text.push('\n');
        for line in summary {
            text.push_str(&format!("- {line}\n"));
        }
    }
    text.push_str(&format!(
        "\nReply with one choice:\n\n- `retry`: {retry}\n- `continue`: {continue_text}\n\n\
         Stopping the run keeps its commits and run folder on the branch, leaves mutation, review and the pull request unfinished, and certifies nothing."
    ));
    if !reasons.is_empty() {
        text.push_str("\n\nWhy it is slow:\n");
        for reason in reasons {
            text.push_str(&format!("\n- {reason}"));
        }
    }
    text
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
    fn a_refusal_names_each_check_cause_that_it_notes() {
        for cause in CHECK_CAUSES {
            let (found, _) = adlc_packs::trace::recording(|| {
                adlc_packs::trace::cause(cause);
                refusal_cause("build", "not-ready")
            });
            assert_eq!(found, Some(*cause), "{cause}");
        }
    }

    #[test]
    fn pairs_each_problem_with_its_fix() {
        let text = legacy_owner_text(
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
        let text = legacy_owner_text(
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
        let uneven = legacy_owner_text("Intro.", "One.", "Fix one.\nFix two.", "try again.");
        assert!(uneven.contains("Problems:\n\n- One.\n\nFixes:\n\n- Fix one.\n- Fix two.\n"));
    }

    #[test]
    fn keeps_program_output_whole_under_one_fix() {
        let output = "git push failed: error.\n ! [rejected] main\nhint: use ``` here";
        let text = legacy_owner_text("Intro.", output, "Fix the git error.", "try again.");
        assert_eq!(
            text,
            "Intro.\n\nProblem:\n\n````text\ngit push failed: error.\n ! [rejected] main\nhint: use ``` here\n````\n\n\
             Fix: Fix the git error.\n\n\
             Reply with one choice:\n\n- `retry`: try again.\n- `stop`: end the run."
        );
    }

    #[test]
    fn finds_a_listed_problem() {
        let text = legacy_owner_text("Intro.", "No command.", "Add one.", "try again.");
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
        let current = legacy_owner_text("Intro.", missing, "Add a command.", "try again.");
        let earlier = format!("Intro. The last problem: {missing}\nTo fix it: x");
        for text in [current, earlier] {
            assert!(crate::test_command::is_legacy_handover(&question(text)));
        }
        let other = legacy_owner_text("Intro.", "Other problem.", "Fix it.", "try again.");
        assert!(!crate::test_command::is_legacy_handover(&question(other)));
    }

    #[test]
    fn handover_builders_fit_the_owner_note_shape() {
        let facts = RefusalFacts::default();
        for text in [
            question("Intro.", "A check failed.", &facts, "try again."),
            owner_text("Intro.", "One.", "Fix one.", "try again."),
            mutation_runaway(
                "Mutation paused.",
                "Mutation paused before running 5 mutants.\nWhy it is slow:\n- a reason",
                "retry it.",
                "continue it.",
            ),
        ] {
            assert!(
                crate::owner_message::validate_rendered(&text).is_empty(),
                "{text}"
            );
        }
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
