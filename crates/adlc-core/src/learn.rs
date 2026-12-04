//! Finding fingerprints at the certificate and the read-only `learn report` (contract §9.2, §7.1).
//!
//! A fingerprint names a recurring kind of finding with structured fields only. It never holds
//! finding text, a line number or model output, so the report cannot copy untrusted text.

use crate::{
    git::Repo,
    refusal::Refusal,
    state::{self, RunState},
};
use adlc_evidence::{EvidenceRef, Statement, StepResult};
use adlc_packs::learned_lint::{Advice, nearest_check};
use adlc_review::{findings::Severity, step::Kind as ReviewKind, verify::Verdict};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub mod ci;
pub mod export;
pub mod learned;
pub mod propose;
pub mod retire;
pub mod sanitize;
pub mod verify;

/// The schema of the `findings` evidence entry.
pub const SCHEMA: &str = "adlc.findings/1";
/// The name of the evidence entry on a closing statement.
pub const EVIDENCE_NAME: &str = "findings";
/// The longest category, bucket or check that a fingerprint keeps.
pub const MAX_FIELD_BYTES: usize = 200;

/// Default window: the newest runs within this many days.
pub const DEFAULT_DAYS: u64 = 60;
/// Default window: at most this many runs.
pub const DEFAULT_RUNS: usize = 50;
/// Runs needed for a cluster, and the lower count for high or critical findings.
pub const RUN_THRESHOLD: usize = 3;
pub const HIGH_RUN_THRESHOLD: usize = 2;
/// Distinct tickets needed for a cluster.
pub const TICKET_THRESHOLD: usize = 2;
/// Refuted runs of one category that make it a narrowing candidate.
pub const NOISY_THRESHOLD: usize = 3;
/// The most seconds a statement time may lie ahead of the clock. A later time is not counted,
/// so a hand-made run cannot stay the newest run of every window.
pub const MAX_CLOCK_SKEW: u64 = 300;

/// The extra reviewer id of a second-opinion finding.
const SECOND_OPINION: &str = "second-opinion";

/// Whether a fingerprint names a category that the core can write: a built-in reviewer id or
/// the second opinion for a review finding, and a mutation rule id for a surviving mutant.
pub fn known_category(kind: Kind, category: &str) -> bool {
    match kind {
        Kind::Review => {
            category == SECOND_OPINION
                || adlc_review::reviewers::all()
                    .iter()
                    .any(|spec| spec.id == category)
        }
        // Mutation rules come from packs, which a repository may add. The id shape still holds.
        Kind::MutationSurvivor => sanitize::category_ok(category),
    }
}

/// Where a fingerprint comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// A review or second-opinion finding with a verifier verdict.
    Review,
    /// A mutant that survived the tests.
    MutationSurvivor,
}

/// What happened to the finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// The verifier confirmed a review finding.
    Confirmed,
    /// The verifier dismissed a review finding.
    Refuted,
    /// A mutant survived.
    Survived,
}

impl Outcome {
    /// Whether the outcome counts toward a cluster. Refutations count separately.
    pub fn recurs(self) -> bool {
        !matches!(self, Self::Refuted)
    }
}

/// One fingerprint with its outcome and count in one run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fingerprint {
    pub id: String,
    pub kind: Kind,
    pub category: String,
    pub bucket: String,
    pub check: Option<String>,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<Severity>,
    pub count: u32,
}

/// The raw JSON of the `findings` evidence entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub schema: String,
    pub fingerprints: Vec<Fingerprint>,
}

impl Record {
    /// The reason the record breaks the schema, or `None` when it is valid.
    pub fn problem(&self) -> Option<String> {
        if self.schema != SCHEMA {
            return Some(format!("schema is not {SCHEMA}"));
        }
        if self.fingerprints.is_empty() {
            return Some("fingerprints is empty".into());
        }
        let mut seen = BTreeSet::new();
        for (at, fp) in self.fingerprints.iter().enumerate() {
            let bad = |why: &str| Some(format!("fingerprints[{at}]: {why}"));
            if [&fp.category, &fp.bucket]
                .into_iter()
                .chain(fp.check.as_ref())
                .any(|field| !field_ok(field))
            {
                return bad("a field is empty, too long or has a control character");
            }
            if fp.id != fingerprint_id(fp.kind, &fp.category, &fp.bucket, fp.check.as_deref()) {
                return bad("id does not match its fields");
            }
            if !known_category(fp.kind, &fp.category) {
                return bad("the category is not a known reviewer or rule id");
            }
            if fp.count == 0 {
                return bad("count is 0");
            }
            let review = fp.kind == Kind::Review;
            if review != fp.severity.is_some() {
                return bad("only a review fingerprint has a severity");
            }
            if review == (fp.outcome == Outcome::Survived) {
                return bad("the outcome does not fit the kind");
            }
            if !seen.insert((fp.id.clone(), fp.outcome)) {
                return bad("the id and outcome repeat");
            }
        }
        None
    }
}

