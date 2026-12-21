//! Run grants (contract §12, "Run grants"). A person signs a grant file with a grant key.
//! In a run that holds a valid grant, a human gate whose value is `grant` and that the
//! grant's scope names is settled without a person. Runs and the gate share these checks.
use crate::gates::{Effective, INSTRUCTION_APPROVAL, POLICY_CHANGE, gate_names};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

/// The schema of a grant file.
pub const GRANT_SCHEMA: &str = "adlc.grant/1";

/// The schema of the `run-grant` evidence of a closing statement.
pub const RUN_GRANT_SCHEMA: &str = "adlc.run-grant/1";

/// The most seconds from the issue time of a terminal grant to its expiry: 30 days.
pub const TERMINAL_MAX_SECONDS: u64 = 30 * 24 * 60 * 60;

/// The most bytes of a grant file or of its signature.
pub const MAX_BYTES: usize = 16 * 1024;

/// A parsed grant file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    /// `<owner>/<repo>`, compared without case.
    pub repository: String,
    /// The human gates that the grant opens.
    pub scope: Vec<String>,
    /// The end of the grant: a UTC time `YYYY-MM-DDTHH:MM:SSZ`.
    pub expires: String,
    /// The signed issue time, in the same form. The grant holds from it. `None` in a
    /// grant from before grants carried an issue time.
    pub issued: Option<String>,
    /// `sha256:<hex>` of the request text, when the grant is for one request.
    pub request: Option<String>,
    /// The personal level of a standing grant. It raises the gates whose preset at this
    /// level is above the base value, to `grant` at most (contract §12).
    pub personal_level: Option<crate::gates::Level>,
}

/// The `run-grant` evidence entry: the grant file and its signature, as text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunGrant {
    pub schema: String,
    pub id: String,
    pub grant: String,
    /// The SSH signature of a launch grant. Empty for a terminal grant.
    pub signature: String,
    /// The raw commit of a terminal grant, which a person's git signing key signed.
    /// Omitted for a launch grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

/// The id of a grant: `grant-` and the first 12 hex digits of the file's SHA-256.
pub fn id(bytes: &[u8]) -> String {
    let digest = adlc_evidence::sha256(bytes);
    let hex = digest.strip_prefix("sha256:").unwrap_or(&digest);
    format!("grant-{}", &hex[..12])
}

/// The request digest that a grant for one request names.
pub fn request_digest(text: &str) -> String {
    adlc_evidence::sha256(text.as_bytes())
}

/// Whether `time` has the form `YYYY-MM-DDTHH:MM:SSZ`. Such times compare as text. The
/// shape alone does not make a real time; [`crate::remote::seconds`] also checks the
/// calendar.
pub fn utc_time(time: &str) -> bool {
    let shape = b"0000-00-00T00:00:00Z";
    time.len() == shape.len()
        && time.bytes().zip(shape).all(|(t, s)| match s {
            b'0' => t.is_ascii_digit(),
            _ => t == *s,
        })
}

