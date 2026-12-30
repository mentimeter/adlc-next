use crate::{
    git::{self, error},
    policy::BasePolicy,
};
use adlc_evidence::{Error, HostVerifier, Secret, Signer, Statement, StepResult, Verify};
use adlc_pack_model::config::MutationMode;
use adlc_signals::{Signal, SignalId, SignalSet, Source, Status};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

// Contract 9.2 records these checks, not every workflow instruction in section 6.
const CHECKED_STEPS: &[&str] = &[
    "plan-approval",
    "test-first",
    "base-proof",
    "build",
    "static-checks",
    "mutation",
    "review",
    "second-opinion",
];
// Statements the gate accepts but never requires. `advisory-check` needs the
// network, so the gate does not repeat it; ADLC records it when it did not run.
// `visual-check` belongs to an opt-in pack, and its finding goes to the owner, not the gate.
const RECORDED_ONLY: &[&str] = &["advisory-check", VISUAL_CHECK, "measure"];
const VISUAL_CHECK: &str = "visual-check";
/// The statements that the chain must hold: the steps that the signals derive, plus the checked
/// steps that the ticket records. A run whose ticket records `build` planned, so it never needs a
/// `minimal` statement, also when its signals derive none (contract §10). A run with a signal
/// closes with a certificate, also when its signals keep the minimal path.
#[cfg(test)]
fn required_steps(
    signals: &SignalSet,
    ticket: &Value,
    existing: bool,
) -> Result<Vec<String>, Error> {
    required_steps_for(signals, ticket, existing, false)
}

#[cfg(test)]
fn required_steps_for(
    signals: &SignalSet,
    ticket: &Value,
    existing: bool,
    bounded: bool,
) -> Result<Vec<String>, Error> {
    required_steps_for_size(signals, ticket, existing, bounded, Some("quick"))
}

fn required_steps_for_size(
    signals: &SignalSet,
    ticket: &Value,
    existing: bool,
    bounded: bool,
    size: Option<&str>,
) -> Result<Vec<String>, Error> {
    // This is necessary, not sufficient: `bounded` also comes from the trusted diff and history.
    let bounded = bounded
        && ticket["size"]
            .as_str()
            .and_then(adlc_ticket::canonical_size)
            == Some("light")
        && ticket["tests"]["required"] == false
        && matches!(
            ticket["tests"]["skipReason"].as_str(),
            Some("light change" | "bounded change")
        );
    let mut derived = match size {
        Some(size) => {
            adlc_signals::steps::derive_at_least(signals, adlc_signals::steps::ORDER, bounded, size)
        }
        None => adlc_signals::steps::derive_legacy(signals, adlc_signals::steps::ORDER),
    };
    // A level that rises after build skips `test-first` (contract §5, "Run levels"). The sealed
    // ticket records the level from before the build and whether tests were required there.
    let planned = ticket["size"]
        .as_str()
        .and_then(adlc_signals::steps::size_rank);
    let tests_not_required = ticket["tests"]["required"] == false
        && (planned != adlc_signals::steps::size_rank("light")
            || matches!(
                ticket["tests"]["skipReason"].as_str(),
                Some("light change" | "bounded change")
            ));
    if size.is_some()
        && tests_not_required
        && planned.is_some_and(|planned| {
            adlc_signals::steps::size_rank(&derived.size).is_some_and(|closing| closing > planned)
        })
    {
        adlc_signals::steps::skip_after_build_raise(&mut derived);
    }
    let mut required: Vec<_> = derived
        .steps
        .into_iter()
        .filter(|step| statement_kind(step) && !RECORDED_ONLY.contains(&step.as_str()))
        .collect();
    let steps: Vec<&str> = ticket["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    // ADLC closes a run that has a signal with a certificate, also on the minimal path, such
    // as a dependency bump (contract §9.2). Only a run with no signal closes with `minimal`.
    if steps.contains(&"build") || signals.iter().next().is_some() {
        required.retain(|step| step != "minimal");
    }
    if !required.iter().any(|s| s == "minimal") {
        required.push("certificate".into());
    }
    // Recorded requirements can add checks, never remove the base-derived ones.
    for step in steps {
        if !statement_kind(step) && !adlc_signals::steps::ORDER.contains(&step) {
            return Err(error(
                "Unknown ticket step; use only supported workflow steps and regenerate the ticket.",
                "Use supported workflow steps, regenerate the ticket, then retry verify.",
            ));
        }
        if CHECKED_STEPS.contains(&step)
            && !(existing && step == "test-first")
            && !required.iter().any(|s| s == step)
        {
            required.push(step.into());
        }
    }
    Ok(required)
}

/// The kind and the reason that a `no-test-proof` evidence entry records, when the entry is
/// valid. An entry without a kind is a run that changed no production code.
fn no_test_proof_record(bytes: &[u8]) -> Option<(String, String)> {
    let record: Value = serde_json::from_slice(bytes).ok()?;
    if record["schema"] != "adlc.no-test-proof/1" {
        return None;
    }
    let kind = record["kind"]
        .as_str()
        .unwrap_or("no-production-change")
        .to_string();
    let reason = record["reason"]
        .as_str()
        .filter(|reason| !reason.trim().is_empty())?;
    Some((kind, reason.to_owned()))
}

/// The `source` of a valid `no-test-proof` record of kind `off`: the setting that turned
/// test-first off.
fn no_test_proof_source(bytes: &[u8]) -> Option<String> {
    no_test_proof_record(bytes)?;
    let record: Value = serde_json::from_slice(bytes).ok()?;
    record["source"].as_str().map(str::to_string)
}

/// Where the trusted base forces test-first on, for the test-first-off rule.
fn test_first_off_base(policy: &BasePolicy) -> crate::test_first_off::Base {
    use crate::test_first_off::Base;
    match &policy.test_first_mode {
        Ok(base) => match base.forced_on {
            None if base.off => Base::Off,
            None => Base::NotForced,
            Some(crate::policy::MutationModeSource::Config) => Base::Config,
            Some(crate::policy::MutationModeSource::Policy) => Base::Policy,
        },
        Err(error) => Base::Invalid(format!("{} {}", error.message, error.next)),
    }
}

/// The kind of the valid `no-test-proof` evidence entry of `statement`, if it has one.
pub(crate) fn no_test_proof_kind(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statement: &Statement,
) -> Option<String> {
    evidence_blob(reader, top, run, statement, "no-test-proof")
        .and_then(|bytes| no_test_proof_record(&bytes))
        .map(|(kind, _)| kind)
}

pub(crate) fn statement_kind(step: &str) -> bool {
    CHECKED_STEPS.contains(&step)
        || RECORDED_ONLY.contains(&step)
        || matches!(
            step,
            "minimal"
                | "certificate"
                | adlc_evidence::WAIVER_STEP
                | adlc_evidence::FEEDBACK_ROUND_STEP
                | adlc_evidence::RESOLUTION_STEP
                | adlc_evidence::BASE_MOVE_STEP
        )
}

/// A required step that did not run and that a person, or the human gate policy under
/// a person's grant, waived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Waived {
    pub step: String,
    pub reason: String,
    /// The id of the grant that opened the gate of a policy waiver. `None`: a person, or
    /// the eval policy in an eval chain, waived the step.
    pub grant: Option<String>,
}

#[derive(Default)]
pub(crate) struct Checked {
    pub findings: Vec<String>,
    pub retroactive: Option<crate::report::Retroactive>,
    pub express_approved: bool,
    pub config_only_no_test: bool,
    /// The person-approved preserved-behaviour base proof passed the gate.
    pub preserved_behaviour_no_test: bool,
    /// The preserved-behaviour route checked the base CI checks, and whether all passed.
    pub preserved_ci: Option<bool>,
    /// The tests of `test-first` that a later commit changed. A notice; it never fails.
    pub changed_tests: Vec<String>,
    /// Each test at a retroactive run's recorded head that a later commit changed, with its
    /// blob id at the recorded head. A notice; it never fails.
    pub changed_branch_tests: Vec<(String, String, String)>,
    /// Each removed branch test that the record and the tests reviewer confirm, as `path` and
    /// test name.
    pub removed_branch_tests: Vec<(String, String)>,
    /// The reason of a `test-first` that passed without a failing test (contract §6,
    /// "`test-first` after `build`"). A notice; it never fails.
    pub no_test_proof: Option<String>,
    /// The Appendix checks in spec.md differ from the approved ones. A notice; it never fails.
    pub changed_checks: bool,
    /// One comment line per flaky pass at build, in chain order.
    pub flaky: Vec<String>,
    /// One comment line per statement that records frozen tests that ADLC did not
    /// prove to run, in chain order.
    pub unproven: Vec<String>,
    /// One comment line per build that passed with known base failures, in chain order.
    pub known_base: Vec<String>,
    /// The "Reviews" section, the missing capabilities and the vacuous mutation line
    /// (contract §10, "Reviews and missing capabilities"). Notices; they never fail.
    pub reviews: Vec<String>,
    /// One line for each feedback round: the scope that the gate derives from the round
    /// record and the statement chain (contract §10, "Feedback round scope at the gate").
    pub rounds: Vec<String>,
    /// Practices of the base pack that apply and that `measure.gate` leaves to a notice.
    pub practices: Vec<String>,
    /// The plan approval predates `approved-checks`, so the gate did not
    /// compare the Appendix checks with the approved ones.
    pub checks_not_frozen: bool,
    /// Required steps that did not run, and a `visual-check` that did not run, each with a
    /// valid waiver.
    pub waived: Vec<Waived>,
    /// The reason of the latest `visual-check` statement when it is `not-run` and no valid
    /// waiver binds it. A notice; it never fails.
    pub visual_not_run: Option<String>,
    /// Human gate policy or floor violations. They fail the gate in every mode.
    pub violations: Vec<String>,
    /// The checked `gate-record` of the closing statement.
    pub gate_record: Option<adlc_signals::gates::Record>,
    /// The id of the run's valid grant, when the closing statement carries one.
    pub grant: Option<String>,
    /// The change touches a trust root, and the base's `trustRoot` gate and the run's
    /// valid grant let the policy decide after the plan. Only when it did decide.
    pub trust_root_opened: bool,
    /// Each delegation of a run signer that certified a statement: the id of its remote
    /// decision and the number of statements (contract §10, "Delegated run signers").
    pub delegated: Vec<(String, usize)>,
    /// The owner's countersignature that holds for the closing statement: the id of its
    /// decision and the closing statement commit (contract §10, "Owner countersignature").
    pub countersigned: Option<(String, String)>,
    /// The commit of a conflict resolution that carries the certificate, and how: by the
    /// mechanical check or by a resolution round (contract §9.1, "Conflict resolutions").
    pub carried: Option<(String, &'static str)>,
    /// The rows of the pull request comment (contract §10, "The status comment").
    pub matrix: crate::matrix::Matrix,
    /// Producer disclosure notices that warn without changing the verdict.
    pub producer_warnings: Vec<String>,
    /// Producer disclosure notices for a build by a listed builder, shown only in the folded
    /// disclosures of the comment.
    pub producer_disclosures: Vec<String>,
    /// The signature outcome and delegation of each statement, in chain order.
    pub statement_signatures: Vec<(adlc_evidence::Outcome, Option<String>)>,
    /// A statement from a newer writer passed with a warning under `gate.newerWriter: warn`.
    pub newer_writer_warn: bool,
}

/// Plan approvals from this time on must carry `approved-checks`. The tool
/// writes the entry from this time on; an approval without it is older.
pub(crate) const APPROVED_CHECKS_SINCE: &str = "2026-12-02T00:00:00Z";

/// Plan approvals from this time on must carry an approval schema 3 digest,
/// which covers the ticket's `tests` field. An approval before it may carry a
/// schema 2 digest instead.
pub(crate) const APPROVAL_V3_SINCE: &str = "2026-12-08T00:00:00Z";

/// Whether an approval without `approved-checks` is from before the entry
/// existed. A time in any other format is not, so the entry stays required.
fn approved_before_checks(statement: &Statement) -> bool {
    approved_before(statement, APPROVED_CHECKS_SINCE)
}

/// Whether the approval evidence covers `covered`: the schema 3 digest, or
/// the schema 2 digest for an approval made before [`APPROVAL_V3_SINCE`].
/// Evidence with a newer approval schema does not cover it here.
fn approves_plan(
    evidence: &adlc_evidence::ApprovalEvidence<'_>,
    legacy: bool,
    covered: &adlc_ticket::approval::Covered,
) -> bool {
    adlc_ticket::approval::plan_verdict(evidence, legacy, covered)
        == adlc_ticket::approval::PlanVerdict::Covers
}

/// Whether the statement `time` is a well-formed time before `since`.
fn approved_before(statement: &Statement, since: &str) -> bool {
    let time = statement.predicate.time.as_bytes();
    let shape = b"0000-00-00T00:00:00Z";
    time.len() == shape.len()
        && time.iter().zip(shape).all(|(t, s)| match s {
            b'0' => t.is_ascii_digit(),
            _ => t == s,
        })
        && statement.predicate.time.as_str() < since
}

fn parse_run_size(bytes: &[u8]) -> Option<String> {
    let record: Value = serde_json::from_slice(bytes).ok()?;
    let object = record.as_object()?;
    let size = object.get("size")?.as_str()?;
    if object.len() != 2 || object.get("schema")?.as_str()? != adlc_signals::steps::RUN_SIZE_SCHEMA
    {
        return None;
    }
    adlc_signals::steps::size_requirements(size).map(|requirements| requirements.size.to_owned())
}

/// The signals that the gate computes from the diff alone, without a model call.
pub(crate) fn diff_signals(
    view: &git::View,
    diff: &adlc_signals::Diff,
    policy: &BasePolicy,
    is_test: &dyn Fn(&str) -> bool,
) -> SignalSet {
    diff_signals_for(view, diff, policy, is_test, false)
}

fn diff_signals_for(
    view: &git::View,
    diff: &adlc_signals::Diff,
    policy: &BasePolicy,
    is_test: &dyn Fn(&str) -> bool,
    legacy: bool,
) -> SignalSet {
    diff_signals_at(view, diff, policy, is_test, legacy, &view.base)
}

fn diff_signals_at(
    view: &git::View,
    diff: &adlc_signals::Diff,
    policy: &BasePolicy,
    is_test: &dyn Fn(&str) -> bool,
    legacy: bool,
    base: &str,
) -> SignalSet {
    let top = view.path.as_path();
    let rules = adlc_signals::diff_rules(diff, &policy.rules);
    let mut signals = SignalSet::default();
    signals.merge(rules.raised);
    let manifests = git::merge_base(top, base, &view.head)
        .ok()
        .and_then(|merge| adlc_signals::manifests(top, &merge, diff));
    if legacy {
        signals.merge(adlc_signals::legacy_wide_change(
            diff,
            &policy.rules,
            is_test,
            manifests.as_ref(),
        ));
    } else {
        let counted = adlc_packs::test_data::counted_diff(diff, &policy.test_data);
        signals.merge(adlc_signals::wide_signals(
            &counted,
            &policy.rules,
            is_test,
            manifests.as_ref(),
        ));
    }
    for unsure in rules.undecided {
        signals.merge([Signal {
            id: unsure.id,
            from: Source::Diff,
            reason: "Uncertain diff: added without a model call".into(),
        }]);
    }
    signals
}

/// Read one exact path from a committed tree. Errors and malformed entries fail closed.
fn scope_tree_mode(top: &Path, commit: &str, path: &str) -> Result<Option<String>, ()> {
    let bytes = git::run(
        top,
        &[
            "--literal-pathspecs",
            "ls-tree",
            "-z",
            "--full-tree",
            commit,
            "--",
            path,
        ],
        &[],
    )
    .map_err(|_| ())?;
    if bytes.is_empty() {
        return Ok(None);
    }
    let entry = bytes.strip_suffix(&[0]).ok_or(())?;
    if entry.contains(&0) {
        return Err(());
    }
    let tab = entry.iter().position(|byte| *byte == b'\t').ok_or(())?;
    if &entry[tab + 1..] != path.as_bytes() {
        return Err(());
    }
    let meta = std::str::from_utf8(&entry[..tab]).map_err(|_| ())?;
    let mut parts = meta.split_whitespace();
    let mode = parts.next().ok_or(())?;
    let kind = parts.next().ok_or(())?;
    let oid = parts.next().ok_or(())?;
    if parts.next().is_some()
        || oid.is_empty()
        || !oid.bytes().all(|b| b.is_ascii_hexdigit())
        || !matches!(
            (mode, kind),
            ("100644" | "100755" | "120000", "blob") | ("040000", "tree") | ("160000", "commit")
        )
    {
        return Err(());
    }
    Ok(Some(mode.to_owned()))
}

/// The gate uses only committed trees, never checkout filesystem metadata.
fn scope_tree_file(top: &Path, base: &str, head: &str, path: &str) -> bool {
    let mut prefix = String::new();
    let parts: Vec<_> = path.split('/').collect();
    for (index, part) in parts.iter().enumerate() {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(part);
        let (Ok(before), Ok(after)) = (
            scope_tree_mode(top, base, &prefix),
            scope_tree_mode(top, head, &prefix),
        ) else {
            return false;
        };
        let parent = index + 1 < parts.len();
        let valid = |mode: &str| {
            if parent {
                mode == "040000"
            } else {
                matches!(mode, "100644" | "100755")
            }
        };
        if before.as_deref().is_some_and(|mode| !valid(mode))
            || after.as_deref().is_some_and(|mode| !valid(mode))
        {
            return false;
        }
    }
    true
}

/// The paths that the diff from the base to the recorded head of a retroactive run classifies as
/// `instruction-change`. The plan's scope raises no `trust-root-change` for them (contract §5,
/// "Instruction documents"). Empty for a run with new work, and when the diff cannot be read: the
/// scope scan then keeps its rule.
fn retroactive_instruction_paths(
    top: &Path,
    ticket: &Value,
    rules: &adlc_signals::RepoRules,
) -> Vec<String> {
    let work = &ticket["retroactive"];
    let (Some(base), Some(recorded)) = (work["base"].as_str(), work["head"].as_str()) else {
        return Vec::new();
    };
    adlc_signals::diff_between(top, base, recorded)
        .map(|diff| adlc_signals::retroactive_instruction_paths(&diff, rules))
        .unwrap_or_default()
}

/// Derive gated signals from the committed plan with the trusted base's path rules.
fn planned_scope_signals(
    top: &Path,
    base: &str,
    head: &str,
    ticket: &Value,
    rules: &adlc_signals::RepoRules,
) -> Result<Vec<(String, Signal)>, Error> {
    let mut entries: Vec<String> = ticket["scope"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    for entry in &mut entries {
        let path = entry.trim_start_matches("./");
        if !path.is_empty()
            && path != "."
            && !path.starts_with('/')
            && !path.split('/').any(|part| part == "..")
            && !path.ends_with('/')
            && !path.contains(['*', '?', '[', '{'])
        {
            let mode = scope_tree_mode(top, head, path).map_err(|()| {
                error(
                    "Cannot check the planned scope against the committed tree.",
                    "Restore the commit history, then retry verify.",
                )
            })?;
            if mode.as_deref() == Some("040000") {
                entry.push('/');
            }
        }
    }
    let bytes = git::run(top, &["ls-tree", "-r", "-z", "--name-only", base], &[])?;
    let tracked: Vec<String> = bytes
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect();
    let instruction_paths = retroactive_instruction_paths(top, ticket, rules);
    Ok(
        adlc_signals::scope_path_signals_except(&entries, &tracked, rules, &instruction_paths)
            .into_iter()
            .filter(|(_, signal)| adlc_signals::steps::APPROVAL_RECORDED.contains(&signal.id))
            .collect(),
    )
}

fn bounded_ticket_scope(
    top: &Path,
    base: &str,
    head: &str,
    ticket: &Value,
    rules: &adlc_signals::RepoRules,
    is_test: &dyn Fn(&str) -> bool,
) -> bool {
    let Some(entries) = ticket["scope"].as_array() else {
        return false;
    };
    let Some(paths) = entries
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .map(|path| path.trim().trim_start_matches("./").to_owned())
        })
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    adlc_signals::steps::bounded_scope(
        &paths,
        rules,
        is_test,
        |diff| {
            adlc_signals::mark_generated(top, base, diff);
            adlc_signals::manifests(top, base, diff)
        },
        |path| scope_tree_file(top, base, head, path),
        |path| {
            matches!(
                scope_tree_mode(top, base, path),
                Ok(Some(mode)) if matches!(mode.as_str(), "100644" | "100755")
            )
        },
    )
    .0
}

/// Resolve the base of each era from the signed move records and each historical statement's
/// fork point from that era's base, not the final merge base.
fn historical_bases(
    top: &Path,
    head: &str,
    base: &str,
    subject_base: Option<&str>,
    reader: &dyn git::GitRead,
    run: &str,
    statements: &[Statement],
) -> Option<Vec<String>> {
    let mut moves = Vec::new();
    for (index, statement) in statements.iter().enumerate() {
        if statement.predicate.step != adlc_evidence::BASE_MOVE_STEP {
            continue;
        }
        let bytes = evidence_blob(
            reader,
            top,
            run,
            statement,
            adlc_evidence::BASE_MOVE_EVIDENCE,
        )?;
        let record: adlc_evidence::BaseMoveRecord = serde_json::from_slice(&bytes).ok()?;
        if record.shape_problem().is_some()
            || !matches!(statement.subject.as_slice(), [subject] if subject.digest.git_commit == record.to)
            || git::resolve(top, &record.from).ok().as_deref() != Some(record.from.as_str())
            || git::resolve(top, &record.to).ok().as_deref() != Some(record.to.as_str())
            || !git::is_ancestor(top, &record.from, &record.to).ok()?
            || !git::is_ancestor(top, &record.to, head).ok()?
            || moves
                .last()
                .is_some_and(|(_, previous): &(usize, adlc_evidence::BaseMoveRecord)| {
                    previous.to != record.from
                })
        {
            return None;
        }
        moves.push((index, record));
    }
    let mut era = moves
        .first()
        .map_or(base, |(_, record)| record.from.as_str());
    let mut bases = Vec::with_capacity(statements.len());
    let mut moves = moves.iter().peekable();
    for (index, statement) in statements.iter().enumerate() {
        if moves.peek().is_some_and(|(boundary, _)| *boundary == index) {
            era = moves.next()?.1.to.as_str();
        }
        // An update merge advances `merge_base(base, head)` past commits the run certified
        // earlier. Resolve each checked statement's own merge base with its era so later
        // default-branch commits are not diffed in reverse against earlier statement trees.
        let resolved = if bounded_history_step(&statement.predicate.step)
            && let Some(commit) = statement
                .subject
                .iter()
                .find(|subject| subject.name == "change")
                .map(|subject| subject.digest.git_commit.as_str())
        {
            if let Some(parent_tip) = subject_base
                && parent_tip != era
                && !git::is_ancestor(top, era, commit).ok()?
                && git::is_ancestor(top, parent_tip, commit).ok()?
            {
                parent_tip.to_owned()
            } else {
                git::merge_base(top, era, commit).ok()?
            }
        } else {
            era.to_owned()
        };
        bases.push(resolved);
    }
    Some(bases)
}

/// Statements made after a build whose subjects can grow the run.
fn bounded_history_step(step: &str) -> bool {
    matches!(
        step,
        "build"
            | "static-checks"
            | "removal-check"
            | "advisory-check"
            | "visual-check"
            | "mutation"
            | "review"
            | "second-opinion"
            | "measure"
            | "certificate"
    )
}

/// A later smaller diff must not erase an earlier escalation.
fn bounded_history(
    top: &Path,
    bases: &[String],
    statements: &[Statement],
    policy: &BasePolicy,
    is_test: &dyn Fn(&str) -> bool,
) -> bool {
    statements
        .iter()
        .zip(bases)
        .filter(|(s, _)| bounded_history_step(&s.predicate.step))
        .all(|(statement, base)| {
            let Some(commit) = statement
                .subject
                .iter()
                .find(|subject| subject.name == "change")
                .map(|subject| subject.digest.git_commit.as_str())
            else {
                return false;
            };
            let Ok(mut diff) = adlc_signals::diff_between_renames(top, base, commit) else {
                return false;
            };
            adlc_signals::mark_generated(top, base, &mut diff);
            let counted = adlc_packs::test_data::counted_diff(&diff, &policy.test_data);
            let manifests = adlc_signals::manifests(top, base, &counted);
            let counts =
                adlc_signals::wide_counts(&counted, &policy.rules, is_test, manifests.as_ref());
            if counts.lines > policy.rules.light_lines()
                || counts.modules.is_none_or(|modules| modules > 1)
                || !adlc_signals::wide_signals(&counted, &policy.rules, is_test, manifests.as_ref())
                    .is_empty()
            {
                return false;
            }
            let outcome = adlc_signals::diff_rules(&diff, &policy.rules);
            let mut historical = SignalSet::default();
            historical.merge(outcome.raised);
            historical.merge(outcome.undecided.into_iter().map(|signal| Signal {
                id: signal.id,
                from: Source::Diff,
                reason: "Uncertain historical diff".into(),
            }));
            // Add behavior-change to test the gate properties even on a docs-only intermediate tree.
            historical.merge([Signal {
                id: SignalId::BehaviorChange,
                from: Source::Diff,
                reason: "Bounded check".into(),
            }]);
            adlc_signals::steps::bounded_signals(&historical)
        })
}

