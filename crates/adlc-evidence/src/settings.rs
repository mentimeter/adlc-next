//! Signing settings shared by the local runner and the trusted-base gate.
use crate::{Domain, Error, Signer};
use serde_json::Value;
pub struct Settings {
    pub signer: Signer,
    pub domain: Option<Domain>,
}
pub fn signing_settings(text: &str) -> Result<Settings, Error> {
    let fail = || {
        Error { message:"Cannot read signing settings.".into(),next:"Set signing to {mode: git or unsigned, emailDomain: a lowercase domain} in .adlc/config.json, then retry.".into() }
    };
    let value: Value = serde_json::from_str(text).map_err(|_| fail())?;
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
        .map(|v| Domain::parse(v.as_str().ok_or_else(fail)?))
        .transpose()?;
    Ok(Settings { signer, domain })
}
