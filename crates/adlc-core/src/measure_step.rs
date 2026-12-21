//! The `measure` step: a practice's measurement after review (contract §11.2, "Practices",
//! "The `measure` step").
//!
//! A practice signal whose pack has a `measure` section adds the step. The core runs the
//! pack's command, compares base and head with the pack's thresholds, stores the result files
//! on the evidence ref and signs one `measure` statement per attempt. Only a `pass` lets the
//! step end. A `fail` or an `inconclusive` verdict asks the owner `retry` or `stop`. A
//! statement of an earlier tree never counts: the step runs again after any change.
use crate::refusal::Refusal;
use crate::signals::practices::{self, Measured};
use crate::state::{Answer, AnswerBy, Question};
use crate::steps::{CheckCtx, Outcome, Step};
use adlc_evidence::measure::Counts;
use adlc_evidence::{Statement, StepResult};
use adlc_packs::measure_run::{self, Ran};
use adlc_packs::measure_verdict::{Outcome as Verdict, Verdict as Decided};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::path::Path;

/// The step id, and the `step` of its statements.
pub const STEP: &str = "measure";
/// The evidence name of the record of one attempt is this, `/`, the pack id, `/`, the practice id.
const RECORD_PREFIX: &str = "measure/";
/// The prefix of the owner question of a practice.
pub const QUESTION_PREFIX: &str = "measure-";
/// The schema of the record of one attempt.
pub const RECORD_SCHEMA: &str = "adlc.measure/1";
/// The run-folder file with the reasons of each practice's latest attempt that did not pass.
pub const REASONS_FILE: &str = "measure.json";
/// The most reasons that an owner question shows.
const SHOWN_REASONS: usize = 6;

pub fn step() -> Step {
    Step {
        id: STEP,
        instruction: "Call done. The core runs the measurement that the repository's pack names, once on the run base and once on your change, and compares the results. Do not change files in this step. If done asks the owner about a failed or unfinished measurement, relay the question to the owner unchanged. Do not answer it yourself.",
        may_write: &[],
        why: "A practice of the repository asks for a measurement that proves the change does not make the product worse.",
        check,
        dispatch: None,
    }
}

fn refusal(error: adlc_packs::PackError) -> Refusal {
    Refusal::new(STEP, error.message, error.next)
}

fn evidence(error: adlc_evidence::Error) -> Refusal {
    Refusal::new("evidence", error.message, error.next)
}

fn check(ctx: &CheckCtx) -> Outcome {
    if !ctx.on_done {
        return Outcome::Continue;
    }
    match run(ctx) {
        Ok(outcome) => outcome,
        Err(refusal) => Outcome::Refused(refusal),
    }
}

fn record_name(practice: &Measured) -> String {
    format!("{RECORD_PREFIX}{}/{}", practice.pack, practice.practice)
}

/// The question id of a practice: the prefix, the pack id, `.` and the practice id. Ids hold no
/// `.`, so two practices never share an id (`a-b` and `c` against `a` and `b-c`).
fn question_id(practice: &Measured) -> String {
    format!("{QUESTION_PREFIX}{}.{}", practice.pack, practice.practice)
}

/// One `measure` statement of the chain.
struct Attempt {
    tree: String,
    passed: bool,
    /// The evidence name of its record: the practice that it measured.
    record: String,
}

fn attempts(top: &Path, run: &str) -> Result<Vec<Attempt>, Refusal> {
    let mut out = Vec::new();
    for (_, bytes) in adlc_evidence::read_chain(top, run).map_err(evidence)? {
        let statement: Statement = serde_json::from_slice(&bytes).map_err(|e| {
            Refusal::new(
                "evidence",
                format!("The certificate chain has an unreadable statement: {e}."),
                "Restore the certificate chain, then call done again.",
            )
        })?;
        if statement.predicate.step != STEP {
            continue;
        }
        let record = statement
            .predicate
            .evidence
            .iter()
            .find(|entry| entry.name.starts_with(RECORD_PREFIX));
        let (Some(record), Some(subject)) = (record, statement.subject.first()) else {
            continue;
        };
        out.push(Attempt {
            tree: subject.digest.git_tree.clone(),
            passed: statement.predicate.result == StepResult::Pass,
            record: record.name.clone(),
        });
    }
    Ok(out)
}

/// Whether the owner's newest answer to `question` is a `retry` that no attempt has used yet.
/// Each attempt that did not pass asks once, so an unused `retry` answers the latest one.
fn retry_unused(answers: &[Answer], question: &str, asked: usize) -> bool {
    let answers: Vec<&Answer> = answers.iter().filter(|a| a.question == question).collect();
    answers.len() == asked
        && answers
            .last()
            .is_some_and(|a| a.by == AnswerBy::Owner && a.text.trim().eq_ignore_ascii_case("retry"))
}

