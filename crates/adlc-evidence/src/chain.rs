use crate::{
    ChainReport, Digest, Error, PREDICATE_TYPE, STATEMENT_TYPE, Signer, Statement, Subject, Verify,
    git, sha, sign, sign::ApprovalSource, statement,
};
use std::path::Path;

fn invalid(commit: &str, reason: &str) -> Error {
    Error::new(
        format!("Certificate commit {commit}: {reason}."),
        "Restore the original certificate ref, then check the chain again.",
    )
}

/// Whether a statement closes a run's certificate chain.
pub fn closing(step: &str) -> bool {
    matches!(step, "minimal" | "certificate")
}

/// Whether `next` is a certificate for the same patch id as the certificate `previous`
/// closes: a held run reopened after a clean rebase writes a new certificate at the
/// rebased head (contract §6, "`pull-request`: a held pull request").
pub(crate) fn same_patch_certificate(previous: &Statement, next: &Statement) -> bool {
    previous.predicate.step == "certificate"
        && next.predicate.step == "certificate"
        && previous.predicate.result == crate::StepResult::Pass
        && next.predicate.result == crate::StepResult::Pass
        && match (previous.subject.as_slice(), next.subject.as_slice()) {
            ([before], [after]) => {
                before.name == "change"
                    && after.name == "change"
                    && before.digest.patch_id.is_some()
                    && before.digest.patch_id == after.digest.patch_id
            }
            _ => false,
        }
}

/// Whether the last statement closes the chain. An empty chain or an
/// unreadable tip is not closed, so a moved-back tip fails closed.
pub fn closed_tip<B: AsRef<[u8]>>(statements: &[B]) -> bool {
    statements.last().is_some_and(|bytes| {
        serde_json::from_slice::<Statement>(bytes.as_ref())
            .is_ok_and(|st| closing(&st.predicate.step))
    })
}

#[cfg(test)]
thread_local! {
    pub(crate) static CHAIN_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Reads root first. Each commit must have one file and at most one parent.
pub fn read_chain(repo: &Path, ticket: &str) -> Result<Vec<(String, Vec<u8>)>, Error> {
    #[cfg(test)]
    CHAIN_READS.set(CHAIN_READS.get() + 1);
    let reference = git::reference("cert", ticket)?;
    read_chain_at(repo, &reference)
}

/// Reads the chain whose tip the local ref `reference` names, root first, as
/// [`read_chain`] does. A missing ref is an empty chain.
pub(crate) fn read_chain_at(repo: &Path, reference: &str) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let mut tip = git::resolve(repo, reference)?;
    let mut entries = Vec::new();
    while let Some(commit) = tip {
        let raw = git::commit(repo, &commit).map_err(|e| invalid(&commit, &e.message))?;
        let header = raw.split(|b| *b == b'\n').take_while(|s| !s.is_empty());
        let parents: Vec<_> = header
            .filter_map(|line| line.strip_prefix(b"parent "))
            .collect();
        if parents.len() > 1 {
            return Err(invalid(&commit, "a statement cannot have multiple parents"));
        }
        tip = parents
            .first()
            .map(|p| String::from_utf8_lossy(p).into_owned());
        if let Some(bytes) = crate::batch::statement(repo, &commit, &raw) {
            entries.push((commit, bytes?));
            continue;
        }
        let bytes = read_statement(repo, &commit)?;
        entries.push((commit, bytes));
    }
    entries.reverse();
    Ok(entries)
}

/// A cheap mode check for real processes. Append still validates the full chain.
pub fn eval_tip(repo: &Path, ticket: &str) -> Result<bool, Error> {
    let Some(commit) = git::resolve(repo, &git::reference("cert", ticket)?)? else {
        return Ok(false);
    };
    let raw = git::commit(repo, &commit)?;
    let bytes = match crate::batch::statement(repo, &commit, &raw) {
        Some(bytes) => bytes?,
        None => read_statement(repo, &commit)?,
    };
    Ok(statement::decode(&commit, &bytes)?.predicate.eval)
}

pub(crate) fn read_statement(repo: &Path, commit: &str) -> Result<Vec<u8>, Error> {
    let tree = git::uncached(repo, &["ls-tree", "-z", commit], &[])?;
    let files: Vec<_> = tree.split(|b| *b == 0).filter(|s| !s.is_empty()).collect();
    if files.len() != 1
        || !files[0].starts_with(b"100644 blob ")
        || !files[0].ends_with(b"\tstatement.json")
    {
        return Err(invalid(
            commit,
            "the tree must contain only statement.json as a regular file",
        ));
    }
    git::uncached(repo, &["show", &format!("{commit}:statement.json")], &[])
}

/// Checks exact stored bytes and every link. Unsigned mode is not authentication.
pub fn check_chain(repo: &Path, ticket: &str, verify: &Verify) -> Result<ChainReport, Error> {
    check_chain_with_express(repo, ticket, verify, false)
}

pub fn check_chain_with_express(
    repo: &Path,
    ticket: &str,
    verify: &Verify,
    allow_express: bool,
) -> Result<ChainReport, Error> {
    crate::reuse_object_reads(|| {
        let entries = read_chain(repo, ticket)?;
        check_chain_entries_with_express(repo, ticket, verify, &entries, allow_express)
    })
}

/// Checks the captured chain bytes and signatures without rereading the certificate ref.
pub fn check_chain_entries_with_express(
    repo: &Path,
    ticket: &str,
    verify: &Verify,
    entries: &[(String, Vec<u8>)],
    allow_express: bool,
) -> Result<ChainReport, Error> {
    check_chain_entries_with_approvals(repo, ticket, verify, entries, allow_express, false)
}

/// Checks like [`check_chain_entries_with_express`]. `allow_policy` accepts a plan
/// approval by the human gate policy that the base policy allows.
pub fn check_chain_entries_with_approvals(
    repo: &Path,
    ticket: &str,
    verify: &Verify,
    entries: &[(String, Vec<u8>)],
    allow_express: bool,
    allow_policy: bool,
) -> Result<ChainReport, Error> {
    check_chain_entries_allowed(
        repo,
        ticket,
        verify,
        entries,
        crate::Allowed {
            express: allow_express,
            policy: allow_policy,
            policy_waiver: false,
            leader: false,
        },
    )
}

/// Checks like [`check_chain_entries_with_approvals`], with every approval that `allowed`
/// accepts.
pub fn check_chain_entries_allowed(
    repo: &Path,
    ticket: &str,
    verify: &Verify,
    entries: &[(String, Vec<u8>)],
    allowed: crate::Allowed,
) -> Result<ChainReport, Error> {
    check_chain_entries_delegated(repo, ticket, verify, entries, allowed, &[], "")
}