fn field_ok(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_FIELD_BYTES && !text.chars().any(char::is_control)
}

/// The manifest files that mark a package root.
pub const PACKAGE_MANIFESTS: &[&str] = &["Cargo.toml", "package.json"];

/// The path bucket of a repository path: its nearest package root below the repository root,
/// or else its parent folder (`.` at the root). `is_package` says whether a folder, with `/`
/// separators, holds a package manifest. `None` when the path cannot name a bucket.
pub fn package_bucket(path: &str, is_package: impl Fn(&str) -> bool) -> Option<String> {
    let parent = bucket(path)?;
    let mut folder = parent.as_str();
    while folder != "." {
        if is_package(folder) {
            return Some(folder.to_string());
        }
        folder = folder.rsplit_once('/').map_or(".", |(up, _)| up);
    }
    Some(parent)
}

/// The bucket of a path in the working tree at `top`.
fn tree_bucket(top: &Path, path: &str) -> Option<String> {
    package_bucket(path, |folder| {
        PACKAGE_MANIFESTS
            .iter()
            .any(|name| top.join(folder).join(name).is_file())
    })
}

/// The parent folder of a repository path, or `.` at the root.
/// `None` when the path cannot name a bucket.
pub fn bucket(path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let path = path.trim_start_matches("./").trim_matches('/');
    if path.is_empty() || path.split('/').any(|part| part == "..") {
        return None;
    }
    let bucket = path.rsplit_once('/').map_or(".", |(parent, _)| parent);
    let bucket = bucket.trim_end_matches('/');
    let bucket = if bucket.is_empty() { "." } else { bucket };
    field_ok(bucket).then(|| bucket.to_string())
}

/// `fp:` and the first 16 hex digits of the SHA-256 of the key fields, joined by NUL bytes.
/// A missing check is an empty field.
pub fn fingerprint_id(kind: Kind, category: &str, bucket: &str, check: Option<&str>) -> String {
    let kind = match kind {
        Kind::Review => "review",
        Kind::MutationSurvivor => "mutation-survivor",
    };
    let key = [kind, category, bucket, check.unwrap_or_default()].join("\0");
    let digest = adlc_evidence::sha256(key.as_bytes());
    format!("fp:{}", &digest["sha256:".len().."sha256:".len() + 16])
}

/// One observation before counting.
struct Seen {
    kind: Kind,
    category: String,
    bucket: String,
    check: Option<String>,
    outcome: Outcome,
    severity: Option<Severity>,
}

/// Kind, category, bucket, outcome and check.
type GroupKey = (Kind, String, String, Outcome, Option<String>);

fn record_of(seen: Vec<Seen>) -> Record {
    let mut grouped: BTreeMap<GroupKey, (u32, Option<Severity>)> = BTreeMap::new();
    for item in seen {
        let entry = grouped
            .entry((
                item.kind,
                item.category,
                item.bucket,
                item.outcome,
                item.check,
            ))
            .or_insert((0, None));
        entry.0 += 1;
        entry.1 = entry.1.max(item.severity);
    }
    let fingerprints = grouped
        .into_iter()
        .map(
            |((kind, category, bucket, outcome, check), (count, severity))| Fingerprint {
                id: fingerprint_id(kind, &category, &bucket, check.as_deref()),
                kind,
                category,
                bucket,
                check,
                outcome,
                severity,
                count,
            },
        )
        .collect();
    Record {
        schema: SCHEMA.into(),
        fingerprints,
    }
}

fn unreadable(name: &str) -> Refusal {
    Refusal::new(
        "evidence",
        format!("Cannot read {name} to build finding fingerprints."),
        "Restore the run folder, then call done again.",
    )
}

