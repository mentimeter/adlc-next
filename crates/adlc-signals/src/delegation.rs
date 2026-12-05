//! Signer delegations (contract §9.3, "Delegated run signers"). An owner key in
//! `humanGates.grantKeys` signs a small file that lets one run key sign the statements of
//! one run of one repository, for a limited time. The signature uses its own SSH
//! namespace, so a grant or a remote decision never verifies as a delegation. The agent's
//! core and the gate share these checks.
use crate::remote::{repository, seconds, signer_key, ticket_id};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

/// The schema of a delegation file.
pub const SIGNER_SCHEMA: &str = "adlc.signer/1";

/// The schema of the `signer-delegations` evidence of a closing statement.
pub const RECORD_SCHEMA: &str = "adlc.signer-record/1";

/// The name of the closing statement's evidence entry that holds the run's delegations.
pub const EVIDENCE: &str = adlc_evidence::SIGNER_DELEGATIONS;

/// The most bytes of a delegation file or of its signature.
pub const MAX_BYTES: usize = 16 * 1024;

/// The longest time that a delegation holds: seven days.
pub const MAX_LIFETIME_SECONDS: u64 = 7 * 24 * 60 * 60;

/// The most delegations that one record holds.
pub const MAX_RECORDS: usize = 16;

/// A parsed delegation file. Every key is required, and no other key is allowed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delegation {
    /// `<owner>/<repo>`, compared without case.
    pub repository: String,
    /// The run id, a ticket id.
    pub run: String,
    /// The run's public key: `ssh-ed25519` and 68 base64 characters, with no comment.
    pub key: String,
    /// UTC times `YYYY-MM-DDTHH:MM:SSZ`. The key may sign statements from `issued` until
    /// before `expires`.
    pub issued: String,
    pub expires: String,
}

/// One signed delegation in a record: the file and its signature, as text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signed {
    pub id: String,
    pub delegation: String,
    pub signature: String,
}

/// The `signer-delegations` evidence: every delegation that the run accepted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub schema: String,
    pub delegations: Vec<Signed>,
}

/// Why a delegation does not hold. The short names are the codes of the
/// `signing/signer-delegation.jsonl` vectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The trusted base turns delegated run signers off.
    Off,
    /// The file is not a valid delegation, or its id does not name it.
    Invalid,
    /// No key in `humanGates.grantKeys` made the signature.
    Key,
    /// A listed key made the signature, but for another namespace.
    Namespace,
    /// The delegation names another repository, or the repository is unknown.
    Repository,
    /// The delegation names another run.
    Run,
    /// The delegation names another key than the run's own key. Only the agent's core
    /// checks this; the gate checks each statement's signature instead.
    Signer,
}

impl Refused {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "signer-off",
            Self::Invalid => "signer-invalid",
            Self::Key => "signer-key",
            Self::Namespace => "signer-namespace",
            Self::Repository => "signer-repository",
            Self::Run => "signer-run",
            Self::Signer => "signer-other-key",
        }
    }
}

/// The result of the SSH signature check of a delegation file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signature {
    /// A listed owner key signed for the signer namespace. Holds that key's fingerprint.
    Listed(String),
    /// A listed key signed for another namespace.
    OtherNamespace,
    /// No listed key signed, or the signature is not valid.
    Unlisted,
}

/// What a delegation must match.
pub struct Expected<'a> {
    /// Whether the trusted base allows delegated run signers.
    pub allowed: bool,
    /// `<owner>/<repo>` of the run or of the pull request. `None` when unknown: no
    /// delegation holds then.
    pub repository: Option<&'a str>,
    pub run: &'a str,
}

/// A delegation that holds, with the fingerprint of the owner key that signed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub id: String,
    pub delegation: Delegation,
    pub owner: String,
}

/// The id of a delegation file: `signer-` and the first 12 hex digits of its SHA-256.
pub fn id(bytes: &[u8]) -> String {
    let digest = adlc_evidence::sha256(bytes);
    let hex = digest.strip_prefix("sha256:").unwrap_or(&digest);
    format!("signer-{}", &hex[..12])
}

fn invalid(what: &str) -> String {
    format!(
        "The delegation file's {what}. Sign a new delegation with adlc-next approve --remote or adlc-next delegate --remote."
    )
}