fn repository(text: &str) -> bool {
    let part = |part: &str| {
        !part.is_empty()
            && part.len() <= 100
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    text.split_once('/')
        .is_some_and(|(owner, name)| part(owner) && part(name))
}

fn fix(key: &str, expected: &str) -> String {
    format!("The grant file's {key} must be {expected}. Fix the grant file and sign it again.")
}

impl Grant {
    /// Reads a grant file. The file is strict JSON with only the known keys.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_BYTES {
            return Err(format!(
                "The grant file is larger than {MAX_BYTES} bytes. Write a smaller grant file and sign it again."
            ));
        }
        let value: Value = serde_json::from_slice(bytes).map_err(|_| {
            "The grant file is not JSON. Write it as one JSON object and sign it again.".to_string()
        })?;
        let fields = value.as_object().ok_or_else(|| {
            "The grant file must hold one JSON object. Fix it and sign it again.".to_string()
        })?;
        for key in fields.keys() {
            if !matches!(
                key.as_str(),
                "schema"
                    | "repository"
                    | "scope"
                    | "issued"
                    | "expires"
                    | "request"
                    | "personalLevel"
            ) {
                return Err(format!(
                    "The grant file has the unknown key {key}. Remove it; use only schema, repository, scope, issued, expires, request and personalLevel. Then sign it again."
                ));
            }
        }
        if value["schema"] != GRANT_SCHEMA {
            return Err(fix("schema", &format!("\"{GRANT_SCHEMA}\"")));
        }
        let repository_text = value["repository"]
            .as_str()
            .filter(|text| repository(text))
            .ok_or_else(|| fix("repository", "\"<owner>/<repo>\""))?;
        let names = gate_names();
        let list = value["scope"]
            .as_array()
            .filter(|list| !list.is_empty())
            .ok_or_else(|| fix("scope", "a nonempty list of human gate names"))?;
        let mut scope: Vec<String> = Vec::new();
        for item in list {
            let gate = item
                .as_str()
                .filter(|gate| {
                    (names.iter().any(|name| name == gate)
                        || crate::gates::OBSOLETE_GATES.contains(gate))
                        && ![POLICY_CHANGE, INSTRUCTION_APPROVAL].contains(gate)
                })
                .ok_or_else(|| {
                    fix(
                        "scope",
                        "a list of distinct human gate names other than policyChange and planApproval.instruction-change",
                    )
                })?;
            if scope.iter().any(|known| known == gate) {
                return Err(fix(
                    "scope",
                    "a list of distinct human gate names other than policyChange and planApproval.instruction-change",
                ));
            }
            scope.push(gate.into());
        }
        // A time must be a real calendar time, so month 99 or hour 99 never parses.
        let time = |key: &str| {
            value[key]
                .as_str()
                .filter(|time| crate::remote::seconds(time).is_some())
                .ok_or_else(|| fix(key, "a UTC time such as 2026-12-02T18:00:00Z"))
        };
        let expires = time("expires")?;
        let issued = match value.get("issued") {
            None => None,
            Some(_) => Some(time("issued")?),
        };
        if issued.is_some_and(|issued| expires <= issued) {
            return Err(fix("expires", "a UTC time after issued"));
        }
        let request = match value.get("request") {
            None => None,
            Some(digest) => Some(
                digest
                    .as_str()
                    .filter(|digest| {
                        digest.strip_prefix("sha256:").is_some_and(|hex| {
                            hex.len() == 64
                                && hex
                                    .bytes()
                                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                        })
                    })
                    .ok_or_else(|| fix("request", "\"sha256:\" and 64 lowercase hex digits"))?
                    .to_string(),
            ),
        };
        let personal_level = match value.get("personalLevel") {
            None => None,
            Some(level) => Some(
                level
                    .as_str()
                    .and_then(crate::gates::Level::parse)
                    .ok_or_else(|| fix("personalLevel", "strict, standard or autonomous"))?,
            ),
        };
        Ok(Self {
            repository: repository_text.into(),
            scope,
            expires: expires.into(),
            issued: issued.map(str::to_owned),
            request,
            personal_level,
        })
    }

    /// Whether the grant's scope names `gate`.
    pub fn covers(&self, gate: &str) -> bool {
        self.scope.iter().any(|known| known == gate)
    }
}

/// What a grant must match.
pub struct Binding<'a> {
    /// The repository of the run or of the pull request, `<owner>/<repo>`. `None` when
    /// it is unknown; a grant then never applies.
    pub repository: Option<&'a str>,
    /// The request text of the run.
    pub request: &'a str,
    /// The time to check the issue time and the expiry against, `YYYY-MM-DDTHH:MM:SSZ`.
    pub at: &'a str,
    /// Whether the grant is a terminal grant. A terminal grant lasts at most
    /// [`TERMINAL_MAX_SECONDS`].
    pub terminal: bool,
}

/// Why a grant does not bind to a run, apart from its signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unbound {
    /// The grant names another request.
    Request,
    /// The grant expired at or before the time of the check.
    Expired,
    /// The grant's issue time is after the time of the check.
    NotYet,
    /// A terminal grant lasts longer than a terminal grant may.
    Lifetime,
    /// The repository of the change is unknown.
    UnknownRepository,
    /// The grant names another repository.
    Repository,
}

impl Unbound {
    /// The short name that the `grants.*` vectors use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Request => "grant-request",
            Self::Expired => "grant-expired",
            Self::NotYet => "grant-not-yet",
            Self::Lifetime => "grant-lifetime",
            Self::UnknownRepository => "grant-unknown-repository",
            Self::Repository => "grant-repository",
        }
    }
}

/// The next action when a check does not know the repository. A run reads the
/// repository from `origin`; the gate reads it from `--repo` or
/// `GITHUB_REPOSITORY` and never from `origin`.
pub const NAME_THE_REPOSITORY: &str = "In a run, set origin to the GitHub repository, then start a new run. In the gate, pass --repo owner/name or set GITHUB_REPOSITORY.";

