//! Remote decisions (contract §7.2, "Remote decisions"). A person signs a decision file
//! with an owner key on another machine: an approval of one exact plan, a stop or an
//! archive of one run, a reopen of one certified run for a feedback round, or an answer
//! to one open handover question. Runs and the gate share these checks.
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

/// The most items that one reopen decision names, as for a feedback round.
pub const MAX_ITEMS: usize = 20;

/// The highest feedback round that a reopen decision may open.
pub const MAX_ROUND: u64 = 20;

/// What a decision asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Approve,
    Stop,
    Archive,
    /// Reopen a certified run for a feedback round on picked pull request items.
    Reopen,
    /// Answer one open handover question, at one generation, with `retry` or `stop`.
    Answer,
    /// Install one release binary, named by its SHA-256, as the core of the run's machine.
    UpdateCore,
    /// Delegate the run's signer key for a run without a person's remote plan approval,
    /// such as an express or policy run.
    Delegate,
    /// Countersign the run's closing statement, the tip of its certificate chain, for the
    /// gate (contract §10, "Owner countersignature"). The run never acts on it.
    Countersign,
    /// Accept one re-pin of the run's route variables, named by its digest (contract §8,
    /// "Re-pinning a run's routes"). The gate never acts on it.
    Repin,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Stop => "stop",
            Self::Archive => "archive",
            Self::Reopen => "reopen",
            Self::Answer => "answer",
            Self::UpdateCore => "update-core",
            Self::Delegate => "delegate",
            Self::Countersign => "countersign",
            Self::Repin => "repin",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [
            Self::Approve,
            Self::Stop,
            Self::Archive,
            Self::Reopen,
            Self::Answer,
            Self::UpdateCore,
            Self::Delegate,
            Self::Countersign,
            Self::Repin,
        ]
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
    /// `approval-<12 hex>` for an approval, `reopen-<12 hex>` for a reopen, the handover
    /// question id for an answer; `stop` or `archive` otherwise.
    pub question: String,
    /// The approved plan digest (`Covered::hash`), for an approval only.
    pub plan: Option<String>,
    /// The approved checks digest, for an approval only.
    pub checks: Option<String>,
    /// The gated signals that the approval covers, for an approval only: ids of
    /// [`APPROVAL_RECORDED`](crate::steps::APPROVAL_RECORDED), each once. An approval
    /// without this key covers no gated signal.
    pub signals: Option<Vec<String>>,
    /// The run's signer key that the owner delegates for this run: `ssh-ed25519` and the
    /// key's base64 text. Optional for an approval and required for a delegation, always
    /// with `signer_expires`.
    pub signer: Option<String>,
    /// The UTC time before which a statement signed by `signer` can certify.
    pub signer_expires: Option<String>,
    /// For a reopen, the certified commit that the round starts from. For a countersign,
    /// the commit of the run's closing statement at the tip of its certificate chain.
    pub commit: Option<String>,
    /// For a reopen only, and optional: HEAD of the run's branch, a commit after `commit`.
    /// The round adopts the commits from `commit` to `head` (contract §6, "Commits made after
    /// the certificate"). Without it, a reopen adopts no commit.
    pub head: Option<String>,
    /// The number of the feedback round that the reopen opens, for a reopen only.
    pub round: Option<u64>,
    /// The picked pull request item ids, for a reopen only. At most [`MAX_ITEMS`], each
    /// once.
    pub items: Option<Vec<String>>,
    /// The generation of the open question that an answer is for: 12 lowercase hex
    /// digits that the agent's core drew when it showed the question. For an answer only.
    pub generation: Option<String>,
    /// The number of answers that the run held for the question id when the core
    /// showed it, from 0 to [`MAX_ANSWERS`]. For an answer only.
    pub answers: Option<u64>,
    /// The answer: one of [`ANSWERS`]. For an answer only.
    pub answer: Option<String>,
    /// The release tag to install, such as `v1.2.3`. For an update-core only.
    pub tag: Option<String>,
    /// The Rust target of the machine that installs, one of [`TARGETS`]. For an
    /// update-core only.
    pub target: Option<String>,
    /// The SHA-256 of the executable to install, `sha256:` and 64 lowercase hex digits.
    /// For an update-core only.
    pub binary: Option<String>,
    /// `Some(true)` when the owner allowed a release older than the running core. For an
    /// update-core only; the file never holds `false`.
    pub downgrade: Option<bool>,
    /// The re-pin digest from the run's `route-changed` refusal, `sha256:` and 64 lowercase
    /// hex digits. For a repin only.
    pub routes: Option<String>,
    /// The new proxy addresses that the owner read, `NAME=scheme://host[:port]`, one per changed
    /// proxy variable. For a repin only; the agent's core checks them against its offer.
    pub addresses: Option<Vec<String>>,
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
    /// The approval covers a gated signal that the decision does not list.
    Signals,
    /// The run's certified commit is not the commit that the reopen names.
    Commit,
    /// The run is not at the feedback round that the reopen names.
    Round,
    /// A picked item is not in the pull request's current feedback.
    Item,
    /// The answer is for another generation of the question.
    Generation,
    /// The open question does not offer the answer.
    Answer,
    /// The update-core decision is for another kind of machine.
    Target,
    /// The release's executable does not have the SHA-256 that the update-core names.
    Binary,
    /// The decision expired.
    Expired,
    /// The decision is not valid yet.
    NotYet,
    /// The decision was already seen.
    Used,
    /// The approval delegates a signer key that is not the run's signer key.
    Signer,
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
            Self::Signals => "remote-signals",
            Self::Commit => "remote-commit",
            Self::Round => "remote-round",
            Self::Item => "remote-item",
            Self::Generation => "remote-generation",
            Self::Answer => "remote-answer",
            Self::Target => "remote-target",
            Self::Binary => "remote-binary",
            Self::Expired => "remote-expired",
            Self::NotYet => "remote-not-yet",
            Self::Used => "remote-used",
            Self::Signer => "remote-signer",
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

/// The question id of the reopen of the certified commit `commit`: `reopen-` and the
/// first 12 hex digits of the commit.
pub fn reopen_question(commit: &str) -> Option<String> {
    adlc_evidence::object_id(commit).then(|| format!("reopen-{}", &commit[..12]))
}

