//! Practices of the base pack at the gate (contract §10, "Practices at the gate").
//!
//! The gate reads the packs of the pull request's base, runs no command and calls no model. For
//! each practice that applies it checks that a signed measurement covers the certified commit,
//! computes that measurement's verdict again from its stored result files with the thresholds
//! of the base pack, and renders the plan records again at the certified commit.
use crate::{checks, git, report::quoted};
use adlc_evidence::{Statement, StepResult};
use adlc_packs::external::{Gate, Loaded, Practice};
use adlc_packs::measure_check::{self, Facts};
use adlc_packs::practice_plan::{self, Record};
use adlc_signals::practice;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The most bytes of a result file that the gate reads, as the core limits a result file.
const MAX_RESULT: usize = adlc_evidence::measure::MAX_RESULT_BYTES;
/// The most bytes of the record of a measurement.
const MAX_RECORD: usize = 4 * 1024 * 1024;
/// The longest detail of one finding.
const DETAIL: usize = 400;

/// What the gate found about the measurement of one practice that applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Coverage {
    /// A passing measurement of the certified tree holds up.
    Covered,
    /// The chain has no `measure` statement for the practice.
    NoStatement,
    /// The latest statement of the practice does not pass.
    NotPassed,
    /// The latest statement passes, and it is not of the certified tree.
    OlderTree,
    /// The evidence ref, or something in it, cannot be read.
    Unreadable(String),
    /// The statement does not hold up against the base pack and the records.
    Integrity(String),
}

/// What the gate does with one practice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Nothing,
    /// A line in the comment. The gate does not fail.
    Notice,
    /// A finding: it fails in `enforce` and warns in `warn`.
    Finding,
}

/// The rule of `measure.gate` (contract §10, "Practices at the gate"). An integrity problem is a
/// finding in both modes. A measurement that is not there or not current is a notice under
/// `advisory` and a finding under `require`.
pub fn judge(gate: Gate, applies: bool, coverage: &Coverage) -> Action {
    if !applies {
        return Action::Nothing;
    }
    match (coverage, gate) {
        (Coverage::Covered, _) => Action::Nothing,
        (Coverage::Integrity(_), _) => Action::Finding,
        (_, Gate::Advisory) => Action::Notice,
        (_, Gate::Require) => Action::Finding,
    }
}

/// The practices of the base pack that have a `measure` section or a `plan` section.
struct Declared<'a> {
    pack: &'a str,
    practice: &'a Practice,
    signal: String,
}

fn record_name(declared: &Declared) -> String {
    format!("measure/{}/{}", declared.pack, declared.practice.id)
}

fn text_of(top: &std::path::Path, commit: &str, path: &str) -> Option<String> {
    git::file(top, commit, path)
        .ok()
        .flatten()
        .and_then(|bytes| String::from_utf8(bytes).ok())
}

