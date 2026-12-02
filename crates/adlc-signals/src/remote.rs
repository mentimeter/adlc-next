//! Remote decisions (contract §7.2, "Remote decisions"). A person signs a decision file
//! with an owner key on another machine: an approval of one exact plan, a stop or an
//! archive of one run. Runs and the gate share these checks.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

/// The schema of a decision file.
pub const DECISION_SCHEMA: &str = "adlc.remote/1";

/// The schema of the `remote-decision` evidence of a plan approval.
pub const RECORD_SCHEMA: &str = "adlc.remote-record/1";

/// The most bytes of a decision file or of its signature.
pub const MAX_BYTES: usize = 16 * 1024;

/// The longest time that a decision holds: seven days.
pub const MAX_LIFETIME_SECONDS: u64 = 7 * 24 * 60 * 60;

/// The most unseen decision refs that one call checks.
pub const MAX_UNSEEN: usize = 32;

/// What a decision asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Approve,
    Stop,
    Archive,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Stop => "stop",
            Self::Archive => "archive",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Approve, Self::Stop, Self::Archive]
            .into_iter()
            .find(|action| action.as_str() == text)
    }
}

/// A parsed decision file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// `<owner>/<repo>`, compared without case.
    pub repository: String,
    /// The run id, a ticket id.
    pub run: String,
    pub action: Action,
    /// `approval-<12 hex>` for an approval; `stop` or `archive` otherwise.
    pub question: String,
    /// The approved plan digest (`Covered::hash`), for an approval only.
    pub plan: Option<String>,
    /// The approved checks digest, for an approval only.
    pub checks: Option<String>,
    /// 32 lowercase hex digits.
    pub nonce: String,
    /// UTC times `YYYY-MM-DDTHH:MM:SSZ`. The decision holds from `issued` until before
    /// `expires`.
    pub issued: String,
    pub expires: String,
}

/// The `remote-decision` evidence entry: the decision file and its signature, as text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub schema: String,
    pub id: String,
    pub decision: String,
    pub signature: String,
}

/// Why a decision does not hold. The short names are the codes of the
/// `remote-decision.*` vectors and of the run log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The file is not a valid decision.
    Invalid,
    /// The signature does not verify with a listed key, for the remote namespace.
    Key,
    /// The decision names another repository, or the repository is unknown.
    Repository,
    /// The decision names another run.
    Run,
    /// The decision asks for another action than the one that is possible.
    Action,
    /// The question is not the open question.
    Question,
    /// The plan changed after the decision was signed.
    Plan,
    /// The checks changed after the decision was signed.
    Checks,
    /// The decision expired.
    Expired,
    /// The decision is not valid yet.
    NotYet,
    /// The decision was already seen.
    Used,
}

impl Refused {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Invalid => "remote-invalid",
            Self::Key => "remote-key",
            Self::Repository => "remote-repository",
            Self::Run => "remote-run",
            Self::Action => "remote-action",
            Self::Question => "remote-question",
            Self::Plan => "remote-plan",
            Self::Checks => "remote-checks",
            Self::Expired => "remote-expired",
            Self::NotYet => "remote-not-yet",
            Self::Used => "remote-used",
        }
    }
}

/// The id of a decision: `remote-` and the first 12 hex digits of the file's SHA-256.
pub fn id(bytes: &[u8]) -> String {
    let digest = adlc_evidence::sha256(bytes);
    let hex = digest.strip_prefix("sha256:").unwrap_or(&digest);
    format!("remote-{}", &hex[..12])
}

/// The question id of the plan approval that `plan` names.
pub fn approval_question(plan: &str) -> Option<String> {
    sha256_digest(plan).then(|| format!("approval-{}", &plan[7..19]))
}

