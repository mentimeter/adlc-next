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
    /// The agent reports asking the owner this question outside ADLC.
    pub asked_by_agent: bool,
    /// The agent's report of the owner's earlier words, not an independently verified answer.
    /// On a `multiple` question it may hold a list: the labels in option order, one per line.
    pub earlier_answer: Option<String>,
    /// The owner may pick more than one option. The answer is then the chosen labels in option
    /// order, one per line.
    pub multiple: bool,
    /// The question goes over [`MAX_OPTIONS`] or [`MAX_LABEL_WORDS`], so it is asked in chat.
    pub in_chat: bool,
}

/// The most options that every native question form shows unchanged. Claude Code's
/// `AskUserQuestion` takes at most 4.
pub const MAX_OPTIONS: usize = 4;
/// The most words in an option label that every native question form shows unchanged. The
/// harness question tools ask for labels of 1 to 5 words.
pub const MAX_LABEL_WORDS: usize = 5;

/// Whether every native question form can show these options. A label longer than
/// [`MAX_LABEL_WORDS`] is shortened for display only, so it never moves the question out of
/// the form into the chat.
pub fn fits_forms(options: &[String]) -> bool {
    options.len() <= MAX_OPTIONS
}

/// The words of a recommendation marker that a harness asks the agent to add to a label.
const MARKER_WORDS: &[&str] = &["recommended", "recommended option", "recommended answer"];

/// `label` without harness recommendation markers, such as `(Recommended)` or
/// `[recommended]`, and whether it had one.
pub fn without_marker(label: &str) -> (String, bool) {
    let mut text = label.to_string();
    let mut found = false;
    loop {
        let span = text.char_indices().find_map(|(at, open)| {
            let close = match open {
                '(' => ')',
                '[' => ']',
                _ => return None,
            };
            let end = at + text[at..].find(close)?;
            let inner = text[at + 1..end]
                .trim()
                .trim_end_matches('.')
                .to_lowercase();
            MARKER_WORDS
                .contains(&inner.as_str())
                .then_some((at, end + close.len_utf8()))
        });
        let Some((start, end)) = span else {
            break;
        };
        text.replace_range(start..end, " ");
        found = true;
    }
    if !found {
        return (label.to_string(), false);
    }
    (text.split_whitespace().collect::<Vec<_>>().join(" "), true)
}

/// A label that is a key or code instead of plain words: text in backticks, or one word
/// with `_` or `::`, or a lowercase word with `.` or `/` between letters, such as
/// `reviewer.contract` or `src/main.rs`.
fn identifier_like(label: &str) -> bool {
    let word = label.trim();
    if word.contains('`') {
        return true;
    }
    if word.is_empty() || word.contains(char::is_whitespace) {
        return false;
    }
    let between = |sep: char, letters: fn(&char) -> bool| {
        let chars: Vec<char> = word.chars().collect();
        chars
            .windows(3)
            .any(|w| w[1] == sep && letters(&w[0]) && letters(&w[2]))
    };
    word.contains("::")
        || between('_', char::is_ascii_alphanumeric)
        || (!word.chars().any(|c| c.is_uppercase())
            && (between('.', char::is_ascii_alphabetic) || between('/', char::is_ascii_alphabetic)))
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
    retroactive: bool,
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
    let retroactive = ticket.as_ref().map_or_else(
        || {
            std::fs::read(&ticket_path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .is_some_and(|value| value.get("retroactive").is_some())
        },
        |ticket| ticket.get("retroactive").is_some(),
    );
    let spec = match std::fs::read_to_string(change_dir.join("spec.md")) {
        Ok(text) => {
            let (spec, errors) = spec::parse_partial(&text);
            problems.extend(spec::check_hidden_characters(&text));
            // Other spec checks on a broken structure only repeat its problems.
            if errors.is_empty() {
                problems.extend(spec.check(lookup));
                problems.extend(spec.check_retroactive(retroactive));
                problems.extend(spec.check_evidence_only(behavior_change(ticket.as_ref())));
                problems.extend(spec.check_absence_only());
                problems.extend(spec.check_repeated());
                problems.extend(spec.check_changed_files());
                problems.extend(check_ignored_changes(top, &spec));
                problems.extend(crate::evidence_files::check(top, &spec, ticket.as_ref()));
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
            retroactive,
        })),
    }
}