/// A ceiling holds for each checked tree too: an earlier diff with a path outside the ceiling,
/// or with a gated signal, keeps the level that it needed (contract §5, "Level ceilings").
fn ceiling_history(
    top: &Path,
    bases: &[String],
    statements: &[Statement],
    policy: &BasePolicy,
) -> bool {
    statements
        .iter()
        .zip(bases)
        .filter(|(s, _)| bounded_history_step(&s.predicate.step))
        .all(|(statement, base)| {
            let Some(commit) = statement
                .subject
                .iter()
                .find(|subject| subject.name == "change")
                .map(|subject| subject.digest.git_commit.as_str())
            else {
                return false;
            };
            let Ok(diff) = adlc_signals::diff_between_renames(top, base, commit) else {
                return false;
            };
            let paths = diff.files.iter().flat_map(|file| {
                std::iter::once(file.path.as_str()).chain(file.status.renamed_from())
            });
            if diff.files.is_empty() {
                return true;
            }
            if policy.rules.level_ceiling(paths).is_none() {
                return false;
            }
            let outcome = adlc_signals::diff_rules(&diff, &policy.rules);
            let mut historical = SignalSet::default();
            historical.merge(outcome.raised);
            historical.merge(outcome.undecided.into_iter().map(|signal| Signal {
                id: signal.id,
                from: Source::Diff,
                reason: "Uncertain historical diff".into(),
            }));
            historical.merge([Signal {
                id: SignalId::BehaviorChange,
                from: Source::Diff,
                reason: "Ceiling check".into(),
            }]);
            adlc_signals::steps::ceiling_signals(&historical)
        })
}

/// Later smaller diffs cannot erase a deep requirement from a checked tree.
fn historical_deep(
    top: &Path,
    bases: &[String],
    statements: &[Statement],
    policy: &BasePolicy,
    is_test: &dyn Fn(&str) -> bool,
) -> Option<bool> {
    let mut deep = false;
    for (statement, base) in statements
        .iter()
        .zip(bases)
        .filter(|(s, _)| bounded_history_step(&s.predicate.step))
    {
        let commit = statement
            .subject
            .iter()
            .find(|s| s.name == "change")?
            .digest
            .git_commit
            .as_str();
        let mut diff = adlc_signals::diff_between_renames(top, base, commit).ok()?;
        adlc_signals::mark_generated(top, base, &mut diff);
        let counted = adlc_packs::test_data::counted_diff(&diff, &policy.test_data);
        let manifests = adlc_signals::manifests(top, base, &counted);
        let outcome = adlc_signals::diff_rules(&diff, &policy.rules);
        let mut signals = SignalSet::default();
        signals.merge(outcome.raised);
        signals.merge(outcome.undecided.into_iter().map(|signal| Signal {
            id: signal.id,
            from: Source::Diff,
            reason: "Uncertain historical diff".into(),
        }));
        signals.merge(adlc_signals::wide_signals(
            &counted,
            &policy.rules,
            is_test,
            manifests.as_ref(),
        ));
        deep |= adlc_signals::steps::derive(&signals, adlc_signals::steps::ORDER).size == "deep";
    }
    Some(deep)
}

