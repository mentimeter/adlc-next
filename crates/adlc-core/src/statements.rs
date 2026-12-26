//! Checked-step statements. The engine must record evidence before advancing.
use crate::{
    git::Repo,
    refusal::Refusal,
    state::{self, RunState},
    steps::StepTable,
};
use adlc_evidence::{
    PREDICATE_TYPE, Predicate, STATEMENT_TYPE, Statement, StepResult, Subject, Tool,
};
use serde_json::Value;
use std::path::Path;

pub(crate) fn checked(step: &str) -> bool {
    matches!(
        step,
        "test-first"
            | "base-proof"
            | "build"
            | "static-checks"
            | "mutation"
            | "review"
            | "second-opinion"
    )
}

fn failure(error: adlc_evidence::Error) -> Refusal {
    Refusal::new("evidence", error.message, error.next)
}

pub(crate) fn structured_evidence(
    top: &Path,
    run: &str,
    name: &str,
    bytes: &[u8],
) -> Result<adlc_evidence::EvidenceRef, Refusal> {
    let mut entry =
        adlc_evidence::put_evidence(top, run, adlc_evidence::EvidenceKind::TestOutput, bytes)
            .map_err(failure)?;
    entry.name = name.into();
    Ok(entry)
}

/// The latest mutation tool-error result after the current base boundary, when its bounded
/// evidence is readable and matches the statement. A later mutation result replaces it.
pub(crate) fn current_mutation_tool_error(
    top: &Path,
    run: &str,
) -> Option<adlc_evidence::MutationToolError> {
    let entries = adlc_evidence::checked_chain(top, run).ok()?;
    let statements: Vec<Statement> = entries
        .iter()
        .map(|(_, bytes)| serde_json::from_slice(bytes).ok())
        .collect::<Option<_>>()?;
    let start = adlc_evidence::after_base_move(
        statements
            .iter()
            .map(|statement| statement.predicate.step.as_str()),
    );
    let statement = statements[start..]
        .iter()
        .rev()
        .find(|statement| statement.predicate.step == "mutation")?;
    mutation_tool_error_for(top, run, statement)
}

fn mutation_tool_error_for(
    top: &Path,
    run: &str,
    statement: &Statement,
) -> Option<adlc_evidence::MutationToolError> {
    let entry = statement
        .predicate
        .evidence
        .iter()
        .find(|entry| entry.name == adlc_evidence::MUTATION_TOOL_ERROR_EVIDENCE)?;
    let bytes = crate::signals::step_evidence_bytes(top, run, entry).ok()?;
    let error: adlc_evidence::MutationToolError = serde_json::from_slice(&bytes).ok()?;
    let builtin = adlc_packs::manifest::builtin()
        .ok()?
        .iter()
        .any(|pack| pack.id == error.pack && pack.rules.is_some() && !pack.grammars.is_empty());
    (builtin
        && error.matches_statement(statement)
        && serde_json::from_slice::<Value>(&bytes).ok() == serde_json::to_value(&error).ok())
    .then_some(error)
}

/// The verified base failures of the latest `build` and the latest `mutation` statements after
/// the current base boundary, in that order, when such a statement failed with them and its
/// evidence is readable and matches it (contract §6, "Tests that fail the same way on the run
/// base"). A later result of the step replaces its record.
pub(crate) fn current_base_failures(top: &Path, run: &str) -> Vec<adlc_evidence::BaseFailures> {
    let Ok(entries) = adlc_evidence::checked_chain(top, run) else {
        return Vec::new();
    };
    let Some(statements) = entries
        .iter()
        .map(|(_, bytes)| serde_json::from_slice::<Statement>(bytes).ok())
        .collect::<Option<Vec<_>>>()
    else {
        return Vec::new();
    };
    let start = adlc_evidence::after_base_move(
        statements
            .iter()
            .map(|statement| statement.predicate.step.as_str()),
    );
    ["build", "static-checks", "mutation"]
        .into_iter()
        .filter_map(|step| {
            let statement = statements[start..]
                .iter()
                .rev()
                .find(|statement| statement.predicate.step == step)?;
            let entry = statement
                .predicate
                .evidence
                .iter()
                .find(|entry| entry.name == adlc_evidence::BASE_FAILURES_EVIDENCE)?;
            let bytes = crate::signals::step_evidence_bytes(top, run, entry).ok()?;
            let record: adlc_evidence::BaseFailures = serde_json::from_slice(&bytes).ok()?;
            record.matches_statement(statement).then_some(record)
        })
        .collect()
}

/// The latest `build`, `static-checks` and `mutation` statements after the current base
/// boundary that carry known base failures, in step order, when their evidence is readable
/// and matches them.
pub(crate) fn current_known_base_failures(
    top: &Path,
    run: &str,
) -> Vec<adlc_evidence::KnownBaseFailures> {
    let Ok(entries) = adlc_evidence::checked_chain(top, run) else {
        return Vec::new();
    };
    let Some(statements) = entries
        .iter()
        .map(|(_, bytes)| serde_json::from_slice::<Statement>(bytes).ok())
        .collect::<Option<Vec<_>>>()
    else {
        return Vec::new();
    };
    let start = adlc_evidence::after_base_move(
        statements
            .iter()
            .map(|statement| statement.predicate.step.as_str()),
    );
    ["build", "static-checks", "mutation"]
        .into_iter()
        .filter_map(|step| {
            let statement = statements[start..]
                .iter()
                .rev()
                .find(|statement| statement.predicate.step == step)?;
            let entry = statement
                .predicate
                .evidence
                .iter()
                .find(|entry| entry.name == adlc_evidence::KNOWN_BASE_FAILURES_EVIDENCE)?;
            let bytes = crate::signals::step_evidence_bytes(top, run, entry).ok()?;
            let record: adlc_evidence::KnownBaseFailures = serde_json::from_slice(&bytes).ok()?;
            record.matches_statement(statement).then_some(record)
        })
        .collect()
}

/// One test of a known-base-failure record, with its source step, log and warning notes.
fn known_test_text(failure: &adlc_evidence::KnownBaseFailure) -> String {
    let mut text = format!(
        "`{}` in `{}` (failed on the run base at `{}`, log `{}`)",
        failure.name, failure.target, failure.source_step, failure.source_log
    );
    if failure.base_run == "passed" {
        text.push_str(": the base passed it in another run");
    } else if failure.base_run == "other-lines" {
        text.push_str(": this build's base run failed it with other lines");
    }
    if failure.lines != failure.source_lines {
        text.push_str("; its failure lines differ from the run-base failure");
    }
    text
}

/// The tests of a known-base-failure record, each once, in record order.
fn known_failures(
    record: &adlc_evidence::KnownBaseFailures,
) -> Vec<&adlc_evidence::KnownBaseFailure> {
    let mut tests: Vec<&adlc_evidence::KnownBaseFailure> = Vec::new();
    for failure in record
        .commands
        .iter()
        .flat_map(|command| command.failures.iter())
    {
        if !tests
            .iter()
            .any(|known| known.target == failure.target && known.name == failure.name)
        {
            tests.push(failure);
        }
    }
    tests
}

/// The latest `build` and `mutation` statements after the current base boundary that carried
/// forward a build failure after owner `continue` (contract §6, "Build failure: fix or
/// continue"). A later result of the step replaces its record.
pub(crate) fn current_continued_failures(
    top: &Path,
    run: &str,
) -> Vec<adlc_evidence::ContinuedFailure> {
    let Ok(entries) = adlc_evidence::checked_chain(top, run) else {
        return Vec::new();
    };
    let Some(statements) = entries
        .iter()
        .map(|(_, bytes)| serde_json::from_slice::<Statement>(bytes).ok())
        .collect::<Option<Vec<_>>>()
    else {
        return Vec::new();
    };
    let start = adlc_evidence::after_base_move(
        statements
            .iter()
            .map(|statement| statement.predicate.step.as_str()),
    );
    adlc_evidence::CONTINUED_FAILURE_STEPS
        .iter()
        .filter_map(|step| {
            let statement = statements[start..]
                .iter()
                .rev()
                .find(|statement| statement.predicate.step == *step)?;
            let entry = statement
                .predicate
                .evidence
                .iter()
                .find(|entry| entry.name == adlc_evidence::CONTINUED_FAILURE_EVIDENCE)?;
            let bytes = crate::signals::step_evidence_bytes(top, run, entry).ok()?;
            let record: adlc_evidence::ContinuedFailure = serde_json::from_slice(&bytes).ok()?;
            record.matches_statement(statement).then_some(record)
        })
        .collect()
}

/// Whether the run currently has any latest `mutation` statement that failed on the run base,
/// or a latest `build` or `mutation` statement that continued with an owner-acknowledged build
/// failure. Both hold the PR as a draft and keep the gate red. A `build` that failed only on the
/// run base passes, so it holds nothing.
pub(crate) fn has_continued_failed_step(top: &Path, run: &str) -> bool {
    current_base_failures(top, run)
        .iter()
        .any(|record| record.step == "mutation")
        || current_known_base_failures(top, run)
            .iter()
            .any(|record| record.step == "mutation")
        || current_continued_failures(top, run)
            .iter()
            .any(|record| !record.flagged)
}

/// The ADLC block lines of [`current_continued_failures`], one for each failed build step.
/// The pull request never says anything about mutation, so a mutation record has no line.
pub(crate) fn continued_failure_lines(top: &Path, run: &str) -> Vec<String> {
    current_continued_failures(top, run)
        .iter()
        .filter(|record| record.step != "mutation" && !record.flagged)
        .map(continued_failure_line)
        .collect()
}

/// One short bullet for each flagged failure, as the pull request body lists it. The details
/// stay in the run report artifact.
pub(crate) fn flagged_failure_lines(top: &Path, run: &str, report: Option<&str>) -> Vec<String> {
    current_continued_failures(top, run)
        .iter()
        .filter(|record| record.flagged)
        .map(|record| match report {
            Some(url) => format!(
                "- ⚠️ [Check `{}` failed and was flagged]({url})",
                record.step
            ),
            None => format!("- ⚠️ Check `{}` failed and was flagged", record.step),
        })
        .collect()
}

/// The ADLC block line of one continued-failure step (`build` or incomplete `mutation`).
pub(crate) fn continued_failure_line(record: &adlc_evidence::ContinuedFailure) -> String {
    if record.step == "mutation" {
        return format!(
            "⚠️ Mutation did not complete: step `build` failed on this tree and continued with its failure recorded (`{}`). Mutation is incomplete, not passed.",
            adlc_evidence::CONTINUED_FAILURE_EVIDENCE
        );
    }
    let tests = if record.tests.is_empty() {
        String::new()
    } else {
        let shown: Vec<String> = record
            .tests
            .iter()
            .take(INLINE_TESTS)
            .map(|name| format!("`{name}`"))
            .collect();
        let more = match record.tests.len().saturating_sub(INLINE_TESTS) {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        format!(" in {}{more}", shown.join(", "))
    };
    format!(
        "⚠️ Build failed{tests}; the owner chose `continue` to run the remaining safe phases. Build did not pass, and the gate stays red until the failure is fixed."
    )
}

/// The ADLC block lines of [`current_base_failures`], one for a build that passed with them.
/// The pull request never says anything about mutation, so a mutation record has no line.
pub(crate) fn base_failure_lines(top: &Path, run: &str) -> Vec<String> {
    let mut lines: Vec<String> = current_base_failures(top, run)
        .iter()
        .filter(|record| record.step != "mutation")
        .map(base_failure_line)
        .collect();
    lines.extend(
        current_known_base_failures(top, run)
            .iter()
            .filter(|record| record.step != "mutation")
            .map(known_base_failure_line),
    );
    lines
}

/// The ADLC block line of a build that passed with known base failures.
pub(crate) fn known_base_failure_line(record: &adlc_evidence::KnownBaseFailures) -> String {
    let all = known_failures(record);
    let count = all.len();
    let base = record.base.get(..7).unwrap_or(&record.base);
    let (inline, rest) = all.split_at(count.min(INLINE_TESTS));
    let mut tests = inline
        .iter()
        .map(|failure| known_test_text(failure))
        .collect::<Vec<_>>()
        .join(", ");
    if !rest.is_empty() {
        tests.push_str(&format!(" and {} more, listed below", rest.len()));
    }
    let mut line = if record.step == "build" {
        format!(
            "⚠️ Build passed with a warning: {count} {} failed on the run base `{base}` and also failed at HEAD: {tests}. The core saw each test fail on the run base earlier in the run. The CI of this pull request runs these tests again. Fix those tests on the base branch.",
            if count == 1 { "test" } else { "tests" }
        )
    } else {
        format!(
            "⚠️ Step `{}` passed with a warning: {count} {} failed on the run base `{base}` and also failed at HEAD: {tests}. The core saw each test fail on the run base earlier in the run. The CI of this pull request runs these tests again. Fix those tests on the base branch.",
            record.step,
            if count == 1 { "test" } else { "tests" }
        )
    };
    if !rest.is_empty() {
        let listed = rest.len().min(LISTED_TESTS - INLINE_TESTS);
        line.push_str(&format!(
            "\n\n<details><summary>{} more tests that failed on the run base</summary>\n\n",
            rest.len()
        ));
        for failure in &rest[..listed] {
            line.push_str(&format!("- {}\n", known_test_text(failure)));
        }
        if listed < rest.len() {
            line.push_str(&format!(
                "- and {} more: the `{}` evidence of the `{}` statement lists every one.\n",
                rest.len() - listed,
                adlc_evidence::KNOWN_BASE_FAILURES_EVIDENCE,
                record.step
            ));
        }
        line.push_str("\n</details>");
    }
    line
}

/// The tests that the line of a failed step names inline. The others follow in a folded list.
const INLINE_TESTS: usize = 10;
/// The most tests of a failed step that the description lists. The evidence lists them all.
const LISTED_TESTS: usize = 200;

/// The ADLC block line of one failed step: the step, the run base commit and each failed test.
/// After [`INLINE_TESTS`] tests, a folded list holds the rest, up to [`LISTED_TESTS`] in all.
pub(crate) fn base_failure_line(record: &adlc_evidence::BaseFailures) -> String {
    let all = adlc_packs::base_failures::all_tests(record);
    let (inline, rest) = all.split_at(all.len().min(INLINE_TESTS));
    let mut tests = inline.join(", ");
    if !rest.is_empty() {
        tests.push_str(&format!(" and {} more, listed below", rest.len()));
    }
    let base = record.base.get(..7).unwrap_or(&record.base);
    let mut line = if record.step == "mutation" {
        format!(
            "⚠️ Mutation did not complete: its test command fails without mutants, only in tests that fail the same way on the run base `{base}`: {tests}."
        )
    } else if record.step == "build" {
        format!(
            "⚠️ Build failed, only in tests that fail the same way on the run base `{base}`: {tests}. The core ran the same command or its failed tests there and compared the failures. The build passes with this record. Fix those tests on the base branch."
        )
    } else {
        format!(
            "⚠️ Step `{}` failed, only in tests that fail the same way on the run base `{base}`: {tests}. The core ran the same command or its failed tests there and compared the failures. The step passes with this record. Fix those tests on the base branch.",
            record.step
        )
    };
    if !rest.is_empty() {
        let listed = rest.len().min(LISTED_TESTS - INLINE_TESTS);
        line.push_str(&format!(
            "\n\n<details><summary>{} more failed tests of `{}`</summary>\n\n",
            rest.len(),
            record.step
        ));
        for test in &rest[..listed] {
            line.push_str(&format!("- {test}\n"));
        }
        if listed < rest.len() {
            line.push_str(&format!(
                "- and {} more: the `{}` evidence of the `{}` statement lists every one.\n",
                rest.len() - listed,
                adlc_evidence::BASE_FAILURES_EVIDENCE,
                record.step
            ));
        }
        line.push_str("\n</details>");
    }
    line
}

/// The latest mutation result after the current base boundary, when mutation was off for it
/// and its bounded evidence is readable and matches the statement (§6, "Mutation: off").
pub(crate) fn current_mutation_off(top: &Path, run: &str) -> Option<adlc_evidence::MutationOff> {
    let entries = adlc_evidence::checked_chain(top, run).ok()?;
    let statements: Vec<Statement> = entries
        .iter()
        .map(|(_, bytes)| serde_json::from_slice(bytes).ok())
        .collect::<Option<_>>()?;
    let start = adlc_evidence::after_base_move(
        statements
            .iter()
            .map(|statement| statement.predicate.step.as_str()),
    );
    let statement = statements[start..]
        .iter()
        .rev()
        .find(|statement| statement.predicate.step == "mutation")?;
    let entry = statement
        .predicate
        .evidence
        .iter()
        .find(|entry| entry.name == adlc_evidence::MUTATION_OFF_EVIDENCE)?;
    let bytes = crate::signals::step_evidence_bytes(top, run, entry).ok()?;
    let record: adlc_evidence::MutationOff = serde_json::from_slice(&bytes).ok()?;
    (record.matches_statement(statement)
        && serde_json::from_slice::<Value>(&bytes).ok() == serde_json::to_value(&record).ok())
    .then_some(record)
}

/// The one line that says that mutation was off for the run in `dir`, with the counts of its
/// preview, when the latest mutation result was off.
pub(crate) fn mutation_off_line(top: &Path, dir: &Path, run: &str) -> Option<String> {
    let record = current_mutation_off(top, run)?;
    let mut counts = serde_json::json!({"mutants": record.mutants, "files": record.files});
    // The saved preview of the same tree adds whether the run would have paused.
    if let Some(preview) = adlc_packs::mutation::preview::read(dir)
        && preview["tree"] == record.tree.as_str()
    {
        counts["wouldPause"] = preview["estimate"]["wouldPause"].clone();
        counts["partial"] = preview["partial"].clone();
    }
    Some(adlc_packs::mutation::preview::line(&counts))
}

/// Whether a valid earlier mutation tool error no longer describes the current result.
pub(crate) fn mutation_tool_error_superseded(top: &Path, run: &str) -> bool {
    if current_mutation_tool_error(top, run).is_some() {
        return false;
    }
    adlc_evidence::checked_chain(top, run).is_ok_and(|entries| {
        let statements: Vec<Statement> = entries
            .into_iter()
            .filter_map(|(_, bytes)| serde_json::from_slice(&bytes).ok())
            .collect();
        statements
            .iter()
            .any(|statement| mutation_tool_error_for(top, run, statement).is_some())
    })
}

/// The reason for the latest ordinary not-run mutation after the current base boundary.
pub(crate) fn current_mutation_incomplete(top: &Path, run: &str) -> Option<String> {
    let entries = adlc_evidence::checked_chain(top, run).ok()?;
    let statements: Vec<Statement> = entries
        .iter()
        .map(|(_, bytes)| serde_json::from_slice(bytes).ok())
        .collect::<Option<_>>()?;
    let start = adlc_evidence::after_base_move(
        statements
            .iter()
            .map(|statement| statement.predicate.step.as_str()),
    );
    let statement = statements[start..]
        .iter()
        .rev()
        .find(|statement| statement.predicate.step == "mutation")?;
    if statement.predicate.evidence.iter().any(|entry| {
        matches!(
            entry.name.as_str(),
            adlc_evidence::MUTATION_OFF_EVIDENCE | adlc_evidence::MUTATION_TOOL_ERROR_EVIDENCE
        )
    }) {
        return None;
    }
    match &statement.predicate.result {
        StepResult::NotRun { reason } => Some(reason.clone()),
        _ => None,
    }
}

/// Whether the latest mutation after the current base boundary is not-run.
pub(crate) fn current_mutation_not_run(top: &Path, run: &str) -> bool {
    adlc_evidence::checked_chain(top, run).is_ok_and(|entries| {
        let statements: Vec<Statement> = entries
            .into_iter()
            .filter_map(|(_, bytes)| serde_json::from_slice(&bytes).ok())
            .collect();
        let start = adlc_evidence::after_base_move(
            statements
                .iter()
                .map(|statement| statement.predicate.step.as_str()),
        );
        statements[start..]
            .iter()
            .rev()
            .find(|statement| statement.predicate.step == "mutation")
            .is_some_and(|statement| {
                matches!(&statement.predicate.result, StepResult::NotRun { .. })
            })
    })
}

pub(crate) fn retroactive_evidence(
    repo: &Repo,
    st: &RunState,
) -> Result<Vec<adlc_evidence::EvidenceRef>, Refusal> {
    let Some(work) = st.retroactive.as_ref() else {
        return Ok(vec![]);
    };
    crate::signals::check_retroactive_ticket(
        &repo.top,
        &state::run_dir(&repo.common_dir, &st.run),
        st,
    )?;
    let work = crate::retroactive::ticket::for_ticket(work);
    let bytes = adlc_evidence::retroactive_bytes(&work).map_err(|error| {
        Refusal::new(
            "evidence",
            format!("Cannot encode retroactive evidence: {error}."),
            "Restore run state, then call done again.",
        )
    })?;
    Ok(vec![structured_evidence(
        &repo.top,
        &st.run,
        "retroactive",
        &bytes,
    )?])
}

/// One `pack:<id>` record for each rule pack of the run, for the closing statement (§9.2).
/// The close stores them only when it writes a new statement.
pub(crate) fn rule_pack_records(
    repo: &Repo,
    st: &RunState,
) -> Result<Vec<(String, Vec<u8>)>, Refusal> {
    let mut records = crate::signals::run_rule_packs(repo, st)?.evidence();
    // Team lint rules from the run base's REVIEW.md files, after the built-in packs.
    if let Some(base) = crate::signals::trusted_run_base(repo, st)?
        && let Some(team) = adlc_packs::team_lint::evidence(&repo.top, &base)
            .map_err(|e| Refusal::new("evidence", e.message, e.next))?
    {
        records.push((
            format!(
                "{}{}",
                adlc_evidence::RULE_PACK_PREFIX,
                adlc_packs::team_lint::PACK
            ),
            team,
        ));
    }
    Ok(records
        .into_iter()
        .map(|(name, value)| {
            let bytes = serde_json::to_vec(&value).expect("rule pack evidence is JSON");
            (name, bytes)
        })
        .collect())
}

pub(crate) fn eval_record_evidence(
    repo: &Repo,
    st: &RunState,
    mode: Option<&crate::eval::EvalMode>,
) -> Result<Vec<adlc_evidence::EvidenceRef>, Refusal> {
    if !st.eval {
        return Ok(vec![]);
    }
    crate::eval::check_process(mode, repo, st)?;
    let record = mode.expect("checked eval process").record();
    let bytes = serde_json::to_vec(&serde_json::json!({
        "schema": "adlc.eval-record/1",
        "digest": record.digest,
        "policies": record.policies,
        "interventions": st.interventions.as_ref().cloned().unwrap_or_default()
    }))
    .expect("eval record");
    Ok(vec![structured_evidence(
        &repo.top,
        &st.run,
        "eval-record",
        &bytes,
    )?])
}

/// The `gate-record` of a closing statement, when the run has one (contract §9.2).
pub(crate) fn gate_record_evidence(
    repo: &Repo,
    st: &RunState,
) -> Result<Vec<adlc_evidence::EvidenceRef>, Refusal> {
    let Some(record) = crate::human_gates::record(repo, st) else {
        return Ok(vec![]);
    };
    let bytes = serde_json::to_vec(&record).expect("gate record");
    Ok(vec![structured_evidence(
        &repo.top,
        &st.run,
        "gate-record",
        &bytes,
    )?])
}

fn scrub_usage(value: &mut Value, known: &[&str]) -> Result<(), &'static str> {
    match value {
        Value::String(text) => *text = adlc_evidence::scrub(text, known),
        Value::Array(items) => {
            for item in items {
                scrub_usage(item, known)?;
            }
        }
        Value::Object(fields) => {
            for (key, value) in fields {
                if adlc_evidence::scrub(key, known) != *key {
                    return Err("scrub-changed-key");
                }
                scrub_usage(value, known)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn usage_evidence(repo: &Repo, st: &RunState) -> Option<Vec<u8>> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let known = adlc_evidence::known_from_env();
    let known: Vec<_> = known.iter().map(String::as_str).collect();
    let result = std::fs::read_to_string(dir.join("log.jsonl"))
        .map_err(|_| "log-unavailable")
        .and_then(|log| {
            let entries = log
                .lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect::<Vec<Value>>();
            let mut summary =
                crate::run_usage::summary(&dir, &entries, st, crate::engine::now_millis());
            if summary.is_null() {
                Err("summary-unavailable")
            } else {
                scrub_usage(&mut summary, &known)?;
                Ok(summary)
            }
        })
        .and_then(|summary| {
            serde_json::to_string(&serde_json::json!({"schema":"adlc.usage/1", "usage":summary}))
                .map_err(|_| "serialization-failed")
        });
    let text = result.unwrap_or_else(|reason| {
        serde_json::json!({"schema":"adlc.usage/1", "usage":"unknown", "reason":reason}).to_string()
    });
    // The evidence writer validates and scrubs these same bytes before storing them.
    let safe = |text: &str| adlc_evidence::usage_bytes_safe(text.as_bytes(), &known);
    let fallback = serde_json::json!({"schema":"adlc.usage/1","usage":"unknown","reason":"scrub-changed-json"}).to_string();
    let text = if safe(&text) {
        text.as_str()
    } else if safe(&fallback) {
        fallback.as_str()
    } else {
        return None;
    };
    Some(text.as_bytes().to_vec())
}

fn git(top: &Path, args: &[&str]) -> Result<String, Refusal> {
    let mut command = adlc_evidence::git_read_command(top).map_err(failure)?;
    command.env("GIT_NO_REPLACE_OBJECTS", "1").args(args);
    let output = if adlc_evidence::git_deadline().is_some() {
        adlc_evidence::git_output(&mut command, &[])
    } else {
        command.output()
    }
    .map_err(|error| {
        Refusal::new(
            "evidence",
            format!("Cannot run git: {error}."),
            "Fix the cause that the message names, then retry done.",
        )
    })?;
    if !output.status.success() {
        return Err(Refusal::new(
            "evidence",
            String::from_utf8_lossy(&output.stderr).trim(),
            "Fix the git error, then retry done.",
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim_end().into())
}

pub(crate) const DONE_CLEAN_NEXT: (&str, &str) = (
    "Commit or remove these changes, then retry done.",
    "Run git update-index --no-skip-worktree / --no-assume-unchanged on them, commit or remove the changes, then retry done.",
);

/// Signal-driven starts and checked or closing statements need a clean tree.
/// The caller supplies next actions for changed paths and hidden index flags.
pub(crate) struct CleanHead<'a> {
    repo: &'a Repo,
    head: String,
}

impl CleanHead<'_> {
    pub(crate) fn head(&self) -> &str {
        &self.head
    }
}

pub(crate) fn clean_head<'a>(repo: &'a Repo, step: &str) -> Result<CleanHead<'a>, Refusal> {
    require_clean(repo, step, DONE_CLEAN_NEXT)?;
    Ok(CleanHead {
        repo,
        head: head(repo)?,
    })
}

pub(crate) fn clean_head_in_scope<'a>(
    repo: &'a Repo,
    step: &str,
    may_write: &[String],
    repair: adlc_paths::decide::TestConfigRepair,
) -> Result<CleanHead<'a>, Refusal> {
    require_clean_in_scope(repo, step, may_write, repair)?;
    Ok(CleanHead {
        repo,
        head: head(repo)?,
    })
}