/// Whether the ticket names the `behavior-change` signal. A ticket that cannot be read
/// counts as one, so the stricter rule applies.
fn behavior_change(ticket: Option<&Value>) -> bool {
    ticket.is_none_or(|ticket| {
        ticket["signals"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|signal| signal["id"] == "behavior-change")
    })
}

/// Refuses a file under `### Changes` that git ignores and does not track (contract §4,
/// "Changed files that git ignores"). Git would leave such a file out of the pull request.
/// When git cannot answer, the rule is skipped: the pull request gate still reads the diff.
fn check_ignored_changes(top: &Path, spec: &Spec) -> Vec<Problem> {
    let files = spec.changed_files();
    if files.is_empty() {
        return Vec::new();
    }
    let Ok(reader) = adlc_base::GitReader::open(top) else {
        return Vec::new();
    };
    let mut command = reader.check_ignore_command();
    // Git skips a tracked path, so the output holds only ignored paths that are not tracked.
    command.args(["check-ignore", "--stdin", "-z"]);
    let input: Vec<u8> = files
        .iter()
        .flat_map(|(_, path)| path.bytes().chain([0]))
        .collect();
    let Ok(output) = adlc_base::git_output(&mut command, &input) else {
        return Vec::new();
    };
    // `check-ignore` exits 1 when no path is ignored, and 128 on an error.
    if !output.status.success() {
        return Vec::new();
    }
    let ignored: Vec<&[u8]> = output.stdout.split(|byte| *byte == 0).collect();
    files
        .into_iter()
        .filter(|(_, path)| ignored.contains(&path.as_bytes()))
        .map(|(line, path)| Problem {
            file: "spec.md",
            line: Some(line),
            message: format!(
                "### Changes names `{path}`, but git ignores it and does not track it. Git would leave it out of the pull request."
            ),
            next: format!(
                "Change the ignore rule that matches `{path}` (`git check-ignore -v {path}` names it), or plan a file that git does not ignore. Then call done."
            ),
        })
        .collect()
}

