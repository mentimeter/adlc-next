//! Host verification is evidence; the domain policy decides who can certify.
use crate::Error;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct Domain(String);
impl Domain {
    pub fn parse(value: &str) -> Result<Self, Error> {
        let valid = !value.is_empty()
            && value.is_ascii()
            && value.split('.').all(|label| {
                !label.is_empty()
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })
            && value != "github.com"
            && !value.ends_with(".github.com");
        if !valid {
            return Err(Error::new(
                "Invalid signing emailDomain.",
                "Set signing.emailDomain to a lowercase ASCII domain, not github.com or its subdomains, in .adlc/config.json.",
            ));
        }
        Ok(Self(value.into()))
    }
    /// The domain as written in the config.
    pub fn as_str(&self) -> &str {
        &self.0
    }
    /// Whether `email` has a local part and this domain, the test the gate applies.
    pub fn matches(&self, email: &str) -> bool {
        let Some((local, domain)) = email.split_once('@') else {
            return false;
        };
        !local.is_empty()
            && !local.contains(char::is_whitespace)
            && domain.eq_ignore_ascii_case(&self.0)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct HostVerification {
    pub sha: String,
    pub verified: bool,
    pub reason: String,
    pub committer_email: String,
}
pub trait HostVerifier {
    fn verify(&self, sha: &str) -> Result<HostVerification, Error>;
    /// The `<owner>/<repo>` that the host checks for. A run grant binds to it. `None`
    /// when unknown; no grant then applies.
    fn repository(&self) -> Option<String> {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "kebab-case")]
pub enum Outcome {
    Eval,
    Certified,
    EvidenceOnly { reason: String },
    Unsigned,
}

pub fn judge(v: &HostVerification, domain: &Domain, step: &str, actor: &str) -> Outcome {
    judge_with_express(v, domain, step, actor, false)
}

/// The approvals other than a person's that a chain check accepts (contract §9.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Allowed {
    /// A plan approval by the express lane.
    pub express: bool,
    /// A plan approval by the human gate policy.
    pub policy: bool,
    /// A waiver by the human gate policy, when the trusted base and the run's valid grant
    /// open `waiver` or `waiverNotBuilt`. The gate still checks each waiver.
    pub policy_waiver: bool,
    /// A plan approval by an opted-in leader chat, where the trusted base allows leader
    /// answers and no plan-approval gate keeps the approval with a person (contract §12,
    /// "Leader answers").
    pub leader: bool,
}

pub(crate) fn approval_refusal(step: &str, actor: &str, allowed: Allowed) -> Option<Outcome> {
    let reason = match (step, actor) {
        ("plan-approval", "express") if !allowed.express => "approval-by-express",
        // The gate allows a policy approval only when the base policy lets the rules
        // settle every plan-approval gate of the change (contract §10).
        ("plan-approval", "policy") if !allowed.policy => "approval-by-policy",
        // A leader approval is never a person's: the gate allows it only where the trusted
        // base allows leader answers (contract §12, "Leader answers").
        ("plan-approval", "leader") if !allowed.leader => "approval-by-leader",
        ("plan-approval", "person" | "express" | "policy" | "leader") => return None,
        ("plan-approval", _) => "approval-by-run",
        (crate::WAIVER_STEP, "person") => return None,
        // A policy waiver needs a waiver gate that a person's grant opens (contract §10).
        (crate::WAIVER_STEP, "policy") if allowed.policy_waiver => return None,
        (crate::WAIVER_STEP, _) => "waiver-not-by-person",
        (crate::BASE_MOVE_STEP, "person") => return None,
        (crate::BASE_MOVE_STEP, _) => "base-move-not-by-person",
        (crate::FEEDBACK_ROUND_STEP, "person") => return None,
        (crate::FEEDBACK_ROUND_STEP, _) => "feedback-round-not-by-person",
        _ => return None,
    };
    Some(Outcome::EvidenceOnly {
        reason: reason.into(),
    })
}

pub fn judge_with_express(
    v: &HostVerification,
    domain: &Domain,
    step: &str,
    actor: &str,
    allow_express: bool,
) -> Outcome {
    judge_with_approvals(v, domain, step, actor, allow_express, false)
}

/// Judges like [`judge_with_express`]. `allow_policy` accepts a plan approval by the
/// human gate policy, when the gate found that the base policy allows it.
pub fn judge_with_approvals(
    v: &HostVerification,
    domain: &Domain,
    step: &str,
    actor: &str,
    allow_express: bool,
    allow_policy: bool,
) -> Outcome {
    judge_allowed(
        v,
        domain,
        step,
        actor,
        Allowed {
            express: allow_express,
            policy: allow_policy,
            policy_waiver: false,
            leader: false,
        },
    )
}

/// Judges like [`judge_with_approvals`], with every approval that `allowed` accepts.
pub fn judge_allowed(
    v: &HostVerification,
    domain: &Domain,
    step: &str,
    actor: &str,
    allowed: Allowed,
) -> Outcome {
    if actor == "eval" {
        return Outcome::Eval;
    }
    if let Some(refusal) = approval_refusal(step, actor, allowed) {
        return refusal;
    }
    if !v.verified && v.reason == "unsigned" {
        return Outcome::Unsigned;
    }
    if !v.verified || v.reason != "valid" {
        return Outcome::EvidenceOnly {
            reason: "signature-not-verified".into(),
        };
    }
    if !domain.matches(&v.committer_email) {
        return Outcome::EvidenceOnly {
            reason: "identity-not-allowed".into(),
        };
    }
    Outcome::Certified
}

#[derive(Debug, Serialize)]
pub struct SignatureEntry {
    pub sha: String,
    #[serde(flatten)]
    pub outcome: Outcome,
    /// The id of the remote decision whose delegated run signer certified this statement.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delegation: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct SignatureReport {
    pub summary: String,
    pub commits: Vec<SignatureEntry>,
}
impl SignatureReport {
    pub(crate) fn new(commits: Vec<SignatureEntry>) -> Self {
        let summary = if !commits.is_empty() && commits.iter().all(|c| c.outcome == Outcome::Eval) {
            "eval"
        } else if !commits.is_empty() && commits.iter().all(|c| c.outcome == Outcome::Certified) {
            "certified"
        } else if !commits.is_empty() && commits.iter().all(|c| c.outcome == Outcome::Unsigned) {
            "unsigned"
        } else {
            "evidence-only"
        };
        Self {
            summary: summary.into(),
            commits,
        }
    }
}
