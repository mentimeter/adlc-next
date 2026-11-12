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
    load_config(top, false)
}

/// Local approval and its closing statement must still sign when the config
/// is unparsable. Verification deliberately uses the strict loader above.
pub(crate) fn load_for_approval(top: &Path) -> Result<Settings, Refusal> {
    load_config(top, true)
}

fn load_config(top: &Path, allow_unparsable: bool) -> Result<Settings, Refusal> {
    let fail = || {
        Refusal::new(
            "signing-config",
            "Cannot read signing settings.",
            "Set signing to {mode: git or unsigned, emailDomain: a lowercase domain} in .adlc/config.json, then retry.",
        )
    };
    let value: Value = match std::fs::read_to_string(top.join(".adlc/config.json")) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(error) if allow_unparsable => {
                eprintln!(
                    "adlc-next: warning: cannot parse .adlc/config.json: {error}; using git signing for local approval statements. Fix .adlc/config.json before verification."
                );
                return Ok(Settings {
                    signer: Signer::Git,
                    domain: None,
                });
            }
            Err(_) => return Err(fail()),
        },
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
            Domain::parse(text).map_err(|e| Refusal::new("signing-config", e.message, e.next))
        })
        .transpose()?;
    Ok(Settings { signer, domain })
}
pub(crate) fn evidence_error(e: adlc_evidence::Error) -> Refusal {
    Refusal::new("signing", e.message, e.next)
}
