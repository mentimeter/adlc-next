//! `learn verify`: checks that a learn statement binds a learn pull request (contract §7.1,
//! "Verify a learn pull request").
//!
//! The check is read-only and local. It reads the statement file and the git objects of the
//! pull request head and its base. It asks no host and calls no model. It does not check the
//! signature of the statement: `gh attestation verify` does that, and the reply names the
//! command.

use super::ci;
use super::propose::{LEDGER_PATH, base_file, base_ledger_text};
use crate::refusal::Refusal;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

/// The largest statement file that `learn verify` reads.
const MAX_STATEMENT: u64 = 1 << 20;

fn refusal(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "learn-verify",
        message,
        "Do not merge the learn pull request. Close it, then start the learn job again so it opens a new one.",
    )
}

fn input_refusal(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "learn-verify",
        message,
        "Pass --statement the learn statement file from the artifact of the workflow run, and --head the head commit of the learn pull request.",
    )
}

fn hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `text` is `sha256:` and 64 lowercase hexadecimal characters.
pub(super) fn digest_ok(text: &str) -> bool {
    text.strip_prefix("sha256:")
        .is_some_and(|rest| hex(rest, 64))
}

/// Reads the stored bytes of a statement: compact JSON and one newline, exactly as
/// `learn propose --statement` writes them.
fn read_statement(path: &Path) -> Result<(String, Value), Refusal> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| input_refusal(format!("Cannot read {}: {e}.", path.display())))?;
    if !meta.is_file() {
        return Err(input_refusal(format!(
            "{} is not a regular file.",
            path.display()
        )));
    }
    if meta.len() > MAX_STATEMENT {
        return Err(input_refusal(format!(
            "{} is larger than a learn statement can be.",
            path.display()
        )));
    }
    let bytes = std::fs::read(path)
        .map_err(|e| input_refusal(format!("Cannot read {}: {e}.", path.display())))?;
    let text =
        String::from_utf8(bytes).map_err(|_| refusal("The statement file is not UTF-8 text."))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|_| refusal("The statement file is not one JSON object."))?;
    if ci::stored(&value) != text {
        return Err(refusal(
            "The statement file is not in the stored form: compact JSON with sorted keys and one newline.",
        ));
    }
    Ok((text, value))
}

/// The fields of a statement that the pull request must match.
struct Bound<'a> {
    base: &'a str,
    ledger: Option<&'a str>,
    branch: &'a str,
    files: &'a str,
    input_digest: &'a str,
}

/// Checks the shape of a learn statement and returns the fields that bind the pull request.
fn bound(value: &Value) -> Result<Bound<'_>, Refusal> {
    let shape = |what: &str| refusal(format!("The statement is not a learn statement: {what}."));
    if value["_type"] != adlc_evidence::STATEMENT_TYPE {
        return Err(shape("its _type is wrong"));
    }
    if value["predicateType"] != ci::PREDICATE_TYPE {
        return Err(shape("its predicateType is not the learn-run type"));
    }
    let predicate = &value["predicate"];
    let input_digest = predicate["inputDigest"]
        .as_str()
        .filter(|digest| digest_ok(digest))
        .ok_or_else(|| shape("inputDigest is not a SHA-256 digest"))?;
    let subject = value["subject"]
        .as_array()
        .filter(|subject| subject.len() == 1)
        .ok_or_else(|| shape("it does not have exactly one subject"))?;
    if subject[0]["name"] != ci::SUBJECT
        || subject[0]["digest"]["sha256"].as_str() != input_digest.strip_prefix("sha256:")
    {
        return Err(shape("its subject is not the input digest"));
    }
    let base = predicate["base"]
        .as_str()
        .filter(|base| adlc_evidence::object_id(base))
        .ok_or_else(|| shape("base is not a commit id"))?;
    let ledger = match &predicate["ledger"] {
        Value::Null => None,
        Value::String(digest) if digest_ok(digest) => Some(digest.as_str()),
        _ => return Err(shape("ledger is not a SHA-256 digest or null")),
    };
    let proposal = &predicate["proposal"];
    if proposal.is_null() {
        return Err(refusal(
            "The statement proposes nothing, so no pull request can match it.",
        ));
    }
    let branch = proposal["branch"]
        .as_str()
        .filter(|branch| branch.starts_with("adlc-learn/"))
        .ok_or_else(|| shape("the proposal branch is not an adlc-learn branch"))?;
    let files = proposal["files"]
        .as_str()
        .filter(|digest| digest_ok(digest))
        .ok_or_else(|| shape("the proposal files digest is not a SHA-256 digest"))?;
    Ok(Bound {
        base,
        ledger,
        branch,
        files,
        input_digest,
    })
}

/// Runs git and returns its raw output, or why it failed.
fn raw_git(top: &Path, args: &[&str]) -> Result<Vec<u8>, &'static str> {
    let out = crate::git::git_read_raw(top, args).map_err(|_| "git-unavailable")?;
    if !out.status.success() {
        return Err("git-failed");
    }
    Ok(out.stdout)
}