#[derive(Default)]
struct BranchTestRemovals {
    changed: Vec<(String, String, String)>,
    removed: Vec<(String, String)>,
    findings: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
fn branch_test_removals(
    top: &Path,
    head: &str,
    folder: &str,
    recorded: &str,
    packs: &[adlc_packs::manifest::Pack],
    test_data: &adlc_packs::test_data::TestData,
    statements: &[Statement],
    reader: &dyn git::GitRead,
    run: &str,
    side: Option<&adlc_packs::default_side::DefaultSide>,
) -> Result<BranchTestRemovals, Error> {
    let mut changed_branch_tests = Vec::new();
    let mut removed_branch_tests = Vec::new();
    let mut diff = adlc_signals::diff_between_renames(top, recorded, head).map_err(|_| {
        error(
            "Cannot read the committed test diff after the recorded head; fetch the commits and retry verify.",
            git::HISTORY_NEXT,
        )
    })?;
    // The tests that origin's default branch changed or removed itself, and that HEAD merged,
    // are not the run's (contract §6, "Retroactive mode").
    if let Some(side) = side {
        side.drop_default_files(top, recorded, head, &mut diff);
    }
    for change in adlc_packs::existing_test_change::changes(&diff, packs, test_data) {
        let blob = git::text(top, &["rev-parse", &format!("{recorded}:{}", change.path)])?;
        changed_branch_tests.push((change.path.to_owned(), blob, recorded.to_owned()));
    }
    let mut removed = adlc_packs::test_removal::removed_tests(&diff, packs, test_data);
    let record_path = format!(".adlc/changes/{folder}/test-removals.json");
    let mut record_bytes = git::file(top, head, &record_path)?;
    if record_bytes.is_none() {
        let record_path = format!(".adlc/changes/{folder}/run-record.json");
        record_bytes = git::file(top, head, &record_path)?.and_then(|bytes| {
            let record: Value = serde_json::from_slice(&bytes).ok()?;
            let value = record
                .get("runFiles")?
                .get(adlc_packs::test_removal::FILE)?
                .clone();
            match value {
                Value::String(text) => Some(text.into_bytes()),
                other => serde_json::to_vec(&other).ok(),
            }
        });
    }
    if record_bytes.is_none() {
        let name = adlc_evidence::run_data::evidence_name(adlc_packs::test_removal::FILE);
        record_bytes = statements
            .iter()
            .rev()
            .find_map(|statement| evidence_blob(reader, top, run, statement, &name));
    }
    let mut record_problems = Vec::new();
    let records = match record_bytes {
        Some(bytes) => match adlc_packs::test_removal::parse_records(&bytes) {
            Ok(records) => Some(records),
            Err(message) => {
                record_problems.push(message);
                None
            }
        },
        None => None,
    };
    let records = records.unwrap_or_else(|| adlc_packs::test_removal::Records {
        schema: adlc_packs::test_removal::SCHEMA.into(),
        removals: Vec::new(),
    });
    if let Some(side) = side {
        side.drop_default_removals(&mut removed, &records);
    }
    if !(records.removals.is_empty() && removed.is_empty()) {
        let spec_path = format!(".adlc/changes/{folder}/spec.md");
        let spec = git::file(top, head, &spec_path)?
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .unwrap_or_default();
        let blob = |commit: &str, path: &str| -> Result<Option<String>, String> {
            match git::text(
                top,
                &[
                    "rev-parse",
                    "--verify",
                    "--end-of-options",
                    &format!("{commit}:{path}"),
                ],
            ) {
                Ok(text) => Ok(Some(text.trim().to_owned())),
                Err(_) => Ok(None),
            }
        };
        let text = |commit: &str, path: &str| -> Result<Option<String>, String> {
            git::file(top, commit, path)
                .map(|bytes| bytes.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
                .map_err(|e| e.message)
        };
        let resolve =
            |commit: &str| -> Result<Option<String>, String> { Ok(git::resolve(top, commit).ok()) };
        let commit_in_range = |commit: &str| -> Result<bool, String> {
            let Some(resolved) = resolve(commit)? else {
                return Ok(false);
            };
            if resolved == *recorded {
                return Ok(false);
            }
            let after = git::is_ancestor(top, recorded, &resolved).unwrap_or(false);
            let before = git::is_ancestor(top, &resolved, head).unwrap_or(false);
            Ok(after && before)
        };
        let commit_touches = |commit: &str, path: &str| -> Result<bool, String> {
            let Some(resolved) = resolve(commit)? else {
                return Ok(false);
            };
            let range = format!("{recorded}..{head}");
            let listed =
                git::text(top, &["rev-list", &range, "--", path]).map_err(|e| e.message)?;
            Ok(listed.lines().any(|line| line.trim() == resolved))
        };
        let facts = adlc_packs::test_removal::Facts {
            blob: &blob,
            text: &text,
            commit_in_range: &commit_in_range,
            commit_touches: &commit_touches,
        };
        record_problems.extend(adlc_packs::test_removal::validate(
            &records, &removed, recorded, head, packs, &spec, &facts,
        ));
        let mut confirmations = Vec::new();
        let mut confirmation_error = None;
        for statement in statements {
            let refs: Vec<_> = statement
                .predicate
                .evidence
                .iter()
                .filter(|entry| entry.name == adlc_packs::test_removal::CONFIRMATION_EVIDENCE)
                .collect();
            if refs.is_empty() {
                continue;
            }
            if refs.len() != 1
                || !matches!(
                    statement.predicate.step.as_str(),
                    "review" | "second-opinion"
                )
                || !statement
                    .predicate
                    .reviewers
                    .iter()
                    .any(|reviewer| reviewer.id == "tests")
            {
                confirmation_error = Some(
                        "The test removal confirmation evidence names no review statement with the tests reviewer. Regenerate the chain.".into(),
                    );
                continue;
            }
            let Some(bytes) = evidence_blob(
                reader,
                top,
                run,
                statement,
                adlc_packs::test_removal::CONFIRMATION_EVIDENCE,
            ) else {
                confirmation_error = Some(
                        "The test removal confirmation evidence is missing or unreadable. Publish the original review evidence.".into(),
                    );
                continue;
            };
            match adlc_packs::test_removal::parse_confirmed(&bytes) {
                Ok(record) => confirmations = record.removals,
                Err(message) => confirmation_error = Some(message),
            }
        }
        if let Some(message) = confirmation_error {
            record_problems.push(message);
        } else if let Err(message) =
            adlc_packs::test_removal::validate_confirmations(&confirmations, &records.removals)
        {
            record_problems.push(format!(
                    "{message} The gate refuses a branch test removal that the tests reviewer did not confirm."
                ));
        }
        if record_problems.is_empty() {
            for record in &records.removals {
                removed_branch_tests.push((record.path.clone(), record.test.clone()));
            }
            changed_branch_tests
                .retain(|(path, _, _)| !records.removals.iter().any(|record| record.path == *path));
        }
    }
    Ok(BranchTestRemovals {
        changed: changed_branch_tests,
        removed: removed_branch_tests,
        findings: record_problems,
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn check(
    view: &git::View,
    id: &str,
    entries: &[(String, Vec<u8>)],
    folder: &str,
    ticket: &Value,
    policy: &BasePolicy,
    host: &dyn HostVerifier,
    diff: &adlc_signals::Diff,
    redactor: &Secret,
    reader: &dyn git::GitRead,
    clock: &crate::times::Clock<'_>,
    judged_base: Option<&str>,
    subject_base: Option<&str>,
) -> Result<Checked, Error> {
    // Scrub before truncating or escaping names, so a long token cannot become
    // an unrecognizable partial token in the public comment.
    let report_name = |value: &str| crate::report::name(&redactor.scrub(value));
    let top = view.path.as_path();
    let trusted_base = view.base.as_str();
    let base = judged_base.unwrap_or(trusted_base);
    let subject_base = subject_base.unwrap_or(base);
    let head = view.head.as_str();
    let statements: Vec<Statement> = entries
        .iter()
        .map(|(commit, bytes)| {
            adlc_evidence::statement_for_gate(commit, bytes).map_err(|_| {
                error(
                    "Invalid statement; restore the certificate ref.",
                    "Restore the certificate ref with valid statements, then retry verify.",
                )
            })
        })
        .collect::<Result<_, _>>()?;
    let eval = statements.first().is_some_and(|st| st.predicate.eval);
    let mut findings = vec![];
    let is_newer = |st: &Statement| {
        adlc_evidence::release::compare_versions(
            &st.predicate.tool.version,
            env!("CARGO_PKG_VERSION"),
        ) == Some(std::cmp::Ordering::Greater)
    };
    let unknown_steps: Vec<&Statement> = statements
        .iter()
        .filter(|st| !statement_kind(&st.predicate.step))
        .collect();
    let unknown_newer: Vec<(usize, String, String)> = unknown_steps
        .iter()
        .filter(|st| is_newer(st))
        .map(|st| {
            (
                statements
                    .iter()
                    .position(|candidate| std::ptr::eq(candidate, *st))
                    .unwrap_or(0),
                st.predicate.step.clone(),
                st.predicate.tool.version.clone(),
            )
        })
        .collect();
    if !unknown_steps.is_empty() && unknown_newer.len() != unknown_steps.len() {
        return Err(error(
            "Unknown statement step; use only contract 9.2 statement kinds and regenerate the certificate.",
            "Use supported statement kinds and regenerate the certificate, then retry verify.",
        ));
    }
    let newer_unknown_closing = statements
        .last()
        .is_some_and(|st| !statement_kind(&st.predicate.step) && is_newer(st));
    let unknown_newer: Vec<(usize, String, String)> = unknown_newer
        .into_iter()
        .map(|(index, step, version)| (index + 1, step, version))
        .collect();
    let size_name = adlc_signals::steps::RUN_SIZE_EVIDENCE;
    let size_present = statements.iter().any(|statement| {
        statement
            .predicate
            .evidence
            .iter()
            .any(|entry| entry.name == size_name)
    });
    let recorded_size = statements
        .iter()
        .rev()
        .find(|statement| adlc_evidence::closing(&statement.predicate.step))
        .and_then(|statement| evidence_blob(reader, top, id, statement, size_name))
        .and_then(|bytes| parse_run_size(&bytes));
    let packs = adlc_pack_model::manifest::builtin().map_err(|e| error(e.message, e.next))?;
    let is_test = |path: &str| packs.iter().any(|pack| pack.is_test(path));
    let mut signals = diff_signals_at(view, diff, policy, &is_test, !size_present, base);
    let merge = git::merge_base(top, base, &view.head).ok();
    let planned = if size_present {
        let base = merge.as_deref().ok_or_else(|| {
            error(
                "Cannot check the planned scope without a merge base.",
                "Restore the base history, then retry verify.",
            )
        })?;
        planned_scope_signals(top, base, head, ticket, &policy.rules)?
    } else {
        Vec::new()
    };
    signals.merge(planned.iter().map(|(_, signal)| signal.clone()));
    // Test data of the base config freezes and grows as a test does (contract §6).
    let is_test = |path: &str| {
        is_test(path) || policy.test_data.covers(path) || policy.test_data.is_test(path)
    };
    let recorded = ticket["signals"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["id"].as_str())
        .chain(
            statements
                .iter()
                .flat_map(|s| s.predicate.signals.iter().map(String::as_str)),
        );
    for name in recorded {
        if let Some(id) = SignalId::parse(name) {
            signals.merge([Signal {
                id,
                from: Source::Request,
                reason: "Recorded signal".into(),
            }]);
        } else if adlc_signals::is_practice_id(name) {
            // A practice signal adds no step that the gate requires. The base pack decides what it means.
        } else {
            findings.push(format!(
                "Unknown recorded signal {}; upgrade the gate before certifying.",
                report_name(name)
            ));
        }
    }
    // Review records confirmed tags before the newly raised signal reaches later statements.
    // Keep this evidence across the whole chain, including earlier review rounds.
    let mut review_raised = false;
    for statement in &statements {
        let name = adlc_evidence::review_tags::REVIEW_TAGS_EVIDENCE;
        if !statement
            .predicate
            .evidence
            .iter()
            .any(|entry| entry.name == name)
        {
            continue;
        }
        let refs: Vec<_> = statement
            .predicate
            .evidence
            .iter()
            .filter(|entry| entry.name == name)
            .collect();
        let valid = if let [entry] = refs.as_slice()
            && matches!(statement.predicate.step.as_str(), "review" | "second-opinion")
            // Copy the evidence ref into the isolated view and reject oversized or non-regular
            // blobs before the shared reader loads and checks the signed reference.
            && evidence_blob(reader, top, id, statement, name).is_some()
        {
            adlc_evidence::read_evidence(top, id, entry)
                .ok()
                .flatten()
                .and_then(|bytes| {
                    serde_json::from_slice::<adlc_evidence::review_tags::ReviewTagsEvidence>(&bytes)
                        .ok()
                })
                .is_some_and(|record| record.shape_problem().is_none())
        } else {
            false
        };
        if valid {
            review_raised = true;
        } else {
            findings.push("The review-tags evidence is malformed or unreadable; publish the original signed review statement and evidence, then retry verify.".into());
        }
    }
    if review_raised {
        signals.merge([Signal {
            id: SignalId::SensitiveCode,
            from: Source::Chain,
            reason: "Confirmed tagged review finding".into(),
        }]);
    }
    // The object is also a claim, even if its signal was removed from the ticket.
    if ticket.get("retroactive").is_some() {
        signals.merge([Signal {
            id: SignalId::Retroactive,
            from: Source::Request,
            reason: "Recorded retroactive run".into(),
        }]);
    }
    let existing = signals.contains(SignalId::Retroactive);
    let mut retroactive_findings = Vec::new();
    let summary = if existing {
        crate::retroactive::check(
            view,
            id,
            ticket,
            &statements,
            &mut retroactive_findings,
            redactor,
        )?
    } else {
        None
    };
    let branch_removals = if let Some(summary) = &summary {
        let side = match ticket["retroactive"]["base"].as_str() {
            Some(base) => adlc_packs::default_side::DefaultSide::read(
                top,
                base,
                head,
                Some(&view.base),
                packs,
                &policy.test_data,
            )
            .map_err(|message| error(message, git::HISTORY_NEXT))?,
            None => None,
        };
        branch_test_removals(
            top,
            head,
            folder,
            &summary.head,
            packs,
            &policy.test_data,
            &statements,
            reader,
            id,
            side.as_ref(),
        )?
    } else {
        BranchTestRemovals::default()
    };
    // A retroactive run's recorded head pins the patch id of the statements before later
    // changes to the branch. A confirmed branch test removal changes that patch id, and
    // earlier statements still name the recorded head's patch id.
    let recorded_patch_id = (existing && !branch_removals.removed.is_empty())
        .then(|| ticket["retroactive"]["patchId"].as_str())
        .flatten();
    if existing
        && statements
            .iter()
            .any(|st| st.predicate.step == "test-first")
    {
        findings.push("Retroactive mode must not claim test-first; regenerate the chain with base-proof instead.".into());
    }
    // A ticket can claim any size. Only the trusted diff, the recorded chain,
    // and the committed plan may make the smaller schedule applicable.
    let stacked_subject_base = (subject_base != base).then_some(subject_base);
    let bases = merge.as_ref().and_then(|base| {
        historical_bases(
            top,
            head,
            base,
            stacked_subject_base,
            reader,
            id,
            &statements,
        )
    });
    let manifests = merge
        .as_ref()
        .and_then(|base| adlc_signals::manifests(top, base, diff));
    let wide_test = |path: &str| {
        packs.iter().any(|p| p.is_test(path))
            || policy.test_data.covers(path)
            || policy.test_data.is_test(path)
    };
    let counted = adlc_packs::test_data::counted_diff(diff, &policy.test_data);
    let diff_bounded =
        adlc_signals::steps::bounded_diff(&counted, &policy.rules, &wide_test, manifests.as_ref());
    // adlc-lint-ignore run-data-reference -- the gate reads the committed plan at the head
    let head_spec = git::file(top, head, &format!(".adlc/changes/{folder}/spec.md"))
        .ok()
        .flatten()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|text| adlc_ticket::spec::parse(&text).ok());
    let plan_changes_tests = head_spec
        .as_ref()
        .is_some_and(|spec| !spec.changed_test_paths().is_empty());
    let covered = head_spec.map(|spec| adlc_ticket::approval::covered_ticket(&spec, ticket));
    let plan_read = covered.is_some();
    // A retroactive plan whose no-new-test line contradicts its changed tests is ignored and
    // does not need a person's approval for that line.
    let plan_route_ignored = covered.as_ref().is_some_and(|covered| {
        covered.retroactive.is_some()
            && adlc_ticket::spec::no_new_test_reason_in_section(&covered.behavior_choices).is_some()
            && summary.as_ref().is_some_and(|work| {
                adlc_packs::existing_test_change::preserved_route_ignored_in_change(
                    top,
                    &work.base,
                    &work.head,
                    folder,
                    plan_changes_tests,
                    packs,
                    &policy.test_data,
                )
                .is_some()
            })
    });
    let plan_no_new_test = covered.as_ref().is_some_and(|covered| {
        covered.retroactive.is_some()
            && adlc_ticket::spec::no_new_test_reason_in_section(&covered.behavior_choices).is_some()
    }) && !plan_route_ignored;
    let practice_plan = git::file(top, head, &format!(".adlc/changes/{folder}/practices.json"))
        .ok()
        .flatten()
        .is_some();
    let (changed_tests, outside_states) = covered.as_ref().map_or((false, false), |covered| {
        (
            covered.changed_tests.is_some(),
            covered.outside_states.is_some(),
        )
    });
    // A light run holds `questions` and `plan-approval` only for a low-risk cause: an owner
    // decision, a spec-linked agreed decision, `## Changed tests` or `## Outside states`
    // (contract §5, "Run levels"). `test-first` never belongs to a light run.
    let owner_decision = signals.contains(SignalId::OwnerDecision);
    let decisions = ticket["decisions"].as_array().map(|_| {
        adlc_ticket::approval::light_decisions(
            &adlc_ticket::ticket::decisions(ticket),
            owner_decision,
        )
    });
    let linked_agreed = decisions
        .as_ref()
        .is_some_and(|decisions| decisions.linked_agreed);
    let decisions_ok = decisions
        .as_ref()
        .is_some_and(|decisions| decisions.allowed);
    let plan_asks = owner_decision || linked_agreed || changed_tests || outside_states;
    let light_forbids = |step: &str| match step {
        "test-first" => true,
        "questions" => !owner_decision,
        "plan-approval" => !plan_asks,
        _ => false,
    };
    let light_plan = plan_read
        && !practice_plan
        && !statements
            .iter()
            .any(|s| light_forbids(s.predicate.step.as_str()))
        && !ticket["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .any(light_forbids)
        && decisions_ok;
    let bounded = light_plan
        && diff_bounded
        && merge.as_ref().is_some_and(|base| {
            bounded_ticket_scope(top, base, head, ticket, &policy.rules, &wide_test)
                && bases.as_ref().is_some_and(|bases| {
                    bounded_history(top, bases, &statements, policy, &wide_test)
                })
        })
        && adlc_signals::steps::bounded_signals(&signals);
    // A ceiling of the trusted base keeps a large change light when every changed path
    // matches it and no gated signal fired (contract §5, "Level ceilings").
    let ceiling_paths: Vec<&str> = diff
        .files
        .iter()
        .flat_map(|file| std::iter::once(file.path.as_str()).chain(file.status.renamed_from()))
        .collect();
    let ceiling = if bounded {
        None
    } else {
        policy
            .rules
            .level_ceiling(ceiling_paths.iter().copied())
            .filter(|_| {
                light_plan
                    && !ceiling_paths.is_empty()
                    && adlc_signals::steps::ceiling_signals(&signals)
                    && policy
                        .rules
                        .level_floor(ceiling_paths.iter().copied())
                        .is_none_or(|floor| {
                            adlc_signals::steps::size_rank(&floor.level)
                                <= adlc_signals::steps::size_rank("light")
                        })
                    && bases
                        .as_ref()
                        .is_some_and(|bases| ceiling_history(top, bases, &statements, policy))
            })
    };
    // Under a ceiling, the level comes from the signals without `wide-change`.
    let level_signals = if ceiling.is_some() {
        signals.without(SignalId::WideChange)
    } else {
        signals.clone()
    };
    let bounded = bounded || ceiling.is_some();
    let mut required = required_steps_for_size(
        &level_signals,
        ticket,
        existing,
        bounded,
        recorded_size.as_deref(),
    )?;
    if (changed_tests || outside_states || linked_agreed)
        && !required.iter().any(|step| step == "plan-approval")
    {
        required.push("plan-approval".into());
    }
    let verification = match (&policy.signing.signer, &policy.signing.domain) {
        _ if eval => Verify::Unsigned,
        (Signer::Git, Some(domain)) => Verify::Host(host, domain),
        (Signer::Git, None)
            if entries
                .iter()
                .any(|(sha, _)| adlc_evidence::has_signature(top, sha).unwrap_or(true)) =>
        {
            return Err(error(
                "Set signing.emailDomain on the trusted base before verifying signed statements.",
                git::HISTORY_NEXT,
            ));
        }
        _ => Verify::Unsigned,
    };
    // The rules may approve the plan only when the base policy lets them settle every
    // plan-approval gate of this change (contract §10, "Human gate decisions").
    let mut changed: Vec<String> = diff.files.iter().map(|file| file.path.clone()).collect();
    for (path, _) in &planned {
        if !changed.contains(path) {
            changed.push(path.clone());
        }
    }
    let ids: Vec<SignalId> = signals.iter().map(|signal| signal.id).collect();
    let approval_gates =
        adlc_signals::gates::approval_gates(&ids, changed_tests, outside_states, linked_agreed);
    let mut violations = vec![];
    if size_present && recorded_size.is_none() {
        violations.push("The closing run-size evidence is missing, malformed or unreadable; publish the original closing statement and evidence.".into());
    }
    if let Some(size) = recorded_size.as_deref() {
        let mut floor = adlc_signals::steps::derive_bounded(
            &level_signals,
            adlc_signals::steps::ORDER,
            bounded,
        )
        .size;
        match bases.as_ref().and_then(|bases| historical_deep(top, bases, &statements, policy, &wide_test)) {
            Some(true) => floor = "deep".into(),
            Some(false) => {}
            None => violations.push("Cannot verify the run's earlier diff sizes; restore the statement commits and retry verify.".into()),
        }
        // A repository floor of the trusted base config can raise the level, never lower it
        // (contract §5, "Level floors").
        let renamed = diff
            .files
            .iter()
            .filter_map(|file| file.status.renamed_from());
        let mut label = floor.clone();
        if let Some(rule) = policy
            .rules
            .level_floor(changed.iter().map(String::as_str).chain(renamed))
            .filter(|rule| {
                adlc_signals::steps::size_rank(&rule.level) > adlc_signals::steps::size_rank(&floor)
            })
        {
            label = rule.label();
            floor = rule.level;
        }
        if adlc_signals::steps::size_rank(size) < adlc_signals::steps::size_rank(&floor) {
            violations.push(format!("The recorded run size is below the required {label} size; finish the required steps and publish a new certificate."));
        }
    }
    // A grant opens its `grant` gates only when it holds (contract §10, "Run grants").
    let grant = run_grant(
        reader,
        top,
        id,
        &statements,
        ticket,
        policy,
        host,
        clock,
        &report_name,
        &mut violations,
    );
    // A remote approval counts only when its owner's signed decision holds against the
    // trusted base (contract §10, "Remote approvals").
    let mut delegations = Vec::new();
    let mut countersigned = None;
    if !eval {
        // A prompt approval counts only where the trusted base allows it (contract §10,
        // "Prompt approvals").
        prompt_approvals(
            top,
            &statements,
            entries,
            policy,
            &report_name,
            &mut violations,
        );
        delegations = remote_approvals(
            reader,
            top,
            id,
            &statements,
            entries,
            policy,
            host,
            clock,
            &report_name,
            &mut violations,
        );
        // The owner's `delegate` decisions, for a run without a person's remote plan
        // approval (contract §10, "Delegated run signers").
        if policy.delegated_signers {
            delegations.extend(delegate_decisions(
                reader,
                top,
                id,
                &statements,
                policy,
                host,
                clock,
                &report_name,
                &mut violations,
            ));
        }
        remote_reopens(
            reader,
            top,
            id,
            &statements,
            entries,
            policy,
            host,
            clock,
            &report_name,
            &mut violations,
        );
        // Where the trusted base requires it, the owner countersigns the closing statement
        // (contract §10, "Owner countersignature").
        countersigned = owner_countersignature(
            reader,
            top,
            id,
            &statements,
            entries,
            policy,
            host,
            clock,
            &report_name,
            &mut violations,
        );
    }
    let scope = grant.as_ref().map(|(_, grant)| grant);
    // The approver of each policy plan approval: the GitHub author of a retroactive run's pull
    // request, or the rules and the model approver of the human gate policy.
    let mut policy_approvers = Vec::new();
    for (statement, (sha, _)) in statements.iter().zip(entries) {
        if statement.predicate.step == "plan-approval"
            && !statement.predicate.eval
            && adlc_evidence::actor(top, sha)? == "policy"
        {
            policy_approvers.push(adlc_evidence::approver(top, sha)?);
        }
    }
    let by_github = policy_approvers.contains(&Some(adlc_evidence::Approver::Github));
    let by_rules = policy_approvers
        .iter()
        .any(|approver| *approver != Some(adlc_evidence::Approver::Github));
    // A GitHub approval counts only when the host confirms it (contract §10).
    let github = (by_github && !eval).then(|| {
        crate::github_approval::check(
            ticket,
            policy.human_gates.as_ref(),
            &adlc_signals::gates::approval_gates(&ids, false, false, linked_agreed),
            &changed,
            plan_no_new_test,
            &clock.host(),
        )
    });
    let github_confirmed = github.as_ref().is_some_and(Result::is_ok);
    let rules_allow = policy
        .human_gates
        .as_ref()
        .is_some_and(|table| table.allows_approval_with(&approval_gates, &changed, scope));
    let allow_policy = !eval
        && if by_github {
            github_confirmed && (!by_rules || rules_allow)
        } else {
            rules_allow
        };
    // A policy waiver passes the signature check only when a person's grant opens a
    // waiver gate, and also `trustRoot` in a run that changes the trust root. `waivers`
    // then checks each one against the gate-record.
    let allow_policy_waiver = !eval
        && policy.human_gates.as_ref().is_some_and(|table| {
            !table.keeps_decisions(&ids, &changed, scope)
                && [
                    adlc_signals::gates::WAIVER,
                    adlc_signals::gates::WAIVER_NOT_BUILT,
                ]
                .iter()
                .any(|gate| {
                    table.settles(gate, &changed, scope)
                        == Some(adlc_signals::gates::Settles::Grant)
                })
        });
    // A leader plan approval passes the signature check only where the trusted base allows
    // leader answers, requires no signed person (a remote approval or the owner's
    // countersignature), and no plan-approval gate keeps the approval with a person (contract
    // §12, "Leader answers"). It never counts as a person's approval.
    let allow_leader = !eval
        && adlc_signals::gates::leader_may_approve(&approval_gates)
        && policy.human_gates.as_ref().is_some_and(|table| {
            table.leader_answers_allowed
                && !table.remote_approval_required
                && !table.owner_countersign_required
        });
    // A delegated run signer certifies only where the trusted base allows it (contract
    // §10, "Delegated run signers").
    if !policy.delegated_signers {
        delegations.clear();
    }
    let (report, mut newer_writers) = adlc_evidence::check_chain_entries_delegated_with_newer(
        top,
        id,
        &verification,
        entries,
        adlc_evidence::Allowed {
            express: policy.allow_express,
            policy: allow_policy,
            policy_waiver: allow_policy_waiver,
            leader: allow_leader,
        },
        &delegations,
        clock.now(),
    )?;
    for (index, step, version) in unknown_newer {
        if !newer_writers.iter().any(|entry| entry.index == index) {
            newer_writers.push(adlc_evidence::NewerWriterEntry {
                index,
                step,
                version,
            });
        }
    }
    newer_writers.sort_by_key(|entry| entry.index);
    let mut delegated: Vec<(String, usize)> = Vec::new();
    for id in report
        .signatures
        .commits
        .iter()
        .filter_map(|entry| entry.delegation.as_ref())
    {
        match delegated.iter_mut().find(|(seen, _)| seen == id) {
            Some((_, count)) => *count += 1,
            None => delegated.push((id.clone(), 1)),
        }
    }
    if report.signatures.commits.iter().any(|entry| {
        matches!(&entry.outcome, adlc_evidence::Outcome::EvidenceOnly { reason } if reason == "approval-by-express")
    }) {
        findings.push("Plan approval by the express lane is not accepted here (gate.allowExpress); a person must approve the plan in a new run.".into());
    }
    let express_signed = if policy.allow_express
        && let Some((statement, entry)) = statements
            .iter()
            .zip(&report.signatures.commits)
            .rfind(|(s, _)| s.predicate.step == "plan-approval")
        && statement.predicate.result == StepResult::Pass
        && entry.outcome == adlc_evidence::Outcome::Certified
    {
        adlc_evidence::actor(top, &entry.sha)? == "express"
    } else {
        false
    };
    if express_signed && signals.contains(SignalId::GatePolicyChange) {
        findings.push("The express lane approved a plan that changes adlc-next configuration or policy (gate-policy-change); a person must approve the plan in a new run.".into());
    }
    if express_signed && signals.contains(SignalId::InstructionChange) {
        findings.push("The express lane approved a plan that changes an instruction document (instruction-change); a person must approve the plan in a new run.".into());
    }
    let policy_approved = statements
        .iter()
        .zip(entries)
        .filter(|(st, _)| st.predicate.step == "plan-approval")
        .map(|(_, (sha, _))| adlc_evidence::actor(top, sha))
        .collect::<Result<Vec<_>, _>>()?
        .iter()
        .any(|actor| actor == "policy");
    if let Some(Err(reason)) = &github {
        violations.push(format!(
            "The pull request author approved the plan of a retroactive run automatically, but {}; a person must approve the plan in a new run.",
            report_name(reason)
        ));
    }
    if policy_approved && !allow_policy && (!by_github || github_confirmed) {
        let capped = policy.human_gates.as_ref().and_then(|table| {
            approval_gates
                .iter()
                .find_map(|gate| table.path_cap(gate, &changed).map(|cap| (gate, cap)))
        });
        violations.push(match capped {
            Some((gate, (path, value))) => format!(
                "The human gate policy approved the plan, but humanGates.paths caps {} at {} for the changed path {}; a person must approve the plan in a new run.",
                report_name(gate),
                value.as_str(),
                report_name(path)
            ),
            None => format!(
                "The human gate policy approved the plan, but the base policy needs a person for {}; a person must approve the plan in a new run.",
                if approval_gates.is_empty() {
                    "this plan".to_string()
                } else {
                    approval_gates
                        .iter()
                        .map(|gate| report_name(gate))
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            ),
        });
    }
    if policy_approved {
        for (statement, (sha, _)) in statements.iter().zip(entries) {
            if statement.predicate.step == "plan-approval"
                && adlc_evidence::actor(top, sha)? == "policy"
                && adlc_evidence::approver(top, sha)?.is_none()
            {
                violations.push("A policy plan approval names no known approver (Adlc-Approver); a person must approve the plan in a new run.".into());
            }
        }
        // The model approver approves a plan only after a person's grant opened one of
        // its plan-approval gates.
        let granted = policy.human_gates.as_ref().is_some_and(|table| {
            approval_gates.iter().any(|gate| {
                table.settles(gate, &changed, scope) == Some(adlc_signals::gates::Settles::Grant)
            })
        });
        for (statement, (sha, _)) in statements.iter().zip(entries) {
            if statement.predicate.step == "plan-approval"
                && adlc_evidence::actor(top, sha)? == "policy"
                && adlc_evidence::approver(top, sha)? == Some(adlc_evidence::Approver::Model)
                && !granted
            {
                violations.push("The model approver approved the plan, but no plan-approval gate is one that the run's valid grant opens; a person must approve the plan in a new run.".into());
            }
        }
    }
    let gate_record = human_gate_record(
        reader,
        top,
        id,
        &statements,
        ticket,
        policy,
        &changed,
        &ids,
        policy_approved,
        github_confirmed,
        grant.as_ref().map(|(id, grant)| (id.as_str(), grant)),
        &report_name,
        &mut violations,
    );
    if report.signatures.summary != "certified" && !report.eval {
        findings.push(format!(
            "Signatures: {}. Ask an allowed maintainer to certify every step.",
            report.signatures.summary
        ));
    }
    // Keep authentication and add-only signals for the whole history above.
    // Verdict and code-state checks share one last-statement-per-step view. After a move
    // onto a newer base, that view holds only the statements after the move (§10).
    let moved =
        adlc_evidence::after_base_move(statements.iter().map(|s| s.predicate.step.as_str()));
    let current = &statements[moved..];
    if moved > 0 && existing {
        findings.push("A retroactive run cannot move onto a newer base. Stop the run, remove the run's `.adlc` files from the branch so it holds only the work commits, rebase the branch onto the current default branch, and start a new run on that branch with the same request.".into());
    }
    let latest: BTreeMap<_, _> = current
        .iter()
        .map(|statement| (statement.predicate.step.as_str(), statement))
        .collect();
    if !planned.is_empty()
        && let Some(build) =
            (moved..statements.len()).find(|&index| statements[index].predicate.step == "build")
    {
        let approved = (moved..build).any(|index| {
            let statement = &statements[index];
            statement.predicate.step == "plan-approval"
                && statement.predicate.result == StepResult::Pass
                && report.signatures.commits.get(index).is_some_and(|entry| {
                    entry.outcome
                        == if eval {
                            adlc_evidence::Outcome::Eval
                        } else {
                            adlc_evidence::Outcome::Certified
                        }
                })
                && planned.iter().all(|(_, signal)| {
                    statement
                        .predicate
                        .signals
                        .iter()
                        .any(|id| id == signal.id.as_str())
                })
        });
        if !approved {
            violations.push("The planned scope requires approval before build; start a new run and approve the plan before building.".into());
        }
    }
    if let Some(size) = recorded_size.as_deref() {
        let floor = adlc_signals::steps::derive_at_least(
            &signals,
            adlc_signals::steps::ORDER,
            bounded,
            size,
        );
        let requirements = adlc_signals::steps::size_requirements(&floor.size).unwrap();
        if requirements.reviewers.iter().any(|reviewer| {
            !latest.get("review").is_some_and(|statement| {
                statement.predicate.result == StepResult::Pass
                    && statement
                        .predicate
                        .reviewers
                        .iter()
                        .any(|entry| entry.id == *reviewer)
            })
        }) {
            violations.push(
                "The required security review is missing; run review and publish its certificate."
                    .into(),
            );
        }
        if !eval && requirements.steps.contains(&"plan-approval") {
            let approval = statements
                .iter()
                .enumerate()
                .skip(moved)
                .rev()
                .find(|(_, statement)| statement.predicate.step == "plan-approval");
            // A person's approval before the build counts, also when a later signal raised a
            // light plan to this size: the approval covers the same plan.
            let person = approval.is_some_and(|(index, statement)| {
                statement.predicate.result == StepResult::Pass
                    && report
                        .signatures
                        .commits
                        .get(index)
                        .is_some_and(|entry| entry.outcome == adlc_evidence::Outcome::Certified)
                    && (adlc_evidence::actor(top, &entries[index].0)
                        .is_ok_and(|actor| actor == "person")
                        // The GitHub author of a retroactive run's pull request stands for the
                        // person, once the host confirms the author.
                        || (github_confirmed
                            && adlc_evidence::approver(top, &entries[index].0).is_ok_and(
                                |approver| approver == Some(adlc_evidence::Approver::Github),
                            )))
            });
            if !person {
                violations.push("This size needs a person to approve the plan; obtain the approval and publish its certificate.".into());
            }
        }
    }
    // A feedback round or a resolution round reopens the run. An earlier certificate does not
    // cover it: until the round's own certificate exists, the check fails (§10).
    if let Some(round) = statements
        .iter()
        .rposition(|statement| adlc_evidence::reopens(&statement.predicate.step))
        && !statements[round + 1..]
            .iter()
            .any(|statement| statement.predicate.step == "certificate")
    {
        findings.push(if statements[round].predicate.step == adlc_evidence::RESOLUTION_STEP {
            "The last resolution round has no certificate; run adlc-next next on the run's branch to finish the round's steps.".into()
        } else {
            "The last feedback round has no certificate; finish the round's steps so the run publishes its certificate.".into()
        });
    }
    let head_context = adlc_evidence::Change { base, run: id };
    let change_context = adlc_evidence::Change {
        base: subject_base,
        run: id,
    };
    // The tree in which the latest passing mutation re-froze the tests it grew.
    let mutation_tree = latest
        .get("mutation")
        .filter(|statement| statement.predicate.result == StepResult::Pass)
        .and_then(|statement| match statement.subject.as_slice() {
            [change] if change.name == "change" => Some(change.digest.git_tree.clone()),
            _ => None,
        });
    // Patch ids need `git patch-id --verbatim`. Run it once through the gate's
    // own git runner first, so that an old git names the upgrade as the next step.
    git::verbatim_patch_id(top, head, head_context)?;
    let mut waived = waivers(
        top,
        change_context,
        head,
        entries,
        &statements,
        &report,
        eval,
        gate_record.as_ref(),
        &|decision: &adlc_signals::gates::Decision| {
            decision_by_grant(
                policy,
                &changed,
                &ids,
                grant.as_ref().map(|(id, grant)| (id.as_str(), grant)),
                decision,
            )
        },
        &mut findings,
        &mut violations,
    )?;
    // A tool error is a claim by the run signer. A waiver must never make the
    // gate skip the ordinary subject and patch checks for this claim.
    let latest_mutation = current
        .iter()
        .rposition(|statement| statement.predicate.step == "mutation")
        .map(|index| moved + index);
    let (required_signature, required_actor) = if eval {
        (adlc_evidence::Outcome::Eval, "eval")
    } else {
        (adlc_evidence::Outcome::Certified, "run")
    };
    const INVALID_MUTATION_ERROR: &str = "The mutation-tool-error evidence, actor or signature is invalid. Publish the original signed statement and evidence, then retry verify.";
    let mut mutation_error_valid = None;
    for (index, statement) in statements.iter().enumerate() {
        if !statement
            .predicate
            .evidence
            .iter()
            .any(|entry| entry.name == adlc_evidence::MUTATION_TOOL_ERROR_EVIDENCE)
        {
            continue;
        }
        let valid = report
            .signatures
            .commits
            .get(index)
            .is_some_and(|signature| signature.outcome == required_signature)
            && adlc_evidence::explicit_actor(top, &entries[index].0)? == Some(required_actor)
            && mutation_tool_error(reader, top, id, statement, packs);
        if latest_mutation == Some(index) {
            waived.retain(|waiver| waiver.step != "mutation");
            mutation_error_valid = Some(valid);
            if required.iter().any(|step| step == "mutation") {
                // The required-step match below decides this receipt.
                continue;
            }
        }
        if !valid {
            findings.push(INVALID_MUTATION_ERROR.into());
        }
    }
    // A mutation step that ran no mutant because the run's mode was off (contract §6,
    // "Mutation: off"). Only the latest mutation statement counts.
    const INVALID_MUTATION_OFF: &str = "The mutation-off evidence, actor or signature is invalid. Publish the original signed statement and evidence, then retry verify.";
    let mutation_off_base = mutation_off_base_finding(policy);
    let mut mutation_off_valid = None;
    let mut mutation_off_reason: Option<String> = None;
    for (index, statement) in statements.iter().enumerate() {
        if !statement
            .predicate
            .evidence
            .iter()
            .any(|entry| entry.name == adlc_evidence::MUTATION_OFF_EVIDENCE)
        {
            continue;
        }
        let evidence_valid = report
            .signatures
            .commits
            .get(index)
            .is_some_and(|signature| signature.outcome == required_signature)
            && adlc_evidence::explicit_actor(top, &entries[index].0)? == Some(required_actor)
            && mutation_off(reader, top, id, statement);
        let reason = if !evidence_valid {
            Some(INVALID_MUTATION_OFF.to_owned())
        } else if statement.predicate.eval {
            None
        } else {
            mutation_off_base.clone()
        };
        let valid = reason.is_none();
        if latest_mutation == Some(index) {
            mutation_off_valid = Some(valid);
            mutation_off_reason = reason.clone();
            if required.iter().any(|step| step == "mutation") {
                // The required-step match below decides this receipt.
                continue;
            }
        }
        if let Some(reason) = reason {
            findings.push(reason);
        }
    }
    if existing && let Some(work) = ticket.get("retroactive") {
        let expected = adlc_evidence::retroactive_digest(work)
            .map_err(|_| error("Cannot encode retroactive; restore the approved ticket.", "Restore the approved ticket on the pull request branch, commit it, then retry verify."))?;
        for step in ["base-proof", "certificate"] {
            if let Some(statement) = latest.get(step) {
                let evidence: Vec<_> = statement
                    .predicate
                    .evidence
                    .iter()
                    .filter(|e| e.name == "retroactive")
                    .collect();
                if evidence.len() != 1 || evidence[0].digest != expected {
                    findings.push(format!("The retroactive field differs from the {step} retroactive evidence digest; restore the approved ticket and restart the run."));
                }
            }
        }
    }
    if (existing || (size_present && signals.contains(SignalId::WideChange)))
        && !latest.get("review").is_some_and(|statement| {
            statement.predicate.result == StepResult::Pass
                && statement
                    .predicate
                    .reviewers
                    .iter()
                    .any(|reviewer| reviewer.id == "spec-diff")
        })
    {
        findings.push(if existing {
            "Missing spec-diff review for a retroactive run; run review and publish its certificate."
                .into()
        } else {
            "Missing spec-diff review for wide-change; run review and publish its certificate."
                .into()
        });
    }
    let skipped_closing: Vec<String> = if newer_unknown_closing {
        required
            .iter()
            .filter(|step| {
                matches!(step.as_str(), "certificate" | "minimal")
                    && !latest.contains_key(step.as_str())
            })
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    for step in &required {
        match latest.get(step.as_str()).map(|s| &s.predicate.result) {
            Some(StepResult::Pass) => {}
            Some(StepResult::NotRun { .. }) if step == "mutation" && mutation_error_valid == Some(true) => {}
            Some(StepResult::NotRun { .. }) if step == "mutation" && mutation_error_valid == Some(false) => {
                findings.push(INVALID_MUTATION_ERROR.into());
            }
            Some(StepResult::NotRun { .. }) if step == "mutation" && mutation_off_valid == Some(true) => {}
            Some(StepResult::NotRun { .. }) if step == "mutation" && mutation_off_valid == Some(false) => {
                findings.push(
                    mutation_off_reason
                        .clone()
                        .unwrap_or_else(|| INVALID_MUTATION_OFF.into()),
                );
            }
            Some(StepResult::NotRun { .. }) if waived.iter().any(|w| w.step == *step) => {}
            Some(StepResult::NotRun { .. }) => findings.push(format!(
                "Step {} did not run and no person waived it; run this step, or ask the owner to run adlc-next approve --waive {} before the run closes.",
                report_name(step),
                step,
            )),
            _ if skipped_closing.contains(step) => {}
            _ => findings.push(format!(
                "Missing passing {} statement; run this step and publish its certificate.",
                report_name(step)
            )),
        }
    }
    // A waiver before a move onto a newer base waived a statement of the old base.
    let waived_after_move: Vec<String> = current
        .iter()
        .filter(|s| s.predicate.step == adlc_evidence::WAIVER_STEP)
        .filter_map(|s| {
            adlc_evidence::waived(&s.predicate.evidence).map(|(step, _)| step.to_owned())
        })
        .collect();
    // The gate never requires `visual-check`, but the comment names its valid waiver.
    let waived: Vec<_> = waived
        .into_iter()
        .filter(|w| {
            (required.contains(&w.step) || w.step == VISUAL_CHECK)
                && (moved == 0 || waived_after_move.contains(&w.step))
        })
        .collect();
    // A `visual-check` that did not run is a notice, never a finding (contract §10).
    let visual_not_run = match latest.get(VISUAL_CHECK).map(|s| &s.predicate.result) {
        Some(StepResult::NotRun { reason }) if !waived.iter().any(|w| w.step == VISUAL_CHECK) => {
            Some(reason.clone())
        }
        _ => None,
    };
    let mut expected = adlc_evidence::subject(top, head, Some(head_context))?;
    // A conflict resolution after the certificate (§9.1, "Conflict resolutions").
    let mut carried = resolution_rounds(reader, top, id, &statements, head, &mut findings);
    let mut carried_rebase = None;
    if let Some(certificate) = latest.get("certificate")
        && let [change] = certificate.subject.as_slice()
        && change.digest.patch_id.is_some()
        && change.digest.patch_id != expected.patch_id
    {
        let found =
            match adlc_evidence::resolution::find(top, &change.digest.git_commit, head, base) {
                Ok(found) => found.filter(|found| found.commit == head),
                Err(error) => {
                    findings.push(format!(
                        "Cannot check a conflict resolution at the head: {error}"
                    ));
                    None
                }
            };
        match found.as_ref().map(|found| found.tier) {
            Some(adlc_evidence::resolution::Tier::Mechanical) => {
                let found = found.expect("a found resolution");
                if found.kind == adlc_evidence::resolution::Kind::Rebase {
                    carried_rebase = change.digest.patch_id.clone();
                }
                expected.patch_id = change.digest.patch_id.clone();
                carried = Some((found.commit, "mechanical"));
            }
            Some(adlc_evidence::resolution::Tier::Edited)
                if found.as_ref().is_some_and(|found| {
                    found.kind == adlc_evidence::resolution::Kind::Rebase
                }) =>
            {
                findings.push(format!(
                    "The rebase at {} writes new lines in its conflict resolution, so the certificate does not carry, and a rebase cannot take a resolution round; put the branch back at the certified commit, merge the default branch instead, then run adlc-next next on the run's branch.",
                    report_name(head)
                ))
            }
            Some(adlc_evidence::resolution::Tier::Edited) => findings.push(format!(
                "The conflict resolution at {} writes new lines, so the certificate does not carry; run adlc-next next on the run's branch, and a resolution round checks only the resolution.",
                report_name(head)
            )),
            Some(adlc_evidence::resolution::Tier::Outside) => findings.push(format!(
                "The conflict resolution at {} also changes files without a conflict, so it is not only a resolution; redo the merge with only the conflict resolution, and make other changes in a new run.",
                report_name(head)
            )),
            None => {}
        }
    }
    // A resolution or feedback round keeps the earlier base-proof statement of a retroactive
    // run. Its patch id belongs to the certificate that preceded the round.
    let certified_patch_ids: Vec<&str> = statements
        .iter()
        .filter(|statement| matches!(statement.predicate.step.as_str(), "certificate" | "minimal"))
        .filter_map(|statement| {
            statement
                .subject
                .first()
                .and_then(|subject| subject.digest.patch_id.as_deref())
        })
        .collect();
    let mut express_approved = false;
    let mut approved_config_reason = false;
    let mut approved_preserved_reason = false;
    // A person approved `- No new test:` in a run that is not retroactive (contract §6, "No
    // new test"). The plan approval comes before `test-first` in `latest`, so it is set first.
    let mut approved_no_test = false;
    let mut proof_subject = None;
    let mut checks_not_frozen = false;
    let mut changed_checks = false;
    let mut changed_tests = Vec::new();
    let mut no_test_proof = None;
    let mut test_first_off = false;
    let mut test_first_off_refused = false;
    for statement in latest.values() {
        // Waivers and the statements they waive were checked with their waiver.
        if statement.predicate.step == adlc_evidence::WAIVER_STEP
            || waived.iter().any(|w| w.step == statement.predicate.step)
        {
            continue;
        }
        let changes: Vec<_> = statement
            .subject
            .iter()
            .filter(|s| s.name == "change")
            .collect();
        let [change] = changes.as_slice() else {
            findings.push(
                "Statement subject must name exactly one change; regenerate the statement.".into(),
            );
            continue;
        };
        let digest = &change.digest;
        if matches!(
            statement.predicate.step.as_str(),
            "base-proof"
                | "build"
                | "static-checks"
                | "mutation"
                | "review"
                | "second-opinion"
                | "certificate"
                | "minimal"
        ) && (digest.patch_id.is_none()
            || (digest.patch_id != expected.patch_id
                && digest.patch_id.as_deref() != recorded_patch_id
                && !(statement.predicate.step == "base-proof"
                    && digest
                        .patch_id
                        .as_deref()
                        .is_some_and(|patch| certified_patch_ids.contains(&patch)))))
            && !mutation_covers(
                reader,
                top,
                (id, folder),
                &statements,
                statement,
                expected.patch_id.as_deref(),
                &is_test,
            )
        {
            findings.push(format!(
                "Missing or different patch id for {}; review and certify the current pull request change.",
                report_name(&statement.predicate.step),
            ));
        }
        // A mechanical rebase rewrote the certified commit: its patch id names the head.
        let carried_subject = carried_rebase
            .as_ref()
            .filter(|patch| digest.patch_id.as_ref() == Some(*patch))
            .map(|_| head.to_owned());
        let Some(subject) = (match matching_subject(
            top,
            change_context,
            head,
            digest,
            statement.predicate.step == "plan-approval",
            (statement.predicate.step == "base-proof")
                .then(|| format!(".adlc/changes/{folder}/ticket.json"))
                .as_deref(),
        )? {
            Some(subject) => Some(subject),
            None => carried_subject,
        }) else {
            findings.push(format!(
                "Wrong subject for {}; certify a commit in this pull request's history.",
                report_name(&statement.predicate.step)
            ));
            continue;
        };
        if statement.predicate.result == StepResult::Pass {
            match statement.predicate.step.as_str() {
                "test-first" => {
                    let record = evidence_blob(reader, top, id, statement, "no-test-proof")
                        .and_then(|bytes| no_test_proof_record(&bytes));
                    let approved = approved_no_test
                        && record.as_ref().is_some_and(|(kind, _)| kind == "approved");
                    // Test-first off: no failing test came first, so the run must change a
                    // test by its head (contract §10, "Test-first off").
                    let off = record.as_ref().is_some_and(|(kind, _)| kind == "off");
                    if off {
                        let index = statements.iter().position(|s| std::ptr::eq(s, *statement));
                        let signed = index.is_some_and(|index| {
                            report
                                .signatures
                                .commits
                                .get(index)
                                .is_some_and(|signature| signature.outcome == required_signature)
                        });
                        let actor_run = match index {
                            Some(index) => {
                                adlc_evidence::explicit_actor(top, &entries[index].0)?
                                    == Some("run")
                            }
                            None => false,
                        };
                        let source = evidence_blob(reader, top, id, statement, "no-test-proof")
                            .and_then(|bytes| no_test_proof_source(&bytes));
                        let merge = git::merge_base(top, base, head)?;
                        let diff = adlc_signals::diff_between(top, &merge, head).map_err(|_| {
                            error(
                                "Cannot read the run's diff to find its changed tests; fetch the pull request history.",
                                git::HISTORY_NEXT,
                            )
                        })?;
                        let packs = adlc_packs::manifest::builtin().map_err(|e| {
                            error(
                                format!("Cannot read the built-in packs: {}", e.message),
                                e.next,
                            )
                        })?;
                        let facts = crate::test_first_off::Facts {
                            signed,
                            actor_run,
                            eval: statement.predicate.eval,
                            source,
                            base: test_first_off_base(policy),
                            behavior_change: signals.contains(SignalId::BehaviorChange),
                            changed_test: adlc_packs::test_data::changes_a_test(
                                &diff,
                                packs,
                                &policy.test_data,
                            ),
                        };
                        if let Some(problem) = crate::test_first_off::problem(&facts) {
                            findings.push(problem);
                            test_first_off_refused = true;
                        } else {
                            test_first_off = true;
                        }
                    }
                    let (_, changed) = test_first_tests(
                        top,
                        change_context,
                        base,
                        &subject,
                        head,
                        "test-first",
                        signals.contains(SignalId::BehaviorChange),
                        // The off rule above decides the changed test of such a run.
                        approved || off,
                        Some((mutation_tree.as_deref(), &is_test)),
                        &policy.test_data,
                        &mut findings,
                    )?;
                    changed_tests.extend(changed);
                    // An `off` record that the gate refused is no pass without a failing test.
                    no_test_proof = record
                        .filter(|_| !off || test_first_off)
                        .map(|(_, reason)| reason);
                }
                "base-proof" => proof_subject = Some((subject, *statement)),
                _ => {}
            }
        }
        if statement.predicate.step == "plan-approval"
            && statement.predicate.result == StepResult::Pass
        {
            let path = format!(".adlc/changes/{folder}/spec.md");
            let bytes = git::file(top, head, &path)?.ok_or_else(|| {
                error(
                    "Restore spec.md before checking plan approval.",
                    "Restore spec.md on the pull request branch, commit it, then retry verify.",
                )
            })?;
            let text =
                std::str::from_utf8(&bytes).map_err(|_| error("Fix spec.md: it must be UTF-8.", "Save spec.md as UTF-8 on the pull request branch, commit it, then retry verify."))?;
            let spec = adlc_ticket::spec::parse(text).map_err(|_| {
                error(
                    "Fix the required headings in spec.md before checking plan approval.",
                    "Fix spec.md on the pull request branch, commit it, then retry verify.",
                )
            })?;
            // The approved text must show the same in every place (contract §4).
            findings.extend(
                adlc_ticket::spec::check_hidden_characters(text)
                    .into_iter()
                    .map(|problem| format!("spec.md: {}", problem.message)),
            );
            // Old retroactive chains did not require this section. Request
            // intent was introduced with it, so those chains must include it.
            if !signals.contains(SignalId::Retroactive)
                || ticket["retroactive"]["intent"]["source"] == "request"
            {
                findings.extend(
                    spec.check_retroactive(signals.contains(SignalId::Retroactive))
                        .into_iter()
                        .map(|problem| problem.message),
                );
            }
            // An approval of the current plan covers each signal raised after it. The
            // signal's own steps prove it (contract §10, "Signals after approval at the gate").
            let covered = adlc_ticket::approval::covered_ticket(&spec, ticket);
            let approval = adlc_evidence::approval_evidence(&statement.predicate.evidence);
            let checks = adlc_ticket::approval::checks_hash(&spec);
            let legacy = approved_before(statement, APPROVAL_V3_SINCE);
            let verdict = approval
                .map(|approval| adlc_ticket::approval::plan_verdict(&approval, legacy, &covered));
            if let Some(adlc_ticket::approval::PlanVerdict::NewerSchema(schema)) = &verdict {
                findings.push(format!(
                    "Approval schema {schema} is newer than this gate; update adlc-next on the gate."
                ));
            } else if verdict != Some(adlc_ticket::approval::PlanVerdict::Covers) {
                findings.push(
                    "Plan approval does not cover the current spec and decisions; ask the owner to approve the updated plan.".into(),
                );
            } else if approval.is_some_and(|approval| approval.checks.is_none())
                && !approved_before_checks(statement)
            {
                findings.push(
                    "Plan approval does not record the approved Appendix checks (approved-checks); ask the owner to approve the plan again with a current adlc-next.".into(),
                );
            } else {
                checks_not_frozen = approval.is_some_and(|approval| approval.checks.is_none());
                // Build runs the current checks; a change shows in the comment (contract §10).
                changed_checks = approval.is_some_and(|approval| {
                    approval.checks.is_some_and(|approved| approved != checks)
                });
                express_approved = express_signed;
                if !existing
                    && spec
                        .config_no_test_reason()
                        .is_some_and(|reason| !reason.trim().is_empty())
                    && let Some((_, entry)) = statements
                        .iter()
                        .zip(&report.signatures.commits)
                        .rfind(|(s, _)| s.predicate.step == "plan-approval")
                    && entry.outcome == adlc_evidence::Outcome::Certified
                    && adlc_evidence::actor(top, &entry.sha)? == "person"
                {
                    approved_no_test = true;
                }
                if existing
                    && spec
                        .config_no_test_reason()
                        .is_some_and(|reason| !reason.trim().is_empty())
                    && let Some((_, entry)) = statements
                        .iter()
                        .zip(&report.signatures.commits)
                        .rfind(|(s, _)| s.predicate.step == "plan-approval")
                    && entry.outcome == adlc_evidence::Outcome::Certified
                    && adlc_evidence::actor(top, &entry.sha)? == "person"
                {
                    approved_config_reason = true;
                }
                if existing
                    && spec.no_new_test_route().is_some()
                    && let Some((_, entry)) = statements
                        .iter()
                        .zip(&report.signatures.commits)
                        .rfind(|(s, _)| s.predicate.step == "plan-approval")
                    && entry.outcome == adlc_evidence::Outcome::Certified
                    && adlc_evidence::actor(top, &entry.sha)? == "person"
                {
                    approved_preserved_reason = true;
                }
            }
        }
    }
    crate::base_move::check(
        reader,
        top,
        change_context,
        head,
        &statements,
        moved,
        &mut findings,
    )?;
    let flaky = crate::flaky::check(reader, top, id, &statements, redactor, &mut findings);
    crate::capabilities::base_failures(reader, top, id, &statements, &mut findings);
    crate::deferred::check(reader, top, id, &statements, &mut findings);
    let unproven_records =
        crate::unproven::check(reader, top, id, &statements, redactor, &mut findings);
    let unproven: Vec<String> = unproven_records
        .iter()
        .map(|record| record.line.clone())
        .collect();
    let known_base =
        crate::known_base::check(reader, top, id, &statements, redactor, &mut findings);
    crate::review_eval::check(
        reader,
        top,
        id,
        trusted_base,
        head,
        &statements,
        &mut findings,
    );
    let practices =
        crate::practices::check(reader, view, id, folder, diff, &statements, &mut findings);
    let reviews = crate::capabilities::check(
        reader,
        top,
        id,
        &statements,
        redactor,
        mutation_error_valid == Some(true),
        mutation_off_valid == Some(true),
    );
    let rounds = crate::round_scope::check(
        reader,
        top,
        id,
        folder,
        &statements,
        entries,
        &report.signatures,
        policy,
        &is_test,
        redactor,
        &mut findings,
    );
    findings.extend(retroactive_findings);
    let changed_branch_tests = branch_removals.changed.clone();
    let removed_branch_tests = branch_removals.removed.clone();
    findings.extend(branch_removals.findings);
    let mut config_only_no_test = false;
    let mut preserved_behaviour_no_test = false;
    let mut preserved_ci = None;
    if let Some((subject, proof_statement)) = proof_subject {
        let mut frozen_subject = subject.clone();
        let mut config_only = false;
        let mut preserved_behaviour = false;
        if approved_config_reason
            && signals.contains(SignalId::BehaviorChange)
            && let Some(work) = &summary
            && let Some(plan) = preceding_approval(&statements)
            && statements
                .iter()
                .zip(&report.signatures.commits)
                .rfind(|(s, _)| s.predicate.step == "base-proof")
                .is_some_and(|(_, entry)| entry.outcome == adlc_evidence::Outcome::Certified)
            && let [change] = proof_statement.subject.as_slice()
            && let Some(anchor) = matching_subject_with_plan(
                top,
                change_context,
                head,
                &change.digest,
                false,
                Some(&format!(".adlc/changes/{folder}/ticket.json")),
                Some(plan),
            )?
            && approved_config_at_proof(
                top,
                change_context,
                head,
                &anchor,
                &statements,
                &report.signatures.commits,
            )?
            && config_only_exemption(top, trusted_base, head, &anchor, &work.head, folder)?
        {
            if config_proof_evidence(reader, top, id, ticket, proof_statement) {
                config_only = true;
                frozen_subject = anchor;
            } else {
                findings.push("Missing or invalid base-proof evidence for the config-only exemption; restore and publish the run's original evidence ref, then retry verify.".into());
            }
        }
        let proof_spec = git::file(top, &subject, &format!(".adlc/changes/{folder}/spec.md"))?
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .and_then(|text| adlc_ticket::spec::parse(&text).ok());
        let proof_route = proof_spec
            .as_ref()
            .is_some_and(|spec| spec.no_new_test_route().is_some());
        let head_route = covered.as_ref().is_some_and(|covered| {
            covered.retroactive.is_some()
                && adlc_ticket::spec::no_new_test_reason_in_section(&covered.behavior_choices)
                    .is_some()
                && !adlc_ticket::spec::kept_behaviour_lines_in_section(&covered.behavior_choices)
                    .is_empty()
        });
        let proof_kind = evidence_blob(reader, top, id, proof_statement, "base-proof")
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|record| record["kind"].as_str().map(str::to_owned));
        // A plan that changes existing tests cannot keep every behaviour. ADLC ignores its
        // `- No new test:` line and checks the run on the normal route. Only the recorded change
        // `B..H` counts here; an `H..HEAD` edit stays on the preserved-behaviour route.
        let plan_changes_tests = covered.as_ref().is_some_and(|covered| {
            covered
                .changed_tests
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty())
        }) || proof_spec
            .as_ref()
            .is_some_and(|spec| !spec.changed_test_paths().is_empty());
        let route_ignored = !config_only
            && (head_route || proof_route)
            && match &summary {
                Some(work) => adlc_packs::existing_test_change::preserved_route_ignored_in_change(
                    top,
                    &work.base,
                    &work.head,
                    folder,
                    plan_changes_tests,
                    packs,
                    &policy.test_data,
                )
                .is_some(),
                None => plan_changes_tests,
            };
        let requested = ((head_route || proof_route) && !route_ignored)
            || proof_kind.as_deref() == Some(adlc_packs::base_proof::PRESERVED_BEHAVIOUR_KIND);
        if requested && !config_only {
            let mut ok = true;
            let changed_test_paths = if let Some(work) = &summary {
                match adlc_packs::existing_test_change::preserved_changes(
                    top,
                    &work.base,
                    &work.head,
                    head,
                    packs,
                    &policy.test_data,
                ) {
                    Ok(paths) => Some(paths),
                    Err(_) => {
                        ok = false;
                        findings.push(
                            "Cannot read the tests of the preserved-behaviour route; fetch the base, recorded head and pull request history, then retry verify."
                                .into(),
                        );
                        None
                    }
                }
            } else {
                None
            };
            if !preserved_proof_evidence(reader, top, id, ticket, proof_statement) {
                ok = false;
                findings.push("Missing or invalid base-proof evidence for the preserved-behaviour route; restore and publish the run's original evidence ref, then retry verify.".into());
            }
            let approval_ok = if !approved_preserved_reason {
                findings.push("The preserved-behaviour route needs a verified person's approval of the plan with its reason and kept behaviours; automatic approval by the pull request author does not count.".into());
                false
            } else if proof_statement.subject.len() == 1 {
                if approved_preserved_at_proof(
                    top,
                    change_context,
                    head,
                    &subject,
                    &statements,
                    &report.signatures.commits,
                )? {
                    true
                } else {
                    findings.push("The preserved-behaviour route needs a person's approval that covers the plan text with its reason and kept behaviours at the proof and comes before the proof; ask the owner to approve the changed plan.".into());
                    false
                }
            } else {
                false
            };
            ok &= approval_ok;
            if !head_route {
                ok = false;
                findings.push("The preserved-behaviour route needs the current approved plan to keep the `- No new test:` reason and its `- Keeps:` behaviours; restore them or ask the owner to approve the plan again.".into());
            }
            let scope: Vec<String> = ticket["scope"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|entry| entry.as_str().map(str::to_owned))
                .collect();
            let outside: Vec<String> = diff
                .files
                .iter()
                .flat_map(|file| {
                    std::iter::once(file.path.clone())
                        .chain(file.status.renamed_from().map(str::to_owned))
                })
                .filter(|path| !adlc_packs::plan_scope::planned(path, &scope, folder))
                .collect();
            if !outside.is_empty() {
                ok = false;
                let paths = outside
                    .iter()
                    .map(|path| format!("`{path}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                findings.push(format!(
                    "The preserved-behaviour route refuses changes outside the approved plan scope: {paths}."
                ));
            }
            if let Some(changed) = &changed_test_paths
                && !changed.is_empty()
            {
                ok = false;
                let paths = changed
                    .iter()
                    .map(|path| format!("`{path}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                findings.push(format!(
                    "The preserved-behaviour route refuses tests in B..HEAD that are deleted, renamed or changed beyond an append: {paths}."
                ));
            }
            let mut expected: Vec<String> = covered
                .as_ref()
                .filter(|covered| covered.retroactive.is_some())
                .map(|covered| {
                    adlc_ticket::spec::kept_behaviour_lines_in_section(&covered.behavior_choices)
                        .into_iter()
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if let Some(spec) = &proof_spec {
                for behaviour in spec.kept_behaviours() {
                    if !expected.iter().any(|known| known == behaviour) {
                        expected.push(behaviour.to_owned());
                    }
                }
            }
            match preserved_tests_review(reader, top, id, head, &statements, &expected)? {
                Ok(()) => {}
                Err(message) => {
                    ok = false;
                    findings.push(message);
                }
            }
            let required_ci = preserved_required_ci(
                top,
                trusted_base,
                head,
                &latest,
                clock,
                redactor,
                &mut findings,
            );
            if !required_ci {
                ok = false;
            }
            preserved_ci = Some(required_ci);
            preserved_behaviour = ok;
        }
        let (skipped, changed) = test_first_tests(
            top,
            change_context,
            base,
            &frozen_subject,
            head,
            "base-proof",
            signals.contains(SignalId::BehaviorChange),
            config_only || preserved_behaviour,
            None,
            &policy.test_data,
            &mut findings,
        )?;
        config_only_no_test = skipped && config_only;
        preserved_behaviour_no_test = preserved_behaviour;
        changed_tests.extend(changed);
    }
    // Name the trust-root opening in the comment whenever the policy decided after the
    // plan in a run that changes the trust root.
    // Only a decision that the gate accepts counts.
    let trust_root_opened = ids.contains(&SignalId::TrustRootChange)
        && (waived.iter().any(|waiver| waiver.grant.is_some())
            || gate_record.as_ref().is_some_and(|record| {
                record.decisions.iter().any(|decision| {
                    adlc_signals::gates::DECISION_GATES.contains(&decision.gate.as_str())
                        && decision_by_grant(
                            policy,
                            &changed,
                            &ids,
                            grant.as_ref().map(|(id, grant)| (id.as_str(), grant)),
                            decision,
                        )
                })
            }))
        && policy.human_gates.as_ref().is_some_and(|table| {
            !table.keeps_decisions(&ids, &changed, grant.as_ref().map(|(_, grant)| grant))
        });
    // A test that a review fix changed is already named by its fix evidence. The
    // gate does not report it a second time as a test changed after test-first.
    let fixed = fixed_paths(reader, top, id, &statements);
    changed_tests.retain(|path| !fixed.contains(path));
    let mut newer_steps_raw: Vec<String> = Vec::new();
    let mut newer_steps: Vec<String> = Vec::new();
    let mut versions: Vec<String> = Vec::new();
    for entry in &newer_writers {
        let raw = if entry.step.is_empty() {
            "unknown"
        } else {
            entry.step.as_str()
        };
        if !newer_steps_raw.iter().any(|step| step == raw) {
            newer_steps_raw.push(raw.to_string());
            newer_steps.push(redactor.scrub(raw));
        }
        if !versions.iter().any(|version| version == &entry.version) {
            versions.push(entry.version.clone());
        }
    }
    let fail_newer = matches!(policy.newer_writer, crate::policy::NewerWriter::Fail);
    let mut producer_warnings = Vec::new();
    let mut newer_writer_warn = false;
    if !newer_writers.is_empty() {
        let writers = if versions.is_empty() {
            "an unknown version".to_string()
        } else {
            versions
                .iter()
                .map(|version| {
                    format!(
                        "adlc-next {}",
                        crate::report::name(&redactor.scrub(version))
                    )
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let gate = crate::report::name(&redactor.scrub(env!("CARGO_PKG_VERSION")));
        let line = format!(
            "Newer writer: {writers} wrote statements this gate does not know; this gate is adlc-next {gate}. Update the gate pin to a release that reads the data, or publish a release that reads the data."
        );
        if fail_newer {
            findings.push(line);
        } else {
            producer_warnings.push(line);
            newer_writer_warn = true;
        }
    }
    let spec_path = format!(".adlc/changes/{folder}/spec.md");
    let mut rows = crate::matrix::rows(&crate::matrix::Facts {
        statements: current,
        required: &required,
        waived: &waived,
        redactor,
        head,
        flaky: !flaky.is_empty(),
        known_base: !known_base.is_empty(),
        unproven: &unproven_records,
        changed_tests: changed_tests.len(),
        changed_checks,
        checks_not_frozen,
        express_approved,
        github_approved: gate_record.as_ref().is_some_and(|record| {
            record
                .decisions
                .iter()
                .any(|decision| decision.approver == adlc_evidence::Approver::Github.as_str())
        }),
        no_test_proof: no_test_proof.is_some(),
        test_first_off,
        test_first_off_refused,
        config_only_no_test,
        preserved_behaviour_no_test,
        retroactive: existing,
        mutation_incomplete: mutation_error_valid == Some(true),
        mutation_off: mutation_off_valid == Some(true),
        zero_mutants: crate::capabilities::no_mutants(reader, top, id, &statements, redactor)
            .is_some(),
        carried: carried.is_some(),
    });
    if !skipped_closing.is_empty() {
        rows.retain(|row| !skipped_closing.contains(&row.step));
        rows.extend(crate::matrix::newer_writer_rows(
            &skipped_closing,
            fail_newer,
        ));
    }
    if !newer_writers.is_empty() {
        rows.retain(|row| !newer_steps_raw.contains(&row.step));
        rows.extend(crate::matrix::newer_writer_rows(&newer_steps, fail_newer));
    }
    let matrix = crate::matrix::Matrix {
        rows,
        level: recorded_size.clone(),
        spec: git::file(top, head, &spec_path)
            .ok()
            .flatten()
            .map(|_| spec_path),
    };
    Ok(Checked {
        findings,
        retroactive: summary,
        express_approved,
        violations,
        gate_record,
        trust_root_opened,
        grant: grant.map(|(id, _)| id),
        config_only_no_test,
        preserved_behaviour_no_test,
        preserved_ci,
        changed_tests,
        changed_branch_tests,
        removed_branch_tests,
        no_test_proof,
        changed_checks,
        flaky,
        unproven,
        known_base,
        reviews,
        rounds,
        practices,
        checks_not_frozen,
        waived,
        visual_not_run,
        delegated,
        countersigned,
        carried,
        matrix,
        producer_warnings,
        producer_disclosures: Vec::new(),
        statement_signatures: report
            .signatures
            .commits
            .iter()
            .map(|entry| (entry.outcome.clone(), entry.delegation.clone()))
            .collect(),
        newer_writer_warn,
    })
}

/// Checks each resolution round of the chain: its record names the certificate before it, and
/// the resolution that its commit holds is the one that the round checked. Returns the commit
/// of the last round when its certificate closes the chain, so the comment names it.
fn resolution_rounds(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statements: &[Statement],
    head: &str,
    findings: &mut Vec<String>,
) -> Option<(String, &'static str)> {
    let mut carried = None;
    for (at, statement) in statements.iter().enumerate() {
        if statement.predicate.step != adlc_evidence::RESOLUTION_STEP {
            continue;
        }
        let record: Option<Value> = evidence_blob(
            reader,
            top,
            run,
            statement,
            adlc_evidence::RESOLUTION_EVIDENCE,
        )
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .filter(|record: &Value| record["schema"] == adlc_evidence::RESOLUTION_SCHEMA);
        let certified = at
            .checked_sub(1)
            .and_then(|before| statements[before].subject.first())
            .map(|subject| subject.digest.git_commit.clone());
        let holds = record.as_ref().is_some_and(|record| {
            let text = |key: &str| record[key].as_str().unwrap_or_default();
            Some(text("certified")) == certified.as_deref()
                && git::is_ancestor(top, text("commit"), head).unwrap_or(false)
                && adlc_evidence::resolution::find(
                    top,
                    text("certified"),
                    text("commit"),
                    text("defaultTip"),
                )
                .ok()
                .flatten()
                .is_some_and(|found| {
                    found.tier != adlc_evidence::resolution::Tier::Outside
                        && found.diff == text("diff")
                })
        });
        if !holds {
            findings.push(
                "A resolution round does not hold: its record does not name the certificate before it, or the resolution in its commit is not the one it checked; fetch the run's branch and evidence ref, or start a new run.".into(),
            );
            continue;
        }
        // Only the round that the last certificate closes carries the head.
        let closes = statements[at + 1..]
            .iter()
            .position(|statement| statement.predicate.step == "certificate")
            .map(|offset| at + 1 + offset);
        let last = statements
            .iter()
            .rposition(|statement| statement.predicate.step == "certificate");
        carried = (closes.is_some() && closes == last).then(|| {
            let commit = record.as_ref().expect("a checked record")["commit"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            (commit, "resolution round")
        });
    }
    carried
}

/// Checks the `run-grant` of the closing statement: its signature by a base grant key,
/// its repository, its request, and its issue time, expiry and length at the closing
/// statement's time. That time counts only within the bounds of `clock`. Returns
/// the grant's id and the grant when it holds. A grant that does not hold is a violation.
#[allow(clippy::too_many_arguments)]
fn run_grant(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statements: &[Statement],
    ticket: &Value,
    policy: &BasePolicy,
    host: &dyn HostVerifier,
    clock: &crate::times::Clock<'_>,
    report_name: &dyn Fn(&str) -> String,
    violations: &mut Vec<String>,
) -> Option<(String, adlc_signals::grants::Grant)> {
    use adlc_signals::grants::{Binding, RUN_GRANT_SCHEMA, RunGrant};
    let closing_at = statements
        .iter()
        .rposition(|st| adlc_evidence::closing(&st.predicate.step))?;
    let closing = &statements[closing_at];
    if !closing
        .predicate
        .evidence
        .iter()
        .any(|e| e.name == "run-grant")
    {
        return None;
    }
    let record = evidence_blob(reader, top, run, closing, "run-grant")
        .and_then(|bytes| serde_json::from_slice::<RunGrant>(&bytes).ok())
        .filter(|record| record.schema == RUN_GRANT_SCHEMA);
    let Some(record) = record else {
        violations.push("Cannot read the run-grant evidence of the closing statement; publish the run's evidence ref, or restart the run.".into());
        return None;
    };
    let fail = |reason: &str| {
        format!(
            "The run's grant {} does not hold: {reason} A person must decide in a new run.",
            report_name(&record.id)
        )
    };
    if adlc_signals::grants::id(record.grant.as_bytes()) != record.id {
        violations.push(fail("its id does not match the grant file."));
        return None;
    }
    let Some(table) = policy.human_gates.as_ref() else {
        violations.push(fail(
            "the trusted base has no humanGates section, so no grant key is listed.",
        ));
        return None;
    };
    // The run writes the closing statement's time, so it counts only within bounds
    // that the run does not write (contract §10, "Statement times").
    if let Err(reason) = clock.relies(statements, closing_at) {
        violations.push(fail(&reason));
        return None;
    }
    let repository = host.repository();
    let binding = Binding {
        repository: repository.as_deref(),
        request: ticket["request"]["text"].as_str().unwrap_or_default(),
        at: &closing.predicate.time,
        // A terminal grant lasts at most 30 days (contract §12, "Run grants").
        terminal: record.commit.is_some(),
    };
    let checked = match &record.commit {
        // A terminal grant: a person's signed commit, checked like a person's approval.
        Some(raw) => terminal_grant(top, policy, host, raw, &record.grant).and_then(|()| {
            let grant = adlc_signals::grants::Grant::parse(record.grant.as_bytes())?;
            grant.binds(&binding).map_err(|(_, reason)| reason)?;
            Ok(grant)
        }),
        None => adlc_signals::grants::check(
            top,
            table,
            record.grant.as_bytes(),
            record.signature.as_bytes(),
            &binding,
        ),
    };
    match checked {
        Ok(grant) => Some((record.id, grant)),
        Err(reason) => {
            violations.push(fail(&reason));
            None
        }
    }
}

/// A plan approval with `Adlc-Approval-Source: prompt` holds unless the trusted base sets
/// `humanGates.promptApproval` to `off`. A person plan approval whose source cannot be read
/// is a violation too, so an unknown source never passes.
fn prompt_approvals(
    top: &Path,
    statements: &[Statement],
    entries: &[(String, Vec<u8>)],
    policy: &BasePolicy,
    report_name: &dyn Fn(&str) -> String,
    violations: &mut Vec<String>,
) {
    let allowed = policy
        .human_gates
        .as_ref()
        .is_none_or(|table| table.prompt_approval_allowed);
    for (statement, (sha, _)) in statements.iter().zip(entries) {
        if statement.predicate.step != "plan-approval" {
            continue;
        }
        let source = adlc_evidence::approval_source(top, sha).ok().flatten();
        if source.is_none() && adlc_evidence::actor(top, sha).is_ok_and(|actor| actor == "person") {
            violations.push(format!(
                "The plan approval in {} has an Adlc-Approval-Source that cannot be read. A person must approve the plan in a new run: in the chat, on ADLC's page, or with adlc-next approve or approve --remote.",
                report_name(sha)
            ));
            continue;
        }
        if source == Some(adlc_evidence::ApprovalSource::Prompt) && !allowed {
            violations.push(format!(
                "The plan approval in {} came from the harness's question prompt, and the trusted base does not allow prompt approvals (humanGates.promptApproval). A person must approve the plan in a new run: in the chat, on ADLC's page, or with adlc-next approve or approve --remote.",
                report_name(sha)
            ));
        }
    }
}

/// Checks each plan approval that came from a remote decision: its source and its
/// `remote-decision` evidence go together, the decision's signature verifies with a key in
/// the trusted base's `humanGates.grantKeys`, and the decision binds to this repository,
/// this run, the approved plan and checks, and the statement's time. Each decision counts
/// once in the chain. When the trusted base sets `humanGates.remoteApproval` to
/// `required`, a person plan approval without a remote decision is a violation too. Any
/// doubt is a violation.
#[allow(clippy::too_many_arguments)]
fn remote_approvals(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statements: &[Statement],
    entries: &[(String, Vec<u8>)],
    policy: &BasePolicy,
    host: &dyn HostVerifier,
    clock: &crate::times::Clock<'_>,
    report_name: &dyn Fn(&str) -> String,
    violations: &mut Vec<String>,
) -> Vec<adlc_evidence::Delegation> {
    use adlc_signals::remote::{self, Action, Expected, RECORD_SCHEMA, Record};
    let mut used: Vec<String> = Vec::new();
    let mut delegations = Vec::new();
    let required = policy
        .human_gates
        .as_ref()
        .is_some_and(|table| table.remote_approval_required);
    for (at, (statement, (sha, _))) in statements.iter().zip(entries).enumerate() {
        if statement.predicate.step != "plan-approval" {
            continue;
        }
        let source = adlc_evidence::approval_source(top, sha).ok().flatten();
        let evidence = adlc_evidence::approval_evidence(&statement.predicate.evidence);
        let remote_source = source == Some(adlc_evidence::ApprovalSource::Remote);
        let remote_evidence = evidence.is_some_and(|evidence| evidence.remote.is_some())
            || statement
                .predicate
                .evidence
                .iter()
                .any(|entry| entry.name == adlc_evidence::REMOTE_DECISION_EVIDENCE);
        let fail = |reason: &str| {
            format!(
                "The remote approval in {} does not hold: {reason} A person must approve the plan in a new run.",
                report_name(sha)
            )
        };
        if !remote_source && !remote_evidence {
            // A base that requires remote approvals accepts no other person approval:
            // a signer that the host accepts as a person may run in the agent's machine.
            if required && adlc_evidence::actor(top, sha).is_ok_and(|actor| actor == "person") {
                violations.push(fail(
                    "the trusted base requires every person plan approval to come from a remote decision (humanGates.remoteApproval), and this one does not.",
                ));
            }
            continue;
        }
        let Some(evidence) = evidence.filter(|evidence| evidence.remote.is_some()) else {
            violations.push(fail(
                "its evidence is not approved-plan, approved-checks, approval-schema and remote-decision.",
            ));
            continue;
        };
        if !remote_source {
            violations.push(fail(
                "it carries a remote decision but not Adlc-Approval-Source: remote.",
            ));
            continue;
        }
        let record = evidence_blob(
            reader,
            top,
            run,
            statement,
            adlc_evidence::REMOTE_DECISION_EVIDENCE,
        )
        .and_then(|bytes| serde_json::from_slice::<Record>(&bytes).ok())
        .filter(|record| record.schema == RECORD_SCHEMA);
        let Some(record) = record else {
            violations.push(fail(
                "cannot read its remote-decision evidence; publish the run's evidence ref.",
            ));
            continue;
        };
        if remote::id(record.decision.as_bytes()) != record.id {
            violations.push(fail("its id does not match the decision file."));
            continue;
        }
        if used.contains(&record.id) {
            violations.push(fail(&format!(
                "the decision {} approved an earlier plan approval of this chain.",
                report_name(&record.id)
            )));
            continue;
        }
        used.push(record.id.clone());
        let Some(table) = policy.human_gates.as_ref() else {
            violations.push(fail(
                "the trusted base has no humanGates section, so no owner key is listed.",
            ));
            continue;
        };
        let Some(checks) = evidence.checks else {
            violations.push(fail("it has no approved-checks entry."));
            continue;
        };
        if let Err(reason) = clock.relies(statements, at) {
            violations.push(fail(&reason));
            continue;
        }
        let question = remote::approval_question(evidence.plan);
        let repository = host.repository();
        let expected = Expected {
            repository: repository.as_deref(),
            run,
            action: Action::Approve,
            question: Some(question.as_deref().unwrap_or("(invalid plan digest)")),
            plan: Some(evidence.plan),
            checks: Some(checks),
            // The gated signals that the statement records must be signed in the decision.
            // A decision without `signals` covers none.
            signals: Some(&statement.predicate.signals),
            commit: None,
            round: None,
            items: None,
            generation: None,
            answers: None,
            options: None,
            at: &statement.predicate.time,
        };
        match remote::check(
            top,
            &table.grant_key_values,
            record.decision.as_bytes(),
            record.signature.as_bytes(),
            &expected,
        ) {
            // The owner's signature covers the key and its expiry, with the repository,
            // the run and the plan.
            Ok(decision) => {
                if let (Some(key), Some(expires)) = (decision.signer, decision.signer_expires) {
                    delegations.push(adlc_evidence::Delegation {
                        id: record.id,
                        key,
                        expires,
                        from: None,
                    });
                }
            }
            Err((_, reason)) => violations.push(fail(&reason)),
        }
    }
    delegations
}

/// Where the trusted base sets `humanGates.ownerCountersign` to `required`, checks the
/// chain against the owner's countersignature (contract §10, "Owner countersignature"):
///
/// - Every statement with the actor `person` is a plan approval or a feedback round whose
///   source is `remote`. The checks of "Remote approvals" and "Remote reopens" judge its
///   decision.
/// - The chain ends with a closing statement, and origin holds a `countersign` decision for
///   that exact commit, this run and this repository. An owner key in the trusted base's
///   `humanGates.grantKeys` signed it, and it holds at the gate's clock.
///
/// Any doubt is a violation. Returns the decision's id and the closing statement commit
/// when the countersignature holds. With the setting off, it checks nothing.
#[allow(clippy::too_many_arguments)]
fn owner_countersignature(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statements: &[Statement],
    entries: &[(String, Vec<u8>)],
    policy: &BasePolicy,
    host: &dyn HostVerifier,
    clock: &crate::times::Clock<'_>,
    report_name: &dyn Fn(&str) -> String,
    violations: &mut Vec<String>,
) -> Option<(String, String)> {
    use adlc_signals::remote::{self, Action, Expected};
    let table = policy
        .human_gates
        .as_ref()
        .filter(|table| table.owner_countersign_required)?;
    // Only the owner's remote decisions count as a person's statements.
    for (statement, (sha, _)) in statements.iter().zip(entries) {
        let step = statement.predicate.step.as_str();
        match adlc_evidence::actor(top, sha) {
            Ok(actor) if actor != "person" => continue,
            Ok(_) => {}
            Err(_) => {
                violations.push(format!(
                    "Cannot read the actor of {}. The trusted base requires the owner's countersignature (humanGates.ownerCountersign), so the gate checks every person statement. Publish the run's certificate ref again, or start a new run.",
                    report_name(sha)
                ));
                continue;
            }
        }
        let remote = matches!(
            adlc_evidence::approval_source(top, sha),
            Ok(Some(adlc_evidence::ApprovalSource::Remote))
        );
        if !(remote && (step == "plan-approval" || step == adlc_evidence::FEEDBACK_ROUND_STEP)) {
            violations.push(format!(
                "The person statement {} ({step}) is not the owner's remote decision. The trusted base requires the owner's countersignature (humanGates.ownerCountersign), and then only a remote plan approval or a remote reopen counts as a person's statement. A person must decide in a new run with a signed remote decision: on ADLC's remote-decision page in an OpenCode chat on their own clone, or with adlc-next approve --remote or reopen --remote.",
                report_name(sha)
            ));
        }
    }
    let fail = |reason: &str| {
        format!(
            "The owner's countersignature of run {run} does not hold: {reason} The trusted base requires it (humanGates.ownerCountersign). Ask the owner to countersign from their own clone, on ADLC's remote-decision page in an OpenCode chat there (action countersign) or with adlc-next countersign --remote --run {run}. Then run the gate again."
        )
    };
    let Some((tip, _)) = entries.last().filter(|_| {
        statements
            .last()
            .is_some_and(|last| adlc_evidence::closing(&last.predicate.step))
    }) else {
        violations.push(fail(
            "the run's chain does not end with a closing statement.",
        ));
        return None;
    };
    let found = match reader.countersignature(top, run, tip) {
        Ok(found) => found,
        Err(error) => {
            violations.push(fail(&format!("{} {}", error.message, error.next)));
            return None;
        }
    };
    if !found {
        violations.push(fail(&format!(
            "origin holds no countersignature of the closing statement {}.",
            report_name(tip)
        )));
        return None;
    }
    let decision = adlc_evidence::countersign_ref(run, tip)
        .map_err(|error| format!("{} {}", error.message, error.next))
        .and_then(|reference| {
            git::resolve(top, &reference)
                .map_err(|error| format!("{} {}", error.message, error.next))
        })
        .and_then(|commit| adlc_evidence::read_remote_decision(top, &commit));
    let (bytes, signature) = match decision {
        Ok(files) => files,
        Err(reason) => {
            violations.push(fail(&reason));
            return None;
        }
    };
    let question = remote::countersign_question(tip);
    let repository = host.repository();
    let expected = Expected {
        repository: repository.as_deref(),
        run,
        action: Action::Countersign,
        question: Some(question.as_deref().unwrap_or("(invalid commit)")),
        plan: None,
        checks: None,
        signals: None,
        commit: Some(tip),
        round: None,
        items: None,
        generation: None,
        answers: None,
        options: None,
        // The owner signs after the run closes, so the gate's own clock decides.
        at: clock.now(),
    };
    match remote::check(top, &table.grant_key_values, &bytes, &signature, &expected) {
        Ok(_) => Some((remote::id(&bytes), tip.clone())),
        Err((_, reason)) => {
            violations.push(fail(&reason));
            None
        }
    }
}

/// Checks each `delegate` decision that the run's latest closing statement records in its
/// `signer-delegations` evidence: the record's id matches its file, the decision's
/// signature verifies with a key in the trusted base's `humanGates.grantKeys`, and the
/// decision binds to this repository, this run and the closing statement's time. Each
/// decision counts once. A recorded decision that does not hold is a violation. Returns
/// the delegations of the decisions that hold, each from its issue time.
#[allow(clippy::too_many_arguments)]
fn delegate_decisions(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statements: &[Statement],
    policy: &BasePolicy,
    host: &dyn HostVerifier,
    clock: &crate::times::Clock<'_>,
    report_name: &dyn Fn(&str) -> String,
    violations: &mut Vec<String>,
) -> Vec<adlc_evidence::Delegation> {
    use adlc_signals::remote::{self, Action, Expected, RECORD_SCHEMA, Record};
    let name = adlc_evidence::SIGNER_DELEGATIONS_EVIDENCE;
    let Some(closing_at) = statements
        .iter()
        .rposition(|st| adlc_evidence::closing(&st.predicate.step))
    else {
        return vec![];
    };
    let closing = &statements[closing_at];
    if !closing.predicate.evidence.iter().any(|e| e.name == name) {
        return vec![];
    }
    let records = evidence_blob(reader, top, run, closing, name)
        .and_then(|bytes| serde_json::from_slice::<Vec<Record>>(&bytes).ok())
        .filter(|records| {
            !records.is_empty()
                && records.len() <= adlc_evidence::MAX_SIGNER_DELEGATIONS
                && records.iter().all(|record| record.schema == RECORD_SCHEMA)
        });
    let Some(records) = records else {
        violations.push(format!(
            "Cannot read the {name} evidence of the closing statement; publish the run's evidence ref, or ask the owner to sign a new delegation in a new run: on ADLC's remote-decision page in an OpenCode chat on their own clone (action delegate), or with adlc-next delegate --remote."
        ));
        return vec![];
    };
    let Some(table) = policy.human_gates.as_ref() else {
        violations.push("The run records the owner's delegation of its signer, but the trusted base has no humanGates section, so no owner key is listed. Ask the owner to sign a new delegation in a new run.".into());
        return vec![];
    };
    // The run writes the closing statement's time, so it counts only within bounds that
    // the run does not write (contract §10, "Statement times").
    if let Err(reason) = clock.relies(statements, closing_at) {
        violations.push(format!(
            "The owner's delegation of the run's signer cannot be checked: {reason} Ask the owner to sign a new delegation in a new run."
        ));
        return vec![];
    }
    let repository = host.repository();
    let mut used: Vec<String> = Vec::new();
    let mut delegations = Vec::new();
    for record in records {
        let fail = |reason: &str| {
            format!(
                "The owner's delegation {} does not hold: {reason} Ask the owner to sign a new delegation in a new run: on ADLC's remote-decision page in an OpenCode chat on their own clone (action delegate), or with adlc-next delegate --remote.",
                report_name(&record.id)
            )
        };
        if remote::id(record.decision.as_bytes()) != record.id {
            violations.push(fail("its id does not match the decision file."));
            continue;
        }
        if used.contains(&record.id) {
            violations.push(fail("the closing statement records it twice."));
            continue;
        }
        used.push(record.id.clone());
        let expected = Expected {
            repository: repository.as_deref(),
            run,
            action: Action::Delegate,
            question: Some(Action::Delegate.as_str()),
            plan: None,
            checks: None,
            signals: None,
            commit: None,
            round: None,
            items: None,
            generation: None,
            answers: None,
            options: None,
            at: &closing.predicate.time,
        };
        match remote::check(
            top,
            &table.grant_key_values,
            record.decision.as_bytes(),
            record.signature.as_bytes(),
            &expected,
        ) {
            // The owner's signature covers the key, its expiry, the repository and the run.
            Ok(decision) => {
                if let (Some(key), Some(expires)) = (decision.signer, decision.signer_expires) {
                    delegations.push(adlc_evidence::Delegation {
                        id: record.id,
                        key,
                        expires,
                        from: Some(decision.issued),
                    });
                }
            }
            Err((_, reason)) => violations.push(fail(&reason)),
        }
    }
    delegations
}

/// Checks each feedback round that came from a remote decision: its source and the
/// `remote` record in its round evidence go together, the decision's signature verifies
/// with a key in the trusted base's `humanGates.grantKeys`, and the decision binds to this
/// repository, this run, the certificate right before the round, the round's number, the
/// round's items and the statement's time. Each decision counts once in the chain. Any
/// doubt is a violation.
#[allow(clippy::too_many_arguments)]
fn remote_reopens(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statements: &[Statement],
    entries: &[(String, Vec<u8>)],
    policy: &BasePolicy,
    host: &dyn HostVerifier,
    clock: &crate::times::Clock<'_>,
    report_name: &dyn Fn(&str) -> String,
    violations: &mut Vec<String>,
) {
    use adlc_signals::remote::{self, Action, Decision, Expected, RECORD_SCHEMA, Record};
    let mut used: Vec<String> = Vec::new();
    let mut round = 0u64;
    for (at, (statement, (sha, _))) in statements.iter().zip(entries).enumerate() {
        if statement.predicate.step != adlc_evidence::FEEDBACK_ROUND_STEP {
            continue;
        }
        round += 1;
        let fail = |reason: &str| {
            format!(
                "The remote reopen in {} does not hold: {reason} The owner must reopen the run again.",
                report_name(sha)
            )
        };
        // A person's round names its source once; any doubt about it is a violation.
        let remote_source = match adlc_evidence::approval_source(top, sha) {
            Ok(Some(source)) => source == adlc_evidence::ApprovalSource::Remote,
            Ok(None) if adlc_evidence::actor(top, sha).is_ok_and(|actor| actor != "person") => {
                continue;
            }
            _ => {
                violations.push(fail("its Adlc-Approval-Source cannot be read."));
                continue;
            }
        };
        let record: Option<Value> = evidence_blob(
            reader,
            top,
            run,
            statement,
            adlc_evidence::FEEDBACK_ROUND_EVIDENCE,
        )
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        let Some(record) = record else {
            if remote_source {
                violations.push(fail(
                    "cannot read its feedback-round evidence; publish the run's evidence ref.",
                ));
            }
            continue;
        };
        let carried = record.get("remote");
        if !remote_source && carried.is_none() {
            continue;
        }
        if !remote_source {
            violations.push(fail(
                "it carries a remote decision but not Adlc-Approval-Source: remote.",
            ));
            continue;
        }
        let decision_record = carried
            .and_then(|value| serde_json::from_value::<Record>(value.clone()).ok())
            .filter(|record| record.schema == RECORD_SCHEMA);
        let Some(decision_record) = decision_record else {
            violations.push(fail("its round evidence holds no remote decision record."));
            continue;
        };
        if remote::id(decision_record.decision.as_bytes()) != decision_record.id {
            violations.push(fail("its id does not match the decision file."));
            continue;
        }
        if used.contains(&decision_record.id) {
            violations.push(fail(&format!(
                "the decision {} reopened an earlier round of this chain.",
                report_name(&decision_record.id)
            )));
            continue;
        }
        used.push(decision_record.id.clone());
        let Some(table) = policy.human_gates.as_ref() else {
            violations.push(fail(
                "the trusted base has no humanGates section, so no owner key is listed.",
            ));
            continue;
        };
        // The chain rules put the certificate right before the round.
        let certified = at
            .checked_sub(1)
            .and_then(|before| statements.get(before))
            .filter(|before| before.predicate.step == "certificate")
            .and_then(|before| before.subject.first())
            .map(|subject| subject.digest.git_commit.clone())
            .unwrap_or_default();
        let items: Vec<String> = record["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| item["id"].as_str().map(str::to_owned))
            .collect();
        if let Err(reason) = clock.relies(statements, at) {
            violations.push(fail(&reason));
            continue;
        }
        let question = remote::reopen_question(&certified);
        let repository = host.repository();
        let expected = Expected {
            repository: repository.as_deref(),
            run,
            action: Action::Reopen,
            question: Some(question.as_deref().unwrap_or("(no certificate)")),
            plan: None,
            checks: None,
            signals: None,
            commit: Some(&certified),
            round: Some(round),
            items: Some(&items),
            generation: None,
            answers: None,
            options: None,
            at: &statement.predicate.time,
        };
        if let Err((_, reason)) = remote::check(
            top,
            &table.grant_key_values,
            decision_record.decision.as_bytes(),
            decision_record.signature.as_bytes(),
            &expected,
        ) {
            violations.push(fail(&reason));
            continue;
        }
        // The round holds exactly the items that the owner signed.
        let parsed = Decision::parse(decision_record.decision.as_bytes()).ok();
        // Adopted commits need the head that the owner signed (contract §6, "Commits made
        // after the certificate").
        let signed_head = parsed.as_ref().and_then(|decision| decision.head.clone());
        if record["head"].as_str() != signed_head.as_deref() {
            violations.push(fail(
                "its round adopts commits up to a head that the owner did not sign.",
            ));
            continue;
        }
        let signed = parsed
            .and_then(|decision| decision.items)
            .unwrap_or_default();
        let mut signed_sorted = signed.clone();
        signed_sorted.sort();
        let mut items_sorted = items.clone();
        items_sorted.sort();
        if signed_sorted != items_sorted || record["round"].as_u64() != Some(round) {
            violations.push(fail(
                "its round record does not hold exactly the round and items that the owner signed.",
            ));
        }
    }
}

/// Checks a terminal grant's commit: it holds the grant file, carries `Adlc-Actor:
/// person`, and the host verifies its signature by an allowed person, as for a person's
/// plan approval (contract §9.3). An unsigned repository checks no signature.
fn terminal_grant(
    top: &Path,
    policy: &BasePolicy,
    host: &dyn HostVerifier,
    raw: &str,
    grant: &str,
) -> Result<(), String> {
    let commit = adlc_evidence::grant_commit(top, raw.as_bytes(), grant.as_bytes())
        .map_err(|error| format!("{} {}", error.message, error.next))?;
    match (&policy.signing.signer, &policy.signing.domain) {
        (Signer::Git, Some(domain)) => {
            let verification = host
                .verify(&commit)
                .map_err(|error| format!("{} {}", error.message, error.next))?;
            match adlc_evidence::judge(&verification, domain, "grant", "person") {
                adlc_evidence::Outcome::Certified => Ok(()),
                _ => Err(format!(
                    "the host does not verify commit {} as signed by an allowed person.",
                    crate::report::name(&commit)
                )),
            }
        }
        (Signer::Git, None) => {
            Err("the trusted base sets no signing.emailDomain, so no signer is allowed.".into())
        }
        _ => Ok(()),
    }
}

/// Checks the `gate-record` of the closing statement against the base policy. Every
/// policy decision must be one that the base policy lets the rules settle, or a `grant`
/// gate that the run's valid grant names.
#[allow(clippy::too_many_arguments)]
fn human_gate_record(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statements: &[Statement],
    ticket: &Value,
    policy: &BasePolicy,
    changed: &[String],
    signals: &[SignalId],
    policy_approved: bool,
    github_confirmed: bool,
    grant: Option<(&str, &adlc_signals::grants::Grant)>,
    report_name: &dyn Fn(&str) -> String,
    violations: &mut Vec<String>,
) -> Option<adlc_signals::gates::Record> {
    use adlc_signals::gates::{RECORD_SCHEMA, Record};
    let closing = statements
        .iter()
        .rfind(|st| adlc_evidence::closing(&st.predicate.step));
    let named = closing.is_some_and(|st| {
        st.predicate
            .evidence
            .iter()
            .any(|e| e.name == "gate-record")
    });
    let record = closing
        .and_then(|st| evidence_blob(reader, top, run, st, "gate-record"))
        .and_then(|bytes| serde_json::from_slice::<Record>(&bytes).ok())
        .filter(|record| record.schema == RECORD_SCHEMA);
    if named && record.is_none() {
        violations.push("Cannot read the gate-record evidence of the closing statement; publish the run's evidence ref, or restart the run.".into());
        return None;
    }
    let by_policy: Vec<&str> = ticket["decisions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|decision| decision["by"] == "policy")
        .filter_map(|decision| decision["id"].as_str())
        .collect();
    // A proxy answer counts only where the trusted base allows it (contract §12, "Proxy
    // answers"). It is never a person's answer.
    let by_proxy = ticket["decisions"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|decision| decision["by"] == "proxy");
    if (by_proxy
        || record
            .as_ref()
            .is_some_and(|record| record.counts.proxy > 0))
        && policy
            .human_gates
            .as_ref()
            .is_some_and(|table| !table.proxy_answers_allowed)
    {
        violations.push("A proxy answered a decision of this run, but the trusted base does not allow proxy answers (humanGates.proxyAnswers); the owner must answer in a new run.".into());
    }
    // A leader answer counts only where the trusted base allows it (contract §12, "Leader
    // answers"). It is never a person's answer.
    let by_leader = ticket["decisions"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|decision| decision["by"] == "leader");
    if (by_leader
        || record
            .as_ref()
            .is_some_and(|record| record.counts.leader > 0))
        && !policy
            .human_gates
            .as_ref()
            .is_some_and(|table| table.leader_answers_allowed)
    {
        violations.push("A leader chat answered a decision of this run, but the trusted base does not allow leader answers (humanGates.leaderAnswers); the owner must answer in a new run.".into());
    }
    let Some(record) = record else {
        if policy_approved || !by_policy.is_empty() {
            violations.push("The human gate policy decided for this run, but its closing statement has no gate-record; a person must decide in a new run.".into());
        }
        return None;
    };
    for id in &by_policy {
        if !record
            .decisions
            .iter()
            .any(|decision| decision.question == *id && decision.gate == "questions")
        {
            violations.push(format!(
                "Decision {} is by policy, but the gate-record does not list it; a person must decide in a new run.",
                report_name(id)
            ));
        }
    }
    if policy_approved
        && !record
            .decisions
            .iter()
            .any(|decision| decision.question.starts_with("approval-"))
    {
        violations.push("The human gate policy approved the plan, but the gate-record does not list the approval; a person must approve the plan in a new run.".into());
    }
    let scope = grant.map(|(_, grant)| grant);
    for decision in &record.decisions {
        // An older run's decision on a gate that no longer exists, such as `refreeze`,
        // changes nothing (contract §10).
        if adlc_signals::gates::OBSOLETE_GATES.contains(&decision.gate.as_str()) {
            continue;
        }
        let settles = policy
            .human_gates
            .as_ref()
            .and_then(|table| table.settles(&decision.gate, changed, scope));
        if !adlc_signals::gates::gate_names().contains(&decision.gate) {
            violations.push(format!(
                "The gate-record decides {} for {}, but {} is not a human gate; a person must decide in a new run.",
                report_name(&decision.gate),
                report_name(&decision.question),
                report_name(&decision.gate)
            ));
            continue;
        }
        if adlc_evidence::Approver::parse(&decision.approver).is_none() {
            violations.push(format!(
                "The gate-record decides {} for {} with the approver {}, but the approver must be `rules`, `model` or `github`; a person must decide in a new run.",
                report_name(&decision.gate),
                report_name(&decision.question),
                report_name(&decision.approver)
            ));
            continue;
        }
        // The GitHub author settles only the plan approval of a retroactive run, and only
        // when the host confirms the author.
        if decision.approver == adlc_evidence::Approver::Github.as_str() {
            if !(github_confirmed
                && decision.gate == adlc_signals::gates::RETROACTIVE
                && decision.question.starts_with("approval-")
                && decision.answer == "approve")
            {
                violations.push(format!(
                    "The gate-record decides {} for {} with a GitHub approval, but the GitHub author settles only the plan approval of a retroactive run that the host confirms; a person must decide in a new run.",
                    report_name(&decision.gate),
                    report_name(&decision.question)
                ));
            }
            continue;
        }
        // A decision after the plan (a waiver or a review decision) needs a
        // person's grant, then the model approver, for a question that its gate covers.
        if adlc_signals::gates::DECISION_GATES.contains(&decision.gate.as_str()) {
            if !decision_by_grant(policy, changed, signals, grant, decision) {
                violations.push(format!(
                    "The human gate policy decided {} for {}: {}, but only a person's grant and then the model approver settle it, for a question that the gate covers and a change that leaves the gate policy alone, and the trust root too unless the grant also opens trustRoot; a person must decide in a new run.",
                    report_name(&decision.gate),
                    report_name(&decision.question),
                    report_name(&decision.answer)
                ));
            }
            continue;
        }
        // The model approver comes after the rules, and only for a gate that a person's
        // grant opens. It never settles a gate that the rules settle alone.
        if decision.approver == "model" && settles == Some(adlc_signals::gates::Settles::Rules) {
            violations.push(format!(
                "The gate-record decides {} for {} with the model approver, but the model approver settles only a gate that a person's grant opens; a person must decide in a new run.",
                report_name(&decision.gate),
                report_name(&decision.question)
            ));
            continue;
        }
        let allowed = match settles {
            Some(adlc_signals::gates::Settles::Rules) => decision.approver == "rules",
            // A `grant` gate needs the decision to name the run's valid grant.
            Some(adlc_signals::gates::Settles::Grant) => {
                decision.grant.as_deref() == grant.map(|(id, _)| id)
            }
            None => false,
        };
        if !allowed && let Some(named) = &decision.grant {
            violations.push(format!(
                "The human gate policy decided {} for {} under grant {}, but the base policy and the run's valid grant do not let a run settle it; a person must decide in a new run.",
                report_name(&decision.gate),
                report_name(&decision.question),
                report_name(named)
            ));
            continue;
        }
        if !allowed {
            let capped = policy
                .human_gates
                .as_ref()
                .and_then(|table| table.path_cap(&decision.gate, changed));
            violations.push(match capped {
                Some((path, value)) => format!(
                    "The human gate policy decided {} for {}, but humanGates.paths caps it at {} for the changed path {}; a person must decide in a new run.",
                    report_name(&decision.gate),
                    report_name(&decision.question),
                    value.as_str(),
                    report_name(path)
                ),
                None => format!(
                    "The human gate policy decided {} for {}, but the base policy needs a person for it; a person must decide in a new run.",
                    report_name(&decision.gate),
                    report_name(&decision.question)
                ),
            });
        }
    }
    Some(record)
}

/// Whether the base policy and the run's valid grant let the human gate policy make
/// `decision` on a floor gate after the plan: the gate covers the question and the answer,
/// the run's signals leave the trust root and the gate policy alone, the grant opens the
/// gate, the decision names that grant, and the model approver approved it.
fn decision_by_grant(
    policy: &BasePolicy,
    changed: &[String],
    signals: &[SignalId],
    grant: Option<(&str, &adlc_signals::grants::Grant)>,
    decision: &adlc_signals::gates::Decision,
) -> bool {
    decision.approver == "model"
        && grant.is_some_and(|(id, _)| decision.grant.as_deref() == Some(id))
        && policy.human_gates.as_ref().is_some_and(|table| {
            table.settles_decision(
                &decision.gate,
                &decision.question,
                &decision.answer,
                changed,
                signals,
                grant.map(|(_, grant)| grant),
            ) == Some(adlc_signals::gates::Settles::Grant)
        })
}

/// The steps whose latest statement is `not-run` and that a valid waiver binds.
///
/// A waiver counts only when all of these hold. Any doubt leaves the step
/// unwaived, so the gate reports it as not run.
/// - Its signature outcome is `certified`, or `eval` in an eval chain.
/// - A real waiver carries `Adlc-Actor: person`, or `Adlc-Actor: policy` with
///   `Adlc-Approver: model` and a `gate-record` decision that `allowed` accepts: `continue`
///   to `not-run-<step>` on the step's waiver gate. A policy waiver that fails this is a
///   violation.
/// - It binds the stored bytes of the step's latest statement, which is `not-run`.
/// - The waiver and the waived statement name a commit in this pull request's
///   history. The base counts, as for plan approval.
#[allow(clippy::too_many_arguments)]
fn waivers(
    top: &Path,
    change: adlc_evidence::Change<'_>,
    head: &str,
    entries: &[(String, Vec<u8>)],
    statements: &[Statement],
    report: &adlc_evidence::ChainReport,
    eval: bool,
    record: Option<&adlc_signals::gates::Record>,
    allowed: &dyn Fn(&adlc_signals::gates::Decision) -> bool,
    findings: &mut Vec<String>,
    violations: &mut Vec<String>,
) -> Result<Vec<Waived>, Error> {
    let mut latest: BTreeMap<&str, (&Statement, &[u8])> = BTreeMap::new();
    for (statement, (_, bytes)) in statements.iter().zip(entries) {
        latest.insert(&statement.predicate.step, (statement, bytes));
    }
    let in_history = |statement: &Statement| -> Result<bool, Error> {
        let [change_subject] = statement.subject.as_slice() else {
            return Ok(false);
        };
        Ok(change_subject.name == "change"
            && matching_subject(top, change, head, &change_subject.digest, true, None)?.is_some())
    };
    let mut waived = Vec::new();
    for ((statement, entry), signature) in statements
        .iter()
        .zip(entries)
        .zip(&report.signatures.commits)
    {
        if statement.predicate.step != adlc_evidence::WAIVER_STEP {
            continue;
        }
        let Some((step, digest)) = adlc_evidence::waived(&statement.predicate.evidence) else {
            continue;
        };
        let Some((target, bytes)) = latest.get(step) else {
            continue;
        };
        let StepResult::NotRun { reason } = &target.predicate.result else {
            continue;
        };
        if adlc_evidence::sha256(bytes) != digest || waived.iter().any(|w: &Waived| w.step == step)
        {
            continue;
        }
        let actor = if eval {
            None
        } else {
            Some(adlc_evidence::actor(top, &entry.0)?)
        };
        // A policy waiver needs its own decision in the gate-record: the step's waiver
        // gate, opened by a person's grant, then the model approver.
        let mut by_grant = None;
        if actor.as_deref() == Some("policy") {
            let question = format!("not-run-{step}");
            let gate = adlc_signals::gates::waiver_gate(step, reason);
            let decision = record.and_then(|record| {
                record
                    .decisions
                    .iter()
                    .find(|d| d.question == question && d.gate == gate && allowed(d))
            });
            match decision {
                Some(decision)
                    if signature.outcome == adlc_evidence::Outcome::Certified
                        && adlc_evidence::approver(top, &entry.0)?
                            == Some(adlc_evidence::Approver::Model) =>
                {
                    by_grant = decision.grant.clone();
                }
                _ => {
                    violations.push(format!(
                        "The human gate policy waived {}, but the waiver is not one that the trusted base and the run's valid grant open as {gate}, with the model approver and a matching gate-record decision; a person must decide in a new run.",
                        crate::report::name(step)
                    ));
                    continue;
                }
            }
        }
        let signed = if eval {
            signature.outcome == adlc_evidence::Outcome::Eval
        } else {
            signature.outcome == adlc_evidence::Outcome::Certified
                && matches!(actor.as_deref(), Some("person" | "policy"))
        };
        if !signed {
            continue;
        }
        if !in_history(statement)? || !in_history(target)? {
            findings.push(format!(
                "Wrong subject for the waiver of {}; waive the step again in a run on this pull request's history.",
                crate::report::name(step)
            ));
            continue;
        }
        waived.push(Waived {
            step: step.into(),
            reason: reason.clone(),
            grant: by_grant,
        });
    }
    Ok(waived)
}

/// Whether mutation already checked the final change that a stale `build` or
/// `static-checks` statement does not name.
///
/// This holds only when all of these are true. Any doubt keeps the stale
/// patch-id finding.
/// - The stale statement is a passing `build` or `static-checks` statement.
/// - The latest `mutation` statement passes, comes after it and has the
///   expected patch id.
/// - The latest `static-checks` statement passes, comes before that mutation
///   statement, and the mutation evidence names its tree as the base of the
///   static checks that mutation ran.
/// - From the stale tree to the mutation tree, every change other than run
///   data adds or edits a regular test file.
fn mutation_covers(
    reader: &dyn git::GitRead,
    top: &Path,
    (run, folder): (&str, &str),
    statements: &[Statement],
    stale: &Statement,
    expected: Option<&str>,
    is_test: &dyn Fn(&str) -> bool,
) -> bool {
    let check = || -> Option<()> {
        if !matches!(stale.predicate.step.as_str(), "build" | "static-checks")
            || stale.predicate.result != StepResult::Pass
        {
            return None;
        }
        let last = |step: &str| statements.iter().rposition(|s| s.predicate.step == step);
        let mutation_at = last("mutation")?;
        let checks_at = last("static-checks")?;
        let stale_at = statements.iter().rposition(|s| std::ptr::eq(s, stale))?;
        let mutation = &statements[mutation_at];
        let checks = &statements[checks_at];
        if stale_at >= mutation_at
            || checks_at >= mutation_at
            || mutation.predicate.result != StepResult::Pass
            || checks.predicate.result != StepResult::Pass
        {
            return None;
        }
        let tree = |statement: &Statement| match statement.subject.as_slice() {
            [change] if change.name == "change" => Some(change.digest.clone()),
            _ => None,
        };
        let mutated = tree(mutation)?;
        if expected.is_none() || mutated.patch_id.as_deref() != expected {
            return None;
        }
        let bytes = evidence_blob(reader, top, run, mutation, "mutation")?;
        let evidence: Value = serde_json::from_slice(&bytes).ok()?;
        if evidence["staticCheckBase"].as_str() != Some(tree(checks)?.git_tree.as_str()) {
            return None;
        }
        only_test_files(
            top,
            folder,
            &tree(stale)?.git_tree,
            &mutated.git_tree,
            is_test,
        )
        .then_some(())
    };
    check().is_some()
}

/// Whether every change between two trees, other than run data, adds or edits
/// a regular file that a pack names as a test.
fn only_test_files(
    top: &Path,
    folder: &str,
    before: &str,
    after: &str,
    is_test: &dyn Fn(&str) -> bool,
) -> bool {
    let object =
        |id: &str| [40, 64].contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit());
    if !object(before) || !object(after) {
        return false;
    }
    if !adlc_evidence::run_data::allows_run_data_exemption(top, after).unwrap_or(false) {
        return false;
    }
    let Ok(bytes) = git::run(
        top,
        &[
            "diff",
            "--raw",
            "-z",
            "--no-abbrev",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=none",
            before,
            after,
            "--",
        ],
        &[],
    ) else {
        return false;
    };
    let mut entries = Vec::new();
    let mut fields = bytes.split(|b| *b == 0);
    while let Some(header) = fields.next() {
        if header.is_empty() {
            continue;
        }
        let Some(path) = fields.next().filter(|path| !path.is_empty()) else {
            return false;
        };
        let parts: Vec<_> = header.split(|b| *b == b' ').collect();
        let [old, new, _, _, status] = parts.as_slice() else {
            return false;
        };
        let Some(old) = old.strip_prefix(b":") else {
            return false;
        };
        entries.push((path.to_vec(), old.to_vec(), new.to_vec(), status.to_vec()));
    }
    let paths: Vec<_> = entries.iter().map(|(path, ..)| path.clone()).collect();
    let regular = |mode: &[u8]| mode == b"100644" || mode == b"100755";
    entries.iter().all(|(path, old, new, status)| {
        if adlc_evidence::run_data::exempt(folder, path, old, new, &paths) {
            return true;
        }
        let changed = match status.as_slice() {
            b"A" => old.as_slice() == b"000000",
            b"M" => regular(old),
            _ => false,
        };
        changed && regular(new) && std::str::from_utf8(path).is_ok_and(is_test)
    })
}

pub(crate) fn matching_subject(
    top: &Path,
    change: adlc_evidence::Change<'_>,
    head: &str,
    digest: &adlc_evidence::Digest,
    allow_base: bool,
    frozen_ticket: Option<&str>,
) -> Result<Option<String>, Error> {
    matching_subject_with_plan(top, change, head, digest, allow_base, frozen_ticket, None)
}

#[allow(clippy::too_many_arguments)]
fn matching_subject_with_plan(
    top: &Path,
    change: adlc_evidence::Change<'_>,
    head: &str,
    digest: &adlc_evidence::Digest,
    allow_base: bool,
    frozen_ticket: Option<&str>,
    approved_plan: Option<(adlc_evidence::ApprovalEvidence<'_>, bool)>,
) -> Result<Option<String>, Error> {
    let base = change.base;
    // Resolve before invoking merge-base so a subject can never become an option.
    let recorded = git::resolve(top, &digest.git_commit).ok();
    if let Some(plan) = approved_plan
        && let Some(original) = recorded.as_deref()
        && !config_plan_at(top, change.run, original, plan)?
    {
        return Ok(None);
    }
    if let Some(subject) = recorded.as_deref()
        && git::is_ancestor(top, subject, head)?
    {
        // A clean merge advances the merge base past earlier PR subjects. Reject
        // base history instead of requiring subjects to descend from that tip.
        if digest.git_commit != subject || !allow_base && git::is_ancestor(top, subject, base)? {
            return Ok(None);
        }
        let actual = adlc_evidence::subject(top, subject, Some(change))?;
        if actual.git_tree != digest.git_tree
            || (digest.patch_id.is_some() && actual.patch_id != digest.patch_id)
        {
            return Ok(None);
        }
        if let Some(plan) = approved_plan
            && !config_plan_at(top, change.run, subject, plan)?
        {
            return Ok(None);
        }
        return Ok(Some(subject.into()));
    }
    // Rebase changes commit and tree ids. The signed patch id is whitespace-exact,
    // so it binds a rebased subject even after the old objects are pruned.
    let Some(patch_id) = &digest.patch_id else {
        return Ok(None);
    };
    let candidates = git::text(
        top,
        &[
            "rev-list",
            "--reverse",
            "--topo-order",
            head,
            &format!("^{base}"),
        ],
    )?;
    for candidate in candidates.lines() {
        let actual = adlc_evidence::subject(top, candidate, Some(change))?;
        if actual.patch_id.as_ref() == Some(patch_id) {
            // Run files do not affect patch ids. A rebased proof must still
            // start after its sealed ticket exists, not at an earlier code-only
            // commit with the same patch id.
            if let Some(path) = frozen_ticket {
                let boundary = recorded.as_deref().unwrap_or(head);
                let ticket = git::file(top, boundary, path)?;
                if ticket.is_none() || git::file(top, candidate, path)? != ticket {
                    continue;
                }
            }
            if let Some(plan) = approved_plan
                && !config_plan_at(top, change.run, candidate, plan)?
            {
                continue;
            }
            return Ok(Some(candidate.into()));
        }
    }
    Ok(None)
}

/// The folder of `run` in the tree of `commit`: its one folder there, or `None` when the tree
/// holds none (contract §2, "Run folders"). More than one folder refuses.
fn folder_at(top: &Path, commit: &str, run: &str) -> Result<Option<String>, Error> {
    match adlc_evidence::run_folder::in_tree(top, commit, run)?.as_slice() {
        [] => Ok(None),
        [folder] => Ok(Some(folder.clone())),
        many => Err(error(
            format!(
                "Two folders hold run {}: {}.",
                crate::report::name(run),
                many.iter()
                    .map(|name| crate::report::name(name))
                    .collect::<Vec<_>>()
                    .join(" and ")
            ),
            "Keep one folder for the run, remove the other from the branch, commit, then retry verify.",
        )),
    }
}

fn config_plan_at(
    top: &Path,
    run: &str,
    commit: &str,
    (approval, legacy): (adlc_evidence::ApprovalEvidence<'_>, bool),
) -> Result<bool, Error> {
    let Some(folder) = folder_at(top, commit, run)? else {
        return Ok(false);
    };
    let Some(bytes) = git::file(top, commit, &format!(".adlc/changes/{folder}/spec.md"))? else {
        return Ok(false);
    };
    let Some(spec) = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|s| adlc_ticket::spec::parse(s).ok())
    else {
        return Ok(false);
    };
    if spec.config_no_test_reason().is_none() {
        return Ok(false);
    }
    let Some(bytes) = git::file(top, commit, &format!(".adlc/changes/{folder}/ticket.json"))?
    else {
        return Ok(false);
    };
    let Ok(ticket) = adlc_ticket::ticket::from_bytes(&bytes, run) else {
        return Ok(false);
    };
    Ok(approves_plan(
        &approval,
        legacy,
        &adlc_ticket::approval::covered_ticket(&spec, &ticket),
    ) && approval
        .checks
        .is_none_or(|checks| adlc_ticket::approval::checks_hash(&spec) == checks))
}

/// The evidence of the last plan approval before the last `base-proof`. An
/// approval without `approved-checks` counts only when it predates the entry.
/// The flag says whether a schema 2 plan digest counts.
fn preceding_approval(
    statements: &[Statement],
) -> Option<(adlc_evidence::ApprovalEvidence<'_>, bool)> {
    let proof = statements
        .iter()
        .rposition(|s| s.predicate.step == "base-proof")?;
    let approval = statements[..proof]
        .iter()
        .rfind(|s| s.predicate.step == "plan-approval")?;
    if approval.predicate.result != StepResult::Pass {
        return None;
    }
    let evidence = adlc_evidence::approval_evidence(&approval.predicate.evidence)?;
    (evidence.checks.is_some() || approved_before_checks(approval))
        .then_some((evidence, approved_before(approval, APPROVAL_V3_SINCE)))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfigProofEvidence {
    schema: String,
    base: String,
    head: String,
    command: Value,
    scope: Value,
    test_paths: Vec<Value>,
    test_path_count: u64,
    run_a: Value,
    run_b: Value,
    run_c: Value,
    kind: String,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PreservedProofEvidence {
    schema: String,
    base: String,
    head: String,
    command: Value,
    scope: Value,
    test_paths: Vec<Value>,
    test_path_count: u64,
    run_a: Value,
    run_b: Value,
    run_c: Value,
    kind: String,
    #[serde(default)]
    run_a_tests: Value,
    #[serde(default)]
    run_a_control: Value,
    #[serde(default)]
    base_results: Value,
    #[serde(default)]
    head_failures: Value,
    #[serde(default)]
    head_failure_log: Value,
}

/// The bytes of the statement's only evidence entry named `name`, read from the run's
/// evidence ref. The signed statement binds the bytes, not the mutable ref.
/// The paths that the `fix-paths` evidence of each passing `review` or `second-opinion`
/// statement lists, and the paths of the legacy `fix-review` evidence when the statement has
/// the `fix-review` mark. Evidence that is missing or not readable lists none, so the gate
/// then reports every changed test as before.
pub(crate) fn fixed_paths(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statements: &[Statement],
) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    for statement in statements.iter().filter(|statement| {
        matches!(
            statement.predicate.step.as_str(),
            "review" | "second-opinion"
        ) && statement.predicate.result == StepResult::Pass
    }) {
        let mut records: Vec<(&str, &str)> = vec![(
            adlc_evidence::FIX_PATHS_EVIDENCE,
            adlc_evidence::FIX_PATHS_SCHEMA,
        )];
        if statement
            .predicate
            .missing_capabilities
            .iter()
            .any(|value| value == adlc_evidence::FIX_REVIEW_EVIDENCE)
        {
            records.push((
                adlc_evidence::FIX_REVIEW_EVIDENCE,
                adlc_evidence::FIX_REVIEW_SCHEMA,
            ));
        }
        for (name, schema) in records {
            let Some(blob) = evidence_blob(reader, top, run, statement, name) else {
                continue;
            };
            let Ok(record) = serde_json::from_slice::<serde_json::Value>(&blob) else {
                continue;
            };
            if record["schema"] != schema {
                continue;
            }
            paths.extend(
                record["paths"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|path| path.as_str().map(str::to_owned)),
            );
        }
    }
    paths
}

pub(crate) fn evidence_blob(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statement: &Statement,
    name: &str,
) -> Option<Vec<u8>> {
    evidence_blob_up_to(reader, top, run, statement, name, 64 * 1024).ok()
}

/// Why an evidence blob of a statement could not be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlobProblem {
    /// The statement names no such blob once, or the evidence ref does not hold it, or it is
    /// larger than the limit.
    Unreadable,
    /// The blob that the ref holds under the digest has another digest.
    Mismatch,
}

/// The blob that `statement` names as `name`, from the run's evidence ref, when it is at most
/// `max` bytes and matches the digest in the statement.
pub(crate) fn evidence_blob_up_to(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statement: &Statement,
    name: &str,
    max: usize,
) -> Result<Vec<u8>, BlobProblem> {
    let refs: Vec<_> = statement
        .predicate
        .evidence
        .iter()
        .filter(|e| e.name == name)
        .collect();
    let [reference] = refs.as_slice() else {
        return Err(BlobProblem::Unreadable);
    };
    let unreadable = || BlobProblem::Unreadable;
    let hex = reference
        .digest
        .strip_prefix("sha256:")
        .ok_or_else(unreadable)?;
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(BlobProblem::Unreadable);
    }
    // One verify copies the run's evidence ref into its view once.
    let copied = format!("gate-evidence\0{}\0{run}", top.display());
    adlc_evidence::once_per_request(&copied, || reader.evidence(top, run))
        .map_err(|_| BlobProblem::Unreadable)?;
    let evidence_ref = format!("refs/adlc/evidence/{}/{run}", adlc_evidence::shard(run));
    let commit = git::resolve(top, &evidence_ref).map_err(|_| BlobProblem::Unreadable)?;
    let path = format!("sha256/{hex}");
    let entry = git::run(top, &["ls-tree", "-z", &commit, "--", &path], &[])
        .map_err(|_| BlobProblem::Unreadable)?;
    if !entry.starts_with(b"100644 blob ") {
        return Err(BlobProblem::Unreadable);
    }
    let oid = git::text(
        top,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{commit}:{path}"),
        ],
    )
    .map_err(|_| BlobProblem::Unreadable)?;
    let size: usize = git::text(top, &["cat-file", "-s", &oid])
        .map_err(|_| BlobProblem::Unreadable)?
        .parse()
        .map_err(|_| BlobProblem::Unreadable)?;
    if size > max {
        return Err(BlobProblem::Unreadable);
    }
    let bytes = git::file(top, &commit, &path)
        .ok()
        .flatten()
        .ok_or(BlobProblem::Unreadable)?;
    if adlc_evidence::sha256(&bytes) == reference.digest {
        Ok(bytes)
    } else {
        Err(BlobProblem::Mismatch)
    }
}

fn mutation_tool_error(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statement: &Statement,
    packs: &[adlc_pack_model::manifest::Pack],
) -> bool {
    let Some(bytes) = evidence_blob(
        reader,
        top,
        run,
        statement,
        adlc_evidence::MUTATION_TOOL_ERROR_EVIDENCE,
    ) else {
        return false;
    };
    let Ok(record) = serde_json::from_slice::<adlc_evidence::MutationToolError>(&bytes) else {
        return false;
    };
    // Serde also decodes structs from arrays and unit variants from maps.
    // Require the JSON object and string forms that the writer emits.
    record.matches_statement(statement)
        && serde_json::from_slice::<Value>(&bytes).ok() == serde_json::to_value(&record).ok()
        && packs
            .iter()
            .any(|pack| pack.id == record.pack && pack.rules.is_some() && !pack.grammars.is_empty())
}

/// The finding when the trusted base does not leave mutation testing off.
fn mutation_off_base_finding(policy: &BasePolicy) -> Option<String> {
    match &policy.mutation_mode {
        Ok(base) if base.mode == MutationMode::Off => None,
        Ok(base) => {
            let source = match base.source {
                Some(crate::policy::MutationModeSource::Policy) => "policy",
                Some(crate::policy::MutationModeSource::Config) | None => "config",
            };
            Some(format!(
                "The mutation-off evidence says mutation testing was off, but the trusted base {source} sets mutation.mode to \"on\"; run mutation in a new run, or set mutation.mode to \"off\" on the base branch."
            ))
        }
        Err(error) => Some(format!("{} {}", error.message, error.next)),
    }
}

/// Whether the `mutation-off` evidence of `statement` is readable and fits it.
fn mutation_off(reader: &dyn git::GitRead, top: &Path, run: &str, statement: &Statement) -> bool {
    let Some(bytes) = evidence_blob(
        reader,
        top,
        run,
        statement,
        adlc_evidence::MUTATION_OFF_EVIDENCE,
    ) else {
        return false;
    };
    let Ok(record) = serde_json::from_slice::<adlc_evidence::MutationOff>(&bytes) else {
        return false;
    };
    // Serde also decodes structs from arrays. Require the JSON object that the writer emits.
    record.matches_statement(statement)
        && serde_json::from_slice::<Value>(&bytes).ok() == serde_json::to_value(&record).ok()
}

fn config_proof_evidence(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    ticket: &Value,
    proof: &Statement,
) -> bool {
    let check = || -> Option<()> {
        let bytes = evidence_blob(reader, top, run, proof, "base-proof")?;
        let data: ConfigProofEvidence = serde_json::from_slice(&bytes).ok()?;
        let [subject] = proof.subject.as_slice() else {
            return None;
        };
        if data.schema != "adlc.base-proof/1"
            || data.kind != "config-only-no-test"
            || ticket["retroactive"]["base"].as_str() != Some(data.base.as_str())
            || data.head != subject.digest.git_commit
            || !data.command.is_null()
            || !data.scope.is_null()
            || !data.test_paths.is_empty()
            || data.test_path_count != 0
            || !data.run_a.is_null()
            || !data.run_b.is_null()
            || !data.run_c.is_null()
        {
            return None;
        }
        Some(())
    };
    check().is_some()
}

// The current approval cannot authorize a reason added after the proof. Read
// the proof's plan and require the last preceding approval to cover it.
fn approved_config_at_proof(
    top: &Path,
    change: adlc_evidence::Change<'_>,
    head: &str,
    proof: &str,
    statements: &[Statement],
    signatures: &[adlc_evidence::SignatureEntry],
) -> Result<bool, Error> {
    let Some(proof_index) = statements
        .iter()
        .rposition(|s| s.predicate.step == "base-proof")
    else {
        return Ok(false);
    };
    let Some((approval, entry)) = statements[..proof_index]
        .iter()
        .zip(&signatures[..proof_index])
        .rfind(|(s, _)| s.predicate.step == "plan-approval")
    else {
        return Ok(false);
    };
    if approval.predicate.result != StepResult::Pass
        || entry.outcome != adlc_evidence::Outcome::Certified
        || adlc_evidence::actor(top, &entry.sha)? != "person"
    {
        return Ok(false);
    }
    let changes: Vec<_> = approval
        .subject
        .iter()
        .filter(|s| s.name == "change")
        .collect();
    let [subject] = changes.as_slice() else {
        return Ok(false);
    };
    let Some(approval_subject) = matching_subject(top, change, head, &subject.digest, true, None)?
    else {
        return Ok(false);
    };
    if !git::is_ancestor(top, &approval_subject, proof)? {
        return Ok(false);
    }
    let Some(folder) = folder_at(top, proof, change.run)? else {
        return Ok(false);
    };
    let path = format!(".adlc/changes/{folder}/spec.md");
    let Some(bytes) = git::file(top, proof, &path)? else {
        return Ok(false);
    };
    let Some(spec) = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|s| adlc_ticket::spec::parse(s).ok())
    else {
        return Ok(false);
    };
    if spec.config_no_test_reason().is_none() {
        return Ok(false);
    }
    let path = format!(".adlc/changes/{folder}/ticket.json");
    let Some(bytes) = git::file(top, proof, &path)? else {
        return Ok(false);
    };
    let Ok(ticket) = adlc_ticket::ticket::from_bytes(&bytes, change.run) else {
        return Ok(false);
    };
    let covered = adlc_ticket::approval::covered_ticket(&spec, &ticket);
    let Some(evidence) = adlc_evidence::approval_evidence(&approval.predicate.evidence) else {
        return Ok(false);
    };
    Ok(approves_plan(
        &evidence,
        approved_before(approval, APPROVAL_V3_SINCE),
        &covered,
    ) && match evidence.checks {
        Some(checks) => adlc_ticket::approval::checks_hash(&spec) == checks,
        None => approved_before_checks(approval),
    })
}

fn preserved_proof_evidence(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    ticket: &Value,
    proof: &Statement,
) -> bool {
    let check = || -> Option<()> {
        let bytes = evidence_blob(reader, top, run, proof, "base-proof")?;
        let data: PreservedProofEvidence = serde_json::from_slice(&bytes).ok()?;
        let [subject] = proof.subject.as_slice() else {
            return None;
        };
        if data.schema != "adlc.base-proof/1"
            || data.kind != adlc_packs::base_proof::PRESERVED_BEHAVIOUR_KIND
            || ticket["retroactive"]["base"].as_str() != Some(data.base.as_str())
            || data.head != subject.digest.git_commit
            || data
                .command
                .as_str()
                .is_none_or(|command| command.trim().is_empty())
            || data.run_a != serde_json::json!(0)
            || !data.run_b.is_null()
            || !data.run_c.is_null()
            || data.test_path_count < data.test_paths.len() as u64
            || !(data.scope.is_object() || data.scope.is_null())
            || !(data.run_a_tests.is_null() || data.run_a_tests.is_boolean())
            || !(data.run_a_control.is_null() || data.run_a_control.is_string())
            || !(data.base_results.is_null() || data.base_results.is_array())
            || !(data.head_failures.is_null()
                || data
                    .head_failures
                    .as_array()
                    .is_some_and(|list| list.iter().all(Value::is_string)))
            || !(data.head_failure_log.is_null() || data.head_failure_log.is_string())
        {
            return None;
        }
        Some(())
    };
    check().is_some()
}

fn approved_preserved_at_proof(
    top: &Path,
    change: adlc_evidence::Change<'_>,
    head: &str,
    proof: &str,
    statements: &[Statement],
    signatures: &[adlc_evidence::SignatureEntry],
) -> Result<bool, Error> {
    let Some(proof_index) = statements
        .iter()
        .rposition(|s| s.predicate.step == "base-proof")
    else {
        return Ok(false);
    };
    let Some((approval, entry)) = statements[..proof_index]
        .iter()
        .zip(&signatures[..proof_index])
        .rfind(|(s, _)| s.predicate.step == "plan-approval")
    else {
        return Ok(false);
    };
    if approval.predicate.result != StepResult::Pass
        || entry.outcome != adlc_evidence::Outcome::Certified
        || adlc_evidence::actor(top, &entry.sha)? != "person"
    {
        return Ok(false);
    }
    let changes: Vec<_> = approval
        .subject
        .iter()
        .filter(|s| s.name == "change")
        .collect();
    let [subject] = changes.as_slice() else {
        return Ok(false);
    };
    let Some(approval_subject) = matching_subject(top, change, head, &subject.digest, true, None)?
    else {
        return Ok(false);
    };
    if !git::is_ancestor(top, &approval_subject, proof)? {
        return Ok(false);
    }
    let Some(folder) = folder_at(top, proof, change.run)? else {
        return Ok(false);
    };
    let Some(bytes) = git::file(top, proof, &format!(".adlc/changes/{folder}/spec.md"))? else {
        return Ok(false);
    };
    let Some(spec) = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|s| adlc_ticket::spec::parse(s).ok())
    else {
        return Ok(false);
    };
    if spec.no_new_test_route().is_none() || spec.plans_extra_work() {
        return Ok(false);
    }
    let Some(bytes) = git::file(top, proof, &format!(".adlc/changes/{folder}/ticket.json"))? else {
        return Ok(false);
    };
    let Ok(ticket) = adlc_ticket::ticket::from_bytes(&bytes, change.run) else {
        return Ok(false);
    };
    let covered = adlc_ticket::approval::covered_ticket(&spec, &ticket);
    let Some(evidence) = adlc_evidence::approval_evidence(&approval.predicate.evidence) else {
        return Ok(false);
    };
    Ok(approves_plan(
        &evidence,
        approved_before(approval, APPROVAL_V3_SINCE),
        &covered,
    ) && match evidence.checks {
        Some(checks) => adlc_ticket::approval::checks_hash(&spec) == checks,
        None => approved_before_checks(approval),
    })
}

fn preserved_tests_review(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    head: &str,
    statements: &[Statement],
    expected: &[String],
) -> Result<Result<(), String>, Error> {
    let Some(review) = statements
        .iter()
        .rev()
        .find(|s| s.predicate.step == "review")
    else {
        return Ok(Err(format!(
            "The preserved-behaviour route needs a passing `review` with the `tests` reviewer and its signed result; the chain at {head} has no review."
        )));
    };
    if review.predicate.result != StepResult::Pass {
        return Ok(Err(
            "The preserved-behaviour route needs a passing `review` statement with the `tests` reviewer and its signed result; publish a passing review."
                .into(),
        ));
    }
    if !review
        .predicate
        .reviewers
        .iter()
        .any(|reviewer| reviewer.id == "tests")
    {
        return Ok(Err(
            "The preserved-behaviour route needs the `tests` reviewer; run review with the tests reviewer and publish its certificate."
                .into(),
        ));
    }
    let refs: Vec<_> = review
        .predicate
        .evidence
        .iter()
        .filter(|entry| entry.name == adlc_evidence::TESTS_REVIEW_EVIDENCE)
        .collect();
    if refs.len() != 1 {
        return Ok(Err(
            "The preserved-behaviour route needs the `tests` reviewer's signed `tests-review` result; publish the run's original evidence ref and rerun the review."
                .into(),
        ));
    }
    let Some(bytes) = evidence_blob(
        reader,
        top,
        run,
        review,
        adlc_evidence::TESTS_REVIEW_EVIDENCE,
    ) else {
        return Ok(Err(
            "The `tests` reviewer's `tests-review` evidence is missing or does not match its signed statement; publish the run's original evidence ref and rerun the review."
                .into(),
        ));
    };
    let Ok(record) = serde_json::from_slice::<adlc_evidence::TestsReview>(&bytes) else {
        return Ok(Err(
            "The `tests` reviewer's `tests-review` evidence is malformed; rerun the tests reviewer and publish its certificate."
                .into(),
        ));
    };
    if record.schema != adlc_evidence::TESTS_REVIEW_SCHEMA {
        return Ok(Err(
            "The `tests` reviewer's `tests-review` evidence has an unknown schema; rerun the tests reviewer with a current core."
                .into(),
        ));
    }
    if expected.is_empty() {
        return Ok(Err(
            "The preserved-behaviour route has no named kept behaviours in the approved plan; name at least one `- Keeps:` behaviour and approve the plan again."
                .into(),
        ));
    }
    if record.test_weakened {
        return Ok(Err(
            "The `tests` reviewer reported that a test was weakened or made to pass without checking the behavior; restore the test and rerun review."
                .into(),
        ));
    }
    let mut missing = Vec::new();
    for want in expected {
        let want = want.trim();
        let entries: Vec<_> = record
            .behaviours
            .iter()
            .filter(|entry| entry.behaviour.trim() == want)
            .collect();
        if entries.len() != 1 || !entries[0].preserved {
            missing.push(want);
        }
    }
    if !missing.is_empty() || record.behaviours.len() != expected.len() {
        let names = missing
            .iter()
            .map(|want| format!("`{want}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let detail = if names.is_empty() {
            "the result lists other behaviours".to_owned()
        } else {
            format!("the result does not preserve: {names}")
        };
        return Ok(Err(format!(
            "The `tests` reviewer's signed result does not cover each kept behaviour as preserved ({detail}); fix the change or rerun review with the tests reviewer."
        )));
    }
    Ok(Ok(()))
}

fn preserved_required_ci(
    top: &Path,
    base: &str,
    head: &str,
    latest: &BTreeMap<&str, &Statement>,
    clock: &crate::times::Clock<'_>,
    redactor: &Secret,
    findings: &mut Vec<String>,
) -> bool {
    let names = match crate::broad_tests::base_checks(top, base) {
        Ok(Some(names)) if !names.is_empty() => names,
        Ok(_) => return true,
        Err(e) => {
            findings.push(format!(
                "The preserved-behaviour route cannot read the trusted base's required CI checks: {} {}",
                redactor.scrub(&e.message),
                redactor.scrub(&e.next)
            ));
            return false;
        }
    };
    let Some(certificate) = latest.get("certificate") else {
        findings.push(
            "The preserved-behaviour route needs the trusted base's required CI checks on the certified commit, but the chain has no certificate."
                .into(),
        );
        return false;
    };
    let Some(commit) = certificate
        .subject
        .iter()
        .find(|subject| subject.name == "change")
        .map(|subject| subject.digest.git_commit.as_str())
    else {
        findings.push(
            "The preserved-behaviour route needs the trusted base's required CI checks on the certified commit, but the certificate names no change commit."
                .into(),
        );
        return false;
    };
    // When ADLC or the host writes an update merge over the certified commit, CI runs on the
    // update merge head and often cancels the certified commit's run. Accept a passing check on
    // the update merge head, and reject a failing one even if the certified commit passed.
    let update_merge =
        head != commit && adlc_evidence::is_update_merge(top, head, commit, base).unwrap_or(false);
    let target = if update_merge { head } else { commit };
    let shown = crate::report::name(target);
    let place = if update_merge {
        format!("the certified commit or its update merge {shown}")
    } else {
        format!("the certified commit {shown}")
    };
    let reported = match clock.ci_checks(target) {
        Ok(reported) => reported,
        Err(e) => {
            findings.push(format!(
                "The preserved-behaviour route needs the trusted base's required CI checks on {place}, but the host cannot report them: {} {}",
                redactor.scrub(e.message.trim_end_matches('.')),
                redactor.scrub(&e.next)
            ));
            return false;
        }
    };
    let mut certified_reported: Option<Vec<crate::CiCheck>> = None;
    let before = findings.len();
    for name in &names {
        let states: Vec<_> = reported
            .iter()
            .filter(|check| check.name == *name && check.commit == target)
            .map(|check| &check.state)
            .collect();
        let check = crate::report::name(&redactor.scrub(name));
        if states.contains(&&crate::CiState::Failed) {
            findings.push(format!(
                "The preserved-behaviour route needs the trusted base's required CI check {check} on {place}, but it failed there; fix it and certify again."
            ));
            continue;
        }
        let passed_on_target = !states.is_empty() && !states.contains(&&crate::CiState::Pending);
        if passed_on_target {
            continue;
        }
        if update_merge {
            if certified_reported.is_none() {
                match clock.ci_checks(commit) {
                    Ok(checks) => certified_reported = Some(checks),
                    Err(e) => {
                        let certified_shown = crate::report::name(commit);
                        findings.push(format!(
                            "The preserved-behaviour route needs the trusted base's required CI checks on the certified commit {certified_shown}, but the host cannot report them: {} {}",
                            redactor.scrub(e.message.trim_end_matches('.')),
                            redactor.scrub(&e.next)
                        ));
                        return false;
                    }
                }
            }
            let certified_states: Vec<_> = certified_reported
                .as_deref()
                .unwrap_or_default()
                .iter()
                .filter(|check| check.name == *name && check.commit == commit)
                .map(|check| &check.state)
                .collect();
            if !certified_states.is_empty()
                && !certified_states.contains(&&crate::CiState::Failed)
                && !certified_states.contains(&&crate::CiState::Pending)
            {
                continue;
            }
        }
        if states.is_empty() {
            findings.push(format!(
                "The preserved-behaviour route needs the trusted base's required CI check {check} on {place}, but it did not run there; run it on that commit, then rerun the gate."
            ));
        } else if states.contains(&&crate::CiState::Pending) {
            findings.push(format!(
                "The preserved-behaviour route needs the trusted base's required CI check {check} on {place}, but it has not finished; wait for it, then rerun the gate."
            ));
        }
    }
    findings.len() == before
}

// Evaluate only committed objects, not the pack's base-proof evidence or the
// ticket's test setting.
fn config_only_exemption(
    top: &Path,
    base: &str,
    head: &str,
    proof: &str,
    recorded: &str,
    folder: &str,
) -> Result<bool, Error> {
    let config_only = |to| {
        let merge = git::merge_base(top, base, to)?;
        adlc_signals::config_only_between(top, &merge, to, folder).map_err(|_| {
            error(
                "Cannot read config-only diff objects; fetch base, head and proof history.",
                git::HISTORY_NEXT,
            )
        })
    };
    if !config_only(recorded)? || !config_only(proof)? || !config_only(head)? {
        return Ok(false);
    }
    // Recompute from the committed history. No pack evidence is used here.
    let only_metadata = |end| {
        adlc_packs::base_proof::only_run_metadata_between(top, folder, recorded, end)
            .map_err(|e| error(e.message, e.next))
    };
    Ok(only_metadata(proof)? && only_metadata(head)?)
}

/// What the gate needs to accept a run-owned test that grew at mutation: the latest
/// passing mutation tree, if any, and the pack test-name rule.
type Growth<'a> = (Option<&'a str>, &'a dyn Fn(&str) -> bool);

/// Checks that `step` changed a test, when the run needs one, and returns whether the
/// config-only exemption skipped that check, with the tests of `step` that a later commit
/// changed. A later change is a notice for the status comment, not a finding (contract §10).
#[allow(clippy::too_many_arguments)]
fn test_first_tests(
    top: &Path,
    change: adlc_evidence::Change<'_>,
    exclude_base: &str,
    first: &str,
    head: &str,
    step: &str,
    tests_required: bool,
    config_only: bool,
    growth: Option<Growth<'_>>,
    data: &adlc_packs::test_data::TestData,
    findings: &mut Vec<String>,
) -> Result<(bool, Vec<String>), Error> {
    let merge = git::merge_base(top, change.base, first)?;
    let diff = adlc_signals::diff_between(top, &merge, first).map_err(|_| {
        error(
            format!("Cannot read the test objects of {step}; fetch the {step} commit."),
            git::HISTORY_NEXT,
        )
    })?;
    let globs = adlc_packs::steps::may_write_test_first();
    let paths: Vec<_> = diff
        .files
        .iter()
        .filter(|f| step == "base-proof" || f.status != Status::Deleted)
        .filter(|f| {
            globs.iter().any(|g| adlc_paths::glob::matches(g, &f.path))
                || data.covers(&f.path)
                || data.is_test(&f.path)
        })
        .map(|f| f.path.clone())
        .collect();
    // Inline test modules count as tests at test-first (contract 11.1).
    // The gate classifies them with ADLC's own function.
    let mut modules: Vec<String> = Vec::new();
    if step == "test-first" {
        for f in diff.files.iter().filter(|f| f.status != Status::Deleted) {
            if adlc_packs::test_modules::rule_for(&f.path).is_none() {
                continue;
            }
            let before = git::file(top, &merge, &f.path)?;
            let after = git::file(top, first, &f.path)?;
            if adlc_packs::test_modules::change(&f.path, before.as_deref(), after.as_deref())
                == Some(adlc_packs::test_modules::Change::Tests)
            {
                modules.push(f.path.clone());
            }
        }
    }
    let needs_test = (step == "test-first" || tests_required)
        && modules.is_empty()
        && !diff
            .files
            .iter()
            .any(|f| f.status != Status::Deleted && paths.contains(&f.path));
    // `config_only` at `test-first` is a person's approved `- No new test:` reason.
    let skipped = matches!(step, "base-proof" | "test-first") && needs_test && config_only;
    if needs_test && !skipped {
        findings.push(format!(
            "No changed test at {step}; write the failing test and restart the run."
        ));
    }
    let mut changed = git::changed_frozen_paths(top, exclude_base, first, head, &paths)?;
    for path in &modules {
        if changed_test_modules(top, exclude_base, first, head, path)? {
            changed.insert(path.clone());
        }
    }
    let mut later = Vec::new();
    for path in changed {
        // A test that test-first added or edited may grow at mutation (§10).
        if let Some((Some(tree), is_test)) = growth
            && is_test(&path)
            && diff
                .files
                .iter()
                .any(|f| f.path == path && matches!(f.status, Status::Added | Status::Modified))
            && grown_at_mutation(top, exclude_base, first, head, &path, tree)
        {
            continue;
        }
        later.push(path);
    }
    Ok((skipped, later))
}

/// Whether a commit after test-first changed the frozen test modules of `path`. Only the
/// modules are frozen, so code outside them may change. When a version cannot be parsed, the
/// whole file counts, so any change to it is a change to the modules.
fn changed_test_modules(
    top: &Path,
    base: &str,
    first: &str,
    head: &str,
    path: &str,
) -> Result<bool, Error> {
    let Some(frozen) = git::file(top, first, path)? else {
        return Ok(true);
    };
    // The digest also reads the module files that the file declares (contract 11.1), so
    // each one comes from the same commit.
    let modules = |commit: &str, bytes: &[u8]| {
        let read = |file: &str| git::file(top, commit, file).map_err(|e| e.message);
        adlc_packs::test_modules::find_in(path, bytes, &read)
            .and_then(|modules| modules.digest(bytes))
    };
    let frozen_modules = modules(first, &frozen);
    // A commit that changes only a module file can change the digest too, so each commit
    // after the freeze counts.
    let commits = git::text(
        top,
        &[
            "rev-list",
            "--full-history",
            head,
            &format!("^{first}"),
            &format!("^{base}"),
        ],
    )?;
    // History simplification can skip a merge, so head always counts.
    for commit in commits.lines().chain([head]) {
        let Some(bytes) = git::file(top, commit, path)? else {
            return Ok(true);
        };
        let same = match (&frozen_modules, modules(commit, &bytes)) {
            (Some(frozen), Some(now)) => *frozen == now,
            _ => bytes == frozen,
        };
        if !same {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a test that the run added or edited at `first` only grew after it. The latest passing
/// mutation tree must hold the head's file, and every later commit that touches the
/// file must keep the frozen lines unchanged. Any read problem counts as a change.
fn grown_at_mutation(
    top: &Path,
    base: &str,
    first: &str,
    head: &str,
    path: &str,
    mutation_tree: &str,
) -> bool {
    let check = || -> Result<bool, Error> {
        let entry = |at: &str| {
            git::run(
                top,
                &["--literal-pathspecs", "ls-tree", "-z", at, "--", path],
                &[],
            )
        };
        let (at_first, at_head) = (entry(first)?, entry(head)?);
        let mode = |entry: &[u8]| entry.get(..12).map(<[u8]>::to_vec);
        if !at_head.starts_with(b"100644 blob ") && !at_head.starts_with(b"100755 blob ")
            || mode(&at_head) != mode(&at_first)
            || at_head != entry(mutation_tree)?
        {
            return Ok(false);
        }
        let Some(frozen) = git::file(top, first, path)? else {
            return Ok(false);
        };
        let commits = git::text(
            top,
            &[
                "--literal-pathspecs",
                "rev-list",
                "--full-history",
                head,
                &format!("^{first}"),
                &format!("^{base}"),
                "--",
                path,
            ],
        )?;
        for commit in commits.lines() {
            // A mode change that a later commit restores still counts.
            if mode(&entry(commit)?) != mode(&at_first) {
                return Ok(false);
            }
            let Some(bytes) = git::file(top, commit, path)? else {
                return Ok(false);
            };
            if bytes != frozen && !adlc_packs::test_record::adds_lines_only(&frozen, &bytes) {
                return Ok(false);
            }
        }
        Ok(true)
    };
    check().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_repo as repo;
    use serde_json::json;

    #[test]
    fn a_no_test_proof_entry_names_its_kind_and_reason_only_when_valid() {
        for (name, bytes, record) in [
            (
                "no production change",
                &br#"{"schema":"adlc.no-test-proof/1","kind":"no-production-change","reason":"Only docs.","head":"a"}"#[..],
                Some(("no-production-change", "Only docs.")),
            ),
            (
                "approved",
                &br#"{"schema":"adlc.no-test-proof/1","kind":"approved","reason":"A refactor.","head":"a"}"#[..],
                Some(("approved", "A refactor.")),
            ),
            (
                "other schema",
                &br#"{"schema":"adlc.base-proof/1","reason":"Only docs."}"#[..],
                None,
            ),
            (
                "blank reason",
                &br#"{"schema":"adlc.no-test-proof/1","reason":" "}"#[..],
                None,
            ),
            ("not JSON", &b"no"[..], None),
        ] {
            let found = no_test_proof_record(bytes);
            assert_eq!(
                found.as_ref().map(|(kind, reason)| (kind.as_str(), reason.as_str())),
                record,
                "{name}"
            );
        }
    }

    #[test]
    fn required_statements_follow_signals_and_the_ticket() {
        let behavior = {
            let mut set = SignalSet::default();
            set.merge([Signal {
                id: SignalId::BehaviorChange,
                from: Source::Diff,
                reason: "src/app.ts changes code or executable data".into(),
            }]);
            set
        };
        let dependency = {
            let mut set = SignalSet::default();
            set.merge([Signal {
                id: SignalId::DependencyChange,
                from: Source::Diff,
                reason: "package.json changes only dependency versions".into(),
            }]);
            set
        };
        let test_fix = {
            let mut set = SignalSet::default();
            set.merge([Signal {
                id: SignalId::ExistingTestChange,
                from: Source::Diff,
                reason: "The committed diff changes an existing test file.".into(),
            }]);
            set
        };
        let test_lint = {
            let mut set = SignalSet::default();
            set.merge([Signal {
                id: SignalId::TestLintIgnore,
                from: Source::Diff,
                reason: "A pack test adds a lint ignore.".into(),
            }]);
            set
        };
        let planned =
            serde_json::json!({"steps": ["plan", "plan-approval", "build", "static-checks"]});
        for (name, signals, ticket, needs, never) in [
            (
                "no signal and no ticket: minimal",
                SignalSet::default(),
                Value::Null,
                &["minimal"][..],
                &["certificate", "build"][..],
            ),
            (
                "no signal after retractions: the planned steps",
                SignalSet::default(),
                planned.clone(),
                &["plan-approval", "build", "static-checks", "certificate"][..],
                &["minimal", "test-first"][..],
            ),
            (
                "a dependency bump stays on the minimal path and closes with a certificate",
                dependency,
                Value::Null,
                &["static-checks", "certificate"][..],
                &["minimal", "plan", "build", "test-first", "advisory-check"][..],
            ),
            (
                "a test fix stays on the minimal path and closes with review and a certificate",
                test_fix,
                Value::Null,
                &["static-checks", "review", "certificate"][..],
                &["minimal", "plan", "build", "test-first", "mutation"][..],
            ),
            (
                "a test lint ignore requires review and a certificate on the minimal path",
                test_lint,
                Value::Null,
                &["static-checks", "review", "certificate"][..],
                &["minimal", "plan", "build", "test-first", "mutation"][..],
            ),
            (
                "a diff signal adds its steps to the planned ones",
                behavior.clone(),
                planned,
                &["test-first", "build", "mutation", "certificate"][..],
                &["minimal"][..],
            ),
        ] {
            let required = required_steps(&signals, &ticket, false).unwrap();
            for step in needs {
                assert!(required.iter().any(|s| s == step), "{name}: {required:?}");
            }
            for step in never {
                assert!(!required.iter().any(|s| s == step), "{name}: {required:?}");
            }
        }
        let bounded_ticket = serde_json::json!({
            "size":"light",
            "tests":{"required":false,"skipReason":"light change"},
            "steps":["plan","build","static-checks","mutation","review"]
        });
        let variant = |field: &str, value: Value| {
            let mut ticket = bounded_ticket.clone();
            match field {
                "size" => ticket["size"] = value,
                "required" => ticket["tests"]["required"] = value,
                "skipReason" => ticket["tests"]["skipReason"] = value,
                "steps" => ticket["steps"] = value,
                _ => unreachable!(),
            }
            ticket
        };
        for (name, bounded, ticket, needs_test) in [
            ("verified light diff", true, bounded_ticket.clone(), false),
            (
                "legacy bounded ticket",
                true,
                json!({"size":"bounded", "tests":{"required":false,"skipReason":"bounded change"}, "steps":["plan","build","static-checks","mutation","review"]}),
                false,
            ),
            (
                "oversize diff with bounded ticket skips test first",
                false,
                bounded_ticket.clone(),
                false,
            ),
            (
                "standard ticket",
                true,
                variant("size", json!("standard")),
                true,
            ),
            ("missing size", true, variant("size", Value::Null), true),
            (
                "failing test required",
                true,
                variant("required", json!(true)),
                true,
            ),
            (
                "missing required",
                true,
                variant("required", Value::Null),
                true,
            ),
            (
                "wrong skip reason",
                true,
                variant("skipReason", json!("other")),
                true,
            ),
            (
                "missing skip reason",
                true,
                variant("skipReason", Value::Null),
                true,
            ),
            (
                "earlier standard requirement",
                true,
                variant("steps", json!(["plan", "test-first", "build"])),
                true,
            ),
        ] {
            let required = required_steps_for(&behavior, &ticket, false, bounded).unwrap();
            assert_eq!(
                required.iter().any(|step| step == "test-first"),
                needs_test,
                "{name}: {required:?}"
            );
            assert!(
                required.iter().any(|step| step == "build"),
                "{name}: {required:?}"
            );
        }
        for (record, expected) in [
            (
                json!({"schema":"adlc.run-size/1","size":"quick"}),
                Some("quick"),
            ),
            (
                json!({"schema":"adlc.run-size/1","size":"small"}),
                Some("quick"),
            ),
            (
                json!({"schema":"adlc.run-size/1","size":"minimal"}),
                Some("quick"),
            ),
            (
                json!({"schema":"adlc.run-size/1","size":"light"}),
                Some("light"),
            ),
            (
                json!({"schema":"adlc.run-size/1","size":"bounded"}),
                Some("light"),
            ),
            (
                json!({"schema":"adlc.run-size/1","size":"full"}),
                Some("full"),
            ),
            (
                json!({"schema":"adlc.run-size/1","size":"standard"}),
                Some("full"),
            ),
            (
                json!({"schema":"adlc.run-size/1","size":"deep"}),
                Some("deep"),
            ),
            (json!({"schema":"adlc.run-size/1"}), None),
            (
                json!({"schema":"adlc.run-size/1","size":"bounded","extra":true}),
                None,
            ),
        ] {
            assert_eq!(
                parse_run_size(record.to_string().as_bytes()).as_deref(),
                expected,
                "{record}"
            );
        }
        for (size, needs_test, needs_approval) in [
            (None, true, false),
            (Some("light"), false, false),
            (Some("bounded"), false, false),
            (Some("full"), false, true),
            (Some("standard"), false, true),
        ] {
            let required =
                required_steps_for_size(&behavior, &bounded_ticket, false, true, size).unwrap();
            assert_eq!(
                required.iter().any(|step| step == "test-first"),
                needs_test,
                "{size:?}"
            );
            assert_eq!(
                required.iter().any(|step| step == "plan-approval"),
                needs_approval,
                "{size:?}"
            );
        }
        let full_ticket = serde_json::json!({
            "size":"full",
            "tests":{"required":true,"skipReason":null},
            "steps":["plan","build","static-checks","mutation","review"]
        });
        let required =
            required_steps_for_size(&behavior, &full_ticket, false, false, Some("full")).unwrap();
        assert!(
            required.iter().any(|step| step == "test-first"),
            "{required:?}"
        );
        let required =
            required_steps_for_size(&behavior, &full_ticket, false, false, Some("deep")).unwrap();
        assert!(
            required.iter().any(|step| step == "test-first"),
            "{required:?}"
        );
        let no_test_ticket = serde_json::json!({
            "size":"full",
            "tests":{"required":false,"skipReason":"Documentation only"},
            "steps":["plan","build","static-checks","mutation","review"]
        });
        let required =
            required_steps_for_size(&behavior, &no_test_ticket, false, false, Some("deep"))
                .unwrap();
        assert!(
            !required.iter().any(|step| step == "test-first"),
            "{required:?}"
        );
        let repo = repo::Repo::new();
        for module in ["a", "b"] {
            std::fs::create_dir_all(repo.0.join(format!("{module}/src"))).unwrap();
            std::fs::write(repo.0.join(format!("{module}/Cargo.toml")), "").unwrap();
            std::fs::write(repo.0.join(format!("{module}/src/file.js")), "code\n").unwrap();
        }
        std::fs::write(repo.0.join("b/src/generated.js"), "generated\n").unwrap();
        std::fs::write(repo.0.join("b/src/unmarked.js"), "code\n").unwrap();
        std::fs::write(
            repo.0.join(".gitattributes"),
            "b/src/generated.js linguist-generated\n",
        )
        .unwrap();
        repo::git(&repo.0, &["add", "."]);
        let blob = String::from_utf8(
            repo::output(&repo.0, &["hash-object", "-w", "--stdin"], b"target").stdout,
        )
        .unwrap();
        repo::git(
            &repo.0,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("120000,{},a/link", blob.trim()),
            ],
        );
        repo::git(
            &repo.0,
            &["commit", "--quiet", "--no-gpg-sign", "-m", "scope"],
        );
        let base = repo.head();
        // The gate must not consult this uncommitted checkout change.
        std::fs::remove_dir_all(repo.0.join("a/src")).unwrap();
        for (name, scope, expected) in [
            ("one committed file", json!(["a/src/file.js"]), true),
            ("one new file", json!(["a/src/new.js"]), true),
            (
                "base generated file excluded",
                json!(["a/src/file.js", "b/src/generated.js"]),
                true,
            ),
            (
                "two modules",
                json!(["a/src/file.js", "b/src/file.js"]),
                false,
            ),
            ("glob", json!(["a/src/**"]), false),
            ("folder", json!(["a/src"]), false),
            ("missing parent", json!(["a/missing/file.js"]), true),
            ("parent is a file", json!(["a/src/file.js/child.js"]), false),
            ("symlink", json!(["a/link"]), false),
            ("symlink parent", json!(["a/link/file.js"]), false),
            ("empty scope", json!([]), false),
            ("malformed scope", json!([42]), false),
        ] {
            let ticket = json!({"scope":scope});
            assert_eq!(
                bounded_ticket_scope(
                    &repo.0,
                    &base,
                    &base,
                    &ticket,
                    &adlc_signals::RepoRules::default(),
                    &|_| false
                ),
                expected,
                "{name}"
            );
        }
        let mut scope_rules = adlc_signals::RepoRules::default();
        scope_rules.sensitive.push("a/src/**".into());
        for (scope, expected) in [
            (json!(["CODEOWNERS"]), Some(SignalId::OwnershipChange)),
            (json!(["a/src/new.js"]), Some(SignalId::SensitiveCode)),
            (json!(["a/src/"]), Some(SignalId::SensitiveCode)),
            (json!(["b/src/file.js"]), None),
        ] {
            let hits = planned_scope_signals(
                &repo.0,
                &base,
                &base,
                &json!({"scope": scope}),
                &scope_rules,
            )
            .unwrap();
            assert_eq!(
                hits.first().map(|(_, signal)| signal.id),
                expected,
                "{scope}"
            );
        }
        std::fs::write(
            repo.0.join(".gitattributes"),
            "b/src/generated.js linguist-generated\nb/src/unmarked.js linguist-generated\n",
        )
        .unwrap();
        repo::git(&repo.0, &["add", ".gitattributes"]);
        repo::git(
            &repo.0,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-m",
                "branch attributes",
            ],
        );
        let head = repo.head();
        assert!(!bounded_ticket_scope(
            &repo.0,
            &base,
            &head,
            &json!({"scope":["a/src/file.js", "b/src/unmarked.js"]}),
            &adlc_signals::RepoRules::default(),
            &|_| false,
        ));
        assert!(!bounded_ticket_scope(
            &repo.0,
            "missing",
            &base,
            &json!({"scope":["a/src/file.js"]}),
            &adlc_signals::RepoRules::default(),
            &|_| false
        ));
        for (step, expected) in [
            ("build", true),
            ("advisory-check", true),
            ("visual-check", true),
            ("removal-check", true),
            ("review", true),
            ("plan", false),
        ] {
            assert_eq!(bounded_history_step(step), expected, "{step}");
        }

        let history = repo::Repo::new();
        let old_base = history.head();
        let old_subject = history.commit("small.rs", "fn small() {}\n");
        repo::git(&history.0, &["checkout", "--quiet", "--detach", &old_base]);
        let newer_base = history.commit("unrelated.rs", &"unrelated\n".repeat(4_100));
        let policy = BasePolicy::read(&history.0, &newer_base, None).unwrap();
        let statement: Statement = serde_json::from_value(json!({
            "_type": "synthetic", "subject": [{
                "name": "change", "digest": {"gitCommit": old_subject, "gitTree": "synthetic"}
            }], "predicateType": "synthetic", "predicate": {
                "ticket": "synthetic", "step": "build", "result": "pass", "signals": [],
                "reviewers": [], "missingCapabilities": [], "evidence": [],
                "tool": {"version": "synthetic", "policy": null}, "previous": null,
                "time": "2026-01-01T00:00:00Z"
            }
        }))
        .unwrap();
        for (base, expected) in [(old_base, false), (newer_base, true)] {
            assert_eq!(
                historical_deep(
                    &history.0,
                    std::slice::from_ref(&base),
                    std::slice::from_ref(&statement),
                    &policy,
                    &|_| false
                ),
                Some(expected),
                "{base}"
            );
        }
    }

    struct Host;
    impl HostVerifier for Host {
        fn verify(&self, _: &str) -> Result<adlc_evidence::HostVerification, Error> {
            unreachable!("invalid statements fail before host verification")
        }
    }

    #[test]
    fn next_action_invalid_statement_blob() {
        let repo = repo::Repo::new();
        let blob = String::from_utf8(
            repo::output(&repo.0, &["hash-object", "-w", "--stdin"], b"not JSON\n").stdout,
        )
        .unwrap();
        let tree = String::from_utf8(
            repo::output(
                &repo.0,
                &["mktree"],
                format!("100644 blob {}\tstatement.json\n", blob.trim()).as_bytes(),
            )
            .stdout,
        )
        .unwrap();
        let commit = repo::git(
            &repo.0,
            &[
                "commit-tree",
                tree.trim(),
                "-m",
                "Synthetic invalid statement",
            ],
        );
        repo::git(
            &repo.0,
            &["update-ref", "refs/adlc/cert/synthetic", &commit],
        );
        let view = git::View::new(&repo.0, "HEAD", "HEAD").unwrap();
        git::GitRead::certificate(&git::SafeGit(repo.0.clone()), &view.path, "synthetic").unwrap();
        let policy = BasePolicy::read(&view.path, &view.base, None).unwrap();
        let entries = adlc_evidence::read_chain(&view.path, "synthetic").unwrap();
        let error = match check(
            &view,
            "synthetic",
            &entries,
            "synthetic",
            &serde_json::json!({}),
            &policy,
            &Host,
            &adlc_signals::Diff::default(),
            &Secret::new(String::new()),
            &git::SafeGit(repo.0.clone()),
            &crate::times::Clock::at(
                adlc_evidence::timestamp(),
                &crate::times::tests::Opened(None),
                7,
            ),
            None,
            None,
        ) {
            Err(error) => error,
            Ok(_) => panic!("invalid statement was accepted"),
        };
        assert_eq!(
            error.message,
            "Invalid statement; restore the certificate ref."
        );
        assert_eq!(
            error.next,
            "Restore the certificate ref with valid statements, then retry verify."
        );
    }

    /// The gate has no run state. It reads `test-setup-change` from the commits alone.
    #[test]
    fn test_setup_change_comes_from_the_commits_alone() {
        let repo = repo::Repo::new();
        for folder in ["src", "docs", ".cargo", "tests"] {
            std::fs::create_dir_all(repo.0.join(folder)).unwrap();
        }
        repo.commit("src/lib.rs", "mod parse;\n");
        repo.commit("src/parse.rs", "pub fn parse() {}\n");
        repo.commit("docs/guide.md", "Old.\n");
        let base = repo.commit("Cargo.toml", "[package]\nname = \"app\"\n");
        let signals_after = |path: &str, text: &str| {
            repo::git(&repo.0, &["checkout", "--quiet", "--detach", &base]);
            let head = repo.commit(path, text);
            let view = git::View::new(&repo.0, &base, &head).unwrap();
            let policy = BasePolicy::read(&view.path, &view.base, None).unwrap();
            let diff = adlc_signals::diff_between(&view.path, &view.base, &view.head).unwrap();
            diff_signals(&view, &diff, &policy, &|_| false)
        };
        let setup = SignalId::TestSetupChange;
        for (path, text) in [
            (
                "Cargo.toml",
                "[package]\nname = \"app\"\nautotests = false\n",
            ),
            (".cargo/config.toml", "[build]\njobs = 1\n"),
            ("jest.config.js", "module.exports = {};\n"),
            ("package.json", "{\"scripts\":{\"test\":\"true\"}}\n"),
            ("docs/vitest.config.md", "Notes.\n"),
        ] {
            let signals = signals_after(path, text);
            assert!(signals.contains(setup), "{path}: {:?}", signals.ids());
            let derived = adlc_signals::steps::derive(&signals, adlc_signals::steps::ORDER);
            assert!(derived.steps.iter().any(|step| step == "review"), "{path}");
            assert!(derived.reviewers.iter().any(|id| id == "tests"), "{path}");
        }
        let lint = signals_after("tests/fee.rs", "// eslint-disable-next-line no-console\n");
        assert!(lint.contains(SignalId::TestLintIgnore), "{:?}", lint.ids());
        assert!(!lint.contains(SignalId::LintIgnore), "{:?}", lint.ids());
        let derived = adlc_signals::steps::derive(&lint, adlc_signals::steps::ORDER);
        assert_eq!(derived.reviewers, ["tests"]);
        let required = required_steps(&lint, &Value::Null, false).unwrap();
        assert!(required.iter().any(|step| step == "review"));
        assert!(required.iter().any(|step| step == "certificate"));
        assert!(!required.iter().any(|step| step == "build"));
        // The module line of a file that the same change writes.
        repo::git(&repo.0, &["checkout", "--quiet", "--detach", &base]);
        repo.commit(
            "src/parse.rs",
            "pub fn parse() {}\n\n#[test]\nfn parses() {}\n",
        );
        let head = repo.commit("src/lib.rs", "#[cfg(any())]\nmod parse;\n");
        let view = git::View::new(&repo.0, &base, &head).unwrap();
        let policy = BasePolicy::read(&view.path, &view.base, None).unwrap();
        let diff = adlc_signals::diff_between(&view.path, &view.base, &view.head).unwrap();
        assert!(diff_signals(&view, &diff, &policy, &|_| false).contains(setup));
        for (path, text) in [
            (
                "Cargo.toml",
                "[package]\nname = \"app\"\nedition = \"2024\"\n",
            ),
            ("docs/guide.md", "New.\n"),
            ("src/lib.rs", "#[cfg(any())]\nmod parse;\n"),
        ] {
            let signals = signals_after(path, text);
            assert!(!signals.contains(setup), "{path}: {:?}", signals.ids());
        }
    }

    #[test]
    fn only_a_change_inside_a_frozen_test_module_counts() {
        let repo = repo::Repo::new();
        let base = repo::git(&repo.0, &["rev-parse", "HEAD"]);
        let module = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn one() {\n        assert_eq!(super::one(), 1);\n    }\n}\n";
        let file =
            |code: &str, module: &str| format!("pub fn one() -> u8 {{\n    {code}\n}}\n\n{module}");
        let first = repo.commit("lib.rs", &file("0", module));
        let changed =
            |head: &str| changed_test_modules(&repo.0, &base, &first, head, "lib.rs").unwrap();
        let code = repo.commit("lib.rs", &file("1", module));
        assert!(
            !changed(&code),
            "a code change outside the module is allowed"
        );
        let test = repo.commit("lib.rs", &file("1", &module.replace("1);", "2);")));
        assert!(changed(&test), "a change inside the module is refused");
        let restored = repo.commit("lib.rs", &file("1", module));
        assert!(changed(&restored), "a transient module change still counts");
    }

    #[test]
    fn a_macro_import_in_a_declared_module_file_counts() {
        let repo = repo::Repo::new();
        let base = repo::git(&repo.0, &["rev-parse", "HEAD"]);
        let module = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn one() {\n        assert_eq!(super::one(), 1);\n    }\n}\n";
        let quiet = "macro_rules! assert_eq {\n    ($($t:tt)*) => {};\n}\n";
        repo.commit("quiet.rs", quiet);
        let first = repo.commit(
            "lib.rs",
            &format!("mod quiet;\npub fn one() -> u8 {{\n    1\n}}\n\n{module}"),
        );
        let changed =
            |head: &str| changed_test_modules(&repo.0, &base, &first, head, "lib.rs").unwrap();
        // The macros of a module file without a macro import stay in that module.
        let plain = repo.commit("quiet.rs", &format!("pub fn help() {{}}\n{quiet}"));
        assert!(!changed(&plain), "a plain module file change is allowed");
        // Only the module file changes, and the frozen file stays the same.
        let imported = repo.commit("quiet.rs", &format!("#![macro_use]\n{quiet}"));
        assert!(changed(&imported), "an inner macro import is refused");
        let restored = repo.commit("quiet.rs", quiet);
        assert!(changed(&restored), "a transient macro import still counts");
    }

    #[test]
    fn a_frozen_test_module_file_that_cannot_be_parsed_counts_whole() {
        let repo = repo::Repo::new();
        let base = repo::git(&repo.0, &["rev-parse", "HEAD"]);
        let module = "#[cfg(test)]\nmod tests {}\n";
        let first = repo.commit("lib.rs", &format!("pub fn one() {{}}\n{module}"));
        let broken = repo.commit("lib.rs", &format!("pub fn one( {{}}\n{module}"));
        assert!(changed_test_modules(&repo.0, &base, &first, &broken, "lib.rs").unwrap());
    }
}