/// Checks like [`check_chain_entries_allowed`]. Each of `delegations` is a delegation of a
/// run signer that the caller found to hold (contract §10, "Delegated run signers"). A
/// statement that the host and the domain do not certify is certified when its signature
/// verifies with a delegated key and [`crate::judge_delegated`] accepts it. `now` is the
/// caller's own clock, a UTC time `YYYY-MM-DDTHH:MM:SSZ`.
pub fn check_chain_entries_delegated(
    repo: &Path,
    ticket: &str,
    verify: &Verify,
    entries: &[(String, Vec<u8>)],
    allowed: crate::Allowed,
    delegations: &[crate::Delegation],
    now: &str,
) -> Result<ChainReport, Error> {
    check_chain_entries_delegated_at(
        repo,
        ticket,
        verify,
        entries,
        allowed,
        delegations,
        now,
        false,
    )
    .map(|(report, _)| report)
}

/// Checks like [`check_chain_entries_delegated`], and returns the newer-writer statements
/// instead of failing on them. The gate still runs its own checks on the statements.
pub fn check_chain_entries_delegated_with_newer(
    repo: &Path,
    ticket: &str,
    verify: &Verify,
    entries: &[(String, Vec<u8>)],
    allowed: crate::Allowed,
    delegations: &[crate::Delegation],
    now: &str,
) -> Result<(ChainReport, Vec<NewerWriterEntry>), Error> {
    check_chain_entries_delegated_at(
        repo,
        ticket,
        verify,
        entries,
        allowed,
        delegations,
        now,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn check_chain_entries_delegated_at(
    repo: &Path,
    ticket: &str,
    verify: &Verify,
    entries: &[(String, Vec<u8>)],
    allowed: crate::Allowed,
    delegations: &[crate::Delegation],
    now: &str,
    allow_newer: bool,
) -> Result<(ChainReport, Vec<NewerWriterEntry>), Error> {
    let newer = if allow_newer {
        check_entries_with_newer(repo, ticket, verify, entries)?
    } else {
        check_entries(repo, ticket, verify, entries)?;
        Vec::new()
    };
    let mut signatures = Vec::new();
    for (index, (commit, bytes)) in entries.iter().enumerate() {
        let st = if allow_newer && newer.iter().any(|entry| entry.index == index + 1) {
            statement_for_gate(commit, bytes)?
        } else {
            statement::decode(commit, bytes)?
        };
        let actor = sign::actor(repo, commit)?;
        if st.predicate.eval != (actor == "eval") {
            return Err(invalid(commit, "the eval marker and actor must agree"));
        }
        let mut delegated = None;
        let outcome = if st.predicate.eval {
            crate::Outcome::Eval
        } else if let Some(refusal) =
            crate::identity::approval_refusal(&st.predicate.step, &actor, allowed)
        {
            refusal
        } else if !sign::has_signature(repo, commit)? {
            crate::Outcome::Unsigned
        } else if let Verify::Host(host, domain) = verify {
            let answer = host.verify(commit)?;
            if answer.sha != *commit {
                return Err(invalid(commit, "host verification SHA does not match"));
            }
            let outcome =
                crate::judge_allowed(&answer, domain, &st.predicate.step, &actor, allowed);
            // Every holding delegation whose key verifies the signature. A run that a newer
            // remote plan approval delegated again holds the same key more than once, and
            // only the newer one may still be before its expiry.
            let verifying: Vec<&crate::Delegation> = if crate::delegable(&outcome) {
                delegations
                    .iter()
                    .filter(|d| crate::signed_by(repo, commit, &d.key))
                    .collect()
            } else {
                Vec::new()
            };
            let source = if verifying.is_empty() {
                None
            } else {
                sign::approval_source(repo, commit)?
            };
            let signed_by = crate::judging_delegation(
                &verifying,
                &st.predicate.step,
                &actor,
                source,
                &st.predicate.time,
                now,
            );
            let (outcome, by) = crate::delegated_outcome(
                outcome,
                signed_by,
                &st.predicate.step,
                &actor,
                source,
                &st.predicate.time,
                now,
            );
            delegated = by;
            outcome
        } else {
            crate::Outcome::EvidenceOnly {
                reason: "identity-not-checked".into(),
            }
        };
        signatures.push(crate::SignatureEntry {
            sha: commit.clone(),
            outcome,
            delegation: delegated,
        });
    }
    let report = ChainReport {
        eval: entries.first().is_some_and(|(_, bytes)| {
            let st = if allow_newer {
                statement_for_gate("", bytes).ok()
            } else {
                statement::decode("", bytes).ok()
            };
            st.is_some_and(|st| st.predicate.eval)
        }),
        signed: !entries.is_empty() && matches!(verify, Verify::AllowedSigners(_)),
        commits: entries.iter().map(|e| e.0.clone()).collect(),
        signatures: crate::SignatureReport::new(signatures),
    };
    Ok((report, newer))
}

/// Reads the chain once and checks it. Callers reuse the returned entries,
/// so a ref swapped after the check is never read unchecked.
/// A ticket without a certificate ref has an empty chain.
pub fn checked_chain(repo: &Path, ticket: &str) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let entries = read_chain(repo, ticket)?;
    check_chain_entries_with_express(repo, ticket, &Verify::Unsigned, &entries, false)?;
    Ok(entries)
}

/// Keeps signal ids from a checked chain, including ids unknown to this version.
/// A ticket without a certificate ref has no chain signals.
pub fn chain_signals(repo: &Path, ticket: &str) -> Result<Vec<String>, Error> {
    entry_signals(&checked_chain(repo, ticket)?)
}

/// Keeps signal ids from entries that `checked_chain` returned.
pub fn entry_signals(entries: &[(String, Vec<u8>)]) -> Result<Vec<String>, Error> {
    let mut signals = Vec::new();
    for (commit, bytes) in entries {
        for id in statement::decode(commit, bytes)?.predicate.signals {
            if !signals.contains(&id) {
                signals.push(id);
            }
        }
    }
    Ok(signals)
}

fn replace_statement_errors(error: &mut Error, entries: &[(String, Vec<u8>)]) {
    for (i, (commit, _)) in entries.iter().enumerate() {
        error.message = error.message.replace(
            &format!("Statement {}:", i + 1),
            &format!("Certificate commit {commit}:"),
        );
    }
}

fn newer_writer_error(index: usize, version: &str) -> Error {
    Error::new(
        format!(
            "newer-writer: Statement {index}: written by adlc-next {version}; this check is adlc-next {}.",
            env!("CARGO_PKG_VERSION")
        ),
        "Update the gate pin to a release that reads the new data, or publish a release that reads it, then check the chain again.",
    )
}

fn check_entries(
    repo: &Path,
    ticket: &str,
    verify: &Verify,
    entries: &[(String, Vec<u8>)],
) -> Result<(), Error> {
    let statements: Vec<_> = entries.iter().map(|(_, bytes)| bytes.clone()).collect();
    let newer = check_statements_detailed(ticket, &statements, None).map_err(|mut error| {
        replace_statement_errors(&mut error, entries);
        error
    })?;
    // A newer writer is reported only after every signature verifies on the raw bytes.
    for (commit, _) in entries {
        sign::verify(repo, commit, verify)?;
    }
    if let Some(first) = newer.first() {
        let mut error = newer_writer_error(first.index, &first.version);
        replace_statement_errors(&mut error, entries);
        return Err(error);
    }
    Ok(())
}

fn check_entries_with_newer(
    repo: &Path,
    ticket: &str,
    verify: &Verify,
    entries: &[(String, Vec<u8>)],
) -> Result<Vec<NewerWriterEntry>, Error> {
    let statements: Vec<_> = entries.iter().map(|(_, bytes)| bytes.clone()).collect();
    let newer = check_statements_detailed(ticket, &statements, None).map_err(|mut error| {
        replace_statement_errors(&mut error, entries);
        error
    })?;
    for (commit, _) in entries {
        sign::verify(repo, commit, verify)?;
    }
    Ok(newer)
}

/// A statement that a newer adlc-next wrote with data this check does not know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewerWriter {
    pub step: String,
    pub version: String,
}

