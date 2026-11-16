//! Stable bytes shared by the run's attestation and the trusted ticket check.
use serde_json::{Value, json};

/// Encode a ticket-shaped existingWork record as structured evidence.
pub fn existing_work_bytes(work: &Value) -> Result<Vec<u8>, serde_json::Error> {
    let mut work = work.clone();
    work["schema"] = json!("adlc.existing-work/1");
    serde_json::to_vec(&work)
}

/// Digest the same bytes the core stores for existing-work evidence.
pub fn existing_work_digest(work: &Value) -> Result<String, serde_json::Error> {
    existing_work_bytes(work).map(|bytes| crate::sha::digest(&bytes))
}