/// Checks every practice of the base pack. A finding goes to `findings`. The lines that
/// `advisory` gives are returned for the comment.
pub(crate) fn check(
    reader: &dyn git::GitRead,
    view: &git::View,
    run: &str,
    folder: &str,
    diff: &adlc_signals::Diff,
    statements: &[Statement],
    findings: &mut Vec<String>,
) -> Vec<String> {
    let top = view.path.as_path();
    let Ok(Ok(choice)) = adlc_packs::base_packs::base_choice(top, &view.base) else {
        // The proof globs and the records need a readable base pack. The other checks of the
        // gate do not depend on it.
        return Vec::new();
    };
    let declared: Vec<Declared> = choice
        .external
        .iter()
        .filter_map(|external| match &external.state {
            Loaded::Active(pack) => Some(pack),
            _ => None,
        })
        .flat_map(|pack| {
            pack.practices.iter().map(|practice| Declared {
                pack: &pack.id,
                practice,
                signal: practice.signal_id(&pack.id),
            })
        })
        .collect();
    if declared.is_empty() {
        return Vec::new();
    }
    let Some(certificate) = statements
        .iter()
        .rev()
        .find(|statement| statement.predicate.step == "certificate")
    else {
        return Vec::new();
    };
    let Some(certified) = certificate.subject.first() else {
        return Vec::new();
    };
    let mut notices = Vec::new();

    // The commit whose run folder the gate reads: the certified commit when this clone has it
    // and the head holds it, else the head.
    let commit = git::resolve(top, &certified.digest.git_commit)
        .ok()
        .filter(|commit| git::is_ancestor(top, commit, &view.head).unwrap_or(false))
        .unwrap_or_else(|| view.head.clone());
    let records = records_check(top, &commit, folder, &declared, findings);

    // A practice applies when the certificate records its signal, or when the diff matches
    // its `when.paths` or `when.changedLines`.
    let rules = adlc_packs::practice_rules::rules_of(&choice.external, str::to_owned);
    let mut applying: BTreeSet<String> = certificate
        .predicate
        .signals
        .iter()
        .filter(|id| rules.iter().any(|rule| rule.id == **id))
        .cloned()
        .collect();
    applying.extend(
        practice::at_diff(&rules, diff)
            .raised
            .into_iter()
            .map(|signal| signal.id),
    );

    let start = adlc_evidence::after_base_move(
        statements
            .iter()
            .map(|statement| statement.predicate.step.as_str()),
    );
    for item in &declared {
        let Some(measure) = &item.practice.measure else {
            continue;
        };
        let applies = applying.contains(&item.signal);
        if !applies {
            continue;
        }
        let name = record_name(item);
        let latest = statements[start..].iter().rev().find(|statement| {
            statement.predicate.step == "measure"
                && statement
                    .predicate
                    .evidence
                    .iter()
                    .any(|entry| entry.name == name)
        });
        let coverage = match latest {
            None => Coverage::NoStatement,
            // A statement that does not pass also has to hold up: evidence that does not match
            // its signed digests is wrong whatever the verdict says.
            Some(statement) if statement.predicate.result != StepResult::Pass => {
                match covering(
                    reader,
                    top,
                    run,
                    statement,
                    item,
                    records.get(&item.practice_id()),
                ) {
                    Coverage::Covered => Coverage::NotPassed,
                    other => other,
                }
            }
            Some(statement) => match measured_tree_stands(
                top,
                statement
                    .subject
                    .first()
                    .map(|s| s.digest.git_tree.as_str()),
                &certified.digest.git_tree,
                folder,
            ) {
                Ok(false) => Coverage::OlderTree,
                Err(why) => Coverage::Unreadable(why),
                Ok(true) => covering(
                    reader,
                    top,
                    run,
                    statement,
                    item,
                    records.get(&item.practice_id()),
                ),
            },
        };
        let label = format!("{}/{}", item.pack, item.practice.id);
        let action = judge(measure.gate, applies, &coverage);
        let line = match (&coverage, &action) {
            (_, Action::Nothing) => continue,
            (Coverage::Integrity(why), _) => format!(
                "Practice `{label}`: the signed measurement does not hold up: {}",
                quoted(why, DETAIL)
            ),
            (other, _) => {
                let reason = match other {
                    Coverage::NoStatement => "the chain has no `measure` statement for it".to_owned(),
                    Coverage::NotPassed => "its latest `measure` statement does not pass".to_owned(),
                    Coverage::OlderTree => {
                        "its latest passing `measure` statement is of an older tree than the certified commit"
                            .to_owned()
                    }
                    Coverage::Unreadable(why) => {
                        format!("the measurement cannot be read from the evidence ref: {}", quoted(why, DETAIL))
                    }
                    Coverage::Covered | Coverage::Integrity(_) => String::new(),
                };
                if action == Action::Finding {
                    format!(
                        "Practice `{label}` applies to this pull request, and no passing measurement covers the certified commit: {reason}. Its `measure.gate` is `require`; run the `measure` step with a current adlc-next on the final tree, then publish the chain."
                    )
                } else {
                    format!(
                        "Practice `{label}` applies to this pull request, and no passing measurement covers the certified commit: {reason}. Its `measure.gate` is `advisory`, so the gate does not fail."
                    )
                }
            }
        };
        match action {
            Action::Finding => findings.push(line),
            Action::Notice => notices.push(line),
            Action::Nothing => {}
        }
    }
    notices
}