/// The advice findings of the run's last static-check lint report. A missing or unreadable
/// report has none: the check of a fingerprint is a hint, and it never blocks the close.
fn lint_advice(dir: &Path) -> Vec<Advice> {
    let Ok(bytes) = std::fs::read(dir.join("lint.json")) else {
        return vec![];
    };
    let Ok(report) = serde_json::from_slice::<Value>(&bytes) else {
        return vec![];
    };
    report["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|finding| finding["severity"] == "advice")
        .filter_map(|finding| {
            Some(Advice {
                rule: finding["rule"].as_str()?.to_string(),
                path: finding["path"].as_str()?.to_string(),
                line: finding["line"].as_u64()?,
            })
        })
        .collect()
}

/// The fingerprints of one run folder: verdicts of `review` and `second-opinion`, and the
/// mutants that survived. Low findings without a verdict are not fingerprinted. `top` is the
/// certified working tree, where package manifests name the buckets. A review finding next to
/// a learnable advice finding of the run's lint report gets that rule as its check.
pub fn collect(top: &Path, dir: &Path) -> Result<Record, Refusal> {
    let mut seen = Vec::new();
    let advice = lint_advice(dir);
    for kind in [ReviewKind::Review, ReviewKind::SecondOpinion] {
        let Some(review) = adlc_review::state::load_kind(dir, kind)
            .map_err(|_| unreadable(&kind.file(".json")))?
        else {
            continue;
        };
        let findings: BTreeMap<_, _> = review
            .history
            .iter()
            .chain(&review.results)
            .flat_map(|result| &result.findings)
            .map(|finding| (finding.id.as_str(), finding))
            .collect();
        let mut judged = BTreeSet::new();
        for decision in &review.verdicts {
            let Some(finding) = findings.get(decision.id.as_str()) else {
                continue;
            };
            if !judged.insert(decision.id.as_str()) || !field_ok(&finding.reviewer) {
                continue;
            }
            let Some(bucket) = tree_bucket(top, &finding.path) else {
                continue;
            };
            let check = nearest_check(&finding.path, u64::from(finding.line), &advice)
                .filter(|c| field_ok(c));
            seen.push(Seen {
                kind: Kind::Review,
                category: finding.reviewer.clone(),
                bucket,
                check,
                outcome: match decision.verdict {
                    Verdict::Confirmed => Outcome::Confirmed,
                    Verdict::Dismissed => Outcome::Refuted,
                },
                severity: Some(finding.severity),
            });
        }
    }
    let result = dir.join("mutation").join("result.json");
    match std::fs::read(&result) {
        Ok(bytes) => {
            let value: Value =
                serde_json::from_slice(&bytes).map_err(|_| unreadable("mutation/result.json"))?;
            for mutant in value["mutants"].as_array().into_iter().flatten() {
                if mutant["outcome"] != "survived" {
                    continue;
                }
                let (Some(rule), Some(file)) = (mutant["rule"].as_str(), mutant["file"].as_str())
                else {
                    continue;
                };
                let Some(bucket) = tree_bucket(top, file).filter(|_| field_ok(rule)) else {
                    continue;
                };
                seen.push(Seen {
                    kind: Kind::MutationSurvivor,
                    category: rule.into(),
                    bucket,
                    check: None,
                    outcome: Outcome::Survived,
                    severity: None,
                });
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(unreadable("mutation/result.json")),
    }
    Ok(record_of(seen))
}

/// The `findings` evidence entry of a real run's closing statement. None when the run has no
/// fingerprint, so its statement keeps its bytes. Eval runs never feed learning.
pub(crate) fn evidence(repo: &Repo, st: &RunState) -> Result<Vec<EvidenceRef>, Refusal> {
    if st.eval {
        return Ok(vec![]);
    }
    let record = collect(&repo.top, &state::run_dir(&repo.common_dir, &st.run))?;
    if record.fingerprints.is_empty() {
        return Ok(vec![]);
    }
    let bytes = serde_json::to_vec(&record).expect("findings record is JSON");
    Ok(vec![crate::statements::structured_evidence(
        &repo.top,
        &st.run,
        EVIDENCE_NAME,
        &bytes,
    )?])
}

/// One merged, certified run, as the clustering reads it.
#[derive(Clone, Debug)]
pub struct RunInput {
    /// The run's ticket id.
    pub ticket: String,
    /// The issue the ticket came from, or the ticket id when it names none.
    pub issue: String,
    /// The closing statement commit.
    pub certificate: String,
    pub fingerprints: Vec<Fingerprint>,
}

/// The clusters and narrowing candidates of a window of runs.
pub fn clusters(runs: &[RunInput]) -> Value {
    #[derive(Default)]
    struct Cluster<'a> {
        first: Option<&'a Fingerprint>,
        severity: Option<Severity>,
        runs: BTreeSet<usize>,
        refuted: BTreeSet<usize>,
    }
    let mut by_id: BTreeMap<&str, Cluster> = BTreeMap::new();
    let mut noisy: BTreeMap<(Kind, &str), BTreeSet<usize>> = BTreeMap::new();
    for (at, run) in runs.iter().enumerate() {
        for fp in &run.fingerprints {
            let cluster = by_id.entry(&fp.id).or_default();
            cluster.first.get_or_insert(fp);
            if fp.outcome.recurs() {
                cluster.runs.insert(at);
                cluster.severity = cluster.severity.max(fp.severity);
            } else {
                cluster.refuted.insert(at);
                noisy.entry((fp.kind, &fp.category)).or_default().insert(at);
            }
        }
    }
    let mut shown = Vec::new();
    let mut below = 0;
    for (id, cluster) in &by_id {
        if cluster.runs.is_empty() {
            continue;
        }
        let tickets = cluster
            .runs
            .iter()
            .map(|at| runs[*at].issue.as_str())
            .collect::<BTreeSet<_>>()
            .len();
        let threshold = if cluster.severity >= Some(Severity::High) {
            HIGH_RUN_THRESHOLD
        } else {
            RUN_THRESHOLD
        };
        if cluster.runs.len() < threshold || tickets < TICKET_THRESHOLD {
            below += 1;
            continue;
        }
        let fp = cluster.first.expect("a cluster has a fingerprint");
        let refs = cluster
            .runs
            .iter()
            .map(|at| json!({"ticket": runs[*at].ticket, "certificate": runs[*at].certificate}))
            .collect::<Vec<_>>();
        shown.push(json!({
            "id": id,
            "kind": fp.kind,
            "category": fp.category,
            "bucket": fp.bucket,
            "check": fp.check,
            "severity": cluster.severity,
            "runs": cluster.runs.len(),
            "tickets": tickets,
            "refutedRuns": cluster.refuted.len(),
            "threshold": threshold,
            "refs": refs,
        }));
    }
    shown.sort_by(|a, b| {
        b["runs"]
            .as_u64()
            .cmp(&a["runs"].as_u64())
            .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
    });
    let noisy = noisy
        .into_iter()
        .filter(|(_, refuted)| refuted.len() >= NOISY_THRESHOLD)
        .map(|((kind, category), refuted)| {
            json!({"kind": kind, "category": category, "refutedRuns": refuted.len()})
        })
        .collect::<Vec<_>>();
    json!({"clusters": shown, "belowThreshold": below, "noisy": noisy})
}

/// The window of `learn report`.
#[derive(Clone, Copy, Debug)]
pub struct Window {
    pub days: u64,
    pub runs: usize,
    /// Now, in seconds since the Unix epoch.
    pub now: u64,
}

/// Seconds since the Unix epoch of a statement time such as `2026-11-12T03:19:09Z`.
pub fn utc_seconds(text: &str) -> Option<u64> {
    let b = text.as_bytes();
    if b.len() != 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'Z'
    {
        return None;
    }
    let num = |from: usize, to: usize| -> Option<i64> {
        let part = &text[from..to];
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let (year, month, day) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (hour, minute, second) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    // Days from the civil date, using Gregorian 400-year eras.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    u64::try_from(days * 86400 + hour * 3600 + minute * 60 + second).ok()
}

fn no_base() -> Refusal {
    Refusal::new(
        "learn-no-base",
        "Cannot find the default branch to tell which runs merged.",
        "Fetch origin so that refs/remotes/origin/HEAD, main or master names a commit, then run adlc-next learn report again.",
    )
}

/// Counts of the runs that the report read.
#[derive(Default)]
struct Counts {
    scanned: usize,
    with: usize,
    without: usize,
    no_findings: usize,
    bad_evidence: usize,
    skipped: usize,
}

/// The merged, certified runs of a window, before clustering.
pub(crate) struct Gathered {
    /// The default branch commit.
    pub(crate) base: String,
    /// The default branch reference that names `base`.
    pub(crate) base_ref: &'static str,
    counts: Counts,
    /// Each run with the commit that its certificate certified.
    pub(crate) runs: Vec<(RunInput, String)>,
}

impl Gathered {
    /// The `runs` counts of a reply.
    pub(crate) fn counts(&self) -> Value {
        let counts = &self.counts;
        json!({
            "scanned": counts.scanned,
            "withFingerprints": counts.with,
            "withoutFingerprints": counts.without,
            "noFindings": counts.no_findings,
            "badEvidence": counts.bad_evidence,
            "notMergedOrNotCertified": counts.skipped,
        })
    }
}

/// A host that checks signer identity, made only when the default branch asks for one.
pub(crate) type IdentityHost<'a> =
    &'a dyn Fn() -> Result<Box<dyn adlc_evidence::HostVerifier>, Refusal>;

/// A host that checks signers, and the email domain the signers must be in.
type IdentityCheck = (Box<dyn adlc_evidence::HostVerifier>, adlc_evidence::Domain);

/// The identity check of the default branch: the host and the email domain, when its
/// `.adlc/config.json` signs with git and names `signing.emailDomain`. `None` otherwise.
fn identity_check(
    top: &Path,
    base: &str,
    host: IdentityHost<'_>,
) -> Result<Option<IdentityCheck>, Refusal> {
    let text = propose::base_file(top, base, ".adlc/config.json").map_err(|why| {
        Refusal::new(
            "learn-no-base",
            format!("Cannot read .adlc/config.json on the default branch ({why})."),
            "Fetch the default branch with `git fetch origin`, then run the adlc-next command again.",
        )
    })?;
    let settings = adlc_evidence::signing_settings(text.as_deref().unwrap_or("{}"))
        .map_err(|e| Refusal::new("signing-config", e.message, e.next))?;
    match (settings.signer, settings.domain) {
        (adlc_evidence::Signer::Git, Some(domain)) => Ok(Some((host()?, domain))),
        _ => Ok(None),
    }
}

/// Reads the window of merged, certified runs from local `refs/adlc/cert/*` chains and the
/// default branch. It writes nothing and calls no model. When the default branch signs with
/// git and names an email domain, it asks `host` to check the signer of each statement, as the
/// gate does.
pub(crate) fn gather(
    top: &Path,
    window: Window,
    host: IdentityHost<'_>,
) -> Result<Gathered, Refusal> {
    let (base_ref, base) = match adlc_evidence::default_base(top) {
        Ok(adlc_evidence::DefaultBase::Found(reference)) => (
            reference,
            crate::git::git(
                top,
                &["rev-parse", "--verify", "--end-of-options", reference],
            )
            .map(|text| text.trim().to_string())
            .map_err(|_| no_base())?,
        ),
        _ => return Err(no_base()),
    };
    let listing = crate::git::git(
        top,
        &[
            "for-each-ref",
            "--format=%(refname:strip=3)",
            "refs/adlc/cert/",
        ],
    )?;
    let earliest = window.now.saturating_sub(window.days.saturating_mul(86400));
    let latest = window.now.saturating_add(MAX_CLOCK_SKEW);
    let identity = identity_check(top, &base, host)?;
    let mut counts = Counts::default();
    let mut candidates = Vec::new();
    for ticket in listing.lines().filter(|line| !line.is_empty()) {
        let Some(found) = certified_run(top, &base, ticket) else {
            counts.skipped += 1;
            continue;
        };
        if found.time > latest {
            counts.skipped += 1;
            continue;
        }
        if found.time < earliest {
            continue;
        }
        candidates.push(found);
    }
    // Newest first; the ticket id breaks a tie so the window is stable.
    candidates.sort_by(|a, b| b.time.cmp(&a.time).then_with(|| a.ticket.cmp(&b.ticket)));
    // With an identity check, the window holds the newest runs whose every statement the host
    // certifies. The host is asked only until the window is full.
    if let Some((verifier, domain)) = &identity {
        let mut kept = Vec::new();
        for found in candidates {
            if kept.len() == window.runs {
                break;
            }
            if certified_identity(top, &found, verifier.as_ref(), domain)? {
                kept.push(found);
            } else {
                counts.skipped += 1;
            }
        }
        candidates = kept;
    }
    candidates.truncate(window.runs);
    let mut runs = Vec::new();
    for found in candidates {
        counts.scanned += 1;
        let entries: Vec<_> = found
            .statement
            .predicate
            .evidence
            .iter()
            .filter(|entry| entry.name == EVIDENCE_NAME)
            .collect();
        let fingerprints = match entries.as_slice() {
            [] if found.reviewed => {
                counts.without += 1;
                continue;
            }
            [] => {
                counts.no_findings += 1;
                vec![]
            }
            [entry] => match read_record(top, &found.ticket, entry) {
                Some(record) => {
                    counts.with += 1;
                    record.fingerprints
                }
                None => {
                    counts.bad_evidence += 1;
                    continue;
                }
            },
            _ => {
                counts.bad_evidence += 1;
                continue;
            }
        };
        runs.push((
            RunInput {
                issue: found.issue.unwrap_or_else(|| found.ticket.clone()),
                ticket: found.ticket,
                certificate: found.certificate,
                fingerprints,
            },
            found.subject,
        ));
    }
    Ok(Gathered {
        base,
        base_ref,
        counts,
        runs,
    })
}

/// The GitHub host that checks signers, from GH_TOKEN, GITHUB_TOKEN or `gh auth token`.
pub(crate) fn identity_host(top: &Path) -> Result<Box<dyn adlc_evidence::HostVerifier>, Refusal> {
    let github = crate::pull_request_step::github_for(top, propose::host_refusal)?;
    Ok(Box::new(github))
}

/// A read-only report of recurring findings in merged, certified runs. It reads local
/// `refs/adlc/cert/*` chains and the default branch. It writes nothing and calls no model.
pub fn report(cwd: &Path, window: Window) -> Result<Value, Refusal> {
    let repo = crate::git::discover(cwd)?;
    let gathered = gather(&repo.top, window, &|| identity_host(&repo.top))?;
    let runs: Vec<RunInput> = gathered.runs.iter().map(|(run, _)| run.clone()).collect();
    let mut reply = clusters(&runs);
    let ledger = propose::base_ledger(&repo.top, &gathered.base)?;
    learned::annotate(&mut reply, &learned::learned_fingerprints(&ledger));
    reply["ok"] = json!(true);
    reply["window"] = json!({"days": window.days, "runs": window.runs, "base": gathered.base});
    reply["runs"] = gathered.counts();
    Ok(reply)
}

/// Whether the host certifies every statement of a run's chain: each commit has a verified
/// signature by an identity inside `domain`. A host failure refuses, so a count never passes
/// on an unchecked chain.
fn certified_identity(
    top: &Path,
    found: &Found,
    host: &dyn adlc_evidence::HostVerifier,
    domain: &adlc_evidence::Domain,
) -> Result<bool, Refusal> {
    let report = adlc_evidence::check_chain_entries_allowed(
        top,
        &found.ticket,
        &adlc_evidence::Verify::Host(host, domain),
        &found.entries,
        adlc_evidence::Allowed {
            express: true,
            policy: true,
            policy_waiver: true,
        },
    );
    match report {
        Ok(report) => Ok(report
            .signatures
            .commits
            .iter()
            .all(|entry| entry.outcome == adlc_evidence::Outcome::Certified)),
        Err(error) => Err(propose::host_refusal(format!(
            "The host could not check the signers of run {}. {}",
            found.ticket, error.message
        ))),
    }
}

struct Found {
    /// The checked chain, so the identity check reads the same bytes.
    entries: Vec<(String, Vec<u8>)>,
    ticket: String,
    certificate: String,
    /// The commit that the certificate certified.
    subject: String,
    time: u64,
    statement: Statement,
    issue: Option<String>,
    /// An earlier review statement in the chain counts judged findings.
    reviewed: bool,
}

/// A run whose chain checks, closes with a passing real `certificate` and merged into `base`.
fn certified_run(top: &Path, base: &str, ticket: &str) -> Option<Found> {
    // Only a ticket id that the core writes: no command word or other text in a ref name.
    if !crate::ids::is_ticket_id(ticket) {
        return None;
    }
    let entries = adlc_evidence::checked_chain(top, ticket).ok()?;
    let statements = entries
        .iter()
        .map(|(commit, bytes)| Some((commit, serde_json::from_slice::<Statement>(bytes).ok()?)))
        .collect::<Option<Vec<_>>>()?;
    let (commit, last) = statements.last()?;
    if last.predicate.step != "certificate"
        || last.predicate.eval
        || last.predicate.result != StepResult::Pass
        || last.predicate.ticket != ticket
    {
        return None;
    }
    let ticket_file = format!("{base}:.adlc/changes/{ticket}/ticket.json");
    let ticket_json = crate::git::git(top, &["cat-file", "blob", &ticket_file]).ok();
    let subject = &last.subject.first()?.digest.git_commit;
    // The run merged: the default branch holds its ticket file. A certified commit that is an
    // ancestor of the default branch is not enough, since a chain that nobody reviewed can name
    // any merged commit. A squash merge keeps the ticket file, not the commit.
    let merged = ticket_json.is_some();
    if !merged {
        return None;
    }
    let issue = ticket_json
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|ticket| {
            let source = &ticket["request"]["source"];
            (source["kind"] == "issue")
                .then(|| source["ref"].as_str().map(str::to_string))
                .flatten()
        })
        .filter(|issue| field_ok(issue));
    let reviewed = statements.iter().any(|(_, st)| {
        matches!(st.predicate.step.as_str(), "review" | "second-opinion")
            && st
                .predicate
                .reviewers
                .iter()
                .any(|r| r.confirmed + r.dismissed > 0)
    });
    let (certificate, time, statement, subject) = (
        (*commit).clone(),
        utc_seconds(&last.predicate.time)?,
        last.clone(),
        subject.clone(),
    );
    Some(Found {
        entries,
        ticket: ticket.into(),
        certificate,
        subject,
        time,
        statement,
        issue,
        reviewed,
    })
}

fn read_record(top: &Path, ticket: &str, entry: &EvidenceRef) -> Option<Record> {
    let bytes = adlc_evidence::read_evidence(top, ticket, entry).ok()??;
    let record: Record = serde_json::from_slice(&bytes).ok()?;
    record.problem().is_none().then_some(record)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_are_parent_folders() {
        assert_eq!(bucket("src/auth/login.rs").as_deref(), Some("src/auth"));
        assert_eq!(bucket("./src/lib.rs").as_deref(), Some("src"));
        assert_eq!(bucket("README.md").as_deref(), Some("."));
        assert_eq!(bucket("src\\win\\a.rs").as_deref(), Some("src/win"));
        assert_eq!(bucket(""), None);
        assert_eq!(bucket("../outside/a.rs"), None);
        assert_eq!(bucket("src/\u{7}/a.rs"), None);
    }

    #[test]
    fn package_buckets_take_the_nearest_package_below_the_root() {
        let packages = |folder: &str| ["crates/core", "web", "."].contains(&folder);
        let at = |path| package_bucket(path, packages);
        assert_eq!(
            at("crates/core/src/deep/a.rs").as_deref(),
            Some("crates/core")
        );
        assert_eq!(at("web/src/app.ts").as_deref(), Some("web"));
        assert_eq!(at("docs/guide/a.md").as_deref(), Some("docs/guide"));
        assert_eq!(at("README.md").as_deref(), Some("."));
        assert_eq!(at("../a.rs"), None);
    }

    #[test]
    fn the_record_schema_admits_no_free_text() {
        let fp = json!({"id":fingerprint_id(Kind::Review, "security", "src", None),
            "kind":"review","category":"security","bucket":"src","check":null,
            "outcome":"confirmed","severity":"high","count":1});
        let parse = |fp: &Value, top: Option<(&str, Value)>| {
            let mut record = json!({"schema": SCHEMA, "fingerprints": [fp]});
            if let Some((key, value)) = top {
                record[key] = value;
            }
            serde_json::from_value::<Record>(record)
                .ok()
                .is_some_and(|record| record.problem().is_none())
        };
        assert!(parse(&fp, None));
        // Only the listed fields: any other field, at either level, is refused.
        for extra in [
            "text",
            "line",
            "findingId",
            "reason",
            "message",
            "path",
            "model",
        ] {
            let mut with = fp.clone();
            with[extra] = json!("Synthetic text");
            assert!(!parse(&with, None), "{extra}");
            assert!(
                !parse(&fp, Some((extra, json!("Synthetic text")))),
                "{extra}"
            );
        }
        // Kind, outcome and severity take enumerated values only.
        for (field, value) in [
            ("kind", "free text"),
            ("outcome", "free text"),
            ("severity", "free text"),
            ("kind", "lint"),
            ("outcome", "accepted"),
        ] {
            let mut with = fp.clone();
            with[field] = json!(value);
            assert!(!parse(&with, None), "{field}={value}");
        }
        // The string fields cannot carry a sentence that hides behind a matching id.
        let mut long = fp.clone();
        long["category"] = json!("x".repeat(MAX_FIELD_BYTES + 1));
        long["id"] = json!(fingerprint_id(
            Kind::Review,
            long["category"].as_str().unwrap(),
            "src",
            None
        ));
        assert!(!parse(&long, None));
        // The listed fields of a fingerprint, and nothing else, as serialized.
        let record: Record =
            serde_json::from_value(json!({"schema": SCHEMA, "fingerprints": [fp]})).unwrap();
        let written = serde_json::to_value(&record).unwrap();
        let keys: Vec<_> = written["fingerprints"][0]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(
            keys,
            [
                "bucket", "category", "check", "count", "id", "kind", "outcome", "severity"
            ]
        );
    }

    /// A host that answers every commit as verified inside the domain.
    struct Verifies;
    impl adlc_evidence::HostVerifier for Verifies {
        fn verify(
            &self,
            sha: &str,
        ) -> Result<adlc_evidence::HostVerification, adlc_evidence::Error> {
            Ok(adlc_evidence::HostVerification {
                sha: sha.into(),
                verified: true,
                reason: "valid".into(),
                committer_email: "dev@example.test".into(),
            })
        }
    }

    #[test]
    fn a_signed_default_branch_counts_only_runs_the_host_certifies() {
        let scratch = crate::testutil::temp_repo("learn-identity");
        let top = scratch.path.as_path();
        let git = |args: &[&str]| crate::git::git(top, args).unwrap();
        std::fs::write(top.join("README.md"), "Synthetic\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "--quiet", "-m", "Base"]);
        let id = crate::ids::new_ticket_id();
        let folder = top.join(".adlc/changes").join(&id);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("ticket.json"), json!({"id": id}).to_string()).unwrap();
        git(&["add", "-A"]);
        git(&["commit", "--quiet", "-m", "Change"]);
        let signals = ["behavior-change".to_string()];
        let report = adlc_evidence::close_run_with_evidence(
            &adlc_evidence::CloseRun {
                repo: top,
                ticket: &id,
                branch: None,
                signals: &signals,
                signer: &adlc_evidence::Signer::Unsigned,
                namespace: adlc_evidence::Namespace::Adlc,
            },
            &[],
        );
        assert_eq!(report.event, "certificate", "{}", report.message);
        git(&["update-ref", "refs/remotes/origin/master", "HEAD"]);
        let window = Window {
            days: DEFAULT_DAYS,
            runs: DEFAULT_RUNS,
            now: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        };
        let asked = std::cell::Cell::new(0);
        let host = || -> Result<Box<dyn adlc_evidence::HostVerifier>, Refusal> {
            asked.set(asked.get() + 1);
            Ok(Box::new(Verifies))
        };
        // Without signing settings, the run counts and no host is made.
        let gathered = gather(top, window, &host).unwrap();
        assert_eq!(gathered.runs.len(), 1);
        assert_eq!(asked.get(), 0);
        // With git signing and a domain, an unsigned chain is not certified, so it does not
        // count, even though the host would verify any signed commit.
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({"signing": {"mode": "git", "emailDomain": "example.test"}}).to_string(),
        )
        .unwrap();
        git(&["add", "-A"]);
        git(&["commit", "--quiet", "-m", "Sign"]);
        git(&["update-ref", "refs/remotes/origin/master", "HEAD"]);
        let gathered = gather(top, window, &host).unwrap();
        assert_eq!(gathered.runs.len(), 0);
        assert_eq!(
            gathered.counts().get("notMergedOrNotCertified"),
            Some(&json!(1))
        );
        assert_eq!(asked.get(), 1);
        // A host that cannot be made refuses: no chain counts unchecked.
        let missing = || -> Result<Box<dyn adlc_evidence::HostVerifier>, Refusal> {
            Err(propose::host_refusal("Synthetic: no token."))
        };
        assert_eq!(
            gather(top, window, &missing).err().unwrap().code,
            "learn-host"
        );
    }

    #[test]
    fn utc_seconds_reads_statement_times() {
        assert_eq!(utc_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(utc_seconds("2000-03-01T00:00:00Z"), Some(951_868_800));
        assert_eq!(utc_seconds("2026-11-12T03:19:09Z"), Some(1_794_453_549));
        assert_eq!(utc_seconds("2026-11-12 03:19:09Z"), None);
        assert_eq!(utc_seconds("t"), None);
    }

    #[test]
    fn a_record_refuses_a_forged_id_and_text_fields() {
        let mut record = record_of(vec![Seen {
            kind: Kind::Review,
            category: "security".into(),
            bucket: "src".into(),
            check: None,
            outcome: Outcome::Confirmed,
            severity: Some(Severity::High),
        }]);
        assert_eq!(record.problem(), None);
        record.fingerprints[0].id = "fp:0000000000000000".into();
        assert!(record.problem().unwrap().contains("id does not match"));
        let mut long = record_of(vec![]);
        assert!(long.problem().unwrap().contains("empty"));
        long.fingerprints = record_of(vec![Seen {
            kind: Kind::MutationSurvivor,
            category: "x".repeat(MAX_FIELD_BYTES + 1),
            bucket: "src".into(),
            check: None,
            outcome: Outcome::Survived,
            severity: None,
        }])
        .fingerprints;
        assert!(long.problem().unwrap().contains("too long"));
    }
}
