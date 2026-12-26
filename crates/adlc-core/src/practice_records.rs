//! The records of a practice that has a `plan` section (contract §4, "Practice sections").
//!
//! The planner writes `practices.json` next to `spec.md`. The core renders each practice's
//! records as one table and requires the spec section to be exactly that table. So the text
//! that the owner approves is the records. Every step that reads the records renders them
//! again and compares the rendering with the covered text at the moment it uses them.
use crate::refusal::Refusal;
use adlc_packs::external::{Files, Loaded, Plan, RequirePer};
use adlc_ticket::Problem;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

/// The name of the records file in the run folder.
pub(crate) const FILE: &str = "practices.json";
const SCHEMA: &str = "adlc.practices/1";
const MAX_RECORDS: usize = 64;
const MAX_WORDS: usize = 1500;
const MAX_TEXT: usize = 300;
const FIX: &str = "Fix practices.json, then call done.";

/// A practice of an active pack that has a `plan` section.
#[derive(Debug, Clone)]
pub(crate) struct Planned {
    /// `repository/<pack id>/<practice id>`.
    pub signal: String,
    /// `<pack id>/<practice id>`.
    pub id: String,
    pub plan: Plan,
    pub files: Option<Files>,
    /// The `paths` globs of the pack's config entry. `plan.requireNew` reads only these paths.
    pub config_paths: Vec<String>,
}

/// The practices with a `plan` section of every active external pack of the config at `base`,
/// in the order of the sections in the spec: pack order, then practice order.
pub(crate) fn planned(top: &Path, base: Option<&str>) -> Result<Vec<Planned>, Refusal> {
    let choice = crate::signals::rule_packs_at(top, base)?;
    let mut out = Vec::new();
    for external in &choice.external {
        let Loaded::Active(pack) = &external.state else {
            continue;
        };
        for item in &pack.practices {
            if let Some(plan) = &item.plan {
                out.push(Planned {
                    signal: item.signal_id(&pack.id),
                    id: format!("{}/{}", pack.id, item.id),
                    plan: plan.clone(),
                    files: item.files.clone(),
                    config_paths: external.config.paths.clone(),
                });
            }
        }
    }
    Ok(out)
}

/// The planned practices whose signal the run has.
pub(crate) fn active(
    top: &Path,
    state_dir: &Path,
    base: Option<&str>,
) -> Result<Vec<Planned>, Refusal> {
    let Some(run_signals) = crate::signals::load(state_dir)? else {
        return Ok(Vec::new());
    };
    let raised: BTreeSet<&str> = run_signals
        .signals
        .practices()
        .map(|signal| signal.id.as_str())
        .collect();
    Ok(planned(top, base)?
        .into_iter()
        .filter(|practice| raised.contains(practice.signal.as_str()))
        .collect())
}

pub(crate) use adlc_packs::practice_plan::Record;

/// The records of one practice, as the file names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    /// `<pack id>/<practice id>`.
    pub practice: String,
    pub records: Vec<Record>,
}

fn problem(message: String, next: &str) -> Problem {
    Problem {
        file: FILE,
        line: None,
        message,
        next: next.to_owned(),
    }
}

