//! The pull request status comment: a short Markdown step matrix (contract §10, "The
//! status comment"). The plain-text report keeps every audit line. The comment keeps one row
//! for each step, the latest result of the step, and a caveat when the step passed with one.
use crate::{checks::Waived, report};
use adlc_evidence::{Secret, Statement, StepResult};
use std::collections::BTreeSet;
use std::fmt::Write;

/// The most characters of an untrusted reason in a table cell.
const REASON: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    /// The step passed with no caveat.
    Pass,
    /// ADLC approved the plan automatically, with no caveat.
    Automatic,
    /// The step passed, and a reader should look at a caveat.
    Caveat,
    /// The step is off, did not need to run, or a waiver covers it.
    Off,
    /// The step failed or is missing.
    Fail,
}

impl Mark {
    fn symbol(self) -> &'static str {
        match self {
            Mark::Pass => "✅",
            Mark::Automatic => "☑️",
            Mark::Caveat => "⚠️",
            Mark::Off => "⚪",
            Mark::Fail => "❌",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub step: String,
    pub mark: Mark,
    pub detail: String,
}

/// What the matrix of a run that the gate checked holds. A pass without a run has none.
#[derive(Default)]
pub(crate) struct Matrix {
    pub rows: Vec<Row>,
    /// The recorded run level, such as `deep`.
    pub level: Option<String>,
    /// The repository path of `spec.md` at the head, when the file exists there.
    pub spec: Option<String>,
}

/// Frozen test files that a passing step did not prove to run.
pub(crate) struct Unproven {
    pub step: String,
    pub files: Vec<String>,
    /// The plain-text report line.
    pub line: String,
}

/// The facts of a checked run that the rows read, besides the statements.
pub(crate) struct Facts<'a> {
    /// The statements that count for the head, after a move onto a newer base.
    pub statements: &'a [Statement],
    pub required: &'a [String],
    pub waived: &'a [Waived],
    pub redactor: &'a Secret,
    pub head: &'a str,
    pub flaky: bool,
    pub known_base: bool,
    pub unproven: &'a [Unproven],
    pub changed_tests: usize,
    pub changed_checks: bool,
    pub checks_not_frozen: bool,
    pub express_approved: bool,
    pub github_approved: bool,
    pub no_test_proof: bool,
    /// The latest `test-first` passed with test-first off, and the gate accepts its evidence.
    pub test_first_off: bool,
    /// The latest `test-first` claims test-first off, and the gate refused its evidence.
    pub test_first_off_refused: bool,
    pub config_only_no_test: bool,
    pub preserved_behaviour_no_test: bool,
    pub retroactive: bool,
    pub mutation_incomplete: bool,
    pub mutation_off: bool,
    pub zero_mutants: bool,
    pub carried: bool,
}

/// The steps that the matrix shows, in the order of a run.
const ORDER: &[&str] = &[
    "plan-approval",
    "test-first",
    "base-proof",
    "build",
    "static-checks",
    "mutation",
    "review",
    "second-opinion",
    "visual-check",
    "certificate",
    "minimal",
];

/// One row for each step that the run required or recorded.
pub(crate) fn rows(facts: &Facts<'_>) -> Vec<Row> {
    ORDER
        .iter()
        .filter_map(|&step| {
            let recorded = facts
                .statements
                .iter()
                .any(|statement| statement.predicate.step == step);
            let required = facts.required.iter().any(|name| name == step);
            (recorded || required).then(|| row(step, facts))
        })
        .collect()
}

/// One row for each step of a statement that a newer writer wrote, never a pass.
pub(crate) fn newer_writer_rows(steps: &[String], fail: bool) -> Vec<Row> {
    steps
        .iter()
        .map(|step| Row {
            step: step.clone(),
            mark: if fail { Mark::Fail } else { Mark::Caveat },
            detail: "Not checked".into(),
        })
        .collect()
}

fn row(step: &str, facts: &Facts<'_>) -> Row {
    let own: Vec<&Statement> = facts
        .statements
        .iter()
        .filter(|statement| statement.predicate.step == step)
        .collect();
    let passes = own
        .iter()
        .filter(|statement| statement.predicate.result == StepResult::Pass)
        .count();
    let (mark, detail) = match own.last().map(|statement| &statement.predicate.result) {
        None => (
            Mark::Fail,
            "Missing; run this step and publish its certificate".into(),
        ),
        Some(StepResult::Fail) => (Mark::Fail, "Failed".into()),
        Some(StepResult::NeedsAttention) => (Mark::Fail, "Needs attention from a person".into()),
        Some(StepResult::NotRun { reason }) => not_run(step, reason, facts),
        Some(StepResult::Pass) => passed(step, &own, passes, facts),
    };
    Row {
        step: step.into(),
        mark,
        detail,
    }
}

