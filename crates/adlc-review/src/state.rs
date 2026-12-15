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
    /// Read old run files only: a run no longer waits for the owner at a rounds limit.
    #[serde(default, skip_serializing)]
    pub rounds_limit_from: Option<String>,
    /// Read old run files only: the owner no longer grants another round.
    #[serde(default, skip_serializing)]
    pub granted_rounds: u8,
    /// A fixer changed code after the last reviewer round, and no reviewer read that fix.
    /// The deterministic checks prove it. The statement records `fix-review`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unreviewed_fix: bool,
    /// Each path outside run data that such a fix changed. The statement's `fix-review`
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
}
fn is_false(value: &bool) -> bool {
    !*value
}
impl State {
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
    /// run's autofix level.
    pub fn verifier_findings(&self) -> Vec<Finding> {
        self.round_findings()
            .into_iter()
            .filter(|f| self.autofix.covers(f.severity))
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