fn id_valid(id: &str) -> bool {
    (1..=16).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn name_valid(text: &str, max: usize) -> bool {
    (1..=max).contains(&text.chars().count())
        && !text.chars().any(|c| {
            c.is_whitespace()
                || c == '`'
                || c == '|'
                || c.is_control()
                || adlc_ticket::spec::hidden_character(c)
        })
}

fn path_valid(path: &str) -> bool {
    name_valid(path, 200)
        && !path.contains('\\')
        && !path.starts_with('/')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn text_valid(text: &str) -> bool {
    (1..=MAX_TEXT).contains(&text.chars().count())
        && text.trim() == text
        && !text
            .chars()
            .any(|c| c.is_control() || adlc_ticket::spec::hidden_character(c))
}

fn named(practices: &[Planned]) -> String {
    practices
        .iter()
        .map(|p| format!("`{}`", p.id))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Read and check the records file against the active practices of the run. `outcomes` is the
/// number of outcomes under `## Done when`. A problem names the practice, the record and the
/// field.
pub(crate) fn parse(
    bytes: &[u8],
    active: &[Planned],
    outcomes: usize,
) -> Result<Vec<Entry>, Vec<Problem>> {
    if let Some(key) = adlc_ticket::json::duplicate_key(bytes) {
        return Err(vec![problem(
            format!("{FILE} repeats the key `{key}` in one object."),
            FIX,
        )]);
    }
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|error| vec![problem(format!("{FILE} is not valid JSON: {error}."), FIX)])?;
    let mut problems = Vec::new();
    let Some(object) = value.as_object() else {
        return Err(vec![problem(
            format!("{FILE} must be a JSON object with `schema` and `practices`."),
            FIX,
        )]);
    };
    if let Some(key) = object
        .keys()
        .find(|key| !matches!(key.as_str(), "schema" | "practices"))
    {
        problems.push(problem(
            format!("{FILE} has the unknown key `{key}`. Allowed keys: schema, practices."),
            FIX,
        ));
    }
    if object.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
        problems.push(problem(
            format!("{FILE} must have `\"schema\": \"{SCHEMA}\"`."),
            FIX,
        ));
    }
    let Some(list) = object.get("practices").and_then(Value::as_array) else {
        problems.push(problem(
            format!("{FILE} must have a `practices` list."),
            FIX,
        ));
        return Err(problems);
    };
    let mut entries: Vec<Entry> = Vec::new();
    for item in list {
        let Some(entry) = item.as_object() else {
            problems.push(problem(
                format!(
                    "Each item of `practices` in {FILE} must be an object with `id` and `records`."
                ),
                FIX,
            ));
            continue;
        };
        if let Some(key) = entry
            .keys()
            .find(|key| !matches!(key.as_str(), "id" | "records"))
        {
            problems.push(problem(
                format!(
                    "An entry of {FILE} has the unknown key `{key}`. Allowed keys: id, records."
                ),
                FIX,
            ));
        }
        let id = entry.get("id").and_then(Value::as_str).unwrap_or_default();
        if entries.iter().any(|done| done.practice == id) {
            problems.push(problem(
                format!("{FILE} names practice `{id}` more than once."),
                FIX,
            ));
            continue;
        }
        let Some(practice) = active.iter().find(|practice| practice.id == id) else {
            let known = if active.is_empty() {
                "No practice of this run has a plan section.".to_owned()
            } else {
                format!("The run has: {}.", named(active))
            };
            problems.push(problem(
                format!(
                    "{FILE} names `{id}`, which is not a practice with a plan section that this run has. {known}"
                ),
                FIX,
            ));
            continue;
        };
        let records = records_of(practice, entry.get("records"), outcomes, &mut problems);
        entries.push(Entry {
            practice: id.to_owned(),
            records,
        });
    }
    if problems.is_empty() {
        Ok(entries)
    } else {
        Err(problems)
    }
}

fn records_of(
    practice: &Planned,
    value: Option<&Value>,
    outcomes: usize,
    problems: &mut Vec<Problem>,
) -> Vec<Record> {
    let name = &practice.id;
    let mut bad = |what: String| problems.push(problem(format!("Practice `{name}`: {what}"), FIX));
    let Some(list) = value
        .and_then(Value::as_array)
        .filter(|list| (1..=MAX_RECORDS).contains(&list.len()))
    else {
        bad(format!(
            "`records` must be a list of 1 to {MAX_RECORDS} records."
        ));
        return Vec::new();
    };
    let has_files = practice.files.is_some();
    let mut out: Vec<Record> = Vec::new();
    let mut words = 0usize;
    for item in list {
        let Some(object) = item.as_object() else {
            bad("each record must be an object.".into());
            continue;
        };
        let id = object.get("id").and_then(Value::as_str).unwrap_or_default();
        let at = format!("record `{id}`");
        if let Some(key) = object.keys().find(|key| {
            !matches!(
                key.as_str(),
                "id" | "outcome" | "action" | "target" | "path" | "expect" | "reason"
            )
        }) {
            bad(format!("{at} has the unknown field `{key}`."));
            continue;
        }
        if !id_valid(id) {
            bad("a record `id` must be 1 to 16 characters of A-Z, a-z, 0-9 and -.".into());
            continue;
        }
        if out.iter().any(|done| done.id == id) {
            bad(format!("{at} appears more than once. Each `id` is unique."));
            continue;
        }
        let mut ok = true;
        let outcome = match object.get("outcome").and_then(Value::as_u64) {
            Some(n) if n >= 1 && usize::try_from(n).is_ok_and(|n| n <= outcomes) => n as usize,
            _ => {
                bad(format!(
                    "{at} field `outcome` must be a JSON integer from 1 to {outcomes}, the number of outcomes under `## Done when`."
                ));
                ok = false;
                0
            }
        };
        let action = match object.get("action").and_then(Value::as_str) {
            Some(action) if practice.plan.actions.iter().any(|a| a == action) => action,
            _ => {
                bad(format!(
                    "{at} field `action` must be one of: {}.",
                    practice.plan.actions.join(", ")
                ));
                ok = false;
                ""
            }
        };
        let with_path = matches!(action, "create" | "update" | "delete") && has_files;
        let path = object.get("path");
        let valid_path = with_path
            && path.and_then(Value::as_str).is_some_and(|path| {
                path_valid(path)
                    && practice
                        .files
                        .as_ref()
                        .is_some_and(|files| adlc_paths::glob::any_match(&files.paths, path))
            });
        let target = object.get("target");
        match target {
            Some(Value::String(target)) if name_valid(target, 512) => {
                if out.iter().any(|done| done.target == *target) {
                    bad(format!(
                        "{at} field `target` repeats `{target}`. Each target appears once in a practice."
                    ));
                    ok = false;
                }
            }
            None if valid_path => {}
            _ => {
                bad(format!(
                    "{at} field `target` must be 1 to 512 characters with no space, no control character, no backtick and no `|`. Only a `create`, `update` or `delete` record with a valid `path` may omit it."
                ));
                ok = false;
            }
        }
        if action.is_empty() {
            // The rules for the other fields depend on the action.
            continue;
        }
        match (path, with_path) {
            (Some(_), true) => {
                if !valid_path {
                    bad(format!(
                        "{at} field `path` must be a path from the repository root, 1 to 200 characters with `/` separators, no `..` part and none of the characters that `target` refuses. It must match a glob of the practice's `files.paths`."
                    ));
                    ok = false;
                }
            }
            (None, true) => {
                bad(format!(
                    "{at} needs a `path`: its action `{action}` changes a file."
                ));
                ok = false;
            }
            (Some(_), false) => {
                bad(format!(
                    "{at} has a `path`, which the action `{action}` of this practice does not allow."
                ));
                ok = false;
            }
            (None, false) => {}
        }
        let mut text = |key: &str, needed: bool, allowed: bool, no_reason_word: bool| match object
            .get(key)
        {
            None if needed => {
                bad(format!("{at} needs `{key}` for the action `{action}`."));
                ok = false;
                None
            }
            None => None,
            Some(_) if !allowed => {
                bad(format!(
                    "{at} has `{key}`, which the action `{action}` does not allow."
                ));
                ok = false;
                None
            }
            Some(value) => match value.as_str() {
                Some(text) if text_valid(text) && !(no_reason_word && text.contains("Reason:")) => {
                    words += text.split_whitespace().count();
                    Some(text.to_owned())
                }
                _ => {
                    bad(format!(
                        "{at} field `{key}` must be 1 to {MAX_TEXT} characters on one line, with no control character and no space at either end{}.",
                        if no_reason_word {
                            ", and no `Reason:`"
                        } else {
                            ""
                        }
                    ));
                    ok = false;
                    None
                }
            },
        };
        let expect = text(
            "expect",
            matches!(action, "create" | "update"),
            !matches!(action, "reuse" | "delete"),
            true,
        );
        let reason = text(
            "reason",
            practice.plan.reason_for.iter().any(|a| a == action),
            true,
            false,
        );
        if ok {
            out.push(Record {
                id: id.to_owned(),
                outcome,
                action: action.to_owned(),
                target: target
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                path: path.and_then(Value::as_str).map(str::to_owned),
                expect,
                reason,
            });
        }
    }
    if words > MAX_WORDS {
        bad(format!(
            "the `expect` and `reason` texts hold {words} words. The limit is {MAX_WORDS}."
        ));
    }
    out
}

/// The section of a practice: the table of its records, ending with a line break.
pub(crate) fn render(practice: &Planned, records: &[Record]) -> String {
    adlc_packs::practice_plan::render(practice.files.is_some(), records)
}

/// The canonical records of a practice: its rendered section, after the same clean-up as the
/// covered text. The rendering shows every field of every record. A step that uses the records
/// stores this text as evidence, so the SHA-256 of the records is in its statement.
pub(crate) fn canonical_text(practice: &Planned, records: &[Record]) -> String {
    adlc_packs::practice_plan::canonical_text(practice.files.is_some(), records)
}

/// The records of one active practice, after every check.
#[derive(Debug, Clone)]
pub(crate) struct Checked {
    pub practice: Planned,
    pub records: Vec<Record>,
}

/// The problem with the spec's section of a practice, if any: `section` is its line and text,
/// when the spec has one. A missing section is a problem only when `whole`.
pub(crate) fn section_problem(
    practice: &Planned,
    records: &[Record],
    section: Option<(usize, &str)>,
    whole: bool,
) -> Option<Problem> {
    let expected = render(practice, records);
    let heading = &practice.plan.heading;
    match section {
        None if !whole => None,
        None => Some(Problem {
            file: "spec.md",
            line: None,
            message: format!(
                "Missing the section `## {heading}` for practice `{}`.",
                practice.id
            ),
            next: format!(
                "Add `## {heading}` after the built-in sections and before the --- line, with exactly this text:\n{expected}"
            ),
        }),
        Some((line, body))
            if adlc_ticket::approval::canonical(body)
                != adlc_ticket::approval::canonical(&expected) =>
        {
            Some(Problem {
                file: "spec.md",
                line: Some(line),
                message: format!(
                    "The section `## {heading}` is not the rendering of the records of practice `{}` in {FILE}.",
                    practice.id
                ),
                next: format!(
                    "Make the section exactly this text, or change the records to match it:\n{expected}"
                ),
            })
        }
        Some(_) => None,
    }
}

/// How much of the plan the check requires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Need {
    /// Every active practice has its entry and its section, and each outcome with a `measure`
    /// check has a record. The plan steps and the `measure` step need this.
    Whole,
    /// What exists agrees: a section that no active practice declares, a records file that
    /// does not parse, and a section that is not the rendering of its records are refused. A
    /// practice that a late signal raised after the approval may still lack its entry and its
    /// section, until the amendment that the core asks for (contract §5, "A late practice").
    WhatExists,
}