/// One newer-writer statement in a chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewerWriterEntry {
    /// The 1-based statement index used in error messages.
    pub index: usize,
    pub step: String,
    pub version: String,
}

fn newer_writer_version(predicate: &serde_json::Value) -> Option<&str> {
    let version = predicate["tool"]["version"].as_str()?;
    (crate::release::compare_versions(version, env!("CARGO_PKG_VERSION"))
        == Some(std::cmp::Ordering::Greater))
    .then_some(version)
}

fn known_result_str(result: &str) -> bool {
    matches!(result, "pass" | "fail" | "needs-attention" | "not-run")
}

fn unknown_result_value(predicate: &serde_json::Value) -> bool {
    predicate["result"]
        .as_str()
        .is_some_and(|result| !known_result_str(result))
}

fn result_valid(predicate: &serde_json::Value) -> bool {
    match predicate["result"].as_str() {
        Some("pass" | "fail" | "needs-attention") => predicate.get("reason").is_none(),
        Some("not-run") => predicate["reason"]
            .as_str()
            .is_some_and(|reason| !reason.trim().is_empty()),
        _ => false,
    }
}

fn unknown_keys(object: &serde_json::Map<String, serde_json::Value>, known: &[&str]) -> bool {
    object.keys().any(|key| !known.contains(&key.as_str()))
}

/// Whether the statement JSON holds a field that the schema does not know.
fn has_unknown_field(value: &serde_json::Value) -> bool {
    let Some(root) = value.as_object() else {
        return false;
    };
    if unknown_keys(root, &["_type", "subject", "predicateType", "predicate"]) {
        return true;
    }
    if root
        .get("subject")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|subjects| {
            subjects.iter().any(|subject| {
                let Some(subject) = subject.as_object() else {
                    return false;
                };
                unknown_keys(subject, &["name", "digest"])
                    || subject
                        .get("digest")
                        .and_then(serde_json::Value::as_object)
                        .is_some_and(|digest| {
                            unknown_keys(digest, &["gitCommit", "gitTree", "patchId"])
                        })
            })
        })
    {
        return true;
    }
    let Some(predicate) = root.get("predicate").and_then(serde_json::Value::as_object) else {
        return false;
    };
    if unknown_keys(
        predicate,
        &[
            "ticket",
            "step",
            "eval",
            "result",
            "reason",
            "signals",
            "reviewers",
            "missingCapabilities",
            "evidence",
            "tool",
            "previous",
            "time",
        ],
    ) {
        return true;
    }
    if predicate
        .get("reviewers")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|reviewers| {
            reviewers.iter().any(|reviewer| {
                reviewer.as_object().is_some_and(|reviewer| {
                    unknown_keys(
                        reviewer,
                        &[
                            "id",
                            "model",
                            "confirmed",
                            "dismissed",
                            "needsPerson",
                            "followUps",
                        ],
                    )
                })
            })
        })
    {
        return true;
    }
    if predicate
        .get("evidence")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|evidence| {
            evidence.iter().any(|entry| {
                entry
                    .as_object()
                    .is_some_and(|entry| unknown_keys(entry, &["name", "digest"]))
            })
        })
    {
        return true;
    }
    predicate
        .get("tool")
        .and_then(serde_json::Value::as_object)
        .is_some_and(|tool| unknown_keys(tool, &["version", "policy", "build"]))
}

/// Whether `value` is a newer-writer statement. The flag is true when its result is an
/// unknown string; a missing, null or non-string result is not unknown data.
fn newer_kind(value: &serde_json::Value) -> Option<bool> {
    let predicate = value.get("predicate")?;
    newer_writer_version(predicate)?;
    let unknown_result = unknown_result_value(predicate);
    if !unknown_result && !result_valid(predicate) {
        return None;
    }
    (unknown_result || has_unknown_field(value)).then_some(unknown_result)
}

/// A JSON value that keeps its object member order, so the exact bytes can be checked.
#[derive(Clone)]
enum Ordered {
    Null,
    Bool(bool),
    Number(serde_json::Number),
    String(String),
    Array(Vec<Ordered>),
    Object(Vec<(String, Ordered)>),
}

impl serde::Serialize for Ordered {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::{SerializeMap, SerializeSeq};
        match self {
            Self::Null => serializer.serialize_unit(),
            Self::Bool(value) => serializer.serialize_bool(*value),
            Self::Number(number) => number.serialize(serializer),
            Self::String(text) => serializer.serialize_str(text),
            Self::Array(items) => {
                let mut sequence = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    sequence.serialize_element(item)?;
                }
                sequence.end()
            }
            Self::Object(entries) => {
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (key, value) in entries {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
        }
    }
}

