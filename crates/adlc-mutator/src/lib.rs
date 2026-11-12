use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    path::Path,
    time::{Duration, Instant},
};
pub mod substitute;
pub mod wasm;

#[derive(Debug, Clone)]
pub struct MutatorError {
    pub message: String,
    pub next: String,
}
impl MutatorError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            next: "Fix the pack or restore the affected file, then repeat the request.".into(),
        }
    }
}
impl std::fmt::Display for MutatorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.message, self.next)
    }
}
impl std::error::Error for MutatorError {}
pub struct Grammar {
    pub name: String,
    pub files: Vec<String>,
    pub bytes: Vec<u8>,
}
pub struct Input {
    pub file: String,
    pub bytes: Vec<u8>,
    pub lines: Option<BTreeSet<usize>>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Mutant {
    pub id: String,
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub rule: String,
    pub original: String,
    pub replacement: String,
    pub outcome: String,
    pub ms: u128,
    #[serde(skip)]
    pub start: usize,
    #[serde(skip)]
    pub end: usize,
}
impl Mutant {
    pub fn apply(&self, source: &[u8]) -> Vec<u8> {
        [
            &source[..self.start],
            self.replacement.as_bytes(),
            &source[self.end..],
        ]
        .concat()
    }
}
#[derive(Debug, Default)]
pub struct Generated {
    pub mutants: Vec<Mutant>,
    pub skipped: Vec<serde_json::Value>,
    pub unmatched: Vec<String>,
}
pub struct Mutator;
impl Mutator {
    pub fn load(_: Vec<Grammar>, _: &str) -> Result<Self, MutatorError> {
        Err(MutatorError::new("not implemented"))
    }
    pub fn generate(&mut self, _: Vec<Input>) -> Result<Generated, MutatorError> {
        Err(MutatorError::new("not implemented"))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunResult {
    Passed,
    Failed,
    TimedOut,
}
pub trait Runner {
    fn run(&mut self, timeout: Duration) -> Result<RunResult, MutatorError>;
}
pub fn recover(_: &Path, _: &Path) -> Result<(), MutatorError> {
    Err(MutatorError::new("not implemented"))
}
pub fn run(
    _: &Path,
    _: &Path,
    _: &mut [Mutant],
    _: Instant,
    _: Duration,
    _: &mut impl Runner,
) -> Result<(), MutatorError> {
    Err(MutatorError::new("not implemented"))
}