fn sha256_digest(text: &str) -> bool {
    text.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn ticket_id(text: &str) -> bool {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    text.strip_prefix("T-").is_some_and(|body| {
        body.len() == 26
            && body.bytes().all(|b| ALPHABET.contains(&b))
            && body.as_bytes()[0] <= b'7'
    })
}

fn nonce(text: &str) -> bool {
    text.len() == 32
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Unix seconds of a UTC time `YYYY-MM-DDTHH:MM:SSZ`.
pub fn seconds(time: &str) -> Option<u64> {
    if !crate::grants::utc_time(time) {
        return None;
    }
    let number = |range: std::ops::Range<usize>| time[range].parse::<u64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || day == 0
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let lengths = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if day > lengths[month as usize - 1] {
        return None;
    }
    let days_before_year: u64 = (1970..year)
        .map(|y| {
            if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) {
                366
            } else {
                365
            }
        })
        .sum();
    let days_before_month: u64 = lengths[..month as usize - 1].iter().sum();
    let days = days_before_year + days_before_month + day - 1;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

fn invalid(what: &str) -> String {
    format!(
        "The decision file's {what}. Sign a new decision with adlc-next approve, stop or archive and --remote."
    )
}

impl Decision {
    /// Reads a decision file. The file is strict JSON with only the known keys.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_BYTES {
            return Err(invalid(&format!("size is more than {MAX_BYTES} bytes")));
        }
        let value: Value =
            serde_json::from_slice(bytes).map_err(|_| invalid("content is not JSON"))?;
        let fields = value
            .as_object()
            .ok_or_else(|| invalid("content is not one JSON object"))?;
        for key in fields.keys() {
            if !matches!(
                key.as_str(),
                "schema"
                    | "repository"
                    | "run"
                    | "action"
                    | "question"
                    | "plan"
                    | "checks"
                    | "nonce"
                    | "issued"
                    | "expires"
            ) {
                return Err(invalid(&format!("key {key} is unknown")));
            }
        }
        if value["schema"] != DECISION_SCHEMA {
            return Err(invalid(&format!("schema is not {DECISION_SCHEMA}")));
        }
        let text = |key: &str| value[key].as_str();
        let repository = text("repository")
            .filter(|text| repository(text))
            .ok_or_else(|| invalid("repository is not <owner>/<repo>"))?;
        let run = text("run")
            .filter(|text| ticket_id(text))
            .ok_or_else(|| invalid("run is not a run id"))?;
        let action = text("action")
            .and_then(Action::parse)
            .ok_or_else(|| invalid("action is not approve, stop or archive"))?;
        let question = text("question").ok_or_else(|| invalid("question is missing"))?;
        let digest = |key: &str| match value.get(key) {
            None => Ok(None),
            Some(digest) => digest
                .as_str()
                .filter(|digest| sha256_digest(digest))
                .map(|digest| Some(digest.to_string()))
                .ok_or_else(|| {
                    invalid(&format!("{key} is not sha256: and 64 lowercase hex digits"))
                }),
        };
        let plan = digest("plan")?;
        let checks = digest("checks")?;
        match action {
            Action::Approve => {
                let (Some(plan), Some(_)) = (&plan, &checks) else {
                    return Err(invalid("approval does not name both plan and checks"));
                };
                if approval_question(plan).as_deref() != Some(question) {
                    return Err(invalid("question is not the approval question of its plan"));
                }
            }
            Action::Stop | Action::Archive => {
                if plan.is_some() || checks.is_some() {
                    return Err(invalid("stop or archive names a plan or checks"));
                }
                if question != action.as_str() {
                    return Err(invalid("question is not the action"));
                }
            }
        }
        let nonce_text = text("nonce")
            .filter(|text| nonce(text))
            .ok_or_else(|| invalid("nonce is not 32 lowercase hex digits"))?;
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
            action,
            question: question.into(),
            plan,
            checks,
            nonce: nonce_text.into(),
            issued: issued.into(),
            expires: expires.into(),
        })
    }

    /// The canonical file bytes: compact JSON in the field order of the contract, then
    /// one newline.
    pub fn to_bytes(&self) -> Vec<u8> {
        let quote = |text: &str| Value::from(text).to_string();
        let mut fields = vec![
            ("schema", quote(DECISION_SCHEMA)),
            ("repository", quote(&self.repository)),
            ("run", quote(&self.run)),
            ("action", quote(self.action.as_str())),
            ("question", quote(&self.question)),
        ];
        if let (Some(plan), Some(checks)) = (&self.plan, &self.checks) {
            fields.push(("plan", quote(plan)));
            fields.push(("checks", quote(checks)));
        }
        fields.push(("nonce", quote(&self.nonce)));
        fields.push(("issued", quote(&self.issued)));
        fields.push(("expires", quote(&self.expires)));
        let body: Vec<String> = fields
            .iter()
            .map(|(key, value)| format!("\"{key}\":{value}"))
            .collect();
        format!("{{{}}}\n", body.join(",")).into_bytes()
    }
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

/// What a decision must match. A field that is `None` is not compared.
pub struct Expected<'a> {
    /// `<owner>/<repo>` of the run or of the pull request. `None` when unknown: no
    /// decision then holds.
    pub repository: Option<&'a str>,
    pub run: &'a str,
    pub action: Action,
    /// The open question, for an approval.
    pub question: Option<&'a str>,
    /// The current plan and checks digests, for an approval.
    pub plan: Option<&'a str>,
    pub checks: Option<&'a str>,
    /// The time of the check, `YYYY-MM-DDTHH:MM:SSZ`.
    pub at: &'a str,
}