impl Grant {
    /// Checks the length of a terminal grant at the time `at`: at most 30 days from its
    /// issue time. A grant without an issue time is measured from `at`, so a far expiry
    /// never holds.
    pub fn terminal_length(&self, at: &str) -> Result<(), String> {
        let from = self.issued.as_deref().unwrap_or(at);
        let length = crate::remote::seconds(&self.expires)
            .zip(crate::remote::seconds(from))
            .map(|(to, from)| to.saturating_sub(from));
        if length.is_none_or(|length| length > TERMINAL_MAX_SECONDS) {
            return Err(format!(
                "The terminal grant ends at {}, more than 30 days after {from}. Sign a new grant of at most 30 days on the core's page in an OpenCode chat (confirm kind grant), or with adlc-next grant in a terminal.",
                self.expires
            ));
        }
        Ok(())
    }

    /// Checks the request, the issue time, the expiry, the length of a terminal grant
    /// and the repository against `binding`. The signature is checked apart, by [`check`].
    pub fn binds(&self, binding: &Binding<'_>) -> Result<(), (Unbound, String)> {
        if let Some(digest) = &self.request
            && *digest != request_digest(binding.request)
        {
            return Err((
                Unbound::Request,
                "The grant is for another request. Use a grant for this request, or one without request."
                    .into(),
            ));
        }
        let at = crate::remote::seconds(binding.at);
        if at.is_none() || self.expires.as_str() <= binding.at {
            return Err((
                Unbound::Expired,
                format!(
                    "The grant expired at {}. Ask the person who holds the grant key for a new grant.",
                    self.expires
                ),
            ));
        }
        if let Some(issued) = &self.issued
            && binding.at < issued.as_str()
        {
            return Err((
                Unbound::NotYet,
                format!(
                    "The grant holds from {issued}. Check the clock of the machine that signed it, then sign a new grant."
                ),
            ));
        }
        if binding.terminal {
            self.terminal_length(binding.at)
                .map_err(|reason| (Unbound::Lifetime, reason))?;
        }
        let Some(repository) = binding.repository else {
            return Err((
                Unbound::UnknownRepository,
                format!(
                    "The repository of this change is unknown, so no grant can apply. {NAME_THE_REPOSITORY}"
                ),
            ));
        };
        if !self.repository.eq_ignore_ascii_case(repository) {
            return Err((
                Unbound::Repository,
                format!(
                    "The grant is for {}, not for {repository}. Use a grant for this repository.",
                    self.repository
                ),
            ));
        }
        Ok(())
    }
}

