//! Planning checks and decision provenance. The workflow engine only maps results.
use crate::{
    Problem, approval,
    pattern::Pattern,
    program,
    spec::{self, Section, Spec},
    ticket,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

pub struct Plan {
    pub ticket: Value,
    pub spec: Spec,
    change_dir: PathBuf,
}
pub struct Question {
    pub id: String,
    pub text: String,
    pub options: Vec<String>,
    /// What each option does for the user, in option order. Empty for a question without
    /// options and for a core question.
    pub effects: Vec<String>,
    pub recommended: Option<String>,
    pub reason: Option<String>,
    /// The planner recommends the option only because it has the smallest scope, not for its
    /// effect on users.
    pub scope_only: bool,
    /// The agent reports asking the owner this question outside the core.
    pub asked_by_agent: bool,
    /// The agent's report of the owner's earlier words, not an independently verified answer.
    pub earlier_answer: Option<String>,
}
pub enum Progress {
    Pass,
    Ask(Vec<Question>),
}
pub enum Stage {
    Plan,
    Questions,
    Approval,
}

fn problem(file: &'static str, message: String, next: String) -> Problem {
    Problem {
        file,
        line: None,
        message,
        next,
    }
}
fn decision_problem(id: &str, message: &str) -> Problem {
    problem(
        "ticket.json",
        format!("Decision {id}: {message}"),
        format!(
            "Restore the owner's exact answer for {id}, then link it to a changed specSection, to a specSection that already states it with confirms: true, or set specSection to null and noChange to true. Call done again."
        ),
    )
}
fn io_problem(file: &'static str, error: impl std::fmt::Display) -> Vec<Problem> {
    vec![problem(
        file,
        format!("Cannot read or write {file}: {error}."),
        format!("Fix {file} and make the run folder writable, then call done."),
    )]
}

/// `folder` names the run's folder under `.adlc/changes/`; older runs use the run id.
pub fn check_plan(
    top: &Path,
    run: &str,
    folder: &str,
    lookup: &program::Lookup,
) -> Result<Plan, Vec<Problem>> {
    draft(top, run, folder, lookup).map_err(|refused| refused.problems)
}

/// A plan that failed its checks, with what the readability rule still can read.
struct Refused {
    problems: Vec<Problem>,
    ticket: Option<Value>,
    spec: Option<Spec>,
    existing_work: bool,
}

/// Collects the ticket, structure and spec problems together, so that one refusal shows all of them.
fn draft(
    top: &Path,
    run: &str,
    folder: &str,
    lookup: &program::Lookup,
) -> Result<Plan, Box<Refused>> {
    let change_dir = top.join(".adlc").join("changes").join(folder);
    let ticket_path = change_dir.join("ticket.json");
    let mut problems = Vec::new();
    let ticket = ticket::load(&ticket_path, run)
        .map_err(|p| problems.extend(p))
        .ok();
    // The run kind only selects an exemption. A broken ticket still tells it.
    let existing_work = ticket.as_ref().map_or_else(
        || {
            std::fs::read(&ticket_path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .is_some_and(|value| value.get("existingWork").is_some())
        },
        |ticket| ticket.get("existingWork").is_some(),
    );
    let spec = match std::fs::read_to_string(change_dir.join("spec.md")) {
        Ok(text) => {
            let (spec, errors) = spec::parse_partial(&text);
            problems.extend(spec::check_hidden_characters(&text));
            // Other spec checks on a broken structure only repeat its problems.
            if errors.is_empty() {
                problems.extend(spec.check(lookup));
                problems.extend(spec.check_existing_work(existing_work));
                problems.extend(spec.check_absence_only());
                problems.extend(spec.check_repeated());
                problems.extend(spec.check_changed_files());
            }
            problems.extend(errors);
            Some(spec)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            problems.push(problem(
                "spec.md",
                "spec.md is missing.".into(),
                ticket::MISSING_PLAN_FILE_NEXT.into(),
            ));
            None
        }
        Err(e) => {
            problems.extend(io_problem("spec.md", e));
            None
        }
    };
    match (ticket, spec) {
        (Some(ticket), Some(spec)) if problems.is_empty() => Ok(Plan {
            ticket,
            spec,
            change_dir,
        }),
        (ticket, spec) => Err(Box::new(Refused {
            problems,
            ticket,
            spec,
            existing_work,
        })),
    }
}

fn section_hash(spec: &Spec, section: Section) -> String {
    format!(
        "sha256:{}",
        adlc_evidence::lower_hex(&Sha256::digest(
            approval::canonical(spec.section(section).unwrap_or_default()).as_bytes()
        ))
    )
}
fn baselines(state_dir: &Path) -> Result<Value, Vec<Problem>> {
    match std::fs::read_to_string(state_dir.join("decisions.json")) {
        Ok(text) => {
            let value: Value =
                serde_json::from_str(&text).map_err(|e| io_problem("decisions.json", e))?;
            if value.is_object() {
                Ok(value)
            } else {
                Err(io_problem(
                    "decisions.json",
                    "Expected a section-hash object",
                ))
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(io_problem("decisions.json", e)),
    }
}

/// A late owner answer must be linked against the spec as it stands now.
pub fn reset_answer_baseline(
    top: &Path,
    run: &str,
    folder: &str,
    state_dir: &Path,
    id: &str,
) -> Result<(), Vec<Problem>> {
    let plan = check_plan(top, run, folder, &program::Lookup::from_env(top))?;
    let mut saved = baselines(state_dir)?;
    saved[id] = Value::Object(
        Section::ALL
            .into_iter()
            .map(|s| (s.name().into(), json!(section_hash(&plan.spec, s))))
            .collect(),
    );
    ticket::write_json(&state_dir.join("decisions.json"), &saved)
        .map_err(|e| io_problem("decisions.json", e))
}

pub fn check_decisions(plan: &Plan, state_dir: &Path, answers: &[(&str, &str)]) -> Vec<Problem> {
    let saved = match baselines(state_dir) {
        Ok(v) => v,
        Err(p) => return p,
    };
    // A confirmation must not match another option. Without readable questions, only the answer counts.
    let options: Vec<(String, Vec<String>)> = questions(plan)
        .unwrap_or_default()
        .into_iter()
        .map(|q| (q.id, q.options))
        .collect();
    let mut problems = Vec::new();
    let mut seen = BTreeSet::new();
    for decision in ticket::decisions(&plan.ticket) {
        let id = &decision.id;
        if !seen.insert(id.clone()) {
            problems.push(decision_problem(id, "id is repeated."));
            continue;
        }
        if decision.confirms && (decision.spec_section.is_none() || decision.no_change) {
            problems.push(problem(
                "ticket.json",
                format!("Decision {id}: confirms: true needs a specSection and no noChange."),
                format!("For {id}, name the section that already states the answer in specSection and remove noChange, or remove confirms. Call done again."),
            ));
            continue;
        }
        if decision.spec_section.is_some() && decision.no_change {
            problems.push(problem(
                "ticket.json",
                format!("Decision {id}: specSection and noChange: true cannot both be set."),
                format!("For {id}, remove noChange to keep specSection, or set specSection to null to keep noChange: true. Call done again."),
            ));
            continue;
        }
        let answer = answers.iter().find(|(question, _)| *question == id);
        if answer.is_none() {
            problems.push(decision_problem(id, "has no answer from the core."));
            continue;
        }
        if answer.unwrap().1 != decision.answer {
            problems.push(decision_problem(
                id,
                "the ticket answer differs from the owner's answer.",
            ));
            continue;
        }
        if let Some(name) = decision.spec_section {
            if let Some(section) = Section::named(&name).filter(|s| s.is_human()) {
                let baseline = saved[id][&name].as_str();
                let unchanged = baseline == Some(section_hash(&plan.spec, section).as_str());
                if decision.confirms {
                    let text = plan.spec.section(section).unwrap_or_default();
                    let others = options
                        .iter()
                        .find(|(question, _)| question == id)
                        .map_or(&[][..], |(_, options)| options.as_slice());
                    if baseline.is_none() || !unchanged {
                        problems.push(problem(
                            "ticket.json",
                            format!("Decision {id}: confirms: true needs the spec section `{name}` unchanged since the answer, and it changed."),
                            format!("For {id}, remove confirms to record the change to `{name}`. Call done again."),
                        ));
                    } else if !reflects(text, &decision.answer, others) {
                        problems.push(problem(
                            "ticket.json",
                            format!("Decision {id}: the spec section `{name}` does not reflect the answer. It must contain the answer's words and no other option of the question."),
                            format!("For {id}, write the answer into `{name}` and remove confirms, or name the section that already states it. Call done again."),
                        ));
                    }
                } else if baseline.is_none() || unchanged {
                    let text = plan.spec.section(section).unwrap_or_default();
                    let others = options
                        .iter()
                        .find(|(question, _)| question == id)
                        .map_or(&[][..], |(_, options)| options.as_slice());
                    let next = if reflects(text, &decision.answer, others) {
                        format!(
                            "`{name}` already holds the chosen option, so the answer needs no spec change. For {id}, set specSection to null and noChange to true, or keep specSection and add confirms: true. Call done again."
                        )
                    } else {
                        format!(
                            "For {id}, write the answer into `{name}`, or set specSection to null and noChange to true when the answer needs no spec change. Call done again."
                        )
                    };
                    problems.push(problem(
                        "ticket.json",
                        format!("Decision {id}: the spec section `{name}` has not changed since the answer."),
                        next,
                    ));
                }
            } else {
                problems.push(problem(
                    "ticket.json",
                    format!("Decision {id}: specSection `{name}` is not a section above the --- line."),
                    format!("Write {id}'s answer into Intent, Done when, Behavior choices, Out of scope, Changed tests, Outside states, or Known gaps for existing work. Name that section in specSection, then call done again."),
                ));
            }
        } else if !decision.no_change {
            problems.push(decision_problem(
                id,
                "needs a changed specSection, a specSection with confirms: true, or noChange: true.",
            ));
        }
    }
    for (id, _) in answers
        .iter()
        .filter(|(id, _)| Pattern::parse("^D[1-9][0-9]*$").unwrap().matches(id))
    {
        if !seen.contains(*id) {
            problems.push(decision_problem(
                id,
                "the recorded answer is missing from the ticket.",
            ));
        }
    }
    problems
}

/// The text that "reflects" compares: lowercase, without `` ` `` and `*`, with each run of
/// whitespace as one space, trimmed.
fn reflect_form(text: &str) -> String {
    text.to_lowercase()
        .replace(['`', '*'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether `needle` occurs in `hay` between word boundaries.
fn contains_words(hay: &str, needle: &str) -> bool {
    let alnum = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    hay.match_indices(needle).any(|(at, _)| {
        !alnum(hay[..at].chars().next_back()) && !alnum(hay[at + needle.len()..].chars().next())
    })
}

/// A spec section reflects an answer when, in [`reflect_form`], the section contains the answer
/// (without one final period) as whole words, and contains no other option of the question as
/// whole words. An option that the answer itself contains does not count as another option.
/// An answer without a letter or digit reflects nothing.
pub fn reflects(section: &str, answer: &str, options: &[String]) -> bool {
    let hay = reflect_form(section);
    let form = reflect_form(answer);
    let wanted = form.strip_suffix('.').unwrap_or(&form).trim_end();
    if !wanted.chars().any(char::is_alphanumeric) || !contains_words(&hay, wanted) {
        return false;
    }
    !options.iter().any(|option| {
        let other = reflect_form(option);
        let other = other.strip_suffix('.').unwrap_or(&other).trim_end();
        other.chars().any(char::is_alphanumeric)
            && !contains_words(wanted, other)
            && contains_words(&hay, other)
    })
}

pub fn questions(plan: &Plan) -> Result<Vec<Question>, Vec<Problem>> {
    let path = plan.change_dir.join("questions.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        // After a finish, the questions live in the decision record.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            match adlc_evidence::run_data::folded(&plan.change_dir, "questions.json") {
                Some(bytes) => {
                    String::from_utf8(bytes).map_err(|e| io_problem("questions.json", e))?
                }
                None => return Ok(Vec::new()),
            }
        }
        Err(e) => return Err(io_problem("questions.json", e)),
    };
    let value: Value = serde_json::from_str(&text).map_err(|e| io_problem("questions.json", e))?;
    let invalid = || {
        io_problem(
            "questions.json",
            "Use an array of unique {id: D1, text, options: [{label, effect}], recommended, reason, scopeOnly?, askedByAgent?, earlierAnswer?} questions",
        )
    };
    let entries = value.as_array().ok_or_else(invalid)?;
    let pattern = Pattern::parse("^D[1-9][0-9]*$").expect("the decision pattern is supported");
    let mut seen = BTreeSet::new();
    let mut questions = Vec::new();
    for entry in entries {
        let obj = entry.as_object().ok_or_else(invalid)?;
        if obj.keys().any(|key| {
            ![
                "id",
                "text",
                "options",
                "recommended",
                "reason",
                "scopeOnly",
                "askedByAgent",
                "earlierAnswer",
            ]
            .contains(&key.as_str())
        }) {
            return Err(invalid());
        }
        let id = entry["id"]
            .as_str()
            .filter(|id| pattern.matches(id))
            .ok_or_else(invalid)?;
        if !seen.insert(id.to_string()) {
            return Err(invalid());
        }
        let text = entry["text"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(invalid)?;
        let shape_problem = |message: &str| {
            vec![problem(
                "questions.json",
                format!("Question {id}: {message}"),
                format!(
                    "For {id}, write each option as {{label, effect}}: effect says in plain words what that answer does for users. Offer at least two options with different effects, or use options: [] for a free-text answer. If only one answer lets the run go on, remove the question and state the fact in the spec. Call done again."
                ),
            )]
        };
        let raw = entry["options"].as_array().ok_or_else(invalid)?;
        let mut options = Vec::new();
        let mut effects = Vec::new();
        for option in raw {
            let label = option["label"].as_str().filter(|s| !s.trim().is_empty());
            let effect = option["effect"].as_str().filter(|s| !s.trim().is_empty());
            let keys_ok = option
                .as_object()
                .is_some_and(|o| o.keys().all(|k| k == "label" || k == "effect"));
            match (label, effect, keys_ok) {
                (Some(label), Some(effect), true) => {
                    options.push(label.to_string());
                    effects.push(effect.trim().to_string());
                }
                _ => {
                    return Err(shape_problem(
                        "each option needs a non-empty label and effect.",
                    ));
                }
            }
        }
        if options.len() == 1 {
            return Err(shape_problem("one option is not a choice."));
        }
        if effects.iter().collect::<BTreeSet<_>>().len() != effects.len() {
            return Err(shape_problem("two options have the same effect."));
        }
        if options
            .iter()
            .zip(&effects)
            .any(|(label, effect)| label.trim().eq_ignore_ascii_case(effect))
        {
            return Err(shape_problem("an effect only repeats its label."));
        }
        let scope_only = match entry.get("scopeOnly") {
            None => false,
            Some(Value::Bool(flag)) if !options.is_empty() || !flag => *flag,
            Some(_) => {
                return Err(shape_problem(
                    "scopeOnly must be true or false, and only a question with options can set it.",
                ));
            }
        };
        let asked_by_agent = match entry.get("askedByAgent") {
            None => false,
            Some(Value::Bool(flag)) => *flag,
            Some(_) => {
                return Err(vec![problem(
                    "questions.json",
                    format!("Question {id}: askedByAgent must be true or false."),
                    format!(
                        "For {id}, set askedByAgent to true when you already asked the owner this question outside the core. Put their exact choice in recommended when it matches an option, or in earlierAnswer when it does not. Otherwise remove the flag and earlierAnswer. Call done again."
                    ),
                )]);
            }
        };
        let earlier_answer = match entry.get("earlierAnswer") {
            None => None,
            Some(Value::String(text)) if asked_by_agent && !text.trim().is_empty() => {
                Some(text.clone())
            }
            Some(_) => {
                return Err(vec![problem(
                    "questions.json",
                    format!(
                        "Question {id}: earlierAnswer needs a non-empty string and askedByAgent: true."
                    ),
                    format!(
                        "For {id}, set askedByAgent: true and put the owner's exact earlier choice in earlierAnswer, or remove earlierAnswer. Keep recommended valid, then call done again."
                    ),
                )]);
            }
        };
        let recommendation_problem = |message: &str| {
            vec![problem(
                "questions.json",
                format!("Question {id}: {message}"),
                format!(
                    "For {id}, set recommended to one non-empty string matching exactly one option (or a suggested free-text answer), remove repeated options, and give reason as one non-empty line. If the agent already asked the owner and their answer differs, set askedByAgent: true and put their exact words in earlierAnswer. Call done again."
                ),
            )]
        };
        let recommended = entry["recommended"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                recommendation_problem(if entry["recommended"].is_array() {
                    "more than one recommended answer is not allowed; use one string."
                } else {
                    "recommended is missing or is not a non-empty string."
                })
            })?;
        if !options.is_empty() && options.iter().filter(|o| o.as_str() == recommended).count() != 1
        {
            return Err(recommendation_problem(
                "recommended must match exactly one option, byte for byte.",
            ));
        }
        if options.iter().collect::<BTreeSet<_>>().len() != options.len() {
            return Err(recommendation_problem("options repeat."));
        }
        let reason = entry["reason"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && !s.contains(['\n', '\r']))
            .ok_or_else(|| recommendation_problem("reason must be one non-empty line."))?;
        questions.push(Question {
            id: id.into(),
            text: text.into(),
            options,
            effects,
            recommended: Some(recommended.into()),
            reason: Some(reason.into()),
            scope_only,
            asked_by_agent,
            earlier_answer,
        });
    }
    Ok(questions)
}

/// The core verifies before a write and records the digest of the bytes written.
pub enum TicketWrite {
    Before,
    After(ticket::Write),
}

#[derive(Debug)]
pub enum CheckError {
    Problems(Vec<Problem>),
    Write(std::io::Error),
}
impl From<Vec<Problem>> for CheckError {
    fn from(problems: Vec<Problem>) -> Self {
        Self::Problems(problems)
    }
}
fn sync_answers(
    plan: &Plan,
    state_dir: &Path,
    questions: &[Question],
    answers: &[(&str, &str)],
    ticket_written: &mut dyn FnMut(TicketWrite) -> std::io::Result<Option<String>>,
) -> Result<(), CheckError> {
    let mut saved = baselines(state_dir)?;
    // A recorded answer needs no write, so it needs no write permission: a late
    // signal can reopen plan approval after the ticket is locked.
    let recorded = ticket::decisions(&plan.ticket);
    let mut new = Vec::new();
    for question in questions {
        if let Some((_, answer)) = answers.iter().find(|(id, _)| *id == question.id) {
            if saved.get(&question.id).is_none() {
                let sections: serde_json::Map<_, _> = Section::ALL
                    .into_iter()
                    .filter(|s| *s != Section::KnownGaps || plan.spec.section(*s).is_some())
                    .map(|s| (s.name().to_string(), json!(section_hash(&plan.spec, s))))
                    .collect();
                saved[&question.id] = Value::Object(sections);
                ticket::write_json(&state_dir.join("decisions.json"), &saved)
                    .map_err(|e| io_problem("decisions.json", e))?;
            }
            if !recorded.iter().any(|d| d.id == question.id) {
                let stated = stated_section(plan, &saved[&question.id], question, answer);
                new.push((question, *answer, stated));
            }
        }
    }
    // The core links new answers only when it can link all of them. Otherwise the planner
    // changes the spec, and a confirmed link to a section it then edits would break.
    if new.iter().any(|(_, _, stated)| stated.is_none()) {
        for entry in &mut new {
            entry.2 = None;
        }
    }
    for (question, answer, stated) in new {
        let expected = ticket_written(TicketWrite::Before).map_err(CheckError::Write)?;
        let path = plan.change_dir.join("ticket.json");
        let written = match stated {
            Some(section) => ticket::record_confirmed_answer(
                &path,
                &question.id,
                &question.text,
                answer,
                section.name(),
                expected.as_deref(),
            ),
            None => ticket::record_answer(
                &path,
                &question.id,
                &question.text,
                answer,
                expected.as_deref(),
            ),
        }
        .map_err(CheckError::Write)?;
        if let Some(digest) = written {
            ticket_written(TicketWrite::After(digest)).map_err(CheckError::Write)?;
        }
    }
    Ok(())
}

/// The first section above the `---` line that already states an answer, so that the core can
/// record a confirmed link without a planner. Only the recommended answer, byte for byte, qualifies:
/// another option or added owner conditions need the planner to change the spec. The section must
/// be unchanged since the answer's baseline and must reflect the answer.
fn stated_section(
    plan: &Plan,
    baseline: &Value,
    question: &Question,
    answer: &str,
) -> Option<Section> {
    if question.recommended.as_deref() != Some(answer) {
        return None;
    }
    Section::ALL.into_iter().find(|section| {
        section.is_human()
            && baseline[section.name()].as_str()
                == Some(section_hash(&plan.spec, *section).as_str())
            && plan
                .spec
                .section(*section)
                .is_some_and(|text| reflects(text, answer, &question.options))
    })
}

pub fn check_step(
    top: &Path,
    (run, folder): (&str, &str),
    state_dir: &Path,
    answers: &[(&str, &str)],
    lookup: &program::Lookup,
    stage: Stage,
    ticket_written: &mut dyn FnMut(TicketWrite) -> std::io::Result<Option<String>>,
) -> Result<Progress, CheckError> {
    check_step_with_coverage(
        top,
        (run, folder),
        state_dir,
        answers,
        lookup,
        (stage, None),
        ticket_written,
    )
}

/// The supplied digest must come from a core-verified approval.
pub fn check_step_with_coverage(
    top: &Path,
    (run, folder): (&str, &str),
    state_dir: &Path,
    answers: &[(&str, &str)],
    lookup: &program::Lookup,
    (stage, approved_digest): (Stage, Option<&str>),
    ticket_written: &mut dyn FnMut(TicketWrite) -> std::io::Result<Option<String>>,
) -> Result<Progress, CheckError> {
    let covers = |spec: &Spec, ticket: &Value| {
        approved_digest == Some(approval::covered_ticket(spec, ticket).hash().as_str())
    };
    let mut plan = match draft(top, run, folder, lookup) {
        Ok(plan) => plan,
        Err(mut refused) => {
            // An approval that cannot be matched to a broken plan still keeps its text exempt.
            let approved = match (&refused.spec, &refused.ticket) {
                (Some(spec), Some(ticket)) => covers(spec, ticket),
                _ => approved_digest.is_some(),
            };
            if !approved && let Some(spec) = &refused.spec {
                refused
                    .problems
                    .extend(spec.check_readability(refused.existing_work));
            }
            return Err(refused.problems.into());
        }
    };
    let approved = covers(&plan.spec, &plan.ticket);
    if !approved {
        let problems = plan
            .spec
            .check_readability(plan.ticket.get("existingWork").is_some());
        if !problems.is_empty() {
            return Err(problems.into());
        }
    }
    // A question that a re-plan adds at plan approval is asked before a new approval request.
    if matches!(stage, Stage::Questions | Stage::Approval) {
        let questions = questions(&plan)?;
        sync_answers(&plan, state_dir, &questions, answers, ticket_written)?;
        plan.ticket = ticket::load(&plan.change_dir.join("ticket.json"), run)?;
        if approved
            && approved_digest
                != Some(
                    approval::covered_ticket(&plan.spec, &plan.ticket)
                        .hash()
                        .as_str(),
                )
        {
            let problems = plan
                .spec
                .check_readability(plan.ticket.get("existingWork").is_some());
            if !problems.is_empty() {
                return Err(problems.into());
            }
        }
        let pending: Vec<_> = questions
            .into_iter()
            .filter(|q| !answers.iter().any(|(id, _)| *id == q.id))
            .collect();
        if !pending.is_empty() {
            return Ok(Progress::Ask(pending));
        }
    }
    let problems = check_decisions(&plan, state_dir, answers);
    if !problems.is_empty() {
        return Err(problems.into());
    }
    if matches!(stage, Stage::Approval) {
        let covered = approval::covered_ticket(&plan.spec, &plan.ticket);
        return match approval::decide(state_dir, &covered, answers)
            .map_err(|e| io_problem("approvals", e))?
        {
            approval::State::Approved => Ok(Progress::Pass),
            approval::State::Ask { id, text } => Ok(Progress::Ask(vec![Question {
                id,
                text,
                options: vec!["approve".into(), "change".into()],
                effects: vec![],
                recommended: None,
                reason: None,
                scope_only: false,
                asked_by_agent: false,
                earlier_answer: None,
            }])),
            approval::State::ChangeAsked => {
                let id = approval::change_id(&covered);
                let Some((_, text)) = answers.iter().rev().find(|(q, _)| *q == id) else {
                    return Ok(Progress::Ask(vec![Question {
                        id,
                        text: "What should change in the plan?".into(),
                        options: vec![],
                        effects: vec![],
                        recommended: None,
                        reason: None,
                        scope_only: false,
                        asked_by_agent: false,
                        earlier_answer: None,
                    }]));
                };
                approval::record_change(state_dir, &covered, text)
                    .map_err(|e| io_problem("approval change text", e))?;
                Err(vec![problem("spec.md", "The owner asked for a change to the covered plan.".into(), "Dispatch the planner with the owner's requested change, then call done for a new approval request.".into())].into())
            }
        };
    }
    Ok(Progress::Pass)
}

pub fn planner_change(
    top: &Path,
    run: &str,
    folder: &str,
    state_dir: &Path,
    answers: &[(&str, &str)],
    lookup: &program::Lookup,
) -> Option<approval::Change> {
    let plan = check_plan(top, run, folder, lookup).ok()?;
    if !check_decisions(&plan, state_dir, answers).is_empty() {
        return None;
    }
    let covered = approval::covered_ticket(&plan.spec, &plan.ticket);
    approval::planner_change(state_dir, &covered, answers)
}