impl<'de> serde::Deserialize<'de> for Ordered {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::{MapAccess, SeqAccess, Visitor};
        struct OrderedVisitor;
        impl<'de> Visitor<'de> for OrderedVisitor {
            type Value = Ordered;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a JSON value")
            }
            fn visit_bool<E>(self, value: bool) -> Result<Ordered, E> {
                Ok(Ordered::Bool(value))
            }
            fn visit_i64<E>(self, value: i64) -> Result<Ordered, E> {
                Ok(Ordered::Number(value.into()))
            }
            fn visit_u64<E>(self, value: u64) -> Result<Ordered, E> {
                Ok(Ordered::Number(value.into()))
            }
            fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<Ordered, E> {
                serde_json::Number::from_f64(value)
                    .map(Ordered::Number)
                    .ok_or_else(|| E::custom("invalid JSON number"))
            }
            fn visit_str<E>(self, value: &str) -> Result<Ordered, E> {
                Ok(Ordered::String(value.into()))
            }
            fn visit_string<E>(self, value: String) -> Result<Ordered, E> {
                Ok(Ordered::String(value))
            }
            fn visit_unit<E>(self) -> Result<Ordered, E> {
                Ok(Ordered::Null)
            }
            fn visit_none<E>(self) -> Result<Ordered, E> {
                Ok(Ordered::Null)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Ordered, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = sequence.next_element()? {
                    items.push(item);
                }
                Ok(Ordered::Array(items))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Ordered, A::Error> {
                let mut entries: Vec<(String, Ordered)> = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    if entries.iter().any(|(seen, _)| *seen == key) {
                        return Err(serde::de::Error::custom("duplicate object key"));
                    }
                    let value = map.next_value()?;
                    entries.push((key, value));
                }
                Ok(Ordered::Object(entries))
            }
        }
        deserializer.deserialize_any(OrderedVisitor)
    }
}

fn filter_ordered_object(value: Ordered, keep: &[&str]) -> Ordered {
    match value {
        Ordered::Object(entries) => Ordered::Object(
            entries
                .into_iter()
                .filter(|(key, _)| keep.contains(&key.as_str()))
                .collect(),
        ),
        other => other,
    }
}

fn sanitize_subjects(value: Ordered) -> Ordered {
    match value {
        Ordered::Array(items) => Ordered::Array(
            items
                .into_iter()
                .map(|item| match item {
                    Ordered::Object(entries) => Ordered::Object(
                        entries
                            .into_iter()
                            .filter_map(|(key, value)| match key.as_str() {
                                "name" => Some((key, value)),
                                "digest" => Some((
                                    key,
                                    filter_ordered_object(
                                        value,
                                        &["gitCommit", "gitTree", "patchId"],
                                    ),
                                )),
                                _ => None,
                            })
                            .collect(),
                    ),
                    other => other,
                })
                .collect(),
        ),
        other => other,
    }
}

fn sanitize_reviewers(value: Ordered) -> Ordered {
    match value {
        Ordered::Array(items) => Ordered::Array(
            items
                .into_iter()
                .map(|item| {
                    filter_ordered_object(
                        item,
                        &[
                            "id",
                            "model",
                            "confirmed",
                            "dismissed",
                            "needsPerson",
                            "followUps",
                        ],
                    )
                })
                .collect(),
        ),
        other => other,
    }
}

fn sanitize_evidence(value: Ordered) -> Ordered {
    match value {
        Ordered::Array(items) => Ordered::Array(
            items
                .into_iter()
                .map(|item| filter_ordered_object(item, &["name", "digest"]))
                .collect(),
        ),
        other => other,
    }
}

fn sanitize_predicate(value: Ordered, unknown_result: bool) -> Ordered {
    let Ordered::Object(entries) = value else {
        return value;
    };
    Ordered::Object(
        entries
            .into_iter()
            .filter_map(|(key, value)| match key.as_str() {
                "ticket"
                | "step"
                | "eval"
                | "signals"
                | "missingCapabilities"
                | "previous"
                | "time" => Some((key, value)),
                "result" => Some((
                    key,
                    if unknown_result {
                        Ordered::String("pass".into())
                    } else {
                        value
                    },
                )),
                "reason" => (!unknown_result).then_some((key, value)),
                "reviewers" => Some((key, sanitize_reviewers(value))),
                "evidence" => Some((key, sanitize_evidence(value))),
                "tool" => Some((
                    key,
                    filter_ordered_object(value, &["version", "policy", "build"]),
                )),
                _ => None,
            })
            .collect(),
    )
}

fn sanitize_root(value: Ordered, unknown_result: bool) -> Ordered {
    let Ordered::Object(entries) = value else {
        return value;
    };
    Ordered::Object(
        entries
            .into_iter()
            .filter_map(|(key, value)| match key.as_str() {
                "_type" | "predicateType" => Some((key, value)),
                "subject" => Some((key, sanitize_subjects(value))),
                "predicate" => Some((key, sanitize_predicate(value, unknown_result))),
                _ => None,
            })
            .collect(),
    )
}

enum NewerFormatError {
    Shape,
    Bytes,
}

/// Checks the known fields and exact bytes of a newer-writer statement, and decodes its
/// known fields. An unknown result is replaced by a passing result for the known-field check.
fn validate_newer(bytes: &[u8], unknown_result: bool) -> Result<Statement, NewerFormatError> {
    let Some(raw) = bytes.strip_suffix(b"\n") else {
        return Err(NewerFormatError::Bytes);
    };
    let ordered: Ordered = serde_json::from_slice(raw).map_err(|_| NewerFormatError::Bytes)?;
    let reserialized = serde_json::to_vec(&ordered).map_err(|_| NewerFormatError::Bytes)?;
    if reserialized != raw {
        return Err(NewerFormatError::Bytes);
    }
    let sanitized = sanitize_root(ordered, unknown_result);
    let sanitized_bytes = serde_json::to_vec(&sanitized).map_err(|_| NewerFormatError::Shape)?;
    let sanitized_value: serde_json::Value =
        serde_json::from_slice(&sanitized_bytes).map_err(|_| NewerFormatError::Shape)?;
    let statement: Statement =
        serde_json::from_value(sanitized_value).map_err(|_| NewerFormatError::Shape)?;
    let canonical = statement::encode(&statement).map_err(|_| NewerFormatError::Shape)?;
    if canonical.strip_suffix(b"\n") != Some(sanitized_bytes.as_slice()) {
        return Err(NewerFormatError::Bytes);
    }
    Ok(statement)
}

