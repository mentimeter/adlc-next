//! Stable bytes shared by the run's attestation and the trusted ticket check.
use serde_json::{Value, json};

/// Encode a ticket-shaped retroactive record as structured evidence.
pub fn retroactive_bytes(work: &Value) -> Result<Vec<u8>, serde_json::Error> {
    let mut work = work.clone();
    work["schema"] = json!("adlc.retroactive/1");
    serde_json::to_vec(&work)
}

/// Digest the same bytes the core stores for retroactive evidence.
pub fn retroactive_digest(work: &Value) -> Result<String, serde_json::Error> {
    retroactive_bytes(work).map(|bytes| crate::sha::digest(&bytes))
}
