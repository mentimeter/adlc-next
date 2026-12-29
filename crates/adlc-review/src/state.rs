use crate::{Result, findings::Finding, fix_review::FixTier, run::ReviewResult, verify::Decision};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Reviewing,
    Answering,
    Verifying,
    Fixing,
    /// A fix changed code that is not minimal. Wait for `reviewer.fix` to read its diff.
    FixReviewing,
    Owner,
    Passed,
    NotRun,
    /// The verifier dismissed findings. A `reviewer.dismissal` subagent checks each
    /// dismissal before the step goes on.
    Dismissing,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub schema: String,
    pub round: u8,
    /// Read old run files only: a run no longer has a rounds limit.
    #[serde(default, skip_serializing)]
    pub limit: u8,
    pub phase: Phase,
    pub from: String,
    pub to: String,
    pub documents_from: String,
    pub snapshot_commit: Option<String>,
    pub reviewers: Vec<String>,
    #[serde(default)]
    pub chosen: Vec<crate::choose::Choice>,
    pub may_write: Vec<String>,
    pub frozen: Vec<String>,
    /// Approved sources missing in a reviewed tree, retained for later fixes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approved_missing_tests: Vec<String>,
    pub results: Vec<ReviewResult>,
    pub history: Vec<ReviewResult>,
    pub verdicts: Vec<Decision>,
    pub follow_ups: Vec<Finding>,
    pub confirmed: Vec<Finding>,
    /// Each finding of the run that the run does not fix, with its stable id, in the order
    /// ADLC named them. An entry is never renumbered or removed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unfixed: Vec<Unfixed>,
    /// The number of the last stable id that this step gave. An owner restart keeps it, so
    /// a later id never repeats an earlier one.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub last_id: u32,
    pub evidence: Vec<adlc_evidence::EvidenceRef>,
    /// Read old run files, but only ADLC now owns statement recording.
    #[serde(default, skip_serializing)]
    pub statement_written: bool,
    pub owner_reason: Option<String>,
    /// Read old run files only: a handover that left this round's confirmed findings
    /// unfixed. An owner accept passes the step, and they become `not-fixed` findings. A
    /// save keeps it until that accept.
    #[serde(default, skip_serializing_if = "is_false")]
    pub fix_after_accept: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_run_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_note: Option<String>,
    /// Read old run files only: a run no longer waits for the owner at a rounds limit.
    #[serde(default, skip_serializing)]
    pub rounds_limit_from: Option<String>,
    /// Read old run files only: the owner no longer grants another round.
    #[serde(default, skip_serializing)]
    pub granted_rounds: u8,
    /// A fixer changed code after the last reviewer round, and no fix review read that fix.
    /// The deterministic checks prove it. The statement records `fix-review`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unreviewed_fix: bool,
    /// Each path outside run data that a fix changed. The statement's `fix-paths`
    /// evidence lists them, so the gate does not report them again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixed_paths: Vec<String>,
    /// The owner accepted this owner handover. The step passes on the
    /// reviewed tree, and its statement keeps `needs-attention`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub accepted: bool,
    /// The owner asked to restart this review. The next `advance` starts a
    /// new review at round 1 on the current tree.
    #[serde(default, skip_serializing_if = "is_false")]
    pub restart: bool,
    /// The rule controls of this round, from the base `REVIEW.md` files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<crate::controls::Controls>,
    /// One line for each finding that a rule control changed, in every round.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rule_actions: Vec<String>,
    /// The reviewed tree that the review eval last ran on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_eval: Option<String>,
    /// The run's `review.autofix` level. A state written before the setting existed reads
    /// as `medium`, the level those runs used.
    #[serde(default)]
    pub autofix: crate::config::Autofix,
    /// The last fix of this step, while it can still be reverted: ADLC's checks after
    /// it may still fail. A new round clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_fix: Option<PendingFix>,
    /// A revert whose restore or commit has not finished yet. The next `done` resumes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_revert: Option<PendingRevert>,
    /// The findings that the last fix gave up with `fails-checks`, saved with its failed
    /// test rerun. Each new try replaces the list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub given_up: Vec<crate::fix::Left>,
    /// Each fix that failed its checks after the last try, and that ADLC reverted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reverted: Vec<RevertedFix>,
    /// ADLC reverted a fix after this step passed. The step must pass once more, so
    /// that its statement records the revert.
    #[serde(default, skip_serializing_if = "is_false")]
    pub restate: bool,
    /// The model that the `second-opinion` handoff names: a third family where one is
    /// available. The harness may run another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_model: Option<String>,
    /// The verifier's decisions while the dismissal check runs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_decisions: Vec<Decision>,
    /// The round-1 reviewers whose answers ADLC took from the pre-review. ADLC wrote
    /// each answer file, so no dispatch goes out for them (contract §6, "`mutation`:
    /// pre-review").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub staged: Vec<String>,
    /// The verifier of this round may give `design-change`: the run had an approved plan for a
    /// witness to quote when the round went to the verifier.
    #[serde(default, skip_serializing_if = "is_false")]
    pub design_changes: bool,
    /// The next reopened round checks a conflict resolution: one reviewer reads only the
    /// resolution, and a confirmed finding goes to the owner.
    #[serde(default, skip_serializing_if = "is_false")]
    pub resolution: bool,
    /// The work of the next feedback round, from the round's change (contract §6, "Round
    /// scope"). ADLC sets it before the round starts and the reopened round takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_scope: Option<RoundScope>,
    /// This round recorded `round-scoped`: the second opinion did not run on a round that
    /// needed none. The statement names the missing capability.
    #[serde(default, skip_serializing_if = "is_false")]
    pub round_scoped: bool,
    /// The items that the owner picked for this feedback round.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub round_items: Vec<RoundItem>,
    /// The feedback round number that `round_items` came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_items_round: Option<u32>,
    /// The finding ids of this round that go against an item in `round_items`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<String>,
    /// The fix review that waits for the answer of `reviewer.fix`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix_check: Option<FixCheck>,
    /// The count of fix reviews that ran in this round.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fix_passes: u8,
    /// The confirmed findings came from a fix review whose findings were all Low. The next
    /// fix ends the loop.
    #[serde(default, skip_serializing_if = "is_false")]
    pub final_fix: bool,
    /// One record for each fix of this step, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixes: Vec<FixRecord>,
    /// The tree before the fix of the fix review whose findings the verifier judges now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix_review_from: Option<String>,
    /// Absolute deadlines (Unix milliseconds) of the waiting reviewers whose role has a
    /// fallback model. A role without a fallback has no deadline.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reviewer_deadlines: BTreeMap<String, u64>,
    /// The fallback model configured for each waiting reviewer of this round.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reviewer_fallbacks: BTreeMap<String, String>,
    /// The waiting reviewers that timed out and now wait for their fallback, which has no
    /// time limit.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub active_fallbacks: BTreeMap<String, String>,
    /// The current round took the reviewer set that ADLC chose for a feedback round scope.
    #[serde(default, skip_serializing_if = "is_false")]
    pub scoped_reviewers: bool,
}
/// The fix review that waits for an answer: the tree before the fix, the findings that the
/// fix is for, and the pass number.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixCheck {
    pub from: String,
    pub fixed: Vec<Finding>,
    pub pass: u8,
    /// The model that ADLC chose for the fix review that waits for an answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The effort that ADLC chose for the fix review that waits for an answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}