/// Decodes a statement for the gate. A newer-writer statement decodes its known fields.
pub fn statement_for_gate(commit: &str, bytes: &[u8]) -> Result<Statement, Error> {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return statement::decode(commit, bytes);
    };
    let Some(unknown_result) = newer_kind(&value) else {
        return statement::decode(commit, bytes);
    };
    validate_newer(bytes, unknown_result).map_err(|error| match error {
        NewerFormatError::Shape => invalid(commit, "statement fields do not match the schema"),
        NewerFormatError::Bytes => invalid(
            commit,
            "statement bytes are not canonical JSON followed by one newline",
        ),
    })
}

/// Returns the step and writer version of `bytes` when it is a statement that a newer
/// adlc-next wrote with an unknown result or field.
pub fn newer_writer(bytes: &[u8]) -> Option<NewerWriter> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let unknown_result = newer_kind(&value)?;
    let statement = validate_newer(bytes, unknown_result).ok()?;
    let version = newer_writer_version(&value["predicate"])?;
    Some(NewerWriter {
        step: statement.predicate.step,
        version: version.to_string(),
    })
}

/// Checks stored bytes, shape, links and an optional expected subject without git.
pub fn check_statements(
    ticket: &str,
    statements: &[Vec<u8>],
    head: Option<&Digest>,
) -> Result<(), Error> {
    match check_statements_detailed(ticket, statements, head)?.first() {
        Some(entry) => Err(newer_writer_error(entry.index, &entry.version)),
        None => Ok(()),
    }
}

fn check_statements_detailed(
    ticket: &str,
    statements: &[Vec<u8>],
    head: Option<&Digest>,
) -> Result<Vec<NewerWriterEntry>, Error> {
    let mut previous: Option<String> = None;
    let mut previous_step: Option<String> = None;
    // Whether the preceding statement was a newer-writer statement, whose step is unknown.
    let mut previous_newer = false;
    let mut eval = None;
    // The step and stored-bytes digest of each earlier not-run statement.
    let mut not_run: Vec<(String, String)> = Vec::new();
    // Whether a passing plan approval came earlier in the chain.
    let mut approved = false;
    let mut newer_writer: Vec<NewerWriterEntry> = Vec::new();
    for (i, bytes) in statements.iter().enumerate() {
        let invalid = |outcome: &str, reason: &str| {
            Error::new(
                format!("{outcome}: Statement {}: {reason}.", i + 1),
                "Restore the original certificate ref, then check the chain again.",
            )
        };
        let value: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|_| invalid("not-canonical", "statement is not valid JSON"))?;
        if value["_type"] != STATEMENT_TYPE || value["predicateType"] != PREDICATE_TYPE {
            return Err(invalid("wrong-type", "statement type does not match"));
        }
        let predicate = &value["predicate"];
        if predicate["ticket"] != ticket {
            return Err(invalid("wrong-ticket", "statement ticket does not match"));
        }
        let writer_version = newer_writer_version(predicate).map(str::to_owned);
        let is_newer = writer_version.is_some();
        let valid_result = result_valid(predicate);
        let unknown_result = is_newer && unknown_result_value(predicate);
        if !valid_result && !unknown_result {
            return Err(invalid(
                "bad-result",
                "only not-run requires a non-empty reason; use a known result",
            ));
        }
        let subjects: Vec<Subject> =
            serde_json::from_value(value["subject"].clone()).map_err(|_| {
                invalid(
                    "bad-subject",
                    "subject must name one change with hex digests",
                )
            })?;
        let hex = |text: &str| {
            !text.is_empty()
                && text
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        };
        let oid = crate::object_id;
        if subjects.len() != 1
            || subjects[0].name != "change"
            || !oid(&subjects[0].digest.git_commit)
            || !oid(&subjects[0].digest.git_tree)
            || subjects[0]
                .digest
                .patch_id
                .as_deref()
                .is_some_and(|id| !hex(id))
        {
            return Err(invalid(
                "bad-subject",
                "subject must name one change with hex digests",
            ));
        }
        let check_link = |predicate: &serde_json::Value| -> Result<(), Error> {
            let raw_previous = predicate.get("previous");
            let matches = match (&previous, raw_previous) {
                (None, None) => true,
                (None, Some(value)) => value.is_null(),
                (Some(expected), Some(value)) => value.as_str() == Some(expected),
                (Some(_), None) => false,
            };
            if !matches {
                return Err(invalid(
                    "broken-chain",
                    "previous does not match the preceding statement's SHA-256",
                ));
            }
            if head.is_some_and(|head| subjects[0].digest != *head) {
                return Err(invalid(
                    "wrong-subject",
                    "subject does not match the expected head",
                ));
            }
            Ok(())
        };
        let newer_known = is_newer && !unknown_result && has_unknown_field(&value);
        let newer_statement = is_newer && (unknown_result || has_unknown_field(&value));
        let st: Statement = if newer_statement {
            // Known fields and formatting must still hold; an unknown result is not decoded.
            let st = validate_newer(bytes, unknown_result).map_err(|error| match error {
                NewerFormatError::Shape => {
                    invalid("not-canonical", "statement fields do not match the schema")
                }
                NewerFormatError::Bytes => invalid(
                    "not-canonical",
                    "statement bytes are not canonical JSON followed by one newline",
                ),
            })?;
            if eval.is_some_and(|eval| eval != st.predicate.eval) {
                return Err(invalid(
                    "mixed-eval-chain",
                    "a chain must be all eval or all real",
                ));
            }
            eval = Some(st.predicate.eval);
            check_link(predicate)?;
            if unknown_result {
                newer_writer.push(NewerWriterEntry {
                    index: i + 1,
                    step: st.predicate.step,
                    version: writer_version.clone().unwrap_or_default(),
                });
                previous = Some(sha::digest(bytes));
                previous_step = None;
                previous_newer = true;
                continue;
            }
            st
        } else {
            let st: Statement =
                serde_json::from_value::<Statement>(value.clone()).map_err(|_| {
                    invalid("not-canonical", "statement fields do not match the schema")
                })?;
            if eval.is_some_and(|eval| eval != st.predicate.eval) {
                return Err(invalid(
                    "mixed-eval-chain",
                    "a chain must be all eval or all real",
                ));
            }
            eval = Some(st.predicate.eval);
            if statement::encode(&st)? != *bytes {
                return Err(invalid(
                    "not-canonical",
                    "statement bytes are not canonical JSON followed by one newline",
                ));
            }
            if head.is_some_and(|head| subjects[0].digest != *head) {
                return Err(invalid(
                    "wrong-subject",
                    "subject does not match the expected head",
                ));
            }
            if st.predicate.previous != previous {
                return Err(invalid(
                    "broken-chain",
                    "previous does not match the preceding statement's SHA-256",
                ));
            }
            st
        };
        if st
            .predicate
            .evidence
            .iter()
            .any(|entry| entry.name == crate::MUTATION_TOOL_ERROR_EVIDENCE)
            && !crate::mutation_tool_error::valid_reference(&st)
        {
            return Err(invalid(
                "bad-result",
                "mutation-tool-error requires one reference on the matching not-run mutation statement without passing mutation evidence",
            ));
        }
        if st
            .predicate
            .evidence
            .iter()
            .any(|entry| entry.name == crate::BASE_FAILURES_EVIDENCE)
            && !crate::base_failures::valid_reference(&st)
        {
            return Err(invalid(
                "bad-result",
                "base-test-failures requires one reference on a passing build or static-checks statement, or a failing mutation statement",
            ));
        }
        if st
            .predicate
            .evidence
            .iter()
            .any(|entry| entry.name == crate::KNOWN_BASE_FAILURES_EVIDENCE)
            && !crate::known_base_failures::valid_reference(&st)
        {
            return Err(invalid(
                "bad-result",
                "known-base-failures requires one reference on a passing build or static-checks statement, or a failing mutation statement",
            ));
        }
        if st
            .predicate
            .evidence
            .iter()
            .any(|entry| entry.name == crate::CONTINUED_FAILURE_EVIDENCE)
            && !crate::continued_failure::valid_reference(&st)
        {
            return Err(invalid(
                "bad-result",
                "build-failure-continued requires one reference on a failing build or mutation statement",
            ));
        }
        if st.predicate.step == crate::WAIVER_STEP {
            let binds = crate::waived(&st.predicate.evidence).is_some_and(|(step, digest)| {
                not_run.iter().any(|(s, d)| s == step && d == digest)
            });
            if st.predicate.result != crate::StepResult::Pass || !binds {
                return Err(invalid(
                    "bad-waiver",
                    "a not-run-waiver must pass and name one earlier not-run statement as waived:<step>",
                ));
            }
        }
        if !newer_statement && matches!(st.predicate.result, crate::StepResult::NotRun { .. }) {
            not_run.push((st.predicate.step.clone(), sha::digest(bytes)));
        }
        if st.predicate.step == crate::FEEDBACK_ROUND_STEP
            && (previous_step.as_deref() != Some("certificate")
                || st.predicate.result != crate::StepResult::Pass
                || !crate::feedback_round_evidence(&st.predicate.evidence))
        {
            return Err(invalid(
                "bad-feedback-round",
                "a feedback-round must pass, directly follow a certificate and carry one feedback-round evidence entry",
            ));
        }
        if st.predicate.step == crate::RESOLUTION_STEP
            && (previous_step.as_deref() != Some("certificate")
                || st.predicate.result != crate::StepResult::Pass
                || !crate::resolution_evidence(&st.predicate.evidence))
        {
            return Err(invalid(
                "bad-resolution",
                "a resolution must pass, directly follow a certificate and carry one resolution evidence entry",
            ));
        }
        // A move onto a newer base follows a plan approval and opens no closed chain.
        if st.predicate.step == crate::BASE_MOVE_STEP
            && (st.predicate.result != crate::StepResult::Pass
                || !crate::base_move_evidence(&st.predicate.evidence)
                || !approved
                || previous_newer
                || previous_step.as_deref().is_some_and(closing))
        {
            return Err(invalid(
                "bad-base-move",
                "a base-move must pass, follow a passing plan-approval, precede no closed chain and carry one base-move evidence entry",
            ));
        }
        if !newer_statement
            && st.predicate.step == "plan-approval"
            && st.predicate.result == crate::StepResult::Pass
        {
            approved = true;
        }
        // Only a feedback round, a resolution round or a certificate for the same patch id
        // may follow a certificate; it must follow it directly.
        if closing(&st.predicate.step) && i + 1 != statements.len() {
            let follows = st.predicate.step == "certificate"
                && serde_json::from_slice::<serde_json::Value>(&statements[i + 1])
                    .ok()
                    .is_some_and(|next_value| {
                        newer_kind(&next_value).is_none()
                            && serde_json::from_value::<Statement>(next_value).is_ok_and(|next| {
                                crate::reopens(&next.predicate.step)
                                    || same_patch_certificate(&st, &next)
                            })
                    });
            if !follows {
                return Err(invalid(
                    "closing-not-last",
                    "a closing statement must be last, unless a feedback-round, a resolution or a certificate for the same patch id follows a certificate",
                ));
            }
        }
        if newer_known {
            newer_writer.push(NewerWriterEntry {
                index: i + 1,
                step: st.predicate.step.clone(),
                version: writer_version.clone().unwrap_or_default(),
            });
        }
        if newer_statement {
            previous_step = None;
            previous_newer = true;
        } else {
            previous_step = Some(st.predicate.step.clone());
            previous_newer = false;
        }
        previous = Some(sha::digest(bytes));
    }
    Ok(newer_writer)
}

