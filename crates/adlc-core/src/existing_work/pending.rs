//! A pre-run owner question. It creates no run and changes no commits.
use super::local;
use crate::{
    answer_choice,
    git::Repo,
    refusal::Refusal,
    state::{self, Question},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const ID_PREFIX: &str = "existing-work-choice-";
const EXISTING: &str = "These commits";
const NEW: &str = "New work";
const FILE: &str = "pending.json";
static TEMP: AtomicU64 = AtomicU64::new(0);

/// Both choices carry the original start and work. The caller must revalidate
/// branch, base, head, clean tree and open-run state before acting on either.
#[derive(Debug, PartialEq)]
pub(crate) enum PendingAnswer {
    Existing {
        start: Map<String, Value>,
        work: Value,
        branch: String,
    },
    NewWork {
        start: Map<String, Value>,
        work: Value,
        branch: String,
    },
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    version: u8,
    session: String,
    worktree: String,
    branch: String,
    start: Map<String, Value>,
    work: Value,
    question: Question,
}

fn question(id: &str) -> Question {
    Question {
        id: id.into(),
        text: "Is your request about these commits, or is it new work?".into(),
        options: vec![EXISTING.into(), NEW.into()],
        recommended: None,
        reason: None,
    }
}

fn packet(pending: &Pending) -> Value {
    json!({
        "ok": true,
        "instruction": format!("Relay the question and both options to the owner, along with the request and the commit details. Do not choose for the owner. After asking in chat, end your turn. Submit the owner's choice with answer, using question {} and the option text.", pending.question.id),
        "waitingFor": "owner",
        "questions": [pending.question],
        "branch": pending.branch,
        "request": pending.start.get("request"),
        "existingWork": pending.work,
    })
}

fn io_error(error: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        "existing-work-pending-io",
        format!("Cannot read or save the pending question: {error}."),
        "Check the common Git directory, then repeat the request.",
    )
}

fn stale() -> Refusal {
    Refusal::new(
        "existing-work-choice-stale",
        "The pending question no longer matches this branch's committed work.",
        "Do not use this answer. Check the branch and commits, then call start again.",
    )
}

fn invalid_record() -> Refusal {
    Refusal::new(
        "existing-work-pending-invalid",
        "The saved pending question is invalid.",
        "Do not use its answer. Check the pending state in the common Git directory, then start again in a new session.",
    )
}

fn hash(bytes: &[u8]) -> String {
    adlc_evidence::lower_hex(&Sha256::digest(bytes))
}

// Directory sync is required on Unix. Windows cannot open directories this way.
fn sync_dir(dir: &Path) -> Result<(), Refusal> {
    #[cfg(unix)]
    std::fs::File::open(dir)
        .and_then(|file| file.sync_all())
        .map_err(io_error)?;
    #[cfg(not(unix))]
    state::sync_dir(dir);
    Ok(())
}

fn worktree(repo: &Repo) -> Result<String, Refusal> {
    let path = repo.top.canonicalize().map_err(io_error)?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let bytes: Vec<u8> = path
            .as_os_str()
            .encode_wide()
            .flat_map(u16::to_le_bytes)
            .collect();
        Ok(hash(&bytes))
    }
    #[cfg(not(windows))]
    {
        Ok(hash(path.as_os_str().as_encoded_bytes()))
    }
}

fn validate_session(session: &str) -> Result<(), Refusal> {
    if session.trim().is_empty() {
        return Err(Refusal::new(
            "bad-request",
            "The request has no session.",
            "Provide the session id, then repeat the request.",
        ));
    }
    Ok(())
}

// Hash both untrusted session IDs and native worktree path bytes. Never use
// either as a path component. Reject links in the private state directories.
fn folder(repo: &Repo, session: &str) -> Result<(PathBuf, String), Refusal> {
    validate_session(session)?;
    let tree = worktree(repo)?;
    let mut dir = repo.common_dir.clone();
    for name in [
        "adlc-next",
        "existing-work-pending",
        tree.as_str(),
        &hash(session.as_bytes()),
    ] {
        let parent = dir.clone();
        dir.push(name);
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&dir) {
            Ok(()) => sync_dir(&parent)?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_error(error)),
        }
        if !fs::symlink_metadata(&dir)
            .map_err(io_error)?
            .file_type()
            .is_dir()
        {
            return Err(io_error("a pending state path is not a real directory"));
        }
    }
    Ok((dir, tree))
}