pub(crate) fn require_clean_or_head(
    repo: &Repo,
    step: &str,
    proof: Option<&CleanHead<'_>>,
) -> Result<(), Refusal> {
    let Some(proof) = proof else {
        return require_clean(repo, step, DONE_CLEAN_NEXT);
    };
    if proof.repo != repo || head(repo)? != proof.head {
        return Err(Refusal::new(
            "uncommitted-changes",
            "HEAD changed after the clean-tree check.",
            "Restore the checked HEAD, review any changes, then retry done.",
        ));
    }
    Ok(())
}

pub fn require_clean(repo: &Repo, step: &str, next: (&str, &str)) -> Result<(), Refusal> {
    require_clean_with_baseline(repo, step, next).map(|_| ())
}

pub(crate) const OUT_OF_SCOPE_NEXT: &str = "Remove any of these changes you made, then retry done. If done creates them again, tell the owner: stop the run, then on the base branch commit these files or add them to a committed .gitignore, and start again.";

pub(crate) fn require_clean_in_scope(
    repo: &Repo,
    step: &str,
    may_write: &[String],
    repair: adlc_paths::decide::TestConfigRepair,
) -> Result<(), Refusal> {
    let baseline = crate::ignore_baseline::for_step(repo, step)?;
    let mut hidden = Vec::new();
    let mut changed = Vec::new();
    collect(
        &repo.top,
        "",
        0,
        step,
        baseline.as_ref(),
        &mut hidden,
        &mut changed,
    )?;
    if !hidden.is_empty() {
        return clean_paths(step, hidden, changed, DONE_CLEAN_NEXT, baseline.as_ref());
    }
    match crate::tool_ignore::check(repo, step, &changed, may_write)? {
        Some(crate::tool_ignore::Found::Ask(refusal)) => return Err(refusal),
        Some(crate::tool_ignore::Found::Accepted) => {
            return require_clean_in_scope(repo, step, may_write, repair);
        }
        None => {}
    }
    let outside: Vec<_> = changed
        .iter()
        .filter(|path| {
            !may_write
                .iter()
                .any(|glob| adlc_paths::glob::matches(glob, path))
                && !adlc_paths::decide::test_config_repair_path(
                    &repo.top.to_string_lossy(),
                    path,
                    repair,
                )
        })
        .cloned()
        .collect();
    if !outside.is_empty() {
        let next = ignore_file_next(&outside, OUT_OF_SCOPE_NEXT);
        let outside: Vec<_> = outside
            .iter()
            .map(|path| explain(baseline.as_ref(), path))
            .collect();
        return Err(Refusal::new(
            "uncommitted-changes",
            format!(
                "Cannot record `{step}`: changes outside this step's commit scope: {}.",
                list_paths(&outside.iter().map(String::as_str).collect::<Vec<_>>())
            ),
            next,
        ));
    }
    clean_paths(step, hidden, changed, DONE_CLEAN_NEXT, baseline.as_ref())
}

/// Also returns the untracked-ignore baseline the check used; `start` saves it (#509).
pub(crate) fn require_clean_with_baseline(
    repo: &Repo,
    step: &str,
    (next, hidden_next): (&str, &str),
) -> Result<Option<crate::ignore_baseline::Baseline>, Refusal> {
    let baseline = crate::ignore_baseline::for_step(repo, step)?;
    check_clean_with_baseline(repo, step, (next, hidden_next), baseline)
}

/// A repair must not absorb an untracked root ignore file into its commit.
pub(crate) fn require_clean_for_start_repair(
    repo: &Repo,
    next: (&str, &str),
) -> Result<(), Refusal> {
    let mut baseline = crate::ignore_baseline::for_step(repo, "start")?;
    if let Some(baseline) = &mut baseline {
        baseline.exclude_root_ignore();
    }
    check_clean_with_baseline(repo, "start", next, baseline).map(|_| ())
}

fn check_clean_with_baseline(
    repo: &Repo,
    step: &str,
    next: (&str, &str),
    baseline: Option<crate::ignore_baseline::Baseline>,
) -> Result<Option<crate::ignore_baseline::Baseline>, Refusal> {
    let mut hidden = Vec::new();
    let mut changed = Vec::new();
    collect(
        &repo.top,
        "",
        0,
        step,
        baseline.as_ref(),
        &mut hidden,
        &mut changed,
    )?;
    let nested_next = if step == "start" && hidden.is_empty() {
        start_nested_next(repo, &changed, next.0)
    } else {
        None
    };
    let asked = next;
    let next = (nested_next.as_deref().unwrap_or(next.0), next.1);
    if hidden.is_empty() {
        match crate::tool_ignore::check(repo, step, &changed, &[])? {
            Some(crate::tool_ignore::Found::Ask(refusal)) => return Err(refusal),
            // The baseline now holds the files, so the check reads it again.
            Some(crate::tool_ignore::Found::Accepted) => {
                return require_clean_with_baseline(repo, step, asked);
            }
            None => {}
        }
    }
    clean_paths(step, hidden, changed, next, baseline.as_ref())?;
    Ok(baseline)
}

/// Adds the local-exclude option only for untracked nested repositories in the
/// top-level repository. Submodules use the strict check, and run files are never exempt.
fn start_nested_next(repo: &Repo, changed: &[String], next: &str) -> Option<String> {
    let nested: Vec<_> = changed
        .iter()
        .map(String::as_str)
        .filter(|path| path.ends_with('/'))
        .collect();
    if nested.is_empty() {
        return None;
    }
    // If this second read fails, omit the optional advice rather than guess which
    // repository contains a path. The original refusal still names the changes.
    let untracked = adlc_evidence::GitReader::open(&repo.top)
        .ok()?
        .untracked()
        .ok()?;
    let eligible: Vec<_> = nested
        .iter()
        .copied()
        .filter(|path| {
            !path
                .get(..".adlc/changes/".len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(".adlc/changes/"))
                && untracked.iter().any(|entry| entry.as_str() == *path)
        })
        .collect();
    if eligible.is_empty() {
        return None;
    }
    let advice = if nested.len() == 1 {
        "If no higher-priority ignore rule keeps it visible, ask the owner to choose: Move the nested repository out of the checkout, or add its folder to `.git/info/exclude`, then retry. `git stash` does not save nested repositories.".to_owned()
    } else {
        format!(
            "For these nested repositories only, the owner can add their folders to `.git/info/exclude` if no higher-priority ignore rule keeps them visible: {}.",
            list_paths(&eligible)
        )
    };
    Some(format!("{advice} {next}"))
}

/// Planning may leave unrelated work alone, but its own run folder must be
/// committed after the core has written the ticket's run fields.
pub fn require_clean_under(
    repo: &Repo,
    step: &str,
    prefix: &str,
    next: &str,
) -> Result<(), Refusal> {
    require_clean_under_with(repo, step, prefix, |_| next.to_owned())
}

/// The untracked-ignore baseline, the hidden paths and the changed paths under `prefix`.
/// The paths are repository-relative and complete.
#[allow(clippy::type_complexity)]
pub(crate) fn dirty_under(
    repo: &Repo,
    step: &str,
    prefix: &str,
) -> Result<
    (
        Option<crate::ignore_baseline::Baseline>,
        Vec<String>,
        Vec<String>,
    ),
    Refusal,
> {
    let baseline = crate::ignore_baseline::for_step(repo, step)?;
    let mut hidden = Vec::new();
    let mut changed = Vec::new();
    collect(
        &repo.top,
        "",
        0,
        step,
        baseline.as_ref(),
        &mut hidden,
        &mut changed,
    )?;
    let under = |path: &String| {
        path == prefix
            || path
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('/'))
    };
    hidden.retain(under);
    changed.retain(under);
    Ok((baseline, hidden, changed))
}

/// [`require_clean_under`], with a next action built from the changed paths that the refusal
/// lists. The paths are repository-relative and complete, not shortened as in the message.
pub(crate) fn require_clean_under_with(
    repo: &Repo,
    step: &str,
    prefix: &str,
    next: impl Fn(&[String]) -> String,
) -> Result<(), Refusal> {
    let (baseline, hidden, changed) = dirty_under(repo, step, prefix)?;
    let hidden_next = format!(
        "Run git update-index --no-skip-worktree / --no-assume-unchanged on the listed paths. {}",
        next(&hidden)
    );
    let next = next(&changed);
    clean_paths(
        step,
        hidden,
        changed,
        (&next, &hidden_next),
        baseline.as_ref(),
    )
}

/// The tree must be clean outside the folder `prefix`. Changes under `prefix` stay as they are.
pub(crate) fn require_clean_outside(
    repo: &Repo,
    step: &str,
    prefix: &str,
    next: &str,
) -> Result<(), Refusal> {
    let baseline = crate::ignore_baseline::for_step(repo, step)?;
    let mut hidden = Vec::new();
    let mut changed = Vec::new();
    collect(
        &repo.top,
        "",
        0,
        step,
        baseline.as_ref(),
        &mut hidden,
        &mut changed,
    )?;
    let outside = |path: &String| {
        path != prefix
            && !path
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('/'))
    };
    hidden.retain(outside);
    changed.retain(outside);
    let hidden_next = format!(
        "Run git update-index --no-skip-worktree / --no-assume-unchanged on the listed paths. {next}"
    );
    clean_paths(
        step,
        hidden,
        changed,
        (next, &hidden_next),
        baseline.as_ref(),
    )
}

/// A listed path, with a note when only a clone-local source hides it.
fn explain(baseline: Option<&crate::ignore_baseline::Baseline>, path: &str) -> String {
    baseline.map_or_else(|| path.to_owned(), |baseline| baseline.explain(path))
}

fn clean_paths(
    step: &str,
    hidden: Vec<String>,
    changed: Vec<String>,
    (next, hidden_next): (&str, &str),
    baseline: Option<&crate::ignore_baseline::Baseline>,
) -> Result<(), Refusal> {
    let action = match step {
        "start" => "start".to_owned(),
        "rebase" => "move the run onto a newer base".to_owned(),
        "reopen" => "reopen the run".to_owned(),
        _ => format!("record {step}"),
    };
    if !hidden.is_empty() {
        return Err(Refusal::new(
            "uncommitted-changes",
            format!(
                "Cannot {action} while index flags hide tracked paths: {}.",
                list_paths(&hidden.iter().map(String::as_str).collect::<Vec<_>>())
            ),
            hidden_next,
        ));
    }
    if changed.is_empty() {
        return Ok(());
    }
    let next = ignore_file_next(&changed, next);
    let changed: Vec<String> = changed.iter().map(|path| explain(baseline, path)).collect();
    Err(Refusal::new(
        "uncommitted-changes",
        format!(
            "Cannot {action} with uncommitted changes: {}.",
            list_paths(&changed.iter().map(String::as_str).collect::<Vec<_>>())
        ),
        next,
    ))
}

/// An ignore file in the listed changes counts as a change, even when git ignores it, so it
/// cannot hide work (§9.2). A tool can write one after `start`, for example a hook manager
/// during a package install, and git may run files from its folder. So the next action names
/// the ignore files, says not to delete them, and leaves the fix to the owner.
pub(crate) fn ignore_file_next(changed: &[String], next: &str) -> String {
    let ignore_files: Vec<&str> = changed
        .iter()
        .map(String::as_str)
        .filter(|path| {
            path.rsplit('/')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(".gitignore"))
        })
        .collect();
    if ignore_files.is_empty() {
        return next.to_owned();
    }
    format!(
        "Ignore files count as changes, even when git ignores them: {}. If you wrote one for this change, commit it. If a tool wrote it, for example a hook manager during a package install, do not delete it or its folder, because the tool may need the files there. Ask the owner to choose: add the folder to a committed .gitignore, or stop the run and start a new one, because start saves the ignore files that exist then. For the other listed changes: {next}",
        list_paths(&ignore_files)
    )
}

fn collect(
    top: &Path,
    prefix: &str,
    depth: usize,
    step: &str,
    baseline: Option<&crate::ignore_baseline::Baseline>,
    hidden: &mut Vec<String>,
    changed: &mut Vec<String>,
) -> Result<(), Refusal> {
    if depth > 8 {
        return Err(Refusal::new(
            "evidence",
            format!(
                "Submodules nest deeper than 8 levels at {}.",
                prefix.trim_end_matches('/')
            ),
            "Flatten the submodules or record the step without them, then retry done.",
        ));
    }
    // One git process scans the filters and reads `core.autocrlf` and `core.worktree`.
    let (reader, settings) = adlc_evidence::GitReader::open_with_settings(top).map_err(failure)?;
    let autocrlf = settings.autocrlf;
    let command = || {
        let mut command = reader.command();
        command.args([
            "-c",
            "core.checkStat=default",
            "-c",
            "core.trustctime=true",
            "-c",
            "core.ignoreStat=false",
            "-c",
            if autocrlf {
                "core.autocrlf=true"
            } else {
                "core.autocrlf=false"
            },
        ]);
        #[cfg(unix)]
        command.args(["-c", "core.fileMode=true", "-c", "core.symlinks=true"]);
        command
    };
    let read_bytes = |args: &[&str]| -> Result<Vec<u8>, Refusal> {
        let output = adlc_evidence::git_output(command().args(args), &[]).map_err(|error| {
            Refusal::new(
                "evidence",
                format!("Cannot run git: {error}."),
                "Fix the cause that the message names, then retry done.",
            )
        })?;
        if !output.status.success() {
            return Err(Refusal::new(
                "evidence",
                String::from_utf8_lossy(&output.stderr).trim(),
                "Fix the git error, then retry done.",
            ));
        }
        Ok(output.stdout)
    };
    let core_worktree = match settings.core_worktree {
        Some(set) => set,
        None => {
            let worktree = adlc_evidence::git_output(
                command().args(["config", "--get", "core.worktree"]),
                &[],
            )
            .map_err(|e| {
                Refusal::new(
                    "evidence",
                    format!("Cannot read core.worktree: {e}."),
                    "Repair the git config, then retry done.",
                )
            })?;
            if worktree.status.code() != Some(0) && worktree.status.code() != Some(1) {
                return Err(Refusal::new(
                    "evidence",
                    String::from_utf8_lossy(&worktree.stderr).trim(),
                    "Repair the git config, then retry done.",
                ));
            }
            worktree.status.success()
        }
    };
    if core_worktree {
        let gitdir = read_bytes(&["rev-parse", "--absolute-git-dir"])?;
        let gitdir = byte_path(Path::new(""), gitdir.strip_suffix(b"\n").unwrap_or(&gitdir))?;
        let module = gitdir.ancestors().any(|folder| {
            folder.file_name().is_some_and(|name| name == "modules")
                && folder.parent().is_some_and(|parent| {
                    parent.join("HEAD").is_file() && parent.join("objects").is_dir()
                })
        });
        let actual = read_bytes(&["rev-parse", "--show-toplevel"])?;
        let actual = byte_path(Path::new(""), actual.strip_suffix(b"\n").unwrap_or(&actual))?;
        if (depth == 0 && !module) || actual.canonicalize().ok() != top.canonicalize().ok() {
            return Err(Refusal::new(
                "evidence",
                "This clone's git config sets core.worktree.",
                "Remove it with git config --unset core.worktree, then retry done.",
            ));
        }
    }
    // One git process reads the index and the untracked paths: `ls-files -s -v` prints
    // each tracked entry as the tag of `ls-files -v` and a space, then the line of
    // `ls-files -s`. An untracked entry starts with `? ` and then the path.
    let ls_files = [
        "-c",
        if cfg!(windows) {
            "core.excludesFile=NUL"
        } else {
            "core.excludesFile=/dev/null"
        },
        "-c",
        "core.ignoreCase=false",
        "ls-files",
        "-s",
        "-v",
        "-z",
        "--others",
        "--exclude-per-directory=.gitignore",
        adlc_evidence::KEEP_IGNORE_FILES,
    ];
    let index = read_bytes(&ls_files)?;
    let mut entries: Vec<(u8, &[u8])> = Vec::new();
    let mut untracked_raw: Vec<u8> = Vec::new();
    for entry in index
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        if let Some(path) = entry.strip_prefix(b"? ") {
            untracked_raw.extend_from_slice(path);
            untracked_raw.push(0);
        } else if let (Some(tag), Some(rest)) = (entry.first(), entry.get(2..)) {
            entries.push((*tag, rest));
        }
    }
    let flagged: Vec<_> = entries
        .iter()
        .filter(|(tag, _)| *tag == b'S' || tag.is_ascii_lowercase())
        .filter_map(|(tag, line)| {
            let tab = line.iter().position(|byte| *byte == b'\t')?;
            Some((*tag, &line[tab + 1..]))
        })
        .collect();
    let blobs: std::collections::BTreeMap<_, _> = entries
        .iter()
        .filter_map(|(_, entry)| {
            let tab = entry.iter().position(|byte| *byte == b'\t')?;
            let metadata = std::str::from_utf8(&entry[..tab]).ok()?;
            let path = &entry[tab + 1..];
            let mut fields = metadata.split_whitespace();
            Some((path, (fields.next()?, fields.next()?)))
        })
        .collect();
    if !flagged.is_empty() {
        let sparse = adlc_evidence::git_output(
            command().args(["config", "--bool", "core.sparseCheckout"]),
            &[],
        )
        .map_err(|e| {
            Refusal::new(
                "evidence",
                format!("Cannot read sparse checkout settings: {e}."),
                "Repair the git config, then retry done.",
            )
        })?;
        let sparse = sparse.status.success() && sparse.stdout == b"true\n";
        for (tag, path) in flagged {
            let name = String::from_utf8_lossy(path);
            match std::fs::symlink_metadata(byte_path(top, path)?) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    if tag != b'S' || !sparse {
                        hidden.push(format!("{prefix}{name}"));
                    }
                    continue;
                }
                Err(error) => {
                    return Err(Refusal::new(
                        "uncommitted-changes",
                        format!("Cannot read flagged path {name}: {error}."),
                        "Make the path readable, then retry done.",
                    ));
                }
                Ok(_) => (),
            };
            let Some(&(mode, expected)) = blobs.get(path) else {
                hidden.push(format!("{prefix}{name}"));
                continue;
            };
            if !reader
                .flagged_matches_index(top, path, mode, expected, autocrlf)
                .map_err(failure)?
            {
                hidden.push(format!("{prefix}{name}"));
            }
        }
    }
    let status = read_bytes(&[
        "status",
        "--porcelain",
        "-z",
        "--untracked-files=no",
        "--ignore-submodules=dirty",
    ])?;
    let mut untracked = adlc_evidence::untracked_paths(&untracked_raw, false).map_err(failure)?;
    untracked.sort();
    untracked.dedup();
    let mut untracked = reader.untracked_after_one(untracked).map_err(failure)?;
    // Only the top level has a baseline and tool-owned folders; submodules keep the
    // strict rule.
    let owned = if depth == 0 {
        adlc_evidence::ignore_baseline::tool_owned(&reader, top, &untracked)
            .map_err(|error| Refusal::new(error.code, error.message, error.next))?
    } else {
        std::collections::BTreeSet::new()
    };
    let mut hidden_changes = Vec::new();
    if let Some(baseline) = baseline {
        baseline.apply(&reader, top, &mut untracked, &mut hidden_changes)?;
    }
    if !owned.is_empty() {
        let inside = |path: &String| adlc_evidence::ignore_baseline::in_tool_owned(&owned, path);
        untracked.retain(|path| !inside(path));
        hidden_changes.retain(|path| !inside(path));
        crate::tool_ignore::seen(&owned);
    }
    changed.extend(hidden_changes);
    let mut entries = status
        .split(|byte| *byte == 0)
        .filter(|entry| entry.len() >= 3);
    while let Some(line) = entries.next() {
        let path = &line[3..];
        byte_path(top, path)?;
        if (line[..2].contains(&b'R') || line[..2].contains(&b'C'))
            && let Some(source) = entries.next()
        {
            byte_path(top, source)?;
            changed.push(format!("{prefix}{}", String::from_utf8_lossy(source)));
        }
        // Status can report a size-only CRLF change even when diff is empty.
        // Never dismiss staged changes or differences beyond checkout bytes.
        if autocrlf
            && line.starts_with(b" M ")
            && let Some(&(mode, oid)) = blobs.get(path)
            && matches!(mode, "100644" | "100755")
            && reader
                .flagged_matches_index(top, path, mode, oid, autocrlf)
                .map_err(failure)?
        {
            continue;
        }
        changed.push(format!("{prefix}{}", String::from_utf8_lossy(path)));
    }
    changed.extend(untracked.iter().map(|path| format!("{prefix}{path}")));
    for (bytes, (mode, _)) in blobs {
        if mode != "160000" {
            continue;
        }
        let disk = byte_path(top, bytes)?;
        let path = String::from_utf8_lossy(bytes);
        let metadata = match std::fs::symlink_metadata(&disk) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            other => other.map_err(|e| {
                Refusal::new(
                    "evidence",
                    format!("Cannot read submodule {prefix}{path}: {e}."),
                    "Make the submodule readable, then retry done.",
                )
            })?,
        };
        if metadata.is_dir() && disk.join(".git").exists() {
            collect(
                &disk,
                &format!("{prefix}{path}/"),
                depth + 1,
                step,
                None,
                hidden,
                changed,
            )?;
        } else if !metadata.is_dir()
            || std::fs::read_dir(&disk)
                .map_err(|e| {
                    Refusal::new(
                        "evidence",
                        format!("Cannot read submodule {prefix}{path}: {e}."),
                        "Make the submodule readable, then retry done.",
                    )
                })?
                .next()
                .is_some()
        {
            return Err(Refusal::new(
                "uncommitted-changes",
                format!(
                    "Cannot record {step} with files in uninitialized submodule folders: {prefix}{path}/."
                ),
                format!(
                    "Remove the files, or run git submodule update --init -- {prefix}{path} and commit any changes, then retry done."
                ),
            ));
        }
    }
    Ok(())
}

