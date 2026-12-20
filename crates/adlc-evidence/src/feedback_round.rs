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

/// The step name of the statement that opens a resolution round: the run checks only an edited
/// conflict resolution of its certified change (contract §6, "Conflict resolutions after the
/// certificate").
pub const RESOLUTION_STEP: &str = "resolution";

/// The name of the only evidence entry of a resolution statement. It holds the resolution
/// record: the certified commit, the resolution commit, the hash of the resolution diff and
/// the head that the round checks.
pub const RESOLUTION_EVIDENCE: &str = "resolution";

/// The schema of the resolution record.
pub const RESOLUTION_SCHEMA: &str = "adlc.resolution/1";

/// Whether `evidence` is the one entry that a resolution statement carries.
pub fn resolution_evidence(evidence: &[crate::EvidenceRef]) -> bool {
    matches!(evidence, [entry] if entry.name == RESOLUTION_EVIDENCE)
}

/// Whether `step` opens a round after a certificate: a person's feedback round or the run's
/// resolution round.
pub fn reopens(step: &str) -> bool {
    step == FEEDBACK_ROUND_STEP || step == RESOLUTION_STEP
}