/// Whether a measurement of `measured` still stands for the `certified` tree. The core writes
/// the run record after the last measurement, so the certified tree may differ from the
/// measured one in the run's own folder, and in nothing else (contract §10, "Practices at the
/// gate").
fn measured_tree_stands(
    top: &std::path::Path,
    measured: Option<&str>,
    certified: &str,
    folder: &str,
) -> Result<bool, String> {
    let Some(measured) = measured else {
        return Ok(false);
    };
    if measured == certified {
        return Ok(true);
    }
    let own = format!(".adlc/changes/{folder}/");
    let changed =
        adlc_packs::measure_run::changed_between(top, measured, certified).map_err(|error| {
            format!(
                "cannot compare the measured tree with the certified tree: {}",
                error.message
            )
        })?;
    Ok(changed.iter().all(|path| path.starts_with(&own)))
}

impl Declared<'_> {
    fn practice_id(&self) -> String {
        format!("{}/{}", self.pack, self.practice.id)
    }
}

/// The records of the planned practices at `commit`, after the check that each one renders to
/// the section of `spec.md` there. A problem is a finding, in both modes. The result holds the
/// entries that rendered.
fn records_check(
    top: &std::path::Path,
    commit: &str,
    folder: &str,
    declared: &[Declared],
    findings: &mut Vec<String>,
) -> BTreeMap<String, Vec<Record>> {
    let mut good = BTreeMap::new();
    let planned: Vec<&Declared> = declared
        .iter()
        .filter(|item| item.practice.plan.is_some())
        .collect();
    if planned.is_empty() {
        return good;
    }
    let file = format!(".adlc/changes/{folder}/practices.json");
    let spec_file = format!(".adlc/changes/{folder}/spec.md");
    let spec =
        text_of(top, commit, &spec_file).and_then(|text| adlc_ticket::spec::parse(&text).ok());
    let section = |item: &Declared| {
        let heading = &item.practice.plan.as_ref()?.heading;
        spec.as_ref()?
            .practice_sections()
            .iter()
            .find(|section| section.heading.eq_ignore_ascii_case(heading))
            .map(|section| section.body.clone())
    };
    let bytes = git::file(top, commit, &file).ok().flatten();
    if bytes.is_none() && planned.iter().all(|item| section(item).is_none()) {
        return good;
    }
    let entries = match &bytes {
        None => Vec::new(),
        Some(bytes) => match practice_plan::read(bytes) {
            Ok(entries) => entries,
            Err(why) => {
                findings.push(format!(
                    "The practice records {} at the certified commit cannot be read: {why}. Restore the file as the owner approved it, then publish the chain again.",
                    quoted(&file, 200)
                ));
                return good;
            }
        },
    };
    for (id, _) in &entries {
        if !planned.iter().any(|item| item.practice_id() == *id) {
            findings.push(format!(
                "The practice records name {}, and the base pack has no practice of that name with a `plan` section.",
                quoted(id, 80)
            ));
        }
    }
    for item in planned {
        let id = item.practice_id();
        let entry = entries.iter().find(|(name, _)| *name == id);
        let heading = item
            .practice
            .plan
            .as_ref()
            .map_or("", |plan| plan.heading.as_str());
        match (entry, section(item)) {
            (None, None) => {}
            (Some(_), None) => findings.push(format!(
                "Practice `{id}` has records in `practices.json`, and `spec.md` at the certified commit has no section `## {heading}`. Restore the section the owner approved."
            )),
            (None, Some(_)) => findings.push(format!(
                "`spec.md` at the certified commit has the section `## {heading}`, and `practices.json` has no records for practice `{id}`. Restore the records the owner approved."
            )),
            (Some((_, records)), Some(body)) => {
                let expected = practice_plan::render(item.practice.files.is_some(), records);
                if adlc_ticket::approval::canonical(&body) == adlc_ticket::approval::canonical(&expected) {
                    good.insert(id, records.clone());
                } else {
                    findings.push(format!(
                        "The records of practice `{id}` in `practices.json` do not render to the section `## {heading}` of `spec.md` at the certified commit. The owner approved the section; restore the records to match it."
                    ));
                }
            }
        }
    }
    good
}

fn blob(
    reader: &dyn git::GitRead,
    top: &std::path::Path,
    run: &str,
    statement: &Statement,
    name: &str,
    max: usize,
) -> Result<Vec<u8>, Coverage> {
    checks::evidence_blob_up_to(reader, top, run, statement, name, max).map_err(|problem| {
        match problem {
            checks::BlobProblem::Unreadable => Coverage::Unreadable(format!("`{name}` is missing")),
            checks::BlobProblem::Mismatch => Coverage::Integrity(format!(
                "`{name}` does not match its digest in the statement"
            )),
        }
    })
}