/// The records of every active practice of the run, when the plan holds valid ones that its spec
/// shows exactly. Every step that uses the records calls this at the moment of use, so it reads
/// the files again and compares the rendering with the text of the spec.
pub(crate) fn read(
    top: &Path,
    folder: &str,
    state_dir: &Path,
    base: Option<&str>,
    need: Need,
) -> Result<Vec<Checked>, Vec<Problem>> {
    let whole = need == Need::Whole;
    let active = active(top, state_dir, base).map_err(|refusal| {
        vec![Problem {
            file: "spec.md",
            line: None,
            message: refusal.message,
            next: refusal.next,
        }]
    })?;
    let dir = top.join(format!(".adlc/changes/{folder}"));
    let headings: Vec<String> = active
        .iter()
        .map(|practice| practice.plan.heading.clone())
        .collect();
    let Some(text) = std::fs::read_to_string(dir.join("spec.md")).ok() else {
        // The other plan checks name a spec that cannot be read.
        return Ok(Vec::new());
    };
    let Ok(spec) = adlc_ticket::spec::parse(&text) else {
        // The other plan checks name the problems of a spec that does not parse. A section that
        // no practice declares is one of them, and it comes in the same round.
        let unknown = adlc_ticket::spec::practice_section_problems(&text, &headings);
        return if unknown.is_empty() {
            Ok(Vec::new())
        } else {
            Err(unknown)
        };
    };
    let file = std::fs::read(dir.join(FILE));
    let mut problems = Vec::new();
    problems.extend(spec.check_practice_sections(&headings));
    if active.is_empty() {
        if file.is_ok() {
            problems.push(problem(
                format!(
                    "{FILE} exists, and no practice of this run has a plan section. A run that has no such practice has no {FILE}."
                ),
                "Remove practices.json, then call done.",
            ));
        }
        return if problems.is_empty() {
            Ok(Vec::new())
        } else {
            Err(problems)
        };
    }
    let entries = match file {
        Err(_) if !whole => {
            return if problems.is_empty() {
                Ok(Vec::new())
            } else {
                Err(problems)
            };
        }
        Err(_) => {
            problems.push(problem(
                format!(
                    "The run has the signal of a practice with a plan section, and the run folder has no {FILE}. Practices that need records: {}.",
                    named(&active)
                ),
                "Write practices.json next to spec.md, with one entry for each of these practices, and the matching section in spec.md.",
            ));
            return Err(problems);
        }
        Ok(bytes) => match parse(&bytes, &active, spec.done_when().len()) {
            Ok(entries) => entries,
            Err(found) => {
                problems.extend(found);
                return Err(problems);
            }
        },
    };
    let mut out = Vec::new();
    for practice in &active {
        let Some(entry) = entries.iter().find(|entry| entry.practice == practice.id) else {
            if whole {
                problems.push(problem(
                    format!("{FILE} has no entry for practice `{}`.", practice.id),
                    FIX,
                ));
            }
            continue;
        };
        let section = spec
            .practice_sections()
            .iter()
            .find(|section| section.heading.eq_ignore_ascii_case(&practice.plan.heading));
        problems.extend(section_problem(
            practice,
            &entry.records,
            section.map(|section| (section.line, section.body.as_str())),
            whole,
        ));
        out.push(Checked {
            practice: practice.clone(),
            records: entry.records.clone(),
        });
    }
    if whole {
        problems.extend(measure_check_problems(&spec.measure_checks(), &entries));
    }
    if problems.is_empty() {
        Ok(out)
    } else {
        Err(problems)
    }
}

/// An outcome with a `measure` check of a practice with records needs a record of that practice
/// for the outcome. A practice with no entry has no records to name it: the plan checks of the
/// `measure` check itself refuse a practice that the run does not raise or that has no `measure`.
fn measure_check_problems(
    checks: &[adlc_ticket::spec::MeasureCheck],
    entries: &[Entry],
) -> Vec<Problem> {
    let mut problems = Vec::new();
    for check in checks {
        let Some(entry) = entries
            .iter()
            .find(|entry| entry.practice == check.target())
        else {
            continue;
        };
        if !entry.records.iter().any(|r| r.outcome == check.number) {
            problems.push(problem(
                format!(
                    "Outcome {} has the check `measure: {}`, and no record of that practice names outcome {}.",
                    check.number, entry.practice, check.number
                ),
                "Add a record with that outcome to practices.json and the section, or remove the check.",
            ));
        }
    }
    problems
}

