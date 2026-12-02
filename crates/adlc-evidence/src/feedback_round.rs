//! A person's reopen of a certified run for a feedback round (contract 6 and 9.2).

/// The step name of the statement that opens a feedback round.
pub const FEEDBACK_ROUND_STEP: &str = "feedback-round";

/// The name of the only evidence entry of a feedback-round statement. It holds
/// the scrubbed record of the pull request items that the person picked.
pub const FEEDBACK_ROUND_EVIDENCE: &str = "feedback-round";

/// Whether `evidence` is the one entry that a feedback-round statement carries.
pub fn feedback_round_evidence(evidence: &[crate::EvidenceRef]) -> bool {
    matches!(evidence, [entry] if entry.name == FEEDBACK_ROUND_EVIDENCE)
}