/// Appends with compare-and-swap; it never changes HEAD, the index or files.
pub fn append(repo: &Path, ticket: &str, st: Statement, signer: &Signer) -> Result<String, Error> {
    append_actor(repo, ticket, st, signer, "run", None, true)
}

/// Stages a statement locally for publication with the rest of a step's refs.
pub fn append_local(
    repo: &Path,
    ticket: &str,
    st: Statement,
    signer: &Signer,
) -> Result<String, Error> {
    append_actor(repo, ticket, st, signer, "run", None, false)
}

/// Stages a real express approval for publication with the rest of the step.
pub fn append_express(
    repo: &Path,
    ticket: &str,
    st: Statement,
    signer: &Signer,
) -> Result<String, Error> {
    if st.predicate.step != "plan-approval"
        || st.predicate.result != crate::StepResult::Pass
        || st.predicate.eval
        || matches!(signer, Signer::Eval { .. })
    {
        return Err(Error::new(
            "Express statements are only passing real plan approvals.",
            "Use append_local for other engine statements.",
        ));
    }
    append_actor(repo, ticket, st, signer, "express", None, false)
}

/// Stages a real plan approval that an opted-in leader chat gave in the owner's place
/// (contract §12, "Leader answers"). It carries `Adlc-Actor: leader`, never `person`, and the
/// run's signer signs it. The gate accepts it only where the trusted base allows leader
/// answers.
pub fn append_leader(
    repo: &Path,
    ticket: &str,
    st: Statement,
    signer: &Signer,
) -> Result<String, Error> {
    if st.predicate.step != "plan-approval"
        || st.predicate.result != crate::StepResult::Pass
        || st.predicate.eval
        || matches!(signer, Signer::Eval { .. })
    {
        return Err(Error::new(
            "Leader statements are only passing real plan approvals.",
            "Use append_local for other engine statements.",
        ));
    }
    append_actor(repo, ticket, st, signer, "leader", None, false)
}