fn byte_path(top: &Path, bytes: &[u8]) -> Result<std::path::PathBuf, Refusal> {
    #[cfg(unix)]
    let name = {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(bytes)
    };
    #[cfg(not(unix))]
    let name = std::ffi::OsStr::new(std::str::from_utf8(bytes).map_err(|_| {
        Refusal::new(
            "evidence",
            "Cannot read a non-UTF-8 path.",
            "Rename the path to UTF-8, then retry done.",
        )
    })?);
    Ok(top.join(name))
}

pub(crate) fn list_paths(paths: &[&str]) -> String {
    let mut listed = paths.iter().take(5).copied().collect::<Vec<_>>().join(", ");
    if paths.len() > 5 {
        listed.push_str(&format!(" +{} more", paths.len() - 5));
    }
    listed
}

pub(crate) fn head(repo: &Repo) -> Result<String, Refusal> {
    commit(&repo.top, "HEAD^{commit}")
}

/// The commit id of `reference`, which ends in `^{commit}`. Inside a request, the answer is
/// kept for the rest of the read phase ([`adlc_evidence::reuse_ref`]). A reference that a
/// quiet read found absent is read again, so the refusal names git's error.
fn commit(top: &Path, reference: &str) -> Result<String, Refusal> {
    let read = || match adlc_evidence::batched_rev(top, reference) {
        Some(commit) => Ok(commit),
        None => git(top, &["rev-parse", "--verify", reference]),
    };
    match adlc_evidence::reuse_ref(top, reference, || read().map(Some))? {
        Some(commit) => Ok(commit),
        None => read(),
    }
}

#[derive(Default)]
pub struct Recorded {
    pub notice: Option<String>,
    /// The same in-memory related-test result attached to this statement, for run state.
    pub related_tests: Option<Value>,
    /// HEAD is clean, but it does not match the reviewed snapshot tree.
    pub review_pending: bool,
    /// The flaky passes of this statement, one entry for each rerun (contract §7.2, "Tests
    /// outside the change").
    pub flaky_tests: Vec<Value>,
    /// The failures of this `build` statement that fail the same way on the run base, one
    /// entry for each command.
    pub unrelated_tests: Vec<Value>,
}

/// The run record entry of each rerun of a flaky pass at `step` on `tree`.
fn flaky_entries(step: &str, tree: &str, record: &adlc_evidence::FlakyEvidence) -> Vec<Value> {
    record
        .reruns
        .iter()
        .map(|rerun| {
            serde_json::json!({
                "step": step,
                "tree": tree,
                "command": rerun.command,
                "failed": rerun.failed,
                "rerun": rerun.rerun,
            })
        })
        .collect()
}

/// The run record entry of each command of a passing checked step that failed only in tests
/// that fail the same way on the run base. A `mutation` record has none: it is no pass.
fn unrelated_entries(record: &adlc_evidence::BaseFailures) -> Vec<Value> {
    if record.step == "mutation" {
        return Vec::new();
    }
    record
        .commands
        .iter()
        .map(|command| {
            let failed: Vec<String> = command
                .tests
                .iter()
                .map(|test| format!("{} in {}", test.name, test.target))
                .collect();
            serde_json::json!({
                "step": record.step,
                "tree": record.tree,
                "command": command.command,
                "failed": failed,
                "rerun": command.command,
                "base": record.base,
            })
        })
        .collect()
}

/// The run record entry of each command of a checked step that passed with known base
/// failures. A `mutation` record has none: it is no pass.
fn known_unrelated_entries(record: &adlc_evidence::KnownBaseFailures) -> Vec<Value> {
    if record.step == "mutation" {
        return Vec::new();
    }
    record
        .commands
        .iter()
        .map(|command| {
            let failed: Vec<String> = command
                .failures
                .iter()
                .map(|test| format!("{} in {}", test.name, test.target))
                .collect();
            serde_json::json!({
                "step": record.step,
                "tree": record.tree,
                "command": command.command,
                "failed": failed,
                "rerun": command.command,
                "base": record.base,
            })
        })
        .collect()
}

fn record_replaced_checks(
    repo: &Repo,
    st: &RunState,
    evidence: &mut Vec<adlc_evidence::EvidenceRef>,
    notices: &mut Vec<String>,
) -> Result<(), Refusal> {
    let replaced = adlc_packs::steps::statement_replaced_checks(
        &repo.top,
        &state::run_dir(&repo.common_dir, &st.run),
    )
    .map_err(|e| Refusal::new("evidence", e.message, e.next))?;
    for check in replaced {
        let name = check["check"]
            .as_str()
            .expect("configured replacement check");
        let bytes = serde_json::to_vec(&check).map_err(|e| {
            Refusal::new(
                "evidence",
                format!("Cannot encode the replaced static check: {e}."),
                "Call done to rerun static checks.",
            )
        })?;
        let mut entry = adlc_evidence::put_evidence(
            &repo.top,
            &st.run,
            adlc_evidence::EvidenceKind::TestOutput,
            &bytes,
        )
        .map_err(failure)?;
        entry.name = format!("replaced:{name}");
        evidence.push(entry);
        notices.push(format!("Static check `{name}` ran a replacement command."));
    }
    Ok(())
}

fn record_test_scope(
    repo: &Repo,
    st: &RunState,
    step: &str,
    evidence: &mut Vec<adlc_evidence::EvidenceRef>,
    notices: &mut Vec<String>,
) -> Result<(), Refusal> {
    let Some(scope) = adlc_packs::steps::statement_test_scope(
        &repo.top,
        &state::run_dir(&repo.common_dir, &st.run),
    )
    .map_err(|e| Refusal::new("evidence", e.message, e.next))?
    else {
        return Ok(());
    };
    let bytes = serde_json::to_vec(&scope).map_err(|e| {
        Refusal::new(
            "evidence",
            format!("Cannot encode the scoped test command: {e}."),
            "Call done to rerun the step.",
        )
    })?;
    let mut entry = adlc_evidence::put_evidence(
        &repo.top,
        &st.run,
        adlc_evidence::EvidenceKind::TestOutput,
        &bytes,
    )
    .map_err(failure)?;
    entry.name = "test-scope".into();
    evidence.push(entry);
    if let Some(scopes) = scope["scopes"].as_array() {
        let mut commands: Vec<String> = Vec::new();
        for entry in scopes {
            let command = entry["command"].as_str().expect("selected test command");
            let command = format!("`{command}`");
            if !commands.contains(&command) {
                commands.push(command);
            }
        }
        notices.push(match commands.as_slice() {
            [command] => format!("Step `{step}` ran the scoped test command {command}."),
            _ => format!(
                "Step `{step}` ran the scoped test commands {}.",
                commands.join(", ")
            ),
        });
        return Ok(());
    }
    let command = scope["command"].as_str().expect("selected test command");
    notices.push(format!(
        "Step `{step}` ran the scoped test command `{command}`."
    ));
    Ok(())
}

