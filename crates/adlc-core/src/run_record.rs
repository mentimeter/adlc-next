//! ADLC-owned record of a run's decisions (contract 7.2, "The run record").
//!
//! The record is derived from the answers in run state. Agents never write it.
use crate::refusal::Refusal;
use crate::state::{Answer, AnswerBy, RunState, RunStatus};
use adlc_evidence::run_data::RUN_RECORD;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::Path;

/// The schema of the record. Version 2 adds `schema` and `followUps`. `stats` joined the record
/// as one more optional top-level key, so the version stays 2: a reader that does not know a
/// section skips it. A later section can join the same way.
pub const SCHEMA: &str = "adlc.run-record/1";

/// The record's path, relative to the repository root.
pub fn path(folder: &str) -> String {
    format!(".adlc/changes/{folder}/{RUN_RECORD}")
}

/// The kind of decision that an answer settles.
fn kind(st: &RunState, id: &str) -> &'static str {
    if id.starts_with("approval-") {
        "approval"
    } else if id.starts_with("handover-") {
        "handover"
    } else if st.planning_questions.contains_key(id) {
        "planning"
    } else {
        "core"
    }
}

/// The most characters of a refused reply that run state and the record keep, with the marker.
pub const REFUSED_REPLY_CHARS: usize = 2000;

/// A refused reply is untrusted text: redact known values and common secret forms, then cut it
/// to [`REFUSED_REPLY_CHARS`] characters, ending a cut reply with `…`.
pub fn clean_reply(text: &str, known: &[&str]) -> String {
    let scrubbed = adlc_evidence::scrub(text, known);
    let mut chars = scrubbed.chars();
    let mut kept: String = chars.by_ref().take(REFUSED_REPLY_CHARS).collect();
    if chars.next().is_some() {
        kept.pop();
        kept.push('…');
    }
    kept
}

/// A handover `retry` that folds into a later answer. A `retry` with the owner's own words
/// keeps its entry, so the record keeps their reason.
fn is_retry(answer: &Answer) -> bool {
    answer.question.starts_with("handover-")
        && answer.text.trim().eq_ignore_ascii_case("retry")
        && answer.reply.is_none()
}

fn is_stop(answer: &Answer) -> bool {
    answer.text.trim().eq_ignore_ascii_case("stop")
}

/// The refused replies to `id` after `after` and at or before `until`.
fn refused(st: &RunState, id: &str, after: Option<u64>, until: u64) -> Vec<Value> {
    st.refused_replies
        .iter()
        .filter(|refused| {
            refused.question == id
                && after.is_none_or(|after| refused.at > after)
                && refused.at <= until
        })
        .map(|refused| {
            json!({"reply": clean_reply(&refused.reply, &[]), "code": refused.code, "at": refused.at})
        })
        .collect()
}

fn entry(st: &RunState, answer: &Answer, retries: u32, refused: Vec<Value>) -> Value {
    let id = answer.question.as_str();
    let mut entry = Map::new();
    entry.insert("id".into(), json!(id));
    entry.insert("kind".into(), json!(kind(st, id)));
    entry.insert("source".into(), json!(answer.by.as_str()));
    if let Some(proxy) = st
        .proxy_sources
        .get(id)
        .filter(|_| answer.by == AnswerBy::Proxy)
    {
        entry.insert("proxy".into(), json!(proxy));
        // The proxy's own words, apart from `reply`, which holds only the owner's words.
        if let Some(note) = st.proxy_notes.get(id) {
            entry.insert(crate::proxy_answer::NOTE_FIELD.into(), json!(note));
        }
    }
    // The leader chat and its own reason, never the owner's words (contract §12, "Leader
    // answers").
    if let Some(decision) = st
        .leader_decisions
        .iter()
        .find(|decision| decision.wait == id && decision.at == answer.at)
        .filter(|_| answer.by == AnswerBy::Leader)
    {
        entry.insert("leader".into(), json!(decision.session));
        entry.insert("leaderReason".into(), json!(decision.reason));
    }
    if let Some(question) = st.planning_questions.get(id) {
        entry.insert("question".into(), json!(question.text));
        if !question.options.is_empty() {
            entry.insert("options".into(), json!(question.options));
        }
    }
    entry.insert("answer".into(), json!(answer.text));
    if let Some(reply) = &answer.reply {
        entry.insert("reply".into(), json!(reply));
    }
    if !refused.is_empty() {
        entry.insert("refused".into(), Value::Array(refused));
    }
    if retries > 0 {
        entry.insert("retries".into(), json!(retries));
    }
    if let Some(asked) = st.asked.get(id) {
        entry.insert("askedAt".into(), json!(asked));
    }
    entry.insert("answeredAt".into(), json!(answer.at));
    Value::Object(entry)
}

/// The stop entry, unless the run did not stop, an eval stopped it, or a recorded `stop`
/// answer to the stopping question already holds the stop.
fn stop_entry(st: &RunState, answers: &[&Answer]) -> Option<Value> {
    if st.status != RunStatus::Stopped {
        return None;
    }
    stop_entry_of(
        st.stopped.as_ref()?,
        st.stopped_at,
        st.stopped_step.as_deref(),
        answers,
    )
}

/// The entry of the stop `stopped`, unless an eval stopped the run or a recorded `stop` answer to
/// the stopping question already holds the stop.
fn stop_entry_of(
    stopped: &Value,
    stopped_at: Option<u64>,
    stopped_step: Option<&str>,
    answers: &[&Answer],
) -> Option<Value> {
    let by = stopped["by"].as_str().unwrap_or("owner");
    if by == "eval" {
        return None;
    }
    if let Some(question) = stopped["question"].as_str()
        && answers
            .iter()
            .rev()
            .find(|answer| answer.question == question)
            .is_some_and(|answer| is_stop(answer))
    {
        return None;
    }
    let mut entry = Map::new();
    entry.insert("id".into(), json!("stop"));
    entry.insert("kind".into(), json!("stop"));
    entry.insert("source".into(), json!(by));
    // A leader chat's stop names the leader (contract §12, "Leader answers").
    if let Some(session) = stopped["session"].as_str().filter(|_| by == "leader") {
        entry.insert("leader".into(), json!(session));
    }
    if let Some(step) = stopped_step {
        entry.insert("step".into(), json!(step));
    }
    let answer = if stopped["policy"] == "undo" {
        "undo"
    } else {
        "stop"
    };
    entry.insert("answer".into(), json!(answer));
    if let Some(reason) = stopped["reason"].as_str() {
        entry.insert("reason".into(), json!(reason));
    }
    if let Some(at) = stopped_at {
        entry.insert("answeredAt".into(), json!(at));
    }
    Some(Value::Object(entry))
}

/// The entries of one resumption: the stop that it ended, and the resumption itself (contract
/// 7.1, "Resume a stopped run").
fn resume_entries(resume: &crate::state::Resume, answers: &[&Answer]) -> Vec<Value> {
    let mut entries: Vec<Value> = stop_entry_of(
        &resume.stopped,
        resume.stopped_at,
        resume.step.as_deref(),
        answers,
    )
    .into_iter()
    .collect();
    let mut entry = Map::new();
    entry.insert("id".into(), json!("resume"));
    entry.insert("kind".into(), json!("resume"));
    entry.insert("source".into(), json!("owner"));
    if let Some(step) = &resume.step {
        entry.insert("step".into(), json!(step));
    }
    entry.insert("answer".into(), json!("resume"));
    entry.insert("answeredAt".into(), json!(resume.at));
    entries.push(Value::Object(entry));
    entries
}

/// The entry for one move of the run onto a newer base. The agent asked for it, and ADLC
/// checked and made it.
fn rebase_entry(rebase: &crate::state::Rebase) -> Value {
    json!({
        "id": "rebase",
        "kind": "rebase",
        "source": rebase.by.as_deref().unwrap_or("agent"),
        "step": rebase.step,
        "from": rebase.from,
        "to": rebase.to,
        "answer": "rebase",
        "answeredAt": rebase.at,
    })
}

/// The entry for one owner re-pin of the run's routes. It holds digests and part names, never
/// a value.
fn repin_entry(repin: &crate::state::RouteRepin) -> Value {
    let mut entry = json!({
        "id": repin.question,
        "kind": "repin",
        "source": "owner",
        "route": repin.route,
        "from": repin.from,
        "to": repin.to,
        "changed": repin.changed,
        "answer": "repin",
        "answeredAt": repin.at,
    });
    if let Some(decision) = &repin.decision {
        entry["decision"] = json!(decision);
    }
    if let Some(reply) = &repin.reply {
        entry["reply"] = json!(reply);
    }
    if let Some(session) = &repin.session {
        entry["session"] = json!(session);
    }
    entry
}

/// The record for a run: one entry for each recorded answer, in order, each move onto a newer
/// base before the first answer after it, and the stop last.
/// A handover `retry` with a later answer to the same handover folds into that answer's
/// entry. Eval answers stay out.
pub fn build(st: &RunState) -> Value {
    let answers: Vec<&Answer> = st
        .answers
        .iter()
        .filter(|answer| answer.by != AnswerBy::Eval)
        .collect();
    let mut decisions = Vec::new();
    // Per question id: the previous answer time, and the retries and refused replies folded so far.
    let mut previous: BTreeMap<&str, u64> = BTreeMap::new();
    let mut folded: BTreeMap<&str, (u32, Vec<Value>)> = BTreeMap::new();
    for (index, answer) in answers.iter().enumerate() {
        let id = answer.question.as_str();
        let mut replies = refused(st, id, previous.get(id).copied(), answer.at);
        previous.insert(id, answer.at);
        let later = answers[index + 1..].iter().any(|next| next.question == id);
        let (retries, mut earlier) = folded.remove(id).unwrap_or_default();
        earlier.append(&mut replies);
        if is_retry(answer) && later {
            folded.insert(id, (retries + 1, earlier));
            continue;
        }
        decisions.push(entry(st, answer, retries, earlier));
    }
    // A move onto a newer base goes before the first answer given after it, and before the stop.
    for rebase in &st.rebases {
        let at = decisions
            .iter()
            .position(|entry| entry["answeredAt"].as_u64().is_some_and(|t| t > rebase.at))
            .unwrap_or(decisions.len());
        decisions.insert(at, rebase_entry(rebase));
    }
    // A re-pin goes before the first answer given after it, as a move does.
    for repin in &st.route_repins {
        let at = decisions
            .iter()
            .position(|entry| entry["answeredAt"].as_u64().is_some_and(|t| t > repin.at))
            .unwrap_or(decisions.len());
        decisions.insert(at, repin_entry(repin));
    }
    // A resumption and the stop that it ended go before the first answer given after it.
    for resume in &st.resumes {
        let at = decisions
            .iter()
            .position(|entry| entry["answeredAt"].as_u64().is_some_and(|t| t > resume.at))
            .unwrap_or(decisions.len());
        for (offset, entry) in resume_entries(resume, &answers).into_iter().enumerate() {
            decisions.insert(at + offset, entry);
        }
    }
    decisions.extend(stop_entry(st, &answers));
    let mut record = Map::new();
    record.insert("schema".into(), json!(SCHEMA));
    record.insert("run".into(), json!(st.run));
    record.insert("decisions".into(), Value::Array(decisions));
    // Each optional section is absent when it is empty.
    if !st.follow_ups.is_empty() {
        record.insert("followUps".into(), Value::Array(st.follow_ups.clone()));
    }
    if !st.related_tests.is_empty() {
        record.insert(
            "relatedTests".into(),
            json!(st.related_tests.values().collect::<Vec<_>>()),
        );
    }
    // A flaky pass and a failure that fails the same way on the run base, one entry each
    // (contract §7.2, "Tests outside the change").
    for (key, entries) in [
        ("flakyTests", &st.flaky_tests),
        ("unrelatedTests", &st.unrelated_tests),
    ] {
        if !entries.is_empty() {
            record.insert(
                key.into(),
                json!(entries.values().flatten().collect::<Vec<_>>()),
            );
        }
    }
    if !st.head_failures.is_empty() {
        record.insert(
            "headFailures".into(),
            Value::Array(st.head_failures.clone()),
        );
    }
    if !st.run_files.is_empty() {
        record.insert(
            adlc_evidence::run_data::FOLDED_KEY.into(),
            json!(st.run_files),
        );
    }
    if !st.plan_warnings.is_empty() {
        record.insert("planWarnings".into(), json!(st.plan_warnings));
    }
    if let Some(stats) = &st.stats {
        record.insert("stats".into(), stats.clone());
    }
    if let Some(level) = &st.review_level {
        record.insert("reviewLevel".into(), level.clone());
    }
    if let Some(level) = &st.level {
        record.insert("level".into(), json!(level));
    }
    Value::Object(record)
}