fn not_run(step: &str, reason: &str, facts: &Facts<'_>) -> (Mark, String) {
    if step == "mutation" {
        if facts.mutation_incomplete {
            return (
                Mark::Caveat,
                format!(
                    "Did not complete: {}",
                    adlc_evidence::MUTATION_TOOL_ERROR_REASON
                ),
            );
        }
        if facts.mutation_off {
            return (Mark::Off, "Disabled".into());
        }
    }
    let why = report::quoted(&facts.redactor.scrub(reason), REASON);
    if let Some(waiver) = facts.waived.iter().find(|waiver| waiver.step == step) {
        let by = if waiver.grant.is_some() {
            "the human gate policy"
        } else {
            "a person"
        };
        return (Mark::Off, format!("Waived by {by}: {why}"));
    }
    if facts.required.iter().any(|name| name == step) {
        (
            Mark::Fail,
            format!("Did not run and no one waived it: {why}"),
        )
    } else {
        (Mark::Off, format!("Did not run: {why}"))
    }
}

fn passed(step: &str, own: &[&Statement], passes: usize, facts: &Facts<'_>) -> (Mark, String) {
    let mut caveats: Vec<String> = Vec::new();
    let mut off = None;
    let mut automatic = false;
    let base = match step {
        "plan-approval" => plan_approval(facts, &mut caveats, &mut automatic),
        "test-first" => {
            if facts.test_first_off_refused {
                return (
                    Mark::Fail,
                    "Claims test-first off, but the gate refused the claim".into(),
                );
            }
            if facts.test_first_off {
                off = Some("Off for this run; the builder wrote the tests at build".to_string());
            }
            test_first(facts, &mut caveats)
        }
        "base-proof" => base_proof(facts),
        "build" | "static-checks" => {
            let runs = if passes > 1 {
                format!("Passed ({passes} runs)")
            } else {
                "Passed".into()
            };
            let files: BTreeSet<&String> = facts
                .unproven
                .iter()
                .filter(|record| record.step == step)
                .flat_map(|record| &record.files)
                .collect();
            if !files.is_empty() {
                caveats.push(format!(
                    "{} test-first {} ran by exit code only (no per-file report)",
                    files.len(),
                    if files.len() == 1 { "file" } else { "files" }
                ));
            }
            if step == "build" {
                if facts.flaky {
                    caveats.push("a flaky test passed on a retry".into());
                }
                if facts.known_base {
                    caveats.push("tests that fail on the run base also fail here".into());
                }
                if facts.changed_checks {
                    caveats.push("the Appendix checks differ from the approved checks".into());
                }
            }
            runs
        }
        "mutation" => {
            if facts.zero_mutants {
                off = Some("Passed with 0 mutants; no mutant tested the tests".to_string());
            }
            "Passed".into()
        }
        "review" | "second-opinion" => review(own, passes, facts, &mut caveats, &mut off),
        "certificate" => {
            let short = facts.head.get(..7).unwrap_or(facts.head);
            if facts.carried {
                format!("Valid on `{short}` (carried through conflict resolution)")
            } else {
                format!("Valid on `{short}`")
            }
        }
        _ => "Passed".into(),
    };
    if let Some(detail) = off {
        return (Mark::Off, detail);
    }
    if caveats.is_empty() {
        (
            if automatic {
                Mark::Automatic
            } else {
                Mark::Pass
            },
            base,
        )
    } else {
        (Mark::Caveat, format!("{base}, but {}", caveats.join("; ")))
    }
}

fn plan_approval(facts: &Facts<'_>, caveats: &mut Vec<String>, automatic: &mut bool) -> String {
    if facts.checks_not_frozen {
        caveats
            .push("the gate did not compare the Appendix checks with the approved checks".into());
    }
    if facts.express_approved || facts.github_approved {
        *automatic = true;
        "Approved automatically".into()
    } else {
        "Approved by a person".into()
    }
}

fn test_first(facts: &Facts<'_>, caveats: &mut Vec<String>) -> String {
    if facts.changed_tests > 0 {
        caveats.push(format!(
            "{} {} changed after test-first; review with the change",
            facts.changed_tests,
            if facts.changed_tests == 1 {
                "test"
            } else {
                "tests"
            }
        ));
    }
    if facts.no_test_proof {
        "Passed; no failing test was needed".into()
    } else if facts.config_only_no_test || facts.preserved_behaviour_no_test {
        "No new test was needed for this approved change".into()
    } else {
        "Tests written before build".into()
    }
}

