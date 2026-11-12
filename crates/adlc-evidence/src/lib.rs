//! Statements and raw evidence stored outside the working tree (contract 9).
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const STATEMENT_TYPE: &str = "https://in-toto.io/Statement/v1";
pub const PREDICATE_TYPE: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/statement/v1");

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Statement {
    pub _type: String,
    pub subject: Vec<Subject>,
    #[serde(rename = "predicateType")]
    pub predicate_type: String,
    pub predicate: Predicate,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subject {
    pub name: String,
    pub digest: Digest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Digest {
    pub git_commit: String,
    pub git_tree: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patch_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Predicate {
    pub ticket: String,
    pub step: String,
    #[serde(flatten)]
    pub result: StepResult,
    pub signals: Vec<String>,
    pub reviewers: Vec<Reviewer>,
    pub missing_capabilities: Vec<String>,
    pub evidence: Vec<EvidenceRef>,
    pub tool: Tool,
    pub previous: Option<String>,
    pub time: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "kebab-case")]
pub enum StepResult {
    Pass,
    Fail,
    NeedsAttention,
    NotRun { reason: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reviewer {
    pub id: String,
    pub model: String,
    pub confirmed: u32,
    pub dismissed: u32,
    pub needs_person: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub version: String,
    pub policy: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceRef {
    pub name: String,
    pub digest: String,
}

pub enum EvidenceKind {
    ReviewPacket,
    ReviewerAnswer,
    Transcript,
    Screenshot,
    TestOutput,
    Lesson,
}

pub enum Signer {
    Unsigned,
    LocalKey { key: PathBuf },
}

pub enum Verify {
    Unsigned,
    AllowedSigners(PathBuf),
}

#[derive(Debug)]
pub struct ChainReport {
    pub commits: Vec<String>,
    pub signed: bool,
}

pub struct CloseRun<'a> {
    pub repo: &'a Path,
    pub ticket: &'a str,
    pub signals: &'a [String],
    pub signer: &'a Signer,
}

#[derive(Debug, Serialize)]
pub struct CloseReport {
    pub event: String,
    pub commit: Option<String>,
    pub pushed: bool,
    pub message: String,
    pub next: String,
}

#[derive(Debug)]
pub struct Error {
    pub message: String,
    pub next: String,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.message, self.next)
    }
}
impl std::error::Error for Error {}

pub fn shard(_ticket: &str) -> String {
    todo!()
}
pub fn subject(_repo: &Path, _head: &str, _base: Option<&str>) -> Result<Digest, Error> {
    todo!()
}
pub fn append(
    _repo: &Path,
    _ticket: &str,
    _st: Statement,
    _signer: &Signer,
) -> Result<String, Error> {
    todo!()
}
pub fn read_chain(_repo: &Path, _ticket: &str) -> Result<Vec<(String, Vec<u8>)>, Error> {
    todo!()
}
pub fn check_chain(_repo: &Path, _ticket: &str, _verify: &Verify) -> Result<ChainReport, Error> {
    todo!()
}
pub fn put_evidence(
    _repo: &Path,
    _ticket: &str,
    _kind: EvidenceKind,
    _bytes: &[u8],
) -> Result<EvidenceRef, Error> {
    todo!()
}
pub fn set_reviewed(_repo: &Path, _ticket: &str, _commit: &str) -> Result<(), Error> {
    todo!()
}
pub fn push(_repo: &Path, _remote: &str, _ticket: &str) -> Result<(), Error> {
    todo!()
}
pub fn close_run(_req: &CloseRun<'_>) -> CloseReport {
    todo!()
}