impl Decision {
    /// Checks the decision against `expected`. The signature is checked apart, by [`check`].
    pub fn binds(&self, expected: &Expected<'_>) -> Result<(), (Refused, String)> {
        let Some(repository) = expected.repository else {
            return Err((
                Refused::Repository,
                "The repository of this run is unknown, so no remote decision holds. Set origin to the GitHub repository.".into(),
            ));
        };
        if !self.repository.eq_ignore_ascii_case(repository) {
            return Err((
                Refused::Repository,
                format!(
                    "The decision is for {}, not for {repository}. Sign a decision for this repository.",
                    self.repository
                ),
            ));
        }
        if self.run != expected.run {
            return Err((
                Refused::Run,
                format!(
                    "The decision is for run {}, not for {}. Sign a decision for this run.",
                    self.run, expected.run
                ),
            ));
        }
        if self.action != expected.action {
            return Err((
                Refused::Action,
                format!(
                    "The decision asks to {}, which this run cannot do now. Sign a decision for what the run waits for.",
                    self.action.as_str()
                ),
            ));
        }
        if let Some(question) = expected.question
            && self.question != question
        {
            return Err((
                Refused::Question,
                format!(
                    "The decision answers {}, but the open question is {question}. Sign a decision for the current plan.",
                    self.question
                ),
            ));
        }
        if let Some(plan) = expected.plan
            && self.plan.as_deref() != Some(plan)
        {
            return Err((
                Refused::Plan,
                "The plan changed after the decision was signed. Read the current plan and sign a new approval.".into(),
            ));
        }
        if let Some(checks) = expected.checks
            && self.checks.as_deref() != Some(checks)
        {
            return Err((
                Refused::Checks,
                "The Appendix checks changed after the decision was signed. Read the current plan and sign a new approval.".into(),
            ));
        }
        if !crate::grants::utc_time(expected.at) || expected.at < self.issued.as_str() {
            return Err((
                Refused::NotYet,
                format!(
                    "The decision holds from {}. Check the clock of the machine that signed it, then sign again.",
                    self.issued
                ),
            ));
        }
        if self.expires.as_str() <= expected.at {
            return Err((
                Refused::Expired,
                format!(
                    "The decision expired at {}. Sign a new decision.",
                    self.expires
                ),
            ));
        }
        Ok(())
    }
}

/// Checks a decision file and its signature by a key in `keys`, then binds it to
/// `expected`. Returns the decision when it holds.
pub fn check(
    top: &Path,
    keys: &[String],
    decision: &[u8],
    signature: &[u8],
    expected: &Expected<'_>,
) -> Result<Decision, (Refused, String)> {
    let parsed = Decision::parse(decision).map_err(|reason| (Refused::Invalid, reason))?;
    if signature.len() > MAX_BYTES {
        return Err((
            Refused::Invalid,
            invalid(&format!("signature is more than {MAX_BYTES} bytes")),
        ));
    }
    adlc_evidence::verify_remote_signature(top, keys, decision, signature)
        .map_err(|error| (Refused::Key, format!("{} {}", error.message, error.next)))?;
    parsed.binds(expected)?;
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const RUN: &str = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";

    fn plan() -> String {
        format!("sha256:{}", "a".repeat(64))
    }

    fn approval() -> Value {
        json!({"schema":DECISION_SCHEMA,"repository":"acme/app","run":RUN,"action":"approve",
            "question":"approval-aaaaaaaaaaaa","plan":plan(),"checks":format!("sha256:{}", "b".repeat(64)),
            "nonce":"0123456789abcdef0123456789abcdef","issued":"2026-12-01T00:00:00Z","expires":"2026-12-02T00:00:00Z"})
    }

    #[test]
    fn a_valid_approval_parses_and_round_trips() {
        let bytes = approval().to_string();
        let decision = Decision::parse(bytes.as_bytes()).unwrap();
        assert_eq!(decision.action, Action::Approve);
        assert_eq!(Decision::parse(&decision.to_bytes()).unwrap(), decision);
        assert!(id(&decision.to_bytes()).starts_with("remote-"));
    }

    #[test]
    fn invalid_decisions_are_refused() {
        for (key, value) in [
            ("schema", json!("adlc.remote/2")),
            ("repository", json!("acme")),
            ("run", json!("T-1")),
            ("action", json!("merge")),
            ("question", json!("approval-bbbbbbbbbbbb")),
            ("plan", json!("sha256:AA")),
            ("nonce", json!("short")),
            ("issued", json!("2026-12-01")),
            ("expires", json!("2026-12-09T00:00:01Z")),
            ("expires", json!("2026-11-30T00:00:00Z")),
            ("extra", json!(true)),
        ] {
            let mut decision = approval();
            decision[key] = value;
            assert!(
                Decision::parse(decision.to_string().as_bytes()).is_err(),
                "{key}"
            );
        }
        let mut stop = approval();
        stop["action"] = json!("stop");
        assert!(Decision::parse(stop.to_string().as_bytes()).is_err());
        stop["question"] = json!("stop");
        assert!(Decision::parse(stop.to_string().as_bytes()).is_err());
        stop.as_object_mut().unwrap().remove("plan");
        stop.as_object_mut().unwrap().remove("checks");
        assert!(Decision::parse(stop.to_string().as_bytes()).is_ok());
    }

    #[test]
    fn seconds_follow_the_calendar() {
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(seconds("2000-03-01T00:00:00Z"), Some(951_868_800));
        assert_eq!(seconds("2026-02-29T00:00:00Z"), None);
        assert_eq!(seconds("2026-13-01T00:00:00Z"), None);
    }
}