/// The question id of the owner's countersignature of the closing statement commit
/// `commit`: `countersign-` and the first 12 hex digits of the commit.
pub fn countersign_question(commit: &str) -> Option<String> {
    adlc_evidence::object_id(commit).then(|| format!("countersign-{}", &commit[..12]))
}

/// The question id of the re-pin with the digest `routes`: `routes-` and digits 8 to 19 of
/// the digest, as the core names it in a `route-changed` refusal.
pub fn repin_question(routes: &str) -> Option<String> {
    sha256_digest(routes).then(|| format!("routes-{}", &routes[7..19]))
}

/// The proxy variables whose address a re-pin may change.
pub const PROXY_VARIABLES: [&str; 4] = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"];

/// Whether `entry` reads as `NAME=scheme://host[:port]` for a proxy variable: printable ASCII
/// of at most 300 characters, with no credentials, path, query or fragment. The agent's core
/// checks the address itself against its offer.
pub fn proxy_address(entry: &str) -> bool {
    let Some((name, value)) = entry.split_once('=') else {
        return false;
    };
    let Some((scheme, rest)) = value.split_once("://") else {
        return false;
    };
    PROXY_VARIABLES.contains(&name)
        && entry.len() <= 300
        && entry.bytes().all(|b| b.is_ascii_graphic())
        && !scheme.is_empty()
        && scheme
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && !rest.is_empty()
        && !rest.contains(['@', '/', '?', '#', '\\'])
}

/// The answers that a remote answer decision may give. The agent's core takes one only
/// when the open question offers it: `accept` only at an ignore-file question.
pub const ANSWERS: [&str; 3] = ["retry", "accept", "stop"];

/// The highest answer count that an answer decision may name.
pub const MAX_ANSWERS: u64 = 1000;

/// The prefix of the question ids that a remote answer decision may answer.
pub const HANDOVER_PREFIX: &str = "handover-";

/// Whether `id` has the shape of a handover question id: `handover-` and 1 to 64
/// lowercase letters, digits and hyphens.
pub fn handover_question(id: &str) -> bool {
    id.strip_prefix(HANDOVER_PREFIX).is_some_and(|step| {
        !step.is_empty()
            && step.len() <= 64
            && step
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    })
}