/// The records of the active practices that the approved plan covers: the practices whose spec
/// section exists. Every such practice needs an entry that renders to its section, so a deleted
/// or emptied `practices.json` is a problem and never a way to skip a check. A practice that the
/// plan lacks, because its signal is new, is left out.
pub(crate) fn read_approved(
    top: &Path,
    folder: &str,
    state_dir: &Path,
    base: Option<&str>,
) -> Result<Vec<Checked>, Vec<Problem>> {
    let checked = read(top, folder, state_dir, base, Need::WhatExists)?;
    let active = active(top, state_dir, base).map_err(|refusal| {
        vec![Problem {
            file: "spec.md",
            line: None,
            message: refusal.message,
            next: refusal.next,
        }]
    })?;
    let Some(spec) = std::fs::read_to_string(top.join(format!(".adlc/changes/{folder}/spec.md")))
        .ok()
        .and_then(|text| adlc_ticket::spec::parse(&text).ok())
    else {
        return Ok(checked);
    };
    let missing: Vec<&str> = active
        .iter()
        .filter(|practice| {
            spec.practice_sections()
                .iter()
                .any(|section| section.heading.eq_ignore_ascii_case(&practice.plan.heading))
                && !checked.iter().any(|done| done.practice.id == practice.id)
        })
        .map(|practice| practice.id.as_str())
        .collect();
    if missing.is_empty() {
        Ok(checked)
    } else {
        Err(vec![problem(
            format!(
                "The approved spec has a section for practice `{}`, and {FILE} has no entry for it.",
                missing.join("`, `")
            ),
            "Restore practices.json as it was when the owner approved the plan, then call done.",
        )])
    }
}

/// The problems of the plan's practice records: none when there is nothing to check or all is
/// right. It runs at `plan`, `questions` and `plan-approval`, and before each step that reads
/// the plan.
pub(crate) fn problems(top: &Path, folder: &str, state_dir: &Path, need: Need) -> Vec<Problem> {
    let base = crate::signals::recorded_run_base(top, state_dir, None).unwrap_or(None);
    read(top, folder, state_dir, base.as_deref(), need)
        .err()
        .unwrap_or_default()
}

/// Check records and planned file coverage at the planning steps. The second list is kept
/// separate so missing records refuse the step before an owner question can be exposed.
pub(crate) fn plan_problems(
    top: &Path,
    folder: &str,
    state_dir: &Path,
) -> (Vec<Problem>, Vec<Problem>) {
    let base = crate::signals::recorded_run_base(top, state_dir, None).unwrap_or(None);
    let problems = read(top, folder, state_dir, base.as_deref(), Need::Whole)
        .err()
        .unwrap_or_default();
    let Ok(active) = active(top, state_dir, base.as_deref()) else {
        return (problems, Vec::new());
    };
    let dir = top.join(format!(".adlc/changes/{folder}"));
    let spec = std::fs::read_to_string(dir.join("spec.md"))
        .ok()
        .and_then(|text| adlc_ticket::spec::parse(&text).ok());
    // Even when a record or section is malformed, check the readable paths independently.
    // The record check above still refuses the malformed file or section.
    let entries = std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    let checked: Vec<Coverage> = active
        .into_iter()
        .map(|practice| {
            let records: Vec<&Value> = entries
                .as_ref()
                .and_then(|file| file.get("practices"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|entry| entry.get("id").and_then(Value::as_str) == Some(&practice.id))
                .filter_map(|entry| entry.get("records").and_then(Value::as_array))
                .flatten()
                .collect();
            let text = |record: &Value, key: &str| {
                record.get(key).and_then(Value::as_str).map(str::to_owned)
            };
            let paths = records
                .iter()
                .filter_map(|record| text(record, "path"))
                .collect();
            let fresh = records
                .iter()
                .filter(|record| {
                    matches!(
                        record.get("action").and_then(Value::as_str),
                        Some("create" | "update")
                    )
                })
                .map(|record| {
                    [text(record, "target"), text(record, "path")]
                        .into_iter()
                        .flatten()
                        .collect()
                })
                .collect();
            Coverage {
                practice,
                paths,
                fresh,
            }
        })
        .collect();
    let mut missing = spec
        .as_ref()
        .map(|spec| planned_file_problems(spec, &checked))
        .unwrap_or_default();
    if checked
        .iter()
        .any(|entry| !entry.practice.plan.require_new.is_empty())
    {
        let changed = changed_paths(top, state_dir, base.as_deref()).unwrap_or_else(|unread| {
            missing.push(unread);
            Changed {
                present: Vec::new(),
                deleted: Vec::new(),
            }
        });
        missing.extend(require_new_problems(spec.as_ref(), &changed, &checked));
    }
    (problems, missing)
}

struct Coverage {
    practice: Planned,
    paths: Vec<String>,
    /// The new proof: for each `create` and `update` record, its `target` and `path`. One record
    /// covers one file, so the two names are alternatives.
    fresh: Vec<Vec<String>>,
}

/// The files that the branch changes since the run base: those that still exist, and those that
/// the change deletes.
struct Changed {
    present: Vec<String>,
    deleted: Vec<String>,
}

/// The files that the branch changes since the run base. A run without a base has none. A diff
/// that cannot be read refuses the step: it never counts as no change.
fn changed_paths(top: &Path, state_dir: &Path, base: Option<&str>) -> Result<Changed, Problem> {
    let unread = |why: String| {
        problem(
            format!(
                "Practice rule `plan.requireNew` cannot read the files that the branch changes: {why}"
            ),
            "Check the repository and the run base, then call done again.",
        )
    };
    let mut changed = Changed {
        present: Vec::new(),
        deleted: Vec::new(),
    };
    let Some(base) = base else {
        return Ok(changed);
    };
    let mut diff = adlc_signals::read_diff(top, Some(base)).map_err(|e| unread(e.to_string()))?;
    crate::ignore_baseline::drop_exempt(top, state_dir, &mut diff)
        .map_err(|e| unread(e.message))?;
    for file in &diff.files {
        if file.status == adlc_signals::Status::Deleted {
            changed.deleted.push(file.path.clone());
        } else {
            changed.present.push(file.path.clone());
        }
    }
    Ok(changed)
}

/// The files that no assignment of one record to one file reaches: a record covers at most one
/// file, whichever of its names fits.
fn uncovered<'a>(files: &[&'a String], records: &[Vec<String>]) -> Vec<&'a String> {
    fn assign(
        file: &str,
        records: &[Vec<String>],
        owner: &mut [Option<String>],
        seen: &mut [bool],
    ) -> bool {
        for (index, names) in records.iter().enumerate() {
            if seen[index] || !names.iter().any(|name| name == file) {
                continue;
            }
            seen[index] = true;
            let free = match owner[index].clone() {
                Some(other) => assign(&other, records, owner, seen),
                None => true,
            };
            if free {
                owner[index] = Some(file.to_owned());
                return true;
            }
        }
        false
    }
    let mut owner = vec![None; records.len()];
    files
        .iter()
        .copied()
        .filter(|file| !assign(file, records, &mut owner, &mut vec![false; records.len()]))
        .collect()
}