fn base_proof(facts: &Facts<'_>) -> String {
    if facts.config_only_no_test {
        "No new test was needed for this approved config-only change".into()
    } else if facts.preserved_behaviour_no_test {
        "No new test was needed; the base tests ran for this approved change".into()
    } else if facts.retroactive {
        "Tests proved against the base".into()
    } else {
        "Passed".into()
    }
}

fn review(
    own: &[&Statement],
    passes: usize,
    facts: &Facts<'_>,
    caveats: &mut Vec<String>,
    off: &mut Option<String>,
) -> String {
    let passing: Vec<&&Statement> = own
        .iter()
        .filter(|statement| statement.predicate.result == StepResult::Pass)
        .collect();
    let (mut confirmed, mut dismissed, mut person, mut follow_ups) = (0u64, 0u64, 0u64, 0u64);
    for reviewer in passing
        .iter()
        .flat_map(|statement| &statement.predicate.reviewers)
    {
        confirmed += u64::from(reviewer.confirmed);
        dismissed += u64::from(reviewer.dismissed);
        person += u64::from(reviewer.needs_person);
        follow_ups += u64::from(reviewer.follow_ups);
    }
    let autofix = own.last().and_then(|statement| {
        statement
            .predicate
            .evidence
            .iter()
            .find_map(|entry| entry.name.strip_prefix(adlc_evidence::AUTOFIX_EVIDENCE))
    });
    let mut text = format!("{passes} {}", if passes == 1 { "round" } else { "rounds" });
    if let Some(level) = autofix {
        text.push_str(&format!(
            " (autofix {})",
            report::quoted(&facts.redactor.scrub(level), 40)
        ));
    }
    if own
        .iter()
        .all(|statement| statement.predicate.reviewers.is_empty())
    {
        text.push_str(" · no reviewer listed");
    } else {
        let mut counts = vec![
            format!("{confirmed} confirmed"),
            format!("{dismissed} dismissed"),
        ];
        if person > 0 {
            counts.push(format!("{person} need a person"));
        }
        if follow_ups > 0 {
            counts.push(format!(
                "{follow_ups} {}",
                if follow_ups == 1 {
                    "follow-up"
                } else {
                    "follow-ups"
                }
            ));
        }
        text.push_str(&format!(" · {}", counts.join(", ")));
    }
    let mut seen = BTreeSet::new();
    for statement in &passing {
        for value in &statement.predicate.missing_capabilities {
            if !seen.insert(value.as_str()) {
                continue;
            }
            match capability(value, facts) {
                Capability::Routine => {}
                Capability::Caveat(note) => caveats.push(note),
                Capability::Skipped(note) => *off = Some(note),
            }
        }
    }
    text
}

enum Capability {
    /// A virtual model alias or a harness route. The plain-text report keeps it.
    Routine,
    Caveat(String),
    Skipped(String),
}

fn capability(value: &str, facts: &Facts<'_>) -> Capability {
    match value {
        "reviewer-family-proof" | "second-opinion-family-proof" | "reviewer-model-proof" => {
            Capability::Routine
        }
        "reviewer-other-family" => {
            Capability::Caveat("a reviewer used the builder's model family, or its model is unknown".into())
        }
        "second-opinion-third-family" => Capability::Caveat(
            "the second opinion used a reviewer's model family, so it is not independent".into(),
        ),
        "fix-review" => Capability::Caveat("a fixer changed code after the last reviewer round".into()),
        "fix-reverted" => Capability::Caveat(
            "a review fix failed its checks and ADLC reverted it; the pull request lists its findings as not fixed".into(),
        ),
        "round-scoped" => Capability::Skipped(
            "Skipped on this feedback round: the change was not deep and carried no risk; an earlier second opinion read the pull request".into(),
        ),
        other => Capability::Caveat(format!(
            "unknown missing capability {}",
            report::name(&facts.redactor.scrub(other))
        )),
    }
}

/// One root cause in the comment's root cause table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Cause {
    pub root: String,
    pub action: String,
    /// Steps that the cause names; their rows never show a pass.
    pub steps: Vec<String>,
    /// Whether the cause fails the gate rather than warns.
    pub fail: bool,
}

fn steps_in(text: &str) -> Vec<String> {
    ORDER
        .iter()
        .filter(|step| text.contains(&format!("`{step}`")))
        .map(|step| (*step).to_string())
        .collect()
}