/// Record that CI runs the broad tests of this run, so the narrow local run is never
/// silent (contract §9, "Broad tests evidence"). The core rebuilds it from the run's config.
fn record_broad_tests(
    repo: &Repo,
    st: &RunState,
    step: &str,
    evidence: &mut Vec<adlc_evidence::EvidenceRef>,
    notices: &mut Vec<String>,
) -> Result<(), Refusal> {
    let Some(record) = adlc_packs::steps::statement_broad_tests(
        &repo.top,
        &state::run_dir(&repo.common_dir, &st.run),
    )
    .map_err(|e| Refusal::new("evidence", e.message, e.next))?
    else {
        return Ok(());
    };
    evidence.push(structured_evidence(
        &repo.top,
        &st.run,
        adlc_evidence::BROAD_TESTS_EVIDENCE,
        record.to_string().as_bytes(),
    )?);
    let checks: Vec<String> = record["ciChecks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|name| name.as_str())
        .map(|name| format!("`{name}`"))
        .collect();
    notices.push(format!(
        "Step `{step}` left the broad tests to the CI checks {}.",
        checks.join(", ")
    ));
    Ok(())
}

/// Record the test commands that a step left to CI (contract §6, "A test command that
/// timed out on this tree"). The warning stays in the statement notice, the pull request and
/// the gate notice.
fn record_left_to_ci(
    repo: &Repo,
    st: &RunState,
    step: &str,
    tree: &str,
    commit: &str,
    evidence: &mut Vec<adlc_evidence::EvidenceRef>,
    notices: &mut Vec<String>,
) -> Result<(), Refusal> {
    let run_dir = state::run_dir(&repo.common_dir, &st.run);
    let Some(record) =
        adlc_packs::test_command_guard::statement_left_to_ci(&run_dir, step, tree, commit)
            .map_err(|e| Refusal::new("evidence", e.message, e.next))?
    else {
        return Ok(());
    };
    let commands = adlc_packs::test_command_guard::left_to_ci_commands(&record)
        .map_err(|e| Refusal::new("evidence", e.message, e.next))?;
    evidence.push(structured_evidence(
        &repo.top,
        &st.run,
        adlc_evidence::LEFT_TO_CI_EVIDENCE,
        record.to_string().as_bytes(),
    )?);
    for command in commands {
        notices.push(adlc_packs::test_command_guard::left_to_ci_line(&command));
    }
    Ok(())
}

/// The `left-to-ci` evidence of the closing certificate, when any step left a test command
/// to CI on the checked tree.
pub(crate) fn closing_left_to_ci_evidence(
    repo: &Repo,
    st: &RunState,
    dir: &Path,
) -> Result<Option<adlc_evidence::EvidenceRef>, Refusal> {
    // The certificate may follow a run-record commit. Use the checked tree of the last
    // statement in the chain, which is the tree that the commands ran on.
    let checked = adlc_evidence::read_chain(&repo.top, &st.run)
        .ok()
        .and_then(|entries| {
            entries.iter().rev().find_map(|(_, bytes)| {
                let statement: Statement = serde_json::from_slice(bytes).ok()?;
                statement
                    .subject
                    .iter()
                    .find(|subject| subject.name == "change")
                    .map(|subject| {
                        (
                            subject.digest.git_tree.clone(),
                            subject.digest.git_commit.clone(),
                        )
                    })
            })
        })
        .or_else(|| {
            adlc_evidence::subject(&repo.top, "HEAD", None)
                .ok()
                .map(|subject| (subject.git_tree, subject.git_commit))
        });
    let Some((tree, commit)) = checked else {
        return Ok(None);
    };
    let Some(record) =
        adlc_packs::test_command_guard::statement_left_to_ci_all(dir, &tree, &commit)
            .map_err(|e| Refusal::new("evidence", e.message, e.next))?
    else {
        return Ok(None);
    };
    adlc_packs::test_command_guard::left_to_ci_commands(&record)
        .map_err(|e| Refusal::new("evidence", e.message, e.next))?;
    Ok(Some(structured_evidence(
        &repo.top,
        &st.run,
        adlc_evidence::LEFT_TO_CI_EVIDENCE,
        record.to_string().as_bytes(),
    )?))
}

/// The ADLC block lines and guide caveats for the test commands that steps left to CI on the
/// current tree.
pub(crate) fn left_to_ci_lines(top: &Path, run: &str) -> Vec<String> {
    let Ok(entries) = adlc_evidence::read_chain(top, run) else {
        return Vec::new();
    };
    let statements: Vec<adlc_evidence::Statement> = entries
        .iter()
        .filter_map(|(_, bytes)| serde_json::from_slice(bytes).ok())
        .collect();
    let tree = statements.iter().rev().find_map(|statement| {
        statement
            .subject
            .iter()
            .find(|subject| subject.name == "change")
            .map(|subject| subject.digest.git_tree.clone())
    });
    let Some(tree) = tree else {
        return Vec::new();
    };
    let start = adlc_evidence::after_base_move(
        statements
            .iter()
            .map(|statement| statement.predicate.step.as_str()),
    );
    let mut seen = std::collections::BTreeSet::new();
    let mut lines = Vec::new();
    for statement in statements.iter().skip(start) {
        let same_tree = statement
            .subject
            .iter()
            .find(|subject| subject.name == "change")
            .is_some_and(|subject| subject.digest.git_tree == tree);
        if !same_tree {
            continue;
        }
        for entry in &statement.predicate.evidence {
            if entry.name != adlc_evidence::LEFT_TO_CI_EVIDENCE {
                continue;
            }
            let Ok(Some(bytes)) = adlc_evidence::read_evidence(top, run, entry) else {
                continue;
            };
            let Ok(record) = serde_json::from_slice::<Value>(&bytes) else {
                continue;
            };
            let Ok(commands) = adlc_packs::test_command_guard::left_to_ci_commands(&record) else {
                continue;
            };
            for command in commands {
                let key = (
                    command
                        .get("step")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    command
                        .get("command")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                );
                if seen.insert(key) {
                    lines.push(adlc_packs::test_command_guard::left_to_ci_line(&command));
                }
            }
        }
    }
    lines
}

/// Record exactly what the pack kept in memory for this checked tree. The run record
/// receives the same value, not a file that a test command could have edited.
fn record_related_tests(
    repo: &Repo,
    st: &RunState,
    step: &str,
    tree: &str,
    evidence: &mut Vec<adlc_evidence::EvidenceRef>,
    notices: &mut Vec<String>,
) -> Result<Option<Value>, Refusal> {
    let Some(record) = adlc_packs::steps::statement_related_tests(
        &state::run_dir(&repo.common_dir, &st.run),
        step,
        tree,
    )
    .map_err(|error| Refusal::new("evidence", error.message, error.next))?
    else {
        return Ok(None);
    };
    record_related_value(repo, st, step, tree, record, evidence, notices).map(Some)
}

/// Validate and attach the result returned by the pack for this check.
fn record_related_value(
    repo: &Repo,
    st: &RunState,
    step: &str,
    tree: &str,
    mut record: Value,
    evidence: &mut Vec<adlc_evidence::EvidenceRef>,
    notices: &mut Vec<String>,
) -> Result<Value, Refusal> {
    const MAX_CHECKS: usize = 128;
    const MAX_ENTRY_BYTES: usize = 512 * 1024;
    const MAX_TOTAL_BYTES: usize = 4 * 1024 * 1024;
    let fail = |message: String| {
        Refusal::new(
            "evidence",
            message,
            "Restore the related-test evidence inputs, then call done again.",
        )
    };
    if record["schema"] != "adlc.related-tests-run/1"
        || record["step"] != step
        || record["tree"]
            .as_str()
            .is_none_or(|value| !value.eq_ignore_ascii_case(tree))
        || !matches!(record["source"].as_str(), Some("agent" | "deterministic"))
        || !record["uncertainty"].is_null() && !record["uncertainty"].is_string()
        || !record["runTimePathGaps"].is_null()
            && adlc_packs::related_reach::Gaps::of(&record).is_none()
    {
        return Err(fail(
            "The related-test evidence has an invalid binding or source.".into(),
        ));
    }
    let commands = record["commands"]
        .as_array()
        .ok_or_else(|| fail("The related-test evidence has no command list.".into()))?;
    if commands.len() > adlc_packs::related_plan::MAX_COMMANDS
        || commands.iter().any(|command| {
            command["command"].as_str().is_none_or(str::is_empty)
                || command["reason"].as_str().is_none_or(str::is_empty)
                || !command["verified"].is_boolean()
                || !command["tests"].is_array()
                || !(matches!(command["count"].as_str(), Some("zero" | "unknown"))
                    || command["count"].as_u64().is_some_and(|count| count > 0))
        })
    {
        return Err(fail(
            "The related-test evidence has an invalid command or count.".into(),
        ));
    }
    let known = adlc_evidence::known_from_env();
    let known: Vec<_> = known.iter().map(String::as_str).collect();
    scrub_usage(&mut record, &known)
        .map_err(|_| fail("Cannot scrub the related-test evidence.".into()))?;
    let commands = record["commands"].as_array().expect("checked command list");
    let list = |values: Vec<&str>| {
        let count = values.len();
        let mut shown = Vec::new();
        let mut used = 0;
        for command in values.into_iter().take(10) {
            if !shown.is_empty() && used + command.len() > 2_000 {
                break;
            }
            used += command.len();
            shown.push(format!("`{command}`"));
        }
        let omitted = count - shown.len();
        if omitted > 0 {
            shown.push(format!("{omitted} more (see related-tests evidence)"));
        }
        shown.join(", ")
    };
    let unverified: Vec<_> = commands
        .iter()
        .filter(|command| command["verified"] == false)
        .filter_map(|command| command["command"].as_str())
        .collect();
    let zero: Vec<_> = commands
        .iter()
        .filter(|command| command["count"] == "zero")
        .filter_map(|command| command["command"].as_str())
        .collect();
    if !unverified.is_empty() {
        notices.push(format!(
            "Step `{step}` could not verify test execution for {}.",
            list(unverified)
        ));
    }
    if !zero.is_empty() {
        notices.push(format!(
            "Step `{step}` reported zero tests for {}.",
            list(zero)
        ));
    }
    if let Some(gaps) = adlc_packs::related_reach::Gaps::of(&record) {
        notices.push(format!("Step `{step}` may miss {}.", gaps.describe()));
    }
    let bytes = serde_json::to_vec(&record)
        .map_err(|error| fail(format!("Cannot encode related-test evidence: {error}.")))?;
    if bytes.len() > MAX_ENTRY_BYTES
        || (!st.related_tests.contains_key(&st.open) && st.related_tests.len() >= MAX_CHECKS)
        || st
            .related_tests
            .iter()
            .filter(|(position, _)| **position != st.open)
            .map(|(_, value)| value.to_string().len())
            .sum::<usize>()
            + bytes.len()
            > MAX_TOTAL_BYTES
    {
        return Err(fail(
            "The related-test run record exceeds its size limit.".into(),
        ));
    }
    evidence.push(structured_evidence(
        &repo.top,
        &st.run,
        "related-tests",
        &bytes,
    )?);
    record
        .as_object_mut()
        .expect("checked evidence object")
        .remove("schema");
    Ok(record)
}

/// Record the resolved `test.selection: "auto"` of this check, from the in-memory value that
/// the pack kept for the checked tree (contract §9, "Test selection evidence").
fn record_test_selection(
    repo: &Repo,
    st: &RunState,
    step: &str,
    tree: &str,
    evidence: &mut Vec<adlc_evidence::EvidenceRef>,
    notices: &mut Vec<String>,
) -> Result<(), Refusal> {
    let Some(record) = adlc_packs::steps::statement_test_selection(
        &state::run_dir(&repo.common_dir, &st.run),
        step,
        tree,
    )
    .map_err(|error| Refusal::new("evidence", error.message, error.next))?
    else {
        return Ok(());
    };
    record_test_selection_value(repo, st, step, tree, record, evidence, notices)
}

/// Validate and attach the test-selection value returned by the pack for this check.
fn record_test_selection_value(
    repo: &Repo,
    st: &RunState,
    step: &str,
    tree: &str,
    record: Value,
    evidence: &mut Vec<adlc_evidence::EvidenceRef>,
    notices: &mut Vec<String>,
) -> Result<(), Refusal> {
    let fail = |message: String| {
        Refusal::new(
            "evidence",
            message,
            "Restore the test selection evidence inputs, then call done again.",
        )
    };
    let Some((mode, record_step, record_tree)) = adlc_packs::auto_selection::read(&record) else {
        return Err(fail("The test-selection evidence is invalid.".into()));
    };
    if record_step != step {
        return Err(fail(
            "The test-selection evidence names another step.".into(),
        ));
    }
    if !record_tree.eq_ignore_ascii_case(tree) {
        return Err(fail(
            "The test-selection evidence names another tree.".into(),
        ));
    }
    evidence.push(structured_evidence(
        &repo.top,
        &st.run,
        adlc_evidence::TEST_SELECTION_EVIDENCE,
        record.to_string().as_bytes(),
    )?);
    notices.push(match mode {
        adlc_packs::auto_selection::Mode::Related => format!(
            "Step `{step}` ran the related tests that the core picked (`test.selection` is `auto`)."
        ),
        adlc_packs::auto_selection::Mode::Configured(fallback) => format!(
            "Step `{step}` ran the configured test commands (`test.selection` is `auto`): {}.",
            fallback.sentence()
        ),
    });
    Ok(())
}

/// Record a flaky pass of this step's tests with both logs, so it is never a plain
/// pass (contract §6). The pack saved it for the tree that the statement certifies.
fn record_flaky(
    repo: &Repo,
    st: &RunState,
    step: &str,
    tree: &str,
    evidence: &mut Vec<adlc_evidence::EvidenceRef>,
    notices: &mut Vec<String>,
) -> Result<Vec<Value>, Refusal> {
    let Some(bytes) =
        adlc_packs::steps::statement_flaky(&state::run_dir(&repo.common_dir, &st.run), step, tree)
            .map_err(|e| Refusal::new("evidence", e.message, e.next))?
    else {
        return Ok(Vec::new());
    };
    evidence.push(structured_evidence(
        &repo.top,
        &st.run,
        adlc_evidence::FLAKY_EVIDENCE,
        &bytes,
    )?);
    let record: adlc_evidence::FlakyEvidence =
        serde_json::from_slice(&bytes).expect("checked flaky-pass record");
    let failed: Vec<String> = record
        .reruns
        .iter()
        .flat_map(|rerun| rerun.failed.iter().map(|target| format!("`{target}`")))
        .collect();
    notices.push(format!(
        "Step `{step}` passed only when the core reran the failed test files {} once. The run records a flaky pass; the `tests` reviewer and the gate comment name it. Fix the flaky test in a separate change.",
        failed.join(", ")
    ));
    Ok(flaky_entries(step, tree, &record))
}

/// Record the frozen test files that this step's tests did not prove to run, so the pass on
/// the exit code alone is visible (contract §11.1, "Frozen tests that the core did not
/// prove"). The pack saved the record for the tree that the statement certifies.
fn record_unproven(
    repo: &Repo,
    st: &RunState,
    step: &str,
    tree: &str,
    evidence: &mut Vec<adlc_evidence::EvidenceRef>,
    notices: &mut Vec<String>,
) -> Result<(), Refusal> {
    let Some(bytes) = adlc_packs::steps::statement_unproven(
        &state::run_dir(&repo.common_dir, &st.run),
        step,
        tree,
    )
    .map_err(|e| Refusal::new("evidence", e.message, e.next))?
    else {
        return Ok(());
    };
    evidence.push(structured_evidence(
        &repo.top,
        &st.run,
        adlc_evidence::UNPROVEN_EVIDENCE,
        &bytes,
    )?);
    let record: adlc_evidence::UnprovenTests =
        serde_json::from_slice(&bytes).expect("checked unproven-tests record");
    notices.push(unproven_notice(step, &record));
    Ok(())
}

/// Record the slow Appendix checks that this build put off to the final tree, so the gate
/// can refuse a certificate that leaves them pending (contract §6, "`build`: slow checks at
/// the end").
fn record_deferred_checks(
    repo: &Repo,
    st: &RunState,
    step: &str,
    tree: &str,
    evidence: &mut Vec<adlc_evidence::EvidenceRef>,
) -> Result<(), Refusal> {
    let run_dir = state::run_dir(&repo.common_dir, &st.run);
    adlc_packs::steps::stamp_check_results_tree(&run_dir, step, tree);
    let Some(bytes) = adlc_packs::steps::statement_deferred_checks(&run_dir, step, tree)
        .map_err(|e| Refusal::new("evidence", e.message, e.next))?
    else {
        return Ok(());
    };
    evidence.push(structured_evidence(
        &repo.top,
        &st.run,
        "deferred-checks",
        &bytes,
    )?);
    Ok(())
}

/// The most frozen test files that the notice names.
const UNPROVEN_NOTICE_FILES: usize = 10;

fn unproven_notice(step: &str, record: &adlc_evidence::UnprovenTests) -> String {
    let quoted = |names: &[String]| {
        names
            .iter()
            .map(|name| format!("`{name}`"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let shown = record.files.len().min(UNPROVEN_NOTICE_FILES);
    let more = match record.files.len() - shown {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    format!(
        "Step `{step}` passed on the exit code of the test command. The core did not prove that the tests of test-first in {}{more} ran: it has no per-file results from {} for them. The run records this; the `tests` reviewer and the gate comment name it.",
        quoted(&record.files[..shown]),
        quoted(&record.commands)
    )
}

/// Name the static commands that `step` reused on the same tree, with each one's time. The
/// record counts only for the tree it names.
fn record_reused_static(
    repo: &Repo,
    st: &RunState,
    step: &str,
    tree: &str,
    evidence: &mut Vec<adlc_evidence::EvidenceRef>,
    notices: &mut Vec<String>,
) -> Result<(), Refusal> {
    let Some(reused) =
        adlc_packs::static_overlap::reused(&state::run_dir(&repo.common_dir, &st.run), step)
            .map_err(|e| Refusal::new("evidence", e.message, e.next))?
    else {
        return Ok(());
    };
    if reused["tree"] != tree {
        return Ok(());
    }
    let bytes = serde_json::to_vec(&reused).map_err(|e| {
        Refusal::new(
            "evidence",
            format!("Cannot encode the reused static checks: {e}."),
            "Call done to rerun static checks.",
        )
    })?;
    evidence.push(structured_evidence(
        &repo.top,
        &st.run,
        adlc_packs::static_overlap::EVIDENCE,
        &bytes,
    )?);
    let from = reused["step"].as_str().unwrap_or("build");
    let mut checks = Vec::new();
    let mut steps: Vec<String> = Vec::new();
    for check in reused["checks"].as_array().into_iter().flatten() {
        let Some(key) = check["check"].as_str() else {
            continue;
        };
        checks.push(format!("`{key}`"));
        let check_step = check["step"].as_str().unwrap_or(from);
        if !steps.iter().any(|seen| seen == check_step) {
            steps.push(check_step.to_owned());
        }
    }
    let steps_text = if steps.len() == 1 {
        format!("step `{}`", steps[0])
    } else {
        format!(
            "steps {}",
            steps
                .iter()
                .map(|step| format!("`{step}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    notices.push(format!(
        "Step `{step}` reused the passing {} that ran in {steps_text} on the same tree.",
        checks.join(", ")
    ));
    Ok(())
}

/// Name the test command results that `step` reused, with the tree and step that ran each.
/// The record counts only for the tree it names, the statement's own tree.
fn record_reused_tests(
    repo: &Repo,
    st: &RunState,
    step: &str,
    tree: &str,
    evidence: &mut Vec<adlc_evidence::EvidenceRef>,
    notices: &mut Vec<String>,
) -> Result<(), Refusal> {
    let Some(reused) =
        adlc_packs::test_overlap::reused(&state::run_dir(&repo.common_dir, &st.run), step)
            .map_err(|e| Refusal::new("evidence", e.message, e.next))?
    else {
        return Ok(());
    };
    if reused["tree"] != tree {
        return Ok(());
    }
    let bytes = serde_json::to_vec(&reused).map_err(|e| {
        Refusal::new(
            "evidence",
            format!("Cannot encode the reused test results: {e}."),
            "Call done to rerun the checks.",
        )
    })?;
    evidence.push(structured_evidence(
        &repo.top,
        &st.run,
        adlc_packs::test_overlap::EVIDENCE,
        &bytes,
    )?);
    let mut commands = Vec::new();
    let mut steps: Vec<String> = Vec::new();
    let mut trees: Vec<String> = Vec::new();
    for command in reused["commands"].as_array().into_iter().flatten() {
        let Some(text) = command["command"].as_str() else {
            continue;
        };
        commands.push(format!("`{text}`"));
        let command_step = command["step"].as_str().unwrap_or(step);
        if !steps.iter().any(|seen| seen == command_step) {
            steps.push(command_step.to_owned());
        }
        let command_tree = command["tree"].as_str().unwrap_or(tree);
        if !trees.iter().any(|seen| seen == command_tree) {
            trees.push(command_tree.to_owned());
        }
    }
    let steps_text = if steps.len() == 1 {
        format!("step `{}`", steps[0])
    } else {
        format!(
            "steps {}",
            steps
                .iter()
                .map(|step| format!("`{step}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let tree_text = if trees.len() == 1 && trees[0] == tree {
        "on the same tree".to_owned()
    } else {
        format!(
            "on {}",
            trees
                .iter()
                .map(|tree| format!("tree `{tree}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    notices.push(format!(
        "Step `{step}` reused the passing test results of {} that ran in {steps_text} {tree_text}.",
        commands.join(", ")
    ));
    Ok(())
}

/// Record the checked commit before advancing. A retry reuses the local statement
/// after a failed push only while its subject and result are unchanged.
pub(crate) fn record(
    repo: &Repo,
    st: &RunState,
    step: &str,
    table: &StepTable,
    proof: Option<&CleanHead<'_>>,
    mode: Option<&crate::eval::EvalMode>,
    mutation: Option<&Value>,
) -> Result<Recorded, Refusal> {
    record_inner(
        repo,
        st,
        step,
        table,
        proof,
        mode,
        mutation.map_or(MutationRecord::None, MutationRecord::Totals),
    )
}

pub(crate) fn record_mutation_tool_error(
    repo: &Repo,
    st: &RunState,
    table: &StepTable,
    proof: Option<&CleanHead<'_>>,
    mode: Option<&crate::eval::EvalMode>,
    error: &adlc_evidence::MutationToolError,
) -> Result<Recorded, Refusal> {
    record_inner(
        repo,
        st,
        "mutation",
        table,
        proof,
        mode,
        MutationRecord::ToolError(error),
    )
}

/// Record an incomplete mutation without claiming a pass or special waiver evidence.
pub(crate) fn record_mutation_incomplete(
    repo: &Repo,
    st: &RunState,
    table: &StepTable,
    proof: Option<&CleanHead<'_>>,
    mode: Option<&crate::eval::EvalMode>,
    reason: &str,
) -> Result<Recorded, Refusal> {
    if reason.trim().is_empty() {
        return Err(Refusal::new(
            "evidence",
            "An incomplete mutation needs a reason.",
            "Give the reason mutation did not complete, then retry done.",
        ));
    }
    record_inner(
        repo,
        st,
        "mutation",
        table,
        proof,
        mode,
        MutationRecord::Incomplete(reason),
    )
}

/// Record a `pass` statement of `build` or a `fail` statement of `mutation` whose check failed
/// only in tests that fail the same way on the run base (contract §6, "Tests that fail the same way on the run
/// base"). The check's record must name the step and the checked tree.
pub(crate) fn record_failed_on_base(
    repo: &Repo,
    st: &RunState,
    step: &str,
    table: &StepTable,
    proof: Option<&CleanHead<'_>>,
    mode: Option<&crate::eval::EvalMode>,
) -> Result<Recorded, Refusal> {
    record_inner(repo, st, step, table, proof, mode, MutationRecord::OnBase)
}

/// Record a `fail` statement of `build` or `mutation` whose failure the owner chose to carry
/// forward through the remaining safe phases (contract §6, "Build failure: fix or continue").
pub(crate) fn record_continued_failure(
    repo: &Repo,
    st: &RunState,
    step: &str,
    table: &StepTable,
    proof: Option<&CleanHead<'_>>,
    mode: Option<&crate::eval::EvalMode>,
    record: &adlc_evidence::ContinuedFailure,
) -> Result<Recorded, Refusal> {
    record_inner(
        repo,
        st,
        step,
        table,
        proof,
        mode,
        MutationRecord::Continued(record),
    )
}

enum MutationRecord<'a> {
    None,
    Totals(&'a Value),
    ToolError(&'a adlc_evidence::MutationToolError),
    Incomplete(&'a str),
    OnBase,
    Continued(&'a adlc_evidence::ContinuedFailure),
}

fn record_inner(
    repo: &Repo,
    st: &RunState,
    step: &str,
    table: &StepTable,
    proof: Option<&CleanHead<'_>>,
    mode: Option<&crate::eval::EvalMode>,
    mutation: MutationRecord<'_>,
) -> Result<Recorded, Refusal> {
    let on_base = matches!(mutation, MutationRecord::OnBase);
    let continued = match mutation {
        MutationRecord::Continued(record) => Some(record),
        _ => None,
    };
    let (mutation, tool_error, incomplete) = match mutation {
        MutationRecord::None | MutationRecord::OnBase | MutationRecord::Continued(_) => {
            (None, None, None)
        }
        MutationRecord::Totals(totals) => (Some(totals), None, None),
        MutationRecord::ToolError(error) => (None, Some(error), None),
        MutationRecord::Incomplete(reason) => (None, None, Some(reason)),
    };
    if !checked(step) {
        return Ok(Recorded::default());
    }
    require_clean_or_head(repo, step, proof)?;
    if closed(repo, st)? {
        return Ok(Recorded::default());
    }
    let reference = st.branch.as_ref().map_or_else(
        || "HEAD^{commit}".into(),
        |branch| format!("refs/heads/{branch}^{{commit}}"),
    );
    let head = commit(&repo.top, &reference).map_err(|error| {
        Refusal::new(
            "evidence",
            error.message,
            "Make the first commit, then retry done.",
        )
    })?;
    if commit(&repo.top, "HEAD^{commit}")? != head {
        return Err(Refusal::new(
            "evidence",
            "HEAD differs from the run's branch commit.",
            format!(
                "Check out {}, then retry done.",
                st.branch.as_deref().unwrap_or("HEAD")
            ),
        ));
    }
    // Git printed `head` for a `^{commit}` resolution: later reads can reuse it.
    let head = adlc_evidence::reuse_commit(&repo.top, &head, || Ok::<_, Refusal>(head.clone()))?;
    let origin = crate::publication::has_origin(repo)?;
    let base = match adlc_evidence::default_base(&repo.top).map_err(failure)? {
        adlc_evidence::DefaultBase::Found(reference) => {
            let reference = format!("{reference}^{{commit}}");
            let commit = match adlc_evidence::batched_rev(&repo.top, &reference) {
                Some(commit) => commit,
                None => git(&repo.top, &["rev-parse", "--verify", &reference])?,
            };
            Some(adlc_evidence::reuse_commit(&repo.top, &commit, || {
                Ok::<_, Refusal>(commit.clone())
            })?)
        }
        _ => None,
    };
    // The subject's diff reads the same merge base, so it reuses this answer.
    let merge_base = |base: &str| {
        adlc_evidence::reuse_merge_base(&repo.top, base, &head, || {
            if adlc_evidence::linear_ancestry(&repo.top, &head, base, 256) == Some(true) {
                return Ok(base.to_owned());
            }
            let output = adlc_evidence::git_read_command(&repo.top)
                .map_err(|error| Err(failure(error)))?
                .env("GIT_NO_REPLACE_OBJECTS", "1")
                .args(["merge-base", base, &head])
                .output()
                .map_err(|error| {
                    Err(Refusal::new(
                        "evidence",
                        format!("Cannot run git: {error}."),
                        "Fix the cause that the message names, then retry done.",
                    ))
                })?;
            if !output.status.success() {
                return Err(Ok(output));
            }
            Ok(String::from_utf8_lossy(&output.stdout)
                .trim_end()
                .to_string())
        })
    };
    if origin && base.is_none() {
        return Err(Refusal::new(
            "evidence",
            "The origin default branch has no usable base commit.",
            format!("{}, then retry done.", adlc_evidence::SET_HEAD),
        ));
    }
    let base = if !origin {
        base.filter(|base| merge_base(base).is_ok())
    } else if let Some(base) = base {
        let output = match merge_base(&base) {
            Ok(_) => None,
            Err(Err(refusal)) => return Err(refusal),
            Err(Ok(output)) => Some(output),
        };
        if output
            .as_ref()
            .is_some_and(|output| output.status.code() == Some(1))
        {
            let shallow = git(&repo.top, &["rev-parse", "--is-shallow-repository"])?;
            let (message, next) = match shallow.as_str() {
                "true" => (
                    "The origin default branch and the run branch have no shared history in this shallow clone.",
                    "Run `git fetch --unshallow origin`, then retry done.",
                ),
                "false" => (
                    "The origin default branch and the run branch have no shared history.",
                    "Rebase the run branch onto the origin default branch, or fetch the history that connects them, then retry done.",
                ),
                _ => {
                    return Err(Refusal::new(
                        "evidence",
                        format!(
                            "git rev-parse --is-shallow-repository printed {shallow:?}, not true or false."
                        ),
                        "Check the repository with `git rev-parse --is-shallow-repository`, then retry done.",
                    ));
                }
            };
            return Err(Refusal::new("evidence", message, next));
        } else if let Some(output) = output {
            return Err(Refusal::new(
                "evidence",
                format!(
                    "Cannot find the run's merge base: git merge-base exited with {}. {}",
                    output.status,
                    crate::signals::git_stderr("merge-base", &output.stderr)
                ),
                "Fix the git error above, then retry done.",
            ));
        } else {
            Some(base)
        }
    } else {
        None
    };
    // A run on an unmerged parent branch certifies its own commits only: the diff starts at the
    // parent's tip while the branch carries the parent (contract §3, "The stack base").
    let base = match crate::signals::active_stack(
        &repo.top,
        &crate::state::run_dir(&repo.common_dir, &st.run),
        &head,
    ) {
        Some(stack) => Some(stack.tip),
        None => base,
    };
    let digest = adlc_evidence::subject(
        &repo.top,
        &head,
        base.as_deref()
            .map(|base| adlc_evidence::Change { base, run: &st.run }),
    )
    .map_err(failure)?;
    let review = if crate::second_opinion_step::review_like(step) {
        Some(
            crate::second_opinion_step::terminal(&state::run_dir(&repo.common_dir, &st.run), step)
                .map_err(|message| {
                    Refusal::new(
                        "evidence",
                        message,
                        format!("Restore {step}.json and retry done."),
                    )
                })?
                .ok_or_else(|| {
                    Refusal::new(
                        "evidence",
                        format!(
                            "{} has no terminal result to record.",
                            adlc_review::step::Kind::for_step(step).title()
                        ),
                        format!("Call next to see what {step} still needs. Do that work, then call done."),
                    )
                })?,
        )
    } else {
        None
    };
    let mut result = review
        .as_ref()
        .map_or(StepResult::Pass, |review| review.result.clone());
    if let Some(error) = tool_error {
        if error.shape_problem().is_some() || error.tree != digest.git_tree {
            return Err(Refusal::new(
                "evidence",
                "The mutation tool-error record does not match the checked tree or its required fields.",
                "Restore the checked tree and rerun mutation.",
            ));
        }
        result = StepResult::NotRun {
            reason: error.reason.clone(),
        };
    }
    if let Some(reason) = incomplete {
        result = StepResult::NotRun {
            reason: reason.into(),
        };
    }
    // The check failed, only in tests that fail the same way on the run base. A `build` or
    // `static-checks` statement passes with the record; a `mutation` statement records the
    // failure.
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let mut on_base_known = None;
    let on_base = if on_base {
        if let Some(record) =
            adlc_packs::base_failures::known_statement_record(&dir, step, &digest.git_tree)
        {
            result = if step == "mutation" {
                StepResult::Fail
            } else {
                StepResult::Pass
            };
            on_base_known = Some(record);
            None
        } else if let Some(record) =
            adlc_packs::base_failures::statement_record(&dir, step, &digest.git_tree)
        {
            result = if matches!(step, "build" | "static-checks") {
                StepResult::Pass
            } else {
                StepResult::Fail
            };
            Some(record)
        } else {
            return Err(Refusal::new(
                "evidence",
                format!(
                    "The record of the tests that fail on the run base does not match step `{step}` and the checked tree."
                ),
                format!("Call done to run {step} again."),
            ));
        }
    } else {
        None
    };
    let continued = if let Some(record) = continued {
        if record.shape_problem().is_some() || record.step != step || record.tree != digest.git_tree
        {
            return Err(Refusal::new(
                "evidence",
                format!(
                    "The continued-failure record does not match step `{step}` and the checked tree."
                ),
                format!("Call done to run {step} again."),
            ));
        }
        result = StepResult::Fail;
        Some(record)
    } else {
        None
    };
    // A mutation check that found code using a changed test file did not run (§6).
    if step == "mutation"
        && let Some(reason) = mutation.and_then(|totals| totals["notRun"].as_str())
    {
        result = StepResult::NotRun {
            reason: reason.into(),
        };
    }
    // A mutation step with mutation off ran no mutant (§6, "Mutation: off"). Only a run that
    // fixed the mode off records it.
    let off = match mutation
        .filter(|_| step == "mutation")
        .map(|totals| &totals["off"])
    {
        None | Some(Value::Null) => None,
        Some(source) => {
            let fixed = st
                .mutation_mode
                .as_ref()
                .filter(|choice| choice.mode() == adlc_packs::config::MutationMode::Off);
            match (source.as_str(), fixed) {
                (Some(source), Some(choice)) if choice.source == source => {
                    result = StepResult::NotRun {
                        reason: adlc_evidence::MUTATION_OFF_REASON.into(),
                    };
                    Some(source.to_owned())
                }
                _ => {
                    return Err(Refusal::new(
                        "evidence",
                        "The mutation check ran no mutant, but this run's mutation mode is not off.",
                        "Call done to run mutation again.",
                    ));
                }
            }
        }
    };
    let reviewed_pass = review.is_some() && result == StepResult::Pass;
    let mut notices = Vec::new();
    if off.is_some()
        && let Some(totals) = mutation
    {
        notices.push(format!(
            "{} The run continues without a mutation pass.",
            adlc_packs::mutation::preview::line(&totals["preview"])
        ));
    }
    if let Some(error) = tool_error {
        notices.push(format!(
            "Mutation did not complete: {} The run continues without a mutation pass.",
            error.reason
        ));
    }
    if let Some(reason) = incomplete {
        notices.push(format!(
            "Mutation did not complete: {reason} The run continues without a mutation pass."
        ));
    }
    // Changed code without mutants passed; tell the person which files.
    if step == "mutation"
        && let Some(notice) = mutation.and_then(|totals| totals["nothingToMutate"].as_str())
    {
        notices.push(notice.to_owned());
    }
    if let Some(review) = &review {
        // require_clean has already refused uncommitted files. This is the
        // separate case of a different commit made after the review snapshot.
        if review.reviewed_tree != digest.git_tree {
            if result == StepResult::Pass {
                result = StepResult::NeedsAttention;
            }
            notices.push(format!(
                "HEAD differs from the reviewed snapshot tree. No passing {step} was recorded."
            ));
        }
        if reviewed_pass && result != StepResult::Pass {
            notices.push("Restore the reviewed tree, commit the restored changes, then call done; otherwise ask the owner to stop this run and start a new one (stop it with the `confirm` action, kind `stop`).".into());
        } else if review.result == StepResult::NeedsAttention
            && review.reviewed_tree != digest.git_tree
        {
            // Only an owner handoff has questions to show. A not-run review
            // that the owner continued has none.
            notices.push(format!(
                "Call next to see the run's current {step} questions and status."
            ));
        }
        if let Some(reason) = &review.notice {
            notices.push(reason.clone());
        }
    }
    let review_pending = reviewed_pass && result != StepResult::Pass;
    let autofix = review.as_ref().map(|review| review.autofix);
    let (reviewers, mut evidence, missing_capabilities) = review.map_or_else(
        || (vec![], vec![], vec![]),
        |review| {
            (
                review.reviewers,
                review.evidence,
                review.missing_capabilities,
            )
        },
    );
    if let Some(error) = tool_error {
        let bytes = serde_json::to_vec(error).map_err(|error| {
            Refusal::new(
                "evidence",
                format!("Cannot encode the mutation tool-error record: {error}."),
                "Retry mutation to record its result.",
            )
        })?;
        evidence.push(structured_evidence(
            &repo.top,
            &st.run,
            adlc_evidence::MUTATION_TOOL_ERROR_EVIDENCE,
            &bytes,
        )?);
    }
    if let Some(record) = &on_base {
        let bytes = serde_json::to_vec(record).map_err(|error| {
            Refusal::new(
                "evidence",
                format!("Cannot encode the base failure record: {error}."),
                format!("Call done to run {step} again."),
            )
        })?;
        evidence.push(structured_evidence(
            &repo.top,
            &st.run,
            adlc_evidence::BASE_FAILURES_EVIDENCE,
            &bytes,
        )?);
        notices.push(on_base_notice(step, record));
    }
    if let Some(record) = &on_base_known {
        let bytes = serde_json::to_vec(record).map_err(|error| {
            Refusal::new(
                "evidence",
                format!("Cannot encode the known base failure record: {error}."),
                format!("Call done to run {step} again."),
            )
        })?;
        evidence.push(structured_evidence(
            &repo.top,
            &st.run,
            adlc_evidence::KNOWN_BASE_FAILURES_EVIDENCE,
            &bytes,
        )?);
        notices.push(known_on_base_notice(record));
    }
    let mut unrelated_tests = on_base.as_ref().map(unrelated_entries).unwrap_or_default();
    if let Some(record) = &on_base_known {
        unrelated_tests.extend(known_unrelated_entries(record));
    }
    if let Some(record) = continued {
        let bytes = serde_json::to_vec(record).map_err(|error| {
            Refusal::new(
                "evidence",
                format!("Cannot encode the continued-failure record: {error}."),
                format!("Call done to run {step} again."),
            )
        })?;
        evidence.push(structured_evidence(
            &repo.top,
            &st.run,
            adlc_evidence::CONTINUED_FAILURE_EVIDENCE,
            &bytes,
        )?);
        notices.push(if step == "mutation" {
            "Mutation did not complete because a check failed on this tree and continued with its failure recorded. Mutation is recorded as `fail` (incomplete, not passed), and the gate stays red.".into()
        } else {
            format!(
                "Step `{step}` did not pass: its failure is recorded as `fail` (`build-failure-continued`), and the run continues through the remaining safe phases. The gate stays red until the failure is fixed."
            )
        });
    }
    if let (Some(source), Some(totals)) = (&off, mutation) {
        let record = adlc_evidence::MutationOff {
            schema: adlc_evidence::MUTATION_OFF_SCHEMA.into(),
            source: source.clone(),
            tree: digest.git_tree.clone(),
            mutants: totals["preview"]["mutants"].as_u64().unwrap_or(0),
            files: totals["preview"]["files"].as_u64().unwrap_or(0),
        };
        let bytes = serde_json::to_vec(&record).map_err(|error| {
            Refusal::new(
                "evidence",
                format!("Cannot encode the mutation-off record: {error}."),
                "Retry mutation to record its result.",
            )
        })?;
        evidence.push(structured_evidence(
            &repo.top,
            &st.run,
            adlc_evidence::MUTATION_OFF_EVIDENCE,
            &bytes,
        )?);
    }
    // A review-like statement names the endpoint that judged it: every review role runs
    // through the harness (contract §9.2, "Review endpoint evidence").
    if crate::second_opinion_step::review_like(step) {
        let record = serde_json::json!({
            "schema": crate::routes::ENDPOINT_SCHEMA,
            "route": "harness",
            "host": null,
        });
        evidence.push(structured_evidence(
            &repo.top,
            &st.run,
            crate::routes::ENDPOINT_EVIDENCE,
            record.to_string().as_bytes(),
        )?);
    }
    // A review-like statement records the autofix level that its step used (contract §9.2,
    // "Review autofix evidence").
    if let Some(level) = autofix {
        let record = serde_json::json!({
            "schema": adlc_evidence::AUTOFIX_SCHEMA,
            "level": level.as_str(),
        });
        evidence.push(structured_evidence(
            &repo.top,
            &st.run,
            &format!("{}{}", adlc_evidence::AUTOFIX_EVIDENCE, level.as_str()),
            record.to_string().as_bytes(),
        )?);
    }
    if step == "static-checks" {
        record_replaced_checks(repo, st, &mut evidence, &mut notices)?;
    }
    if matches!(step, "test-first" | "build" | "static-checks" | "mutation") {
        record_reused_static(
            repo,
            st,
            step,
            &digest.git_tree,
            &mut evidence,
            &mut notices,
        )?;
    }
    if matches!(step, "test-first" | "build" | "static-checks") {
        record_reused_tests(
            repo,
            st,
            step,
            &digest.git_tree,
            &mut evidence,
            &mut notices,
        )?;
    }
    let full_after_review = matches!(step, "build" | "static-checks")
        && crate::signals::load(&state::run_dir(&repo.common_dir, &st.run))?.is_some_and(
            |signals| crate::signals::build_after_review(&signals.derived.steps, st.open),
        );
    let base_proof = if matches!(step, "base-proof" | "test-first") {
        match std::fs::read(state::run_dir(&repo.common_dir, &st.run).join("base-proof.json")) {
            Ok(bytes) => Some(bytes),
            Err(error) if step == "test-first" && error.kind() == std::io::ErrorKind::NotFound => {
                None
            }
            Err(error) => {
                return Err(Refusal::new(
                    "evidence",
                    format!("Cannot read base-proof evidence: {error}."),
                    format!("Call done to rerun {step}."),
                ));
            }
        }
    } else {
        None
    };
    let config_only_no_test = step == "base-proof"
        && base_proof
            .as_deref()
            .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
            .is_some_and(|proof| {
                proof["schema"] == "adlc.base-proof/1" && proof["kind"] == "config-only-no-test"
            });
    let static_without_test = if step == "static-checks" && !full_after_review {
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let ctx = crate::steps::CheckCtx {
            top: &repo.top,
            run: &st.run,
            folder: st.folder(),
            state_dir: &dir,
            answers: &st.answers,
            on_done: true,
            eval: mode,
        };
        crate::build_steps::config_only_static_without_test(&ctx, &digest.git_tree).map_err(
            |outcome| match outcome {
                crate::steps::Outcome::NotReady { message, next } => {
                    Refusal::new("evidence", message, next)
                }
                crate::steps::Outcome::Refused(refusal) => refusal,
                _ => Refusal::new(
                    "evidence",
                    "Cannot verify the static-checks proof context.",
                    "Restore the run's statement chain, then call done.",
                ),
            },
        )?
    } else {
        false
    };
    // A `test-first` after a build that changed no production code ran no test command. It
    // records why instead (contract §6, "`test-first` after `build`").
    let no_test_proof = if step == "test-first" {
        match std::fs::read(
            state::run_dir(&repo.common_dir, &st.run).join(crate::build_steps::NO_TEST_PROOF_FILE),
        ) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(Refusal::new(
                    "evidence",
                    format!("Cannot read the no-test-proof record: {error}."),
                    "Call done to rerun test-first.",
                ));
            }
        }
    } else {
        None
    };
    if let Some(bytes) = &no_test_proof {
        evidence.push(structured_evidence(
            &repo.top,
            &st.run,
            "no-test-proof",
            bytes,
        )?);
    }
    if matches!(
        step,
        "test-first" | "base-proof" | "build" | "static-checks"
    ) && !config_only_no_test
        && !static_without_test
        && no_test_proof.is_none()
    {
        record_test_scope(repo, st, step, &mut evidence, &mut notices)?;
    }
    let mut related_tests = None;
    let mut flaky_tests = Vec::new();
    if matches!(step, "build" | "static-checks") {
        related_tests = record_related_tests(
            repo,
            st,
            step,
            &digest.git_tree,
            &mut evidence,
            &mut notices,
        )?;
        record_test_selection(
            repo,
            st,
            step,
            &digest.git_tree,
            &mut evidence,
            &mut notices,
        )?;
        flaky_tests = record_flaky(
            repo,
            st,
            step,
            &digest.git_tree,
            &mut evidence,
            &mut notices,
        )?;
        record_unproven(
            repo,
            st,
            step,
            &digest.git_tree,
            &mut evidence,
            &mut notices,
        )?;
        record_deferred_checks(repo, st, step, &digest.git_tree, &mut evidence)?;
    } else if step == "base-proof" {
        flaky_tests = record_flaky(
            repo,
            st,
            step,
            &digest.git_tree,
            &mut evidence,
            &mut notices,
        )?;
    }
    if let Some(bytes) = &base_proof {
        if step == "base-proof" {
            let proof: Value = serde_json::from_slice(bytes).unwrap_or(Value::Null);
            if proof["kind"] == "new-failure-on-red-base"
                && let Some(names) = proof["baseFailures"].as_array()
                && !names.is_empty()
            {
                let dir = state::run_dir(&repo.common_dir, &st.run);
                let observed = adlc_packs::base_failures::known_observations(&dir);
                let mut tests = Vec::new();
                for name in names.iter().filter_map(Value::as_str) {
                    if let Some(known) = observed.iter().find(|known| known.name == name) {
                        tests.push(format!(
                            "`{name}` (failed on the run base at `{}`, log `{}`)",
                            known.step, known.log
                        ));
                    } else {
                        tests.push(format!("`{name}`"));
                    }
                }
                let base = proof["base"].as_str().unwrap_or_default();
                notices.push(format!(
                    "Step `base-proof` proved the change on a red run base `{base}`: {}. The core recorded each base failure in `{}`. The run goes on.",
                    tests.join(", "),
                    adlc_packs::base_failures::KNOWN_FILE,
                ));
            }
        }
        evidence.push(structured_evidence(
            &repo.top,
            &st.run,
            "base-proof",
            bytes,
        )?);
    }
    if step == "base-proof" {
        evidence.extend(retroactive_evidence(repo, st)?);
    }
    if matches!(step, "build" | "static-checks" | "certificate") {
        record_broad_tests(repo, st, step, &mut evidence, &mut notices)?;
    }
    record_left_to_ci(
        repo,
        st,
        step,
        &digest.git_tree,
        &digest.git_commit,
        &mut evidence,
        &mut notices,
    )?;
    // Invalid inventory items that no record names do not stop the step; say which they are.
    if matches!(step, "build" | "static-checks")
        && let Some(notice) = crate::file_reconcile::notice(
            &state::run_dir(&repo.common_dir, &st.run),
            &digest.git_tree,
        )
    {
        notices.push(notice);
    }
    let notice = (!notices.is_empty()).then(|| notices.join(" "));
    let mutation = mutation.filter(|_| step == "mutation" && result == StepResult::Pass);
    let entries = adlc_evidence::read_chain(&repo.top, &st.run).map_err(failure)?;
    // A person's waiver can follow the statement it waives. Look past it, so a
    // retry does not record the waived statement again and void the waiver.
    let mut last = None;
    for (_, bytes) in entries.iter().rev() {
        let statement: Statement = serde_json::from_slice(bytes).map_err(|error| {
            Refusal::new(
                "evidence",
                format!("Cannot read the last statement: {error}."),
                "Restore the certificate ref, then retry done.",
            )
        })?;
        if statement.predicate.step != adlc_evidence::WAIVER_STEP {
            last = Some(statement);
            break;
        }
    }
    if let Some(last) = last
        && last.predicate.step == step
        && last.predicate.result == result
        && last.predicate.reviewers == reviewers
        && (last.predicate.evidence == evidence
                // A retry after writing this statement can reuse the mutation
                // result. Keep the totals for the call that wrote the pass.
                || (mutation.is_some()
                    && matches!(last.predicate.evidence.as_slice(), [entry] if entry.name == "mutation")))
        && last.predicate.missing_capabilities == missing_capabilities
        && last
            .subject
            .iter()
            .any(|s| s.name == "change" && s.digest == digest)
    {
        crate::signing::chain_report(repo, &st.run, &adlc_evidence::Verify::Unsigned)?;
        return Ok(Recorded {
            notice,
            related_tests,
            review_pending,
            flaky_tests,
            unrelated_tests,
        });
    }
    if let Some(mutation) = mutation {
        evidence.push(structured_evidence(
            &repo.top,
            &st.run,
            "mutation",
            mutation.to_string().as_bytes(),
        )?);
    }
    let statement = Statement {
        _type: STATEMENT_TYPE.into(),
        subject: vec![Subject {
            name: "change".into(),
            digest,
        }],
        predicate_type: PREDICATE_TYPE.into(),
        predicate: Predicate {
            eval: st.eval,
            ticket: st.run.clone(),
            step: step.into(),
            result,
            signals: crate::signals::signal_ids(&state::run_dir(&repo.common_dir, &st.run), table)?,
            reviewers,
            missing_capabilities,
            evidence,
            tool: Tool {
                version: crate::version().into(),
                policy: None,
            },
            previous: None,
            time: adlc_evidence::timestamp(),
        },
    };
    adlc_evidence::append_local(
        &repo.top,
        &st.run,
        statement,
        &crate::signing::for_run(repo, st, mode)?.signer,
    )
    .map_err(failure)?;
    Ok(Recorded {
        notice,
        related_tests,
        review_pending,
        flaky_tests,
        unrelated_tests,
    })
}

/// The notice of a step that failed only in tests that fail the same way on the run base.
pub(crate) fn on_base_notice(step: &str, record: &adlc_evidence::BaseFailures) -> String {
    let tests = adlc_packs::base_failures::test_lines(record, 10).join(", ");
    let what = if step == "mutation" {
        "Mutation is incomplete: its test command fails without mutants".to_owned()
    } else {
        format!("Step `{step}` failed")
    };
    let result = if step == "mutation" {
        "records `mutation` as failed, so the gate stays red and the pull request stays a draft"
            .to_owned()
    } else {
        format!(
            "records `{step}` as passed with the record of those tests, so the gate names them in a notice"
        )
    };
    format!(
        "{what}, only in tests that fail the same way on the run base `{}`: {tests}. The core ran the same command or its failed tests there and compared the failures. The run goes on and {result}. Fix those tests on the base branch in a separate pull request.",
        record.base
    )
}

/// The notice of a build that passed with known base failures.
pub(crate) fn known_on_base_notice(record: &adlc_evidence::KnownBaseFailures) -> String {
    let all = known_failures(record);
    let count = all.len();
    let shown = all.len().min(10);
    let mut tests = all[..shown]
        .iter()
        .map(|failure| known_test_text(failure))
        .collect::<Vec<_>>()
        .join(", ");
    if count > shown {
        tests.push_str(&format!(" and {} more", count - shown));
    }
    if record.step == "mutation" {
        return format!(
            "Mutation is incomplete: its test command fails without mutants, only in tests that are known base failures on the run base `{}`: {tests}. The core saw each test fail on the run base earlier in the run. The run records `mutation` as failed, so the gate stays red and the pull request stays a draft. Fix those tests on the base branch in a separate pull request.",
            record.base
        );
    }
    format!(
        "Step `{}` passed with a warning: {count} {} failed on the run base `{}` and also failed at HEAD: {tests}. The core saw each test fail on the run base earlier in the run. The run goes on, the gate names them in a notice, and the CI of the pull request runs these tests again. Fix those tests on the base branch in a separate pull request.",
        record.step,
        if count == 1 { "test" } else { "tests" },
        record.base
    )
}

/// A local certificate lets a retry skip recording the step again and reach
/// close_run's existing-certificate path to publish the refs.
pub fn closed(repo: &Repo, st: &RunState) -> Result<bool, Refusal> {
    crate::signing::chain_report(repo, &st.run, &adlc_evidence::Verify::Unsigned)?;
    let entries = adlc_evidence::read_chain(&repo.top, &st.run).map_err(failure)?;
    let Some((_, bytes)) = entries.last() else {
        return Ok(false);
    };
    let last: Statement = serde_json::from_slice(bytes).map_err(|error| {
        Refusal::new(
            "evidence",
            format!("Cannot read the last statement: {error}."),
            "Restore the certificate ref, then retry done.",
        )
    })?;
    let reference = st.branch.as_ref().map_or_else(
        || "HEAD^{commit}".into(),
        |branch| format!("refs/heads/{branch}^{{commit}}"),
    );
    let head = commit(&repo.top, &reference)?;
    Ok(
        matches!(last.predicate.step.as_str(), "certificate" | "minimal")
            && last
                .subject
                .iter()
                .any(|s| s.name == "change" && s.digest.git_commit == head),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn unproven_notice_names_the_commands_and_at_most_ten_files() {
        if std::env::var_os("ADLC_TEST_MUTATION_TOOL_ERROR_CHILD").is_some() {
            let top = crate::testutil::temp_repo("statement-helpers");
            std::fs::create_dir_all(top.join(".adlc")).unwrap();
            std::fs::write(
                top.join(".adlc/config.json"),
                r#"{"signing":{"mode":"unsigned"}}"#,
            )
            .unwrap();
            std::fs::write(top.join("base.txt"), "Synthetic content\n").unwrap();
            crate::testutil::git(&top, &["add", "."]).unwrap();
            crate::testutil::git(
                &top,
                &["commit", "--quiet", "--no-gpg-sign", "-m", "Synthetic base"],
            )
            .unwrap();
            let repo = crate::git::discover(&top).unwrap();
            base_failure_rows(&top, &repo);
            known_base_failure_rows(&top, &repo);
            mutation_tool_error_rows(&top, &repo);
            return;
        }
        let mut record = adlc_evidence::UnprovenTests {
            schema: adlc_evidence::UNPROVEN_SCHEMA.into(),
            step: "build".into(),
            tree: "a".repeat(40),
            files: vec!["src/a.test.ts".into()],
            commands: vec!["turbo run test".into(), "nx test".into()],
        };
        assert_eq!(
            super::unproven_notice("build", &record),
            "Step `build` passed on the exit code of the test command. The core did not prove that the tests of test-first in `src/a.test.ts` ran: it has no per-file results from `turbo run test`, `nx test` for them. The run records this; the `tests` reviewer and the gate comment name it."
        );
        record.files = (10..23).map(|n| format!("src/t{n}.test.ts")).collect();
        let notice = super::unproven_notice("static-checks", &record);
        assert!(
            notice.starts_with("Step `static-checks` passed on the exit code")
                && notice.contains("`src/t19.test.ts` and 3 more ran:")
                && !notice.contains("src/t20.test.ts"),
            "{notice}"
        );
        let repo = flagged_repo("statement-evidence");
        related_evidence_rows(&repo);
        test_selection_evidence_rows(&repo);
        let config = crate::testutil::temp_dir("mutation-tool-error-git-config");
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        adlc_conformance::test_env::isolate_git_config(&mut child);
        let output = child
            .args([
                "--exact",
                "statements::tests::unproven_notice_names_the_commands_and_at_most_ten_files",
                "--nocapture",
            ])
            .env("ADLC_TEST_MUTATION_TOOL_ERROR_CHILD", "1")
            .env(adlc_conformance::test_env::GIT_CONFIG_FROM_PARENT, "1")
            .env("GIT_CONFIG_GLOBAL", config.join("missing-global"))
            .env("GIT_CONFIG_SYSTEM", config.join("missing-system"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("XDG_CONFIG_HOME", &config.path)
            .output()
            .unwrap();
        adlc_conformance::test_env::assert_ran_one_test(&output);
    }

    #[test]
    fn reused_test_results_name_the_earlier_tree_and_step() {
        use serde_json::json;
        let repo = flagged_repo("reused-test-results");
        let run = "T-00000000000000000000000001";
        let state: crate::state::RunState = serde_json::from_value(json!({
            "run":run,"request":"Synthetic request","session":"holder","open":2,
            "status":"open","flail":{},"waiting_for":"agent","questions":[],"answers":[]
        }))
        .unwrap();
        let dir = crate::state::run_dir(&repo.common_dir, run);
        std::fs::create_dir_all(&dir).unwrap();
        let old_tree = "a".repeat(40);
        let new_tree = "b".repeat(40);
        let record = json!({
            "schema": "adlc.test-overlap/1",
            "step": "build",
            "tree": new_tree,
            "configDigest": "sha256:config",
            "commands": [{
                "command": "cargo test --offline -p demo",
                "result": "pass",
                "ms": 1200,
                "step": "build",
                "tree": old_tree,
            }],
        });
        std::fs::write(
            dir.join("test-results-reused.json"),
            json!({"records": [{
                "reusedBy": "build",
                "schema": "adlc.test-overlap/1",
                "step": "build",
                "tree": new_tree,
                "configDigest": "sha256:config",
                "commands": record["commands"],
            }]})
            .to_string(),
        )
        .unwrap();
        for (name, step, tree, present) in [
            ("the statement's own tree", "build", new_tree.as_str(), true),
            ("another tree", "build", old_tree.as_str(), false),
            ("another step", "static-checks", new_tree.as_str(), false),
        ] {
            let mut evidence = Vec::new();
            let mut notices = Vec::new();
            super::record_reused_tests(&repo, &state, step, tree, &mut evidence, &mut notices)
                .unwrap();
            assert_eq!(evidence.len(), usize::from(present), "{name}");
            if present {
                assert_eq!(evidence[0].name, "reused-test-results", "{name}");
                assert!(
                    notices.iter().any(|notice| notice.contains(&old_tree)
                        && notice.contains("step `build`")
                        && notice.contains("cargo test --offline -p demo")),
                    "{name}: {notices:?}"
                );
            } else {
                assert!(notices.is_empty(), "{name}: {notices:?}");
            }
        }
    }

    /// Exercise the same in-memory value that the pack hands to the statement writer.
    fn related_evidence_rows(repo: &crate::git::Repo) {
        use serde_json::{Value, json};
        let repo = repo.clone();
        let run = "T-00000000000000000000000001";
        let st: crate::state::RunState = serde_json::from_value(json!({
            "run":run,"request":"Synthetic request","session":"holder","open":2,
            "status":"open","flail":{},"waiting_for":"agent","questions":[],"answers":[]
        }))
        .unwrap();
        let tree = "a".repeat(40);
        for (step, commands, expected) in [
            (
                "build",
                json!([
                    {"command":"example-test focus", "reason":"Changed behavior", "tests":[{"path":"tests/focus.rs","name":null}], "verified":false,"count":"unknown","warning":null},
                    {"command":"example-test zero", "reason":"Nearby behavior", "tests":[{"path":"tests/zero.rs","name":null}], "verified":true,"count":"zero","warning":"The runner reported zero executed tests."}
                ]),
                vec![
                    "Step `build` could not verify test execution for `example-test focus`.",
                    "Step `build` reported zero tests for `example-test zero`.",
                ],
            ),
            (
                "static-checks",
                json!([
                    {"command":"example-test ok", "reason":"Changed behavior", "tests":[{"path":"tests/focus.rs","name":null}], "verified":true,"count":3,"warning":null}
                ]),
                vec![],
            ),
        ] {
            let record = json!({"schema":"adlc.related-tests-run/1", "step":step, "tree":tree,
                "source":"agent", "commands":commands, "uncertainty":"Custom execution",
                "runTimePathGaps":null});
            let mut evidence = Vec::new();
            let mut notices = Vec::new();
            let saved = super::record_related_value(
                &repo,
                &st,
                step,
                &tree,
                record.clone(),
                &mut evidence,
                &mut notices,
            )
            .unwrap();
            let mut expected_state = record.clone();
            expected_state.as_object_mut().unwrap().remove("schema");
            assert_eq!(saved, expected_state, "{step}");
            assert_eq!(notices, expected, "{step}");
            assert_eq!(evidence.len(), 1, "{step}");
            assert_eq!(evidence[0].name, "related-tests", "{step}");
            let digest = evidence[0].digest.strip_prefix("sha256:").unwrap();
            let reference = format!(
                "refs/adlc/evidence/{}/{run}:sha256/{digest}",
                adlc_evidence::shard(run)
            );
            let stored: Value =
                serde_json::from_str(&super::git(&repo.top, &["show", &reference]).unwrap())
                    .unwrap();
            assert_eq!(stored, record, "{step}");
        }
        // Run-time path gaps: each row has the gaps value and the notice it adds, or `None`
        // when the core refuses the value.
        let ok = json!([{"command":"example-test ok", "reason":"Changed behavior", "tests":[], "verified":true,"count":3,"warning":null}]);
        for (name, gaps, expected) in [
            (
                "a missed test",
                json!({"count":1,"missed":[{"test":"tests/data.rs","changed":"fixtures/a.csv"}],"capReached":false,"scanError":false}),
                Some(vec![
                    "Step `build` may miss 1 test file that reaches a changed file through a run-time path.",
                ]),
            ),
            (
                "a scan error",
                json!({"count":0,"missed":[],"capReached":false,"scanError":true}),
                Some(vec![
                    "Step `build` may miss tests that reach a changed file through a run-time path (scan incomplete).",
                ]),
            ),
            ("no gap", json!(null), Some(vec![])),
            ("another shape", json!({"count":"many"}), None),
        ] {
            let record = json!({"schema":"adlc.related-tests-run/1", "step":"build", "tree":tree,
                "source":"deterministic", "commands":ok, "uncertainty":null, "runTimePathGaps":gaps});
            let mut evidence = Vec::new();
            let mut notices = Vec::new();
            let saved = super::record_related_value(
                &repo,
                &st,
                "build",
                &tree,
                record,
                &mut evidence,
                &mut notices,
            );
            match expected {
                Some(expected) => {
                    assert!(saved.is_ok(), "{name}");
                    assert_eq!(notices, expected, "{name}");
                }
                None => assert!(saved.is_err(), "{name}"),
            }
        }
    }

    /// A check that resolved `test.selection: "auto"` records its mode and reason as
    /// `test-selection` evidence and one notice; invalid values refuse with the stated next
    /// action (contract §9, "Test selection evidence").
    fn test_selection_evidence_rows(repo: &crate::git::Repo) {
        use adlc_packs::auto_selection::{Fallback, Mode};
        use serde_json::{Value, json};
        let repo = repo.clone();
        let run = "T-00000000000000000000000003";
        let st: crate::state::RunState = serde_json::from_value(json!({
            "run":run,"request":"Synthetic request","session":"holder","open":2,
            "status":"open","flail":{},"waiting_for":"agent","questions":[],"answers":[]
        }))
        .unwrap();
        let tree = "a".repeat(40);
        let configured = |fallback: Fallback, sentence: &str| -> (Mode, String) {
            (
                Mode::Configured(fallback),
                format!(
                    "Step `build` ran the configured test commands (`test.selection` is `auto`): {sentence}."
                ),
            )
        };
        let valid = [
            (
                "related",
                Mode::Related,
                tree.clone(),
                "Step `build` ran the related tests that the core picked (`test.selection` is `auto`)."
                    .to_owned(),
            ),
            (
                "broad tests in CI",
                configured(
                    Fallback::parse("broad-tests-ci").unwrap(),
                    r#"test.broadTests is "ci""#,
                )
                .0,
                tree.clone(),
                configured(
                    Fallback::parse("broad-tests-ci").unwrap(),
                    r#"test.broadTests is "ci""#,
                )
                .1,
            ),
            (
                "affected runner",
                configured(
                    Fallback::AffectedRunner,
                    "a configured command is an affected-style runner",
                )
                .0,
                tree.clone(),
                configured(
                    Fallback::AffectedRunner,
                    "a configured command is an affected-style runner",
                )
                .1,
            ),
            (
                "core cannot select",
                configured(
                    Fallback::CoreCannotSelect,
                    "the core cannot pick the related tests itself",
                )
                .0,
                tree.clone(),
                configured(
                    Fallback::CoreCannotSelect,
                    "the core cannot pick the related tests itself",
                )
                .1,
            ),
            (
                "leaves out nothing",
                configured(
                    Fallback::LeavesOutNothing,
                    "the related tests are all the tests of the configured commands",
                )
                .0,
                tree.clone(),
                configured(
                    Fallback::LeavesOutNothing,
                    "the related tests are all the tests of the configured commands",
                )
                .1,
            ),
            (
                "too many commands",
                configured(
                    Fallback::TooManyCommands,
                    "the related tests need more than 4 commands",
                )
                .0,
                tree.clone(),
                configured(
                    Fallback::TooManyCommands,
                    "the related tests need more than 4 commands",
                )
                .1,
            ),
            (
                "selection budget",
                configured(
                    Fallback::SelectionBudget,
                    "selecting the related tests took longer than 1 s",
                )
                .0,
                tree.clone(),
                configured(
                    Fallback::SelectionBudget,
                    "selecting the related tests took longer than 1 s",
                )
                .1,
            ),
            (
                "tree in any letter case",
                Mode::Related,
                tree.to_uppercase(),
                "Step `build` ran the related tests that the core picked (`test.selection` is `auto`)."
                    .to_owned(),
            ),
        ];
        for (name, mode, record_tree, expected_notice) in valid {
            let record = adlc_packs::auto_selection::record("build", &record_tree, mode);
            let mut evidence = Vec::new();
            let mut notices = Vec::new();
            super::record_test_selection_value(
                &repo,
                &st,
                "build",
                &tree,
                record.clone(),
                &mut evidence,
                &mut notices,
            )
            .unwrap_or_else(|refusal| panic!("{name}: {}", refusal.message));
            assert_eq!(evidence.len(), 1, "{name}");
            assert_eq!(
                evidence[0].name,
                adlc_evidence::TEST_SELECTION_EVIDENCE,
                "{name}"
            );
            let bytes = adlc_evidence::read_evidence(&repo.top, run, &evidence[0])
                .unwrap()
                .expect("the evidence ref holds the record");
            let stored: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(stored, record, "{name}");
            assert_eq!(notices, [expected_notice], "{name}");
        }
        let base = || adlc_packs::auto_selection::record("build", &tree, Mode::Related);
        let mut related_with_reason = base();
        related_with_reason["reason"] = json!("broad-tests-ci");
        let mut unknown_reason = base();
        unknown_reason["mode"] = json!("configured");
        unknown_reason["reason"] = json!("made-up");
        let mut configured_without_reason = base();
        configured_without_reason["mode"] = json!("configured");
        let mut other_tree = base();
        other_tree["tree"] = json!("b".repeat(40));
        let mut other_step = base();
        other_step["step"] = json!("static-checks");
        let mut other_setting = base();
        other_setting["setting"] = json!("related");
        let mut other_schema = base();
        other_schema["schema"] = json!("adlc.test-selection/2");
        let mut extra_key = base();
        extra_key["extra"] = json!(true);
        for (name, record) in [
            ("related with a reason", related_with_reason),
            ("unknown reason", unknown_reason),
            ("configured without a reason", configured_without_reason),
            ("other tree", other_tree),
            ("other step", other_step),
            ("other setting", other_setting),
            ("other schema", other_schema),
            ("extra key", extra_key),
        ] {
            let mut evidence = Vec::new();
            let mut notices = Vec::new();
            let refusal = super::record_test_selection_value(
                &repo,
                &st,
                "build",
                &tree,
                record,
                &mut evidence,
                &mut notices,
            )
            .expect_err(name);
            assert_eq!(refusal.code, "evidence", "{name}");
            assert_eq!(
                refusal.next, "Restore the test selection evidence inputs, then call done again.",
                "{name}"
            );
            assert!(evidence.is_empty() && notices.is_empty(), "{name}");
        }
    }

    /// A failing `build` and `mutation` statement with verified base failures: the record must
    /// match the step and the tree, the pull request lines name each test, and mutation matches
    /// only the same command and failure (contract §6, "Tests that fail the same way on the run
    /// base").
    fn base_failure_rows(top: &crate::testutil::Scratch, repo: &crate::git::Repo) {
        use adlc_evidence::{BaseFailureCommand, BaseFailures, Statement, StepResult};
        use serde_json::json;

        let top = top.to_path_buf();
        let repo = repo.clone();
        let run = "T-00000000000000000000000002";
        let dir = crate::state::run_dir(&repo.common_dir, run);
        std::fs::create_dir_all(&dir).unwrap();
        adlc_packs::changes::record_base(&top, &dir).unwrap();
        let st: crate::state::RunState = serde_json::from_value(json!({
            "run":run,"request":"Synthetic request","branch":null,"session":"holder","open":0,
            "status":"open","flail":{},"waiting_for":"agent","questions":[],"answers":[]
        }))
        .unwrap();
        let table = crate::steps::StepTable::new(
            ["build", "static-checks", "mutation"]
                .into_iter()
                .map(|id| crate::steps::Step {
                    id,
                    instruction: "Call done.",
                    may_write: &[],
                    why: "Record the outcome.",
                    check: |_| crate::steps::Outcome::Continue,
                    dispatch: None,
                })
                .collect(),
        )
        .unwrap();
        let git = |args: &[&str]| crate::testutil::git(&top, args).unwrap().trim().to_owned();
        let tree = git(&["rev-parse", "HEAD^{tree}"]);
        let command = "cargo test --offline -p shipping --test it";
        // A libtest report of target `it` with the failed tests `names`, each with `message`.
        let output = |names: &[String], message: &str| {
            let mut out = format!("running {} tests\n", names.len());
            for name in names {
                out.push_str(&format!("test {name} ... FAILED\n"));
            }
            out.push_str("\nfailures:\n\n");
            for name in names {
                out.push_str(&format!(
                    "---- {name} stdout ----\nthread '{name}' (77) panicked at tests/it/a.rs:9:5:\n{message}\n\n"
                ));
            }
            out.push_str("\nfailures:\n");
            for name in names {
                out.push_str(&format!("    {name}\n"));
            }
            out.push_str(&format!("\ntest result: FAILED. 0 passed; {} failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n\nerror: test failed, to rerun pass `-p shipping --test it`\n", names.len()));
            out
        };
        let names: Vec<String> = (0..12).map(|n| format!("pipe::case_{n:02}")).collect();
        let tests = adlc_packs::base_failures::report(command, &output(&names, "Broken pipe"), &[])
            .unwrap();
        let record = |step: &str, tree: &str| BaseFailures {
            schema: adlc_evidence::BASE_FAILURES_SCHEMA.into(),
            step: step.into(),
            tree: tree.into(),
            base: git(&["rev-parse", "HEAD"]),
            base_tree: tree.into(),
            commands: vec![BaseFailureCommand {
                command: command.into(),
                exit: 101,
                base_exit: 101,
                tests: tests.clone(),
                log: "log".into(),
                base_log: "base log".into(),
            }],
        };
        let save = |record: &BaseFailures| {
            std::fs::write(
                dir.join(adlc_packs::base_failures::FILE),
                serde_json::to_vec(record).unwrap(),
            )
            .unwrap();
        };
        let proof = super::clean_head(&repo, "build").unwrap();
        let chain = || adlc_evidence::read_chain(&top, run).unwrap();
        // (case, the saved record's step and tree, the recorded step, whether it records)
        let other = "0".repeat(tree.len());
        let rows: [(&str, &str, &str, &str, bool); 5] = [
            ("another tree", "build", &other, "build", false),
            ("another step", "mutation", &tree, "build", false),
            ("build", "build", &tree, "build", true),
            (
                "static-checks",
                "static-checks",
                &tree,
                "static-checks",
                true,
            ),
            ("mutation", "mutation", &tree, "mutation", true),
        ];
        for (name, saved, saved_tree, step, records) in rows {
            save(&record(saved, saved_tree));
            let before = chain();
            let result = super::record_failed_on_base(&repo, &st, step, &table, Some(&proof), None);
            let recorded = match result {
                Ok(recorded) => recorded,
                Err(refusal) => {
                    assert!(!records, "{name}: {refusal:?}");
                    assert_eq!(refusal.code, "evidence", "{name}");
                    assert_eq!(chain(), before, "{name}");
                    continue;
                }
            };
            assert!(records, "{name}");
            assert!(
                recorded.notice.unwrap().contains("`pipe::case_00`"),
                "{name}"
            );
            let statement: Statement = serde_json::from_slice(&chain().last().unwrap().1).unwrap();
            assert_eq!(statement.predicate.step, step, "{name}");
            // A build or static-checks that fails only on the run base passes; mutation
            // still fails.
            let result = if matches!(step, "build" | "static-checks") {
                StepResult::Pass
            } else {
                StepResult::Fail
            };
            assert_eq!(statement.predicate.result, result, "{name}");
            assert!(adlc_evidence::failed_on_base(&statement), "{name}");
        }
        adlc_evidence::check_chain(&top, run, &adlc_evidence::Verify::Unsigned).unwrap();
        // The pull request names the build, static-checks and each of the twelve tests: ten
        // inline, the other two in a folded list. It says nothing about mutation.
        let lines = super::base_failure_lines(&top, run);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].starts_with("⚠️ Build failed"), "{}", lines[0]);
        assert!(
            lines[1].starts_with("⚠️ Step `static-checks` failed"),
            "{}",
            lines[1]
        );
        for line in &lines {
            assert!(line.contains("and 2 more, listed below"), "{line}");
            assert!(
                line.contains("<details><summary>2 more failed tests"),
                "{line}"
            );
            for name in &names {
                assert!(line.contains(&format!("`{name}`")), "{name}: {line}");
            }
        }
        // Mutation matches only the same command with the same failures, on the build's tree.
        let ran = |output: String| adlc_packs::command::Ran {
            exit: adlc_packs::command::Exit::Code(101),
            tail: output,
            took: std::time::Duration::ZERO,
            stderr: Some(String::new()),
            late_output: false,
        };
        let one = vec![names[0].clone()];
        for (case, command, output, matches) in [
            (
                "the same failure",
                command,
                output(&one, "Broken pipe"),
                true,
            ),
            (
                "another message",
                command,
                output(&one, "Connection reset"),
                false,
            ),
            (
                "another test",
                command,
                output(&["pipe::new".to_string()], "Broken pipe"),
                false,
            ),
            (
                "another command",
                "cargo test --offline -p shipping --test it -- pipe::",
                output(&one, "Broken pipe"),
                false,
            ),
        ] {
            let found =
                adlc_packs::base_failures::mutation_incomplete(&top, run, command, &ran(output));
            assert_eq!(found.is_some(), matches, "{case}");
            if let Some(found) = found {
                assert_eq!(found.step, "mutation");
                assert_eq!(found.tree, tree);
                assert_eq!(found.shape_problem(), None);
            }
        }
    }

    fn known_base_failure_rows(top: &crate::testutil::Scratch, repo: &crate::git::Repo) {
        let top = top.to_path_buf();
        let repo = repo.clone();
        let failure = |name: &str, base_run: &str| adlc_evidence::KnownBaseFailure {
            target: "-p shop --test it".into(),
            name: name.into(),
            lines: vec!["expected 1 to be 2".into()],
            source_step: "base-proof".into(),
            source_log: "output/base-proof/run-a.log".into(),
            source_lines: vec!["other line".into()],
            base_run: base_run.into(),
            base_exit: if base_run == "passed" { 0 } else { 101 },
        };
        let record = adlc_evidence::KnownBaseFailures {
            schema: adlc_evidence::KNOWN_BASE_FAILURES_SCHEMA.into(),
            step: "build".into(),
            tree: "a".repeat(40),
            base: "c".repeat(40),
            base_tree: "d".repeat(40),
            commands: vec![adlc_evidence::KnownBaseFailureCommand {
                command: "cargo test --offline -p shop --test it".into(),
                exit: 101,
                log: "head log".into(),
                failures: vec![
                    failure("pipe::other", "other-lines"),
                    failure("pipe::passed", "passed"),
                ],
            }],
        };
        assert_eq!(record.shape_problem(), None);
        let notice = super::known_on_base_notice(&record);
        for part in [
            "Step `build` passed with a warning",
            "`pipe::passed` in `-p shop --test it`",
            "failed on the run base at `base-proof`, log `output/base-proof/run-a.log`",
            "the base passed it in another run",
            "`pipe::other` in `-p shop --test it`",
            "this build's base run failed it with other lines",
            "its failure lines differ from the run-base failure",
            &format!("run base `{}`", "c".repeat(40)),
            "the CI of the pull request runs these tests again",
        ] {
            assert!(notice.contains(part), "{part}: {notice}");
        }
        let mut many = record.clone();
        let template = many.commands[0].failures[0].clone();
        many.commands[0].failures = (0..12)
            .map(|n| adlc_evidence::KnownBaseFailure {
                name: format!("pipe::case_{n:02}"),
                ..template.clone()
            })
            .collect();
        many.commands[0]
            .failures
            .sort_by(|a, b| (&a.target, &a.name).cmp(&(&b.target, &b.name)));
        assert_eq!(many.shape_problem(), None);
        let line = super::known_base_failure_line(&many);
        assert!(line.starts_with("⚠️ Build passed with a warning"), "{line}");
        assert!(line.contains("and 2 more, listed below"), "{line}");
        assert!(
            line.contains("<details><summary>2 more tests that failed on the run base"),
            "{line}"
        );
        assert!(
            line.contains("The CI of this pull request runs these tests again."),
            "{line}"
        );
        for n in 0..12 {
            assert!(line.contains(&format!("`pipe::case_{n:02}`")), "{line}");
        }
        // The statement writer records the warning with its evidence and the PR line.
        let run = "T-00000000000000000000000003";
        let dir = crate::state::run_dir(&repo.common_dir, run);
        std::fs::create_dir_all(&dir).unwrap();
        adlc_packs::changes::record_base(&top, &dir).unwrap();
        let st: crate::state::RunState = serde_json::from_value(serde_json::json!({
            "run":run,"request":"Synthetic request","branch":null,"session":"holder","open":0,
            "status":"open","flail":{},"waiting_for":"agent","questions":[],"answers":[]
        }))
        .unwrap();
        let table = crate::steps::StepTable::new(
            ["build", "static-checks", "mutation"]
                .into_iter()
                .map(|id| crate::steps::Step {
                    id,
                    instruction: "Call done.",
                    may_write: &[],
                    why: "Record the outcome.",
                    check: |_| crate::steps::Outcome::Continue,
                    dispatch: None,
                })
                .collect(),
        )
        .unwrap();
        let git = |args: &[&str]| crate::testutil::git(&top, args).unwrap().trim().to_owned();
        let tree = git(&["rev-parse", "HEAD^{tree}"]);
        let head = git(&["rev-parse", "HEAD"]);
        let record = adlc_evidence::KnownBaseFailures {
            schema: adlc_evidence::KNOWN_BASE_FAILURES_SCHEMA.into(),
            step: "build".into(),
            tree: tree.clone(),
            base: head.clone(),
            base_tree: tree.clone(),
            commands: vec![adlc_evidence::KnownBaseFailureCommand {
                command: "cargo test --offline -p shop --test it".into(),
                exit: 101,
                log: "head log".into(),
                failures: vec![failure("pipe::case", "passed")],
            }],
        };
        std::fs::write(
            dir.join(adlc_packs::base_failures::KNOWN_STATEMENT_FILE),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        let proof = super::clean_head(&repo, "build").unwrap();
        let recorded =
            super::record_failed_on_base(&repo, &st, "build", &table, Some(&proof), None).unwrap();
        let notice = recorded.notice.unwrap();
        for part in [
            "Step `build` passed with a warning",
            "`pipe::case` in `-p shop --test it`",
            "output/base-proof/run-a.log",
            "the base passed it in another run",
            "the CI of the pull request runs these tests again",
        ] {
            assert!(notice.contains(part), "{part}: {notice}");
        }
        let chain = adlc_evidence::read_chain(&top, run).unwrap();
        let statement: adlc_evidence::Statement =
            serde_json::from_slice(&chain.last().unwrap().1).unwrap();
        assert_eq!(statement.predicate.step, "build");
        assert_eq!(statement.predicate.result, adlc_evidence::StepResult::Pass);
        assert!(
            statement
                .predicate
                .evidence
                .iter()
                .any(|entry| { entry.name == adlc_evidence::KNOWN_BASE_FAILURES_EVIDENCE })
        );
        adlc_evidence::check_chain(&top, run, &adlc_evidence::Verify::Unsigned).unwrap();
        let lines = super::base_failure_lines(&top, run);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].contains("⚠️ Build passed with a warning"),
            "{}",
            lines[0]
        );
        assert!(
            lines[0].contains("The CI of this pull request runs these tests again."),
            "{}",
            lines[0]
        );
        // Static checks can carry the same warning for the same tests.
        let record = adlc_evidence::KnownBaseFailures {
            step: "static-checks".into(),
            ..record
        };
        std::fs::write(
            dir.join(adlc_packs::base_failures::KNOWN_STATEMENT_FILE),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        let recorded =
            super::record_failed_on_base(&repo, &st, "static-checks", &table, Some(&proof), None)
                .unwrap();
        let notice = recorded.notice.unwrap();
        for part in [
            "Step `static-checks` passed with a warning",
            "`pipe::case` in `-p shop --test it`",
            "the CI of the pull request runs these tests again",
        ] {
            assert!(notice.contains(part), "{part}: {notice}");
        }
        let chain = adlc_evidence::read_chain(&top, run).unwrap();
        let statement: adlc_evidence::Statement =
            serde_json::from_slice(&chain.last().unwrap().1).unwrap();
        assert_eq!(statement.predicate.step, "static-checks");
        assert_eq!(statement.predicate.result, adlc_evidence::StepResult::Pass);
        assert!(adlc_evidence::built_with_known_base_failures(&statement));
        adlc_evidence::check_chain(&top, run, &adlc_evidence::Verify::Unsigned).unwrap();
        // A mutation baseline that fails in the same known tests is incomplete.
        let output = "running 1 test\ntest pipe::case ... FAILED\n\nfailures:\n\n---- pipe::case stdout ----\nthread 'pipe::case' (7) panicked at tests/it/a.rs:9:5:\nhead failure\n\nfailures:\n    pipe::case\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n\nerror: test failed, to rerun pass `-p shop --test it`\n";
        let ran = adlc_packs::command::Ran {
            exit: adlc_packs::command::Exit::Code(101),
            tail: output.into(),
            took: std::time::Duration::ZERO,
            stderr: Some(String::new()),
            late_output: false,
        };
        let baseline = adlc_packs::base_failures::mutation_incomplete_known(
            &top,
            run,
            "cargo test --offline -p shop --test it",
            &ran,
        )
        .expect("the known base failure leaves mutation incomplete");
        assert_eq!(baseline.step, "mutation");
        assert_eq!(baseline.shape_problem(), None);
        assert_eq!(baseline.commands[0].failures[0].name, "pipe::case");
        // A failing mutation baseline carries the same known record and still fails.
        let record = adlc_evidence::KnownBaseFailures {
            step: "mutation".into(),
            ..record
        };
        std::fs::write(
            dir.join(adlc_packs::base_failures::KNOWN_STATEMENT_FILE),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        let recorded =
            super::record_failed_on_base(&repo, &st, "mutation", &table, Some(&proof), None)
                .unwrap();
        let notice = recorded.notice.unwrap();
        assert!(notice.contains("Mutation is incomplete"), "{notice}");
        assert!(notice.contains("known base failures"), "{notice}");
        let chain = adlc_evidence::read_chain(&top, run).unwrap();
        let statement: adlc_evidence::Statement =
            serde_json::from_slice(&chain.last().unwrap().1).unwrap();
        assert_eq!(statement.predicate.step, "mutation");
        assert_eq!(statement.predicate.result, adlc_evidence::StepResult::Fail);
        assert!(adlc_evidence::built_with_known_base_failures(&statement));
        adlc_evidence::check_chain(&top, run, &adlc_evidence::Verify::Unsigned).unwrap();
        let lines = super::base_failure_lines(&top, run);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[1].contains("⚠️ Step `static-checks` passed with a warning"),
            "{}",
            lines[1]
        );
    }

    fn mutation_tool_error_rows(top: &crate::testutil::Scratch, repo: &crate::git::Repo) {
        let top = top.to_path_buf();
        let repo = repo.clone();
        use adlc_evidence::{
            MUTATION_TOOL_ERROR_EVIDENCE, MUTATION_TOOL_ERROR_REASON, MUTATION_TOOL_ERROR_SCHEMA,
            MutationToolError, MutationToolErrorKind, MutationToolErrorStage, Statement,
            StepResult,
        };
        use serde_json::json;

        fn assert_statement(
            repo: &std::path::Path,
            run: &str,
            bytes: &[u8],
            expected: &MutationToolError,
        ) {
            let statement: Statement = serde_json::from_slice(bytes).unwrap();
            assert_eq!(statement.predicate.step, "mutation");
            assert_eq!(
                statement.predicate.result,
                StepResult::NotRun {
                    reason: MUTATION_TOOL_ERROR_REASON.into()
                }
            );
            assert_eq!(statement.subject[0].digest.git_tree, expected.tree);
            assert_eq!(statement.predicate.evidence.len(), 1);
            let evidence = &statement.predicate.evidence[0];
            assert_eq!(evidence.name, MUTATION_TOOL_ERROR_EVIDENCE);
            let blob = adlc_evidence::read_evidence(repo, run, evidence)
                .unwrap()
                .expect("tool-error blob");
            assert_eq!(blob, serde_json::to_vec(expected).unwrap());
            assert!(expected.matches_statement(&statement));
        }

        let run = "T-00000000000000000000000001";
        let st: crate::state::RunState = serde_json::from_value(json!({
            "run":run,"request":"Synthetic request","branch":null,"session":"holder","open":0,
            "status":"open","flail":{},"waiting_for":"agent","questions":[],"answers":[]
        }))
        .unwrap();
        let table = crate::steps::StepTable::new(vec![crate::steps::Step {
            id: "mutation",
            instruction: "Call done.",
            may_write: &[],
            why: "Record the mutation outcome.",
            check: |_| crate::steps::Outcome::Continue,
            dispatch: None,
        }])
        .unwrap();
        let tree = crate::testutil::git(&top, &["rev-parse", "HEAD^{tree}"])
            .unwrap()
            .trim()
            .to_owned();
        let receipt = MutationToolError {
            schema: MUTATION_TOOL_ERROR_SCHEMA.into(),
            kind: MutationToolErrorKind::BuiltinMutatorInit,
            stage: MutationToolErrorStage::PackAsset,
            pack: "rust".into(),
            attempts: 2,
            reason: MUTATION_TOOL_ERROR_REASON.into(),
            tree,
            restoration_verified: true,
            prior_completed: 1,
            prior_pending: 2,
        };
        let proof = super::clean_head(&repo, "mutation").unwrap();
        let record = |receipt: &MutationToolError| {
            super::record_mutation_tool_error(&repo, &st, &table, Some(&proof), None, receipt)
        };
        assert_eq!(super::current_mutation_incomplete(&top, run), None);
        let first = record(&receipt).expect("valid receipt");
        assert!(first.notice.unwrap().contains("did not complete"));
        assert_eq!(super::current_mutation_incomplete(&top, run), None);
        let chain = adlc_evidence::read_chain(&top, run).unwrap();
        assert_eq!(chain.len(), 1, "valid receipt");
        assert_statement(&top, run, &chain[0].1, &receipt);
        adlc_evidence::check_chain(&top, run, &adlc_evidence::Verify::Unsigned).unwrap();

        let refs = adlc_evidence::local_refs(&top, run).unwrap();
        record(&receipt).expect("same-input retry");
        assert_eq!(
            adlc_evidence::read_chain(&top, run).unwrap(),
            chain,
            "same-input retry"
        );
        assert_eq!(
            adlc_evidence::local_refs(&top, run).unwrap(),
            refs,
            "same-input retry"
        );

        for (name, invalid) in [
            (
                "stale tree",
                MutationToolError {
                    tree: "0".repeat(receipt.tree.len()),
                    ..receipt.clone()
                },
            ),
            (
                "malformed tree",
                MutationToolError {
                    tree: "bad".into(),
                    ..receipt.clone()
                },
            ),
            (
                "wrong schema",
                MutationToolError {
                    schema: "wrong".into(),
                    ..receipt.clone()
                },
            ),
            (
                "wrong reason",
                MutationToolError {
                    reason: "unknown".into(),
                    ..receipt.clone()
                },
            ),
            (
                "invalid pack",
                MutationToolError {
                    pack: "not a pack".into(),
                    ..receipt.clone()
                },
            ),
            (
                "one attempt",
                MutationToolError {
                    attempts: 1,
                    ..receipt.clone()
                },
            ),
            (
                "three attempts",
                MutationToolError {
                    attempts: 3,
                    ..receipt.clone()
                },
            ),
            (
                "restoration unverified",
                MutationToolError {
                    restoration_verified: false,
                    ..receipt.clone()
                },
            ),
        ] {
            match record(&invalid) {
                Err(refusal) => assert_eq!(refusal.code, "evidence", "{name}: {refusal:?}"),
                Ok(_) => panic!("{name}: invalid receipt was recorded"),
            }
            assert_eq!(
                adlc_evidence::read_chain(&top, run).unwrap(),
                chain,
                "{name}"
            );
            assert_eq!(
                adlc_evidence::local_refs(&top, run).unwrap(),
                refs,
                "{name}"
            );
        }

        let changed = MutationToolError {
            stage: MutationToolErrorStage::MutatorLoad,
            prior_pending: 3,
            ..receipt.clone()
        };
        let changed_result = record(&changed);
        let after = adlc_evidence::read_chain(&top, run).unwrap();
        match changed_result {
            Ok(_) => {
                assert_eq!(
                    after.len(),
                    2,
                    "changed receipt must not reuse the first statement"
                );
                assert_eq!(after[0], chain[0]);
                assert_statement(&top, run, &after[1].1, &changed);
                adlc_evidence::check_chain(&top, run, &adlc_evidence::Verify::Unsigned).unwrap();
            }
            Err(refusal) => {
                assert_eq!(refusal.code, "evidence", "changed receipt: {refusal:?}");
                assert_eq!(
                    after, chain,
                    "refused changed receipt must not alter the chain"
                );
            }
        }

        let dir = crate::state::run_dir(&repo.common_dir, run);
        std::fs::create_dir_all(dir.join("mutation")).unwrap();
        for (file, contents) in [
            ("mutation/result.json", "prior mutation results"),
            ("mutation/explained.json", "prior explained results"),
        ] {
            std::fs::write(dir.join(file), contents).unwrap();
        }
        for (name, reason, added) in [
            ("blocked", "The mutation check is blocked.", true),
            ("retry", "The mutation check is blocked.", false),
            ("changed reason", "The mutation check timed out.", true),
        ] {
            let before = adlc_evidence::read_chain(&top, run).unwrap();
            let recorded =
                super::record_mutation_incomplete(&repo, &st, &table, Some(&proof), None, reason)
                    .unwrap();
            assert!(recorded.notice.unwrap().contains(reason), "{name}");
            let after = adlc_evidence::read_chain(&top, run).unwrap();
            assert_eq!(after.len(), before.len() + usize::from(added), "{name}");
            assert_eq!(&after[..before.len()], before, "{name}");
            let statement: Statement = serde_json::from_slice(&after.last().unwrap().1).unwrap();
            assert_eq!(statement.predicate.step, "mutation", "{name}");
            assert_eq!(
                statement.predicate.result,
                StepResult::NotRun {
                    reason: reason.into()
                },
                "{name}"
            );
            assert!(statement.predicate.evidence.is_empty(), "{name}");
            assert_eq!(
                super::current_mutation_incomplete(&top, run).as_deref(),
                Some(reason),
                "{name}"
            );
            let target = adlc_evidence::waiver_target(&top, run, "mutation")
                .unwrap()
                .expect("ordinary not-run can require a waiver");
            assert_eq!(target.reason, reason, "{name}");
            assert!(target.existing.is_none(), "{name}");
            adlc_evidence::check_chain(&top, run, &adlc_evidence::Verify::Unsigned).unwrap();
        }
        let before = adlc_evidence::read_chain(&top, run).unwrap();
        for reason in ["", "  \n "] {
            let refusal = match super::record_mutation_incomplete(
                &repo,
                &st,
                &table,
                Some(&proof),
                None,
                reason,
            ) {
                Err(refusal) => refusal,
                Ok(_) => panic!("an empty reason must be refused"),
            };
            assert_eq!(refusal.code, "evidence");
            assert_eq!(adlc_evidence::read_chain(&top, run).unwrap(), before);
        }
        std::fs::write(top.join("base.txt"), "dirty\n").unwrap();
        let refusal = match super::record_mutation_incomplete(
            &repo,
            &st,
            &table,
            None,
            None,
            "The mutation check is blocked.",
        ) {
            Err(refusal) => refusal,
            Ok(_) => panic!("a dirty tree must be refused"),
        };
        assert_eq!(refusal.code, "uncommitted-changes");
        assert_eq!(adlc_evidence::read_chain(&top, run).unwrap(), before);
        for (file, contents) in [
            ("mutation/result.json", "prior mutation results"),
            ("mutation/explained.json", "prior explained results"),
        ] {
            assert_eq!(std::fs::read_to_string(dir.join(file)).unwrap(), contents);
        }
        crate::testutil::git(&top, &["restore", "base.txt"]).unwrap();
        crate::testutil::git(
            &top,
            &[
                "commit",
                "--quiet",
                "--allow-empty",
                "--no-gpg-sign",
                "-m",
                "Later commit",
            ],
        )
        .unwrap();
        let refusal = match super::record_mutation_incomplete(
            &repo,
            &st,
            &table,
            Some(&proof),
            None,
            "The mutation check is blocked.",
        ) {
            Err(refusal) => refusal,
            Ok(_) => panic!("a stale clean-head proof must be refused"),
        };
        assert_eq!(refusal.code, "uncommitted-changes");
        assert_eq!(adlc_evidence::read_chain(&top, run).unwrap(), before);

        let proof = super::clean_head(&repo, "mutation").unwrap();
        let reason = "Mutation remains blocked.";
        for (name, step, result, expected) in [
            ("another step", "build", StepResult::Pass, Some(reason)),
            ("passed mutation", "mutation", StepResult::Pass, None),
            ("failed mutation", "mutation", StepResult::Fail, None),
        ] {
            super::record_mutation_incomplete(&repo, &st, &table, Some(&proof), None, reason)
                .unwrap();
            let chain = adlc_evidence::read_chain(&top, run).unwrap();
            let mut statement: Statement =
                serde_json::from_slice(&chain.last().unwrap().1).unwrap();
            statement.predicate.step = step.into();
            statement.predicate.result = result;
            adlc_evidence::append_local(&top, run, statement, &adlc_evidence::Signer::Unsigned)
                .unwrap();
            assert_eq!(
                super::current_mutation_incomplete(&top, run).as_deref(),
                expected,
                "{name}"
            );
        }
        super::record_mutation_incomplete(&repo, &st, &table, Some(&proof), None, reason).unwrap();
        super::record_mutation_tool_error(&repo, &st, &table, Some(&proof), None, &receipt)
            .unwrap();
        assert!(super::current_mutation_tool_error(&top, run).is_some());
        assert_eq!(super::current_mutation_incomplete(&top, run), None);

        super::record_mutation_incomplete(&repo, &st, &table, Some(&proof), None, reason).unwrap();
        let mut off_st = st.clone();
        off_st.mutation_mode = Some(crate::state::MutationChoice::new(
            adlc_packs::config::MutationMode::Off,
            "run",
        ));
        super::record(
            &repo,
            &off_st,
            "mutation",
            &table,
            Some(&proof),
            None,
            Some(&json!({"off":"run","preview":{"mutants":1,"files":1}})),
        )
        .unwrap();
        assert!(super::current_mutation_off(&top, run).is_some());
        assert_eq!(super::current_mutation_incomplete(&top, run), None);

        // Even an unreadable special record is not reported as an ordinary incomplete result.
        for (name, reason) in [
            (
                adlc_evidence::MUTATION_OFF_EVIDENCE,
                adlc_evidence::MUTATION_OFF_REASON,
            ),
            (MUTATION_TOOL_ERROR_EVIDENCE, MUTATION_TOOL_ERROR_REASON),
        ] {
            let chain = adlc_evidence::read_chain(&top, run).unwrap();
            let mut statement: Statement =
                serde_json::from_slice(&chain.last().unwrap().1).unwrap();
            statement.predicate.result = StepResult::NotRun {
                reason: reason.into(),
            };
            statement.predicate.evidence =
                vec![super::structured_evidence(&top, run, name, b"{}").unwrap()];
            adlc_evidence::append_local(&top, run, statement, &adlc_evidence::Signer::Unsigned)
                .unwrap();
            assert_eq!(
                super::current_mutation_incomplete(&top, run),
                None,
                "{name}"
            );
        }

        super::record_mutation_incomplete(&repo, &st, &table, Some(&proof), None, reason).unwrap();
        let chain = adlc_evidence::read_chain(&top, run).unwrap();
        let mut statement: Statement = serde_json::from_slice(&chain.last().unwrap().1).unwrap();
        statement.predicate.step = "plan-approval".into();
        statement.predicate.result = StepResult::Pass;
        adlc_evidence::append_person_local(
            &top,
            run,
            statement.clone(),
            &adlc_evidence::Signer::Unsigned,
            adlc_evidence::ApprovalSource::Terminal,
        )
        .unwrap();
        statement.predicate.step = adlc_evidence::BASE_MOVE_STEP.into();
        statement.predicate.evidence = vec![
            super::structured_evidence(&top, run, adlc_evidence::BASE_MOVE_EVIDENCE, b"{}")
                .unwrap(),
        ];
        adlc_evidence::append_base_move(&top, run, statement, &adlc_evidence::Signer::Unsigned)
            .unwrap();
        assert_eq!(
            super::current_mutation_incomplete(&top, run),
            None,
            "base boundary"
        );
        super::record_mutation_incomplete(&repo, &st, &table, Some(&proof), None, reason).unwrap();
        assert_eq!(
            super::current_mutation_incomplete(&top, run).as_deref(),
            Some(reason)
        );

        let reference = format!("refs/adlc/cert/{run}");
        crate::testutil::git(&top, &["update-ref", &reference, "HEAD"]).unwrap();
        assert_eq!(
            super::current_mutation_incomplete(&top, run),
            None,
            "corrupt chain"
        );
    }

    fn usage_scrub_case(case: &str, secret: &str) {
        use serde_json::{Value, json};
        let test = format!("statements::tests::usage_scrub_{case}");
        if std::env::var("ADLC_USAGE_SCRUB_CASE").as_deref() != Ok(case) {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &test, "--nocapture"])
                .env("ADLC_USAGE_SCRUB_CASE", case)
                .env("GH_TOKEN", secret)
                .env_remove("GITHUB_TOKEN")
                .env_remove("AI_GATEWAY_API_KEY")
                .env_remove("ADLC_JUDGE_API_KEY")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            adlc_conformance::test_env::assert_ran_one_test(&output);
            return;
        }
        let repo = flagged_repo("usage-scrub");
        let st: crate::state::RunState = serde_json::from_value(json!({"run":"T-00000000000000000000000001","request":"sample","branch":null,"session":"holder","open":0,"status":"open","flail":{},"waiting_for":"agent","questions":[],"answers":[]})).unwrap();
        let dir = crate::state::run_dir(&repo.common_dir, &st.run);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("log.jsonl"),
            format!(
                "{}\n",
                json!({"ts":100,"request":{"op":"start"},"reply":{"ok":true,"step":"build"}})
            ),
        )
        .unwrap();
        let step = if matches!(
            case,
            "escaped" | "marker" | "marker_escaped" | "numeric_fallback"
        ) {
            "build"
        } else {
            secret
        };
        let mut spend = format!(
            "{}\n",
            json!({"step":step,"tokens_in":123,"tokens_out":1,"cost_usd":0})
        );
        if case == "key" {
            spend.push_str(&format!(
                "{}\n",
                json!({"step":"[redacted]","tokens_in":1,"tokens_out":1,"cost_usd":0})
            ));
        }
        std::fs::write(dir.join("spend.jsonl"), spend).unwrap();
        crate::run_usage::record(&dir, &json!({"op":"usage","session":"child","parentSession":"holder","source":"opencode","semantics":"opencode-v2","dispatch":{"call":"call","agent":secret,"model":"synthetic/model","briefSha256":null,"startedAt":150},"messages":[]})).unwrap();
        let usage = super::usage_evidence(&repo, &st);
        if case == "protected_key" {
            assert!(usage.is_none(), "unsafe constant must not be stored");
            return;
        }
        let usage = usage.expect("usage bytes");
        let parsed: Value = serde_json::from_slice(&usage).unwrap();
        assert_eq!(
            usage,
            serde_json::to_vec(&parsed).unwrap(),
            "core bytes must be canonical"
        );
        let known = adlc_evidence::known_from_env();
        let known: Vec<_> = known.iter().map(String::as_str).collect();
        assert!(adlc_evidence::usage_bytes_safe(&usage, &known));
        let entry = adlc_evidence::put_evidence(
            &repo.top,
            &st.run,
            adlc_evidence::EvidenceKind::TestOutput,
            &usage,
        )
        .unwrap();
        let digest = entry.digest.strip_prefix("sha256:").unwrap();
        let reference = format!(
            "refs/adlc/evidence/{}/{}:sha256/{digest}",
            adlc_evidence::shard(&st.run),
            st.run
        );
        let bytes = super::git(&repo.top, &["show", &reference]).unwrap();
        assert_eq!(bytes.as_bytes(), usage);
        let value: Value = serde_json::from_str(&bytes).expect("stored JSON");
        assert_eq!(value["schema"], "adlc.usage/1");
        if matches!(
            case,
            "numeric_fallback" | "key" | "marker" | "marker_escaped"
        ) {
            assert_eq!(value["usage"], "unknown");
            assert_eq!(
                value["reason"],
                if case == "key" {
                    "scrub-changed-key"
                } else {
                    "scrub-changed-json"
                }
            );
            let encoded = serde_json::to_string(secret).unwrap();
            assert!(!bytes.contains(&encoded[1..encoded.len() - 1]));
        } else {
            assert!(value["usage"].is_object(), "{value}");
            assert!(
                value["usage"]["core"]["byStep"].get("build").is_some(),
                "{value}"
            );
            fn has_redacted_value(value: &Value) -> bool {
                match value {
                    Value::String(text) => text.contains("[redacted]"),
                    Value::Array(items) => items.iter().any(has_redacted_value),
                    Value::Object(items) => items.values().any(has_redacted_value),
                    _ => false,
                }
            }
            assert!(has_redacted_value(&value["usage"]), "{value}");
            let encoded = serde_json::to_string(secret).unwrap();
            assert!(!bytes.contains(&encoded[1..encoded.len() - 1]));
        }
    }

    #[test]
    fn usage_scrub_key() {
        usage_scrub_case("key", "core");
    }
    #[test]
    fn usage_scrub_escaped() {
        usage_scrub_case("escaped", &["quoted", "\\\"value"].join("-"));
    }
    #[test]
    fn usage_scrub_marker() {
        usage_scrub_case(
            "marker",
            &["[", "redacted", "]", "opaque", "value"].concat(),
        );
    }
    #[test]
    fn usage_scrub_marker_escaped() {
        usage_scrub_case(
            "marker_escaped",
            &["[", "redacted", "]", "quoted\\\"value"].concat(),
        );
    }
    #[test]
    fn usage_scrub_protected_key() {
        usage_scrub_case("protected_key", "usage");
    }
    #[test]
    fn usage_scrub_numeric_fallback() {
        usage_scrub_case("numeric_fallback", &123.to_string());
    }

    #[test]
    fn clean_head_proof_is_bound_to_the_repository_and_commit() {
        let repo = flagged_repo("clean-proof");
        let other = flagged_repo("other-clean-proof");
        let proof = super::clean_head(&repo, "build").unwrap();
        super::require_clean_or_head(&repo, "build", Some(&proof)).unwrap();
        assert!(super::require_clean_or_head(&other, "build", Some(&proof)).is_err());
        super::git(
            &repo.top,
            &[
                "commit",
                "--quiet",
                "--allow-empty",
                "--no-gpg-sign",
                "-m",
                "Later commit",
            ],
        )
        .unwrap();
        assert!(super::require_clean_or_head(&repo, "build", Some(&proof)).is_err());
        std::fs::write(repo.top.join("base.txt"), "dirty\n").unwrap();
        assert!(super::require_clean_or_head(&repo, "build", None).is_err());
    }

    #[test]
    fn planning_clean_check_keeps_rename_sources_and_ignores_sibling_folders() {
        let repo = flagged_repo("planning-clean-prefix");
        let prefix = ".adlc/changes/T-x";
        std::fs::create_dir_all(repo.top.join(prefix)).unwrap();
        std::fs::write(repo.top.join(prefix).join("spec.md"), "Synthetic plan\n").unwrap();
        super::git(&repo.top, &["add", "."]).unwrap();
        super::git(&repo.top, &["commit", "-m", "Synthetic plan"]).unwrap();
        std::fs::create_dir_all(repo.top.join(".adlc/changes/T-xy")).unwrap();
        std::fs::write(
            repo.top.join(".adlc/changes/T-xy/spec.md"),
            "Sibling plan\n",
        )
        .unwrap();
        super::require_clean_under(&repo, "plan", prefix, "Commit plan files.").unwrap();
        super::git(&repo.top, &["mv", ".adlc/changes/T-x/spec.md", "moved.md"]).unwrap();
        let refusal =
            super::require_clean_under(&repo, "plan", prefix, "Commit plan files.").unwrap_err();
        assert_eq!(refusal.code, "uncommitted-changes");
        assert!(refusal.message.contains(".adlc/changes/T-x/spec.md"));
    }

    #[test]
    fn missing_flagged_paths_require_sparse_checkout() {
        let mut missed = vec![];
        for (flag, sparse, accepts) in [
            ("--assume-unchanged", false, false),
            ("--skip-worktree", false, false),
            ("--skip-worktree", true, true),
        ] {
            let repo = flagged_repo("missing-flagged");
            super::git(
                &repo.top,
                &[
                    "config",
                    "core.sparseCheckout",
                    if sparse { "true" } else { "false" },
                ],
            )
            .unwrap();
            super::git(&repo.top, &["update-index", flag, "base.txt"]).unwrap();
            std::fs::remove_file(repo.top.join("base.txt")).unwrap();
            let result = super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT);
            if result.is_ok() != accepts {
                missed.push((flag, sparse, result));
            }
        }
        assert!(missed.is_empty(), "{missed:?}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn byte_paths_do_not_hide_flagged_edits_or_dirty_gitlinks() {
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::OsStr::from_bytes(b"byte-\xff");
        for submodule in [false, true] {
            let repo = if submodule {
                submodule_repo()
            } else {
                flagged_repo("byte-flagged")
            };
            let source = if submodule { "sub" } else { "base.txt" };
            let output = adlc_evidence::git_read_command(&repo.top)
                .unwrap()
                .args([
                    std::ffi::OsStr::new("mv"),
                    std::ffi::OsStr::new(source),
                    name,
                ])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            super::git(
                &repo.top,
                &[
                    "commit",
                    "--quiet",
                    "--no-gpg-sign",
                    "-am",
                    "Synthetic byte path",
                ],
            )
            .unwrap();
            if submodule {
                std::fs::write(repo.top.join(name).join("base.txt"), "edit\n").unwrap();
            } else {
                let output = adlc_evidence::git_read_command(&repo.top)
                    .unwrap()
                    .args([
                        std::ffi::OsStr::new("update-index"),
                        std::ffi::OsStr::new("--assume-unchanged"),
                        name,
                    ])
                    .output()
                    .unwrap();
                assert!(output.status.success());
                std::fs::write(repo.top.join(name), "edit\n").unwrap();
            }
            let error = super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).unwrap_err();
            assert_eq!(error.code, "uncommitted-changes", "{error:?}");
        }
    }

    #[test]
    fn clean_refuses_worktree_redirects() {
        for nested in [false, true] {
            let repo = if nested {
                submodule_repo()
            } else {
                flagged_repo("worktree-redirect")
            };
            let top = if nested {
                repo.top.join("sub")
            } else {
                repo.top.clone()
            };
            let decoy = flagged_repo("worktree-decoy");
            let gitdir = super::git(&top, &["rev-parse", "--absolute-git-dir"]).unwrap();
            std::fs::remove_dir_all(decoy.top.join(".git")).unwrap();
            std::fs::write(decoy.top.join(".git"), format!("gitdir: {gitdir}\n")).unwrap();
            super::git(
                &top,
                &["config", "core.worktree", decoy.top.to_str().unwrap()],
            )
            .unwrap();
            let error = super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).unwrap_err();
            assert_eq!(error.code, "evidence", "nested={nested}: {error:?}");
            assert_eq!(error.message, "This clone's git config sets core.worktree.");
            assert!(error.next.contains("git config --unset core.worktree"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn clean_pins_stat_mode_and_link_checks() {
        use std::os::unix::fs::PermissionsExt;
        let mut missed = vec![];
        for case in ["stat", "mode", "link"] {
            let repo = flagged_repo("clean-stat-pins");
            let path = repo.top.join("base.txt");
            match case {
                "stat" => {
                    super::git(&repo.top, &["config", "core.checkStat", "minimal"]).unwrap();
                    super::git(&repo.top, &["config", "core.trustctime", "false"]).unwrap();
                    std::fs::OpenOptions::new()
                        .write(true)
                        .open(&path)
                        .unwrap()
                        .set_modified(
                            std::time::SystemTime::now() - std::time::Duration::from_secs(60),
                        )
                        .unwrap();
                    super::git(&repo.top, &["status", "--porcelain"]).unwrap();
                    let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
                    // Some git builds compare ctime only to whole seconds.
                    std::thread::sleep(std::time::Duration::from_millis(1100));
                    std::fs::write(&path, "edit\n").unwrap();
                    std::fs::OpenOptions::new()
                        .write(true)
                        .open(&path)
                        .unwrap()
                        .set_modified(mtime)
                        .unwrap();
                }
                "mode" => {
                    super::git(&repo.top, &["config", "core.fileMode", "false"]).unwrap();
                    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                        .unwrap();
                }
                _ => {
                    std::fs::remove_file(&path).unwrap();
                    std::os::unix::fs::symlink("base\n", &path).unwrap();
                    super::git(&repo.top, &["add", "base.txt"]).unwrap();
                    super::git(
                        &repo.top,
                        &["commit", "--quiet", "--no-gpg-sign", "-m", "Synthetic link"],
                    )
                    .unwrap();
                    super::git(&repo.top, &["config", "core.symlinks", "false"]).unwrap();
                    std::fs::remove_file(&path).unwrap();
                    std::fs::write(&path, "base\n").unwrap();
                }
            }
            if super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).is_ok() {
                missed.push(case);
            }
        }
        assert!(missed.is_empty(), "missed {missed:?}");
    }

    #[test]
    fn status_crlf_checkout_matches_person_autocrlf() {
        let name = "statements::tests::status_crlf_checkout_matches_person_autocrlf";
        if let Some(top) = std::env::var_os("ADLC_STATUS_REPO") {
            let repo = crate::git::discover(std::path::Path::new(&top)).unwrap();
            let accepts = std::env::var("ADLC_STATUS_ACCEPTS").unwrap() == "true";
            let result = super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT);
            assert_eq!(result.is_ok(), accepts, "{result:?}");
            return;
        }
        let repo = flagged_repo("status-crlf");
        let config = repo.top.join(".git/person-config");
        // A global core.worktree is the person's, not the clone's, so the clean check does not
        // refuse it. The setting that accepts also checks this.
        let decoy = flagged_repo("status-crlf-decoy");
        super::git(
            &repo.top,
            &[
                "config",
                "--file",
                config.to_str().unwrap(),
                "core.worktree",
                decoy.top.to_str().unwrap(),
            ],
        )
        .unwrap();
        for setting in ["true", "false"] {
            super::git(
                &repo.top,
                &[
                    "config",
                    "--file",
                    config.to_str().unwrap(),
                    "core.autocrlf",
                    setting,
                ],
            )
            .unwrap();
            std::fs::write(repo.top.join("base.txt"), "base\r\n").unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", name, "--nocapture"])
                .env("ADLC_STATUS_REPO", &repo.top)
                .env("ADLC_STATUS_ACCEPTS", setting)
                .env("GIT_CONFIG_GLOBAL", &config)
                .env(adlc_conformance::test_env::GIT_CONFIG_FROM_PARENT, "1")
                .env(
                    "GIT_CONFIG_SYSTEM",
                    if cfg!(windows) { "NUL" } else { "/dev/null" },
                )
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            adlc_conformance::test_env::assert_ran_one_test(&output);
        }
    }

    #[test]
    fn require_clean_does_not_run_clone_filters() {
        for flagged in [false, true] {
            let repo = flagged_repo("clean-filters");
            if flagged {
                super::git(&repo.top, &["update-index", "--skip-worktree", "base.txt"]).unwrap();
            }
            std::fs::write(
                repo.top.join(".git/info/attributes"),
                "base.txt filter=planted\n",
            )
            .unwrap();
            super::git(
                &repo.top,
                &["config", "filter.planted.clean", ": > planted-filter-ran"],
            )
            .unwrap();
            std::fs::OpenOptions::new()
                .write(true)
                .open(repo.top.join("base.txt"))
                .unwrap()
                .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
                .unwrap();
            let result = super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT);
            assert!(!repo.top.join("planted-filter-ran").exists());
            result.unwrap();
        }
    }

    fn config_hooks_supported(test: &str, top: &std::path::Path) -> bool {
        let supported = crate::testutil::git(
            top,
            &[
                "-c",
                "hook.probe.command=true",
                "-c",
                "hook.probe.event=pre-commit",
                "hook",
                "list",
                "pre-commit",
            ],
        )
        .is_ok_and(|listed| listed.contains("probe"));
        if !supported {
            adlc_conformance::test_env::skip_for_missing_git_feature(
                test,
                "run `hook.<name>.command` hooks",
            );
        }
        supported
    }

    #[test]
    fn require_clean_does_not_run_config_hooks() {
        let repo = flagged_repo("clean-config-hooks");
        if !config_hooks_supported("require_clean_does_not_run_config_hooks", &repo.top) {
            return;
        }
        let marker = repo.top.join(".git/planted-hook-ran");
        for hook in ["planted.one", "planted=one"] {
            for (suffix, value) in [
                ("command", format!(": > '{}'", marker.display())),
                ("event", "post-index-change".into()),
            ] {
                super::git(
                    &repo.top,
                    &["config", &format!("hook.{hook}.{suffix}"), &value],
                )
                .unwrap();
            }
        }
        std::fs::OpenOptions::new()
            .write(true)
            .open(repo.top.join("base.txt"))
            .unwrap()
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
            .unwrap();
        super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).unwrap();
        assert!(!marker.exists(), "config-defined reader hook ran");
    }

    fn submodule_repo() -> Flagged {
        let mut repo = flagged_repo("clean-submodule");
        let source = flagged_repo("submodule-source");
        crate::testutil::git(
            &repo.top,
            &[
                "-c",
                "protocol.file.allow=always",
                "-c",
                "core.autocrlf=false",
                "submodule",
                "add",
                source.top.to_str().unwrap(),
                "sub",
            ],
        )
        .unwrap();
        super::git(
            &repo.top,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-am",
                "Synthetic submodule",
            ],
        )
        .unwrap();
        for (key, value) in [
            ("user.name", "Test Author"),
            ("user.email", "author@example.org"),
        ] {
            super::git(&repo.top.join("sub"), &["config", key, value]).unwrap();
        }
        // Keep the submodule's source until the test ends, as before.
        repo._scratch.extend(source._scratch);
        repo
    }

    #[test]
    fn submodule_local_ignores_do_not_hide_untracked() {
        let repo = submodule_repo();
        let sub = repo.top.join("sub");
        let gitdir = super::git(&sub, &["rev-parse", "--absolute-git-dir"]).unwrap();
        for source in ["info", "config", "untracked"] {
            match source {
                "info" => std::fs::write(
                    std::path::Path::new(&gitdir).join("info/exclude"),
                    "hidden.rs\n",
                )
                .unwrap(),
                "config" => {
                    let ignore = std::path::Path::new(&gitdir).join("local-ignore");
                    std::fs::write(&ignore, "hidden.rs\n").unwrap();
                    super::git(
                        &sub,
                        &["config", "core.excludesFile", ignore.to_str().unwrap()],
                    )
                    .unwrap();
                }
                _ => std::fs::write(sub.join(".gitignore"), "*\n").unwrap(),
            }
            std::fs::write(sub.join("hidden.rs"), "synthetic\n").unwrap();
            let error = super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).unwrap_err();
            assert_eq!(error.code, "uncommitted-changes");
            assert!(
                error.message.contains(if source == "untracked" {
                    "sub/.gitignore"
                } else {
                    "sub/hidden.rs"
                }),
                "{error:?}"
            );
            std::fs::remove_file(sub.join("hidden.rs")).unwrap();
        }

        std::fs::remove_file(sub.join(".gitignore")).unwrap();
        let nested = sub.join("cache/nested");
        std::fs::create_dir_all(&nested).unwrap();
        crate::testutil::git(&nested, &["init", "--quiet"]).unwrap();
        let error = super::require_clean(
            &repo,
            "start",
            (
                crate::retroactive::entry::DIRTY_NEXT,
                crate::retroactive::entry::DIRTY_HIDDEN_NEXT,
            ),
        )
        .unwrap_err();
        assert_eq!(error.code, "uncommitted-changes");
        assert!(error.message.contains("sub/cache/nested/"), "{error:?}");
        assert!(!error.next.contains(".git/info/exclude"), "{error:?}");
    }

    #[test]
    fn submodule_index_flags_do_not_hide_edits() {
        let repo = submodule_repo();
        let sub = repo.top.join("sub");
        super::git(&sub, &["update-index", "--skip-worktree", "base.txt"]).unwrap();
        std::fs::write(sub.join("base.txt"), "edit\n").unwrap();
        let error = super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).unwrap_err();
        assert!(error.message.contains("sub/base.txt"));
    }

    #[test]
    fn submodule_filters_do_not_run() {
        let repo = submodule_repo();
        let sub = repo.top.join("sub");
        let gitdir = super::git(&sub, &["rev-parse", "--absolute-git-dir"]).unwrap();
        std::fs::write(
            std::path::Path::new(&gitdir).join("info/attributes"),
            "base.txt filter=planted\n",
        )
        .unwrap();
        super::git(
            &sub,
            &["config", "filter.planted.clean", ": > planted-filter-ran"],
        )
        .unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(sub.join("base.txt"))
            .unwrap()
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
            .unwrap();
        let result = super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT);
        assert!(!sub.join("planted-filter-ran").exists());
        result.unwrap();
    }

    #[test]
    fn uninitialized_submodule_folder_refuses_files() {
        let repo = submodule_repo();
        super::git(&repo.top, &["submodule", "deinit", "--force", "sub"]).unwrap();
        super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).unwrap();
        std::fs::write(repo.top.join("sub/planted.rs"), "synthetic\n").unwrap();
        let error = super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).unwrap_err();
        assert_eq!(error.code, "uncommitted-changes");
        assert!(
            error
                .message
                .contains("uninitialized submodule folders: sub/")
        );
    }

    #[test]
    fn clean_submodule_passes_and_moved_head_refuses() {
        let repo = submodule_repo();
        super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).unwrap();
        super::git(
            &repo.top.join("sub"),
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "--allow-empty",
                "-m",
                "Moved head",
            ],
        )
        .unwrap();
        assert!(
            super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT)
                .unwrap_err()
                .message
                .contains("sub")
        );
    }

    #[test]
    fn moved_submodule_head_refuses_with_person_autocrlf() {
        let name = "statements::tests::moved_submodule_head_refuses_with_person_autocrlf";
        if let Some(top) = std::env::var_os("ADLC_MOVED_SUBMODULE_REPO") {
            let repo = crate::git::discover(std::path::Path::new(&top)).unwrap();
            assert!(
                super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT)
                    .unwrap_err()
                    .message
                    .contains("sub")
            );
            return;
        }
        let repo = submodule_repo();
        super::git(
            &repo.top.join("sub"),
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "--allow-empty",
                "-m",
                "Moved head",
            ],
        )
        .unwrap();
        let config = repo.top.join(".git/person-config");
        std::fs::write(&config, "[core]\n\tautocrlf = true\n").unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env("ADLC_MOVED_SUBMODULE_REPO", &repo.top)
            .env("GIT_CONFIG_GLOBAL", &config)
            .env(adlc_conformance::test_env::GIT_CONFIG_FROM_PARENT, "1")
            .env(
                "GIT_CONFIG_SYSTEM",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        adlc_conformance::test_env::assert_ran_one_test(&output);
    }

    #[test]
    fn flagged_submodule_with_moved_head_refuses() {
        for flag in ["--assume-unchanged", "--skip-worktree"] {
            let repo = submodule_repo();
            super::git(&repo.top, &["update-index", flag, "sub"]).unwrap();
            super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).unwrap();
            super::git(
                &repo.top.join("sub"),
                &[
                    "commit",
                    "--quiet",
                    "--no-gpg-sign",
                    "--allow-empty",
                    "-m",
                    "Moved head",
                ],
            )
            .unwrap();
            assert!(
                super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT)
                    .unwrap_err()
                    .message
                    .contains("sub")
            );
        }
    }

    #[test]
    fn flagged_crlf_checkout_matches_person_autocrlf() {
        let name = "statements::tests::flagged_crlf_checkout_matches_person_autocrlf";
        if let Some(top) = std::env::var_os("ADLC_FLAGGED_REPO") {
            let repo = crate::git::discover(std::path::Path::new(&top)).unwrap();
            let accepts = std::env::var("ADLC_FLAGGED_ACCEPTS").unwrap() == "true";
            assert_eq!(
                super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).is_ok(),
                accepts
            );
            return;
        }
        let repo = flagged_repo("flagged-crlf");
        super::git(
            &repo.top,
            &["update-index", "--assume-unchanged", "base.txt"],
        )
        .unwrap();
        let config = repo.top.join(".git/person-config");
        for setting in ["true", "false"] {
            super::git(
                &repo.top,
                &[
                    "config",
                    "--file",
                    config.to_str().unwrap(),
                    "core.autocrlf",
                    setting,
                ],
            )
            .unwrap();
            for edited in [false, true] {
                std::fs::write(
                    repo.top.join("base.txt"),
                    if edited { "edit\r\n" } else { "base\r\n" },
                )
                .unwrap();
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", name, "--nocapture"])
                    .env("ADLC_FLAGGED_REPO", &repo.top)
                    .env(
                        "ADLC_FLAGGED_ACCEPTS",
                        (setting == "true" && !edited).to_string(),
                    )
                    .env("GIT_CONFIG_GLOBAL", &config)
                    .env(adlc_conformance::test_env::GIT_CONFIG_FROM_PARENT, "1")
                    .env(
                        "GIT_CONFIG_SYSTEM",
                        if cfg!(windows) { "NUL" } else { "/dev/null" },
                    )
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "{}{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                adlc_conformance::test_env::assert_ran_one_test(&output);
            }
        }
    }

    #[test]
    fn crlf_added_to_a_blob_with_cr_refuses_under_person_autocrlf() {
        let name = "statements::tests::crlf_added_to_a_blob_with_cr_refuses_under_person_autocrlf";
        if let Some(top) = std::env::var_os("ADLC_CR_BLOB_REPO") {
            let repo = crate::git::discover(std::path::Path::new(&top)).unwrap();
            let accepts = std::env::var("ADLC_CR_BLOB_ACCEPTS").unwrap() == "true";
            let result = super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT);
            assert_eq!(result.is_ok(), accepts, "{result:?}");
            return;
        }
        for flagged in [false, true] {
            let top = crate::testutil::temp_repo("cr-blob");
            std::fs::write(top.join("base.txt"), "a\nb\r\n").unwrap();
            super::git(&top, &["add", "base.txt"]).unwrap();
            super::git(
                &top,
                &["commit", "--quiet", "--no-gpg-sign", "-m", "Synthetic base"],
            )
            .unwrap();
            if flagged {
                super::git(&top, &["update-index", "--assume-unchanged", "base.txt"]).unwrap();
            }
            let config = top.join(".git/person-config");
            super::git(
                &top,
                &[
                    "config",
                    "--file",
                    config.to_str().unwrap(),
                    "core.autocrlf",
                    "true",
                ],
            )
            .unwrap();
            for converted in [false, true] {
                std::fs::write(
                    top.join("base.txt"),
                    if converted { "a\r\nb\r\n" } else { "a\nb\r\n" },
                )
                .unwrap();
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", name, "--nocapture"])
                    .env("ADLC_CR_BLOB_REPO", &top)
                    .env("ADLC_CR_BLOB_ACCEPTS", (!converted).to_string())
                    .env("GIT_CONFIG_GLOBAL", &config)
                    .env(adlc_conformance::test_env::GIT_CONFIG_FROM_PARENT, "1")
                    .env(
                        "GIT_CONFIG_SYSTEM",
                        if cfg!(windows) { "NUL" } else { "/dev/null" },
                    )
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "flagged {flagged}, converted {converted}: {}{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                adlc_conformance::test_env::assert_ran_one_test(&output);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn flagged_mode_and_type_changes_refuse() {
        use std::os::unix::fs::PermissionsExt;
        let repo = flagged_repo("flagged-mode-type");
        super::git(&repo.top, &["update-index", "--skip-worktree", "base.txt"]).unwrap();
        std::fs::set_permissions(
            repo.top.join("base.txt"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        assert!(super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).is_err());
        std::fs::remove_file(repo.top.join("base.txt")).unwrap();
        std::os::unix::fs::symlink("base\n", repo.top.join("base.txt")).unwrap();
        assert!(super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).is_err());
        std::fs::remove_file(repo.top.join("base.txt")).unwrap();
        std::fs::write(repo.top.join("base.txt"), "base\n").unwrap();
        let oid = super::git(&repo.top, &["rev-parse", "HEAD:base.txt"]).unwrap();
        super::git(
            &repo.top,
            &["update-index", "--cacheinfo", "100755", &oid, "base.txt"],
        )
        .unwrap();
        super::git(
            &repo.top,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-m",
                "Synthetic executable",
            ],
        )
        .unwrap();
        super::git(&repo.top, &["update-index", "--skip-worktree", "base.txt"]).unwrap();
        std::fs::set_permissions(
            repo.top.join("base.txt"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        assert!(super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).is_err());
    }

    #[test]
    fn flagged_link_replaced_by_regular_file_matches_only_on_windows() {
        let repo = flagged_repo("flagged-link-type");
        let oid = super::git(&repo.top, &["rev-parse", "HEAD:base.txt"]).unwrap();
        super::git(
            &repo.top,
            &["update-index", "--cacheinfo", "120000", &oid, "base.txt"],
        )
        .unwrap();
        super::git(
            &repo.top,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-m",
                "Synthetic link mode",
            ],
        )
        .unwrap();
        super::git(&repo.top, &["update-index", "--skip-worktree", "base.txt"]).unwrap();
        assert_eq!(
            super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).is_ok(),
            cfg!(windows)
        );
    }

    #[test]
    fn submodule_depth_refuses_with_next_action() {
        let repo = flagged_repo("submodule-depth");
        let error = super::collect(
            &repo.top,
            "sub/",
            9,
            "build",
            None,
            &mut vec![],
            &mut vec![],
        )
        .unwrap_err();
        assert_eq!(error.code, "evidence");
        assert_eq!(
            error.message,
            "Submodules nest deeper than 8 levels at sub."
        );
        assert!(error.next.contains("Flatten"));
    }

    #[test]
    fn clone_local_ignores_do_not_hide_untracked() {
        let mut missed = vec![];
        for source in [
            "info",
            "config",
            "untracked",
            "upper",
            "ignore-case",
            "committed",
        ] {
            let repo = flagged_repo("clean-local-ignore");
            match source {
                "info" => {
                    std::fs::write(repo.top.join(".git/info/exclude"), "hidden.rs\n").unwrap()
                }
                "config" => {
                    std::fs::write(repo.top.join(".git/local-ignore"), "hidden.rs\n").unwrap();
                    super::git(
                        &repo.top,
                        &["config", "core.excludesFile", ".git/local-ignore"],
                    )
                    .unwrap();
                }
                "untracked" => std::fs::write(repo.top.join(".gitignore"), "*\n").unwrap(),
                // A case-insensitive filesystem loads this as .gitignore and
                // proves that the self-ignoring uppercase file cannot hide.
                "upper" => std::fs::write(repo.top.join(".GITIGNORE"), "*\n").unwrap(),
                "ignore-case" => {
                    // A case-sensitive filesystem can store both names and
                    // proves that clone-local core.ignoreCase cannot hide A.rs.
                    std::fs::write(repo.top.join("a.rs"), "synthetic\n").unwrap();
                    super::git(&repo.top, &["add", "a.rs"]).unwrap();
                    super::git(
                        &repo.top,
                        &[
                            "commit",
                            "--quiet",
                            "--no-gpg-sign",
                            "-m",
                            "Track lowercase path",
                        ],
                    )
                    .unwrap();
                    super::git(&repo.top, &["config", "core.ignoreCase", "true"]).unwrap();
                    std::fs::write(repo.top.join("A.rs"), "synthetic\n").unwrap();
                    let entries = std::fs::read_dir(&repo.top)
                        .unwrap()
                        .filter(|entry| {
                            entry
                                .as_ref()
                                .unwrap()
                                .file_name()
                                .to_string_lossy()
                                .eq_ignore_ascii_case("a.rs")
                        })
                        .count();
                    if entries == 1 {
                        eprintln!("skipped: ignore-case requires a case-sensitive filesystem");
                        continue;
                    }
                }
                _ => {
                    std::fs::write(repo.top.join(".gitignore"), "hidden.rs\n").unwrap();
                    super::git(&repo.top, &["add", ".gitignore"]).unwrap();
                    super::git(
                        &repo.top,
                        &[
                            "commit",
                            "--quiet",
                            "--no-gpg-sign",
                            "-m",
                            "Ignore generated file",
                        ],
                    )
                    .unwrap();
                }
            }
            if source != "ignore-case" {
                std::fs::write(repo.top.join("hidden.rs"), "synthetic\n").unwrap();
            }
            let result = super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT);
            if source == "committed" {
                result.unwrap();
            } else if let Err(refusal) = result {
                assert_eq!(refusal.code, "uncommitted-changes");
                assert!(refusal.message.contains(match source {
                    "untracked" => ".gitignore",
                    "upper" => ".GITIGNORE",
                    "ignore-case" => "A.rs",
                    _ => "hidden.rs",
                }));
                // A listed ignore file keeps its files for the owner (#2020).
                let ignore_file = matches!(source, "untracked" | "upper");
                assert_eq!(
                    refusal.next.contains("do not delete it or its folder"),
                    ignore_file,
                    "{source}: {}",
                    refusal.next
                );
                assert!(
                    refusal
                        .next
                        .ends_with("Commit or remove these changes, then retry done."),
                    "{source}: {}",
                    refusal.next
                );
            } else {
                missed.push(source);
            }
        }
        assert!(
            missed.is_empty(),
            "ignored untracked changes escaped: {missed:?}"
        );
    }

    /// A test repository and the scratch folders that hold it, removed on drop.
    struct Flagged {
        repo: crate::git::Repo,
        _scratch: Vec<crate::testutil::Scratch>,
    }

    impl std::ops::Deref for Flagged {
        type Target = crate::git::Repo;
        fn deref(&self) -> &crate::git::Repo {
            &self.repo
        }
    }

    fn flagged_repo(label: &str) -> Flagged {
        let top = crate::testutil::temp_repo(label);
        std::fs::write(top.join("base.txt"), "base\n").unwrap();
        super::git(&top, &["add", "base.txt"]).unwrap();
        super::git(
            &top,
            &["commit", "--quiet", "--no-gpg-sign", "-m", "Synthetic base"],
        )
        .unwrap();
        Flagged {
            repo: crate::git::discover(&top).unwrap(),
            _scratch: vec![top],
        }
    }

    #[test]
    fn clean_or_sparse_index_flags_pass_the_clean_tree_check() {
        let repo = flagged_repo("clean-sparse-flags");
        for flag in ["--skip-worktree", "--assume-unchanged"] {
            super::git(&repo.top, &["update-index", flag, "base.txt"]).unwrap();
            super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).unwrap();
            super::git(
                &repo.top,
                &[
                    "update-index",
                    "--no-skip-worktree",
                    "--no-assume-unchanged",
                    "base.txt",
                ],
            )
            .unwrap();
        }
        super::git(&repo.top, &["update-index", "--skip-worktree", "base.txt"]).unwrap();
        std::fs::remove_file(repo.top.join("base.txt")).unwrap();
        super::git(&repo.top, &["config", "core.sparseCheckout", "true"]).unwrap();
        super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).unwrap();
        std::fs::write(repo.top.join("base.txt"), "Changed sparse entry\n").unwrap();
        let refusal = super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).unwrap_err();
        assert_eq!(refusal.code, "uncommitted-changes");
        assert!(refusal.message.contains("base.txt"));
    }

    #[test]
    fn ignore_stat_accepts_matching_content_but_refuses_an_edit() {
        let repo = flagged_repo("clean-ignore-stat");
        super::git(&repo.top, &["config", "core.ignoreStat", "true"]).unwrap();
        super::git(&repo.top, &["update-index", "--really-refresh"]).unwrap();
        assert!(
            super::git(&repo.top, &["ls-files", "-v"])
                .unwrap()
                .starts_with("h ")
        );
        super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).unwrap();
        std::fs::write(repo.top.join("base.txt"), "Hidden modified content\n").unwrap();
        let refusal = super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).unwrap_err();
        assert_eq!(refusal.code, "uncommitted-changes");
        assert!(refusal.message.contains("base.txt"));
    }

    #[cfg(unix)]
    #[test]
    fn flagged_links_compare_link_text_and_directories_do_not_hide_edits() {
        let repo = flagged_repo("flagged-link-content");
        std::os::unix::fs::symlink("base.txt", repo.top.join("link")).unwrap();
        super::git(&repo.top, &["add", "link"]).unwrap();
        super::git(
            &repo.top,
            &["commit", "--quiet", "--no-gpg-sign", "-m", "Synthetic link"],
        )
        .unwrap();
        super::git(&repo.top, &["update-index", "--skip-worktree", "link"]).unwrap();
        super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).unwrap();
        std::fs::remove_file(repo.top.join("link")).unwrap();
        std::os::unix::fs::symlink("missing", repo.top.join("link")).unwrap();
        let refusal = super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).unwrap_err();
        assert_eq!(refusal.code, "uncommitted-changes");
        assert!(refusal.message.contains("link"));
        std::fs::remove_file(repo.top.join("link")).unwrap();
        std::fs::create_dir(repo.top.join("link")).unwrap();
        let refusal = super::require_clean(&repo, "build", super::DONE_CLEAN_NEXT).unwrap_err();
        assert_eq!(refusal.code, "uncommitted-changes");
        assert!(refusal.message.contains("link"));
    }
}
