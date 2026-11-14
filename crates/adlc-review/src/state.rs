use crate::{Result, findings::Finding, run::ReviewResult, verify::Decision};
use serde::{Deserialize, Serialize};
use std::{io::Write, path::Path};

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_run_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_note: Option<String>,
}
impl State {
    pub fn notice(&self) -> Option<String> {
        let notes = self
            .owner_reason
            .iter()
            .chain(&self.resolution_note)
            .cloned()
            .collect::<Vec<_>>();
        (!notes.is_empty()).then(|| notes.join(" "))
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
    let tmp = dir.join(format!("{name}.tmp"));
    let mut file = std::fs::File::create(&tmp).map_err(io_error)?;
    file.write_all(&bytes)
        .and_then(|()| file.sync_all())
        .map_err(io_error)?;
    drop(file);
    std::fs::rename(tmp, dir.join(name)).map_err(io_error)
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
