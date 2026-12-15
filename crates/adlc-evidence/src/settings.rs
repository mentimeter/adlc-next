//! Signing settings shared by the local runner and the trusted-base gate.
use crate::{Domain, Error, Signer};
use serde_json::Value;
pub struct Settings {
    pub signer: Signer,
    pub domain: Option<Domain>,
    /// `signing.delegatedSigners`: `Some(true)` for `allowed`, `Some(false)` for `off`,
    /// `None` when the file does not set it.
    pub delegated_signers: Option<bool>,
}
/// Whether delegated run signers are allowed (contract §12), from the
/// `signing.delegatedSigners` value of each file of the trusted base: the repository
/// config and, when there is one, the organisation policy. They are allowed unless a file
/// sets `off`.
pub fn delegated_signers_allowed(files: &[Option<bool>]) -> bool {
    !files.contains(&Some(false))
}

/// [`delegated_signers_allowed`] for the texts of the trusted base's files. A file whose
/// signing settings do not parse is an error, never a file that is silent: the caller
/// fails closed.
pub fn delegated_signers_allowed_in(files: &[&str]) -> Result<bool, Error> {
    let settings: Vec<Option<bool>> = files
        .iter()
        .map(|text| signing_settings(text).map(|settings| settings.delegated_signers))
        .collect::<Result<_, _>>()?;
    Ok(delegated_signers_allowed(&settings))
}

pub fn signing_settings(text: &str) -> Result<Settings, Error> {
    let fail = || {
        Error { message:"Cannot read signing settings.".into(),next:"Set signing to {mode: git or unsigned, emailDomain: a lowercase domain, delegatedSigners: off or allowed} in .adlc/config.json, then retry.".into() }
    };
    let value: Value = serde_json::from_str(text).map_err(|_| fail())?;
    if !value.is_object() {
        return Err(fail());
    }
    let Some(signing) = value.get("signing") else {
        return Ok(Settings {
            signer: Signer::Git,
            domain: None,
            delegated_signers: None,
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
    let delegated_signers = match signing.get("delegatedSigners").map(Value::as_str) {
        None => None,
        Some(Some("allowed")) => Some(true),
        Some(Some("off")) => Some(false),
        _ => return Err(fail()),
    };
    Ok(Settings {
        signer,
        domain,
        delegated_signers,
    })
}