/// A value of an entry as one code span. Test names and commands are untrusted text.
fn code(value: &Value) -> String {
    format!("`{}`", value.as_str().unwrap_or_default().replace('`', "'"))
}

/// The failed tests of an entry, each as a code span.
fn failed_list(entry: &Value) -> String {
    entry["failed"]
        .as_array()
        .map(|names| names.iter().map(code).collect::<Vec<_>>().join(", "))
        .unwrap_or_default()
}

/// Lines without repeats, in their first order.
fn distinct(lines: impl Iterator<Item = String>) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    lines.filter(|line| seen.insert(line.clone())).collect()
}

/// One warning line for each distinct flaky pass, as the run record lists them in `flakyTests`
/// (contract §7.2, "Tests outside the change").
pub(crate) fn flaky_lines(st: &RunState) -> Vec<String> {
    distinct(st.flaky_tests.values().flatten().map(|entry| {
        format!(
            "⚠️ Flaky pass at {}: {} failed in {}, then passed on one rerun ({}). Fix the flaky test in a separate change.",
            code(&entry["step"]),
            failed_list(entry),
            code(&entry["command"]),
            code(&entry["rerun"]),
        )
    }))
}

/// One line for each head failure that the run repaired, as the run record lists them in
/// `headFailures` (contract §6, "`base-proof`: a red head").
pub(crate) fn head_failure_lines(st: &RunState) -> Vec<String> {
    distinct(st.head_failures.iter().map(|entry| {
        let head = entry["head"].as_str().unwrap_or_default();
        let commit = entry["commit"].as_str().unwrap_or_default();
        format!(
            "🔧 The run repaired head failure {} from the commits at {} in commit {}.",
            code(&entry["test"]),
            code(&json!(head.get(..7).unwrap_or(head))),
            code(&json!(commit.get(..7).unwrap_or(commit))),
        )
    }))
}

/// One warning line for each distinct failure that fails the same way on the run base, as the
/// run record lists them in `unrelatedTests`.
pub(crate) fn unrelated_lines(st: &RunState) -> Vec<String> {
    distinct(st.unrelated_tests.values().flatten().map(|entry| {
        let base = entry["base"].as_str().unwrap_or_default();
        format!(
            "⚠️ Failure outside the change at {}: {} failed in {} and fails the same way on the run base {}. Fix it on the base branch in a separate change.",
            code(&entry["step"]),
            failed_list(entry),
            code(&entry["command"]),
            code(&json!(base.get(..7).unwrap_or(base))),
        )
    }))
}

/// Takes the run's current review findings that it does not fix into `st`, for the record.
/// `finishing` leaves out the findings of the pending feedback round, as its certificate does.
pub(crate) fn refresh_follow_ups(st: &mut RunState, dir: &Path, finishing: bool) {
    st.follow_ups = crate::review_findings::record_entries(dir, finishing);
}

/// Whether the record would have an entry without its `stats`. A record with no other entry is
/// measurements only: ADLC writes it when it can, and a finish never depends on it.
pub(crate) fn has_entries_without_stats(st: &RunState) -> bool {
    let mut plain = st.clone();
    plain.stats = None;
    has_entries(&plain)
}

/// Whether the record has at least one entry.
pub fn has_entries(st: &RunState) -> bool {
    let record = build(st);
    record.get("stats").is_some()
        || [
            "decisions",
            "followUps",
            "relatedTests",
            "flakyTests",
            "unrelatedTests",
            "headFailures",
        ]
        .iter()
        .any(|key| {
            record[*key]
                .as_array()
                .is_some_and(|entries| !entries.is_empty())
        })
}

/// The `followUps` that the committed record at `HEAD` holds for `run`, for a clone whose
/// run folder has no review records. Empty when the record is missing or unreadable.
pub(crate) fn committed_follow_ups(top: &Path, folder: &str) -> Vec<Value> {
    let record = path(folder);
    read(top, &["cat-file", "blob", &format!("HEAD:{record}")])
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| serde_json::from_slice::<Value>(&output.stdout).ok())
        .filter(|record| record["schema"] == SCHEMA)
        .and_then(|record| record["followUps"].as_array().cloned())
        .unwrap_or_default()
}

/// The `stats` that the committed record at `HEAD` holds for `run`. `None` when the record is
/// missing, unreadable or has no `stats`.
pub(crate) fn committed_stats(top: &Path, folder: &str) -> Option<Value> {
    let record = path(folder);
    read(top, &["cat-file", "blob", &format!("HEAD:{record}")])
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| serde_json::from_slice::<Value>(&output.stdout).ok())
        .filter(|record| record["schema"] == SCHEMA)
        .and_then(|mut record| record.get_mut("stats").map(Value::take))
        .filter(|stats| !stats.is_null())
}

/// The exact bytes ADLC writes for a run's record: indented JSON, with each step of
/// `stats` on one line (contract §7.2, "Run stats").
pub fn bytes(st: &RunState) -> Vec<u8> {
    bytes_with(st, None)
}

/// [`bytes`] with each link whose host is not in `public` replaced by `[private link]`. `None`
/// keeps every link: the repository did not opt in (contract §7.2, "Links that may not be
/// committed").
pub fn bytes_with(st: &RunState, public: Option<&[String]>) -> Vec<u8> {
    let record = build(st);
    let record = match public {
        Some(public) => crate::links::public::redact_json(&record, public),
        None => record,
    };
    let mut text = format(&record).into_bytes();
    text.push(b'\n');
    text
}

/// The run base's `links.publicHosts`. A run whose base ADLC cannot find has none. A config
/// that ADLC cannot read refuses, so a record never goes out with links it should hide.
fn public_hosts(top: &Path, st: &RunState) -> Result<Option<Vec<String>>, Refusal> {
    let common = crate::git::git(
        top,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .map(|dir| std::path::PathBuf::from(dir.trim()))
    .unwrap_or_else(|_| top.join(".git"));
    let dir = crate::state::run_dir(&common, &st.run);
    match crate::signals::recorded_run_base(top, &dir, st.signal_base.as_ref()) {
        Ok(Some(base)) => crate::links::public::hosts(top, &base),
        _ => Ok(None),
    }
}

/// `record` as indented JSON, with each entry of `stats.steps` on one line.
fn format(record: &Value) -> String {
    let mut shown = record.clone();
    let Some(steps) = shown["stats"]["steps"].as_array_mut() else {
        return serde_json::to_string_pretty(record).expect("a JSON value serializes");
    };
    // Each step becomes a marker string first. `stats` is the last key, so the markers are
    // the last strings of the text, after every text that a person wrote.
    let compact: Vec<String> = steps.iter().map(Value::to_string).collect();
    for (index, step) in steps.iter_mut().enumerate() {
        *step = json!(format!("adlc-step-{index}"));
    }
    let pretty = serde_json::to_string_pretty(&shown).expect("a JSON value serializes");
    let start = pretty.rfind("\"stats\"").unwrap_or(0);
    let (head, tail) = pretty.split_at(start);
    let mut tail = tail.to_owned();
    for (index, step) in compact.iter().enumerate() {
        tail = tail.replacen(&format!("\"adlc-step-{index}\""), step, 1);
    }
    format!("{head}{tail}")
}

/// The record that ADLC last committed for a run: the commit and the digest of its bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Written {
    pub commit: String,
    pub sha256: String,
}

/// The commit message of ADLC's record commit.
pub const COMMIT_MESSAGE: &str = "chore(adlc): record the run";

fn forged(folder: &str, written: Option<&Written>) -> Refusal {
    let path = path(folder);
    match written {
        None => Refusal::new(
            "run-record-forged",
            format!("{path} exists, but ADLC has not written the run record."),
            format!(
                "Remove {path} and commit the removal, then call done. Only ADLC writes the run record."
            ),
        ),
        Some(written) => Refusal::new(
            "run-record-forged",
            format!(
                "{path} differs from the run record that ADLC wrote in commit {}.",
                written.commit
            ),
            format!(
                "Run `git checkout {} -- {path}` and commit the result, then call done. Only ADLC writes the run record.",
                written.commit
            ),
        ),
    }
}

fn unreadable(path: &str, error: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        "run-record-unreadable",
        format!("Cannot inspect {path}: {error}."),
        "Make the run folder readable, then call done.",
    )
}

/// Refuses a record in the working tree or at HEAD that ADLC did not write. Before
/// ADLC writes the record, any copy is an agent write. After it writes one, a copy must hold
/// the written bytes.
pub(crate) fn check_unwritten(
    top: &Path,
    folder: &str,
    written: Option<&Written>,
) -> Result<(), Refusal> {
    let path = path(folder);
    let matches = |bytes: &[u8]| {
        written.is_some_and(|written| adlc_evidence::sha256(bytes) == written.sha256)
    };
    match std::fs::symlink_metadata(top.join(&path)) {
        Ok(meta) if written.is_some() && meta.is_file() => {
            let bytes = std::fs::read(top.join(&path)).map_err(|e| unreadable(&path, e))?;
            if !matches(&bytes) {
                return Err(forged(folder, written));
            }
        }
        Ok(_) => return Err(forged(folder, written)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(unreadable(&path, error)),
    }
    // Inside a request the read phase's ref batch names HEAD's tree. The reads below then
    // name that tree by id, so the request's object batch answers them.
    let tree = adlc_evidence::batched_rev(top, "HEAD^{tree}");
    let born = tree.is_some()
        || read(top, &["rev-parse", "--verify", "-q", "HEAD^{tree}"])?
            .status
            .success();
    if !born {
        return Ok(());
    }
    let tree = tree.as_deref().unwrap_or("HEAD");
    let listed = object_read(top, &["ls-tree", "-z", tree, "--", &path])?;
    let listed = String::from_utf8_lossy(&listed);
    if listed.is_empty() {
        return Ok(());
    }
    if written.is_none() || !listed.starts_with("100644 blob ") {
        return Err(forged(folder, written));
    }
    let committed = adlc_evidence::reuse_object_output(
        top,
        &["cat-file", "blob", &format!("{tree}:{path}")],
        || {
            let committed = read(top, &["cat-file", "blob", &format!("{tree}:{path}")])?;
            if committed.status.success() {
                Ok(committed.stdout)
            } else {
                Err(forged(folder, written))
            }
        },
    )?;
    if !matches(&committed) {
        return Err(forged(folder, written));
    }
    Ok(())
}

/// How ADLC put its own record back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Restored {
    /// The working tree or the index held other bytes. `HEAD` held ADLC's bytes.
    Checkout,
    /// `HEAD` held other bytes. ADLC committed its bytes on top, with this commit.
    Commit(String),
}

