//! What the review steps recorded, and the capabilities that the run lacked (contract
//! §9.2, §10). The gate comment lists each passing `review` and `second-opinion`
//! statement with its reviewers, and names each `missingCapabilities` value of a passing
//! statement in a plain line. A passing `mutation` statement whose evidence records no
//! mutant gets a line too. None of these lines fails the gate.
use crate::{checks, git, report};
use adlc_evidence::{Reviewer, Secret, Statement, StepResult};
use std::path::Path;

/// The comment lines: the "Reviews" section, then one line for each distinct missing
/// capability, then the vacuous mutation line. Empty when the chain has none of them.
pub(crate) fn check(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statements: &[Statement],
    redactor: &Secret,
    mutation_incomplete: bool,
    mutation_off: bool,
) -> Vec<String> {
    let passing = || {
        statements
            .iter()
            .filter(|statement| statement.predicate.result == StepResult::Pass)
    };
    let mut lines = Vec::new();
    let reviews: Vec<String> = passing()
        .filter(|statement| {
            matches!(
                statement.predicate.step.as_str(),
                "review" | "second-opinion"
            )
        })
        .map(|statement| review(statement, redactor))
        .collect();
    if !reviews.is_empty() {
        lines.push("Reviews:".into());
        lines.extend(reviews);
    }
    let mutation_did_not_pass = mutation_incomplete
        || mutation_off
        || statements
            .iter()
            .rfind(|statement| statement.predicate.step == "mutation")
            .is_some_and(|statement| {
                matches!(statement.predicate.result, StepResult::NotRun { .. })
            });
    for statement in passing() {
        for value in &statement.predicate.missing_capabilities {
            let line = if mutation_did_not_pass && value == "fix-review" {
                "A fixer changed code after the last reviewer round. No reviewer read the fix. The build and static checks ran on it.".into()
            } else {
                capability(value, statement, redactor)
            };
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
    }
    if mutation_incomplete {
        lines.push(format!(
            "Mutation did not complete: {}",
            adlc_evidence::MUTATION_TOOL_ERROR_REASON
        ));
    } else if mutation_off {
        lines.push(format!(
            "{} No mutant tested the tests.",
            adlc_evidence::MUTATION_OFF_REASON
        ));
    } else {
        lines.extend(no_mutants(reader, top, run, statements, redactor));
    }
    lines.extend(
        ["build", "static-checks", "mutation"]
            .into_iter()
            .filter_map(|step| on_base(reader, top, run, statements, step, redactor)),
    );
    lines.extend(
        adlc_evidence::CONTINUED_FAILURE_STEPS
            .iter()
            .filter_map(|step| continued_failure(reader, top, run, statements, step, redactor)),
    );
    lines
}

/// The line of a latest check statement that failed and continued, by the owner's `continue`
/// or by ADLC flagging it (contract §10, "Continued build failures"). The statement still
/// fails the gate and the line names the failed tests.
fn continued_failure(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statements: &[Statement],
    step: &str,
    redactor: &Secret,
) -> Option<String> {
    let statement = statements
        .iter()
        .rfind(|statement| statement.predicate.step == step)?;
    if !adlc_evidence::failed_and_continued(statement) {
        return None;
    }
    let bytes = checks::evidence_blob(
        reader,
        top,
        run,
        statement,
        adlc_evidence::CONTINUED_FAILURE_EVIDENCE,
    )?;
    let record: adlc_evidence::ContinuedFailure = serde_json::from_slice(&bytes).ok()?;
    if !record.matches_statement(statement) {
        return None;
    }
    let names: Vec<String> = record
        .tests
        .iter()
        .take(NAMED_BASE_TESTS)
        .map(|name| report::name(&redactor.scrub(name)))
        .collect();
    let more = record.tests.len().saturating_sub(NAMED_BASE_TESTS);
    let detail = if names.is_empty() {
        String::new()
    } else {
        let mut tests = names.join(", ");
        if more > 0 {
            tests.push_str(&format!(" and {more} more"));
        }
        format!(
            " in {} {}: {tests}",
            record.tests.len(),
            if record.tests.len() == 1 {
                "test"
            } else {
                "tests"
            }
        )
    };
    if step == "mutation" {
        Some(format!(
            "Step `mutation` did not complete on the failed build tree{detail}; the `{}` evidence records why. The step still fails the gate.",
            adlc_evidence::CONTINUED_FAILURE_EVIDENCE,
        ))
    } else {
        Some(format!(
            "Step `{step}` failed{detail} and its failure was carried through the remaining safe phases; the `{}` evidence records the failure. The step still fails the gate.",
            adlc_evidence::CONTINUED_FAILURE_EVIDENCE,
        ))
    }
}

/// The most bytes of a `base-test-failures` record that the gate reads.
const BASE_RECORD_BYTES: usize = 1024 * 1024;

/// The record of a statement's `base-test-failures` evidence, when the blob matches the digest
/// and the record names the statement's step and tree.
fn base_record(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statement: &Statement,
) -> Option<adlc_evidence::BaseFailures> {
    let bytes = checks::evidence_blob_up_to(
        reader,
        top,
        run,
        statement,
        adlc_evidence::BASE_FAILURES_EVIDENCE,
        BASE_RECORD_BYTES,
    )
    .ok()?;
    let record: adlc_evidence::BaseFailures = serde_json::from_slice(&bytes).ok()?;
    record.matches_statement(statement).then_some(record)
}

/// A passing `build` statement that names `base-test-failures` evidence passes only with a
/// matching record (contract §10, "Tests that fail on the run base"). Each other one is a
/// finding.
pub(crate) fn base_failures(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statements: &[Statement],
    findings: &mut Vec<String>,
) {
    for statement in statements {
        if statement.predicate.step != "build"
            || statement.predicate.result != StepResult::Pass
            || !statement
                .predicate
                .evidence
                .iter()
                .any(|entry| entry.name == adlc_evidence::BASE_FAILURES_EVIDENCE)
        {
            continue;
        }
        if base_record(reader, top, run, statement).is_none() {
            findings.push(format!(
                "A passing build statement records tests that fail on the run base, but its `{}` evidence is missing, does not match its digest, or names another step or tree; publish the run's original evidence ref, then retry verify.",
                adlc_evidence::BASE_FAILURES_EVIDENCE,
            ));
        }
    }
}

/// The line of a latest `build` or `mutation` statement that failed only in tests that fail
/// the same way on the run base (contract §10, "Tests that fail on the run base"): the step,
/// the tests and the run base commit. A `build` statement with the record passes; a `mutation`
/// statement still fails the gate. Test names are untrusted text.
fn on_base(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statements: &[Statement],
    step: &str,
    redactor: &Secret,
) -> Option<String> {
    let statement = statements
        .iter()
        .rfind(|statement| statement.predicate.step == step)?;
    if !adlc_evidence::failed_on_base(statement) {
        return None;
    }
    let record = base_record(reader, top, run, statement)?;
    let mut tests: Vec<(&str, &str)> = record
        .commands
        .iter()
        .flat_map(|command| command.tests.iter())
        .map(|test| (test.target.as_str(), test.name.as_str()))
        .collect();
    tests.sort_unstable();
    tests.dedup();
    let count = tests.len();
    let mut names: Vec<String> = tests
        .iter()
        .take(NAMED_BASE_TESTS)
        .map(|(_, name)| report::name(&redactor.scrub(name)))
        .collect();
    if count > NAMED_BASE_TESTS {
        names.push(format!("and {} more", count - NAMED_BASE_TESTS));
    }
    let base = record.base.get(..7).unwrap_or(&record.base);
    let result = if step == "mutation" {
        "The step still fails the gate."
    } else {
        "The step passes with this record."
    };
    Some(format!(
        "Step `{step}` failed in {count} {} that {} the same way on the run base `{base}`: {}. ADLC ran the same command or its failed tests there; the `{}` evidence lists each test. {result}",
        if count == 1 { "test" } else { "tests" },
        if count == 1 { "fails" } else { "fail" },
        names.join(", "),
        adlc_evidence::BASE_FAILURES_EVIDENCE,
    ))
}

/// The most failed tests that the line of a step names.
const NAMED_BASE_TESTS: usize = 10;

/// One line for a review statement: its step and each reviewer with its model and counts.
/// Reviewer ids and models are untrusted text.
fn review(statement: &Statement, redactor: &Secret) -> String {
    let step = &statement.predicate.step;
    // The autofix level that the step used, from its evidence name. A statement written
    // before the level existed has none. The level is untrusted text.
    let step = match statement
        .predicate
        .evidence
        .iter()
        .find_map(|entry| entry.name.strip_prefix(adlc_evidence::AUTOFIX_EVIDENCE))
    {
        Some(level) => format!("{step} (autofix {})", report::name(&redactor.scrub(level))),
        None => step.clone(),
    };
    let reviewers = &statement.predicate.reviewers;
    if reviewers.is_empty() {
        return format!("At {step}: no reviewer listed.");
    }
    let described: Vec<String> = reviewers
        .iter()
        .map(|reviewer| reviewer_text(reviewer, redactor))
        .collect();
    format!("At {step}: {}.", described.join(", "))
}

fn reviewer_text(reviewer: &Reviewer, redactor: &Secret) -> String {
    let follow_ups = match reviewer.follow_ups {
        0 => String::new(),
        1 => ", 1 follow-up".into(),
        count => format!(", {count} follow-ups"),
    };
    let needs = if reviewer.needs_person == 1 {
        "needs"
    } else {
        "need"
    };
    format!(
        "{} on {} ({} confirmed, {} dismissed, {} {needs} a person{follow_ups})",
        report::name(&redactor.scrub(&reviewer.id)),
        report::name(&redactor.scrub(&reviewer.model)),
        reviewer.confirmed,
        reviewer.dismissed,
        reviewer.needs_person,
    )
}

/// The plain line for one `missingCapabilities` value. A value that this gate does not
/// know shows by its name, so a newer core's value is not lost.
fn capability(value: &str, statement: &Statement, redactor: &Secret) -> String {
    match value {
        "reviewer-other-family" => {
            "A reviewer used the builder's model family, or its model is unknown.".into()
        }
        "reviewer-family-proof" => "Reviewer independence rests on a virtual model alias that ADLC cannot see behind.".into(),
        "second-opinion-third-family" => {
            let families = families(statement, redactor);
            let named = if families.is_empty() {
                String::new()
            } else {
                format!(" ({})", families.join(", "))
            };
            format!(
                "The second opinion used a reviewer's model family{named}, so it is not independent of the reviewers."
            )
        }
        "second-opinion-family-proof" => {
            "Second-opinion independence rests on a virtual model alias.".into()
        }
        "reviewer-model-proof" => "A reviewer answer came through the harness route. ADLC cannot prove which model wrote it.".into(),
        "fix-review" => "A fixer changed code after the last reviewer round. No reviewer read the fix; build, the static checks and mutation checked it.".into(),
        "fix-reverted" => "A review fix failed its checks after the last try, and ADLC reverted it. The pull request lists its findings as not fixed.".into(),
        "round-scoped" => "The second opinion did not run on this feedback round: the round's change was not deep and carried no risk. An earlier second opinion read the pull request.".into(),
        other => format!(
            "Missing capability {}: this gate does not know it. A newer core may have recorded it.",
            report::name(&redactor.scrub(other))
        ),
    }
}

/// The model families of a statement's reviewers, quoted, without repeats. A family is
/// the text of the model id before its first `/`.
fn families(statement: &Statement, redactor: &Secret) -> Vec<String> {
    let mut families = Vec::new();
    for reviewer in &statement.predicate.reviewers {
        let model = reviewer.model.as_str();
        let family = model.split_once('/').map_or(model, |(family, _)| family);
        let quoted = report::name(&redactor.scrub(family));
        if !family.is_empty() && !families.contains(&quoted) {
            families.push(quoted);
        }
    }
    families
}

/// A line when the latest `mutation` statement passes and its pinned `mutation` evidence
/// records 0 selected mutants: the step checked no test against a mutant. Evidence that
/// is missing or not readable gives no line; it proves nothing either way.
pub(crate) fn no_mutants(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statements: &[Statement],
    redactor: &Secret,
) -> Option<String> {
    let mutation = statements
        .iter()
        .rfind(|statement| statement.predicate.step == "mutation")?;
    if mutation.predicate.result != StepResult::Pass {
        return None;
    }
    let bytes = checks::evidence_blob(reader, top, run, mutation, "mutation")?;
    let totals: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    (totals["selected"].as_u64() == Some(0)).then(|| {
        totals["nothingToMutate"]
            .as_str()
            .map(|notice| {
                redactor
                    .scrub(notice)
                    .chars()
                    .filter(|c| !c.is_control() && !['\u{2028}', '\u{2029}'].contains(c))
                    .map(|c| if c == '@' { '＠' } else { c })
                    .collect()
            })
            .unwrap_or_else(|| {
                "Mutation passed with 0 mutants, so it checked no test against a changed line."
                    .into()
            })
    })
}