/// Stages a real plan approval or waiver that the human gate policy decided (contract
/// §9.3). It carries `Adlc-Actor: policy` and `Adlc-Approver: <approver>`, never `person`.
/// A policy waiver always names the model approver: only a person's grant opens it.
pub fn append_policy(
    repo: &Path,
    ticket: &str,
    st: Statement,
    signer: &Signer,
    approver: sign::Approver,
) -> Result<String, Error> {
    let shape = match st.predicate.step.as_str() {
        "plan-approval" => true,
        crate::WAIVER_STEP => approver == sign::Approver::Model,
        _ => false,
    };
    if !shape
        || st.predicate.result != crate::StepResult::Pass
        || st.predicate.eval
        || matches!(signer, Signer::Eval { .. })
    {
        return Err(Error::new(
            "Policy statements are only passing real plan approvals, and waivers that the model approver approved.",
            "Use append_local for other engine statements.",
        ));
    }
    append_actor_by(
        repo,
        ticket,
        st,
        signer,
        "policy",
        None,
        Some(approver),
        false,
    )
}

/// Appends a person's waiver of a not-run step from the terminal. Eval runs
/// write their waiver with `append_local` and the eval signer.
pub fn append_waiver(
    repo: &Path,
    ticket: &str,
    st: Statement,
    signer: &Signer,
) -> Result<String, Error> {
    if st.predicate.step != crate::WAIVER_STEP
        || st.predicate.result != crate::StepResult::Pass
        || st.predicate.eval
        || matches!(signer, Signer::Eval { .. })
    {
        return Err(Error::new(
            "Waiver statements are only passing real not-run-waiver statements.",
            "Use append_local with the eval signer for an eval waiver.",
        ));
    }
    append_actor(
        repo,
        ticket,
        st,
        signer,
        "person",
        Some(ApprovalSource::Terminal),
        true,
    )
}

/// Appends a person's feedback-round statement after the run's certificate, from
/// the terminal or from the owner's remote decision (`source`). It reopens the closed
/// chain for one more round of checked steps and a new certificate. It stays local
/// until the run publishes its refs.
pub fn append_feedback_round(
    repo: &Path,
    ticket: &str,
    st: Statement,
    signer: &Signer,
    source: ApprovalSource,
) -> Result<String, Error> {
    if st.predicate.step != crate::FEEDBACK_ROUND_STEP
        || st.predicate.result != crate::StepResult::Pass
        || st.predicate.eval
        || matches!(signer, Signer::Eval { .. })
    {
        return Err(Error::new(
            "Feedback-round statements are only passing real feedback-round statements.",
            "Ask the owner to say in chat which items to address, so that the agent relays their words, or to confirm kind reopen on ADLC's page in an OpenCode chat. adlc-next reopen in a terminal is the last route.",
        ));
    }
    append_actor(repo, ticket, st, signer, "person", Some(source), false)
}

/// Appends a person's `base-move` statement from the terminal (contract 7.1, "Move an
/// approved run onto a newer base"). It stays local until the run publishes its refs.
pub fn append_base_move(
    repo: &Path,
    ticket: &str,
    st: Statement,
    signer: &Signer,
) -> Result<String, Error> {
    if st.predicate.step != crate::BASE_MOVE_STEP
        || st.predicate.result != crate::StepResult::Pass
        || st.predicate.eval
        || matches!(signer, Signer::Eval { .. })
    {
        return Err(Error::new(
            "Base-move statements are only passing real base-move statements.",
            "Ask the owner to confirm kind move on ADLC's page in an OpenCode chat, or to run adlc-next move in a terminal.",
        ));
    }
    append_actor(
        repo,
        ticket,
        st,
        signer,
        "person",
        Some(ApprovalSource::Terminal),
        false,
    )
}

/// The terminal approval boundary uses `person`; the engine always uses `append`.
pub fn append_person(
    repo: &Path,
    ticket: &str,
    st: Statement,
    signer: &Signer,
) -> Result<String, Error> {
    append_person_from(repo, ticket, st, signer, ApprovalSource::Terminal)
}

/// A person approval from `source`. When the same person already approved the
/// same plan, the existing statement stays, with its first source.
pub fn append_person_from(
    repo: &Path,
    ticket: &str,
    st: Statement,
    signer: &Signer,
    source: ApprovalSource,
) -> Result<String, Error> {
    append_person_with(repo, ticket, st, signer, source, true)
}

/// Records a person approval as [`append_person_from`] does, without publishing it. The
/// caller publishes through the run's own namespace, which may be the branch mirror.
pub fn append_person_local(
    repo: &Path,
    ticket: &str,
    st: Statement,
    signer: &Signer,
    source: ApprovalSource,
) -> Result<String, Error> {
    append_person_with(repo, ticket, st, signer, source, false)
}

fn append_person_with(
    repo: &Path,
    ticket: &str,
    st: Statement,
    signer: &Signer,
    source: ApprovalSource,
    publish: bool,
) -> Result<String, Error> {
    if st.predicate.step != "plan-approval" {
        return Err(Error::new(
            "Person statements are only plan approvals.",
            "Use append for engine statements.",
        ));
    }
    let entries = read_chain(repo, ticket)?;
    check_entries(repo, ticket, &Verify::Unsigned, &entries)?;
    if let Some((commit, bytes)) = entries.last() {
        let last = statement::decode(commit, bytes)?;
        if last.predicate.step == "plan-approval"
            && last.predicate.result == crate::StepResult::Pass
            && st.predicate.result == crate::StepResult::Pass
            && st.predicate.ticket == ticket
            && st._type == STATEMENT_TYPE
            && st.predicate_type == PREDICATE_TYPE
            && last.subject == st.subject
            // The same plan and the same checks: approved-checks binds them too.
            && statement::approval_evidence(&st.predicate.evidence).is_some()
            && last.predicate.evidence == st.predicate.evidence
            // The same signals: an approval records the signals it covered.
            && last.predicate.signals == st.predicate.signals
            && sign::actor(repo, commit)? == "person"
            && same_person(repo, commit)?
            && (!matches!(signer, Signer::Git | Signer::RunKey { .. })
                || sign::signed_or_fell_back(repo, commit)?)
        {
            if publish {
                crate::publish(repo, ticket)?;
            }
            return Ok(commit.clone());
        }
    }
    append_actor(repo, ticket, st, signer, "person", Some(source), publish)
}