fn classify(line: &str) -> (String, String) {
    let lower = line.to_ascii_lowercase();
    let known = if lower.contains("producer disclosure") {
        Some((
            "An unofficial adlc-next build wrote statements",
            "Ask your agent to update adlc-next to a published release, then certify in a new run.",
        ))
    } else if lower.contains("broad tests") || lower.contains("ci check") {
        Some((
            "The certificate leaves the broad tests to CI",
            "Ask your agent to run the broad tests in a new run, or fix the base CI check setting.",
        ))
    } else if lower.contains("feedback round") && lower.contains("plan") {
        Some((
            "A feedback round changed the plan without the owner's approval",
            "Ask your agent to get the owner's approval for the revised plan, or restore the plan files.",
        ))
    } else if lower.contains("round-scoped") {
        Some((
            "A feedback round skipped a second opinion that it needed",
            "Ask your agent to reopen the run so the second opinion runs.",
        ))
    } else if lower.contains("parent branch")
        || lower.contains("parent pull request")
        || lower.contains("parent's commits")
    {
        Some((
            "The pull request still carries its parent branch",
            "Ask your agent to merge the parent pull request, then restack this branch.",
        ))
    } else if lower.contains("links.stack")
        || lower.contains("ticket.json")
        || lower.contains("changed ticket")
        || lower.contains("run folder")
    {
        Some((
            "The pull request does not hold one valid ADLC run",
            "Ask your agent to keep one run on this branch and rebase it onto the base.",
        ))
    } else if lower.contains("tests changed") || lower.contains("test changed") {
        Some((
            "A test changed outside the approved test-first step",
            "Ask your agent to review the test change with the change, or restore the test.",
        ))
    } else if lower.contains("human gate")
        || lower.contains("grant")
        || lower.contains("approval")
        || lower.contains("policy")
        || lower.contains("person must approve")
        || lower.contains("owner")
    {
        Some((
            "A human gate or approval rule did not pass",
            "Ask your agent to get the owner's approval in a new run.",
        ))
    } else if lower.contains("certificate")
        || lower.contains("statement")
        || lower.contains("patch id")
        || lower.contains("subject")
        || lower.contains("missing")
        || lower.contains("required")
    {
        Some((
            "The ADLC run is missing a required step or does not match the change",
            "Ask your agent to finish the run on this change and certify again.",
        ))
    } else {
        None
    };
    match known {
        Some((root, action)) => (root.to_string(), action.to_string()),
        None => (
            line.to_string(),
            "Ask your agent to fix this finding and run the gate again.".to_string(),
        ),
    }
}

/// First violation or finding of each known root cause, in order.
pub(crate) fn causes(blocking: &[String], fail: bool) -> Vec<Cause> {
    let mut out: Vec<Cause> = Vec::new();
    for line in blocking {
        let (root, action) = classify(line);
        let steps = steps_in(line);
        if let Some(cause) = out
            .iter_mut()
            .find(|cause| cause.root == root && cause.action == action)
        {
            for step in steps {
                if !cause.steps.contains(&step) {
                    cause.steps.push(step);
                }
            }
        } else {
            out.push(Cause {
                root,
                action,
                steps,
                fail,
            });
        }
    }
    out
}

/// Everything that the comment shows besides the matrix.
pub(crate) struct Parts<'a> {
    pub verdict: &'a crate::Verdict,
    /// Violations first, then findings.
    pub blocking: &'a [String],
    pub matrix: &'a Matrix,
    /// The web address of `spec.md`, when the host gives one.
    pub spec_url: Option<String>,
    /// The web address of the certified commit, when the host gives one.
    pub commit_url: Option<String>,
    pub human_gates: Option<String>,
    /// The extra bullets that apply to the run: stacked, unsigned, retroactive and so on.
    pub notes: Vec<String>,
    /// Disclosure lines, folded in the comment.
    pub disclosures: Vec<String>,
    /// The one line that explains a pass without a run: a bot account or an exempt path.
    pub no_run: Option<String>,
}

/// A table cell: untrusted text cannot break the row.
fn cell(text: &str) -> String {
    text.replace('|', "\\|").replace(['\n', '\r'], " ")
}

/// The certificate off the head commit as a link when the host gives one.
fn certificate(detail: &str, url: Option<&str>) -> String {
    let Some(url) = url else {
        return detail.to_string();
    };
    let Some(start) = detail.find('`') else {
        return detail.to_string();
    };
    let Some(length) = detail[start + 1..].find('`') else {
        return detail.to_string();
    };
    let end = start + 1 + length;
    let short = &detail[start + 1..end];
    if short.is_empty() {
        return detail.to_string();
    }
    format!(
        "{}[{}]({url}){}",
        &detail[..start],
        short,
        &detail[end + 1..]
    )
}