fn section_hash(spec: &Spec, section: Section) -> String {
    format!(
        "sha256:{}",
        adlc_base::lower_hex(&Sha256::digest(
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

/// The baseline of an early answer: the hash of each spec section as it stands now. Known gaps
/// is left out when the spec has no such section.
fn answer_baseline(spec: &Spec) -> Value {
    Value::Object(
        Section::ALL
            .into_iter()
            .filter(|s| {
                !matches!(s, Section::KnownGaps | Section::QualityRepairs)
                    || spec.section(*s).is_some()
            })
            .map(|s| (s.name().to_string(), json!(section_hash(spec, s))))
            .collect(),
    )
}

/// Saves the baseline of each early answer in `ids` that `decisions.json` lacks, such as an
/// agreed decision of the start context that the planner wrote into `ticket.json` itself. The
/// baseline is the spec as it stands now. Keeps a saved baseline, so a later `done` never
/// replaces it.
pub fn record_missing_baselines(
    top: &Path,
    (run, folder): (&str, &str),
    state_dir: &Path,
    ids: &[&str],
) -> Result<(), Vec<Problem>> {
    let mut saved = baselines(state_dir)?;
    let missing: Vec<&str> = ids
        .iter()
        .copied()
        .filter(|id| saved.get(*id).is_none())
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let plan = check_plan(top, run, folder, &program::Lookup::from_env(top))?;
    for id in missing {
        saved[id] = answer_baseline(&plan.spec);
    }
    ticket::write_json(&state_dir.join("decisions.json"), &saved)
        .map_err(|e| io_problem("decisions.json", e))
}

/// Records an answer that ADLC took before the planner wrote the plan, such as an agreed
/// decision of the start context, with its source `by`. The answer's baseline is the spec as it
/// stands now. When a section above the `---` line already reflects the answer, the decision
/// links it as confirmed. Otherwise `specSection` is null, and the planner links the answer. Keeps
/// an existing decision.
pub fn record_early_answer(
    top: &Path,
    (run, folder): (&str, &str),
    state_dir: &Path,
    (id, question, answer, by): (&str, &str, &str, &str),
    expected_sha256: Option<&str>,
) -> Result<Option<ticket::Write>, CheckError> {
    let plan = check_plan(top, run, folder, &program::Lookup::from_env(top))?;
    let mut saved = baselines(state_dir)?;
    saved[id] = answer_baseline(&plan.spec);
    ticket::write_json(&state_dir.join("decisions.json"), &saved)
        .map_err(|e| io_problem("decisions.json", e))?;
    let stated = Section::ALL.into_iter().find(|section| {
        section.is_human()
            && plan
                .spec
                .section(*section)
                .is_some_and(|text| reflects(text, answer, &[]))
    });
    ticket::record_linked_answer_from(
        &plan.change_dir.join("ticket.json"),
        (id, question, answer, by),
        stated.map(Section::name),
        expected_sha256,
    )
    .map_err(CheckError::Write)
}

pub fn check_decisions(plan: &Plan, state_dir: &Path, answers: &[(&str, &str)]) -> Vec<Problem> {
    let saved = match baselines(state_dir) {
        Ok(v) => v,
        Err(p) => return p,
    };
    // A confirmation must not match another option. Without readable questions, only the answer counts.
    let options: Vec<(String, Vec<String>, bool)> = questions(plan)
        .unwrap_or_default()
        .into_iter()
        .map(|q| (q.id, q.options, q.multiple))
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
            problems.push(decision_problem(id, "has no answer from ADLC."));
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
                    let (others, multiple) = options
                        .iter()
                        .find(|(question, ..)| question == id)
                        .map_or((&[][..], false), |(_, options, multiple)| {
                            (options.as_slice(), *multiple)
                        });
                    if baseline.is_none() || !unchanged {
                        problems.push(problem(
                            "ticket.json",
                            format!("Decision {id}: confirms: true needs the spec section `{name}` unchanged since the answer, and it changed."),
                            format!("For {id}, remove confirms to record the change to `{name}`. Call done again."),
                        ));
                    } else if !reflects_answer(text, &decision.answer, others, multiple) {
                        problems.push(problem(
                            "ticket.json",
                            format!("Decision {id}: the spec section `{name}` does not reflect the answer. It must contain the answer's words and no other option of the question."),
                            format!("For {id}, write the answer into `{name}` and remove confirms, or name the section that already states it. Call done again."),
                        ));
                    }
                } else if baseline.is_none() || unchanged {
                    let text = plan.spec.section(section).unwrap_or_default();
                    let (others, multiple) = options
                        .iter()
                        .find(|(question, ..)| question == id)
                        .map_or((&[][..], false), |(_, options, multiple)| {
                            (options.as_slice(), *multiple)
                        });
                    let next = if reflects_answer(text, &decision.answer, others, multiple) {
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
                    format!("Write {id}'s answer into Intent, Done when, Behavior choices, Out of scope, Changed tests, Outside states, Known gaps or Quality repairs for a retroactive run. Name that section in specSection, then call done again."),
                ));
            }
        } else if !decision.no_change && changed_since(&saved, id, &plan.spec).is_empty() {
            // Linking is best effort: an answer without a link passes once a section above
            // the `---` line changed since the answer (contract §3, `decisions`). Until
            // then the planner is still needed to act on the answer.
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

/// The sections above the `---` line that changed since the answer `id`, in section order.
/// Without a saved baseline, no section counts as changed.
fn changed_since(saved: &Value, id: &str, spec: &Spec) -> Vec<&'static str> {
    Section::ALL
        .into_iter()
        .filter(|s| s.is_human())
        .filter(|s| {
            saved[id][s.name()]
                .as_str()
                .is_some_and(|hash| hash != section_hash(spec, *s))
        })
        .map(Section::name)
        .collect()
}

/// Each decision that has no link but passes, because sections above the `---` line changed
/// since its answer, with those sections. ADLC shows them to the owner at the approval, so
/// the owner can check that the plan reflects the answer (contract §3, `decisions`).
pub fn unlinked_answers(plan: &Plan, state_dir: &Path) -> Vec<(String, Vec<&'static str>)> {
    let saved = baselines(state_dir).unwrap_or_else(|_| json!({}));
    ticket::decisions(&plan.ticket)
        .into_iter()
        .filter(|d| d.outcome() == ticket::Outcome::Unlinked && !d.confirms)
        .map(|d| {
            let changed = changed_since(&saved, &d.id, &plan.spec);
            (d.id, changed)
        })
        .collect()
}

/// The best-effort plan warnings: each `### Changes` file whose Check was inferred or missing,
/// and each answer without a spec link with the section ADLC inferred or the fallback.
/// ADLC records them in the run record and shows them to reviewers (contract §4,
/// "Changed files and their checks", and §3, `decisions`).
pub fn plan_warnings(plan: &Plan, state_dir: &Path) -> Vec<String> {
    let mut warnings = Vec::new();
    for link in plan.spec.inferred_check_links() {
        match link.check {
            Some(number) => warnings.push(format!("`{}`: Check {number} (inferred)", link.file)),
            None => warnings.push(format!("`{}`: No check (inferred)", link.file)),
        }
    }
    let saved = baselines(state_dir).unwrap_or_else(|_| json!({}));
    for decision in ticket::decisions(&plan.ticket) {
        if decision.outcome() != ticket::Outcome::Unlinked || decision.confirms {
            continue;
        }
        let changed = changed_since(&saved, &decision.id, &plan.spec);
        match changed.as_slice() {
            [section] => {
                warnings.push(format!("{}: linked to `{section}` (inferred)", decision.id))
            }
            _ => warnings.push(format!(
                "{}: no spec link; `Done when` (confirms: false)",
                decision.id
            )),
        }
    }
    warnings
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

/// [`reflects`] for an answer to a question. On a `multiple` question whose answer is a list of
/// labels, one per line, the section must reflect each chosen label and no option left out.
pub fn reflects_answer(section: &str, answer: &str, options: &[String], multiple: bool) -> bool {
    let chosen: Vec<&str> = answer.lines().collect();
    if !multiple
        || chosen.len() < 2
        || !chosen
            .iter()
            .all(|label| options.iter().any(|o| o == label))
    {
        return reflects(section, answer, options);
    }
    let others: Vec<String> = options
        .iter()
        .filter(|option| !chosen.contains(&option.as_str()))
        .cloned()
        .collect();
    chosen.iter().all(|label| reflects(section, label, &others))
}

pub fn questions(plan: &Plan) -> Result<Vec<Question>, Vec<Problem>> {
    let path = plan.change_dir.join("questions.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        // After a finish, the questions live in the run record.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            match adlc_base::run_data::folded(&plan.change_dir, "questions.json") {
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
            "Use an array of unique {id: D1, text, options: [{label, effect}], recommended, reason, scopeOnly?, multiple?, askedByAgent?, earlierAnswer?} questions",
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
                "multiple",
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
        let asked_by_agent = match entry.get("askedByAgent") {
            None => false,
            Some(Value::Bool(flag)) => *flag,
            Some(_) => {
                return Err(vec![problem(
                    "questions.json",
                    format!("Question {id}: askedByAgent must be true or false."),
                    format!(
                        "For {id}, set askedByAgent to true when you already asked the owner this question outside ADLC, and put their choice in earlierAnswer. Otherwise remove the flag and earlierAnswer. Call done again."
                    ),
                )]);
            }
        };
        let label_problem = |message: String, next: &str| {
            vec![problem(
                "questions.json",
                format!("Question {id}: {message}"),
                format!("For {id}, {next} Call done again."),
            )]
        };
        let raw = entry["options"].as_array().ok_or_else(invalid)?;
        let mut options = Vec::new();
        let mut effects = Vec::new();
        // The options that the agent marked as recommended when it asked the owner.
        let mut marked = Vec::new();
        for option in raw {
            let label = option["label"].as_str().filter(|s| !s.trim().is_empty());
            let effect = option["effect"].as_str().filter(|s| !s.trim().is_empty());
            let keys_ok = option
                .as_object()
                .is_some_and(|o| o.keys().all(|k| k == "label" || k == "effect"));
            let (Some(label), Some(effect), true) = (label, effect, keys_ok) else {
                return Err(shape_problem(
                    "each option needs a non-empty label and effect.",
                ));
            };
            let (plain, had_marker) = without_marker(label);
            if had_marker && !asked_by_agent {
                return Err(label_problem(
                    format!("the label `{label}` holds a recommendation marker."),
                    "remove the marker from the label; every form adds its own. Name the option you advise in recommended.",
                ));
            }
            if plain.trim().is_empty() {
                return Err(shape_problem(
                    "each option needs a non-empty label and effect.",
                ));
            }
            if plain.contains(['\n', '\r']) {
                return Err(label_problem(
                    "a label holds a line break.".into(),
                    "write each label on one line and put details in the effect.",
                ));
            }
            if identifier_like(&plain) {
                return Err(label_problem(
                    format!("the label `{plain}` is a key or code, not plain words."),
                    "put the plain words in the label and the key in the effect.",
                ));
            }
            if had_marker {
                marked.push(plain.clone());
            }
            options.push(plain);
            effects.push(effect.trim().to_string());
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
        let multiple = match entry.get("multiple") {
            None => false,
            Some(Value::Bool(flag)) if !options.is_empty() || !flag => *flag,
            Some(_) => {
                return Err(shape_problem(
                    "multiple must be true or false, and only a question with options can set it.",
                ));
            }
        };
        let recommendation_problem = |message: &str| {
            vec![problem(
                "questions.json",
                format!("Question {id}: {message}"),
                format!(
                    "For {id}, set recommended to one non-empty string matching exactly one option: your own advice. On a free-text question with options: [], recommended is optional: give it only when it is a possible owner answer, never an instruction to the owner. Remove repeated options, and give reason as one non-empty line. If the agent already asked the owner, set askedByAgent: true and put the owner's choice in earlierAnswer, not in recommended. Call done again."
                ),
            )]
        };
        // A harness marker on an option that the agent asked about is its advice at the time.
        let recommended = match entry["recommended"].as_str() {
            Some(text) if asked_by_agent => Some(without_marker(text).0),
            Some(text) => Some(text.to_string()),
            None => None,
        }
        .filter(|s| !s.trim().is_empty());
        // A free-text question needs no recommendation. When the planner has no answer to
        // suggest, the owner types one.
        let recommended = match (recommended, marked.as_slice()) {
            (None, [one]) if entry["recommended"].is_null() => Some(one.clone()),
            (Some(text), _) => Some(text),
            (None, []) if options.is_empty() && entry["recommended"].is_null() => None,
            (None, _) => {
                return Err(recommendation_problem(if entry["recommended"].is_array() {
                    "more than one recommended answer is not allowed; use one string."
                } else {
                    "recommended is missing or is not a non-empty string."
                }));
            }
        };
        if let Some(recommended) = &recommended
            && !options.is_empty()
            && options.iter().filter(|o| *o == recommended).count() != 1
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
        let earlier_problem = || {
            vec![problem(
                "questions.json",
                format!(
                    "Question {id}: earlierAnswer needs askedByAgent: true and one option label, a list of labels with multiple: true, or non-empty text for a free-text question."
                ),
                format!(
                    "For {id}, set askedByAgent: true and put the owner's earlier choice in earlierAnswer: one label, or a list of labels with multiple: true. If the owner gave their own answer, add it as an option with its effect. Keep recommended as your own advice, or remove earlierAnswer. Call done again."
                ),
            )]
        };
        let label_of = |text: &str| {
            let plain = without_marker(text).0;
            options.iter().find(|o| **o == plain).cloned()
        };
        let earlier_answer = match entry.get("earlierAnswer") {
            None => None,
            Some(_) if !asked_by_agent => return Err(earlier_problem()),
            Some(Value::String(text)) if options.is_empty() && !text.trim().is_empty() => {
                Some(text.clone())
            }
            Some(Value::String(text)) => Some(label_of(text).ok_or_else(earlier_problem)?),
            Some(Value::Array(items)) if multiple && !items.is_empty() => {
                let mut chosen = BTreeSet::new();
                for item in items {
                    let label = item
                        .as_str()
                        .and_then(label_of)
                        .ok_or_else(earlier_problem)?;
                    if !chosen.insert(label) {
                        return Err(earlier_problem());
                    }
                }
                let list: Vec<&str> = options
                    .iter()
                    .filter(|o| chosen.contains(*o))
                    .map(String::as_str)
                    .collect();
                Some(list.join("\n"))
            }
            Some(_) => return Err(earlier_problem()),
        };
        let in_chat = !fits_forms(&options);
        questions.push(Question {
            id: id.into(),
            text: text.into(),
            options,
            effects,
            recommended,
            reason: Some(reason.into()),
            scope_only,
            asked_by_agent,
            earlier_answer,
            multiple,
            in_chat,
        });
    }
    Ok(questions)
}

/// ADLC verifies before a write and records the digest of the bytes written.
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
                    .filter(|s| {
                        !matches!(s, Section::KnownGaps | Section::QualityRepairs)
                            || plan.spec.section(*s).is_some()
                    })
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
    // ADLC links new answers only when it can link all of them. Otherwise the planner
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

/// The first section above the `---` line that already states an answer, so that ADLC can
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
                    .extend(spec.check_readability(refused.retroactive));
            }
            return Err(refused.problems.into());
        }
    };
    let approved = covers(&plan.spec, &plan.ticket);
    if !approved {
        let problems = plan
            .spec
            .check_readability(plan.ticket.get("retroactive").is_some());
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
                .check_readability(plan.ticket.get("retroactive").is_some());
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
                multiple: false,
                in_chat: false,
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
                        multiple: false,
                        in_chat: false,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_label_stays_in_the_question_form() {
        // A label over five words is shortened for display only. It must not move the
        // question out of the form into the chat.
        let label = "Skip only controls inside a link".to_string();
        assert!(fits_forms(&[label.clone(), "Keep as built".into()]));
        let long: Vec<String> = (1..=8).map(|n| format!("word{n}")).collect();
        assert!(fits_forms(&[long.join(" ")]));
        // Too many options still go to the chat.
        assert!(!fits_forms(&[1, 2, 3, 4, 5].map(|n| format!("opt{n}"))));
    }

    #[test]
    fn a_list_answer_is_reflected_label_by_label() {
        let options: Vec<String> = ["CSV", "TSV", "JSON"].map(String::from).to_vec();
        for (name, section, answer, multiple, expected) in [
            ("one label", "Export CSV files.", "CSV", false, true),
            (
                "each picked label",
                "Export CSV and JSON files.",
                "CSV\nJSON",
                true,
                true,
            ),
            (
                "a picked label is missing",
                "Export CSV files.",
                "CSV\nJSON",
                true,
                false,
            ),
            (
                "an option left out is named",
                "Export CSV, TSV and JSON.",
                "CSV\nJSON",
                true,
                false,
            ),
            (
                "not a list question",
                "Export CSV and JSON files.",
                "CSV\nJSON",
                false,
                false,
            ),
        ] {
            assert_eq!(
                reflects_answer(section, answer, &options, multiple),
                expected,
                "{name}"
            );
        }
    }
}