/// The check of the statement that passes for the certified tree.
fn covering(
    reader: &dyn git::GitRead,
    top: &std::path::Path,
    run: &str,
    statement: &Statement,
    item: &Declared,
    records: Option<&Vec<Record>>,
) -> Coverage {
    match recheck(reader, top, run, statement, item, records) {
        Ok(()) => Coverage::Covered,
        Err(coverage) => coverage,
    }
}

fn recheck(
    reader: &dyn git::GitRead,
    top: &std::path::Path,
    run: &str,
    statement: &Statement,
    item: &Declared,
    records: Option<&Vec<Record>>,
) -> Result<(), Coverage> {
    let Some(measure) = &item.practice.measure else {
        return Ok(());
    };
    let integrity = |why: String| Coverage::Integrity(why);
    let bytes = blob(reader, top, run, statement, &record_name(item), MAX_RECORD)?;
    let record: Value =
        serde_json::from_slice(&bytes).map_err(|_| integrity("the record is not JSON".into()))?;
    let tree = &statement.subject[0].digest.git_tree;
    if record["schema"] != "adlc.measure/1"
        || record["pack"] != item.pack
        || record["practice"] != item.practice.id.as_str()
        || record["tree"].as_str() != Some(tree.as_str())
    {
        return Err(integrity(
            "the record is not of this practice and of the statement's tree".into(),
        ));
    }
    // The records that the owner approved are the ones that the measurement used.
    let (added, extra) = match (&item.practice.plan, records) {
        (None, _) => Default::default(),
        (Some(_), None) => {
            return Err(integrity(
                "the practice has no approved records at the certified commit".into(),
            ));
        }
        (Some(_), Some(records)) => {
            let text = practice_plan::canonical_text(item.practice.files.is_some(), records);
            let digest = adlc_evidence::sha256(text.as_bytes());
            let name = format!("practice-records/{}/{}", item.pack, item.practice.id);
            let stored = statement
                .predicate
                .evidence
                .iter()
                .find(|entry| entry.name == name)
                .map(|entry| entry.digest.as_str());
            if stored != Some(digest.as_str())
                || record["recordsDigest"].as_str() != Some(digest.as_str())
            {
                return Err(integrity(
                    "the records that the measurement used are not the records that render to the approved section"
                        .into(),
                ));
            }
            practice_plan::targets(records)
        }
    };
    let (Some(base), Some(tree)) = (record["base"].as_str(), record["tree"].as_str()) else {
        return Err(integrity("the record names no base or tree".into()));
    };
    if !adlc_evidence::object_id(base) || !adlc_evidence::object_id(tree) {
        return Err(integrity(
            "the record names a base or a tree that is not an object id".into(),
        ));
    }
    let changed = adlc_packs::measure_run::changes_between(top, base, tree).map_err(|error| {
        Coverage::Unreadable(format!(
            "cannot compare the record's base and tree: {}",
            error.message
        ))
    })?;
    let mut results = BTreeMap::new();
    for entry in record["results"].as_array().into_iter().flatten() {
        let (Some(side), Some(trial), Some(digest)) = (
            entry["side"]
                .as_str()
                .filter(|side| matches!(*side, "base" | "head")),
            entry["trial"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok()),
            entry["digest"].as_str(),
        ) else {
            return Err(integrity(
                "a result entry of the record is not valid".into(),
            ));
        };
        let name = format!("measure-result-{side}-{trial}");
        let listed = statement
            .predicate
            .evidence
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| entry.digest.as_str());
        if listed != Some(digest) {
            return Err(integrity(format!(
                "`{name}` is not in the statement with the digest that the record names"
            )));
        }
        let bytes = blob(reader, top, run, statement, &name, MAX_RESULT)?;
        results.insert((side.to_owned(), trial), bytes);
    }
    measure_check::check(&Facts {
        measure,
        record: &record,
        changed: &changed,
        added: &added,
        extra: &extra,
        results: &results,
    })
    .map_err(integrity)
}