/// Checks a grant file and its signature against the base policy and `binding`. Returns
/// the grant when it holds; otherwise the reason, which ends with the next action.
pub fn check(
    top: &Path,
    table: &Effective,
    grant: &[u8],
    signature: &[u8],
    binding: &Binding<'_>,
) -> Result<Grant, String> {
    let parsed = Grant::parse(grant)?;
    if signature.len() > MAX_BYTES {
        return Err(format!(
            "The grant signature is larger than {MAX_BYTES} bytes. Sign the grant file again with ssh-keygen -Y sign."
        ));
    }
    adlc_evidence::verify_grant_signature(top, &table.grant_key_values, grant, signature)
        .map_err(|error| format!("{} {}", error.message, error.next))?;
    parsed.binds(binding).map_err(|(_, reason)| reason)?;
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(value: Value) -> Result<Grant, String> {
        Grant::parse(value.to_string().as_bytes())
    }

    fn valid() -> Value {
        json!({"schema":GRANT_SCHEMA,"repository":"acme/app","scope":["planApproval.sensitive-code"],"expires":"2026-12-02T18:00:00Z"})
    }

    #[test]
    fn an_unknown_repository_names_where_each_reader_takes_it_from() {
        let grant = parse(valid()).unwrap();
        let (code, reason) = grant
            .binds(&Binding {
                repository: None,
                request: "x",
                at: "2026-12-01T00:00:00Z",
                terminal: false,
            })
            .unwrap_err();
        assert_eq!(code, Unbound::UnknownRepository);
        for needle in ["set origin", "--repo", "GITHUB_REPOSITORY"] {
            assert!(reason.contains(needle), "{reason}");
        }
    }

    #[test]
    fn a_valid_grant_parses() {
        let grant = parse(valid()).unwrap();
        assert_eq!(grant.repository, "acme/app");
        assert!(grant.covers("planApproval.sensitive-code"));
        assert!(!grant.covers("questions"));
        assert_eq!(grant.request, None);
    }

    #[test]
    fn invalid_grants_name_the_key_to_fix() {
        for (key, value, needle) in [
            ("schema", json!("adlc.grant/2"), "schema"),
            ("repository", json!("acme"), "repository"),
            ("scope", json!([]), "scope"),
            ("scope", json!(["policyChange"]), "scope"),
            ("scope", json!(["unknown"]), "scope"),
            ("scope", json!(["questions", "questions"]), "scope"),
            ("expires", json!("2026-12-02"), "expires"),
            ("expires", json!("2026-99-02T18:00:00Z"), "expires"),
            ("expires", json!("2026-12-02T99:00:00Z"), "expires"),
            ("expires", json!("2026-02-30T18:00:00Z"), "expires"),
            ("issued", json!("2026-12-01"), "issued"),
            ("issued", json!("2026-13-01T00:00:00Z"), "issued"),
            ("issued", json!("2026-12-02T18:00:00Z"), "expires"),
            ("issued", json!("2026-12-03T00:00:00Z"), "expires"),
            ("request", json!("sha256:ABC"), "request"),
            ("extra", json!(true), "unknown key extra"),
        ] {
            let mut grant = valid();
            grant[key] = value;
            let error = parse(grant).unwrap_err();
            assert!(error.contains(needle), "{key}: {error}");
        }
    }

    fn binding(at: &str, terminal: bool) -> Binding<'_> {
        Binding {
            repository: Some("acme/app"),
            request: "Synthetic change",
            at,
            terminal,
        }
    }

    fn unbound(grant: &Value, at: &str, terminal: bool) -> Option<Unbound> {
        parse(grant.clone())
            .unwrap()
            .binds(&binding(at, terminal))
            .err()
            .map(|(why, _)| why)
    }

    #[test]
    fn a_grant_holds_from_its_issue_time_until_before_its_expiry() {
        let mut grant = valid();
        grant["issued"] = json!("2026-12-01T18:00:00Z");
        assert_eq!(
            parse(grant.clone()).unwrap().issued.as_deref(),
            Some("2026-12-01T18:00:00Z")
        );
        assert_eq!(
            unbound(&grant, "2026-12-01T17:59:59Z", false),
            Some(Unbound::NotYet)
        );
        assert_eq!(unbound(&grant, "2026-12-01T18:00:00Z", false), None);
        assert_eq!(unbound(&grant, "2026-12-02T17:59:59Z", false), None);
        assert_eq!(
            unbound(&grant, "2026-12-02T18:00:00Z", false),
            Some(Unbound::Expired)
        );
        // A time of the check that is no calendar time never binds.
        assert_eq!(
            unbound(&grant, "2026-12-01T99:00:00Z", false),
            Some(Unbound::Expired)
        );
    }

    #[test]
    fn a_terminal_grant_lasts_at_most_30_days_from_its_issue_time() {
        let mut grant = valid();
        grant["issued"] = json!("2026-11-02T18:00:00Z");
        assert_eq!(unbound(&grant, "2026-12-01T00:00:00Z", true), None);
        grant["issued"] = json!("2026-11-02T17:59:59Z");
        assert_eq!(
            unbound(&grant, "2026-12-01T00:00:00Z", true),
            Some(Unbound::Lifetime)
        );
        // The cap is for terminal grants only.
        assert_eq!(unbound(&grant, "2026-12-01T00:00:00Z", false), None);
    }

    #[test]
    fn a_terminal_grant_without_an_issue_time_is_measured_from_the_check() {
        let grant = valid();
        assert_eq!(unbound(&grant, "2026-11-02T18:00:00Z", true), None);
        assert_eq!(
            unbound(&grant, "2026-11-02T17:59:59Z", true),
            Some(Unbound::Lifetime)
        );
        let mut far = valid();
        far["expires"] = json!("2999-01-01T00:00:00Z");
        assert_eq!(
            unbound(&far, "2026-12-01T00:00:00Z", true),
            Some(Unbound::Lifetime)
        );
        assert_eq!(unbound(&far, "2026-12-01T00:00:00Z", false), None);
    }

    #[test]
    fn the_id_is_stable_for_the_same_bytes() {
        let bytes = valid().to_string();
        assert_eq!(id(bytes.as_bytes()), id(bytes.as_bytes()));
        assert!(id(bytes.as_bytes()).starts_with("grant-"));
        assert_eq!(id(bytes.as_bytes()).len(), "grant-".len() + 12);
    }

    #[test]
    fn utc_times_need_the_exact_shape() {
        assert!(utc_time("2026-12-02T18:00:00Z"));
        assert!(!utc_time("2026-12-02T18:00:00+00:00"));
        assert!(!utc_time("2026-12-02 18:00:00Z"));
    }
}
