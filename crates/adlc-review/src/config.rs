use crate::Result;
use std::path::Path;

/// Proposed: one full round and one fix-only re-review by default.
pub fn rounds(top: &Path) -> Result<u8> {
    let text = match std::fs::read_to_string(top.join(".adlc/config.json")) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(2),
        Err(_) => {
            return Err(
                "Cannot read review settings. Make .adlc/config.json readable and retry.".into(),
            );
        }
    };
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|_| {
        "Invalid review settings. Fix .adlc/config.json JSON and retry.".to_string()
    })?;
    let Some(review) = value.get("review") else {
        return Ok(2);
    };
    let invalid = || {
        "Invalid review settings. Set review.rounds to an integer from 1 to 5 in .adlc/config.json and retry.".to_string()
    };
    let object = review.as_object().ok_or_else(invalid)?;
    if object.keys().any(|key| key != "rounds") {
        return Err(invalid());
    }
    match object.get("rounds") {
        None => Ok(2),
        Some(n) => n
            .as_u64()
            .filter(|n| (1..=5).contains(n))
            .map(|n| n as u8)
            .ok_or_else(invalid),
    }
}