/// What ADLC did with one fix of a review or second-opinion step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixRecord {
    /// The size of the fix diff: `quick`, `light`, `full` or `deep`.
    pub size: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub carried: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<String>,
    /// `skipped` for a minimal fix, `ran`, `unavailable` or `final-low`.
    pub review: String,
    /// The fix review tier: `cheap` or `mid`, when the fix review ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<FixTier>,
}
/// An item that the owner picked for a feedback round: a comment or a change from the
/// owner's feedback. A design-change witness can quote its text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundItem {
    pub id: String,
    pub text: String,
}
/// The work of one feedback round: its reviewers, and whether the second opinion only
/// records that the round needed none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoundScope {
    /// The whole reviewer set of the reopened round.
    pub reviewers: Vec<String>,
    /// The second opinion records a pass on the reviewed tree without a model call.
    #[serde(default, skip_serializing_if = "is_false")]
    pub record_only: bool,
}
/// A fix that ADLC can still revert, with what the state held before it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingFix {
    /// The reviewed tree before the fix.
    pub reviewed: String,
    /// ADLC's snapshot commit of that tree.
    pub snapshot: String,
    /// The confirmed findings that the fix was for.
    pub findings: Vec<Finding>,
    /// `fixed_paths` before the fix.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixed_paths: Vec<String>,
    /// `unreviewed_fix` before the fix.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unreviewed_fix: bool,
    /// The fix path evidence before the fix, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix_evidence: Option<adlc_evidence::EvidenceRef>,
    /// `fixes` before the fix.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixes: Vec<FixRecord>,
}
/// A revert of a fix that has started but not finished yet.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingRevert {
    /// HEAD before the restore.
    pub head: String,
    /// ADLC's snapshot commit of the reviewed tree.
    pub snapshot: String,
    /// The paths that ADLC restores.
    pub paths: Vec<String>,
    /// The confirmed findings that the fix was for.
    pub findings: Vec<Finding>,
    /// The check that the fix failed: `test-command`, `static-checks` or `mutation`.
    pub check: String,
    /// The reviewed tree before the fix.
    pub reviewed: String,
    /// The step whose refusal started the revert.
    pub step: String,
}
/// A fix that ADLC reverted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevertedFix {
    /// The check that the fix failed: `test-command`, `static-checks` or `mutation`.
    pub check: String,
    /// The paths that ADLC restored.
    pub paths: Vec<String>,
    /// The stable ids of the findings that the fix was for. They are now not fixed.
    pub ids: Vec<String>,
    /// The commit that made the revert, when the restore had a path to commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}
