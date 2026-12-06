//! The core-owned record of a run's decisions (contract 7.2, "The decision record").
//!
//! The record is derived from the answers in run state. Agents never write it.
use crate::git::git;
use crate::refusal::Refusal;
use crate::state::{Answer, AnswerBy, RunState, RunStatus};
use adlc_evidence::run_data::DECISION_RECORD;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::Path;

/// The record's path, relative to the repository root.
pub fn path(run: &str) -> String {
    format!(".adlc/changes/{run}/{DECISION_RECORD}")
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
    let stopped = st.stopped.as_ref()?;
    let by = stopped["by"].as_str().unwrap_or("owner");
    if st.status != RunStatus::Stopped || by == "eval" {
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
    if let Some(step) = &st.stopped_step {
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
    if let Some(at) = st.stopped_at {
        entry.insert("answeredAt".into(), json!(at));
    }
    Some(Value::Object(entry))
}

/// The entry for one move of the run onto a newer base. The agent asked for it, and the core
/// checked and made it.
fn rebase_entry(rebase: &crate::state::Rebase) -> Value {
    json!({
        "id": "rebase",
        "kind": "rebase",
        "source": "agent",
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
    decisions.extend(stop_entry(st, &answers));
    json!({"run": st.run, "decisions": decisions})
}

/// Whether the record has at least one entry.
pub fn has_entries(st: &RunState) -> bool {
    build(st)["decisions"]
        .as_array()
        .is_some_and(|decisions| !decisions.is_empty())
}

/// The exact bytes the core writes for a run's record.
pub fn bytes(st: &RunState) -> Vec<u8> {
    let mut text = serde_json::to_vec_pretty(&build(st)).expect("a JSON value serializes");
    text.push(b'\n');
    text
}

/// The record that the core last committed for a run: the commit and the digest of its bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Written {
    pub commit: String,
    pub sha256: String,
}

/// The commit message of the core's record commit.
pub const COMMIT_MESSAGE: &str = "chore(adlc): record run decisions";

fn forged(run: &str, written: Option<&Written>) -> Refusal {
    let path = path(run);
    match written {
        None => Refusal::new(
            "decision-record-forged",
            format!("{path} exists, but the core has not written the decision record."),
            format!(
                "Remove {path} and commit the removal, then call done. Only the core writes the decision record."
            ),
        ),
        Some(written) => Refusal::new(
            "decision-record-forged",
            format!(
                "{path} differs from the decision record that the core wrote in commit {}.",
                written.commit
            ),
            format!(
                "Run `git checkout {} -- {path}` and commit the result, then call done. Only the core writes the decision record.",
                written.commit
            ),
        ),
    }
}

fn unreadable(path: &str, error: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        "decision-record-unreadable",
        format!("Cannot inspect {path}: {error}."),
        "Make the run folder readable, then call done.",
    )
}

/// Refuses a record in the working tree or at HEAD that the core did not write. Before the
/// core writes the record, any copy is an agent write. After it writes one, a copy must hold
/// the written bytes.
pub(crate) fn check_unwritten(
    top: &Path,
    run: &str,
    written: Option<&Written>,
) -> Result<(), Refusal> {
    let path = path(run);
    let matches = |bytes: &[u8]| {
        written.is_some_and(|written| adlc_evidence::sha256(bytes) == written.sha256)
    };
    match std::fs::symlink_metadata(top.join(&path)) {
        Ok(meta) if written.is_some() && meta.is_file() => {
            let bytes = std::fs::read(top.join(&path)).map_err(|e| unreadable(&path, e))?;
            if !matches(&bytes) {
                return Err(forged(run, written));
            }
        }
        Ok(_) => return Err(forged(run, written)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(unreadable(&path, error)),
    }
    let born = read(top, &["rev-parse", "--verify", "-q", "HEAD^{tree}"])?;
    if !born.status.success() {
        return Ok(());
    }
    let listed = read_text(top, &["ls-tree", "-z", "HEAD", "--", &path])?;
    if listed.is_empty() {
        return Ok(());
    }
    if written.is_none() || !listed.starts_with("100644 blob ") {
        return Err(forged(run, written));
    }
    let committed = read(top, &["cat-file", "blob", &format!("HEAD:{path}")])?;
    if !committed.status.success() || !matches(&committed.stdout) {
        return Err(forged(run, written));
    }
    Ok(())
}

fn write_failed(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "decision-record-write",
        message,
        "Fix the Git or file error, then call done again. The core writes the decision record itself.",
    )
}

/// Reads with the hardened reader: replace refs, grafts, fsmonitor and clone programs are off,
/// so a read sees the objects that the certificate covers.
fn read(top: &Path, args: &[&str]) -> Result<std::process::Output, Refusal> {
    let mut command = adlc_evidence::git_read_command(top)
        .map_err(|e| Refusal::new("decision-record-write", e.message, e.next))?;
    command.args(args);
    let verb = if args[0] == "-C" { args[2] } else { args[0] };
    adlc_evidence::git_output(&mut command, &[])
        .map_err(|e| write_failed(format!("Cannot run git {verb}: {e}.")))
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
            "The clone holds the replace ref {name}. A replace ref makes git show one commit in place of another, so the core does not certify while one exists."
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
        .map_err(|e| Refusal::new("decision-record-write", e.message, e.next))?;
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
            "git {verb} failed while writing the decision record: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output.stdout)
}

fn line(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).trim().to_string()
}

/// The worktree of the clone that has `branch` checked out, if any.
fn checkout_of(top: &Path, branch: &str) -> Result<Option<std::path::PathBuf>, Refusal> {
    let listed = git(top, &["worktree", "list", "--porcelain", "-z"])?;
    let wanted = format!("branch refs/heads/{branch}");
    let mut current: Option<&str> = None;
    for field in listed.split('\0') {
        if let Some(path) = field.strip_prefix("worktree ") {
            current = Some(path);
        } else if field == wanted
            && let Some(path) = current
        {
            return Ok(Some(std::path::PathBuf::from(path)));
        }
    }
    Ok(None)
}

/// Puts the record's bytes into a checkout's working tree. Every folder on the way must be a
/// real folder, and the file, when present, a regular file.
fn place(checkout: &Path, run: &str, bytes: &[u8]) -> Result<(), Refusal> {
    let mut dir = checkout.to_path_buf();
    for part in [".adlc", "changes", run] {
        dir.push(part);
        match std::fs::symlink_metadata(&dir) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {
                return Err(write_failed(format!(
                    "{} is not a folder, so the core cannot write the decision record.",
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
    let file = dir.join(DECISION_RECORD);
    match std::fs::symlink_metadata(&file) {
        Ok(meta) if !meta.is_file() => {
            return Err(write_failed(format!(
                "{} is not a regular file, so the core cannot write the decision record.",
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

/// The refusal code for a write that the core skips on origin's default branch.
pub(crate) const SKIPPED_DEFAULT_BRANCH: &str = "decision-record-default-branch";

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
    run: &str,
    at_tip: Option<&[u8]>,
    bytes: &[u8],
    written: Option<&Written>,
) -> Result<(), Refusal> {
    let record = path(run);
    let file = checkout.join(&record);
    let dirty = |copy: &[u8]| copy != bytes && Some(copy) != at_tip;
    match std::fs::symlink_metadata(&file) {
        Ok(meta) if meta.is_file() => {
            let copy = std::fs::read(&file).map_err(|e| unreadable(&record, e))?;
            if dirty(&copy) {
                return Err(forged(run, written));
            }
        }
        Ok(_) => return Err(forged(run, written)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(unreadable(&record, error)),
    }
    let checkout = checkout.to_string_lossy();
    let staged = read(
        top,
        &["-C", &checkout, "cat-file", "blob", &format!(":{record}")],
    )?;
    if staged.status.success() && dirty(&staged.stdout) {
        return Err(forged(run, written));
    }
    Ok(())
}

/// A record commit that the core made, with what it needs to take the commit back.
#[derive(Debug)]
pub(crate) struct Commit {
    pub commit: String,
    tip: String,
    reference: String,
    checkout: Option<std::path::PathBuf>,
    /// The record's blob id and bytes at the old tip, when it held one.
    before: Option<(String, Vec<u8>)>,
    previous: Option<Written>,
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
/// its only parent and changes only the record. When a worktree of the clone has the branch
/// checked out, its file and index entry follow, so the tree stays clean. When the tip already
/// holds the same bytes, the core makes no commit. On success, `st.decision_record` names the
/// commit that holds the bytes. Returns the new commit, if the core made one.
pub(crate) fn write(top: &Path, st: &mut RunState) -> Result<Option<Commit>, Refusal> {
    let Some(branch) = st.branch.clone() else {
        return Err(write_failed(
            "The run has no branch, so the core cannot commit the decision record.",
        ));
    };
    let record = path(&st.run);
    let bytes = bytes(st);
    let sha256 = adlc_evidence::sha256(&bytes);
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
            "Branch {branch} has no commit, so the core cannot commit the decision record."
        )));
    }
    let tip = line(tip.stdout);
    if default_branch(top).as_deref() == Some(branch.as_str()) {
        return Err(Refusal::new(
            SKIPPED_DEFAULT_BRANCH,
            format!(
                "Branch {branch} is origin's default branch, so the core does not commit the decision record there."
            ),
            "Run the work on its own branch to keep the decision record in a commit.",
        ));
    }
    let held = read(top, &["cat-file", "blob", &format!("{tip}:{record}")])?;
    if held.status.success() && held.stdout == bytes {
        st.decision_record = Some(Written {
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
    let checkout = checkout_of(top, &branch)?;
    if let Some(checkout) = &checkout {
        check_checkout_copy(
            top,
            checkout,
            &st.run,
            held.status.success().then_some(held.stdout.as_slice()),
            &bytes,
            st.decision_record.as_ref(),
        )?;
    }
    let sign = crate::git::git_input(top, &["config", "--bool", "commit.gpgSign"], &[])
        .is_ok_and(|output| line(output.stdout) == "true");
    if sign {
        // A signed write runs the signing program, so refuse one named by clone config.
        adlc_evidence::signing_programs(top)
            .map_err(|e| Refusal::new("decision-record-write", e.message, e.next))?;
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
            COMMIT_MESSAGE,
        ],
        &[],
        None,
    )
    .map_err(|refusal| {
        if sign {
            Refusal::new(
                "decision-record-write",
                format!(
                    "This clone signs commits (commit.gpgSign), and signing the decision record commit failed: {}",
                    refusal.message
                ),
                "Make commit signing work without a prompt (for example, load the key into its agent), then call done again.",
            )
        } else {
            refusal
        }
    })?);
    verify_record_commit(top, &tip, &commit, &record)?;
    if let Some(checkout) = &checkout {
        place(checkout, &st.run, &bytes)?;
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
    }
    let previous = st.decision_record.replace(Written {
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
    }))
}

/// Refuses a record commit that is not the tip plus the record. The hardened reader checks the
/// parent and the changed paths before the branch moves.
fn verify_record_commit(top: &Path, tip: &str, commit: &str, record: &str) -> Result<(), Refusal> {
    let parents = read_text(top, &["rev-parse", &format!("{commit}^@")])?;
    let changed = read_text(
        top,
        &[
            "diff-tree",
            "--no-renames",
            "--name-only",
            "-z",
            "-r",
            tip,
            commit,
        ],
    )?;
    let changed: Vec<&str> = changed.split('\0').filter(|p| !p.is_empty()).collect();
    if parents.trim() != tip || changed != [record] {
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
            "adlc: take back the decision record",
            &made.reference,
            &made.tip,
            &made.commit,
        ],
        &[],
        None,
    )?;
    let record = path(&st.run);
    if let Some(checkout) = &made.checkout {
        let file = checkout.join(&record);
        match &made.before {
            Some((_, bytes)) => place(checkout, &st.run, bytes)?,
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
    }
    st.decision_record = made.previous;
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
    common.join(format!("adlc-next-decision-record-{run}.index"))
}

/// Whether the tip of the run branch holds a file in the run folder. A branch with no commit
/// counts as holding it, so that the write reports the missing commit.
fn folder_on_branch(top: &Path, st: &RunState) -> bool {
    let Some(branch) = &st.branch else {
        return true;
    };
    let folder = format!(".adlc/changes/{}/", st.run);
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
/// never commits on top of a certified commit. When the core cannot read the run's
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
            "The core cannot read the run's statements ({error}), so the stop adds no commit that could follow a certified commit."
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
    let mut event =
        json!({"ts": crate::engine::now_millis(), "event": "decision-record", "moment": "stop"});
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
    match write(&repo.top, st) {
        Ok(commit) => {
            event["outcome"] = json!(if commit.is_some() {
                "written"
            } else {
                "unchanged"
            });
            event["commit"] = json!(st.decision_record.as_ref().map(|w| &w.commit));
            if let Err(error) = crate::state::save_atomic(&dir, st) {
                event["outcome"] = json!("failed");
                event["reason"] = json!(format!(
                    "The record is committed, but the run state could not be saved: {error}."
                ));
            }
        }
        Err(refusal)
            if matches!(
                refusal.code,
                SKIPPED_DEFAULT_BRANCH | "decision-record-forged"
            ) =>
        {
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
    fn a_proxy_note_stays_apart_from_the_owners_reply() {
        let mut st = state();
        st.answers = vec![
            answer("D1", "Keep", None, AnswerBy::Proxy, 20),
            answer("D2", "Short", Some("short, please"), AnswerBy::Owner, 30),
        ];
        st.proxy_sources
            .insert("D1".into(), "advisor session".into());
        st.proxy_notes
            .insert("D1".into(), "Keep it only behind a flag".into());
        // A stale note for an owner answer never shows.
        st.proxy_notes.insert("D2".into(), "not shown".into());
        let built = build(&st);
        let entries = built["decisions"].as_array().unwrap();
        assert_eq!(entries[0]["proxyNote"], "Keep it only behind a flag");
        assert!(entries[0].get("reply").is_none(), "{built}");
        assert!(entries[1].get("proxyNote").is_none(), "{built}");
        assert_eq!(entries[1]["reply"], "short, please");
    }

    #[test]
    fn entries_carry_source_kind_and_timestamps() {
        let mut st = state();
        st.answers = vec![
            answer("D1", "Keep", Some("1"), AnswerBy::Owner, 20),
            answer("D2", "Use the short form", None, AnswerBy::Away, 30),
            answer(
                "approval-0123456789ab",
                "approve",
                None,
                AnswerBy::Express,
                40,
            ),
            answer("handover-build", "retry", None, AnswerBy::Owner, 50),
            answer("test-command", "make test", None, AnswerBy::Owner, 60),
        ];
        assert_eq!(
            build(&st),
            json!({"run": "T-1", "decisions": [
                {"id": "D1", "kind": "planning", "source": "owner", "question": "Question D1?",
                 "options": ["Keep", "Drop"], "answer": "Keep", "reply": "1",
                 "askedAt": 10, "answeredAt": 20},
                {"id": "D2", "kind": "planning", "source": "away", "question": "Question D2?",
                 "answer": "Use the short form", "askedAt": 10, "answeredAt": 30},
                {"id": "approval-0123456789ab", "kind": "approval", "source": "express",
                 "answer": "approve", "answeredAt": 40},
                {"id": "handover-build", "kind": "handover", "source": "owner",
                 "answer": "retry", "answeredAt": 50},
                {"id": "test-command", "kind": "core", "source": "owner",
                 "answer": "make test", "answeredAt": 60},
            ]})
        );
    }

    #[test]
    fn eval_answers_stay_out() {
        let mut st = state();
        st.answers = vec![
            answer("D1", "Drop", None, AnswerBy::Eval, 20),
            answer("approval-0123456789ab", "approve", None, AnswerBy::Eval, 30),
            answer("D2", "Short", None, AnswerBy::Owner, 40),
        ];
        let record = build(&st);
        let ids: Vec<_> = record["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["D2"]);
    }

    #[test]
    fn a_replaced_answer_keeps_both_entries_in_order() {
        let mut st = state();
        st.answers = vec![
            answer("D1", "Keep", None, AnswerBy::Away, 20),
            answer("D1", "Drop", None, AnswerBy::Owner, 30),
        ];
        let record = build(&st);
        assert_eq!(record["decisions"][0]["source"], "away");
        assert_eq!(record["decisions"][1]["source"], "owner");
        assert_eq!(record["decisions"][1]["answer"], "Drop");
    }

    #[test]
    fn refused_replies_fold_into_the_answer_that_follows() {
        let mut st = state();
        st.refuse_reply("D1", "yes", "unclear-answer", 15);
        st.refuse_reply("D1", "3", "not-an-answer", 18);
        st.refuse_reply("D2", "", "not-an-answer", 19);
        st.answers = vec![
            answer("D1", "Keep", Some("1"), AnswerBy::Owner, 20),
            answer("D2", "Short", None, AnswerBy::Owner, 30),
        ];
        // A reply refused after the last answer to a question stays out.
        st.refuse_reply("D1", "later", "unclear-answer", 40);
        let record = build(&st);
        assert_eq!(
            record["decisions"][0]["refused"],
            json!([
                {"reply": "yes", "code": "unclear-answer", "at": 15},
                {"reply": "3", "code": "not-an-answer", "at": 18},
            ])
        );
        assert_eq!(
            record["decisions"][1]["refused"],
            json!([{"reply": "", "code": "not-an-answer", "at": 19}])
        );
    }

    #[test]
    fn a_replacement_carries_only_the_replies_refused_after_the_first_answer() {
        let mut st = state();
        st.refuse_reply("D1", "maybe", "unclear-answer", 15);
        st.refuse_reply("D1", "9", "not-an-answer", 25);
        st.answers = vec![
            answer("D1", "Keep", None, AnswerBy::Away, 20),
            answer("D1", "Drop", None, AnswerBy::Owner, 30),
        ];
        let record = build(&st);
        assert_eq!(record["decisions"][0]["refused"][0]["reply"], "maybe");
        assert_eq!(record["decisions"][1]["refused"][0]["reply"], "9");
        assert_eq!(
            record["decisions"][1]["refused"].as_array().unwrap().len(),
            1
        );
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

    #[test]
    fn handover_retries_fold_into_the_final_entry() {
        let mut st = state();
        st.refuse_reply("handover-build", "yes", "unclear-answer", 45);
        st.answers = vec![
            answer("handover-build", "retry", None, AnswerBy::Owner, 50),
            answer("handover-test", "retry", None, AnswerBy::Owner, 55),
            answer("handover-build", "retry", None, AnswerBy::Eval, 58),
            answer("handover-build", "retry", None, AnswerBy::Policy, 60),
            answer("handover-build", "stop", None, AnswerBy::Owner, 70),
        ];
        st.status = RunStatus::Stopped;
        st.stopped = Some(
            json!({"by":"owner","moment":"handover-build","policy":"stop",
            "question":"handover-build","reason":"The owner chose to stop at handover-build."}),
        );
        st.stopped_at = Some(70);
        assert_eq!(
            build(&st)["decisions"],
            json!([
                {"id": "handover-test", "kind": "handover", "source": "owner",
                 "answer": "retry", "answeredAt": 55},
                {"id": "handover-build", "kind": "handover", "source": "owner", "answer": "stop",
                 "refused": [{"reply": "yes", "code": "unclear-answer", "at": 45}],
                 "retries": 2, "answeredAt": 70},
            ])
        );
    }

    #[test]
    fn a_stop_is_recorded_once() {
        let mut st = state();
        st.answers = vec![answer("D1", "Keep", None, AnswerBy::Owner, 20)];
        st.status = RunStatus::Stopped;
        st.stopped = Some(
            json!({"by":"owner","moment":"build","policy":"stop","question":null,
            "reason":"The owner stopped this run."}),
        );
        st.stopped_at = Some(90);
        st.stopped_step = Some("build".into());
        assert_eq!(
            build(&st)["decisions"][1],
            json!({"id": "stop", "kind": "stop", "source": "owner", "step": "build",
                   "answer": "stop", "reason": "The owner stopped this run.", "answeredAt": 90})
        );
        assert_eq!(build(&st)["decisions"].as_array().unwrap().len(), 2);

        // An undo stop records `undo`. An older run has no stop time or step.
        st.stopped = Some(
            json!({"by":"owner","moment":"build","policy":"undo","question":null,
            "reason":"The owner undid the starting message."}),
        );
        st.stopped_at = None;
        st.stopped_step = None;
        assert_eq!(
            build(&st)["decisions"][1],
            json!({"id": "stop", "kind": "stop", "source": "owner", "answer": "undo",
                   "reason": "The owner undid the starting message."})
        );

        // A policy stop at an unanswered question is its own entry.
        st.stopped = Some(
            json!({"by":"policy","moment":"person-needed","question":"D2",
            "gates":[],"reason":"Question D2 needs a person."}),
        );
        assert_eq!(build(&st)["decisions"][1]["source"], "policy");

        // An answer `stop` to the stopping question is the only stop entry.
        st.answers
            .push(answer("not-run-tests", "stop", None, AnswerBy::Owner, 95));
        st.stopped = Some(
            json!({"by":"owner","moment":"not-run-tests","policy":"stop",
            "question":"not-run-tests","reason":"The owner chose to stop at not-run-tests."}),
        );
        let record = build(&st);
        assert_eq!(record["decisions"].as_array().unwrap().len(), 2);
        assert_eq!(record["decisions"][1]["id"], "not-run-tests");
    }

    #[test]
    fn eval_stops_and_open_runs_have_no_stop_entry() {
        let mut st = state();
        st.stopped = Some(json!({"by":"eval","moment":"handover","policy":"retry",
            "question":"handover-build","reason":"Eval stop."}));
        st.status = RunStatus::Stopped;
        st.stopped_at = Some(10);
        assert_eq!(build(&st)["decisions"], json!([]));
        st.stopped = Some(json!({"by":"owner","moment":"build","policy":"stop","question":null}));
        st.status = RunStatus::Open;
        assert_eq!(build(&st)["decisions"], json!([]));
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
    fn bytes_are_stable_pretty_json_with_a_final_newline() {
        let mut st = state();
        st.answers = vec![answer("D1", "Keep", None, AnswerBy::Owner, 20)];
        let text = bytes(&st);
        assert_eq!(text, bytes(&st));
        assert!(text.ends_with(b"}\n"));
        let parsed: Value = serde_json::from_slice(&text).unwrap();
        assert_eq!(parsed, build(&st));
    }

    #[test]
    fn the_record_name_is_listed_run_data() {
        assert!(adlc_evidence::run_data::listed(DECISION_RECORD));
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
        let repo = crate::testutil::temp_repo("decision-record-forged");
        let top: &Path = &repo;
        // An unborn HEAD with no record passes.
        check_unwritten(top, "T-1", None).unwrap();
        git(top, &["commit", "-q", "--allow-empty", "-m", "Base"]).unwrap();
        check_unwritten(top, "T-1", None).unwrap();

        let file = top.join(path("T-1"));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{}\n").unwrap();
        let refusal = check_unwritten(top, "T-1", None).unwrap_err();
        assert_eq!(refusal.code, "decision-record-forged");
        assert!(
            refusal.next.contains("Only the core writes"),
            "{}",
            refusal.next
        );

        // A committed copy is refused even after the working copy is gone.
        git(top, &["add", "--", &path("T-1")]).unwrap();
        git(top, &["commit", "-q", "-m", "Forged record"]).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert_eq!(
            check_unwritten(top, "T-1", None).unwrap_err().code,
            "decision-record-forged"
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
    fn the_core_commits_the_record_once_and_keeps_the_tree_clean() {
        let repo = crate::testutil::temp_repo("decision-record-write");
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
        let written = st.decision_record.clone().unwrap();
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
        assert_eq!(again.decision_record, Some(written.clone()));

        // The written copy passes the agent-write check.
        check_unwritten(top, "T-1", Some(&written)).unwrap();
    }

    #[test]
    fn a_replace_ref_does_not_change_the_tree_of_the_record_commit() {
        let repo = crate::testutil::temp_repo("decision-record-replace");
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
        let repo = crate::testutil::temp_repo("decision-record-signing-program");
        let top: &Path = &repo;
        git(top, &["commit", "-q", "--allow-empty", "-m", "Base"]).unwrap();
        let base = head(top);
        let planted = top.join("planted-signer");
        git(top, &["config", "commit.gpgSign", "true"]).unwrap();
        git(top, &["config", "gpg.program", &planted.to_string_lossy()]).unwrap();
        let mut st = written_state();
        let refusal = write(top, &mut st).unwrap_err();
        assert_eq!(refusal.code, "decision-record-write");
        assert!(refusal.message.contains("gpg.program"), "{refusal:?}");
        assert_eq!(head(top), base);
        assert!(st.decision_record.is_none());
    }

    #[test]
    fn a_changed_copy_after_the_write_is_an_agent_write() {
        let repo = crate::testutil::temp_repo("decision-record-changed");
        let top: &Path = &repo;
        git(top, &["commit", "-q", "--allow-empty", "-m", "Base"]).unwrap();
        let mut st = written_state();
        write(top, &mut st).unwrap();
        let written = st.decision_record.clone().unwrap();
        let file = top.join(path("T-1"));

        std::fs::write(&file, "{\"run\":\"T-1\",\"decisions\":[]}\n").unwrap();
        let refusal = check_unwritten(top, "T-1", Some(&written)).unwrap_err();
        assert_eq!(refusal.code, "decision-record-forged");
        assert!(refusal.next.contains(&written.commit), "{}", refusal.next);

        // A committed change is refused after the working copy is restored.
        git(top, &["commit", "-q", "-am", "Forged change"]).unwrap();
        assert_eq!(
            check_unwritten(top, "T-1", Some(&written))
                .unwrap_err()
                .code,
            "decision-record-forged"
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
    fn the_write_keeps_a_differing_checkout_copy_and_other_staged_changes() {
        let repo = crate::testutil::temp_repo("decision-record-staged");
        let top: &Path = &repo;
        git(top, &["commit", "-q", "--allow-empty", "-m", "Base"]).unwrap();
        let base = head(top);
        let file = top.join(path("T-1"));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{}\n").unwrap();
        std::fs::write(top.join("notes.txt"), "staged\n").unwrap();
        git(top, &["add", "--", "notes.txt"]).unwrap();

        // An untracked copy with other bytes stays, and the core makes no commit.
        let mut st = written_state();
        let refusal = write(top, &mut st).unwrap_err();
        assert_eq!(refusal.code, "decision-record-forged");
        assert_eq!(std::fs::read(&file).unwrap(), b"{}\n");
        assert_eq!(head(top), base);
        assert_eq!(st.decision_record, None);

        // A staged copy with other bytes stays too.
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{}\n").unwrap();
        git(top, &["add", "--", &path("T-1")]).unwrap();
        std::fs::write(&file, bytes(&st)).unwrap();
        assert_eq!(
            write(top, &mut st).unwrap_err().code,
            "decision-record-forged"
        );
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
        let repo = crate::testutil::temp_repo("decision-record-default");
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
        assert_eq!(
            write(top, &mut st).unwrap_err().code,
            "decision-record-write"
        );
        assert_eq!(head(top), base);
        assert_eq!(st.decision_record, None);
    }

    #[test]
    fn a_moved_tip_refuses_the_ref_update() {
        let repo = crate::testutil::temp_repo("decision-record-moved");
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
            "decision-record-write"
        );
        let tip = git(top, &["rev-parse", "run-branch"]).unwrap();
        assert_eq!(tip.trim(), head(top));
    }

    #[test]
    fn a_branch_without_a_checkout_gets_the_commit_and_the_current_tree_stays() {
        let repo = crate::testutil::temp_repo("decision-record-elsewhere");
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
    fn a_branch_with_no_commit_refuses_the_write() {
        let repo = crate::testutil::temp_repo("decision-record-unborn");
        let mut st = written_state();
        let refusal = write(&repo, &mut st).unwrap_err();
        assert_eq!(refusal.code, "decision-record-write");
        assert_eq!(st.decision_record, None);
    }

    #[test]
    fn undo_restores_the_branch_the_checkout_and_the_state() {
        let repo = crate::testutil::temp_repo("decision-record-undo");
        let top: &Path = &repo;
        git(top, &["commit", "-q", "--allow-empty", "-m", "Base"]).unwrap();
        let mut st = written_state();
        let first = write(top, &mut st).unwrap().unwrap();
        let written = st.decision_record.clone();
        let tip = head(top);
        assert_eq!(tip, first.commit);

        // A newer answer changes the bytes, so the core commits again; then takes it back.
        st.answers.push(answer(
            "D2",
            "Use the short form",
            None,
            AnswerBy::Owner,
            50,
        ));
        let second = write(top, &mut st).unwrap().unwrap();
        assert_ne!(head(top), tip);
        undo(top, &mut st, second).unwrap();
        assert_eq!(head(top), tip);
        assert_eq!(status(top), "", "the tree stays clean");
        assert_eq!(st.decision_record, written);
        check_unwritten(top, "T-1", written.as_ref()).unwrap();

        // Undoing the first record removes the file and its index entry.
        undo(top, &mut st, first).unwrap();
        assert_eq!(status(top), "");
        assert!(!top.join(path("T-1")).exists());
        assert_eq!(st.decision_record, None);
    }
}