impl Delegation {
    /// Reads a delegation file: strict JSON with exactly the known keys.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_BYTES {
            return Err(invalid(&format!("size is more than {MAX_BYTES} bytes")));
        }
        let value: Value =
            serde_json::from_slice(bytes).map_err(|_| invalid("content is not JSON"))?;
        let fields = value
            .as_object()
            .ok_or_else(|| invalid("content is not one JSON object"))?;
        const KEYS: [&str; 6] = ["schema", "repository", "run", "key", "issued", "expires"];
        if let Some(key) = fields.keys().find(|key| !KEYS.contains(&key.as_str())) {
            return Err(invalid(&format!("key {key} is unknown")));
        }
        if value["schema"] != SIGNER_SCHEMA {
            return Err(invalid(&format!("schema is not {SIGNER_SCHEMA}")));
        }
        let text = |key: &str| value[key].as_str();
        let repository = text("repository")
            .filter(|text| repository(text))
            .ok_or_else(|| invalid("repository is not <owner>/<repo>"))?;
        let run = text("run")
            .filter(|text| ticket_id(text))
            .ok_or_else(|| invalid("run is not a run id"))?;
        let key = text("key")
            .filter(|text| signer_key(text))
            .ok_or_else(|| invalid("key is not ssh-ed25519 and 68 base64 characters"))?;
        let time = |key: &str| {
            text(key)
                .filter(|time| seconds(time).is_some())
                .ok_or_else(|| {
                    invalid(&format!(
                        "{key} is not a UTC time such as 2026-12-02T18:00:00Z"
                    ))
                })
        };
        let issued = time("issued")?;
        let expires = time("expires")?;
        let (from, to) = (seconds(issued).unwrap_or(0), seconds(expires).unwrap_or(0));
        if to <= from || to - from > MAX_LIFETIME_SECONDS {
            return Err(invalid(
                "expiry is not after its issue time and within seven days",
            ));
        }
        Ok(Self {
            repository: repository.into(),
            run: run.into(),
            key: key.into(),
            issued: issued.into(),
            expires: expires.into(),
        })
    }

    /// The canonical file bytes: compact JSON in the field order of the contract, then
    /// one newline.
    pub fn to_bytes(&self) -> Vec<u8> {
        let quote = |text: &str| Value::from(text).to_string();
        format!(
            "{{\"schema\":{},\"repository\":{},\"run\":{},\"key\":{},\"issued\":{},\"expires\":{}}}\n",
            quote(SIGNER_SCHEMA),
            quote(&self.repository),
            quote(&self.run),
            quote(&self.key),
            quote(&self.issued),
            quote(&self.expires),
        )
        .into_bytes()
    }
}

/// Judges a delegation file whose signature check gave `signature`. Pure: the caller ran
/// the signature check. The checks run in this order: the opt-in, the file, the
/// signature, the repository and the run.
pub fn judge(
    bytes: &[u8],
    signature: &Signature,
    expected: &Expected<'_>,
) -> Result<Held, (Refused, String)> {
    if !expected.allowed {
        return Err((
            Refused::Off,
            "The trusted base turns delegated run signers off (signing.delegatedSigners).".into(),
        ));
    }
    let delegation = Delegation::parse(bytes).map_err(|reason| (Refused::Invalid, reason))?;
    let owner = match signature {
        Signature::Listed(owner) => owner.clone(),
        Signature::OtherNamespace => {
            return Err((
                Refused::Namespace,
                format!(
                    "The delegation's signature is not for the namespace {}. Sign it with adlc-next approve --remote or adlc-next delegate --remote.",
                    adlc_evidence::SIGNER_NAMESPACE
                ),
            ));
        }
        Signature::Unlisted => {
            return Err((
                Refused::Key,
                "The delegation's signature does not verify with a key in humanGates.grantKeys. Sign it with a listed owner key.".into(),
            ));
        }
    };
    match expected.repository {
        Some(repository) if repository.eq_ignore_ascii_case(&delegation.repository) => {}
        Some(repository) => {
            return Err((
                Refused::Repository,
                format!(
                    "The delegation is for {}, not for {repository}.",
                    delegation.repository
                ),
            ));
        }
        None => {
            return Err((
                Refused::Repository,
                crate::grants::NAME_THE_REPOSITORY.into(),
            ));
        }
    }
    if delegation.run != expected.run {
        return Err((
            Refused::Run,
            format!(
                "The delegation is for run {}, not for run {}.",
                delegation.run, expected.run
            ),
        ));
    }
    Ok(Held {
        id: id(bytes),
        delegation,
        owner,
    })
}

/// Checks a delegation file and its signature by a key in `keys`, for the signer
/// namespace, then binds it to `expected`. `top` is only where the trusted `ssh-keygen`
/// lookup starts.
pub fn check(
    top: &Path,
    keys: &[String],
    bytes: &[u8],
    signature: &[u8],
    expected: &Expected<'_>,
) -> Result<Held, (Refused, String)> {
    if !expected.allowed {
        return judge(bytes, &Signature::Unlisted, expected);
    }
    Delegation::parse(bytes).map_err(|reason| (Refused::Invalid, reason))?;
    if signature.len() > MAX_BYTES {
        return Err((
            Refused::Invalid,
            invalid(&format!("signature is more than {MAX_BYTES} bytes")),
        ));
    }
    let checked = adlc_evidence::check_signer_signature(top, keys, bytes, signature)
        .map_err(|error| (Refused::Key, format!("{} {}", error.message, error.next)))?;
    let signature = match checked {
        adlc_evidence::SignerSignature::Listed(index) => Signature::Listed(
            adlc_evidence::ssh_fingerprint(&keys[index]).unwrap_or_else(|| "SHA256:?".into()),
        ),
        adlc_evidence::SignerSignature::OtherNamespace => Signature::OtherNamespace,
        adlc_evidence::SignerSignature::Unlisted | adlc_evidence::SignerSignature::NoKey => {
            Signature::Unlisted
        }
    };
    judge(bytes, &signature, expected)
}