fn is_false(value: &bool) -> bool {
    !*value
}
fn is_zero<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}
/// The group of a finding that the run does not fix (contract §6, "Review: findings the
/// run does not fix").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Group {
    /// A confirmed finding that the run did not fix.
    NotFixed,
    /// A finding that the verifier dismissed, and whose dismissal stands.
    Disputed,
    /// A finding below the autofix level.
    FollowUp,
}
impl Group {
    /// The groups in the order that every view lists them.
    pub const ALL: [Group; 3] = [Group::NotFixed, Group::Disputed, Group::FollowUp];
}
/// One finding that the run does not fix, with its stable id: `R<n>` for `review` and
/// `S<n>` for `second-opinion`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unfixed {
    pub id: String,
    pub group: Group,
    pub finding: Finding,
    /// The verifier's reason for a disputed finding, or ADLC's reason for a finding
    /// whose fix ADLC reverted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The tree that the finding's line refers to: the tree under review when ADLC gave
    /// the finding its id. A run from before this field has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
    /// The checked witness of a design change: a not-fixed finding that the owner decides on
    /// the pull request (contract §6, "Review: design changes").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<crate::verify::Witness>,
    /// The verifier gave the finding `design-change`, with an accepted witness or not.
    #[serde(default, skip_serializing_if = "is_false")]
    pub design_change: bool,
    /// The feedback round whose change the owner kept, for a finding that goes against an
    /// item in `round_items` and that the owner accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_in_round: Option<u32>,
    /// The reviewed tree of a later fix that changed the follow-up's cited line. The run then
    /// counts the follow-up as fixed. A later round that raises the same claim again, or a
    /// revert of that fix, clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_in: Option<String>,
    /// The reopen cap stopped the review loop in the round that found this follow-up, so no
    /// reviewer checked a fix for it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub found_in_final_round: bool,
}
impl Unfixed {
    /// The finding is a design change: a feedback round never fixes it (contract §6, "Review:
    /// design changes"). A record from before `design_change` tells it by its decision.
    pub fn is_design_change(&self) -> bool {
        self.design_change || self.decision.is_some()
    }
}
impl State {
    /// Give `finding` the next stable id of `kind` in `group`. A finding that already has an
    /// id keeps it and its group.
    pub fn name_unfixed(
        &mut self,
        kind: crate::step::Kind,
        group: Group,
        finding: &Finding,
        reason: Option<String>,
    ) {
        if self.unfixed.iter().any(|u| u.finding.id == finding.id) {
            return;
        }
        self.last_id += 1;
        self.unfixed.push(Unfixed {
            id: format!("{}{}", kind.id_prefix(), self.last_id),
            group,
            finding: finding.clone(),
            reason,
            tree: Some(self.to.clone()),
            decision: None,
            design_change: false,
            kept_in_round: None,
            fixed_in: None,
            found_in_final_round: false,
        });
    }
    /// Name a design change as not fixed. A checked `witness` makes it a decision for the owner.
    pub fn name_decision(
        &mut self,
        kind: crate::step::Kind,
        finding: &Finding,
        reason: Option<String>,
        witness: Option<crate::verify::Witness>,
    ) {
        self.name_unfixed(kind, Group::NotFixed, finding, reason);
        if let Some(entry) = self
            .unfixed
            .iter_mut()
            .find(|u| u.finding.id == finding.id && u.group == Group::NotFixed)
        {
            entry.design_change = true;
            if entry.decision.is_none() {
                entry.decision = witness;
            }
        }
    }
    /// Name each follow-up that has no stable id yet, in order. A run file from before
    /// stable ids gets the same ids on every read, and the next `advance` saves them.
    pub fn adopt_follow_ups(&mut self, kind: crate::step::Kind) {
        for finding in self.follow_ups.clone() {
            self.name_unfixed(kind, Group::FollowUp, &finding, None);
        }
    }
    /// The step waits for the owner and the owner has not decided yet.
    pub fn waiting_owner(&self) -> bool {
        self.phase == Phase::Owner && !self.accepted && !self.restart
    }
    pub fn notice(&self) -> Option<String> {
        let accepted = self
            .accepted
            .then(|| "The owner accepted this outcome.".to_string());
        let notes = self
            .owner_reason
            .iter()
            .chain(&self.resolution_note)
            .chain(&accepted)
            .cloned()
            .collect::<Vec<_>>();
        (!notes.is_empty()).then(|| notes.join(" "))
    }
}
impl State {
    /// This round's findings, with each claim that several reviewers raised merged into one.
    /// Rule controls then apply; they never lower or drop a security or contract finding.
    pub fn round_findings(&self) -> Vec<Finding> {
        self.ruled_findings().0
    }
    /// This round's findings after rule controls, and one line per finding that a control changed.
    pub fn ruled_findings(&self) -> (Vec<Finding>, Vec<String>) {
        crate::controls::apply(
            &self.controls,
            crate::findings::merge_duplicates(
                self.results
                    .iter()
                    .flat_map(|r| &r.findings)
                    .cloned()
                    .collect(),
            ),
        )
    }
    /// The findings the verifier judges this round: the merged findings at or above the
    /// run's autofix level. A final fix review sends all its Low findings.
    pub fn verifier_findings(&self) -> Vec<Finding> {
        self.round_findings()
            .into_iter()
            .filter(|f| self.final_fix || self.autofix.covers(f.severity))
            .collect()
    }
}
pub fn load(dir: &Path) -> Result<Option<State>> {
    load_kind(dir, crate::step::Kind::Review)
}
pub fn load_kind(dir: &Path, kind: crate::step::Kind) -> Result<Option<State>> {
    let name = kind.file(".json");
    match std::fs::read(dir.join(&name)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| format!("Invalid {name}. Restore the saved run state and retry done.")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(format!(
            "Cannot read {name}. Make the run folder readable and retry done."
        )),
    }
}
/// Append one event line to the run's `log.jsonl`, as the step timing log records it.
pub fn log(dir: &Path, entry: &serde_json::Value) -> Result<()> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("log.jsonl"))
        .map_err(|_| {
            "Cannot write the run log. Make the run folder writable and retry done.".to_string()
        })?;
    let mut line = entry.to_string();
    line.push('\n');
    file.write_all(line.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|_| {
            "Cannot write the run log. Make the run folder writable and retry done.".to_string()
        })
}
pub fn write(dir: &Path, name: &str, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|_| {
        "Cannot encode review state. Restore the run state and retry done.".to_string()
    })?;
    adlc_evidence::write_atomic(&dir.join(name), &bytes).map_err(io_error)
}
fn io_error(_: std::io::Error) -> String {
    "Cannot save review state. Make the run folder writable and retry done.".into()
}
pub fn save(dir: &Path, state: &State) -> Result<()> {
    save_kind(dir, state, crate::step::Kind::Review)
}
pub fn save_kind(dir: &Path, state: &State, kind: crate::step::Kind) -> Result<()> {
    write(dir, &kind.file(".json"), state)
}
/// The findings that `review` and then `second-opinion` do not fix, each with its step id,
/// from ADLC's saved review states and the findings that a stop kept
/// ([`crate::stopped`]). A missing or unreadable state gives none.
pub fn unfixed(dir: &Path) -> Vec<(&'static str, Unfixed)> {
    [crate::step::Kind::Review, crate::step::Kind::SecondOpinion]
        .into_iter()
        .flat_map(|kind| {
            let mut entries = load_kind(dir, kind)
                .ok()
                .flatten()
                .map(|mut state| {
                    state.adopt_follow_ups(kind);
                    state.unfixed
                })
                .unwrap_or_default();
            entries.extend(crate::stopped::entries(dir, kind));
            entries.sort_by_key(|entry| entry.group);
            entries.into_iter().map(move |entry| (kind.id(), entry))
        })
        .collect()
}
