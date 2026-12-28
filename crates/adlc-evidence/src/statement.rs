//! Statements and raw evidence stored outside the working tree (contract 9).
use adlc_base::Error;
pub use adlc_base::{
    APPROVAL_SCHEMA_EVIDENCE, ApprovalEvidence, EvidenceRef, REMOTE_DECISION_EVIDENCE,
    SETTLE_ANSWER_EVIDENCE, SETTLE_ANSWERS, approval_evidence,
};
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
#[serde(rename_all = "camelCase")]
pub struct Predicate {
    pub ticket: String,
    pub step: String,
    #[serde(default, rename = "eval", skip_serializing_if = "std::ops::Not::not")]
    pub eval: bool,
    // serde cannot combine deny_unknown_fields with flatten. The chain check
    // rejects unknown fields by comparing the exact bytes after re-encoding.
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
    /// Low findings kept as follow-ups. Omitted when zero, so statements
    /// written before the field existed keep their exact bytes.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub follow_ups: u32,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub version: String,
    pub policy: Option<String>,
    /// The build that wrote the statement, such as `<version>+commit.<sha>`. Omitted
    /// when absent, so a statement written before the field existed keeps its exact bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
}

impl Tool {
    /// The tool fields of a statement that this build writes. It records the build identity
    /// so the gate can disclose which build wrote the statement.
    pub fn this_build() -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION").into(),
            policy: None,
            build: Some(crate::binary_version().into()),
        }
    }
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
    Git,
    Eval {
        key: Option<PathBuf>,
    },
    /// The run key of a delegated run signer (contract §9.3): an SSH private key with no
    /// passphrase in the run folder.
    RunKey {
        key: PathBuf,
    },
}

pub enum Verify<'a> {
    Unsigned,
    AllowedSigners(PathBuf),
    Host(&'a dyn crate::HostVerifier, &'a crate::Domain),
}

#[derive(Debug)]
pub struct ChainReport {
    pub eval: bool,
    pub commits: Vec<String>,
    pub signed: bool,
    pub signatures: crate::SignatureReport,
}

pub struct CloseRun<'a> {
    pub repo: &'a Path,
    pub ticket: &'a str,
    pub branch: Option<&'a str>,
    pub signals: &'a [String],
    pub signer: &'a Signer,
    /// Where origin holds the run's refs (contract §9.1).
    pub namespace: crate::Namespace,
}

#[derive(Debug, Serialize)]
pub struct CloseReport {
    pub event: String,
    pub commit: Option<String>,
    /// The exact change commit used when issuing this certificate.
    #[serde(skip)]
    pub subject: Option<String>,
    pub pushed: bool,
    pub message: String,
    pub next: String,
}

pub(crate) fn encode(st: &Statement) -> Result<Vec<u8>, Error> {
    let mut bytes = serde_json::to_vec(st).map_err(|e| {
        Error::new(
            format!("Cannot encode the statement: {e}."),
            "Correct the statement fields, then retry.",
        )
    })?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub(crate) fn decode(commit: &str, bytes: &[u8]) -> Result<Statement, Error> {
    serde_json::from_slice(bytes).map_err(|e| {
        Error::new(
            format!("Statement at commit {commit} is invalid: {e}."),
            "Restore the original certificate ref, then check it again.",
        )
    })
}