fn read_reasons(dir: &Path) -> Map<String, Value> {
    std::fs::read(dir.join(REASONS_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn write_reasons(dir: &Path, name: &str, reasons: &[String]) -> Result<(), Refusal> {
    let mut all = read_reasons(dir);
    all.insert(name.to_owned(), json!(reasons));
    std::fs::write(
        dir.join(REASONS_FILE),
        format!("{:#}\n", Value::Object(all)),
    )
    .map_err(|error| {
        Refusal::new(
            STEP,
            format!("Cannot write {REASONS_FILE} in the run folder: {error}."),
            "Make the run folder writable, then call done.",
        )
    })
}

fn run(ctx: &CheckCtx) -> Result<Outcome, Refusal> {
    let st = crate::state::load_from_dir(ctx.state_dir, ctx.run)?;
    let base = crate::signals::recorded_run_base(ctx.top, ctx.state_dir, st.signal_base.as_ref())?;
    let Some(run_signals) = crate::signals::load(ctx.state_dir)? else {
        return Ok(Outcome::Pass);
    };
    let raised: BTreeSet<&str> = run_signals
        .signals
        .practices()
        .filter(|signal| signal.measure)
        .map(|signal| signal.id.as_str())
        .collect();
    let due: Vec<Measured> = practices::measured(ctx.top, base.as_deref())?
        .into_iter()
        .filter(|practice| raised.contains(practice.signal.as_str()))
        .collect();
    if due.is_empty() {
        return Ok(Outcome::Pass);
    }
    let repo = crate::git::discover(ctx.top)?;
    crate::statements::require_clean(&repo, STEP, crate::statements::DONE_CLEAN_NEXT)?;
    let tree = adlc_evidence::subject(&repo.top, "HEAD", None)
        .map_err(evidence)?
        .git_tree;
    let chain = attempts(&repo.top, ctx.run)?;
    let mut asks = Vec::new();
    for practice in &due {
        let name = record_name(practice);
        let id = question_id(practice);
        let mine: Vec<&Attempt> = chain.iter().filter(|a| a.record == name).collect();
        let asked = mine.iter().filter(|a| !a.passed).count();
        if let Some(latest) = mine.last()
            && latest.tree == tree
        {
            if latest.passed {
                continue;
            }
            if !retry_unused(ctx.answers, &id, asked) {
                let reasons: Vec<String> = read_reasons(ctx.state_dir)
                    .get(&name)
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                asks.push(question(practice, &id, &reasons));
                continue;
            }
        }
        let base_commit = match base.as_deref() {
            Some(base) => base.to_owned(),
            None => adlc_packs::changes::empty_tree(ctx.top).map_err(refusal)?,
        };
        let ran = measure_run::measure(
            ctx.top,
            &base_commit,
            &practice.measure,
            practice.files.as_ref(),
            &BTreeSet::new(),
        )
        .map_err(refusal)?;
        if let Some(reasons) = sign(ctx, &st, &repo, practice, &base_commit, ran)? {
            asks.push(question(practice, &id, &reasons));
        }
    }
    if asks.is_empty() {
        Ok(Outcome::Pass)
    } else {
        Ok(Outcome::Ask { questions: asks })
    }
}

fn counts_text(counts: &Option<Counts>) -> String {
    match counts {
        Some(c) => format!(
            "{} passed, {} failed, {} skipped, {} errored",
            c.passed, c.failed, c.skipped, c.errored
        ),
        None => "none".to_owned(),
    }
}

fn counts_json(counts: &Option<Counts>) -> Value {
    match counts {
        Some(c) => {
            json!({"passed": c.passed, "failed": c.failed, "skipped": c.skipped, "errored": c.errored})
        }
        None => Value::Null,
    }
}

fn reasons_of(verdict: &Decided) -> Vec<String> {
    verdict
        .reasons()
        .map(|line| {
            format!(
                "{}: {} (base: {}; head: {}).",
                line.subject,
                line.detail,
                counts_text(&line.base),
                counts_text(&line.head)
            )
        })
        .collect()
}

fn question(practice: &Measured, id: &str, reasons: &[String]) -> Question {
    let mut text = format!(
        "The measurement of practice `{}/{}` did not pass.",
        practice.pack, practice.practice
    );
    for reason in reasons.iter().take(SHOWN_REASONS) {
        text.push(' ');
        text.push_str(reason);
    }
    let more = reasons.len().saturating_sub(SHOWN_REASONS);
    if more > 0 {
        text.push_str(&format!(" And {more} more reasons."));
    }
    text.push_str(" Run it again after you fix the cause, or stop the run?");
    Question {
        id: id.to_owned(),
        text,
        options: vec!["retry".into(), "stop".into()],
        recommended: None,
        reason: None,
        ..Default::default()
    }
}

/// Store the evidence of one attempt and sign its statement. Returns the reasons when the
/// attempt did not pass, so the owner is asked.
fn sign(
    ctx: &CheckCtx,
    st: &crate::state::RunState,
    repo: &crate::git::Repo,
    practice: &Measured,
    base: &str,
    ran: Ran,
) -> Result<Option<Vec<String>>, Refusal> {
    let signer = crate::signing::for_run(repo, st, ctx.eval)?.signer;
    let signals = crate::signals::load(ctx.state_dir)?
        .map(|s| s.signals.ids())
        .unwrap_or_default();
    let head = adlc_evidence::subject(&repo.top, "HEAD", None).map_err(evidence)?;
    let name = record_name(practice);
    let mut record = json!({
        "schema": RECORD_SCHEMA,
        "base": base,
        "head": head.git_commit,
        "tree": head.git_tree,
        "pack": practice.pack,
        "practice": practice.practice,
        "packDigest": practice.pack_digest,
    });
    let mut files = Vec::new();
    let (result, reasons) = match &ran {
        Ran::Inconclusive(reason) => {
            record["verdict"] = json!("inconclusive");
            record["reason"] = json!(reason);
            (
                StepResult::NotRun {
                    reason: reason.clone(),
                },
                Some(vec![reason.clone()]),
            )
        }
        Ran::Measured(measured) => {
            let mut results = Vec::new();
            for file in &measured.files {
                let entry = crate::statements::structured_evidence(
                    &repo.top,
                    ctx.run,
                    &format!("measure-result-{}-{}", file.side, file.trial),
                    &file.bytes,
                )?;
                results
                    .push(json!({"side": file.side, "trial": file.trial, "digest": entry.digest}));
                files.push(entry);
            }
            let verdict = &measured.verdict;
            record["targets"] = json!(measured.targets);
            record["overlay"] = json!(measured.overlay);
            record["trials"] = json!(verdict.trials);
            record["verdict"] = json!(verdict.outcome.as_str());
            record["lines"] = json!(
                verdict
                    .lines
                    .iter()
                    .map(|line| json!({
                        "subject": line.subject,
                        "base": counts_json(&line.base),
                        "head": counts_json(&line.head),
                        "detail": line.detail,
                        "outcome": line.outcome.as_str(),
                    }))
                    .collect::<Vec<_>>()
            );
            record["results"] = json!(results);
            match verdict.outcome {
                Verdict::Pass => (StepResult::Pass, None),
                Verdict::Fail => (StepResult::Fail, Some(reasons_of(verdict))),
                Verdict::Inconclusive => {
                    let reasons = reasons_of(verdict);
                    (
                        StepResult::NotRun {
                            reason: reasons.join(" "),
                        },
                        Some(reasons),
                    )
                }
            }
        }
    };
    let entry = crate::statements::structured_evidence(
        &repo.top,
        ctx.run,
        &name,
        record.to_string().as_bytes(),
    )?;
    let mut evidence_refs = vec![entry];
    evidence_refs.extend(files);
    let statement = adlc_evidence::Statement {
        _type: adlc_evidence::STATEMENT_TYPE.into(),
        predicate_type: adlc_evidence::PREDICATE_TYPE.into(),
        subject: vec![adlc_evidence::Subject {
            name: "change".into(),
            digest: head,
        }],
        predicate: adlc_evidence::Predicate {
            eval: false,
            ticket: ctx.run.into(),
            step: STEP.into(),
            result,
            signals,
            reviewers: vec![],
            missing_capabilities: vec![],
            evidence: evidence_refs,
            tool: adlc_evidence::Tool {
                version: env!("CARGO_PKG_VERSION").into(),
                policy: None,
            },
            previous: None,
            time: adlc_evidence::timestamp(),
        },
    };
    adlc_evidence::append_local(&repo.top, ctx.run, statement, &signer).map_err(evidence)?;
    if let Some(reasons) = &reasons {
        write_reasons(ctx.state_dir, &name, reasons)?;
    }
    let _ = crate::state::append_log(
        ctx.state_dir,
        &json!({"event": STEP, "pack": practice.pack, "practice": practice.practice, "verdict": record["verdict"]}),
    );
    Ok(reasons)
}