/// The Markdown comment. Line 1 is the marker, so the next run edits the comment in place.
pub(crate) fn comment(parts: &Parts<'_>) -> String {
    use crate::Verdict;
    let verdict = match parts.verdict {
        Verdict::Pass | Verdict::Eval | Verdict::Off => "✅ **Passed**",
        Verdict::Warn => "⚠️ **Passed with warnings**",
        Verdict::Fail => "❌ **Failed**",
        Verdict::Refused => "❌ **Refused**",
    };
    let mut out = format!("{}\n### 🧭 ADLC\n\n{verdict}\n", crate::comment::MARKER);
    if let Some(line) = &parts.no_run {
        let _ = write!(out, "\n{line}\n");
    }
    let level = parts.matrix.level.as_ref().map(|level| {
        let filled = match level.as_str() {
            "quick" => 1,
            "light" => 2,
            "full" => 3,
            _ => 4,
        };
        let dots = format!("{}{}", "●".repeat(filled), "○".repeat(4 - filled));
        let spec = match (&parts.matrix.spec, &parts.spec_url) {
            (Some(_), Some(url)) => format!(" · [Spec]({url})"),
            _ => String::new(),
        };
        format!("**Level:** {level} {dots}{spec}")
    });
    let mut bullets = Vec::new();
    if let Some(gates) = &parts.human_gates {
        bullets.push(format!("**Human gates:** {gates}"));
    }
    bullets.extend(parts.notes.iter().cloned());
    if level.is_some() || !bullets.is_empty() {
        out.push('\n');
        if let Some(level) = level {
            let _ = writeln!(out, "- {level}");
        }
        for bullet in bullets {
            let _ = writeln!(out, "- {}", bullet.replace('\n', " "));
        }
    }
    let fail = matches!(parts.verdict, Verdict::Fail | Verdict::Refused);
    let causes = causes(parts.blocking, fail);
    out.push_str("\n| Root cause | What to do |\n| --- | --- |\n");
    if causes.is_empty() {
        out.push_str("| No problems found | Nothing |\n");
    } else {
        for cause in &causes {
            let _ = writeln!(out, "| {} | {} |", cell(&cause.root), cell(&cause.action));
        }
    }
    if !parts.matrix.rows.is_empty() {
        out.push_str("\n| Check | Result | Details |\n| --- | :---: | --- |\n");
        for row in &parts.matrix.rows {
            let named: Vec<&Cause> = causes
                .iter()
                .filter(|cause| cause.steps.iter().any(|step| step == &row.step))
                .collect();
            let mark = if !named.is_empty()
                && matches!(row.mark, Mark::Pass | Mark::Automatic | Mark::Caveat)
            {
                if named.iter().any(|cause| cause.fail) {
                    Mark::Fail
                } else {
                    Mark::Caveat
                }
            } else {
                row.mark
            };
            let detail = if row.step == "certificate" && matches!(mark, Mark::Pass | Mark::Caveat) {
                certificate(&row.detail, parts.commit_url.as_deref())
            } else {
                row.detail.clone()
            };
            let _ = writeln!(
                out,
                "| `{}` | {} | {} |",
                cell(&row.step),
                mark.symbol(),
                cell(&detail)
            );
        }
    }
    if !parts.disclosures.is_empty() {
        out.push_str("\n<details><summary>Disclosures</summary>\n\n");
        for line in &parts.disclosures {
            let _ = writeln!(out, "- {}", line.replace('\n', " "));
        }
        out.push_str("\n</details>\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Verdict;
    use serde_json::{Value, json};

    type Tweak = fn(&mut Facts<'_>);
    type RowCase<'a> = (
        &'a str,
        Vec<Statement>,
        Vec<&'a str>,
        Tweak,
        Vec<(&'a str, Mark, &'a str)>,
    );
    type LayoutCase<'a> = (
        Verdict,
        &'a [String],
        &'a Matrix,
        Option<&'a str>,
        Vec<&'a str>,
        Vec<&'a str>,
    );

    fn statement(step: &str, result: Value, extra: Value) -> Statement {
        let mut predicate = json!({
            "ticket": "t", "step": step, "signals": [], "reviewers": [],
            "missingCapabilities": [], "evidence": [],
            "tool": {"version": "0", "policy": null}, "previous": null,
            "time": "2026-01-01T00:00:00Z",
        });
        for (key, value) in result
            .as_object()
            .unwrap()
            .iter()
            .chain(extra.as_object().unwrap())
        {
            predicate[key] = value.clone();
        }
        serde_json::from_value(json!({
            "_type": "x", "subject": [], "predicateType": "x", "predicate": predicate,
        }))
        .unwrap()
    }

    fn pass(step: &str, extra: Value) -> Statement {
        statement(step, json!({"result": "pass"}), extra)
    }

    fn reviewer(confirmed: u32, dismissed: u32, follow_ups: u32) -> Value {
        json!({"id": "r", "model": "m/x", "confirmed": confirmed, "dismissed": dismissed,
            "needsPerson": 0, "followUps": follow_ups})
    }

    fn facts<'a>(
        statements: &'a [Statement],
        required: &'a [String],
        redactor: &'a Secret,
    ) -> Facts<'a> {
        Facts {
            statements,
            required,
            waived: &[],
            redactor,
            head: "0ae00ea1234",
            flaky: false,
            known_base: false,
            unproven: &[],
            changed_tests: 0,
            changed_checks: false,
            checks_not_frozen: false,
            express_approved: false,
            github_approved: false,
            no_test_proof: false,
            test_first_off: false,
            test_first_off_refused: false,
            config_only_no_test: false,
            preserved_behaviour_no_test: false,
            retroactive: false,
            mutation_incomplete: false,
            mutation_off: false,
            zero_mutants: false,
            carried: false,
        }
    }

    /// Each case: the statements, a change to the facts, and the rows that the matrix shows.
    #[test]
    fn rows_summarise_each_step_once() {
        let redactor = Secret::new(String::new());
        let autofix = json!({"evidence": [{"name": "review-autofix:medium", "digest": "d"}]});
        let rounds = |step: &str| {
            (0..3)
                .map(|_| {
                    pass(
                        step,
                        json!({"reviewers": [reviewer(3, 1, 1)], "evidence": autofix["evidence"]}),
                    )
                })
                .collect::<Vec<_>>()
        };
        let unproven = vec![
            Unproven {
                step: "build".into(),
                files: vec!["a".into(), "b".into(), "c".into()],
                line: String::new(),
            },
            Unproven {
                step: "build".into(),
                files: vec!["a".into(), "b".into(), "c".into()],
                line: String::new(),
            },
        ];
        let cases: Vec<RowCase> = vec![
            (
                "six builds with unproven files make one row",
                (0..6).map(|_| pass("build", json!({}))).collect(),
                vec![],
                |_| {},
                vec![(
                    "build",
                    Mark::Caveat,
                    "Passed (6 runs), but 3 test-first files ran by exit code only (no per-file report)",
                )],
            ),
            (
                "three review rounds make one row",
                rounds("review"),
                vec![],
                |_| {},
                vec![(
                    "review",
                    Mark::Pass,
                    "3 rounds (autofix `medium`) · 9 confirmed, 3 dismissed, 3 follow-ups",
                )],
            ),
            (
                "a missing required step fails",
                vec![pass("build", json!({}))],
                vec!["build", "review"],
                |_| {},
                vec![
                    ("build", Mark::Pass, "Passed"),
                    (
                        "review",
                        Mark::Fail,
                        "Missing; run this step and publish its certificate",
                    ),
                ],
            ),
            (
                "a failed step fails",
                vec![statement("build", json!({"result": "fail"}), json!({}))],
                vec![],
                |_| {},
                vec![("build", Mark::Fail, "Failed")],
            ),
            (
                "a virtual alias is routine; a same-family reviewer is a caveat",
                vec![pass(
                    "review",
                    json!({"reviewers": [reviewer(1, 0, 0)],
                    "missingCapabilities": ["reviewer-family-proof", "reviewer-model-proof", "reviewer-other-family"]}),
                )],
                vec![],
                |_| {},
                vec![(
                    "review",
                    Mark::Caveat,
                    "1 round · 1 confirmed, 0 dismissed, but a reviewer used the builder's model family, or its model is unknown",
                )],
            ),
            (
                "a round-scoped second opinion is off",
                vec![pass(
                    "second-opinion",
                    json!({"reviewers": [reviewer(0, 0, 0)], "missingCapabilities": ["round-scoped"]}),
                )],
                vec![],
                |_| {},
                vec![(
                    "second-opinion",
                    Mark::Off,
                    "Skipped on this feedback round: the change was not deep and carried no risk; an earlier second opinion read the pull request",
                )],
            ),
            (
                "mutation off and zero mutants are off",
                vec![statement(
                    "mutation",
                    json!({"result": "not-run", "reason": "r"}),
                    json!({}),
                )],
                vec![],
                |facts| facts.mutation_off = true,
                vec![("mutation", Mark::Off, "Disabled")],
            ),
            (
                "a test-first pass with test-first off is off",
                vec![pass("test-first", json!({}))],
                vec![],
                |facts| facts.test_first_off = true,
                vec![(
                    "test-first",
                    Mark::Off,
                    "Off for this run; the builder wrote the tests at build",
                )],
            ),
            (
                "a refused test-first off claim fails",
                vec![pass("test-first", json!({}))],
                vec![],
                |facts| facts.test_first_off_refused = true,
                vec![(
                    "test-first",
                    Mark::Fail,
                    "Claims test-first off, but the gate refused the claim",
                )],
            ),
            (
                "a pass with zero mutants is off",
                vec![pass("mutation", json!({}))],
                vec![],
                |facts| facts.zero_mutants = true,
                vec![(
                    "mutation",
                    Mark::Off,
                    "Passed with 0 mutants; no mutant tested the tests",
                )],
            ),
            (
                "a flaky pass and changed tests are caveats",
                vec![pass("test-first", json!({})), pass("build", json!({}))],
                vec![],
                |facts| {
                    facts.flaky = true;
                    facts.changed_tests = 2;
                },
                vec![
                    (
                        "test-first",
                        Mark::Caveat,
                        "Tests written before build, but 2 tests changed after test-first; review with the change",
                    ),
                    (
                        "build",
                        Mark::Caveat,
                        "Passed, but a flaky test passed on a retry",
                    ),
                ],
            ),
            (
                "the express lane is approved automatically, and the certificate names the head",
                vec![
                    pass("plan-approval", json!({})),
                    pass("certificate", json!({})),
                ],
                vec![],
                |facts| {
                    facts.express_approved = true;
                },
                vec![
                    ("plan-approval", Mark::Automatic, "Approved automatically"),
                    ("certificate", Mark::Pass, "Valid on `0ae00ea`"),
                ],
            ),
            (
                "the pull request author's automatic approval is approved automatically",
                vec![pass("plan-approval", json!({}))],
                vec![],
                |facts| facts.github_approved = true,
                vec![("plan-approval", Mark::Automatic, "Approved automatically")],
            ),
            (
                "an automatic approval with another caveat is a caveat",
                vec![pass("plan-approval", json!({}))],
                vec![],
                |facts| {
                    facts.express_approved = true;
                    facts.checks_not_frozen = true;
                },
                vec![(
                    "plan-approval",
                    Mark::Caveat,
                    "Approved automatically, but the gate did not compare the Appendix checks with the approved checks",
                )],
            ),
        ];
        for (name, statements, required, tweak, expected) in cases {
            let required: Vec<String> = required.into_iter().map(String::from).collect();
            let mut facts = facts(&statements, &required, &redactor);
            facts.unproven = if name.starts_with("six builds") {
                &unproven
            } else {
                &[]
            };
            tweak(&mut facts);
            let rows: Vec<(String, Mark, String)> = rows(&facts)
                .into_iter()
                .map(|row| (row.step, row.mark, row.detail))
                .collect();
            let expected: Vec<(String, Mark, String)> = expected
                .into_iter()
                .map(|(step, mark, detail)| (step.into(), mark, detail.into()))
                .collect();
            assert_eq!(rows, expected, "{name}");
        }
    }

    fn parts<'a>(verdict: &'a Verdict, blocking: &'a [String], matrix: &'a Matrix) -> Parts<'a> {
        Parts {
            verdict,
            blocking,
            matrix,
            spec_url: Some("https://example.org/spec.md".into()),
            commit_url: None,
            human_gates: Some("4 decided by a person, 0 by policy".into()),
            notes: vec![],
            disclosures: vec![],
            no_run: None,
        }
    }

    #[test]
    fn comment_layouts() {
        let matrix = Matrix {
            rows: vec![
                Row {
                    step: "build".into(),
                    mark: Mark::Fail,
                    detail: "Failed | `x`\nnext".into(),
                },
                Row {
                    step: "review".into(),
                    mark: Mark::Pass,
                    detail: "1 round".into(),
                },
            ],
            level: Some("deep".into()),
            spec: Some("spec.md".into()),
        };
        let findings = vec!["Missing passing `build` statement.".to_string()];
        let none: Vec<String> = vec![];
        let empty = Matrix::default();
        let table = "| Check | Result | Details |";
        let causes = "| Root cause | What to do |";
        // (verdict, blocking, matrix, no_run, must contain, must not contain)
        let cases: Vec<LayoutCase> = vec![
            (
                Verdict::Pass,
                &none,
                &matrix,
                None,
                vec![
                    "<!-- adlc-next:verify -->\n### 🧭 ADLC\n\n✅ **Passed**\n",
                    "- **Level:** deep ●●●● · [Spec](https://example.org/spec.md)",
                    "- **Human gates:** 4 decided by a person, 0 by policy",
                    causes,
                    "| No problems found | Nothing |",
                    table,
                    "| `build` | ❌ | Failed \\| `x` next |",
                    "| `review` | ✅ | 1 round |",
                ],
                vec!["adlc-next verify:", "Statement removal protection"],
            ),
            (
                Verdict::Fail,
                &findings,
                &matrix,
                None,
                vec![
                    "❌ **Failed**\n\n- **Level:** deep ●●●● · [Spec](https://example.org/spec.md)",
                    causes,
                    "| The ADLC run is missing a required step or does not match the change |",
                    table,
                ],
                vec![],
            ),
            (
                Verdict::Warn,
                &findings,
                &matrix,
                None,
                vec!["⚠️ **Passed with warnings**", causes],
                vec![],
            ),
            (
                Verdict::Refused,
                &findings,
                &empty,
                None,
                vec!["❌ **Refused**", causes],
                vec![table, "Human gates"],
            ),
            (
                Verdict::Pass,
                &none,
                &empty,
                Some("Every changed path matches `gate.exemptPaths`."),
                vec![
                    "✅ **Passed**\n\nEvery changed path matches `gate.exemptPaths`.\n",
                    causes,
                    "| No problems found | Nothing |",
                ],
                vec![table, "Level"],
            ),
        ];
        for (verdict, blocking, matrix, no_run, contains, absent) in cases {
            let mut parts = parts(&verdict, blocking, matrix);
            parts.no_run = no_run.map(String::from);
            if matrix.rows.is_empty() {
                parts.human_gates = None;
                parts.spec_url = None;
            }
            let body = comment(&parts);
            for text in contains {
                assert!(body.contains(text), "{text}\n{body}");
            }
            for text in absent {
                assert!(!body.contains(text), "{text}\n{body}");
            }
        }
        let light = Matrix {
            rows: vec![Row {
                step: "certificate".into(),
                mark: Mark::Pass,
                detail: "Valid on `0ae00ea` (carried through conflict resolution)".into(),
            }],
            level: Some("light".into()),
            spec: None,
        };
        let mut linked = parts(&Verdict::Warn, &findings, &light);
        linked.commit_url = Some("https://example.org/example/synthetic/commit/0ae00ea1234".into());
        linked.disclosures = vec!["Producer disclosure: local build.".into()];
        let body = comment(&linked);
        let level = "- **Level:** light ●●○○\n";
        let root = "| Root cause | What to do |";
        assert!(body.contains(level), "{body}");
        assert!(
            body.find(level).unwrap() < body.find(root).unwrap(),
            "{body}"
        );
        assert!(
            body.contains(
                "| `certificate` | ✅ | Valid on [0ae00ea](https://example.org/example/synthetic/commit/0ae00ea1234) (carried through conflict resolution) |"
            ),
            "{body}"
        );
        assert!(
            body.find(table).unwrap()
                < body
                    .find("<details><summary>Disclosures</summary>")
                    .unwrap(),
            "{body}"
        );
        assert!(
            body.contains("- Producer disclosure: local build.\n\n</details>"),
            "{body}"
        );
        let automatic = Matrix {
            rows: vec![Row {
                step: "plan-approval".into(),
                mark: Mark::Automatic,
                detail: "Approved automatically".into(),
            }],
            level: None,
            spec: None,
        };
        let mut named = parts(&Verdict::Pass, &none, &automatic);
        named.human_gates = None;
        let body = comment(&named);
        assert!(
            body.contains("| `plan-approval` | ☑️ | Approved automatically |"),
            "{body}"
        );
        let warning = vec!["A warning names `plan-approval`.".to_string()];
        let mut named = parts(&Verdict::Warn, &warning, &automatic);
        named.human_gates = None;
        let body = comment(&named);
        assert!(
            body.contains("| `plan-approval` | ⚠️ | Approved automatically |"),
            "{body}"
        );
        let failure = vec!["Missing passing `plan-approval` statement.".to_string()];
        let mut named = parts(&Verdict::Fail, &failure, &automatic);
        named.human_gates = None;
        let body = comment(&named);
        assert!(
            body.contains("| `plan-approval` | ❌ | Approved automatically |"),
            "{body}"
        );
    }

    #[test]
    fn unnamed_finding_gets_its_own_row_and_named_step_never_passes() {
        let findings = vec![
            "Missing passing `review` statement.".into(),
            "Missing passing `review` statement.".into(),
            "Synthetic obscure finding.".into(),
            "Feedback round 1 changed the covered plan without a signed plan revision before its build; ask the owner to approve the revised plan, or restore the plan files.".into(),
        ];
        let found = causes(&findings, true);
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].steps, ["review"]);
        assert_eq!(found[1].root, "Synthetic obscure finding.");
        assert_eq!(
            found[2].root,
            "A feedback round changed the plan without the owner's approval"
        );
        assert!(
            found[2].steps.is_empty(),
            "prose words name no step: {:?}",
            found[2].steps
        );
        assert!(found[0].fail && found[1].fail && found[2].fail);

        let missing = causes(
            &["Missing passing `test-first` statement.".to_string()],
            true,
        );
        assert_eq!(missing.len(), 1);
        assert_eq!(
            missing[0].root,
            "The ADLC run is missing a required step or does not match the change"
        );
        assert_eq!(missing[0].steps, ["test-first"]);
    }
}