/// A file of the pull request head: `Ok(None)` when it is deleted. Only a regular file with
/// mode 100644 and UTF-8 contents passes, as the learn job writes; the statement digest holds
/// no mode, so another mode is refused.
fn head_file(top: &Path, head: &str, path: &str) -> Result<Option<String>, &'static str> {
    let listing = raw_git(top, &["ls-tree", "-z", head, "--", path])?;
    let listing = String::from_utf8(listing).map_err(|_| "path-not-utf8")?;
    let Some(entry) = listing.split('\0').find(|entry| !entry.is_empty()) else {
        return Ok(None);
    };
    let (meta, name) = entry.split_once('\t').ok_or("unreadable")?;
    if name != path {
        return Ok(None);
    }
    let mut fields = meta.split(' ');
    let (Some("100644"), Some("blob"), Some(object)) =
        (fields.next(), fields.next(), fields.next())
    else {
        return Err("not-a-100644-file");
    };
    let bytes = raw_git(top, &["cat-file", "blob", object])?;
    String::from_utf8(bytes).map(Some).map_err(|_| "not-utf8")
}

/// The `gh attestation verify` command that checks the signature: the learn workflow of this
/// repository, run from the default branch on a GitHub-hosted runner.
fn signature_check(top: &Path, statement: &Path) -> String {
    // The same default branch that learn propose names as the pull request base.
    let default = match adlc_evidence::default_base(top) {
        Ok(adlc_evidence::DefaultBase::Found(reference)) => {
            super::propose::base_branch(top, reference)
        }
        _ => None,
    }
    .unwrap_or_else(|| "DEFAULT_BRANCH".to_string());
    format!(
        "gh attestation verify {} --repo OWNER/REPO --signer-workflow OWNER/REPO/{} --source-ref refs/heads/{default} --deny-self-hosted-runners",
        statement.display(),
        ci::WORKFLOW_PATH
    )
}

/// Checks that the statement at `statement` binds the pull request whose head is `head`.
pub fn verify(cwd: &Path, statement: &Path, head: &str) -> Result<Value, Refusal> {
    let (stored, value) = read_statement(statement)?;
    let bound = bound(&value)?;
    let repo = crate::git::discover(cwd)?;
    let top = &repo.top;
    if head.is_empty() || head.starts_with('-') {
        return Err(input_refusal("--head needs a commit."));
    }
    let resolved = crate::git::git_read(
        top,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{head}^{{commit}}"),
        ],
    )
    .map_err(|_| {
        input_refusal(format!(
            "{head} is not a commit here. Fetch the pull request head first, such as with git fetch origin pull/<number>/head."
        ))
    })?;
    let head = resolved.trim().to_string();
    let parents = crate::git::git_read(top, &["rev-list", "--parents", "-n", "1", &head, "--"])
        .map_err(|_| input_refusal(format!("Cannot read the parents of {head}.")))?;
    let parents: Vec<&str> = parents.split_whitespace().skip(1).collect();
    if parents != [bound.base] {
        return Err(refusal(format!(
            "The head {head} is not one commit on the statement's base {}. Someone changed the pull request after the learn job opened it, or it is from another base.",
            bound.base
        )));
    }
    let ledger = base_ledger_text(top, bound.base)?;
    let ledger = ledger.map(|text| adlc_evidence::sha256(text.as_bytes()));
    if ledger.as_deref() != bound.ledger {
        return Err(refusal(format!(
            "The ledger {LEDGER_PATH} of the base does not match the statement."
        )));
    }
    // A submodule pointer counts as a change whatever the config says, and then refuses below.
    let changed = raw_git(
        top,
        &[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=none",
            bound.base,
            &head,
            "--",
        ],
    )
    .and_then(|bytes| String::from_utf8(bytes).map_err(|_| "path-not-utf8"))
    .map_err(|why| refusal(format!("Cannot list the files of {head} ({why}).")))?;
    let mut files: BTreeMap<String, Option<String>> = BTreeMap::new();
    for path in changed.split('\0').filter(|path| !path.is_empty()) {
        let text = head_file(top, &head, path).map_err(|why| {
            refusal(format!(
                "{path} in the pull request is not a regular UTF-8 file with mode 100644 ({why})."
            ))
        })?;
        files.insert(path.to_string(), text);
    }
    if ci::files_digest(&files) != bound.files {
        return Err(refusal(
            "The files of the pull request do not match the files of the statement.",
        ));
    }
    // The owner can opt out of signing. Then the binding holds, but nothing proves where the
    // statement came from, so the pull request is not verified.
    let workflow = base_file(top, bound.base, ci::WORKFLOW_PATH).map_err(|why| {
        refusal(format!(
            "Cannot read {} of the base ({why}), so whether the learn job signs is unknown.",
            ci::WORKFLOW_PATH
        ))
    })?;
    if workflow.as_deref().is_some_and(ci::unsigned_by_choice) {
        return Err(Refusal::new(
            "learn-unsigned",
            format!(
                "The statement binds the pull request, but the learn job in {} is unsigned by choice. Nothing proves that the job wrote the statement, so the pull request is not verified.",
                ci::WORKFLOW_PATH
            ),
            "Review the learn pull request by hand. To sign later statements, remove the workflow and run adlc-next init --learn-ci.",
        ));
    }
    Ok(json!({
        "ok": true,
        "statementDigest": adlc_evidence::sha256(stored.as_bytes()),
        "base": bound.base,
        "head": head,
        "branch": bound.branch,
        "inputDigest": bound.input_digest,
        "files": files.len(),
        "tool": value["predicate"]["tool"],
        "signature": {
            "checked": false,
            "check": signature_check(top, statement),
        },
    }))
}