/// Whether `text` is a question generation: 12 lowercase hex digits.
pub fn generation(text: &str) -> bool {
    text.len() == 12
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The longest time that an update-core decision may hold: one hour.
pub const MAX_UPDATE_LIFETIME_SECONDS: u64 = 60 * 60;

/// The Rust targets of the release downloads. An update-core decision names one.
pub const TARGETS: [&str; 4] = [
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "aarch64-unknown-linux-musl",
    "x86_64-unknown-linux-musl",
];

/// Whether `text` is a release tag: `v`, a digit, then at most 63 more ASCII letters,
/// digits, `.`, `-` or `+`.
pub fn release_tag(text: &str) -> bool {
    text.strip_prefix('v').is_some_and(|rest| {
        rest.starts_with(|c: char| c.is_ascii_digit())
            && rest.len() <= 64
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
    })
}

/// Whether `id` has the shape of a feedback item id: `check-`, `status-`,
/// `review-comment-`, `review-` or `comment-` and 1 to 20 digits, or a run's review finding
/// id, `R` or `S` and 1 to 20 digits that do not start with `0`.
pub fn item_id(id: &str) -> bool {
    let digits = |n: &str| !n.is_empty() && n.len() <= 20 && n.bytes().all(|b| b.is_ascii_digit());
    let pulled = [
        "check-",
        "status-",
        "review-comment-",
        "review-",
        "comment-",
    ]
    .iter()
    .find_map(|prefix| id.strip_prefix(prefix))
    .is_some_and(digits);
    let finding = ["R", "S"]
        .iter()
        .find_map(|prefix| id.strip_prefix(prefix))
        .is_some_and(|n| digits(n) && !n.starts_with('0'));
    pulled || finding
}

/// The key type of a run's signer key.
pub const SIGNER_KEY_TYPE: &str = "ssh-ed25519";

/// Whether `text` is a run's signer key: `ssh-ed25519`, one space and the 68 base64
/// characters of an Ed25519 public key, with no comment.
pub fn signer_key(text: &str) -> bool {
    text.strip_prefix(SIGNER_KEY_TYPE)
        .and_then(|rest| rest.strip_prefix(' '))
        .is_some_and(|data| {
            data.len() == 68
                && data
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
        })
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
        "The decision file's {what}. Sign a new decision with adlc-next approve, stop, archive, reopen, answer, update, delegate, countersign or repin and --remote."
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
                    | "signals"
                    | "signer"
                    | "signerExpires"
                    | "commit"
                    | "head"
                    | "round"
                    | "items"
                    | "generation"
                    | "answers"
                    | "answer"
                    | "tag"
                    | "target"
                    | "binary"
                    | "downgrade"
                    | "routes"
                    | "addresses"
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
        let action = text("action").and_then(Action::parse).ok_or_else(|| {
            invalid(
                "action is not approve, stop, archive, reopen, answer, update-core, delegate, countersign or repin",
            )
        })?;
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
        let binary = digest("binary")?;
        let routes = digest("routes")?;
        if routes.is_some() && action != Action::Repin {
            return Err(invalid("decision that is not a repin names routes"));
        }
        let addresses = match value.get("addresses") {
            None => None,
            Some(list) => {
                let list = list
                    .as_array()
                    .filter(|list| (1..=PROXY_VARIABLES.len()).contains(&list.len()))
                    .ok_or_else(|| invalid("addresses is not a list of 1 to 4 proxy addresses"))?;
                let mut entries: Vec<String> = Vec::with_capacity(list.len());
                for item in list {
                    let entry = item
                        .as_str()
                        .filter(|entry| proxy_address(entry))
                        .ok_or_else(|| {
                            invalid("addresses holds a value that is not NAME=scheme://host:port")
                        })?;
                    let name = entry.split_once('=').map(|(name, _)| name);
                    if entries
                        .iter()
                        .any(|seen| seen.split_once('=').map(|(name, _)| name) == name)
                    {
                        return Err(invalid("addresses names a variable twice"));
                    }
                    entries.push(entry.to_string());
                }
                Some(entries)
            }
        };
        if addresses.is_some() != (action == Action::Repin) {
            return Err(invalid(
                "addresses must come with a repin, and only with a repin",
            ));
        }
        let signals = match value.get("signals") {
            None => None,
            Some(list) => {
                let list = list
                    .as_array()
                    .ok_or_else(|| invalid("signals is not a list of gated signal ids"))?;
                let mut ids: Vec<String> = Vec::with_capacity(list.len());
                for item in list {
                    let id = item.as_str().filter(|id| gated_signal(id)).ok_or_else(|| {
                        invalid("signals holds a value that is not a gated signal id")
                    })?;
                    if ids.iter().any(|seen| seen == id) {
                        return Err(invalid("signals names a signal twice"));
                    }
                    ids.push(id.to_string());
                }
                Some(ids)
            }
        };
        if signals.is_some() && action != Action::Approve {
            return Err(invalid("decision that is not an approval names signals"));
        }
        let signer = match value.get("signer") {
            None => None,
            Some(key) => Some(
                key.as_str()
                    .filter(|key| signer_key(key))
                    .ok_or_else(|| invalid("signer is not ssh-ed25519 and 68 base64 characters"))?
                    .to_string(),
            ),
        };
        let signer_expires = match value.get("signerExpires") {
            None => None,
            Some(time) => Some(
                time.as_str()
                    .filter(|time| seconds(time).is_some())
                    .ok_or_else(|| {
                        invalid("signerExpires is not a UTC time such as 2026-12-02T18:00:00Z")
                    })?
                    .to_string(),
            ),
        };
        if signer.is_some() != signer_expires.is_some() {
            return Err(invalid("signer and signerExpires do not come together"));
        }
        if signer.is_some() && !matches!(action, Action::Approve | Action::Delegate) {
            return Err(invalid(
                "decision that is not an approval or a delegation names a signer",
            ));
        }
        let tag = match value.get("tag") {
            None => None,
            Some(tag) => Some(
                tag.as_str()
                    .filter(|tag| release_tag(tag))
                    .ok_or_else(|| invalid("tag is not a release tag such as v1.2.3"))?
                    .to_string(),
            ),
        };
        let target = match value.get("target") {
            None => None,
            Some(target) => Some(
                target
                    .as_str()
                    .filter(|target| TARGETS.contains(target))
                    .ok_or_else(|| invalid("target is not a release target"))?
                    .to_string(),
            ),
        };
        let commit = match value.get("commit") {
            None => None,
            Some(commit) => Some(
                commit
                    .as_str()
                    .filter(|commit| adlc_evidence::object_id(commit))
                    .ok_or_else(|| invalid("commit is not 40 or 64 lowercase hex digits"))?
                    .to_string(),
            ),
        };
        let head = match value.get("head") {
            None => None,
            Some(head) => Some(
                head.as_str()
                    .filter(|head| adlc_evidence::object_id(head))
                    .ok_or_else(|| invalid("head is not 40 or 64 lowercase hex digits"))?
                    .to_string(),
            ),
        };
        if head.is_some() && action != Action::Reopen {
            return Err(invalid("decision that is not a reopen names head"));
        }
        if head.is_some() && head == commit {
            return Err(invalid("head is the certified commit"));
        }
        let round = match value.get("round") {
            None => None,
            Some(round) => Some(
                round
                    .as_u64()
                    .filter(|round| (1..=MAX_ROUND).contains(round))
                    .ok_or_else(|| {
                        invalid(&format!(
                            "round is not a whole number from 1 to {MAX_ROUND}"
                        ))
                    })?,
            ),
        };
        let items = match value.get("items") {
            None => None,
            Some(items) => {
                let list = items
                    .as_array()
                    .filter(|list| (1..=MAX_ITEMS).contains(&list.len()))
                    .ok_or_else(|| {
                        invalid(&format!("items is not a list of 1 to {MAX_ITEMS} item ids"))
                    })?;
                let mut ids: Vec<String> = Vec::with_capacity(list.len());
                for item in list {
                    let id = item
                        .as_str()
                        .filter(|id| item_id(id))
                        .ok_or_else(|| invalid("items holds a value that is not an item id"))?;
                    if ids.iter().any(|seen| seen == id) {
                        return Err(invalid("items names an item twice"));
                    }
                    ids.push(id.to_string());
                }
                Some(ids)
            }
        };
        let generation = match value.get("generation") {
            None => None,
            Some(text) => Some(
                text.as_str()
                    .filter(|text| generation(text))
                    .ok_or_else(|| invalid("generation is not 12 lowercase hex digits"))?
                    .to_string(),
            ),
        };
        let answers = match value.get("answers") {
            None => None,
            Some(count) => Some(
                count
                    .as_u64()
                    .filter(|count| *count <= MAX_ANSWERS)
                    .ok_or_else(|| {
                        invalid(&format!(
                            "answers is not a whole number from 0 to {MAX_ANSWERS}"
                        ))
                    })?,
            ),
        };
        let answer = match value.get("answer") {
            None => None,
            Some(text) => Some(
                text.as_str()
                    .filter(|text| ANSWERS.contains(text))
                    .ok_or_else(|| invalid("answer is not retry, accept or stop"))?
                    .to_string(),
            ),
        };
        let reopen_fields = commit.is_some() || round.is_some() || items.is_some();
        let answer_fields = generation.is_some() || answers.is_some() || answer.is_some();
        let downgrade = match value.get("downgrade") {
            None => None,
            Some(Value::Bool(true)) => Some(true),
            Some(_) => return Err(invalid("downgrade is not true")),
        };
        let update_fields =
            tag.is_some() || target.is_some() || binary.is_some() || downgrade.is_some();
        if update_fields && action != Action::UpdateCore {
            return Err(invalid(
                "decision that is not an update-core names a tag, target, binary or downgrade",
            ));
        }
        if answer_fields && action != Action::Answer {
            return Err(invalid(
                "decision that is not an answer names a generation, answers or an answer",
            ));
        }
        match action {
            Action::Answer => {
                if plan.is_some() || checks.is_some() || reopen_fields {
                    return Err(invalid(
                        "answer names a plan, checks, commit, round or items",
                    ));
                }
                if generation.is_none() || answers.is_none() || answer.is_none() {
                    return Err(invalid(
                        "answer does not name generation, answers and answer",
                    ));
                }
                if !handover_question(question) {
                    return Err(invalid("question is not a handover question id"));
                }
            }
            Action::Approve => {
                if reopen_fields {
                    return Err(invalid("approval names a commit, round or items"));
                }
                let (Some(plan), Some(_)) = (&plan, &checks) else {
                    return Err(invalid("approval does not name both plan and checks"));
                };
                if approval_question(plan).as_deref() != Some(question) {
                    return Err(invalid("question is not the approval question of its plan"));
                }
            }
            Action::Reopen => {
                if plan.is_some() || checks.is_some() {
                    return Err(invalid("reopen names a plan or checks"));
                }
                let (Some(commit), Some(_), Some(_)) = (&commit, &round, &items) else {
                    return Err(invalid("reopen does not name commit, round and items"));
                };
                if reopen_question(commit).as_deref() != Some(question) {
                    return Err(invalid("question is not the reopen question of its commit"));
                }
            }
            Action::UpdateCore => {
                if plan.is_some() || checks.is_some() || reopen_fields {
                    return Err(invalid(
                        "update-core names a plan, checks, commit, round or items",
                    ));
                }
                if tag.is_none() || target.is_none() || binary.is_none() {
                    return Err(invalid("update-core does not name tag, target and binary"));
                }
                if question != action.as_str() {
                    return Err(invalid("question is not the action"));
                }
            }
            Action::Countersign => {
                if plan.is_some() || checks.is_some() || round.is_some() || items.is_some() {
                    return Err(invalid("countersign names a plan, checks, round or items"));
                }
                let Some(commit) = &commit else {
                    return Err(invalid("countersign does not name commit"));
                };
                if countersign_question(commit).as_deref() != Some(question) {
                    return Err(invalid(
                        "question is not the countersign question of its commit",
                    ));
                }
            }
            Action::Delegate => {
                if plan.is_some() || checks.is_some() || reopen_fields {
                    return Err(invalid(
                        "delegation names a plan, checks, commit, round or items",
                    ));
                }
                if signer.is_none() {
                    return Err(invalid("delegation does not name signer and signerExpires"));
                }
                if question != action.as_str() {
                    return Err(invalid("question is not the action"));
                }
            }
            Action::Repin => {
                if plan.is_some() || checks.is_some() || reopen_fields {
                    return Err(invalid(
                        "repin names a plan, checks, commit, round or items",
                    ));
                }
                let Some(routes) = &routes else {
                    return Err(invalid("repin does not name routes"));
                };
                if repin_question(routes).as_deref() != Some(question) {
                    return Err(invalid("question is not the re-pin question of its routes"));
                }
            }
            Action::Stop | Action::Archive => {
                if plan.is_some() || checks.is_some() || reopen_fields {
                    return Err(invalid(
                        "stop or archive names a plan, checks, commit, round or items",
                    ));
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
        if let Some(until) = signer_expires.as_deref().and_then(seconds)
            && (until <= from || until - from > MAX_LIFETIME_SECONDS)
        {
            return Err(invalid(
                "signerExpires is not after its issue time and within seven days",
            ));
        }
        if action == Action::UpdateCore && to - from > MAX_UPDATE_LIFETIME_SECONDS {
            return Err(invalid(
                "update-core expiry is more than one hour after its issue time",
            ));
        }
        Ok(Self {
            repository: repository.into(),
            run: run.into(),
            action,
            question: question.into(),
            plan,
            checks,
            signals,
            signer,
            signer_expires,
            commit,
            head,
            round,
            items,
            generation,
            answers,
            answer,
            tag,
            target,
            binary,
            downgrade,
            routes,
            addresses,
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
            if let Some(signals) = &self.signals {
                fields.push(("signals", Value::from(signals.clone()).to_string()));
            }
        }
        if let (Some(signer), Some(until)) = (&self.signer, &self.signer_expires) {
            fields.push(("signer", quote(signer)));
            fields.push(("signerExpires", quote(until)));
        }
        if let (Some(commit), Some(round), Some(items)) = (&self.commit, self.round, &self.items) {
            fields.push(("commit", quote(commit)));
            if let Some(head) = &self.head {
                fields.push(("head", quote(head)));
            }
            fields.push(("round", round.to_string()));
            fields.push(("items", Value::from(items.clone()).to_string()));
        } else if self.action == Action::Countersign
            && let Some(commit) = &self.commit
        {
            fields.push(("commit", quote(commit)));
        }
        if let (Some(generation), Some(answers), Some(answer)) =
            (&self.generation, self.answers, &self.answer)
        {
            fields.push(("generation", quote(generation)));
            fields.push(("answers", answers.to_string()));
            fields.push(("answer", quote(answer)));
        }
        if let (Some(tag), Some(target), Some(binary)) = (&self.tag, &self.target, &self.binary) {
            fields.push(("tag", quote(tag)));
            fields.push(("target", quote(target)));
            fields.push(("binary", quote(binary)));
            if self.downgrade == Some(true) {
                fields.push(("downgrade", "true".into()));
            }
        }
        if let Some(routes) = &self.routes {
            fields.push(("routes", quote(routes)));
        }
        if let Some(addresses) = &self.addresses {
            fields.push(("addresses", Value::from(addresses.clone()).to_string()));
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

/// Whether `id` names a gated signal: one that a plan approval covers only when it
/// records it (contract §5 and §9.3).
pub fn gated_signal(id: &str) -> bool {
    crate::steps::APPROVAL_RECORDED
        .iter()
        .any(|signal| signal.as_str() == id)
}

/// The gated signals among `ids`, sorted, each once.
pub fn gated_signals<'a>(ids: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut gated: Vec<String> = ids
        .into_iter()
        .filter(|id| gated_signal(id))
        .map(str::to_string)
        .collect();
    gated.sort();
    gated.dedup();
    gated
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
    /// The signal ids that the approval records, for an approval. Each gated one must be
    /// in the decision's `signals`.
    pub signals: Option<&'a [String]>,
    /// The run's certified commit, for a reopen.
    pub commit: Option<&'a str>,
    /// The feedback round that a reopen would open now, for a reopen.
    pub round: Option<u64>,
    /// The ids of the pull request's current feedback items, for a reopen. Every picked
    /// item must be one of them.
    pub items: Option<&'a [String]>,
    /// The generation of the open question, for an answer. An answer binds only to a
    /// known generation: `None` refuses it.
    pub generation: Option<&'a str>,
    /// The number of answers that the run holds for the open question's id, for an
    /// answer. An answer binds only to a known count: `None` refuses it.
    pub answers: Option<u64>,
    /// The options of the open question, for an answer. An answer binds only to known
    /// options: `None` refuses it.
    pub options: Option<&'a [String]>,
    /// The time of the check, `YYYY-MM-DDTHH:MM:SSZ`.
    pub at: &'a str,
}

impl Decision {
    /// Checks the decision against `expected`. The signature is checked apart, by [`check`].
    /// An update-core decision never binds here: it binds only with its machine's target,
    /// through [`Decision::binds_update`].
    pub fn binds(&self, expected: &Expected<'_>) -> Result<(), (Refused, String)> {
        if self.action == Action::UpdateCore {
            return Err((
                Refused::Target,
                "An update-core decision binds only to a known machine target. Ask the agent for the command with its target, then sign again.".into(),
            ));
        }
        self.binds_common(expected)
    }

    /// Checks an update-core decision against `expected` and the Rust target of the
    /// machine that would install it.
    pub fn binds_update(
        &self,
        expected: &Expected<'_>,
        target: &str,
    ) -> Result<(), (Refused, String)> {
        if self.action != Action::UpdateCore || expected.action != Action::UpdateCore {
            return Err((
                Refused::Action,
                "Only an update-core decision installs a core. Sign a decision for what the run waits for.".into(),
            ));
        }
        self.binds_common(expected)?;
        if self.target.as_deref() != Some(target) {
            return Err((
                Refused::Target,
                format!(
                    "The decision installs the download for {}, but this machine needs {target}. Sign a new decision with --target {target}.",
                    self.target.as_deref().unwrap_or("no target")
                ),
            ));
        }
        Ok(())
    }

    fn binds_common(&self, expected: &Expected<'_>) -> Result<(), (Refused, String)> {
        let Some(repository) = expected.repository else {
            return Err((
                Refused::Repository,
                format!(
                    "The repository of this run is unknown, so no remote decision holds. {}",
                    crate::grants::NAME_THE_REPOSITORY
                ),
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
        // A reopen binds only to a known certificate and round: a caller that leaves
        // either unknown gets a refusal, never a skipped binding.
        if self.action == Action::Reopen && (expected.commit.is_none() || expected.round.is_none())
        {
            return Err((
                Refused::Commit,
                "The run's certificate is unknown, so no reopen holds. Finish the run, then sign a new reopen.".into(),
            ));
        }
        // A re-pin binds only to the run's known offer: a caller that leaves it unknown gets
        // a refusal, never a skipped binding.
        if self.action == Action::Repin && expected.question.is_none() {
            return Err((
                Refused::Question,
                "The run offers no re-pin now, so no re-pin decision holds. Let the agent call next, then sign the re-pin that its route-changed refusal names.".into(),
            ));
        }
        // A countersign binds only to a known closing statement, as a reopen does.
        if self.action == Action::Countersign && expected.commit.is_none() {
            return Err((
                Refused::Commit,
                "The run's closing statement is unknown, so no countersignature holds. Finish the run, then countersign its certificate.".into(),
            ));
        }
        // A reopen names its certificate before its question, which the commit derives.
        if let Some(commit) = expected.commit
            && self.commit.as_deref() != Some(commit)
        {
            let next = if self.action == Action::Countersign {
                "The run's closing statement is not the commit that the countersignature names. The run's chain changed after the owner signed: countersign its current certificate."
            } else {
                "The run's certified commit is not the commit that the decision names. Read the run's current certificate and sign a new reopen."
            };
            return Err((Refused::Commit, next.into()));
        }
        if let Some(round) = expected.round
            && self.round != Some(round)
        {
            return Err((
                Refused::Round,
                format!(
                    "The decision opens feedback round {}, but the run's next round is {round}. Sign a new reopen.",
                    self.round.unwrap_or_default()
                ),
            ));
        }
        // An answer binds only to a known open question and generation: a caller that
        // leaves either unknown gets a refusal, never a skipped binding.
        if self.action == Action::Answer {
            let Some(question) = expected.question else {
                return Err((
                    Refused::Question,
                    "The run has no open question that a remote answer can answer. Call status for the run, then sign a new answer.".into(),
                ));
            };
            if self.question != question {
                return Err((
                    Refused::Question,
                    format!(
                        "The decision answers {}, but the open question is {question}. Sign an answer for the open question.",
                        self.question
                    ),
                ));
            }
            if expected.generation.is_none()
                || self.generation.as_deref() != expected.generation
                || expected.answers.is_none()
                || self.answers != expected.answers
            {
                return Err((
                    Refused::Generation,
                    "The decision answers an earlier or later generation of the question. Use the command from the agent's current packet and sign a new answer.".into(),
                ));
            }
            let offered = self.answer.as_deref().is_some_and(|answer| {
                expected.options.is_some_and(|options| {
                    options
                        .iter()
                        .any(|option| option.trim().eq_ignore_ascii_case(answer))
                })
            });
            if !offered {
                return Err((
                    Refused::Answer,
                    format!(
                        "The open question does not offer the answer {}. Sign an answer that the question offers.",
                        self.answer.as_deref().unwrap_or_default()
                    ),
                ));
            }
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
        // An approval covers a gated signal only when the owner signed it. A decision
        // without `signals` covers none.
        if self.action == Action::Approve
            && let Some(recorded) = expected.signals
        {
            let signed = self.signals.as_deref().unwrap_or_default();
            let missing: Vec<String> = gated_signals(recorded.iter().map(String::as_str))
                .into_iter()
                .filter(|id| !signed.contains(id))
                .collect();
            if !missing.is_empty() {
                return Err((
                    Refused::Signals,
                    format!(
                        "The approval would cover the gated signals {}, which the decision does not list. Ask the agent to call done and push the run branch, then read the current plan and sign a new approval.",
                        missing.join(", ")
                    ),
                ));
            }
        }
        if let Some(listed) = expected.items {
            let picked = self.items.as_deref().unwrap_or_default();
            if picked.is_empty() || picked.iter().any(|id| !listed.contains(id)) {
                return Err((
                    Refused::Item,
                    "A picked item is not in the pull request's current feedback. Run adlc-next feedback, then sign a new reopen with current ids.".into(),
                ));
            }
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
/// `expected`. Returns the decision when it holds. An update-core decision never holds
/// here; see [`check_update`].
pub fn check(
    top: &Path,
    keys: &[String],
    decision: &[u8],
    signature: &[u8],
    expected: &Expected<'_>,
) -> Result<Decision, (Refused, String)> {
    check_with_target(top, keys, decision, signature, expected, None)
}

/// [`check`] for an update-core decision on a machine of the Rust target `target`.
pub fn check_update(
    top: &Path,
    keys: &[String],
    decision: &[u8],
    signature: &[u8],
    expected: &Expected<'_>,
    target: &str,
) -> Result<Decision, (Refused, String)> {
    check_with_target(top, keys, decision, signature, expected, Some(target))
}

/// [`check`] or [`check_update`]: an update-core decision with `Some(target)`.
pub fn check_with_target(
    top: &Path,
    keys: &[String],
    decision: &[u8],
    signature: &[u8],
    expected: &Expected<'_>,
    target: Option<&str>,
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
    match target {
        Some(target) => parsed.binds_update(expected, target)?,
        None => parsed.binds(expected)?,
    }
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
    fn an_approval_signs_its_gated_signals_and_covers_no_other() {
        let mut value = approval();
        value["signals"] = json!(["trust-root-change"]);
        let decision = Decision::parse(value.to_string().as_bytes()).unwrap();
        let text = String::from_utf8(decision.to_bytes()).unwrap();
        let at: Vec<_> = [
            "\"checks\"",
            "\"signals\":[\"trust-root-change\"]",
            "\"nonce\"",
        ]
        .iter()
        .map(|key| text.find(key).unwrap())
        .collect();
        assert!(at.windows(2).all(|pair| pair[0] < pair[1]), "{text}");
        assert_eq!(Decision::parse(text.as_bytes()).unwrap(), decision);
        let checks = format!("sha256:{}", "b".repeat(64));
        let plan = plan();
        let bind = |decision: &Decision, recorded: &[&str]| {
            let recorded: Vec<String> = recorded.iter().map(|id| id.to_string()).collect();
            decision
                .binds(&Expected {
                    repository: Some("acme/app"),
                    run: RUN,
                    action: Action::Approve,
                    question: Some("approval-aaaaaaaaaaaa"),
                    plan: Some(&plan),
                    checks: Some(&checks),
                    signals: Some(&recorded),
                    commit: None,
                    round: None,
                    items: None,
                    generation: None,
                    answers: None,
                    options: None,
                    at: "2026-12-01T12:00:00Z",
                })
                .map_err(|(why, _)| why)
        };
        assert_eq!(
            bind(&decision, &["behavior-change", "trust-root-change"]),
            Ok(())
        );
        assert_eq!(
            bind(&decision, &["trust-root-change", "gate-policy-change"]),
            Err(Refused::Signals)
        );
        // An approval signed before the key existed covers no gated signal.
        let old = Decision::parse(approval().to_string().as_bytes()).unwrap();
        assert_eq!(bind(&old, &["behavior-change"]), Ok(()));
        assert_eq!(bind(&old, &["sensitive-code"]), Err(Refused::Signals));
    }

    fn reopen() -> Value {
        json!({"schema":DECISION_SCHEMA,"repository":"acme/app","run":RUN,"action":"reopen",
            "question":"reopen-0123456789ab","commit":format!("0123456789ab{}", "c".repeat(28)),
            "round":2,"items":["review-comment-61","check-31"],
            "nonce":"0123456789abcdef0123456789abcdef","issued":"2026-12-01T00:00:00Z","expires":"2026-12-02T00:00:00Z"})
    }

    fn update_core() -> Value {
        json!({"schema":DECISION_SCHEMA,"repository":"acme/app","run":RUN,"action":"update-core",
            "question":"update-core","tag":"v1.2.3","target":"x86_64-unknown-linux-musl",
            "binary":format!("sha256:{}", "c".repeat(64)),
            "nonce":"0123456789abcdef0123456789abcdef","issued":"2026-12-01T00:00:00Z","expires":"2026-12-01T01:00:00Z"})
    }

    #[test]
    fn an_update_core_round_trips_and_binds_only_with_its_target() {
        let decision = Decision::parse(update_core().to_string().as_bytes()).unwrap();
        let bytes = decision.to_bytes();
        assert_eq!(Decision::parse(&bytes).unwrap(), decision);
        let text = String::from_utf8(bytes).unwrap();
        let order: Vec<usize> = [
            "\"question\"",
            "\"tag\"",
            "\"target\"",
            "\"binary\"",
            "\"nonce\"",
        ]
        .iter()
        .map(|key| text.find(key).unwrap())
        .collect();
        assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{text}");
        let expected = Expected {
            repository: Some("acme/app"),
            run: RUN,
            action: Action::UpdateCore,
            question: None,
            plan: None,
            checks: None,
            signals: None,
            commit: None,
            round: None,
            items: None,
            generation: None,
            answers: None,
            options: None,
            at: "2026-12-01T00:30:00Z",
        };
        assert_eq!(decision.binds(&expected).unwrap_err().0, Refused::Target);
        assert!(
            decision
                .binds_update(&expected, "x86_64-unknown-linux-musl")
                .is_ok()
        );
        assert_eq!(
            decision
                .binds_update(&expected, "aarch64-apple-darwin")
                .unwrap_err()
                .0,
            Refused::Target
        );
        let stop = Decision::parse(
            json!({"schema":DECISION_SCHEMA,"repository":"acme/app","run":RUN,"action":"stop","question":"stop",
                "nonce":"0123456789abcdef0123456789abcdef","issued":"2026-12-01T00:00:00Z","expires":"2026-12-01T01:00:00Z"})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(
            stop.binds_update(&expected, "x86_64-unknown-linux-musl")
                .unwrap_err()
                .0,
            Refused::Action
        );
    }

    #[test]
    fn a_valid_reopen_parses_and_round_trips_in_contract_order() {
        let decision = Decision::parse(reopen().to_string().as_bytes()).unwrap();
        assert_eq!(decision.action, Action::Reopen);
        assert_eq!(decision.round, Some(2));
        let bytes = decision.to_bytes();
        assert_eq!(Decision::parse(&bytes).unwrap(), decision);
        let text = String::from_utf8(bytes).unwrap();
        let order = [
            "\"question\"",
            "\"commit\"",
            "\"round\":2",
            "\"items\"",
            "\"nonce\"",
        ];
        let at: Vec<_> = order.iter().map(|key| text.find(key).unwrap()).collect();
        assert!(at.windows(2).all(|pair| pair[0] < pair[1]), "{text}");
    }

    #[test]
    fn invalid_reopens_are_refused() {
        for (key, value) in [
            ("commit", json!("0123456789ab")),
            ("commit", json!(format!("0123456789AB{}", "c".repeat(28)))),
            ("round", json!(0)),
            ("round", json!(21)),
            ("round", json!("2")),
            ("items", json!([])),
            ("items", json!(["check-31", "check-31"])),
            ("items", json!(["check-"])),
            ("items", json!(["comment-123456789012345678901"])),
            ("items", json!("check-31")),
            ("question", json!("reopen")),
            ("plan", json!(format!("sha256:{}", "a".repeat(64)))),
        ] {
            let mut decision = reopen();
            decision[key] = value;
            assert!(
                Decision::parse(decision.to_string().as_bytes()).is_err(),
                "{key}"
            );
        }
        for key in ["commit", "round", "items"] {
            let mut decision = reopen();
            decision.as_object_mut().unwrap().remove(key);
            assert!(
                Decision::parse(decision.to_string().as_bytes()).is_err(),
                "{key}"
            );
        }
    }

    fn answer() -> Value {
        json!({"schema":DECISION_SCHEMA,"repository":"acme/app","run":RUN,"action":"answer",
            "question":"handover-plan","generation":"0123456789ab","answers":0,"answer":"retry",
            "nonce":"0123456789abcdef0123456789abcdef","issued":"2026-12-01T00:00:00Z","expires":"2026-12-02T00:00:00Z"})
    }

    fn options() -> Vec<String> {
        vec!["retry".into(), "stop".into()]
    }

    fn expected_answer<'a>(
        generation: Option<&'a str>,
        options: Option<&'a [String]>,
    ) -> Expected<'a> {
        Expected {
            repository: Some("acme/app"),
            run: RUN,
            action: Action::Answer,
            question: Some("handover-plan"),
            plan: None,
            checks: None,
            signals: None,
            commit: None,
            round: None,
            items: None,
            generation,
            answers: Some(0),
            options,
            at: "2026-12-01T12:00:00Z",
        }
    }

    #[test]
    fn a_valid_answer_parses_and_round_trips_in_contract_order() {
        let decision = Decision::parse(answer().to_string().as_bytes()).unwrap();
        assert_eq!(decision.action, Action::Answer);
        let bytes = decision.to_bytes();
        assert_eq!(Decision::parse(&bytes).unwrap(), decision);
        let text = String::from_utf8(bytes).unwrap();
        let order = [
            "\"question\"",
            "\"generation\"",
            "\"answers\":0",
            "\"answer\":",
            "\"nonce\"",
        ];
        let at: Vec<_> = order.iter().map(|key| text.find(key).unwrap()).collect();
        assert!(at.windows(2).all(|pair| pair[0] < pair[1]), "{text}");
    }

    #[test]
    fn invalid_answers_are_refused() {
        for (key, value) in [
            ("generation", json!("0123456789AB")),
            ("generation", json!("0123456789a")),
            ("generation", json!(12)),
            ("answers", json!(-1)),
            ("answers", json!(1001)),
            ("answers", json!("0")),
            ("answer", json!("approve")),
            ("answer", json!("Retry")),
            ("answer", json!("Accept")),
            ("question", json!("handover-")),
            ("question", json!("approval-aaaaaaaaaaaa")),
            ("question", json!("D1")),
            ("question", json!("handover-Plan")),
            ("plan", json!(format!("sha256:{}", "a".repeat(64)))),
            ("round", json!(2)),
        ] {
            let mut decision = answer();
            decision[key] = value;
            assert!(
                Decision::parse(decision.to_string().as_bytes()).is_err(),
                "{key}"
            );
        }
        for key in ["generation", "answers", "answer"] {
            let mut decision = answer();
            decision.as_object_mut().unwrap().remove(key);
            assert!(
                Decision::parse(decision.to_string().as_bytes()).is_err(),
                "{key}"
            );
        }
        // Another action never carries the answer keys.
        let mut stop = answer();
        stop["action"] = json!("stop");
        stop["question"] = json!("stop");
        assert!(Decision::parse(stop.to_string().as_bytes()).is_err());
    }

    #[test]
    fn an_unknown_repository_names_where_each_reader_takes_it_from() {
        let decision = Decision::parse(answer().to_string().as_bytes()).unwrap();
        let offered = options();
        let mut expected = expected_answer(Some("0123456789ab"), Some(&offered));
        expected.repository = None;
        let (code, reason) = decision.binds(&expected).unwrap_err();
        assert_eq!(code, Refused::Repository);
        for needle in ["set origin", "--repo", "GITHUB_REPOSITORY"] {
            assert!(reason.contains(needle), "{reason}");
        }
    }

    #[test]
    fn an_answer_binds_only_to_the_known_open_generation_and_options() {
        let decision = Decision::parse(answer().to_string().as_bytes()).unwrap();
        let offered = options();
        assert_eq!(
            decision.binds(&expected_answer(Some("0123456789ab"), Some(&offered))),
            Ok(())
        );
        let code = |expected: &Expected<'_>| decision.binds(expected).unwrap_err().0;
        assert_eq!(
            code(&expected_answer(Some("ba9876543210"), Some(&offered))),
            Refused::Generation
        );
        assert_eq!(
            code(&expected_answer(None, Some(&offered))),
            Refused::Generation
        );
        assert_eq!(
            code(&expected_answer(Some("0123456789ab"), None)),
            Refused::Answer
        );
        let stop_only = vec!["stop".to_string()];
        assert_eq!(
            code(&expected_answer(Some("0123456789ab"), Some(&stop_only))),
            Refused::Answer
        );
        // The same generation with another answer count is another instance.
        let mut later = expected_answer(Some("0123456789ab"), Some(&offered));
        later.answers = Some(1);
        assert_eq!(code(&later), Refused::Generation);
        later.answers = None;
        assert_eq!(code(&later), Refused::Generation);
        let mut other = expected_answer(Some("0123456789ab"), Some(&offered));
        other.question = Some("handover-build");
        assert_eq!(code(&other), Refused::Question);
        other.question = None;
        assert_eq!(code(&other), Refused::Question);
    }

    #[test]
    fn seconds_follow_the_calendar() {
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(seconds("2000-03-01T00:00:00Z"), Some(951_868_800));
        assert_eq!(seconds("2026-02-29T00:00:00Z"), None);
        assert_eq!(seconds("2026-13-01T00:00:00Z"), None);
    }

    fn delegation() -> Value {
        json!({"schema":DECISION_SCHEMA,"repository":"acme/app","run":RUN,"action":"delegate",
            "question":"delegate","signer":format!("ssh-ed25519 {}", "A".repeat(68)),
            "signerExpires":"2026-12-08T00:00:00Z","nonce":"0123456789abcdef0123456789abcdef",
            "issued":"2026-12-01T00:00:00Z","expires":"2026-12-08T00:00:00Z"})
    }

    #[test]
    fn a_delegation_names_its_signer_and_nothing_of_a_plan() {
        let bytes = delegation().to_string();
        let decision = Decision::parse(bytes.as_bytes()).unwrap();
        assert_eq!(decision.action, Action::Delegate);
        assert_eq!(Decision::parse(&decision.to_bytes()).unwrap(), decision);
        for (key, value) in [
            ("question", json!("approval-aaaaaaaaaaaa")),
            ("plan", json!(plan())),
            ("signals", json!([])),
            ("signerExpires", json!("2026-12-08T00:00:01Z")),
            ("round", json!(1)),
        ] {
            let mut decision = delegation();
            decision[key] = value;
            assert!(
                Decision::parse(decision.to_string().as_bytes()).is_err(),
                "{key}"
            );
        }
        let mut unsigned = delegation();
        unsigned.as_object_mut().unwrap().remove("signer");
        unsigned.as_object_mut().unwrap().remove("signerExpires");
        assert!(Decision::parse(unsigned.to_string().as_bytes()).is_err());
    }

    fn repin() -> Value {
        json!({"schema":DECISION_SCHEMA,"repository":"acme/app","run":RUN,"action":"repin",
            "question":"routes-cccccccccccc","routes":format!("sha256:{}", "c".repeat(64)),
            "addresses":["HTTPS_PROXY=http://127.0.0.1:10"],
            "nonce":"0123456789abcdef0123456789abcdef",
            "issued":"2026-12-01T00:00:00Z","expires":"2026-12-02T00:00:00Z"})
    }

    #[test]
    fn a_repin_names_its_routes_digest_and_binds_only_to_the_offered_question() {
        let bytes = repin().to_string();
        let decision = Decision::parse(bytes.as_bytes()).unwrap();
        assert_eq!(decision.action, Action::Repin);
        assert_eq!(Decision::parse(&decision.to_bytes()).unwrap(), decision);
        assert_eq!(
            repin_question(decision.routes.as_deref().unwrap()).as_deref(),
            Some("routes-cccccccccccc")
        );
        for (key, value) in [
            ("question", json!("routes-dddddddddddd")),
            ("question", json!("repin")),
            ("routes", json!("sha256:CC")),
            ("plan", json!(plan())),
            ("round", json!(1)),
            ("signer", json!(format!("ssh-ed25519 {}", "A".repeat(68)))),
            ("addresses", json!([])),
            (
                "addresses",
                json!(["HTTPS_PROXY=http://agent:secret@127.0.0.1:10"]),
            ),
            ("addresses", json!(["NO_PROXY=http://127.0.0.1:10"])),
            (
                "addresses",
                json!(["HTTPS_PROXY=http://127.0.0.1:10/tmp/own.sock"]),
            ),
            (
                "addresses",
                json!(["HTTPS_PROXY=http://a:1", "HTTPS_PROXY=http://b:2"]),
            ),
        ] {
            let mut decision = repin();
            decision[key] = value;
            assert!(
                Decision::parse(decision.to_string().as_bytes()).is_err(),
                "{key}"
            );
        }
        let mut bare = repin();
        bare.as_object_mut().unwrap().remove("routes");
        assert!(Decision::parse(bare.to_string().as_bytes()).is_err());
        let mut unshown = repin();
        unshown.as_object_mut().unwrap().remove("addresses");
        assert!(Decision::parse(unshown.to_string().as_bytes()).is_err());
        // Another action never names routes.
        let mut stop = repin();
        stop["action"] = json!("stop");
        stop["question"] = json!("stop");
        assert!(Decision::parse(stop.to_string().as_bytes()).is_err());

        let expected = |question| Expected {
            repository: Some("acme/app"),
            run: RUN,
            action: Action::Repin,
            question,
            plan: None,
            checks: None,
            signals: None,
            commit: None,
            round: None,
            items: None,
            generation: None,
            answers: None,
            options: None,
            at: "2026-12-01T12:00:00Z",
        };
        assert!(
            decision
                .binds(&expected(Some("routes-cccccccccccc")))
                .is_ok()
        );
        for question in [None, Some("routes-dddddddddddd")] {
            let (why, _) = decision.binds(&expected(question)).unwrap_err();
            assert_eq!(why, Refused::Question, "{question:?}");
        }
    }
}
