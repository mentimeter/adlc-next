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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceRef {
    pub name: String,
    pub digest: String,
}

/// The name of the evidence entry that records the approval digest schema.
/// Its `digest` field holds the schema name, such as `adlc.approval/3`.
pub const APPROVAL_SCHEMA_EVIDENCE: &str = "approval-schema";

/// The evidence of a passing plan approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApprovalEvidence<'a> {
    /// The `approved-plan` digest: the covered plan text.
    pub plan: &'a str,
    /// The `approved-checks` digest: the Appendix checks frozen at approval.
    /// Approvals written before this entry existed have none.
    pub checks: Option<&'a str>,
    /// The `approval-schema` entry: the schema of the `approved-plan` digest.
    /// Approvals written before this entry existed have none.
    pub schema: Option<&'a str>,
    /// The `settle-answer` entry: the owner's answer to the settle question, `settle-first`
    /// or `go-on`. Only the approval that follows that question has it (contract §7.1).
    pub settle: Option<&'a str>,
    /// The `remote-decision` digest of a remote approval: the SHA-256 of the record that
    /// holds the owner's signed decision (contract §9.3).
    pub remote: Option<&'a str>,
}

/// The evidence name of a remote approval's decision record.
pub const REMOTE_DECISION_EVIDENCE: &str = "remote-decision";

/// The evidence name of the owner's answer to the settle question.
pub const SETTLE_ANSWER_EVIDENCE: &str = "settle-answer";

/// The values of [`SETTLE_ANSWER_EVIDENCE`]: settle what is still open first, or go on.
pub const SETTLE_ANSWERS: [&str; 2] = ["settle-first", "go-on"];

/// Reads a plan approval's evidence. It is exactly `[approved-plan]`,
/// `[approved-plan, approved-checks]` or
/// `[approved-plan, approved-checks, approval-schema]`. After `approval-schema` come an
/// optional `settle-answer`, then, for a remote approval, `remote-decision`, in that order.
/// Any other shape gives none.
pub fn approval_evidence(evidence: &[EvidenceRef]) -> Option<ApprovalEvidence<'_>> {
    let (head, remote) = match evidence {
        [head @ .., remote] if remote.name == REMOTE_DECISION_EVIDENCE && head.len() >= 3 => {
            (head, Some(remote.digest.as_str()))
        }
        _ => (evidence, None),
    };
    let (head, settle) = match head {
        [head @ .., settle] if settle.name == SETTLE_ANSWER_EVIDENCE && head.len() == 3 => {
            if !SETTLE_ANSWERS.contains(&settle.digest.as_str()) {
                return None;
            }
            (head, Some(settle.digest.as_str()))
        }
        _ if remote.is_some() && head.len() != 3 => return None,
        _ => (head, None),
    };
    let mut found = match head {
        [plan] if plan.name == "approved-plan" => ApprovalEvidence {
            plan: &plan.digest,
            checks: None,
            schema: None,
            settle: None,
            remote: None,
        },
        [plan, checks] if plan.name == "approved-plan" && checks.name == "approved-checks" => {
            ApprovalEvidence {
                plan: &plan.digest,
                checks: Some(&checks.digest),
                schema: None,
                settle: None,
                remote: None,
            }
        }
        [plan, checks, schema]
            if plan.name == "approved-plan"
                && checks.name == "approved-checks"
                && schema.name == APPROVAL_SCHEMA_EVIDENCE =>
        {
            ApprovalEvidence {
                plan: &plan.digest,
                checks: Some(&checks.digest),
                schema: Some(&schema.digest),
                settle: None,
                remote: None,
            }
        }
        _ => return None,
    };
    found.settle = settle;
    found.remote = remote;
    Some(found)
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
    /// The merge of the certified commit and an update from the default branch that origin's
    /// branch held. The core pushed it to the run branch in place of the certified commit.
    #[serde(rename = "updateMerge", skip_serializing_if = "Option::is_none")]
    pub update_merge: Option<String>,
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

impl Error {
    pub(crate) fn new(message: impl Into<String>, next: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            next: next.into(),
        }
    }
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