/// The commit message of ADLC's commit that puts its record back.
pub const RESTORE_MESSAGE: &str = "chore(adlc): restore the run record";

/// Puts back the record that ADLC last committed, when the copy in the working tree, in the
/// index or at `HEAD` holds other bytes (contract §7.2, "The run record", "Agent writes"). Only
/// ADLC writes the record, so ADLC repairs it and the agent gets no refusal.
///
/// `Ok(None)` when nothing changed, when ADLC has written no record, or when `HEAD` holds no
/// record. ADLC does not restore a copy at a certified `HEAD`, or when `HEAD` is not the tip
/// of the run branch: [`check_unwritten`] then refuses as before.
pub(crate) fn restore(top: &Path, st: &mut RunState) -> Result<Option<Restored>, Refusal> {
    let Some(written) = st.run_record.clone() else {
        return Ok(None);
    };
    if st.eval {
        return Ok(None);
    }
    let record = path(st.folder());
    let source = format!("{}:{record}", written.commit);
    let held = read(top, &["cat-file", "blob", &source])?;
    if !held.status.success() || adlc_evidence::sha256(&held.stdout) != written.sha256 {
        return Ok(None);
    }
    let bytes = held.stdout;
    let blob = read_text(top, &["rev-parse", &source])?.trim().to_string();
    // Inside a request the read phase's batch names HEAD's tree, so the request's object
    // batch answers the listing.
    let tree = adlc_evidence::batched_rev(top, "HEAD^{tree}");
    let listed = read(
        top,
        &[
            "ls-tree",
            "-z",
            tree.as_deref().unwrap_or("HEAD"),
            "--",
            &record,
        ],
    )?;
    if !listed.status.success() || listed.stdout.is_empty() {
        return Ok(None);
    }
    let at_head = String::from_utf8_lossy(&listed.stdout).into_owned();
    let mut restored = None;
    if !at_head.starts_with(&format!("100644 blob {blob}\t")) {
        let Some(commit) = restore_commit(top, st, &record, &blob)? else {
            return Ok(None);
        };
        st.run_record = Some(Written {
            commit: commit.clone(),
            sha256: written.sha256.clone(),
        });
        restored = Some(Restored::Commit(commit));
    }
    let file = top.join(&record);
    let file_differs = match std::fs::symlink_metadata(&file) {
        Ok(meta) if meta.is_file() => {
            std::fs::read(&file).map_err(|e| unreadable(&record, e))? != bytes
        }
        Ok(_) => return Ok(restored),
        // The agent removed the file. A removal is not a change that ADLC repairs.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(unreadable(&record, error)),
    };
    let staged = read(top, &["rev-parse", "-q", "--verify", &format!(":{record}")])?;
    let index_differs = !staged.status.success() || line(staged.stdout) != blob;
    if file_differs || index_differs {
        if file_differs {
            place(top, st.folder(), &bytes)?;
        }
        update_index_entry(top, top, &record, Some(&blob))?;
        restored.get_or_insert(Restored::Checkout);
    }
    Ok(restored)
}

/// Commits the record blob `blob` on top of `HEAD`, the tip of the run branch, and moves the
/// branch. It changes nothing else. `Ok(None)` when `HEAD` is not the run branch's tip, or is
/// certified: no commit may follow a certified commit.
fn restore_commit(
    top: &Path,
    st: &RunState,
    record: &str,
    blob: &str,
) -> Result<Option<String>, Refusal> {
    let Some(branch) = st.branch.as_deref() else {
        return Ok(None);
    };
    let reference = format!("refs/heads/{branch}");
    let current = read(top, &["symbolic-ref", "-q", "HEAD"])?;
    if !current.status.success() || line(current.stdout) != reference {
        return Ok(None);
    }
    let tip = read_text(top, &["rev-parse", "--verify", "HEAD^{commit}"])?
        .trim()
        .to_string();
    match certified_commits(top, &st.run) {
        Ok(certified) if !certified.contains(&tip) => {}
        _ => return Ok(None),
    }
    let sign = crate::git::git_input(top, &["config", "--bool", "commit.gpgSign"], &[])
        .is_ok_and(|output| line(output.stdout) == "true");
    if sign {
        adlc_evidence::signing_programs(top)
            .map_err(|e| Refusal::new("run-record-write", e.message, e.next))?;
    }
    let index = tempfile_index(top, &st.run);
    let _ = std::fs::remove_file(&index);
    let tree = (|| {
        run_git(top, &["read-tree", &tip], &[], Some(&index))?;
        run_git(
            top,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("100644,{blob},{record}"),
            ],
            &[],
            Some(&index),
        )?;
        run_git(top, &["write-tree"], &[], Some(&index)).map(line)
    })();
    let _ = std::fs::remove_file(&index);
    let tree = tree?;
    let commit = line(run_git(
        top,
        &[
            "commit-tree",
            if sign { "-S" } else { "--no-gpg-sign" },
            &tree,
            "-p",
            &tip,
            "-m",
            RESTORE_MESSAGE,
        ],
        &[],
        None,
    )?);
    verify_record_commit(top, &tip, &tip, &commit, record, &[], st.folder())?;
    run_git(
        top,
        &[
            "update-ref",
            "-m",
            RESTORE_MESSAGE,
            &reference,
            &commit,
            &tip,
        ],
        &[],
        None,
    )?;
    Ok(Some(commit))
}

fn write_failed(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "run-record-write",
        message,
        "Fix the Git or file error, then call done again. ADLC writes the run record itself.",
    )
}

/// Reads with the hardened reader: replace refs, grafts, fsmonitor and clone programs are off,
/// so a read sees the objects that the certificate covers.
fn read(top: &Path, args: &[&str]) -> Result<std::process::Output, Refusal> {
    let mut command = adlc_evidence::git_read_command(top)
        .map_err(|e| Refusal::new("run-record-write", e.message, e.next))?;
    command.args(args);
    let verb = if args[0] == "-C" { args[2] } else { args[0] };
    // A read that names its objects by full id runs once per request.
    adlc_evidence::reuse_object_git(top, args, || {
        adlc_evidence::git_output(&mut command, &[])
            .map_err(|e| write_failed(format!("Cannot run git {verb}: {e}.")))
    })
}

/// [`read_text`] of a read that names its objects by id: inside a request, the request's
/// object reads answer it ([`adlc_evidence::reuse_object_output`]).
fn object_read(top: &Path, args: &[&str]) -> Result<Vec<u8>, Refusal> {
    adlc_evidence::reuse_object_output(top, args, || read_text(top, args).map(String::into_bytes))
}

