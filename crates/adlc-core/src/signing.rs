//! Repository signing settings. Missing config uses normal git signing.
use crate::refusal::Refusal;
use adlc_evidence::{Domain, Signer};
use serde_json::Value;
use std::path::Path;

pub struct Settings {
    pub signer: Signer,
    pub domain: Option<Domain>,
}
pub fn load(top: &Path) -> Result<Settings, Refusal> {
    let fail = || {
        Refusal::new(
            "signing-config",
            "Cannot read signing settings.",
            "Set signing to {mode: git or unsigned, emailDomain: a lowercase domain} in .adlc/config.json, then retry.",
        )
    };
    let value: Value = match std::fs::read_to_string(top.join(".adlc/config.json")) {
        Ok(text) => serde_json::from_str(&text).map_err(|_| fail())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(_) => return Err(fail()),
    };
    if !value.is_object() {
        return Err(fail());
    }
    let Some(signing) = value.get("signing") else {
        return Ok(Settings {
            signer: Signer::Git,
            domain: None,
        });
    };
    if !signing.is_object() {
        return Err(fail());
    }
    let signer = match signing.get("mode").map(Value::as_str) {
        None | Some(Some("git")) => Signer::Git,
        Some(Some("unsigned")) => Signer::Unsigned,
        _ => return Err(fail()),
    };
    let domain = signing
        .get("emailDomain")
        .map(|v| {
            let text = v.as_str().ok_or_else(fail)?;
            Domain::parse(text).map_err(evidence_error)
        })
        .transpose()?;
    Ok(Settings { signer, domain })
}
pub(crate) fn evidence_error(e: adlc_evidence::Error) -> Refusal {
    Refusal::new("signing", e.message, e.next)
}