/// Checks one signed entry of a record: its id names its file, then [`check`].
pub fn check_signed(
    top: &Path,
    keys: &[String],
    signed: &Signed,
    expected: &Expected<'_>,
) -> Result<Held, (Refused, String)> {
    if id(signed.delegation.as_bytes()) != signed.id {
        return Err((
            Refused::Invalid,
            "The delegation's id does not match its file.".into(),
        ));
    }
    check(
        top,
        keys,
        signed.delegation.as_bytes(),
        signed.signature.as_bytes(),
        expected,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const RUN: &str = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";

    fn file() -> Value {
        json!({"schema":SIGNER_SCHEMA,"repository":"acme/app","run":RUN,
            "key":format!("ssh-ed25519 {}", "A".repeat(68)),
            "issued":"2026-12-01T00:00:00Z","expires":"2026-12-08T00:00:00Z"})
    }

    fn expected() -> Expected<'static> {
        Expected {
            allowed: true,
            repository: Some("Acme/App"),
            run: RUN,
        }
    }

    #[test]
    fn a_valid_delegation_parses_round_trips_and_holds() {
        let bytes = file().to_string();
        let parsed = Delegation::parse(bytes.as_bytes()).unwrap();
        let canonical = parsed.to_bytes();
        assert_eq!(Delegation::parse(&canonical).unwrap(), parsed);
        let held = judge(
            &canonical,
            &Signature::Listed("SHA256:x".into()),
            &expected(),
        )
        .unwrap();
        assert!(held.id.starts_with("signer-") && held.id.len() == 19);
        assert_eq!(held.owner, "SHA256:x");
    }

    #[test]
    fn each_refusal_has_its_own_code() {
        let bytes = file().to_string();
        let listed = Signature::Listed("SHA256:x".into());
        let code = |bytes: &[u8], signature: &Signature, expected: &Expected<'_>| {
            judge(bytes, signature, expected)
                .map(|_| ())
                .map_err(|(why, _)| why)
        };
        let off = Expected {
            allowed: false,
            ..expected()
        };
        assert_eq!(code(bytes.as_bytes(), &listed, &off), Err(Refused::Off));
        assert_eq!(
            code(bytes.as_bytes(), &Signature::Unlisted, &expected()),
            Err(Refused::Key)
        );
        assert_eq!(
            code(bytes.as_bytes(), &Signature::OtherNamespace, &expected()),
            Err(Refused::Namespace)
        );
        let other = Expected {
            repository: Some("acme/other"),
            ..expected()
        };
        assert_eq!(
            code(bytes.as_bytes(), &listed, &other),
            Err(Refused::Repository)
        );
        let unknown = Expected {
            repository: None,
            ..expected()
        };
        assert_eq!(
            code(bytes.as_bytes(), &listed, &unknown),
            Err(Refused::Repository)
        );
        let run = Expected {
            run: "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YJ",
            ..expected()
        };
        assert_eq!(code(bytes.as_bytes(), &listed, &run), Err(Refused::Run));
        for (key, value) in [
            ("schema", json!("adlc.signer/2")),
            ("schema", json!("adlc.remote/1")),
            ("repository", json!("acme")),
            ("run", json!("T-1")),
            ("key", json!(format!("ssh-rsa {}", "A".repeat(68)))),
            ("key", json!(format!("ssh-ed25519 {} c", "A".repeat(68)))),
            ("issued", json!("2026-12-01")),
            ("issued", json!(20261201)),
            ("expires", json!("2026-12-08T00:00:01Z")),
            ("expires", json!("2026-12-01T00:00:00Z")),
            ("extra", json!(true)),
        ] {
            let mut changed = file();
            changed[key] = value;
            assert_eq!(
                code(changed.to_string().as_bytes(), &listed, &expected()),
                Err(Refused::Invalid),
                "{key}"
            );
        }
        for key in ["schema", "repository", "run", "key", "issued", "expires"] {
            let mut value = file();
            value.as_object_mut().unwrap().remove(key);
            assert_eq!(
                code(value.to_string().as_bytes(), &listed, &expected()),
                Err(Refused::Invalid),
                "{key}"
            );
        }
        assert_eq!(code(b"[]", &listed, &expected()), Err(Refused::Invalid));
    }
}