/// Like [`read`], but refuses a failed read and returns the output as text.
fn read_text(top: &Path, args: &[&str]) -> Result<String, Refusal> {
    let output = read(top, args)?;
    if !output.status.success() {
        return Err(write_failed(format!(
            "git {} failed: {}",
            args[0],
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Refuses while the clone holds a replace ref. Git can read a replaced commit's tree in place
/// of the real one, so the certified commit could carry a tree that no step checked.
pub(crate) fn refuse_replace_refs(top: &Path) -> Result<(), Refusal> {
    let listed = read_text(
        top,
        &[
            "for-each-ref",
            "--count=1",
            "--format=%(refname)",
            "refs/replace/",
        ],
    )?;
    let Some(name) = listed.lines().next().filter(|name| !name.is_empty()) else {
        return Ok(());
    };
    Err(Refusal::new(
        "replace-ref",
        format!(
            "The clone holds the replace ref {name}. A replace ref makes git show one commit in place of another, so ADLC does not certify while one exists."
        ),
        format!("Delete it with `git update-ref -d {name}`, then call done again."),
    ))
}

/// Runs trusted git for a write at `dir`, with `input` on stdin. Replace refs, grafts,
/// fsmonitor and clone programs are off.
fn run_git(
    dir: &Path,
    args: &[&str],
    input: &[u8],
    index: Option<&Path>,
) -> Result<Vec<u8>, Refusal> {
    let mut command = adlc_evidence::git_write_command(dir)
        .map_err(|e| Refusal::new("run-record-write", e.message, e.next))?;
    command.env_remove("GIT_INDEX_FILE");
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    command.args(args);
    let verb = if args[0] == "-C" { args[2] } else { args[0] };
    let output = adlc_evidence::git_output(&mut command, input)
        .map_err(|e| write_failed(format!("Cannot run git {verb}: {e}.")))?;
    if !output.status.success() {
        return Err(write_failed(format!(
            "git {verb} failed while writing the run record: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output.stdout)
}

fn line(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).trim().to_string()
}

/// Puts the record's bytes into a checkout's working tree. Every folder on the way must be a
/// real folder, and the file, when present, a regular file.
fn place(checkout: &Path, folder: &str, bytes: &[u8]) -> Result<(), Refusal> {
    let mut dir = checkout.to_path_buf();
    for part in [".adlc", "changes", folder] {
        dir.push(part);
        match std::fs::symlink_metadata(&dir) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {
                return Err(write_failed(format!(
                    "{} is not a folder, so ADLC cannot write the run record.",
                    dir.display()
                )));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&dir)
                    .map_err(|e| write_failed(format!("Cannot create {}: {e}.", dir.display())))?;
            }
            Err(error) => {
                return Err(write_failed(format!(
                    "Cannot inspect {}: {error}.",
                    dir.display()
                )));
            }
        }
    }
    let file = dir.join(RUN_RECORD);
    match std::fs::symlink_metadata(&file) {
        Ok(meta) if !meta.is_file() => {
            return Err(write_failed(format!(
                "{} is not a regular file, so ADLC cannot write the run record.",
                file.display()
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(write_failed(format!(
                "Cannot inspect {}: {error}.",
                file.display()
            )));
        }
    }
    std::fs::write(&file, bytes)
        .map_err(|e| write_failed(format!("Cannot write {}: {e}.", file.display())))
}

/// The refusal code for a write that ADLC skips on origin's default branch.
pub(crate) const SKIPPED_DEFAULT_BRANCH: &str = "run-record-default-branch";

/// The short name of origin's default branch, when the clone knows it.
fn default_branch(top: &Path) -> Option<String> {
    let reference = match adlc_evidence::default_base(top).ok()? {
        adlc_evidence::DefaultBase::Found(reference) => reference,
        _ => return None,
    };
    let output = read(top, &["rev-parse", "--symbolic-full-name", reference]).ok()?;
    let full = line(output.stdout);
    full.strip_prefix("refs/remotes/origin/")
        .map(str::to_string)
        .filter(|name| !name.is_empty() && name != "HEAD")
}

/// Refuses to replace a checkout's copy of the record that differs from the branch tip, in the
/// working tree or in the index, unless it already holds the new bytes.
fn check_checkout_copy(
    top: &Path,
    checkout: &Path,
    folder: &str,
    at_tip: Option<&[u8]>,
    bytes: &[u8],
    written: Option<&Written>,
) -> Result<(), Refusal> {
    let record = path(folder);
    let file = checkout.join(&record);
    let dirty = |copy: &[u8]| copy != bytes && Some(copy) != at_tip;
    match std::fs::symlink_metadata(&file) {
        Ok(meta) if meta.is_file() => {
            let copy = std::fs::read(&file).map_err(|e| unreadable(&record, e))?;
            if dirty(&copy) {
                return Err(forged(folder, written));
            }
        }
        Ok(_) => return Err(forged(folder, written)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(unreadable(&record, error)),
    }
    let checkout = checkout.to_string_lossy();
    let staged = read(
        top,
        &["-C", &checkout, "cat-file", "blob", &format!(":{record}")],
    )?;
    if staged.status.success() && dirty(&staged.stdout) {
        return Err(forged(folder, written));
    }
    Ok(())
}

/// A record commit that ADLC made, with what it needs to take the commit back.
#[derive(Debug)]
pub(crate) struct Commit {
    pub commit: String,
    tip: String,
    reference: String,
    checkout: Option<std::path::PathBuf>,
    /// The record's blob id and bytes at the old tip, when it held one.
    before: Option<(String, Vec<u8>)>,
    previous: Option<Written>,
    /// The run files that the commit folded and deleted, as the old tip held them.
    deleted: Vec<RunFile>,
    previous_run_files: std::collections::BTreeMap<String, Value>,
}

/// A run file at the branch tip that the record commit folds and deletes.
#[derive(Debug)]
struct RunFile {
    path: String,
    blob: String,
    bytes: Vec<u8>,
}

/// The run files at `tip` that the finish folds into the record (contract §7.2, "Folded run
/// files"), in name order.
fn run_files_at(top: &Path, tip: &str, folder: &str) -> Result<Vec<RunFile>, Refusal> {
    let listing = read(
        top,
        &[
            "ls-tree",
            "-z",
            "--full-tree",
            tip,
            "--",
            &format!(".adlc/changes/{folder}/"),
        ],
    )?;
    if !listing.status.success() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for entry in listing.stdout.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let entry = String::from_utf8_lossy(entry);
        let Some((meta, path)) = entry.split_once('\t') else {
            continue;
        };
        let mut fields = meta.split(' ');
        let (Some(mode), Some(kind), Some(blob)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let name = path.rsplit('/').next().unwrap_or_default();
        if mode != "100644" || kind != "blob" || !adlc_evidence::run_data::folds(name) {
            continue;
        }
        let bytes = read(top, &["cat-file", "blob", blob])?;
        if !bytes.status.success() {
            return Err(write_failed(format!(
                "ADLC cannot read {path} at the branch tip."
            )));
        }
        files.push(RunFile {
            path: path.to_string(),
            blob: blob.to_string(),
            bytes: bytes.stdout,
        });
    }
    Ok(files)
}

/// Refuses to delete a run file whose checkout copy differs from the branch tip, in the working
/// tree or in the index: the change in it is not committed.
fn check_checkout_run_file(top: &Path, checkout: &Path, file: &RunFile) -> Result<(), Refusal> {
    let uncommitted = || {
        Refusal::new(
            "run-record-write",
            format!(
                "{} has changes that are not committed, and the finish folds it into the run record.",
                file.path
            ),
            format!(
                "Commit {} or restore it with `git checkout -- {}`, then call done.",
                file.path, file.path
            ),
        )
    };
    match std::fs::symlink_metadata(checkout.join(&file.path)) {
        Ok(meta) if meta.is_file() => {
            let copy =
                std::fs::read(checkout.join(&file.path)).map_err(|e| unreadable(&file.path, e))?;
            if copy != file.bytes {
                return Err(uncommitted());
            }
        }
        Ok(_) => return Err(uncommitted()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(unreadable(&file.path, error)),
    }
    let checkout = checkout.to_string_lossy();
    let staged = read(
        top,
        &[
            "-C",
            &checkout,
            "rev-parse",
            "-q",
            "--verify",
            &format!(":{}", file.path),
        ],
    )?;
    if staged.status.success() && line(staged.stdout) != file.blob {
        return Err(uncommitted());
    }
    Ok(())
}

fn update_index_entry(
    top: &Path,
    checkout: &Path,
    record: &str,
    blob: Option<&str>,
) -> Result<(), Refusal> {
    let checkout = checkout.to_string_lossy();
    let entry = blob.map(|blob| format!("100644,{blob},{record}"));
    let args: Vec<&str> = match &entry {
        Some(entry) => vec![
            "-C",
            &checkout,
            "update-index",
            "--add",
            "--cacheinfo",
            entry,
        ],
        None => vec![
            "-C",
            &checkout,
            "update-index",
            "--force-remove",
            "--",
            record,
        ],
    };
    run_git(top, &args, &[], None).map(|_| ())
}

/// Writes the run's record and commits it on the run branch. The commit has the branch tip as
/// its only parent. It folds the other run files at the tip into the record and deletes them,
/// and changes nothing else (contract §7.2, "Folded run files"). When a worktree of the clone
/// has the branch checked out, its files and index entries follow, so the tree stays clean.
/// When the tip already holds the same bytes and no file to fold, ADLC makes no commit. On success, `st.run_record` names the
/// commit that holds the bytes. Returns the new commit, if ADLC made one.
pub(crate) fn write(top: &Path, st: &mut RunState) -> Result<Option<Commit>, Refusal> {
    let Some(branch) = st.branch.clone() else {
        return Err(write_failed(
            "The run has no branch, so ADLC cannot commit the run record.",
        ));
    };
    let record = path(st.folder());
    let reference = format!("refs/heads/{branch}");
    let tip = read(
        top,
        &[
            "rev-parse",
            "--verify",
            "-q",
            &format!("{reference}^{{commit}}"),
        ],
    )?;
    if !tip.status.success() {
        return Err(write_failed(format!(
            "Branch {branch} has no commit, so ADLC cannot commit the run record."
        )));
    }
    let tip = line(tip.stdout);
    if default_branch(top).as_deref() == Some(branch.as_str()) {
        return Err(Refusal::new(
            SKIPPED_DEFAULT_BRANCH,
            format!(
                "Branch {branch} is origin's default branch, so ADLC does not commit the run record there."
            ),
            "Run the work on its own branch to keep the run record in a commit.",
        ));
    }
    // The run files at the tip go into the record, and the record commit deletes them. An empty
    // file is deleted and not kept.
    let deleted = run_files_at(top, &tip, st.folder())?;
    let mut run_files = st.run_files.clone();
    for file in &deleted {
        let name = file.path.rsplit('/').next().unwrap_or_default();
        if let Some(value) = adlc_evidence::run_data::folded_value(&file.bytes) {
            run_files.insert(name.to_string(), value);
        }
    }
    // The state takes the folded files only when the commit is made.
    let public = public_hosts(top, st)
        .map_err(|refusal| write_failed(format!("{} {}", refusal.message, refusal.next)))?;
    let previous_run_files = std::mem::replace(&mut st.run_files, run_files);
    let bytes = bytes_with(st, public.as_deref());
    let run_files = std::mem::replace(&mut st.run_files, previous_run_files.clone());
    let sha256 = adlc_evidence::sha256(&bytes);
    let held = read(top, &["cat-file", "blob", &format!("{tip}:{record}")])?;
    if held.status.success() && held.stdout == bytes && deleted.is_empty() {
        st.run_record = Some(Written {
            commit: tip,
            sha256,
        });
        return Ok(None);
    }
    let before = if held.status.success() {
        let blob = read(top, &["rev-parse", &format!("{tip}:{record}")])?;
        Some((line(blob.stdout), held.stdout.clone()))
    } else {
        None
    };
    let checkout = crate::git::checkout_of(top, &branch)?;
    if let Some(checkout) = &checkout {
        check_checkout_copy(
            top,
            checkout,
            st.folder(),
            held.status.success().then_some(held.stdout.as_slice()),
            &bytes,
            st.run_record.as_ref(),
        )?;
        for file in &deleted {
            check_checkout_run_file(top, checkout, file)?;
        }
    }
    let sign = crate::git::git_input(top, &["config", "--bool", "commit.gpgSign"], &[])
        .is_ok_and(|output| line(output.stdout) == "true");
    if sign {
        // A signed write runs the signing program, so refuse one named by clone config.
        adlc_evidence::signing_programs(top)
            .map_err(|e| Refusal::new("run-record-write", e.message, e.next))?;
    }
    let blob = line(run_git(
        top,
        &["hash-object", "-w", "--no-filters", "--stdin"],
        &bytes,
        None,
    )?);
    let index = tempfile_index(top, &st.run);
    let _ = std::fs::remove_file(&index);
    let tree = (|| {
        run_git(top, &["read-tree", &tip], &[], Some(&index))?;
        run_git(
            top,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("100644,{blob},{record}"),
            ],
            &[],
            Some(&index),
        )?;
        for file in &deleted {
            run_git(
                top,
                &["update-index", "--force-remove", "--", &file.path],
                &[],
                Some(&index),
            )?;
        }
        run_git(top, &["write-tree"], &[], Some(&index)).map(line)
    })();
    let _ = std::fs::remove_file(&index);
    let tree = tree?;
    let parent = amendable_record_parent(top, st, &tip).unwrap_or_else(|| tip.clone());
    let commit = line(run_git(
        top,
        &[
            "commit-tree",
            if sign { "-S" } else { "--no-gpg-sign" },
            &tree,
            "-p",
            &parent,
            "-m",
            COMMIT_MESSAGE,
        ],
        &[],
        None,
    )
    .map_err(|refusal| {
        if sign {
            Refusal::new(
                "run-record-write",
                format!(
                    "This clone signs commits (commit.gpgSign), and signing the run record commit failed: {}",
                    refusal.message
                ),
                "Make commit signing work without a prompt (for example, load the key into its agent), then call done again.",
            )
        } else {
            refusal
        }
    })?);
    let gone: Vec<&str> = deleted.iter().map(|file| file.path.as_str()).collect();
    verify_record_commit(top, &tip, &parent, &commit, &record, &gone, st.folder())?;
    if let Some(checkout) = &checkout {
        place(checkout, st.folder(), &bytes)?;
    }
    run_git(
        top,
        &[
            "update-ref",
            "-m",
            COMMIT_MESSAGE,
            &reference,
            &commit,
            &tip,
        ],
        &[],
        None,
    )?;
    if let Some(checkout) = &checkout {
        update_index_entry(top, checkout, &record, Some(&blob))?;
        for file in &deleted {
            match std::fs::remove_file(checkout.join(&file.path)) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(write_failed(format!(
                        "Cannot remove {}: {error}.",
                        file.path
                    )));
                }
            }
            update_index_entry(top, checkout, &file.path, None)?;
        }
    }
    st.run_files = run_files;
    let previous = st.run_record.replace(Written {
        commit: commit.clone(),
        sha256,
    });
    Ok(Some(Commit {
        commit,
        tip,
        reference,
        checkout,
        before,
        previous,
        deleted,
        previous_run_files,
    }))
}

/// When `tip` is an unpushed, unreferenced `chore(adlc): record the run` commit of this run,
/// returns its sole parent so [`write`] amends `tip` instead of stacking another record commit.
/// Never amends a commit that has been pushed, named by a statement, or is the run base.
fn amendable_record_parent(top: &Path, st: &RunState, tip: &str) -> Option<String> {
    if st.branch_pushed.as_deref() == Some(tip) {
        return None;
    }
    let subject = read(top, &["log", "-1", "--format=%s", "--end-of-options", tip])
        .ok()
        .filter(|out| out.status.success())
        .map(|out| line(out.stdout))?;
    if subject != COMMIT_MESSAGE {
        return None;
    }
    if !adlc_packs::changes::is_record_commit(top, st.folder(), tip) {
        return None;
    }
    let parents = read(
        top,
        &[
            "rev-list",
            "--parents",
            "--max-count=1",
            "--end-of-options",
            tip,
        ],
    )
    .ok()
    .filter(|out| out.status.success())
    .map(|out| line(out.stdout))?;
    let [_, parent] = parents.split(' ').collect::<Vec<_>>()[..] else {
        return None;
    };
    let on_origin = read(
        top,
        &[
            "for-each-ref",
            "--count=1",
            "--contains",
            tip,
            "refs/remotes/origin/",
        ],
    )
    .ok()?;
    if !on_origin.status.success() || !on_origin.stdout.is_empty() {
        return None;
    }
    let chain = adlc_evidence::read_chain(top, &st.run).ok()?;
    for (_, bytes) in chain {
        let statement: adlc_evidence::Statement = serde_json::from_slice(&bytes).ok()?;
        if statement
            .subject
            .iter()
            .any(|subject| subject.digest.git_commit == tip)
        {
            return None;
        }
    }
    if let Ok(repo) = crate::git::discover(top) {
        let dir = crate::state::run_dir(&repo.common_dir, &st.run);
        if adlc_packs::changes::base(&dir).ok().as_deref() == Some(tip) {
            return None;
        }
        if crate::pull_request_step::early_draft::stored(&dir)
            .and_then(|record| record.commit)
            .as_deref()
            == Some(tip)
        {
            return None;
        }
    }
    Some(parent.to_owned())
}

/// Refuses a record commit that is not the tip plus the record, less the folded run files
/// `deleted`. When `parent != tip` (amending an earlier unpushed record commit), also checks
/// that the resulting commit keeps the record-commit shape against `parent`. The hardened
/// reader checks the parent and the changed paths before the branch moves.
fn verify_record_commit(
    top: &Path,
    tip: &str,
    parent: &str,
    commit: &str,
    record: &str,
    deleted: &[&str],
    folder: &str,
) -> Result<(), Refusal> {
    let parents = read_text(top, &["rev-parse", &format!("{commit}^@")])?;
    let changed = read_text(
        top,
        &[
            "diff-tree",
            "--no-renames",
            "--name-status",
            "-z",
            "-r",
            tip,
            commit,
        ],
    )?;
    let fields: Vec<&str> = changed.split('\0').filter(|p| !p.is_empty()).collect();
    let mut expected: Vec<(&str, &str)> = deleted.iter().map(|path| ("D", *path)).collect();
    let mut got: Vec<(&str, &str)> = fields
        .chunks(2)
        .map(|pair| (pair[0], pair.get(1).copied().unwrap_or_default()))
        .collect();
    // The record is added or changed.
    let record_entry = got
        .iter()
        .position(|(status, path)| *path == record && (*status == "A" || *status == "M"));
    let record_ok = record_entry.map(|at| got.remove(at)).is_some();
    expected.sort_unstable();
    got.sort_unstable();
    let shape_ok = parent == tip || adlc_packs::changes::is_record_commit(top, folder, commit);
    if parents.trim() != parent || !record_ok || got != expected || !shape_ok {
        return Err(write_failed(format!(
            "The record commit {commit} does not hold exactly the tip {tip} plus {record}."
        )));
    }
    Ok(())
}

/// Takes back a record commit that nothing else has used yet: the branch returns to the old
/// tip, and the checkout's file and index entry return to what the old tip held.
pub(crate) fn undo(top: &Path, st: &mut RunState, made: Commit) -> Result<(), Refusal> {
    run_git(
        top,
        &[
            "update-ref",
            "-m",
            "adlc: take back the run record",
            &made.reference,
            &made.tip,
            &made.commit,
        ],
        &[],
        None,
    )?;
    let record = path(st.folder());
    if let Some(checkout) = &made.checkout {
        let file = checkout.join(&record);
        match &made.before {
            Some((_, bytes)) => place(checkout, st.folder(), bytes)?,
            None => {
                let _ = std::fs::remove_file(&file);
            }
        }
        update_index_entry(
            top,
            checkout,
            &record,
            made.before.as_ref().map(|(blob, _)| blob.as_str()),
        )?;
        for file in &made.deleted {
            std::fs::write(checkout.join(&file.path), &file.bytes)
                .map_err(|e| write_failed(format!("Cannot restore {}: {e}.", file.path)))?;
            update_index_entry(top, checkout, &file.path, Some(&file.blob))?;
        }
    }
    let had_record = made.previous.is_some();
    st.run_record = made.previous;
    st.run_files = made.previous_run_files;
    // Restore the section of the previous record when it had one. A first record takes the
    // section again from the log.
    st.stats = if had_record {
        committed_stats(top, st.folder())
    } else {
        None
    };
    Ok(())
}

/// A scratch index for the record commit, beside the run state, so no checkout's index moves.
fn tempfile_index(top: &Path, run: &str) -> std::path::PathBuf {
    let common = crate::git::git(
        top,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .map(|dir| std::path::PathBuf::from(dir.trim()))
    .unwrap_or_else(|_| top.join(".git"));
    common.join(format!("adlc-next-run-record-{run}.index"))
}

/// Whether the tip of the run branch holds a file in the run folder. A branch with no commit
/// counts as holding it, so that the write reports the missing commit.
pub(crate) fn folder_on_branch(top: &Path, st: &RunState) -> bool {
    let Some(branch) = &st.branch else {
        return true;
    };
    let folder = format!(".adlc/changes/{}/", st.folder());
    match read(
        top,
        &[
            "ls-tree",
            "--name-only",
            &format!("refs/heads/{branch}"),
            "--",
            &folder,
        ],
    ) {
        Ok(output) if output.status.success() => !output.stdout.is_empty(),
        _ => true,
    }
}

/// Whether a stop may commit the record on top of the run branch tip `tip`, given the commits
/// that the run's certificates name. No commit may follow a certified commit: the certificate
/// signs it, and the pull request head stays on it. A feedback round with new commits has a tip
/// that no certificate names yet, so its stop may commit.
pub fn stop_may_commit(tip: &str, certified: &[&str]) -> bool {
    !certified.contains(&tip)
}

/// The commits that the run's `certificate` and `minimal` statements name, oldest first.
fn certified_commits(top: &Path, run: &str) -> Result<Vec<String>, String> {
    let chain = adlc_evidence::read_chain(top, run).map_err(|error| error.message)?;
    let mut commits = Vec::new();
    for (commit, bytes) in chain {
        let statement: adlc_evidence::Statement = serde_json::from_slice(&bytes)
            .map_err(|error| format!("statement {commit}: {error}"))?;
        if ["certificate", "minimal"].contains(&statement.predicate.step.as_str())
            && let Some(subject) = statement.subject.first()
        {
            commits.push(subject.digest.git_commit.clone());
        }
    }
    Ok(commits)
}

/// Why a stop must not commit the record on the run branch, or `None` when it may. A stop
/// never commits on top of a certified commit. When ADLC cannot read the run's
/// statements, it cannot tell, so the stop makes no commit either.
pub fn certified_reason(top: &Path, st: &RunState) -> Option<String> {
    let branch = st.branch.as_deref()?;
    let tip = read(
        top,
        &[
            "rev-parse",
            "--verify",
            "-q",
            &format!("refs/heads/{branch}^{{commit}}"),
        ],
    )
    .ok()
    .filter(|output| output.status.success())
    .map(|output| line(output.stdout))?;
    match certified_commits(top, &st.run) {
        Err(error) => Some(format!(
            "ADLC cannot read the run's statements ({error}), so the stop adds no commit that could follow a certified commit."
        )),
        Ok(certified) => {
            let certified: Vec<&str> = certified.iter().map(String::as_str).collect();
            (!stop_may_commit(&tip, &certified)).then(|| {
                format!(
                    "The tip {tip} of the run branch is certified, so the stop adds no commit after it. Run state and the run log keep the answers given after certification."
                )
            })
        }
    }
}

/// Whether a passing `done` at `step` folds the run files at the branch tip into the record
/// (contract §7.2, "Folded run files"). The planner edits `questions.json` until plan approval,
/// so `plan` and `questions` fold nothing.
pub fn folds_after_done(step: &str) -> bool {
    !matches!(step, "plan" | "questions")
}

/// After a `done` that accepted `step`: folds the run files at the branch tip into the record
/// and deletes them, in one record commit, then saves the state. Nothing happens when the tip
/// holds no run file to fold. A failure never changes the step's result: the run log keeps the
/// reason, and the next accepting `done` folds the files.
pub(crate) fn after_done(top: &Path, dir: &Path, st: &mut RunState, step: &str) {
    if st.eval || !folds_after_done(step) {
        return;
    }
    let Some(branch) = st.branch.clone() else {
        return;
    };
    let tip = match read(
        top,
        &[
            "rev-parse",
            "--verify",
            "-q",
            &format!("refs/heads/{branch}^{{commit}}"),
        ],
    ) {
        Ok(output) if output.status.success() => line(output.stdout),
        _ => return,
    };
    if !run_files_at(top, &tip, st.folder()).is_ok_and(|files| !files.is_empty()) {
        return;
    }
    let mut event = json!({"ts": crate::engine::now_millis(), "event": "run-record", "moment": "done", "step": step});
    if let Some(reason) = certified_reason(top, st) {
        event["outcome"] = json!("skipped");
        event["reason"] = json!(reason);
        let _ = crate::state::append_log(dir, &event);
        return;
    }
    refresh_follow_ups(st, dir, false);
    match write(top, st) {
        Ok(commit) => {
            event["outcome"] = json!(if commit.is_some() {
                "written"
            } else {
                "unchanged"
            });
            event["commit"] = json!(st.run_record.as_ref().map(|w| &w.commit));
            // The state names the new record at once, so the next check reads the committed
            // copy as ADLC's own.
            if let Err(error) = crate::state::save_atomic(dir, st) {
                event["outcome"] = json!("failed");
                event["reason"] = json!(format!(
                    "The record is committed, but the run state could not be saved: {error}."
                ));
            }
        }
        Err(refusal) if matches!(refusal.code, SKIPPED_DEFAULT_BRANCH | "run-record-forged") => {
            event["outcome"] = json!("skipped");
            event["reason"] = json!(refusal.message);
        }
        Err(refusal) => {
            event["outcome"] = json!("failed");
            event["reason"] = json!(refusal.message);
        }
    }
    let _ = crate::state::append_log(dir, &event);
}

/// Writes the record after the run stopped and saves the state again. An eval run, an eval
/// stop, a branch without the run folder, or a certified run writes nothing. A failure never
/// undoes the stop: the run log keeps the reason.
pub(crate) fn after_stop(repo: &crate::git::Repo, st: &mut RunState) {
    let by_eval = st
        .stopped
        .as_ref()
        .is_some_and(|stopped| stopped["by"] == "eval");
    if st.eval || by_eval || st.status != RunStatus::Stopped {
        return;
    }
    let dir = crate::state::run_dir(&repo.common_dir, &st.run);
    write_after_stop(repo, &dir, st);
    // The branch tip after the stop and its record commit. A resumption checks that nothing
    // changed the branch since (contract 7.1, "Resume a stopped run").
    if let Some(tip) = branch_tip(&repo.top, st) {
        st.stopped_head = Some(tip);
        if let Err(error) = crate::state::save_atomic(&dir, st) {
            let _ = crate::state::append_log(
                &dir,
                &json!({"ts": crate::engine::now_millis(), "event": "stopped-head", "outcome": "failed", "reason": error.to_string()}),
            );
        }
    }
}

/// The commit at the tip of the run's branch, or `None` when the run has no branch or ADLC
/// cannot read it.
pub(crate) fn branch_tip(top: &Path, st: &RunState) -> Option<String> {
    let branch = st.branch.as_deref()?;
    read(
        top,
        &[
            "rev-parse",
            "--verify",
            "-q",
            &format!("refs/heads/{branch}^{{commit}}"),
        ],
    )
    .ok()
    .filter(|output| output.status.success())
    .map(|output| line(output.stdout))
}

fn write_after_stop(repo: &crate::git::Repo, dir: &Path, st: &mut RunState) {
    let dir = dir.to_path_buf();
    // The findings that reviewers returned before the stop join the record as not fixed.
    if let Err(error) = adlc_review::stopped::keep(&repo.top, &dir, &st.run, st.folder()) {
        let _ = crate::state::append_log(
            &dir,
            &json!({"ts": crate::engine::now_millis(), "event": "stopped-findings", "outcome": "failed", "reason": error}),
        );
    }
    let mut event =
        json!({"ts": crate::engine::now_millis(), "event": "run-record", "moment": "stop"});
    if !folder_on_branch(&repo.top, st) {
        event["outcome"] = json!("skipped");
        event["reason"] = json!(
            "The run branch does not hold the run folder, so the stop adds no run folder to it."
        );
        let _ = crate::state::append_log(&dir, &event);
        return;
    }
    if let Some(reason) = certified_reason(&repo.top, st) {
        event["outcome"] = json!("skipped");
        event["reason"] = json!(reason);
        let _ = crate::state::append_log(&dir, &event);
        return;
    }
    refresh_follow_ups(st, &dir, false);
    match write(&repo.top, st) {
        Ok(commit) => {
            event["outcome"] = json!(if commit.is_some() {
                "written"
            } else {
                "unchanged"
            });
            event["commit"] = json!(st.run_record.as_ref().map(|w| &w.commit));
            if let Err(error) = crate::state::save_atomic(&dir, st) {
                event["outcome"] = json!("failed");
                event["reason"] = json!(format!(
                    "The record is committed, but the run state could not be saved: {error}."
                ));
            }
        }
        Err(refusal) if matches!(refusal.code, SKIPPED_DEFAULT_BRANCH | "run-record-forged") => {
            event["outcome"] = json!("skipped");
            event["reason"] = json!(refusal.message);
        }
        Err(refusal) => {
            event["outcome"] = json!("failed");
            event["reason"] = json!(refusal.message);
        }
    }
    let _ = crate::state::append_log(&dir, &event);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Answer, Question};
    use crate::testutil::git;

    fn state() -> RunState {
        let mut st: RunState = serde_json::from_value(json!({
            "run": "T-1",
            "request": "Synthetic request",
            "session": "s-1",
            "open": 0,
            "status": "open",
            "flail": {},
            "waiting_for": "agent",
            "questions": [],
            "answers": [],
        }))
        .unwrap();
        for (id, options) in [("D1", vec!["Keep", "Drop"]), ("D2", vec![])] {
            st.planning_questions.insert(
                id.into(),
                Question {
                    id: id.into(),
                    text: format!("Question {id}?"),
                    options: options.into_iter().map(String::from).collect(),
                    recommended: None,
                    reason: None,
                    ..Default::default()
                },
            );
            st.asked.insert(id.into(), 10);
        }
        st
    }

    fn answer(question: &str, text: &str, reply: Option<&str>, by: AnswerBy, at: u64) -> Answer {
        Answer {
            question: question.into(),
            text: text.into(),
            reply: reply.map(String::from),
            by,
            at,
        }
    }

    #[test]
    fn a_proxy_answer_is_built_from_run_state_with_its_source() {
        let mut st = state();
        st.answers = vec![
            answer("D1", "Keep", None, AnswerBy::Proxy, 20),
            answer("D2", "Short", None, AnswerBy::Owner, 30),
        ];
        st.proxy_sources
            .insert("D1".into(), "advisor session".into());
        // A stale name for an owner answer never shows.
        st.proxy_sources.insert("D2".into(), "not shown".into());
        let built = build(&st);
        let entries = built["decisions"].as_array().unwrap();
        assert_eq!(entries[0]["source"], "proxy");
        assert_eq!(entries[0]["proxy"], "advisor session");
        assert_eq!(entries[1]["source"], "owner");
        assert!(entries[1].get("proxy").is_none(), "{built}");
    }

    #[test]
    fn an_owner_re_pin_is_recorded_with_digests_and_parts_only() {
        let mut st = state();
        st.answers = vec![
            answer("D1", "Keep", None, AnswerBy::Owner, 20),
            answer("D2", "Short", None, AnswerBy::Owner, 40),
        ];
        let digest = |c: char| format!("sha256:{}", c.to_string().repeat(64));
        st.route_repins = vec![crate::state::RouteRepin {
            question: "routes-0123456789ab".into(),
            from: digest('a'),
            to: digest('b'),
            changed: vec!["HTTPS_PROXY (port)".into(), "https_proxy (port)".into()],
            route: "chat".into(),
            decision: None,
            reply: Some("\"yes, re-pin it\"".into()),
            session: None,
            at: 30,
        }];
        let decisions = build(&st)["decisions"].clone();
        assert_eq!(decisions[1]["id"], "routes-0123456789ab", "{decisions}");
        assert_eq!(
            decisions[1],
            json!({"id": "routes-0123456789ab", "kind": "repin", "source": "owner",
                "route": "chat", "from": digest('a'), "to": digest('b'),
                "changed": ["HTTPS_PROXY (port)", "https_proxy (port)"], "answer": "repin",
                "reply": "\"yes, re-pin it\"", "answeredAt": 30})
        );
        assert_eq!(decisions[2]["id"], "D2", "{decisions}");
    }

    /// A credential-shaped string, built at run time so that no committed file holds one.
    fn token() -> String {
        format!(
            "{}{}",
            ["gh", "p_"].concat(),
            "a1B2c3D4e5".repeat(4).get(..36).unwrap()
        )
    }

    #[test]
    fn refused_replies_are_scrubbed_and_cut() {
        let secret = token();
        let cleaned = clean_reply(&format!("use {secret} please"), &[]);
        assert!(!cleaned.contains(&secret), "{cleaned}");
        assert!(
            cleaned.starts_with("use ") && cleaned.ends_with(" please"),
            "{cleaned}"
        );
        let known = format!("value-{}", "x".repeat(12));
        let cleaned = clean_reply(&format!("is {known}"), &[known.as_str()]);
        assert!(!cleaned.contains(&known), "{cleaned}");

        let long = "a".repeat(REFUSED_REPLY_CHARS + 5);
        let cut = clean_reply(&long, &[]);
        assert_eq!(cut.chars().count(), REFUSED_REPLY_CHARS);
        assert!(cut.ends_with('…'));
        let exact = "b".repeat(REFUSED_REPLY_CHARS);
        assert_eq!(clean_reply(&exact, &[]), exact);

        // The record scrubs again, so a state written before scrubbing cannot leak.
        let mut st = state();
        st.refuse_reply("D1", &format!("token {secret}"), "not-an-answer", 15);
        st.answers = vec![answer("D1", "Keep", None, AnswerBy::Owner, 20)];
        let record = build(&st).to_string();
        assert!(!record.contains(&secret), "{record}");
    }

    #[test]
    fn the_record_name_is_listed_run_data() {
        assert!(adlc_evidence::run_data::listed(RUN_RECORD));
        assert!(adlc_evidence::run_data::exempt(
            "T-1",
            path("T-1").as_bytes(),
            b"000000",
            b"100644",
            &[]
        ));
    }

    #[test]
    fn agent_written_records_are_refused_until_the_core_writes_one() {
        let repo = crate::testutil::temp_repo("run-record-forged");
        let top: &Path = &repo;
        // An unborn HEAD with no record passes.
        check_unwritten(top, "T-1", None).unwrap();
        git(top, &["commit", "-q", "--allow-empty", "-m", "Base"]).unwrap();
        check_unwritten(top, "T-1", None).unwrap();

        let file = top.join(path("T-1"));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{}\n").unwrap();
        let refusal = check_unwritten(top, "T-1", None).unwrap_err();
        assert_eq!(refusal.code, "run-record-forged");
        assert!(
            refusal.next.contains("Only ADLC writes"),
            "{}",
            refusal.next
        );

        // A committed copy is refused even after the working copy is gone.
        git(top, &["add", "--", &path("T-1")]).unwrap();
        git(top, &["commit", "-q", "-m", "Forged record"]).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert_eq!(
            check_unwritten(top, "T-1", None).unwrap_err().code,
            "run-record-forged"
        );

        // Committing the removal clears the refusal. Other runs' records do not count here.
        git(top, &["commit", "-q", "-am", "Remove the record"]).unwrap();
        check_unwritten(top, "T-1", None).unwrap();
        check_unwritten(top, "T-2", None).unwrap();
    }

    fn status(top: &Path) -> String {
        git(top, &["status", "--porcelain", "--untracked-files=all"]).unwrap()
    }

    fn head(top: &Path) -> String {
        git(top, &["rev-parse", "HEAD"]).unwrap().trim().to_string()
    }

    fn written_state() -> RunState {
        let mut st = state();
        st.branch = Some("master".into());
        st.answers = vec![
            answer("D1", "Keep", Some("1"), AnswerBy::Owner, 20),
            answer("handover-build", "retry", None, AnswerBy::Owner, 30),
            answer("handover-build", "accept", None, AnswerBy::Owner, 40),
        ];
        st
    }

    #[test]
    fn follow_ups_are_committed_and_readable_after_the_run_folder_is_gone() {
        let repo = crate::testutil::temp_repo("run-record-follow-ups");
        let top: &Path = &repo;
        git(top, &["commit", "-q", "--allow-empty", "-m", "Base"]).unwrap();
        let mut st = state();
        st.branch = Some("master".into());
        // No decision and no finding: no record.
        assert!(!has_entries(&st));
        assert_eq!(
            build(&st),
            json!({"schema": SCHEMA, "run": "T-1", "decisions": []})
        );
        // Findings alone make a record.
        let entry = json!({"id":"R1","group":"followUps","step":"review","severity":"low","reviewer":"review","path":"src/a.rs","line":4,"text":"Name it."});
        let disputed = json!({"id":"S1","group":"disputed","step":"second-opinion","severity":"high","reviewer":"second-opinion","path":"src/b.rs","line":9,"text":"Race.","reason":"Locked."});
        st.follow_ups = vec![entry.clone(), disputed.clone()];
        assert!(has_entries(&st));
        write(top, &mut st).unwrap().expect("a new commit");
        let record: Value =
            serde_json::from_slice(&std::fs::read(top.join(path("T-1"))).unwrap()).unwrap();
        assert_eq!(record["schema"], SCHEMA);
        assert_eq!(record["followUps"], json!([entry, disputed]));
        // Another clone has the committed file and no run folder.
        std::fs::remove_file(top.join(path("T-1"))).unwrap();
        assert_eq!(
            committed_follow_ups(top, "T-1"),
            vec![entry.clone(), disputed.clone()]
        );
        assert!(committed_follow_ups(top, "T-2").is_empty());
        let nothing = crate::testutil::temp_dir("run-record-no-run-folder");
        let groups = crate::review_findings::groups_or_record(top, &nothing, "T-1")
            .expect("from the record");
        assert_eq!(
            groups,
            json!({
                "disputed": [{"id":"S1","step":"second-opinion","severity":"high","reviewer":"second-opinion","path":"src/b.rs","line":9,"text":"Race.","reason":"Locked."}],
                "followUps": [{"id":"R1","step":"review","severity":"low","reviewer":"review","path":"src/a.rs","line":4,"text":"Name it."}],
            })
        );
    }

    #[test]
    fn the_core_commits_the_record_once_and_keeps_the_tree_clean() {
        let repo = crate::testutil::temp_repo("run-record-write");
        let top: &Path = &repo;
        git(top, &["commit", "-q", "--allow-empty", "-m", "Base"]).unwrap();
        let base = head(top);
        let mut st = written_state();

        let commit = write(top, &mut st).unwrap().expect("a new commit").commit;
        assert_eq!(head(top), commit);
        assert_eq!(status(top), "", "the tree stays clean");
        let parents = git(top, &["rev-list", "--parents", "-n", "1", &commit]).unwrap();
        assert_eq!(parents.split_whitespace().nth(1), Some(base.as_str()));
        let changed = git(top, &["diff", "--name-only", &base, &commit]).unwrap();
        assert_eq!(changed.trim(), path("T-1"));
        let message = git(top, &["log", "-1", "--format=%s", &commit]).unwrap();
        assert_eq!(message.trim(), COMMIT_MESSAGE);
        assert_eq!(std::fs::read(top.join(path("T-1"))).unwrap(), bytes(&st));
        let written = st.run_record.clone().unwrap();
        assert_eq!(written.commit, commit);
        assert_eq!(written.sha256, adlc_evidence::sha256(&bytes(&st)));
        // The retried handover is one entry in the committed record.
        let record: Value = serde_json::from_slice(&bytes(&st)).unwrap();
        assert_eq!(record["decisions"].as_array().unwrap().len(), 2);
        assert_eq!(record["decisions"][1]["retries"], 1);

        // A restarted core or a retried done with the same state makes no second commit.
        let mut again = written_state();
        assert!(write(top, &mut again).unwrap().is_none());
        assert_eq!(head(top), commit);
        assert_eq!(again.run_record, Some(written.clone()));

        // The written copy passes the agent-write check.
        check_unwritten(top, "T-1", Some(&written)).unwrap();
    }

    #[test]
    fn a_replace_ref_does_not_change_the_tree_of_the_record_commit() {
        let repo = crate::testutil::temp_repo("run-record-replace");
        let top: &Path = &repo;
        std::fs::write(top.join("checked.txt"), "checked\n").unwrap();
        git(top, &["add", "checked.txt"]).unwrap();
        git(top, &["commit", "-q", "-m", "Checked"]).unwrap();
        let good = head(top);
        // Another commit with a tree that no step checked.
        std::fs::write(top.join("checked.txt"), "unchecked\n").unwrap();
        git(top, &["commit", "-q", "-am", "Unchecked"]).unwrap();
        let other = head(top);
        git(top, &["reset", "-q", "--hard", &good]).unwrap();
        git(top, &["replace", &good, &other]).unwrap();

        let refusal = refuse_replace_refs(top).unwrap_err();
        assert_eq!(refusal.code, "replace-ref");
        assert!(refusal.message.contains("refs/replace/"), "{refusal:?}");

        let mut st = written_state();
        let commit = write(top, &mut st).unwrap().expect("a new commit").commit;
        let changed = git(
            top,
            &[
                "--no-replace-objects",
                "diff",
                "--name-only",
                &good,
                &commit,
            ],
        )
        .unwrap();
        assert_eq!(changed.trim(), path("T-1"));
        let parent = git(
            top,
            &["--no-replace-objects", "rev-parse", &format!("{commit}^")],
        )
        .unwrap();
        assert_eq!(parent.trim(), good);

        git(top, &["replace", "-d", &good]).unwrap();
        refuse_replace_refs(top).unwrap();
    }

    #[test]
    fn a_signed_record_commit_refuses_a_clone_signing_program() {
        let repo = crate::testutil::temp_repo("run-record-signing-program");
        let top: &Path = &repo;
        git(top, &["commit", "-q", "--allow-empty", "-m", "Base"]).unwrap();
        let base = head(top);
        let planted = top.join("planted-signer");
        git(top, &["config", "commit.gpgSign", "true"]).unwrap();
        git(top, &["config", "gpg.program", &planted.to_string_lossy()]).unwrap();
        let mut st = written_state();
        let refusal = write(top, &mut st).unwrap_err();
        assert_eq!(refusal.code, "run-record-write");
        assert!(refusal.message.contains("gpg.program"), "{refusal:?}");
        assert_eq!(head(top), base);
        assert!(st.run_record.is_none());
    }

    #[test]
    fn a_changed_copy_after_the_write_is_an_agent_write() {
        let repo = crate::testutil::temp_repo("run-record-changed");
        let top: &Path = &repo;
        git(top, &["commit", "-q", "--allow-empty", "-m", "Base"]).unwrap();
        let mut st = written_state();
        write(top, &mut st).unwrap();
        let written = st.run_record.clone().unwrap();
        let file = top.join(path("T-1"));

        std::fs::write(&file, "{\"run\":\"T-1\",\"decisions\":[]}\n").unwrap();
        let refusal = check_unwritten(top, "T-1", Some(&written)).unwrap_err();
        assert_eq!(refusal.code, "run-record-forged");
        assert!(refusal.next.contains(&written.commit), "{}", refusal.next);

        // A committed change is refused after the working copy is restored.
        git(top, &["commit", "-q", "-am", "Forged change"]).unwrap();
        assert_eq!(
            check_unwritten(top, "T-1", Some(&written))
                .unwrap_err()
                .code,
            "run-record-forged"
        );
        git(
            top,
            &["checkout", "-q", &written.commit, "--", &path("T-1")],
        )
        .unwrap();
        git(top, &["commit", "-q", "-am", "Restore the record"]).unwrap();
        check_unwritten(top, "T-1", Some(&written)).unwrap();

        // A removed copy is not refused.
        git(top, &["rm", "-q", "--", &path("T-1")]).unwrap();
        git(top, &["commit", "-q", "-m", "Remove the record"]).unwrap();
        check_unwritten(top, "T-1", Some(&written)).unwrap();
    }

    #[test]
    fn the_core_restores_a_changed_record_without_a_refusal() {
        let repo = crate::testutil::temp_repo("run-record-restore");
        let top: &Path = &repo;
        git(top, &["commit", "-q", "--allow-empty", "-m", "Base"]).unwrap();
        let mut st = written_state();
        write(top, &mut st).unwrap();
        let written = st.run_record.clone().unwrap();
        let file = top.join(path("T-1"));
        let own = std::fs::read(&file).unwrap();
        let changed = "{\"run\":\"T-1\",\"decisions\":[]}\n";

        // Nothing changed: nothing to restore.
        assert_eq!(restore(top, &mut st).unwrap(), None);

        // A changed copy in the working tree and the index goes back to ADLC's bytes.
        std::fs::write(&file, changed).unwrap();
        git(top, &["add", "--", &path("T-1")]).unwrap();
        assert_eq!(restore(top, &mut st).unwrap(), Some(Restored::Checkout));
        assert_eq!(std::fs::read(&file).unwrap(), own);
        assert_eq!(status(top), "", "the tree is clean");
        assert_eq!(st.run_record, Some(written.clone()));
        check_unwritten(top, "T-1", st.run_record.as_ref()).unwrap();

        // A committed change gets one restore commit on top, and the state names it.
        std::fs::write(&file, changed).unwrap();
        git(top, &["commit", "-q", "-am", "Change the record"]).unwrap();
        let agent = head(top);
        let Some(Restored::Commit(commit)) = restore(top, &mut st).unwrap() else {
            panic!("expected a restore commit");
        };
        assert_eq!(head(top), commit);
        let parent = git(top, &["rev-parse", &format!("{commit}^")]).unwrap();
        assert_eq!(parent.trim(), agent);
        let message = git(top, &["log", "-1", "--format=%s", &commit]).unwrap();
        assert_eq!(message.trim(), RESTORE_MESSAGE);
        assert_eq!(std::fs::read(&file).unwrap(), own);
        assert_eq!(status(top), "", "the tree is clean");
        let restored = st.run_record.clone().unwrap();
        assert_eq!(
            (restored.commit.as_str(), restored.sha256.as_str()),
            (commit.as_str(), written.sha256.as_str())
        );
        check_unwritten(top, "T-1", st.run_record.as_ref()).unwrap();

        // Off the run branch ADLC makes no commit, and the check still refuses.
        std::fs::write(&file, changed).unwrap();
        git(top, &["commit", "-q", "-am", "Change it again"]).unwrap();
        git(top, &["checkout", "-q", "--detach"]).unwrap();
        assert_eq!(restore(top, &mut st).unwrap(), None);
        assert_eq!(
            check_unwritten(top, "T-1", st.run_record.as_ref())
                .unwrap_err()
                .code,
            "run-record-forged"
        );
    }

    #[test]
    fn the_record_hides_links_to_hosts_that_the_run_base_does_not_list() {
        let repo = crate::testutil::temp_repo("run-record-private-links");
        let top: &Path = &repo;
        let config = top.join(".adlc/config.json");
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        let mut st = written_state();
        st.follow_ups = vec![
            json!({"id":"R1","group":"followUps","step":"review","severity":"low","reviewer":"review","path":"src/a.rs","line":4,"text":"See https://wiki.example.internal/x and https://github.com/o/r."}),
        ];
        let rows: &[(&str, Option<&str>, bool)] = &[
            ("no setting", None, false),
            (
                "opted in",
                Some(r#"{"links":{"publicHosts":["github.com"]}}"#),
                true,
            ),
        ];
        for (name, setting, hidden) in rows {
            match setting {
                Some(text) => std::fs::write(&config, text).unwrap(),
                None => std::fs::write(&config, "{}").unwrap(),
            }
            git(top, &["add", "-A"]).unwrap();
            git(top, &["commit", "-q", "--allow-empty", "-m", name]).unwrap();
            st.signal_base = Some(crate::state::SignalBase {
                base: Some(head(top)),
                start_head: None,
            });
            st.run_record = None;
            write(top, &mut st).unwrap();
            let text = std::fs::read_to_string(top.join(path("T-1"))).unwrap();
            assert_eq!(
                !text.contains("wiki.example.internal"),
                *hidden,
                "{name}: {text}"
            );
            assert_eq!(text.contains("[private link]"), *hidden, "{name}: {text}");
            assert!(text.contains("https://github.com/o/r."), "{name}: {text}");
            assert_eq!(
                st.run_record.as_ref().unwrap().sha256,
                adlc_evidence::sha256(text.as_bytes()),
                "{name}"
            );
        }
    }

    #[test]
    fn the_write_keeps_a_differing_checkout_copy_and_other_staged_changes() {
        let repo = crate::testutil::temp_repo("run-record-staged");
        let top: &Path = &repo;
        git(top, &["commit", "-q", "--allow-empty", "-m", "Base"]).unwrap();
        let base = head(top);
        let file = top.join(path("T-1"));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{}\n").unwrap();
        std::fs::write(top.join("notes.txt"), "staged\n").unwrap();
        git(top, &["add", "--", "notes.txt"]).unwrap();

        // An untracked copy with other bytes stays, and ADLC makes no commit.
        let mut st = written_state();
        let refusal = write(top, &mut st).unwrap_err();
        assert_eq!(refusal.code, "run-record-forged");
        assert_eq!(std::fs::read(&file).unwrap(), b"{}\n");
        assert_eq!(head(top), base);
        assert_eq!(st.run_record, None);

        // A staged copy with other bytes stays too.
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{}\n").unwrap();
        git(top, &["add", "--", &path("T-1")]).unwrap();
        std::fs::write(&file, bytes(&st)).unwrap();
        assert_eq!(write(top, &mut st).unwrap_err().code, "run-record-forged");
        assert_eq!(head(top), base);

        // A copy that already holds the new bytes is fine; other staged changes stay staged.
        git(top, &["rm", "-q", "-f", "--cached", "--", &path("T-1")]).unwrap();
        let commit = write(top, &mut st).unwrap().unwrap().commit;
        let changed = git(top, &["show", "--name-only", "--format=", &commit]).unwrap();
        assert_eq!(changed.trim(), path("T-1"));
        assert_eq!(status(top), "A  notes.txt\n");
    }

    #[test]
    fn the_default_branch_and_a_detached_head_get_no_record() {
        let repo = crate::testutil::temp_repo("run-record-default");
        let top: &Path = &repo;
        git(top, &["commit", "-q", "--allow-empty", "-m", "Base"]).unwrap();
        let base = head(top);
        git(top, &["update-ref", "refs/remotes/origin/master", &base]).unwrap();
        let mut st = written_state();
        let refusal = write(top, &mut st).unwrap_err();
        assert_eq!(refusal.code, SKIPPED_DEFAULT_BRANCH);
        assert_eq!(head(top), base);
        assert_eq!(status(top), "");

        // A run without a branch, as on a detached HEAD, gets no commit either.
        git(top, &["checkout", "-q", "--detach"]).unwrap();
        st.branch = None;
        assert_eq!(write(top, &mut st).unwrap_err().code, "run-record-write");
        assert_eq!(head(top), base);
        assert_eq!(st.run_record, None);
    }

    #[test]
    fn a_moved_tip_refuses_the_ref_update() {
        let repo = crate::testutil::temp_repo("run-record-moved");
        let top: &Path = &repo;
        git(top, &["commit", "-q", "--allow-empty", "-m", "Base"]).unwrap();
        git(top, &["branch", "run-branch"]).unwrap();
        let mut st = written_state();
        st.branch = Some("run-branch".into());
        let made = write(top, &mut st).unwrap().unwrap();
        // Another writer moves the branch; taking the record back must not clobber it.
        git(top, &["update-ref", "refs/heads/run-branch", "HEAD"]).unwrap();
        assert_eq!(
            undo(top, &mut st, made).unwrap_err().code,
            "run-record-write"
        );
        let tip = git(top, &["rev-parse", "run-branch"]).unwrap();
        assert_eq!(tip.trim(), head(top));
    }

    #[test]
    fn a_branch_without_a_checkout_gets_the_commit_and_the_current_tree_stays() {
        let repo = crate::testutil::temp_repo("run-record-elsewhere");
        let top: &Path = &repo;
        git(top, &["commit", "-q", "--allow-empty", "-m", "Base"]).unwrap();
        git(top, &["branch", "run-branch"]).unwrap();
        let main = head(top);
        let mut st = written_state();
        st.branch = Some("run-branch".into());

        let commit = write(top, &mut st).unwrap().unwrap().commit;
        assert_eq!(head(top), main, "the checked-out branch does not move");
        assert_eq!(status(top), "");
        let tip = git(top, &["rev-parse", "run-branch"]).unwrap();
        assert_eq!(tip.trim(), commit);
        let held = git(top, &["show", &format!("{commit}:{}", path("T-1"))]).unwrap();
        assert_eq!(held.as_bytes(), bytes(&st));
    }

    #[test]
    fn the_record_commit_folds_the_run_files_deletes_them_and_undo_brings_them_back() {
        let repo = crate::testutil::temp_repo("run-record-fold");
        let top: &Path = &repo;
        let folder = top.join(".adlc/changes/T-1");
        std::fs::create_dir_all(&folder).unwrap();
        let files = [
            ("ticket.json", r#"{"id":"T-1"}"#),
            ("spec.md", "Synthetic spec\n"),
            (
                "questions.json",
                r#"[{"id":"D2","text":"Which name?","options":[]}]"#,
            ),
            // An empty file is deleted and not kept.
            ("premortem.json", r#"{"items":[]}"#),
            ("review-r1-tests.json", r#"{"findings":[{"id":"F1"}]}"#),
        ];
        for (name, text) in files {
            std::fs::write(folder.join(name), text).unwrap();
        }
        git(top, &["add", "-A"]).unwrap();
        git(top, &["commit", "-q", "-m", "Run files"]).unwrap();
        let tip = head(top);
        let mut st = written_state();

        // An uncommitted change to a folded file refuses, and nothing changes.
        std::fs::write(folder.join("questions.json"), "[]").unwrap();
        let refusal = write(top, &mut st).unwrap_err();
        assert!(
            refusal.message.contains("questions.json"),
            "{}",
            refusal.message
        );
        assert_eq!(head(top), tip);
        assert!(st.run_files.is_empty() && st.run_record.is_none());
        git(top, &["checkout", "--", ".adlc/changes/T-1/questions.json"]).unwrap();

        let made = write(top, &mut st).unwrap().expect("a new commit");
        assert_eq!(status(top), "", "the tree stays clean");
        let changed = git(top, &["diff", "--name-status", &tip, &made.commit]).unwrap();
        let mut changed: Vec<&str> = changed.lines().collect();
        changed.sort_unstable();
        assert_eq!(
            changed,
            [
                "A\t.adlc/changes/T-1/run-record.json",
                "D\t.adlc/changes/T-1/premortem.json",
                "D\t.adlc/changes/T-1/questions.json",
                "D\t.adlc/changes/T-1/review-r1-tests.json",
            ]
        );
        let kept = git(
            top,
            &["ls-tree", "--name-only", "HEAD", ".adlc/changes/T-1/"],
        )
        .unwrap();
        assert_eq!(
            kept.lines().collect::<Vec<_>>(),
            [
                ".adlc/changes/T-1/run-record.json",
                ".adlc/changes/T-1/spec.md",
                ".adlc/changes/T-1/ticket.json",
            ]
        );
        let record: Value =
            serde_json::from_slice(&std::fs::read(folder.join(RUN_RECORD)).unwrap()).unwrap();
        assert_eq!(
            record["runFiles"],
            json!({
                "questions.json": [{"id":"D2","text":"Which name?","options":[]}],
                "review-r1-tests.json": {"findings":[{"id":"F1"}]},
            })
        );
        assert_eq!(json!(st.run_files), record["runFiles"]);
        // Readers find the folded copy.
        assert_eq!(
            adlc_evidence::run_data::read_run_file(&folder, "questions.json").unwrap(),
            br#"[{"id":"D2","options":[],"text":"Which name?"}]"#
        );

        // A later finish keeps what it folded before and makes no commit for the same bytes.
        let mut again = st.clone();
        assert!(write(top, &mut again).unwrap().is_none());

        // Undo brings back the files, their index entries and the state.
        undo(top, &mut st, made).unwrap();
        assert_eq!(head(top), tip);
        assert_eq!(status(top), "", "the tree stays clean");
        for (name, text) in files {
            assert_eq!(std::fs::read_to_string(folder.join(name)).unwrap(), text);
        }
        assert!(st.run_files.is_empty());
        assert_eq!(st.run_record, None);

        // A passing done folds the files at once, except while the planner still edits them and
        // in an eval run (contract §7.2, "Folded run files").
        let dir = top.join(".git/adlc-test-run");
        std::fs::create_dir_all(&dir).unwrap();
        let rows: &[(&str, &str, bool, bool)] = &[
            ("plan", "plan", false, false),
            ("questions", "questions", false, false),
            ("eval run", "review", true, false),
            ("plan approval", "plan-approval", false, true),
            ("nothing left to fold", "review", false, false),
        ];
        for (name, step, eval, folds) in rows {
            let before = head(top);
            let mut st = written_state();
            st.eval = *eval;
            after_done(top, &dir, &mut st, step);
            assert_eq!(head(top) != before, *folds, "{name}");
            assert_eq!(status(top), "", "{name}: the tree stays clean");
            if *folds {
                let kept = git(
                    top,
                    &["ls-tree", "--name-only", "HEAD", ".adlc/changes/T-1/"],
                )
                .unwrap();
                assert_eq!(
                    kept.lines().collect::<Vec<_>>(),
                    [
                        ".adlc/changes/T-1/run-record.json",
                        ".adlc/changes/T-1/spec.md",
                        ".adlc/changes/T-1/ticket.json",
                    ],
                    "{name}"
                );
                let saved: Value =
                    serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap())
                        .unwrap();
                assert_eq!(
                    saved["runRecord"]["commit"].as_str(),
                    st.run_record.as_ref().map(|w| w.commit.as_str()),
                    "{name}"
                );
                assert!(saved["runFiles"]["questions.json"].is_array(), "{name}");
            }
        }
    }

    #[test]
    fn undo_restores_the_branch_the_checkout_and_the_state() {
        let repo = crate::testutil::temp_repo("run-record-undo");
        let top: &Path = &repo;
        git(top, &["commit", "-q", "--allow-empty", "-m", "Base"]).unwrap();
        let mut st = written_state();
        let first = write(top, &mut st).unwrap().unwrap();
        let written = st.run_record.clone();
        let tip = head(top);
        assert_eq!(tip, first.commit);

        // A newer answer changes the bytes, so ADLC amends the unpushed record commit,
        // keeping one record commit on top of Base; undo still returns to the first commit.
        st.answers.push(answer(
            "D2",
            "Use the short form",
            None,
            AnswerBy::Owner,
            50,
        ));
        let base_before = git(top, &["rev-parse", "HEAD^"]).unwrap().trim().to_owned();
        let second = write(top, &mut st).unwrap().unwrap();
        assert_ne!(head(top), tip);
        assert_eq!(
            git(top, &["rev-parse", "HEAD^"]).unwrap().trim(),
            base_before,
            "unpushed record commit is amended in place"
        );
        // Once pushed, a later write stacks a new record commit instead of amending.
        let mut pushed_st = st.clone();
        pushed_st.branch_pushed = Some(head(top));
        pushed_st
            .answers
            .push(answer("D3", "Keep history", None, AnswerBy::Owner, 60));
        let stacked = write(top, &mut pushed_st).unwrap().unwrap();
        assert_eq!(
            git(top, &["rev-parse", "HEAD^"]).unwrap().trim(),
            second.commit,
            "pushed record commit is never amended"
        );
        undo(top, &mut pushed_st, stacked).unwrap();
        undo(top, &mut st, second).unwrap();
        assert_eq!(head(top), tip);
        assert_eq!(status(top), "", "the tree stays clean");
        assert_eq!(st.run_record, written);
        check_unwritten(top, "T-1", written.as_ref()).unwrap();

        // Undoing the first record removes the file and its index entry.
        undo(top, &mut st, first).unwrap();
        assert_eq!(status(top), "");
        assert!(!top.join(path("T-1")).exists());
        assert_eq!(st.run_record, None);
    }
}
