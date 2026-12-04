use crate::{Result, findings::Finding, run::ReviewResult, verify::Decision};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Reviewing,
    Answering,
    Verifying,
    Fixing,
    Owner,
    Passed,
    NotRun,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub schema: String,
    pub round: u8,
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
    pub evidence: Vec<adlc_evidence::EvidenceRef>,
    /// Read old run files, but only the core now owns statement recording.
    #[serde(default, skip_serializing)]
    pub statement_written: bool,
    pub owner_reason: Option<String>,
    /// The owner handover left this round's confirmed findings unfixed. An
    /// owner accept sends them to the fixer, in place of a pass.
    #[serde(default, skip_serializing_if = "is_false")]
    pub fix_after_accept: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_run_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_note: Option<String>,
    /// Set only while the step waits for the owner at the rounds limit: the
    /// tree the last fix or recheck started from, so a granted round reviews its diff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rounds_limit_from: Option<String>,
    /// Owner grants of another round already applied to this state. Each
    /// grant counts once, so a stored answer cannot grant a later round.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub granted_rounds: u8,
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
}
fn is_false(value: &bool) -> bool {
    !*value
}
fn is_zero(value: &u8) -> bool {
    *value == 0
}
impl State {
    /// The step waits for the owner because it reached its rounds limit.
    pub fn at_rounds_limit(&self) -> bool {
        self.phase == Phase::Owner && self.rounds_limit_from.is_some()
    }
    /// The step waits for the owner and the owner has not decided yet.
    pub fn waiting_owner(&self) -> bool {
        self.phase == Phase::Owner && !self.accepted && !self.restart
    }
    /// The owner answered `another round` more often than this state applied.
    pub fn round_grant_pending(&self, granted: usize) -> bool {
        self.at_rounds_limit() && granted > usize::from(self.granted_rounds)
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
    /// The findings the verifier judges this round: the merged findings of medium or higher severity.
    pub fn verifier_findings(&self) -> Vec<Finding> {
        self.round_findings()
            .into_iter()
            .filter(|f| f.severity >= crate::findings::Severity::Medium)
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
/// The follow-ups that `review` and then `second-opinion` saved in a run
/// folder, each with its step id. A missing or unreadable file gives none.
pub fn follow_ups(dir: &Path) -> Vec<(&'static str, Finding)> {
    [crate::step::Kind::Review, crate::step::Kind::SecondOpinion]
        .into_iter()
        .flat_map(|kind| {
            std::fs::read(dir.join(kind.file("-follow-ups.json")))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Vec<Finding>>(&bytes).ok())
                .unwrap_or_default()
                .into_iter()
                .map(move |finding| (kind.id(), finding))
        })
        .collect()
}