/// A changed or planned file that a `plan.requireNew` entry lists needs new proof: a `create` or
/// `update` record, never a `reuse` or `delete` one. `per: path` asks a record for each file,
/// and `per: practice` one record for the practice. Only the paths and the records count, so no
/// judgment of a measurement can remove the need. A file that the change deletes needs none,
/// even when the spec names it.
fn require_new_problems(
    spec: Option<&adlc_ticket::spec::Spec>,
    changed: &Changed,
    checked: &[Coverage],
) -> Vec<Problem> {
    let mut paths: BTreeSet<String> = changed.present.iter().cloned().collect();
    if let Some(spec) = spec {
        paths.extend(planned_paths(spec, std::iter::empty()));
    }
    for path in &changed.deleted {
        paths.remove(path);
    }
    let mut problems = Vec::new();
    for entry in checked {
        let practice = &entry.practice;
        for (index, rule) in practice.plan.require_new.iter().enumerate() {
            let number = index + 1;
            let matching: Vec<&String> = paths
                .iter()
                .filter(|path| {
                    adlc_paths::glob::any_match(&practice.config_paths, path) && rule.matches(path)
                })
                .collect();
            let wording = format!(
                "plan.requireNew entry {number} (paths {}, per {})",
                globs(&rule.paths),
                rule.per.word()
            );
            match rule.per {
                RequirePer::Path => {
                    for path in uncovered(&matching, &entry.fresh) {
                        problems.push(problem(
                            format!(
                                "Practice `{}` needs a new or updated record for `{path}`: {wording} lists it, and {FILE} has no `create` or `update` record of its own with that target or path.",
                                practice.id
                            ),
                            "Add a `create` or `update` record for the file to practices.json and its practice section, then call done. Reusing old proof does not meet the rule.",
                        ));
                    }
                }
                RequirePer::Practice => {
                    if let Some(path) = matching.first().filter(|_| entry.fresh.is_empty()) {
                        problems.push(problem(
                            format!(
                                "Practice `{}` needs a new or updated record: {wording} lists `{path}`, and the practice has no `create` or `update` record.",
                                practice.id
                            ),
                            "Add a `create` or `update` record to practices.json and its practice section, then call done. Reusing old proof does not meet the rule.",
                        ));
                    }
                }
            }
        }
    }
    problems
}

/// Skip only a simple, explicit reference to one reused or unchanged file. More complex prose
/// may also plan a change, so its paths still need records.
fn unchanged_reference(line: &str) -> bool {
    let mut paths = 0;
    let mut words = Vec::new();
    for word in line.split_whitespace() {
        let bare = word.trim_matches([
            '-', '*', '+', '`', '\'', '"', '(', ')', '[', ']', '<', '>', ',', ';', '.', ':',
        ]);
        if bare.is_empty() {
            continue;
        }
        if adlc_ticket::spec::repository_path(bare).is_some_and(path_valid) {
            paths += 1;
        } else {
            words.push(bare.to_ascii_lowercase());
        }
    }
    let only_reference_words = words.iter().all(|word| {
        matches!(
            word.as_str(),
            "reuse"
                | "reuses"
                | "reused"
                | "reusing"
                | "existing"
                | "the"
                | "a"
                | "an"
                | "file"
                | "helper"
                | "without"
                | "no"
                | "changes"
                | "unchanged"
                | "keep"
                | "keeps"
                | "left"
                | "is"
                | "remains"
                | "remain"
        )
    });
    let explicit_reference = words.iter().any(|word| {
        matches!(
            word.as_str(),
            "reuse" | "reuses" | "reused" | "reusing" | "unchanged"
        )
    }) || words
        .windows(2)
        .any(|pair| matches!(pair[0].as_str(), "without" | "no") && pair[1] == "changes");
    paths == 1 && only_reference_words && explicit_reference
}

/// Appendix prose can name a planned file without a code span. Links and checks are references,
/// not change lists. A kept test, including a nested or wrapped `Unchanged:` entry, is not changed.
fn appendix_planned_paths(spec: &adlc_ticket::spec::Spec) -> Vec<String> {
    let mut paths = Vec::new();
    let changed: Vec<String> = spec
        .changed_files()
        .into_iter()
        .map(|(_, path)| path)
        .filter(|path| path_valid(path))
        .collect();
    let mut part = "";
    let mut unchanged_indent = None;
    let mut fence: Option<(char, usize)> = None;
    for line in spec
        .section(adlc_ticket::spec::Section::Appendix)
        .unwrap_or_default()
        .lines()
    {
        let trimmed = line.trim_start();
        if let Some(marker) = trimmed.chars().next().filter(|c| matches!(c, '`' | '~')) {
            let length = trimmed.chars().take_while(|c| *c == marker).count();
            if length >= 3 {
                match fence {
                    None => fence = Some((marker, length)),
                    Some((open, opening_length))
                        if marker == open
                            && length >= opening_length
                            && trimmed[length..].trim().is_empty() =>
                    {
                        fence = None;
                    }
                    _ => {}
                }
                continue;
            }
        }
        if fence.is_some() {
            continue;
        }
        if let Some(heading) = trimmed.strip_prefix("### ") {
            part = heading;
            unchanged_indent = None;
            continue;
        }
        if !matches!(part, "Changes" | "Implementation choices" | "Test plan") {
            continue;
        }
        let indent = line.len() - trimmed.len();
        let item = ["- ", "* ", "+ "]
            .iter()
            .find_map(|marker| trimmed.strip_prefix(marker));
        let body = item.unwrap_or(trimmed);
        if body.starts_with("Unchanged:") {
            unchanged_indent = Some(indent);
            continue;
        }
        if let Some(start) = unchanged_indent {
            if trimmed.is_empty() {
                unchanged_indent = None;
                continue;
            }
            if indent <= start && (item.is_some() || trimmed.starts_with("Test:")) {
                unchanged_indent = None;
            } else {
                continue;
            }
        }
        if unchanged_reference(line) {
            continue;
        }
        if part == "Changes" {
            paths.extend(
                changed
                    .iter()
                    .filter(|path| line.contains(path.as_str()))
                    .cloned(),
            );
        }
        for word in line.split_whitespace() {
            let word = word.trim_start_matches(['`', '\'', '"', '(', '[', '<']);
            let word = word.trim_end_matches(['`', '\'', '"', ')', ']', '>', ',', ';', '.', ':']);
            if let Some(path) = adlc_ticket::spec::repository_path(word)
                && path_valid(path)
            {
                paths.push(path.to_owned());
            }
        }
    }
    paths
}