fn same_person(repo: &Path, commit: &str) -> Result<bool, Error> {
    let identity = git::text(repo, &["var", "GIT_COMMITTER_IDENT"], &[])?;
    let stored = git::text(repo, &["show", "-s", "--format=%cn <%ce>", commit], &[])?;
    Ok(identity
        .rsplit_once('>')
        .is_some_and(|(person, _)| format!("{person}>") == stored))
}

fn append_actor(
    repo: &Path,
    ticket: &str,
    st: Statement,
    signer: &Signer,
    actor: &str,
    source: Option<ApprovalSource>,
    publish: bool,
) -> Result<String, Error> {
    append_actor_by(repo, ticket, st, signer, actor, source, None, publish)
}

/// One statement is one local write: its git writes share one read of the identity and
/// signing settings, and it reads the chain's objects through one batch, as a request
/// does. Inside a request, both scopes are the request's own.
#[allow(clippy::too_many_arguments)]
fn append_actor_by(
    repo: &Path,
    ticket: &str,
    st: Statement,
    signer: &Signer,
    actor: &str,
    source: Option<ApprovalSource>,
    approver: Option<sign::Approver>,
    publish: bool,
) -> Result<String, Error> {
    crate::memo::reuse_writes(|| {
        crate::reuse_object_reads(|| {
            append_statement(repo, ticket, st, signer, actor, source, approver, publish)
        })
    })
}

#[allow(clippy::too_many_arguments)]
fn append_statement(
    repo: &Path,
    ticket: &str,
    mut st: Statement,
    signer: &Signer,
    actor: &str,
    source: Option<ApprovalSource>,
    approver: Option<sign::Approver>,
    publish: bool,
) -> Result<String, Error> {
    st.predicate.eval = matches!(signer, Signer::Eval { .. });
    let actor = if st.predicate.eval { "eval" } else { actor };
    // Only a person, an eval policy in an eval run, or the human gate policy after the
    // model approver under a person's grant waives a not-run step. The gate checks the
    // policy's waiver against the base policy and the grant (contract §10).
    let policy_waiver = actor == "policy" && approver == Some(sign::Approver::Model);
    if st.predicate.step == crate::WAIVER_STEP
        && !matches!(actor, "person" | "eval")
        && !policy_waiver
    {
        return Err(Error::new(
            "Only a person can waive a not-run step.",
            "Only the owner signs a waiver, with adlc-next approve --waive <step> in their terminal. Their answer continue to the not-run question lets the run go on, but signs nothing, and the gate still reports the step as not run.",
        ));
    }
    // Only a person moves an approved run onto a newer base.
    if st.predicate.step == crate::BASE_MOVE_STEP && actor != "person" {
        return Err(Error::new(
            "Only a person can move an approved run onto a newer base.",
            "Ask the owner to confirm kind move on ADLC's page in an OpenCode chat, or to run adlc-next move in a terminal.",
        ));
    }
    // Only a person reopens a certified run for a feedback round.
    if st.predicate.step == crate::FEEDBACK_ROUND_STEP && actor != "person" {
        return Err(Error::new(
            "Only a person can open a feedback round.",
            "Ask the owner to say in chat which items to address, so that the agent relays their words, or to confirm kind reopen on ADLC's page in an OpenCode chat. adlc-next reopen in a terminal is the last route.",
        ));
    }
    let reference = git::reference("cert", ticket)?;
    if st._type != STATEMENT_TYPE
        || st.predicate_type != PREDICATE_TYPE
        || st.predicate.ticket != ticket
    {
        return Err(Error::new(
            "Statement type or ticket does not match.",
            "Use the statement v1 types and the run's ticket, then retry.",
        ));
    }
    let entries = read_chain(repo, ticket)?;
    check_entries(repo, ticket, &Verify::Unsigned, &entries)?;
    let parent = entries.last().map(|e| e.0.as_str());
    if let Some((commit, bytes)) = entries.last() {
        let last = statement::decode(commit, bytes)?;
        let continues = last.predicate.step == "certificate"
            && (crate::reopens(&st.predicate.step) || same_patch_certificate(&last, &st));
        if closing(&last.predicate.step) && !continues {
            return Err(invalid(
                commit,
                "the run is already closed; start a new run for another change",
            ));
        }
    }
    st.predicate.previous = entries.last().map(|e| sha::digest(&e.1));
    let bytes = statement::encode(&st)?;
    let mut statements: Vec<_> = entries.iter().map(|e| e.1.clone()).collect();
    statements.push(bytes.clone());
    check_statements(ticket, &statements, None)?;
    let blob = git::blob(repo, &bytes)?;
    let tree = git::tree(
        repo,
        format!("100644 blob {blob}\tstatement.json\0").as_bytes(),
    )?;
    // Once git could not sign a statement of this chain, the rest of the run is unsigned
    // too: it is not certified either way, and a broken signer would fail every write.
    let mut fell_back = false;
    if matches!(signer, Signer::Git) {
        for (commit, _) in &entries {
            if sign::signing_fell_back(repo, commit)? {
                fell_back = true;
                break;
            }
        }
    }
    let commit = sign::commit_or_unsigned(
        repo,
        &tree,
        parent,
        &format!("Record {}", st.predicate.step),
        signer,
        actor,
        source,
        approver,
        fell_back,
    )?;
    if matches!(actor, "person" | "express" | "policy" | "leader")
        && matches!(signer, Signer::Git | Signer::RunKey { .. })
        && !sign::signed_or_fell_back(repo, &commit)?
    {
        let (who, retry) = match actor {
            "person" => ("person", "approve again"),
            "policy" => ("policy", "done again"),
            "leader" => ("leader", "send the leader answer again"),
            _ => ("express", "done again"),
        };
        return Err(Error::new(
            format!("The {who} approval does not carry one OpenPGP or SSH signature header."),
            format!(
                "Use an OpenPGP or SSH signing key (gpg.format openpgp or ssh), then run {retry}."
            ),
        ));
    }
    git::update(repo, &reference, &commit, parent)?;
    // Local-only repositories retain their refs. Publication retry policy belongs
    // to the run lifecycle; never roll back a statement after a failed push.
    if publish {
        crate::publish(repo, ticket)?;
    }
    Ok(commit)
}
