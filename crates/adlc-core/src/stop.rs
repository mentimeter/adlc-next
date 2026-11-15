//! Person-only run stopping. No engine or serve operation calls this module.
use crate::{git::Repo, refusal::Refusal};
use serde_json::Value;

pub trait Confirm {
    /// Show the run summary; return true only when the person types `stop`.
    fn confirm(&mut self, text: &str) -> bool;
}

pub fn stop(
    _repo: &Repo,
    _run: Option<&str>,
    _confirm: &mut dyn Confirm,
) -> Result<Value, Refusal> {
    Err(Refusal::new(
        "not-implemented",
        "Stop is not implemented.",
        "Implement stop.",
    ))
}