// Do not create state for a read when there is no pending question. Seeing no
// file can race an ask; it is a read that happened before that ask saved it.
fn find_folder(repo: &Repo, session: &str) -> Result<Option<(PathBuf, String)>, Refusal> {
    validate_session(session)?;
    let tree = worktree(repo)?;
    let mut dir = repo.common_dir.clone();
    for name in [
        "adlc-next",
        "existing-work-pending",
        tree.as_str(),
        &hash(session.as_bytes()),
    ] {
        dir.push(name);
        match fs::symlink_metadata(&dir) {
            Ok(meta) if meta.file_type().is_dir() => {}
            Ok(_) => return Err(io_error("a pending state path is not a real directory")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error(error)),
        }
    }
    match fs::symlink_metadata(dir.join(FILE)) {
        Ok(meta) if meta.file_type().is_file() => Ok(Some((dir, tree))),
        Ok(_) => Err(io_error("the pending state is not a regular file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(error)),
    }
}

fn read(dir: &Path) -> Result<Option<Pending>, Refusal> {
    let path = dir.join(FILE);
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_file() => meta,
        Ok(_) => return Err(io_error("the pending state is not a regular file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error(error)),
    };
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(&path).map_err(io_error)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let opened = file.metadata().map_err(io_error)?;
        if !opened.is_file() || (meta.dev(), meta.ino()) != (opened.dev(), opened.ino()) {
            return Err(io_error("the pending state changed while opening"));
        }
    }
    #[cfg(not(unix))]
    let _ = meta;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(io_error)?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| invalid_record())
}

fn save(dir: &Path, pending: &Pending) -> Result<(), Refusal> {
    let bytes = serde_json::to_vec(pending).map_err(io_error)?;
    let path = dir.join(FILE);
    // create_new avoids following an old temporary file, even after a crash.
    let temp = dir.join(format!(
        "pending-{}-{}.tmp",
        std::process::id(),
        TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(&temp).map_err(io_error)?;
    let result = (|| -> io::Result<()> {
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, &path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map_err(io_error)?;
    sync_dir(dir)?;
    Ok(())
}

fn validate(pending: &Pending, session: &str, tree: &str) -> Result<(), Refusal> {
    let valid_start = pending
        .start
        .get("request")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
        && pending
            .start
            .get("session")
            .is_none_or(|s| s.as_str() == Some(session))
        && pending
            .start
            .get("op")
            .is_none_or(|op| op.as_str() == Some("start"));
    let valid_id = pending
        .question
        .id
        .strip_prefix(ID_PREFIX)
        .is_some_and(|suffix| {
            suffix.len() == 64
                && suffix
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        });
    if pending.version != 1
        || pending.session != session
        || pending.worktree != tree
        || pending.branch.is_empty()
        || !valid_id
        || pending.question != question(&pending.question.id)
        || !valid_start
        || !pending.work.is_object()
    {
        return Err(invalid_record());
    }
    Ok(())
}

// Compare all fields returned by the local gatherer, not just the two SHAs.
// Additional engine-owned fields in the saved work remain unchanged.
fn check_snapshot(repo: &Repo, pending: &Pending) -> Result<(), Refusal> {
    if repo.branch.as_deref() != Some(&pending.branch) {
        return Err(stale());
    }
    let branch =
        local::read(&repo.top, &["symbolic-ref", "--short", "-q", "HEAD"]).map_err(|_| stale())?;
    if branch != pending.branch {
        return Err(stale());
    }
    let current = local::gather(repo).map_err(|_| stale())?;
    let current = current.as_object().ok_or_else(stale)?;
    let saved = pending.work.as_object().ok_or_else(invalid_record)?;
    if current
        .iter()
        .any(|(key, value)| saved.get(key) != Some(value))
    {
        return Err(stale());
    }
    Ok(())
}

/// Save and return the owner question, without starting a run. Each new
/// question gets a unique ID; repeated asks keep it. A different pending
/// request in this worktree/session is never silently superseded.
pub(crate) fn ask(
    repo: &Repo,
    session: &str,
    start: &Map<String, Value>,
    work: &Value,
) -> Result<Value, Refusal> {
    let (dir, tree) = folder(repo, session)?;
    let _lock = state::archive_lock(&dir)?;
    let existing = read(&dir)?;
    if let Some(saved) = &existing {
        validate(saved, session, &tree)?;
    }
    // A new random ID prevents a delayed answer from selecting a later question.
    // Reuse the saved ID for repeated asks of the same pending question.
    let id = match &existing {
        Some(saved) => saved.question.id.clone(),
        None => format!(
            "{ID_PREFIX}{}",
            crate::forward::create().map_err(io_error)?.0
        ),
    };
    let pending = Pending {
        version: 1,
        session: session.into(),
        worktree: tree.clone(),
        branch: repo.branch.clone().ok_or_else(stale)?,
        start: start.clone(),
        work: work.clone(),
        question: question(&id),
    };
    validate(&pending, session, &tree)?;
    check_snapshot(repo, &pending)?;
    if let Some(existing) = existing {
        if existing != pending {
            return Err(Refusal::new(
                "existing-work-choice-pending",
                "A different existing-work question is already pending in this session.",
                "Answer the pending question, or start again in a new session. Do not reuse an old answer.",
            ));
        }
    } else {
        save(&dir, &pending)?;
    }
    Ok(packet(&pending))
}

// Unlike archive_lock, a presence check must not recreate a missing lock file.
// Use the same file lock and reject a replaced or linked file on Unix.
fn lock_existing(dir: &Path) -> Result<crate::file_lock::Held, Refusal> {
    let path = dir.join("state.lock");
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(&path).map_err(io_error)?;
    let verify = |file: &fs::File| -> Result<(), Refusal> {
        let opened = file.metadata().map_err(io_error)?;
        let current = fs::symlink_metadata(&path).map_err(io_error)?;
        if !opened.is_file() || !current.file_type().is_file() {
            return Err(io_error("the pending state lock is not a regular file"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if (opened.dev(), opened.ino()) != (current.dev(), current.ino()) {
                return Err(io_error("the pending state lock changed while opening"));
            }
        }
        Ok(())
    };
    verify(&file)?;
    file.lock().map_err(io_error)?;
    let held = crate::file_lock::Held::new(file);
    verify(held.file())?;
    Ok(held)
}

/// Check for a valid pending question without comparing its Git snapshot.
/// Missing state creates no directories or lock. The caller must serialize this
/// check with starts and answers when using it to decide what to do next.
pub(crate) fn exists(repo: &Repo, session: &str) -> Result<bool, Refusal> {
    let Some((dir, tree)) = find_folder(repo, session)? else {
        return Ok(false);
    };
    let _lock = lock_existing(&dir)?;
    let Some(pending) = read(&dir)? else {
        return Ok(false);
    };
    validate(&pending, session, &tree)?;
    Ok(true)
}

/// Return the same pending question after a restart. Missing state creates no
/// directories or lock. A stale or invalid record refuses instead of showing
/// a question about different commits.
pub(crate) fn peek(repo: &Repo, session: &str) -> Result<Option<Value>, Refusal> {
    let Some((dir, tree)) = find_folder(repo, session)? else {
        return Ok(None);
    };
    let _lock = state::archive_lock(&dir)?;
    let Some(pending) = read(&dir)? else {
        return Ok(None);
    };
    validate(&pending, session, &tree)?;
    check_snapshot(repo, &pending)?;
    Ok(Some(packet(&pending)))
}

/// Validate and return an answer with this question's prefix and exact saved ID.
/// The question remains pending until finish. The caller must hold the branch-wide
/// lock across take, the start attempt, and finish to serialize that sequence.
pub(crate) fn take(
    repo: &Repo,
    session: &str,
    obj: &Map<String, Value>,
) -> Result<Option<PendingAnswer>, Refusal> {
    let Some(id) = obj
        .get("question")
        .and_then(Value::as_str)
        .filter(|id| id.starts_with(ID_PREFIX))
    else {
        return Ok(None);
    };
    if obj
        .get("op")
        .is_some_and(|op| op.as_str() != Some("answer"))
    {
        return Ok(None);
    }
    let (dir, tree) = folder(repo, session)?;
    let _lock = state::archive_lock(&dir)?;
    let pending = read(&dir)?.ok_or_else(|| {
        Refusal::new(
            "unknown-question",
            "There is no pending existing-work question in this session and worktree.",
            "Call start again to ask a new question.",
        )
    })?;
    validate(&pending, session, &tree)?;
    if pending.question.id != id {
        return Err(Refusal::new(
            "unknown-question",
            "The answer does not match the pending existing-work question.",
            "Call next to see the current question, then submit its id and the owner's choice.",
        ));
    }
    let text = obj.get("text").and_then(Value::as_str).ok_or_else(|| {
        Refusal::new(
            "bad-request",
            "answer needs a text choice.",
            "Repeat answer with the owner's chosen option text.",
        )
    })?;
    if !matches!(
        obj.get("reply"),
        None | Some(Value::Null) | Some(Value::String(_))
    ) {
        return Err(Refusal::new(
            "bad-request",
            "answer's reply must be a string.",
            "Use the owner's words as a string, or omit reply.",
        ));
    }
    if obj
        .get("session")
        .is_some_and(|value| value.as_str() != Some(session))
    {
        return Err(Refusal::new(
            "bad-request",
            "The answer's session does not match.",
            "Use the session that asked the question.",
        ));
    }
    let choice = answer_choice::resolve(&pending.question, text)?;
    check_snapshot(repo, &pending)?;
    let Pending {
        start,
        work,
        branch,
        ..
    } = pending;
    if choice.text.trim().to_lowercase() == EXISTING.to_lowercase() {
        Ok(Some(PendingAnswer::Existing {
            start,
            work,
            branch,
        }))
    } else {
        Ok(Some(PendingAnswer::NewWork {
            start,
            work,
            branch,
        }))
    }
}

/// Remove only the question that was acted on. A missing question is already
/// finished; a different or invalid question must never be removed.
/// The caller holds the branch-wide lock across take, start and finish.
pub(crate) fn finish(repo: &Repo, session: &str, question_id: &str) -> Result<(), Refusal> {
    let Some((dir, tree)) = find_folder(repo, session)? else {
        return Ok(());
    };
    let _lock = state::archive_lock(&dir)?;
    let Some(pending) = read(&dir)? else {
        return Ok(());
    };
    validate(&pending, session, &tree)?;
    if pending.question.id != question_id {
        return Err(Refusal::new(
            "unknown-question",
            "The question to finish does not match the pending existing-work question.",
            "Leave the current question pending and use its id only after acting on its answer.",
        ));
    }
    fs::remove_file(dir.join(FILE)).map_err(io_error)?;
    sync_dir(&dir)
}

// A missing ref or a ref that does not peel to a commit cannot identify the
// saved base. Do not treat Git failures or malformed refs as missing.
fn base_available(repo: &Repo) -> Result<bool, Refusal> {
    let failed = || {
        Refusal::new(
            "existing-work-read",
            "Cannot read the origin HEAD ref.",
            "Check the local Git refs and objects, then retry.",
        )
    };
    let symbolic = local::output(&repo.top, &["symbolic-ref", "--quiet", local::BASE_REF])?;
    if !symbolic.status.success() && symbolic.status.code() != Some(1) {
        return Err(failed());
    }
    let reference = local::output(
        &repo.top,
        &["show-ref", "--verify", "--quiet", local::BASE_REF],
    )?;
    match reference.status.code() {
        Some(1) if reference.stderr.is_empty() => return Ok(false),
        Some(0) => {}
        _ => return Err(failed()),
    }
    let kind = local::read(
        &repo.top,
        &["cat-file", "-t", &format!("{}^{{}}", local::BASE_REF)],
    )?;
    Ok(kind == "commit")
}

/// On an explicit new start only, discard a valid question whose branch, HEAD,
/// or merge-base has changed or whose origin HEAD cannot identify a commit.
/// Never apply its answer. The caller must serialize this with take/start/finish
/// and other starts using the branch-wide lock. Read failures and invalid
/// records refuse without discarding the question.
pub(crate) fn discard_stale_on_start(repo: &Repo, session: &str) -> Result<bool, Refusal> {
    let Some((dir, tree)) = find_folder(repo, session)? else {
        return Ok(false);
    };
    let _lock = state::archive_lock(&dir)?;
    let Some(pending) = read(&dir)? else {
        return Ok(false);
    };
    validate(&pending, session, &tree)?;
    let oid = |key: &str| {
        pending
            .work
            .get(key)
            .and_then(Value::as_str)
            .filter(|oid| adlc_evidence::object_id(oid))
    };
    let head = oid("head").ok_or_else(invalid_record)?;
    let base = oid("base").ok_or_else(invalid_record)?;
    let branch = local::read(&repo.top, &["symbolic-ref", "--short", "-q", "HEAD"])?;
    if repo.branch.as_deref() != Some(&branch) {
        return Err(stale());
    }
    let current_head = local::read(&repo.top, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let stale = branch != pending.branch
        || current_head != head
        || !base_available(repo)?
        || local::merge_bases(&repo.top, &current_head)? != [base];
    if !stale {
        return Ok(false);
    }
    fs::remove_file(dir.join(FILE)).map_err(io_error)?;
    sync_dir(&dir)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        git,
        testutil::{self, Scratch, temp_repo},
    };

    fn fixture() -> (Scratch, Repo, Map<String, Value>, Value) {
        let dir = temp_repo("pending-existing");
        fs::write(dir.join("file"), "base\n").unwrap();
        testutil::git(&dir, &["add", "file"]).unwrap();
        testutil::git(&dir, &["commit", "-qm", "Base"]).unwrap();
        let base = testutil::git(&dir, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        testutil::git(&dir, &["update-ref", "refs/remotes/origin/main", &base]).unwrap();
        testutil::git(
            &dir,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        )
        .unwrap();
        testutil::git(&dir, &["switch", "-qc", "topic"]).unwrap();
        fs::write(dir.join("file"), "change\n").unwrap();
        testutil::git(&dir, &["commit", "-qam", "Change"]).unwrap();
        let repo = git::discover(&dir).unwrap();
        let work = local::gather(&repo).unwrap();
        let start = json!({"op":"start", "session":"s", "request":"Check the change", "capabilities":{"questions":true}}).as_object().unwrap().clone();
        (dir, repo, start, work)
    }

    fn id(packet: &Value) -> String {
        packet["questions"][0]["id"].as_str().unwrap().to_owned()
    }

    fn answer(id: &str, text: &str) -> Map<String, Value> {
        json!({"op":"answer", "question":id, "text":text})
            .as_object()
            .unwrap()
            .clone()
    }

    #[test]
    fn peek_without_pending_creates_no_state_or_lock() {
        let (_scratch, repo, _, _) = fixture();
        let root = repo.common_dir.join("adlc-next");
        assert!(!root.exists());
        assert_eq!(peek(&repo, "s").unwrap(), None);
        assert!(!root.exists());

        let (dir, _) = folder(&repo, "s").unwrap();
        assert!(!dir.join("state.lock").exists());
        assert_eq!(peek(&repo, "s").unwrap(), None);
        assert!(!dir.join("state.lock").exists());
    }

    #[test]
    fn exists_without_pending_creates_no_state_or_lock() {
        let (_scratch, repo, _, _) = fixture();
        let root = repo.common_dir.join("adlc-next");
        assert!(!root.exists());
        assert!(!exists(&repo, "s").unwrap());
        assert!(!root.exists());

        let (dir, _) = folder(&repo, "s").unwrap();
        assert!(!exists(&repo, "s").unwrap());
        assert!(!dir.join("state.lock").exists());
        assert_eq!(exists(&repo, " ").unwrap_err().code, "bad-request");
    }

    #[test]
    fn exists_detects_a_pending_question_after_git_moves_without_consuming_it() {
        let (_scratch, repo, start, work) = fixture();
        let question_id = id(&ask(&repo, "s", &start, &work).unwrap());
        let (dir, _) = find_folder(&repo, "s").unwrap().unwrap();
        let before = fs::read(dir.join(FILE)).unwrap();
        assert!(exists(&repo, "s").unwrap());
        assert!(!exists(&repo, "other").unwrap());

        testutil::git(&repo.top, &["commit", "--allow-empty", "-qm", "Moved"]).unwrap();
        assert_eq!(
            peek(&repo, "s").unwrap_err().code,
            "existing-work-choice-stale"
        );
        assert!(exists(&repo, "s").unwrap());
        testutil::git(&repo.top, &["switch", "-qc", "other"]).unwrap();
        let other = git::discover(&repo.top).unwrap();
        assert!(exists(&other, "s").unwrap());
        testutil::git(&repo.top, &["update-ref", "-d", "refs/remotes/origin/main"]).unwrap();
        assert!(exists(&other, "s").unwrap());
        assert_eq!(fs::read(dir.join(FILE)).unwrap(), before);

        finish(&other, "s", &question_id).unwrap();
        assert!(!exists(&other, "s").unwrap());
    }

    #[test]
    fn exists_does_not_recreate_a_missing_lock() {
        let (_scratch, repo, start, work) = fixture();
        ask(&repo, "s", &start, &work).unwrap();
        let (dir, _) = find_folder(&repo, "s").unwrap().unwrap();
        let before = fs::read(dir.join(FILE)).unwrap();
        fs::remove_file(dir.join("state.lock")).unwrap();
        assert!(exists(&repo, "s").is_err());
        assert!(!dir.join("state.lock").exists());
        assert_eq!(fs::read(dir.join(FILE)).unwrap(), before);
    }

    #[test]
    fn exists_refuses_corrupt_pending_without_consuming_it() {
        let (_scratch, repo, start, work) = fixture();
        ask(&repo, "s", &start, &work).unwrap();
        let (dir, _) = find_folder(&repo, "s").unwrap().unwrap();
        let mut pending = read(&dir).unwrap().unwrap();
        pending.question.options.reverse();
        save(&dir, &pending).unwrap();
        let before = fs::read(dir.join(FILE)).unwrap();
        assert_eq!(
            exists(&repo, "s").unwrap_err().code,
            "existing-work-pending-invalid"
        );
        assert_eq!(fs::read(dir.join(FILE)).unwrap(), before);

        fs::write(dir.join(FILE), b"not json").unwrap();
        assert_eq!(
            exists(&repo, "s").unwrap_err().code,
            "existing-work-pending-invalid"
        );
        assert_eq!(fs::read(dir.join(FILE)).unwrap(), b"not json");
    }

    #[test]
    fn question_survives_invalid_answers_and_retries_until_finished() {
        let (_scratch, repo, start, work) = fixture();
        let asked = ask(&repo, "s", &start, &work).unwrap();
        let first_id = id(&asked);
        assert!(first_id.starts_with(ID_PREFIX));
        assert!(asked["instruction"].as_str().unwrap().contains(&first_id));
        assert_eq!(asked["questions"][0]["options"], json!([EXISTING, NEW]));
        assert_eq!(peek(&repo, "s").unwrap(), Some(asked.clone()));
        assert_eq!(ask(&repo, "s", &start, &work).unwrap(), asked);
        assert_eq!(
            take(&repo, "s", &answer(&first_id, "yes"))
                .unwrap_err()
                .code,
            "unclear-answer"
        );
        assert_eq!(
            take(&repo, "s", &answer(&first_id, "2")).unwrap_err().code,
            "not-an-answer"
        );
        assert!(peek(&repo, "s").unwrap().is_some());
        assert_eq!(
            take(&repo, "s", &answer(&first_id, " these commits ")).unwrap(),
            Some(PendingAnswer::Existing {
                start: start.clone(),
                work: work.clone(),
                branch: "topic".into(),
            })
        );
        // A recoverable start failure leaves the same answer available for retry.
        assert_eq!(peek(&repo, "s").unwrap(), Some(asked));
        assert_eq!(
            take(&repo, "s", &answer(&first_id, EXISTING)).unwrap(),
            Some(PendingAnswer::Existing {
                start: start.clone(),
                work: work.clone(),
                branch: "topic".into(),
            })
        );
        finish(&repo, "s", &first_id).unwrap();
        finish(&repo, "s", &first_id).unwrap();
        assert_eq!(peek(&repo, "s").unwrap(), None);
        assert_eq!(
            take(&repo, "s", &answer(&first_id, EXISTING))
                .unwrap_err()
                .code,
            "unknown-question"
        );
        assert_eq!(
            take(
                &repo,
                "s",
                &json!({"question":"D1", "text":"x"})
                    .as_object()
                    .unwrap()
                    .clone()
            )
            .unwrap(),
            None
        );
        let mut second_start = start.clone();
        second_start.insert("request".into(), json!("Check another change"));
        let second = ask(&repo, "s", &second_start, &work).unwrap();
        let second_id = id(&second);
        assert_ne!(first_id, second_id);
        assert_eq!(
            take(&repo, "s", &answer(&first_id, NEW)).unwrap_err().code,
            "unknown-question"
        );
        assert_eq!(
            finish(&repo, "s", &first_id).unwrap_err().code,
            "unknown-question"
        );
        assert_eq!(peek(&repo, "s").unwrap(), Some(second));
        assert_eq!(
            take(&repo, "s", &answer(&second_id, NEW)).unwrap(),
            Some(PendingAnswer::NewWork {
                start: second_start,
                work,
                branch: "topic".into()
            })
        );
    }

    #[test]
    fn session_and_request_are_bound_and_session_cannot_escape() {
        let (_scratch, repo, start, work) = fixture();
        let question_id = id(&ask(&repo, "s", &start, &work).unwrap());
        assert_eq!(
            take(&repo, "other", &answer(&question_id, NEW))
                .unwrap_err()
                .code,
            "unknown-question"
        );
        let mut mismatch = answer(&question_id, NEW);
        mismatch.insert("session".into(), json!("other"));
        assert_eq!(take(&repo, "s", &mismatch).unwrap_err().code, "bad-request");
        let mut changed = start.clone();
        changed.insert("request".into(), json!("Different request"));
        assert_eq!(
            ask(&repo, "s", &changed, &work).unwrap_err().code,
            "existing-work-choice-pending"
        );
        assert!(peek(&repo, "s").unwrap().is_some());
        let (path, _) = folder(&repo, "../../outside").unwrap();
        assert!(path.starts_with(repo.common_dir.join("adlc-next/existing-work-pending")));
        assert!(
            path.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .bytes()
                .all(|b| b.is_ascii_hexdigit())
        );
    }

    #[test]
    fn movement_prevents_both_choices_without_consuming() {
        for choice in [EXISTING, NEW] {
            let (_scratch, repo, start, work) = fixture();
            let question_id = id(&ask(&repo, "s", &start, &work).unwrap());
            testutil::git(&repo.top, &["commit", "--allow-empty", "-qm", "Moved"]).unwrap();
            assert_eq!(
                take(&repo, "s", &answer(&question_id, choice))
                    .unwrap_err()
                    .code,
                "existing-work-choice-stale"
            );
            testutil::git(
                &repo.top,
                &["reset", "--hard", work["head"].as_str().unwrap()],
            )
            .unwrap();
            assert!(
                take(&repo, "s", &answer(&question_id, choice))
                    .unwrap()
                    .is_some()
            );
        }
    }

    #[test]
    fn changed_branch_and_base_refuse_and_keep_pending() {
        let (_scratch, repo, start, work) = fixture();
        let question_id = id(&ask(&repo, "s", &start, &work).unwrap());
        testutil::git(&repo.top, &["switch", "-qc", "other"]).unwrap();
        let other = git::discover(&repo.top).unwrap();
        assert_eq!(
            take(&other, "s", &answer(&question_id, NEW))
                .unwrap_err()
                .code,
            "existing-work-choice-stale"
        );
        testutil::git(&repo.top, &["switch", "-q", "topic"]).unwrap();
        testutil::git(
            &repo.top,
            &[
                "update-ref",
                "refs/remotes/origin/main",
                work["head"].as_str().unwrap(),
            ],
        )
        .unwrap();
        assert_eq!(
            take(&repo, "s", &answer(&question_id, NEW))
                .unwrap_err()
                .code,
            "existing-work-choice-stale"
        );
        testutil::git(
            &repo.top,
            &[
                "update-ref",
                "refs/remotes/origin/main",
                work["base"].as_str().unwrap(),
            ],
        )
        .unwrap();
        assert!(peek(&repo, "s").unwrap().is_some());
    }

    #[test]
    fn finish_does_not_require_the_old_snapshot() {
        let (_scratch, repo, start, work) = fixture();
        let question_id = id(&ask(&repo, "s", &start, &work).unwrap());
        assert!(
            take(&repo, "s", &answer(&question_id, EXISTING))
                .unwrap()
                .is_some()
        );
        // A successful start may itself move HEAD before finishing the question.
        testutil::git(&repo.top, &["commit", "--allow-empty", "-qm", "Started"]).unwrap();
        finish(&repo, "s", &question_id).unwrap();
        assert_eq!(peek(&repo, "s").unwrap(), None);
    }

    #[test]
    fn explicit_start_discards_stale_head_and_rejects_old_answers() {
        let (_scratch, repo, start, work) = fixture();
        let first_id = id(&ask(&repo, "s", &start, &work).unwrap());
        assert!(!discard_stale_on_start(&repo, "s").unwrap());
        testutil::git(&repo.top, &["commit", "--allow-empty", "-qm", "Moved"]).unwrap();
        assert_eq!(
            peek(&repo, "s").unwrap_err().code,
            "existing-work-choice-stale"
        );
        // Read-only next/peek and a failed answer do not silently discard.
        assert_eq!(
            take(&repo, "s", &answer(&first_id, EXISTING))
                .unwrap_err()
                .code,
            "existing-work-choice-stale"
        );
        let (dir, _) = folder(&repo, "s").unwrap();
        assert!(dir.join(FILE).exists());
        assert!(discard_stale_on_start(&repo, "s").unwrap());
        assert!(!discard_stale_on_start(&repo, "s").unwrap());
        let updated = local::gather(&repo).unwrap();
        let second = ask(&repo, "s", &start, &updated).unwrap();
        let second_id = id(&second);
        assert_ne!(first_id, second_id);
        assert_eq!(
            take(&repo, "s", &answer(&first_id, NEW)).unwrap_err().code,
            "unknown-question"
        );
        assert_eq!(
            finish(&repo, "s", &first_id).unwrap_err().code,
            "unknown-question"
        );
        assert_eq!(peek(&repo, "s").unwrap(), Some(second));
    }

    #[test]
    fn explicit_start_discards_changed_branch_or_base() {
        let (_scratch, repo, start, work) = fixture();
        let first_id = id(&ask(&repo, "s", &start, &work).unwrap());
        testutil::git(&repo.top, &["switch", "-qc", "other"]).unwrap();
        // A stale Repo must not cause deletion based on outdated branch data.
        assert_eq!(
            discard_stale_on_start(&repo, "s").unwrap_err().code,
            "existing-work-choice-stale"
        );
        let other = git::discover(&repo.top).unwrap();
        assert!(discard_stale_on_start(&other, "s").unwrap());
        let second = ask(&other, "s", &start, &local::gather(&other).unwrap()).unwrap();
        assert_ne!(first_id, id(&second));
        testutil::git(
            &repo.top,
            &[
                "update-ref",
                "refs/remotes/origin/main",
                work["head"].as_str().unwrap(),
            ],
        )
        .unwrap();
        assert!(discard_stale_on_start(&other, "s").unwrap());
        assert_eq!(peek(&other, "s").unwrap(), None);
    }

    #[test]
    fn explicit_start_refuses_invalid_records_and_unreadable_base() {
        let (_scratch, repo, start, work) = fixture();
        let question_id = id(&ask(&repo, "s", &start, &work).unwrap());
        let (dir, _) = folder(&repo, "s").unwrap();
        let mut pending = read(&dir).unwrap().unwrap();
        pending.question.options.reverse();
        save(&dir, &pending).unwrap();
        assert_eq!(
            discard_stale_on_start(&repo, "s").unwrap_err().code,
            "existing-work-pending-invalid"
        );
        assert_eq!(
            finish(&repo, "s", &question_id).unwrap_err().code,
            "existing-work-pending-invalid"
        );
        assert!(dir.join(FILE).exists());
        testutil::git(&repo.top, &["symbolic-ref", "--delete", local::BASE_REF]).unwrap();
        assert_eq!(
            discard_stale_on_start(&repo, "s").unwrap_err().code,
            "existing-work-pending-invalid"
        );
        assert!(dir.join(FILE).exists());
        testutil::git(
            &repo.top,
            &["symbolic-ref", local::BASE_REF, "refs/remotes/origin/main"],
        )
        .unwrap();
        pending.question.options.reverse();
        save(&dir, &pending).unwrap();
        let before = fs::read(dir.join(FILE)).unwrap();
        let target = repo.common_dir.join("refs/remotes/origin/main");
        fs::write(&target, "invalid ref\n").unwrap();
        assert_eq!(
            discard_stale_on_start(&repo, "s").unwrap_err().code,
            "existing-work-read"
        );
        assert_eq!(fs::read(dir.join(FILE)).unwrap(), before);
        fs::write(&target, format!("{}\n", work["base"].as_str().unwrap())).unwrap();
        assert!(peek(&repo, "s").unwrap().is_some());
    }

    #[test]
    fn explicit_start_discards_missing_origin_head_without_using_old_answer() {
        for delete_symbolic in [true, false] {
            let (_scratch, repo, start, work) = fixture();
            let first_id = id(&ask(&repo, "s", &start, &work).unwrap());
            if delete_symbolic {
                testutil::git(&repo.top, &["symbolic-ref", "--delete", local::BASE_REF]).unwrap();
            } else {
                testutil::git(&repo.top, &["update-ref", "-d", "refs/remotes/origin/main"])
                    .unwrap();
            }
            assert_eq!(
                local::gather(&repo).unwrap_err().code,
                "existing-work-no-base"
            );
            assert_eq!(
                peek(&repo, "s").unwrap_err().code,
                "existing-work-choice-stale"
            );
            assert_eq!(
                take(&repo, "s", &answer(&first_id, EXISTING))
                    .unwrap_err()
                    .code,
                "existing-work-choice-stale"
            );
            assert!(exists(&repo, "s").unwrap());
            assert!(discard_stale_on_start(&repo, "s").unwrap());
            assert!(!exists(&repo, "s").unwrap());
            assert_eq!(
                take(&repo, "s", &answer(&first_id, NEW)).unwrap_err().code,
                "unknown-question"
            );
            if delete_symbolic {
                testutil::git(
                    &repo.top,
                    &["symbolic-ref", local::BASE_REF, "refs/remotes/origin/main"],
                )
                .unwrap();
            } else {
                testutil::git(
                    &repo.top,
                    &[
                        "update-ref",
                        "refs/remotes/origin/main",
                        work["base"].as_str().unwrap(),
                    ],
                )
                .unwrap();
            }
            let next = ask(&repo, "s", &start, &work).unwrap();
            assert_ne!(first_id, id(&next));
            assert_eq!(
                take(&repo, "s", &answer(&first_id, NEW)).unwrap_err().code,
                "unknown-question"
            );
            assert_eq!(peek(&repo, "s").unwrap(), Some(next));
        }
    }

    #[test]
    fn explicit_start_discards_origin_head_that_is_not_a_commit() {
        let (_scratch, repo, start, work) = fixture();
        let question_id = id(&ask(&repo, "s", &start, &work).unwrap());
        let blob = testutil::git(&repo.top, &["hash-object", "-w", "file"])
            .unwrap()
            .trim()
            .to_string();
        testutil::git(
            &repo.top,
            &["update-ref", "refs/remotes/origin/main", &blob],
        )
        .unwrap();
        assert_eq!(
            local::gather(&repo).unwrap_err().code,
            "existing-work-no-base"
        );
        assert!(discard_stale_on_start(&repo, "s").unwrap());
        assert_eq!(
            take(&repo, "s", &answer(&question_id, EXISTING))
                .unwrap_err()
                .code,
            "unknown-question"
        );
    }

    #[test]
    fn pending_is_isolated_by_worktree() {
        let (_scratch, repo, start, work) = fixture();
        let question_id = id(&ask(&repo, "s", &start, &work).unwrap());
        let sibling = crate::testutil::temp_dir("pending-sibling");
        fs::remove_dir(&sibling).unwrap();
        testutil::git(
            &repo.top,
            &[
                "worktree",
                "add",
                "-qb",
                "sibling",
                sibling.to_str().unwrap(),
                "HEAD",
            ],
        )
        .unwrap();
        let other = git::discover(&sibling).unwrap();
        assert!(!exists(&other, "s").unwrap());
        assert!(exists(&repo, "s").unwrap());
        assert_eq!(peek(&other, "s").unwrap(), None);
        assert_eq!(
            take(&other, "s", &answer(&question_id, NEW))
                .unwrap_err()
                .code,
            "unknown-question"
        );
        assert!(peek(&repo, "s").unwrap().is_some());
    }

    #[test]
    fn changed_saved_options_refuse_without_consuming() {
        let (_scratch, repo, start, work) = fixture();
        let question_id = id(&ask(&repo, "s", &start, &work).unwrap());
        let (dir, _) = folder(&repo, "s").unwrap();
        let mut pending = read(&dir).unwrap().unwrap();
        pending.question.options.reverse();
        save(&dir, &pending).unwrap();
        assert_eq!(
            take(&repo, "s", &answer(&question_id, NEW))
                .unwrap_err()
                .code,
            "existing-work-pending-invalid"
        );
        assert!(dir.join(FILE).exists());
    }

    #[test]
    fn invalid_saved_question_id_refuses_without_consuming() {
        let (_scratch, repo, start, work) = fixture();
        let question_id = id(&ask(&repo, "s", &start, &work).unwrap());
        let (dir, _) = folder(&repo, "s").unwrap();
        let mut pending = read(&dir).unwrap().unwrap();
        pending.question.id = format!("{ID_PREFIX}invalid");
        save(&dir, &pending).unwrap();
        assert_eq!(
            take(&repo, "s", &answer(&question_id, NEW))
                .unwrap_err()
                .code,
            "existing-work-pending-invalid"
        );
        assert!(dir.join(FILE).exists());
    }

    #[test]
    fn serialized_take_start_finish_acts_only_once() {
        let (_scratch, repo, start, work) = fixture();
        let question_id = id(&ask(&repo, "s", &start, &work).unwrap());
        let branch_lock = std::sync::Arc::new(std::sync::Mutex::new(()));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let repo = repo.clone();
                let question_id = question_id.clone();
                let branch_lock = branch_lock.clone();
                std::thread::spawn(move || {
                    let _lock = branch_lock.lock().unwrap();
                    let answer = take(&repo, "s", &answer(&question_id, EXISTING))?;
                    // The engine performs its start while holding the same lock.
                    finish(&repo, "s", &question_id)?;
                    Ok::<_, Refusal>(answer)
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(
            results.iter().filter(|r| matches!(r, Ok(Some(_)))).count(),
            1
        );
        assert_eq!(
            results
                .iter()
                .filter(|r| r.as_ref().is_err_and(|e| e.code == "unknown-question"))
                .count(),
            1
        );
    }

    #[test]
    fn concurrent_takes_are_non_consuming_and_finishes_are_idempotent() {
        let (_scratch, repo, start, work) = fixture();
        let question_id = id(&ask(&repo, "s", &start, &work).unwrap());
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let repo = repo.clone();
                let question_id = question_id.clone();
                std::thread::spawn(move || take(&repo, "s", &answer(&question_id, EXISTING)))
            })
            .collect();
        for handle in handles {
            assert!(handle.join().unwrap().unwrap().is_some());
        }
        assert!(peek(&repo, "s").unwrap().is_some());
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let repo = repo.clone();
                let question_id = question_id.clone();
                std::thread::spawn(move || finish(&repo, "s", &question_id))
            })
            .collect();
        for handle in handles {
            handle.join().unwrap().unwrap();
        }
        assert_eq!(peek(&repo, "s").unwrap(), None);
    }
}