/// The files that the spec plans to change, and `records`, the paths of the practice records.
/// References in checks, links and `Unchanged:` entries do not say that a file will change.
fn planned_paths(
    spec: &adlc_ticket::spec::Spec,
    records: impl IntoIterator<Item = String>,
) -> BTreeSet<String> {
    let mut paths: BTreeSet<String> = appendix_planned_paths(spec).into_iter().collect();
    let named = spec
        .changed_test_paths()
        .into_iter()
        .chain(spec.test_plan_paths().into_iter().map(|(_, path)| path));
    paths.extend(named.map(|path| path.strip_prefix("./").unwrap_or(path).to_owned()));
    // Outside-state tests must be added or changed at test-first.
    if let Some(section) = spec.section(adlc_ticket::spec::Section::OutsideStates) {
        paths.extend(section.lines().filter_map(|line| {
            let (_, path) = line.trim_end().rsplit_once(". Test: `")?;
            let path = path.strip_suffix('`')?;
            Some(path.strip_prefix("./").unwrap_or(path).to_owned())
        }));
    }
    // A record is itself a planned file, including for another practice with overlapping globs.
    paths.extend(records);
    paths
}

/// The files that the approved plan of the run plans to change: the same list that the record
/// check at the planning steps uses. `None` when the run has no readable spec, such as a run on
/// the `minimal` path.
pub(crate) fn planned_files(top: &Path, folder: &str) -> Option<BTreeSet<String>> {
    let dir = top.join(format!(".adlc/changes/{folder}"));
    let spec = std::fs::read_to_string(dir.join("spec.md"))
        .ok()
        .and_then(|text| adlc_ticket::spec::parse(&text).ok())?;
    let records: Vec<String> = std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|file| file.get("practices").cloned())
        .and_then(|list| list.as_array().cloned())
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("records").and_then(Value::as_array).cloned())
        .flatten()
        .filter_map(|record| {
            record
                .get("path")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    Some(planned_paths(&spec, records))
}

/// Files that the spec plans to change need a record for each active practice that owns them.
/// References in checks, links and `Unchanged:` entries do not say that a file will change.
fn planned_file_problems(spec: &adlc_ticket::spec::Spec, checked: &[Coverage]) -> Vec<Problem> {
    let paths = planned_paths(
        spec,
        checked.iter().flat_map(|entry| entry.paths.iter().cloned()),
    );
    let mut problems = Vec::new();
    for entry in checked {
        let Some(files) = &entry.practice.files else {
            continue;
        };
        for path in &paths {
            if adlc_paths::glob::any_match(&files.paths, path)
                && !adlc_paths::glob::any_match(&files.registries, path)
                && !entry.paths.contains(path)
            {
                problems.push(Problem {
                    file: "spec.md",
                    line: None,
                    message: format!(
                        "The plan names `{path}`, but practice `{}` has no record with that path.",
                        entry.practice.id
                    ),
                    next: "Add a record for the file to practices.json and its practice section, then call done.".into(),
                });
            }
        }
    }
    problems
}

pub(crate) use adlc_packs::practice_plan::targets;

/// The file in the state folder that tells the planner how to write the records.
const BRIEF_FILE: &str = "practices-brief.md";

fn globs(list: &[String]) -> String {
    list.iter()
        .map(|glob| format!("`{glob}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The text that the planner reads for the practices of the run that have a `plan` section: the
/// heading, the actions, the rules of the records and their rendering. The pack's own planner
/// guidance reaches the planner in the team rules file.
fn brief_text(active: &[Planned], outcomes_hint: bool, retroactive: bool) -> String {
    let mut text = String::from(
        "# Practice records\n\nThe practices below apply to this run. For each one, write its records in `practices.json` next to `spec.md`. Then write its section in `spec.md`: after the last built-in section and before the `---` line, in the order of this list. The section is exactly the rendering of the records, and nothing else. The core refuses a plan that differs from its records by one character.\n\n",
    );
    if retroactive {
        text.push_str(
            "Use `create` for proof the practice needs and the commits lack; `reuse` only for proof that exists.\n\n",
        );
    }
    text.push_str(
        "`practices.json`: `{\"schema\":\"adlc.practices/1\",\"practices\":[{\"id\":\"<pack>/<practice>\",\"records\":[{\"id\":\"E1\",\"outcome\":1,\"action\":\"<action>\",\"target\":\"<target>\",\"path\":\"<file>\",\"expect\":\"<text>\",\"reason\":\"<text>\"}]}]}`. Each record has `id`, `outcome` and `action`. Add `path`, `expect` and `reason` where the practice asks for them. A `create`, `update` or `delete` record with a valid `path` may omit `target` when the file has no inventory target. All other records need `target`, including `reuse`. Omit the key rather than writing an empty or null value.\n\n",
    );
    text.push_str(
        "- `id`: 1 to 16 characters of A-Z, a-z, 0-9 and -, unique in the practice.\n- `outcome`: the number of the `## Done when` outcome that the record serves.\n- `target`: a name that the repository's measurement command understands. No space, backtick or `|`. Each present target is unique. A path-only record does not name an inventory item or add a measurement target.\n- `expect`: one or two sentences that a reader who is not an expert can follow. At most 300 characters, one line, no `Reason:`.\n- `reason`: why, at most 300 characters.\n- A practice has 1 to 64 records and at most 1500 words in `expect` and `reason`.\n\n",
    );
    for practice in active {
        text.push_str(&format!(
            "## `{}`: section `## {}`\n\n- Actions: {}.\n",
            practice.id,
            practice.plan.heading,
            practice.plan.actions.join(", ")
        ));
        if !practice.plan.reason_for.is_empty() {
            text.push_str(&format!(
                "- A record needs a `reason` for: {}.\n",
                practice.plan.reason_for.join(", ")
            ));
        }
        for rule in &practice.plan.require_new {
            let excluded = if rule.exclude.is_empty() {
                String::new()
            } else {
                format!(", except {}", globs(&rule.exclude))
            };
            let needs = match rule.per {
                RequirePer::Path => {
                    "needs its own `create` or `update` record, with the file as `target` or `path`"
                }
                RequirePer::Practice => "needs at least one `create` or `update` record",
            };
            text.push_str(&format!(
                "- New proof is required: a changed or planned file under {}{excluded} {needs}. A `reuse` record does not count, and a deleted file needs none.\n",
                globs(&rule.paths)
            ));
        }
        text.push_str(
            "- `create` and `update` need `expect`. `reuse` and `delete` have no `expect`.\n",
        );
        match &practice.files {
            Some(files) => {
                text.push_str(&format!(
                    "- `create`, `update` and `delete` need a `path` that matches {}. Other actions have no `path`.\n",
                    globs(&files.paths)
                ));
                let registries = if files.registries.is_empty() {
                    "This practice has no registry globs.".to_owned()
                } else {
                    format!(
                        "Files matching {} are registries and need no record.",
                        globs(&files.registries)
                    )
                };
                text.push_str(&format!(
                    "- Each file that the spec plans to change under these path globs needs a record with that `path`. {registries}\n"
                ));
            }
            None => text.push_str("- A record has no `path`.\n"),
        }
        let sample = Record {
            id: "E1".into(),
            outcome: 1,
            action: practice.plan.actions[0].clone(),
            target: "<target>".into(),
            path: practice.files.as_ref().map(|_| "<path>".to_owned()),
            expect: Some("<text>".into()),
            reason: None,
        };
        text.push_str(&format!(
            "\nThe section is a table like this, with one row for each record, in the order of the file. Write `|` as `\\|` and `\\` as `\\\\` in the last cell:\n\n{}\n",
            render(practice, &[sample])
        ));
    }
    if outcomes_hint {
        text.push_str("An outcome with the check `measure: <pack>/<practice>` needs at least one record of that practice with that outcome.\n");
    }
    text
}

/// The planner brief line for the practices of the run that have a `plan` section. It writes
/// the file that the line names. `None` when the run has none.
pub(crate) fn brief_line(top: &Path, state_dir: &Path) -> Option<String> {
    let base = crate::signals::recorded_run_base(top, state_dir, None).unwrap_or(None);
    let active = active(top, state_dir, base.as_deref()).ok()?;
    if active.is_empty() {
        return None;
    }
    let retroactive = crate::signals::load(state_dir)
        .ok()
        .flatten()
        .is_some_and(|run| run.signals.contains(adlc_signals::SignalId::Retroactive));
    let path = state_dir.join(BRIEF_FILE);
    std::fs::write(&path, brief_text(&active, true, retroactive)).ok()?;
    Some(format!(
        "Practice records are due: read `{}` and write practices.json and the practice sections of spec.md as it says.",
        crate::path_text::run_path(&path).display()
    ))
}

/// The approval notice that names, for each practice with a `plan` section that the run has, the
/// signal's own reason: the paths or lines that raised it. It is not covered by the approval.
pub(crate) fn raised_by_notice(repo: &crate::git::Repo, st: &crate::state::RunState) -> String {
    let dir = crate::state::run_dir(&repo.common_dir, &st.run);
    let base =
        crate::signals::recorded_run_base(&repo.top, &dir, st.signal_base.as_ref()).unwrap_or(None);
    let Ok(active) = active(&repo.top, &dir, base.as_deref()) else {
        return String::new();
    };
    let Ok(Some(run)) = crate::signals::load(&dir) else {
        return String::new();
    };
    let lines: Vec<String> = active
        .iter()
        .filter_map(|practice| {
            let signal = run
                .signals
                .practices()
                .find(|signal| signal.id == practice.signal)?;
            Some(format!(
                "- `## {}`: {}",
                practice.plan.heading,
                signal.reason.trim()
            ))
        })
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    format!("\n\n#### Raised by\n{}", lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::collections::BTreeMap;

    /// The practice of a vector, as a pack at the run base declares it.
    fn planned_from(practice: &Value) -> Planned {
        let mut item = json!({"id": "proof", "when": {"paths": ["src/**"]}});
        for key in ["files", "plan"] {
            if let Some(value) = practice.get(key) {
                item[key] = value.clone();
            }
        }
        let manifest = json!({
            "schema": "adlc.external-pack/2", "id": "sample", "version": "0.1.0",
            "prose": {"planner": "planner.md"}, "practices": [item]
        });
        let files = BTreeMap::from([
            ("pack.json".to_owned(), manifest.to_string().into_bytes()),
            (
                "planner.md".to_owned(),
                b"# Sample\n\n## Notes\n\nA pack.\n".to_vec(),
            ),
        ]);
        let config = adlc_packs::external::ExternalRef {
            id: "sample".into(),
            path: "tools/sample-pack".into(),
            paths: vec!["**".into()],
            required: false,
        };
        let pack = adlc_packs::external::validate(&config, &files).unwrap();
        let item = &pack.practices[0];
        Planned {
            signal: item.signal_id(&pack.id),
            id: "sample/proof".into(),
            plan: item.plan.clone().unwrap(),
            files: item.files.clone(),
            config_paths: config.paths.clone(),
        }
    }

    #[test]
    fn practice_vectors_pass() {
        const FILE: &str = "planning/practices.jsonl";
        let cases = adlc_conformance::vectors::load(FILE).unwrap();
        assert!(!cases.is_empty(), "add vectors to {FILE}");
        let mut failures = Vec::new();
        for case in &cases {
            adlc_conformance::schema::check_vector(FILE, &case.value)
                .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
            let v = &case.value;
            let mut practice = planned_from(&v["practice"]);
            if let Some(globs) = v["configPaths"].as_array() {
                practice.config_paths = globs
                    .iter()
                    .filter_map(|glob| glob.as_str().map(str::to_owned))
                    .collect();
            }
            let bytes = match v["text"].as_str() {
                Some(text) => text.as_bytes().to_vec(),
                None => v["records"].to_string().into_bytes(),
            };
            let outcomes = v["outcomes"].as_u64().unwrap() as usize;
            let mut problems: Vec<Problem> = Vec::new();
            let mut section = None;
            match parse(&bytes, std::slice::from_ref(&practice), outcomes) {
                Ok(entries) => {
                    let records = &entries[0].records;
                    section = Some(render(&practice, records));
                    if let Some(text) = v["specSection"].as_str() {
                        problems.extend(section_problem(&practice, records, Some((1, text)), true));
                    }
                    let spec = v["spec"].as_str().map(|text| {
                        adlc_ticket::spec::parse(text)
                            .unwrap_or_else(|errors| panic!("{}: {errors:?}", case.at()))
                    });
                    let covered = [Coverage {
                        practice: practice.clone(),
                        paths: records
                            .iter()
                            .filter_map(|record| record.path.clone())
                            .collect(),
                        fresh: records
                            .iter()
                            .filter(|record| matches!(record.action.as_str(), "create" | "update"))
                            .map(|record| {
                                [Some(record.target.clone()), record.path.clone()]
                                    .into_iter()
                                    .flatten()
                                    .filter(|name| !name.is_empty())
                                    .collect()
                            })
                            .collect(),
                    }];
                    if let Some(spec) = &spec {
                        problems.extend(planned_file_problems(spec, &covered));
                    }
                    let list = |key: &str| -> Vec<String> {
                        v[key]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|path| path.as_str().map(str::to_owned))
                            .collect()
                    };
                    let changed = Changed {
                        present: list("changed"),
                        deleted: list("deleted"),
                    };
                    problems.extend(require_new_problems(spec.as_ref(), &changed, &covered));
                }
                Err(found) => problems = found,
            }
            if let Some(wanted) = v["expect"]["problems"].as_array() {
                let got: Vec<&str> = problems.iter().map(|p| p.message.as_str()).collect();
                let fits = got.len() == wanted.len()
                    && got
                        .iter()
                        .zip(wanted)
                        .all(|(got, part)| got.contains(part.as_str().unwrap()));
                if !fits {
                    failures.push(format!("{}: problems {got:?}", case.at()));
                }
            } else if problems.is_empty() {
                if section.as_deref() != v["expect"]["section"].as_str() {
                    failures.push(format!("{}: section {section:?}", case.at()));
                }
            } else {
                failures.push(format!("{}: refused with {problems:?}", case.at()));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));

        // A record in one practice is also a planned file for overlapping practices.
        let first = planned_from(&json!({
            "files": {"paths": ["evals/**"]},
            "plan": {"heading": "Evidence", "actions": ["create"]}
        }));
        let mut second = first.clone();
        second.id = "sample/other".into();
        let spec = adlc_ticket::spec::parse(include_str!(
            "../../adlc-ticket/tests/fixtures/specs/listed.md"
        ))
        .unwrap();
        for (name, first_path, second_path, registry, expected) in [
            (
                "both cover the file",
                "evals/a.txt",
                "evals/a.txt",
                None,
                vec![],
            ),
            (
                "each misses the other's file",
                "evals/a.txt",
                "evals/b.txt",
                None,
                vec![
                    "`evals/b.txt`, but practice `sample/proof`",
                    "`evals/a.txt`, but practice `sample/other`",
                ],
            ),
            (
                "a registry is free for one practice",
                "evals/a.txt",
                "evals/b.txt",
                Some("evals/a.txt"),
                vec!["`evals/b.txt`, but practice `sample/proof`"],
            ),
        ] {
            second.files.as_mut().unwrap().registries =
                registry.into_iter().map(str::to_owned).collect();
            let checked = [
                Coverage {
                    practice: first.clone(),
                    paths: vec![first_path.into()],
                    fresh: Vec::new(),
                },
                Coverage {
                    practice: second.clone(),
                    paths: vec![second_path.into()],
                    fresh: Vec::new(),
                },
            ];
            let found = planned_file_problems(&spec, &checked);
            assert_eq!(found.len(), expected.len(), "{name}: {found:?}");
            for (problem, part) in found.iter().zip(expected) {
                assert!(problem.message.contains(part), "{name}: {problem:?}");
            }
        }
    }

    #[test]
    fn a_measure_check_needs_a_record_for_its_outcome_when_the_practice_has_records() {
        let check = |number, target: &str| {
            let (pack, practice) = target.split_once('/').unwrap();
            adlc_ticket::spec::MeasureCheck {
                number,
                line: 10 + number,
                pack: pack.into(),
                practice: practice.into(),
            }
        };
        let record = |outcome| Record {
            id: "R1".into(),
            outcome,
            action: "reuse".into(),
            target: "scenario:a".into(),
            path: None,
            expect: None,
            reason: None,
        };
        let entries = vec![Entry {
            practice: "sample/proof".into(),
            records: vec![record(1)],
        }];
        // (name, the checks, the outcomes that the problems name)
        let rows: Vec<(&str, Vec<_>, Vec<usize>)> = vec![
            (
                "a record names the outcome",
                vec![check(1, "sample/proof")],
                vec![],
            ),
            (
                "no record names the outcome",
                vec![check(2, "sample/proof")],
                vec![2],
            ),
            (
                "a practice with no entry has no records to name it",
                vec![check(2, "sample/other")],
                vec![],
            ),
            (
                "two checks, one with a record",
                vec![check(1, "sample/proof"), check(3, "sample/proof")],
                vec![3],
            ),
        ];
        for (name, checks, outcomes) in rows {
            let found = measure_check_problems(&checks, &entries);
            let named: Vec<usize> = found
                .iter()
                .map(|p| {
                    let text = p.message.strip_prefix("Outcome ").unwrap();
                    text.split_whitespace().next().unwrap().parse().unwrap()
                })
                .collect();
            assert_eq!(named, outcomes, "{name}");
        }
    }

    #[test]
    fn the_size_limits_of_the_records_hold() {
        let practice =
            planned_from(&json!({"plan": {"heading": "Evidence", "actions": ["create"]}}));
        let record = |n: usize, words: usize| {
            json!({"id": format!("E{n}"), "outcome": 1, "action": "create",
                   "target": format!("t{n}"), "expect": vec!["a"; words].join(" ")})
        };
        let file = |records: Vec<Value>| {
            json!({"schema": SCHEMA, "practices": [{"id": "sample/proof", "records": records}]})
                .to_string()
                .into_bytes()
        };
        // (name, the records, whether the file is valid)
        let rows = [
            (
                "64 records",
                (1..=64).map(|n| record(n, 1)).collect::<Vec<_>>(),
                true,
            ),
            (
                "65 records",
                (1..=65).map(|n| record(n, 1)).collect::<Vec<_>>(),
                false,
            ),
            (
                "1500 words",
                (1..=10).map(|n| record(n, 150)).collect::<Vec<_>>(),
                true,
            ),
            (
                "1501 words",
                {
                    let mut all: Vec<Value> = (1..=10).map(|n| record(n, 150)).collect();
                    all[9] = record(10, 151);
                    all
                },
                false,
            ),
        ];
        for (name, records, valid) in rows {
            let result = parse(&file(records), std::slice::from_ref(&practice), 1);
            assert_eq!(result.is_ok(), valid, "{name}: {result:?}");
        }
    }
}
