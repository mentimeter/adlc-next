//! A run's state on disk (contract 13): `state.json` and `log.jsonl`, under
//! the git folder shared by all worktrees.

use crate::refusal::Refusal;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunStatus {
    Open,
    Finished,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WaitingFor {
    Agent,
    Owner,
    Ci,
    Engineer,
}

/// An open question for the owner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    pub text: String,
    pub options: Vec<String>,
}

/// An answer, kept word for word.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub question: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunState {
    pub run: String,
    pub request: String,
    pub branch: Option<String>,
    pub session: String,
    /// Index of the open step. Equals the number of steps when finished.
    pub open: usize,
    pub status: RunStatus,
    /// Refused `done` calls, by step id.
    pub flail: BTreeMap<String, u32>,
    pub waiting_for: WaitingFor,
    /// Open questions only; an answered question moves to `answers`.
    pub questions: Vec<Question>,
    pub answers: Vec<Answer>,
}

/// `<git common dir>/adlc-next/runs`.
pub fn runs_dir(_common_dir: &Path) -> PathBuf {
    unimplemented!("state")
}

/// `<git common dir>/adlc-next/runs/<run>`.
pub fn run_dir(_common_dir: &Path, _run: &str) -> PathBuf {
    unimplemented!("state")
}

/// Loads a run's state. Refuses `unknown-run` when there is none.
pub fn load(_common_dir: &Path, _run: &str) -> Result<RunState, Refusal> {
    unimplemented!("state")
}

/// Writes `state.json` through a temporary file and a rename, so a reader
/// sees the old state or the new one, never half of one.
pub fn save_atomic(_dir: &Path, _state: &RunState) -> io::Result<()> {
    unimplemented!("state")
}

/// Appends one line to `log.jsonl` and syncs it.
pub fn append_log(_dir: &Path, _entry: &Value) -> io::Result<()> {
    unimplemented!("state")
}

/// The run of `branch`: the newest open one, else the newest of any status.
pub fn find_run(_common_dir: &Path, _branch: &str) -> Option<RunState> {
    unimplemented!("state")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::temp_dir;
    use serde_json::json;

    fn sample() -> RunState {
        RunState {
            run: "T-0000000000000000000000000A".into(),
            request: "do a thing".into(),
            branch: Some("main".into()),
            session: "s-1".into(),
            open: 1,
            status: RunStatus::Open,
            flail: BTreeMap::from([("stub-one".to_string(), 2)]),
            waiting_for: WaitingFor::Agent,
            questions: vec![Question {
                id: "q-1".into(),
                text: "Which?".into(),
                options: vec!["a".into(), "b".into()],
            }],
            answers: vec![Answer {
                question: "q-0".into(),
                text: "  word for word  ".into(),
            }],
        }
    }

    #[test]
    fn save_is_atomic_and_round_trips() {
        let common = temp_dir("state-save");
        let state = sample();
        let dir = run_dir(&common, &state.run);
        std::fs::create_dir_all(&dir).unwrap();
        save_atomic(&dir, &state).unwrap();
        let mut changed = state.clone();
        changed.open = 2;
        save_atomic(&dir, &changed).unwrap();
        assert_eq!(load(&common, &state.run).unwrap(), changed);
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["state.json".to_string()], "no temporary file");
    }

    #[test]
    fn log_appends_one_line_per_entry() {
        let dir = temp_dir("state-log");
        append_log(&dir, &json!({"n": 1})).unwrap();
        append_log(&dir, &json!({"n": 2, "text": "a\nb"})).unwrap();
        let text = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert_eq!(
            serde_json::from_str::<Value>(lines[1]).unwrap()["text"],
            "a\nb"
        );
    }
}
