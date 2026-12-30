//! The `start` verb: the start lock, the checks before a run opens, and the new run folder.

use super::{
    Engine, HOST_REPLY_LIMIT, ReplyBudget, adapter, bad_request, check_start_git_deadline,
    no_approve_action, notifier, pending_retroactive_conflict, record_dispatch,
    stale_retroactive_choice, start_git_timeout, state_io, unrelated_retroactive,
};
use crate::git::{self, Repo};
use crate::ids;
use crate::refusal::Refusal;
use crate::settings::Settings;
use crate::state::{self, RunState, RunStatus, WaitingFor};
use crate::{timing, worktree};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Credential lookup and one bounded pull-request API read at a retroactive start.
pub(super) const RETRO_CONTEXT_HOST_LIMIT: Duration = Duration::from_secs(35);

/// The held start lock. Dropping it removes the lock file while the lock is
/// still held, then releases the lock. A start that waited on the old file sees
/// that it is gone and opens a new one, so exclusion holds.
pub(crate) struct StartLock {
    _file: crate::file_lock::Held,
    path: PathBuf,
}

impl Drop for StartLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

pub(super) fn lock_start(
    repo: &Repo,
    announce: &mut dyn FnMut(ReplyBudget),
    phased: bool,
) -> Result<(Option<StartLock>, bool), Refusal> {
    let Some(branch) = &repo.branch else {
        return Ok((None, false));
    };
    let digest = adlc_evidence::lower_hex(&Sha256::digest(branch.as_bytes()));
    let dir = repo.common_dir.join("adlc-next");
    std::fs::create_dir_all(&dir).map_err(|error| state_io(&dir, &error))?;
    let path = dir.join(format!("start-{digest}.lock"));
    let mut waited = false;
    loop {
        // A holder removes the file when it finishes. Open again when the
        // file we waited on is gone.
        if let Some(lock) = lock_start_once(announce, phased, &path, &mut waited)? {
            if waited {
                if git::discover(&repo.top)?.branch.as_deref() != Some(branch.as_str()) {
                    return Err(Refusal::new(
                        "start-branch-changed",
                        "The branch changed while another start was running.",
                        "Check the current branch and repeat start.",
                    ));
                }
                if phased {
                    announce(ReplyBudget::Staged(Duration::from_secs(20), "git"));
                }
            }
            return Ok((Some(lock), waited));
        }
    }
}

fn lock_start_once(
    announce: &mut dyn FnMut(ReplyBudget),
    phased: bool,
    path: &Path,
    waited: &mut bool,
) -> Result<Option<StartLock>, Refusal> {
    let lock = match open_start_lock(path) {
        Ok(lock) => lock,
        // Another start removed or replaced the file while we opened it.
        Err(error) if start_lock_gone(&error) => return Ok(None),
        Err(error) => return Err(state_io(path, &error)),
    };
    let held = |file| StartLock {
        _file: crate::file_lock::Held::new(file),
        path: path.to_path_buf(),
    };
    match lock.try_lock() {
        Ok(()) => match verify_start_lock(&lock, path) {
            Ok(()) => Ok(Some(held(lock))),
            Err(error) if start_lock_gone(&error) => Ok(None),
            Err(error) => Err(state_io(path, &error)),
        },
        Err(std::fs::TryLockError::WouldBlock) => {
            // Wait only for another start, never for an open run's operation.
            // Legacy adapters get one combined window for the wait and this start.
            let limit = (HOST_REPLY_LIMIT
                + crate::signals::START_JUDGE_LIMIT
                + crate::named_issue::TIMEOUT
                + RETRO_CONTEXT_HOST_LIMIT
                + Duration::from_secs(20))
                * 2;
            announce(if phased {
                ReplyBudget::Staged(limit, "git")
            } else {
                ReplyBudget::Work(limit)
            });
            *waited = true;
            lock.lock().map_err(|error| state_io(path, &error))?;
            match verify_start_lock(&lock, path) {
                Ok(()) => {}
                Err(error) if start_lock_gone(&error) => return Ok(None),
                Err(error) => return Err(state_io(path, &error)),
            }
            Ok(Some(held(lock)))
        }
        Err(std::fs::TryLockError::Error(error)) => Err(state_io(path, &error)),
    }
}

// A lock is an empty file in the existing state directory. Opening an existing
// lock read-only also works when the creator's umask removed write permission.
fn open_start_lock(path: &Path) -> io::Result<std::fs::File> {
    let mut create = std::fs::OpenOptions::new();
    create.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        create
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = match create.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let mut read = std::fs::OpenOptions::new();
            read.read(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                read.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            }
            read.open(path)?
        }
        Err(error) => return Err(error),
    };
    verify_start_lock(&file, path)?;
    Ok(file)
}

fn verify_start_lock(file: &std::fs::File, path: &Path) -> io::Result<()> {
    let opened = file.metadata()?;
    let current = std::fs::symlink_metadata(path)?;
    if !opened.is_file() || !current.file_type().is_file() {
        return Err(io::Error::other("the start lock is not a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (opened.dev(), opened.ino()) != (current.dev(), current.ino()) {
            return Err(io::Error::other(StartLockReplaced));
        }
    }
    Ok(())
}

/// Another start removed the lock file and made a new one after this start
/// opened it. The lock this start holds no longer guards anything.
#[derive(Debug)]
struct StartLockReplaced;

impl std::fmt::Display for StartLockReplaced {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the start lock changed while opening")
    }
}

impl std::error::Error for StartLockReplaced {}

/// Whether the start lock file that this start opened is gone or replaced, so
/// the start opens the lock again instead of refusing.
/// Names why the hand-off to a worktree failed, so a clean-tree refusal does not hide it.
fn with_hand_off_reason(mut refusal: Refusal, why: Option<&str>) -> Refusal {
    if refusal.code == "uncommitted-changes"
        && let Some(why) = why
    {
        refusal.message = format!(
            "{} adlc-next could not prepare a worktree for this request ({why}), so start checked this checkout.",
            refusal.message
        );
    }
    refusal
}

fn start_lock_gone(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound
        || error
            .get_ref()
            .is_some_and(|inner| inner.is::<StartLockReplaced>())
}

fn created_start_refs<'a>(
    before: &[(String, String)],
    seen: &'a [(String, String)],
) -> Vec<&'a str> {
    seen.iter()
        .filter(|(name, _)| !before.iter().any(|(old, _)| old == name))
        .map(|(name, _)| name.as_str())
        .collect()
}

fn failed_start_refs_note(
    created: &[&str],
    remaining: Option<Result<&[(String, String)], ()>>,
    origin: bool,
) -> String {
    let local: Vec<_> = match remaining {
        Some(Ok(refs)) => created
            .iter()
            .copied()
            .filter(|name| refs.iter().any(|(refname, _)| refname == name))
            .collect(),
        _ => Vec::new(),
    };
    if origin && !created.is_empty() {
        let names = created
            .iter()
            .map(|name| {
                if local.contains(name) {
                    format!("{name} (still local)")
                } else {
                    name.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let prefix = match remaining {
            Some(Ok(_)) => " Could not remove local evidence refs; origin",
            Some(Err(())) => " Could not verify local evidence cleanup; origin",
            None => " Origin",
        };
        format!("{prefix} may still hold this start's evidence refs: {names}.")
    } else {
        match remaining {
            Some(Ok(_)) if !local.is_empty() => format!(
                " Could not remove local evidence refs; check: {}.",
                local.join(", ")
            ),
            Some(Ok(_)) => " Could not remove local evidence refs; verify cleanup.".into(),
            Some(Err(())) => " Could not verify local evidence cleanup.".into(),
            None => String::new(),
        }
    }
}

/// Makes the folder of a new run. A folder that exists means an id clash, so
/// a new id is minted. An id whose code a change folder in `top` or an existing
/// run in `common_dir` already uses is skipped too, so each run folder belongs
/// to one run (contract §2, "Run folders").
/// The harness that starts a run for `session`. A Claude Code session has a session-start
/// record. Any other harness report comes from the OpenCode adapter. A start with no report names no harness.
fn harness_name(common_dir: &Path, session: &str, reported: bool) -> Option<String> {
    if crate::claude_code::started_by_claude_code(common_dir, session) {
        Some(crate::claude_code::HARNESS.to_string())
    } else {
        reported.then(|| "opencode".to_string())
    }
}

fn new_run_dir(common_dir: &Path, top: &Path) -> Result<(String, PathBuf), Refusal> {
    let runs = state::runs_dir(common_dir);
    std::fs::create_dir_all(&runs).map_err(|e| state_io(&runs, &e))?;
    let folders: Vec<String> = std::fs::read_dir(top.join(".adlc").join("changes"))
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .collect();
    let existing_codes: Vec<String> = std::fs::read_dir(&runs)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter_map(|id| adlc_evidence::run_folder::code(&id))
        .collect();
    for _ in 0..8 {
        let run = ids::new_ticket_id();
        let code = adlc_evidence::run_folder::code(&run);
        if folders
            .iter()
            .any(|folder| adlc_evidence::run_folder::belongs(folder, &run))
            || code
                .as_deref()
                .is_some_and(|c| existing_codes.iter().any(|seen| seen == c))
        {
            continue;
        }
        let dir = runs.join(&run);
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok((run, dir)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(state_io(&dir, &e)),
        }
    }
    Err(Refusal::new(
        "state-io",
        "Could not find a free run id after 8 tries.",
        "Repeat the request. If it fails again, tell the owner.",
    ))
}

/// The stand-in for "no unchecked commits" on a start with `--parent`.
fn no_retroactive_with_parent() -> Refusal {
    Refusal::new(
        "no-retroactive",
        "The run starts on a parent branch, so ADLC does not check the branch's earlier commits.",
        "Call start --parent <branch> <request>.",
    )
}

impl Engine {
    /// `start`, where a config key that this core does not know says that ADLC is older than
    /// the repository (contract §7.1, "A core older than the repository").
    pub(super) fn start(
        &self,
        repo: &Repo,
        obj: &Map<String, Value>,
        session: &str,
        announce: &mut dyn FnMut(ReplyBudget),
        phased: bool,
        approved_work: Option<&Value>,
    ) -> Result<Value, Refusal> {
        // The run records the hash of this binary. Hashing a large binary takes longer than the
        // rest of the start, so it runs beside it.
        crate::kept_build::start_hashing();
        // A fresh session starts from a saved hand-off (contract §7.2, "A long chat at
        // `start`"). The hand-off is used once, when its start succeeds.
        let handoff = if approved_work.is_none() {
            crate::handoff::load(repo, obj)?
        } else {
            None
        };
        // A start on a branch that clashes with the branch mirror gets a free branch name first.
        let (repo, rename_notice) = crate::branch_rename::prepare_start(repo)?;
        let repo = &repo;
        let obj = handoff.as_ref().map_or(obj, |loaded| &loaded.obj);
        let host_possible =
            !phased && self.eval.is_none() && crate::named_issue::origin(&repo.top).is_some();
        let mut work_sent = false;
        let mut combined = |budget| match budget {
            ReplyBudget::Work(limit) if !phased => {
                if !work_sent {
                    work_sent = true;
                    announce(ReplyBudget::Work(
                        limit
                            + if host_possible {
                                RETRO_CONTEXT_HOST_LIMIT
                            } else {
                                Duration::ZERO
                            },
                    ));
                }
            }
            other => announce(other),
        };
        let result = self.start_checked(repo, obj, session, &mut combined, phased, approved_work);
        let result = result.map(|mut reply| {
            if let Some(notice) = &rename_notice {
                let combined = reply["notice"]
                    .as_str()
                    .map_or_else(|| notice.clone(), |existing| format!("{existing} {notice}"));
                reply["notice"] = json!(combined);
            }
            reply
        });
        result
            .inspect(|_| {
                if let Some(loaded) = &handoff {
                    crate::handoff::mark_used(repo, &loaded.id);
                }
            })
            .map_err(|refusal| {
                // Claude Code's adapter reports `nativeQuestion`; its tool has no `confirm` action.
                let claude_code = obj
                    .get("capabilities")
                    .and_then(|capabilities| capabilities.get(crate::native_question::CAPABILITY))
                    == Some(&Value::Bool(true))
                    || crate::claude_code::inside_claude_code(&|name| std::env::var(name).ok());
                crate::stale_adlc::explain(refusal, &repo.top, claude_code)
            })
    }

    fn start_checked(
        &self,
        repo: &Repo,
        obj: &Map<String, Value>,
        session: &str,
        announce: &mut dyn FnMut(ReplyBudget),
        phased: bool,
        approved_work: Option<&Value>,
    ) -> Result<Value, Refusal> {
        if let Some(mode) = &self.eval {
            mode.check(repo)?;
        }
        match obj.get("run") {
            None | Some(Value::Null) => {}
            Some(Value::String(run)) if ids::is_ticket_id(run) => {
                state::load(&repo.common_dir, run)?;
            }
            Some(_) => {
                return Err(bad_request(
                    "`run` is not a ticket id.",
                    "Pass a run id like T-… as given by start, or leave `run` out to use the run of this branch.",
                ));
            }
        }
        let start_message = match obj.get("startMessage") {
            None | Some(Value::Null) => None,
            Some(Value::String(id)) if !id.trim().is_empty() => Some(id.clone()),
            _ => {
                return Err(bad_request(
                    "`startMessage` must be non-empty text or null.",
                    "Pass the starting user message id, or omit it.",
                ));
            }
        };
        let start_origin = match obj.get("startOrigin") {
            None | Some(Value::Null) => None,
            Some(Value::String(id)) if id.len() <= 512 => Some(id.clone()),
            Some(Value::String(_)) => {
                return Err(bad_request(
                    "`startOrigin` must have at most 512 UTF-8 bytes.",
                    "Pass the session id that started this one, or omit `startOrigin`.",
                ));
            }
            Some(_) => {
                return Err(bad_request(
                    "`startOrigin` must be text.",
                    "Pass the session id that started this one, or omit `startOrigin`.",
                ));
            }
        };
        let start_context = obj
            .get("startContext")
            .map(|value| adapter::message_ids(value, "startContext"))
            .transpose()?
            .flatten();
        let context_discarded = obj.contains_key("startContext") && start_context.is_none();
        if let Some(context) = &start_context
            && start_message
                .as_deref()
                .is_none_or(|start| context.last().map(String::as_str) != Some(start))
        {
            return Err(bad_request(
                "`startContext` must end with `startMessage`.",
                "Pass the ordered context through the starting user message, or omit it.",
            ));
        }
        let mut start_compaction = obj
            .get("startCompaction")
            .map(|value| adapter::compaction(value, "startCompaction"))
            .transpose()?;
        if context_discarded {
            start_compaction = None;
        } else if start_compaction.is_some() && start_context.is_none() {
            return Err(bad_request(
                "`startCompaction` needs `startContext`.",
                "Pass both fields from the same context result, or omit them.",
            ));
        }
        let started_at = match obj.get("startedAt") {
            None => None,
            Some(value) => Some(value.as_u64().ok_or_else(|| {
                bad_request(
                    "`startedAt` must be a Unix millisecond timestamp.",
                    "Pass a non-negative integer timestamp, or omit it.",
                )
            })?),
        };
        // The artifacts level for this run only (contract §6, "`pull-request`: artifacts").
        let artifacts = match obj.get("artifacts") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_str()
                    .and_then(crate::settings::ArtifactsLevel::parse)
                    .ok_or_else(|| {
                        bad_request(
                            "`artifacts` must be off, complex, most or every.",
                            "Pass one of these levels for this run, or omit it to use the setting.",
                        )
                    })?
                    .as_str()
                    .to_owned(),
            ),
        };
        // The plan diagram level for this run only (contract §7.2, "Packet field:
        // `planDiagram`").
        let diagram = match obj.get("diagram") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_str()
                    .and_then(crate::settings::ArtifactsLevel::parse)
                    .ok_or_else(|| {
                        bad_request(
                            "`diagram` must be off, complex, most or every.",
                            "Pass one of these levels for this run, or omit it to use the setting.",
                        )
                    })?
                    .as_str()
                    .to_owned(),
            ),
        };
        let capabilities = adapter::parse_capabilities(obj.get("capabilities"))?;
        let harness = adapter::parse_harness(obj.get("harness"))?;
        // The owner's words for the model of a work role, for this run only (contract §7.2,
        // "Models for one run").
        let mut models = crate::run_models::parse(obj);
        // Settings that the owner asks for in their own words, for this run only (contract
        // §12, "Settings for one run").
        let asked_settings = crate::run_settings::parse(obj);
        let harness_models = harness
            .as_ref()
            .map(|h| h.models.clone())
            .unwrap_or_default();
        // A harness without `modelPerDispatch` chooses each subagent's model itself, so its
        // names keep the models config. The run still starts, and only the run log says so.
        if capabilities.get("modelPerDispatch") != Some(&true) {
            for named in std::mem::take(&mut models.named) {
                models.unread.push(format!(
                    "models.{} on a harness that chooses its models",
                    named.role
                ));
            }
        }
        let named_models = std::mem::take(&mut models.named);
        let judge_replies = crate::signals::harness_judge::replies_from(obj)?;
        // An answer that resumes start cannot carry judge replies, so it keeps the conservative path.
        let fallback_replies = judge_replies.clone();
        let harness_judge = approved_work
            .is_none()
            .then(|| {
                // A harness that cannot carry a start reply keeps the conservative path.
                if capabilities.get("triageStart") == Some(&false) {
                    return None;
                }
                crate::signals::harness_judge::for_point(
                    crate::signals::harness_judge::Point::Start,
                    session,
                    &repo.common_dir,
                    &repo.top,
                    &capabilities,
                    harness.clone(),
                    judge_replies,
                )
            })
            .flatten();
        let long_chat_fallback = if harness_judge.is_some() {
            crate::signals::harness_judge::for_cheap_fallback(
                crate::signals::harness_judge::Point::Start,
                session,
                &repo.common_dir,
                &repo.top,
                &capabilities,
                harness.clone(),
                fallback_replies,
            )
        } else {
            None
        };
        let harness = harness.map(|report| report.to_value());
        let request = match obj.get("request") {
            None | Some(Value::Null) => None,
            Some(Value::String(r)) => (!r.trim().is_empty()).then(|| r.to_string()),
            Some(_) => {
                return Err(bad_request(
                    "The request must be text.",
                    "Use text or omit request to check existing commits.",
                ));
            }
        };
        // The unmerged parent branch that the owner named with `start --parent` (contract §7.2,
        // "Start on an unmerged parent branch"). Naming it confirms that the run stacks on it.
        let parent = match obj.get("parent") {
            None | Some(Value::Null) => None,
            Some(Value::String(branch))
                if !branch.trim().is_empty() && !branch.starts_with('-') =>
            {
                Some(branch.trim().to_owned())
            }
            Some(_) => {
                return Err(bad_request(
                    "`parent` must be the name of a branch.",
                    "Pass the parent branch name, or omit it.",
                ));
            }
        };
        if parent.is_some() && request.is_none() {
            return Err(bad_request(
                "start --parent needs a request.",
                "Call start --parent <branch> <request>.",
            ));
        }
        // The agent's summary of the chat, kept apart from the owner's words (contract §7.2,
        // "The start context").
        let context = crate::start_context::parse(obj.get(crate::start_context::FIELD))?;
        let agreed = match &context {
            Some(context) => crate::start_context::agreed(context)?,
            None => Vec::new(),
        };
        let Some(branch) = &repo.branch else {
            return Err(Refusal::new(
                "detached-head",
                "HEAD is detached, so a run has no branch to belong to.",
                "Check out a branch, then call start again.",
            ));
        };
        // Evidence can publish to the branch mirror refs/heads/adlc/*. A run branch there would
        // be pushed into that namespace.
        // A run that does not load may be the open run of this branch. Do not
        // open a second run beside it.
        if state::find_run(&repo.common_dir, branch).is_none_or(|run| run.status != RunStatus::Open)
            && let Some(refusal) = state::damaged_run(&repo.common_dir)
        {
            return Err(refusal);
        }
        let unreadable_open_ancestry = state::find_run(&repo.common_dir, branch)
            .is_some_and(|run| run.status == RunStatus::Open)
            && crate::adoption::checked_chain(&repo.common_dir, session).is_err();
        if approved_work.is_none() && !unreadable_open_ancestry {
            if state::find_run(&repo.common_dir, branch)
                .is_some_and(|run| run.status == RunStatus::Open)
                && crate::retroactive::pending::exists(repo, session)?
            {
                return Err(pending_retroactive_conflict());
            }
            crate::retroactive::pending::discard_stale_on_start(repo, session)?;
        }
        if approved_work.is_none()
            && !unreadable_open_ancestry
            && let Some(pending) = crate::retroactive::pending::peek(repo, session)?
        {
            if state::find_run(&repo.common_dir, branch)
                .is_some_and(|run| run.status == RunStatus::Open)
            {
                return Err(pending_retroactive_conflict());
            }
            if request.as_deref() == pending["request"].as_str() {
                return Ok(pending);
            }
            return Err(Refusal::new(
                "retroactive-choice-pending",
                "This session already has a pending question about unchecked commits.",
                "Call next and answer that question, or start the other request in a new session.",
            ));
        }
        let host = worktree::Host::detect();
        let move_failed = host == worktree::Host::OpenChamber
            && obj
                .get("params")
                .and_then(|params| params.get(worktree::MOVE_FAILED))
                .and_then(Value::as_bool)
                == Some(true);
        if let Some(open) = state::find_run(&repo.common_dir, branch)
            && open.status == RunStatus::Open
        {
            let dir = state::run_dir(&repo.common_dir, &open.run);
            // This lock is independent of the run lock, which a long operation may hold.
            let policy_lock = crate::adoption::lock(&dir)?;
            let open = state::load(&repo.common_dir, &open.run)?;
            if open.status != RunStatus::Open {
                return Err(Refusal::new(
                    "run-closed",
                    format!("Run {} closed while start was checking it.", open.run),
                    "Call start again for the new work.",
                ));
            }
            self.table.check_binding(&dir)?;
            let mut policy = crate::adoption::Policy::load(&dir)?;
            let different = request
                .as_deref()
                .is_some_and(|text| text.trim() != open.request.trim());
            // Why the request stays with the open run, for the refusal below.
            let mut why = if request.is_none() {
                "the start names no request".to_string()
            } else {
                "the request is the open run's request".to_string()
            };
            let mut fix: Option<String> = None;
            if different {
                let related = match crate::adoption::related(&repo.common_dir, &open, session) {
                    Ok(related) => related,
                    Err(error) => {
                        // An unreadable chain cannot establish that this session
                        // belongs to the run. Keep the conflict across a retry.
                        if session != open.session && !open.sessions.contains(session) {
                            crate::eval::check_process(self.eval.as_ref(), repo, &open)?;
                            policy.record(&open, session)?;
                            policy.save(&dir)?;
                        }
                        return Err(error);
                    }
                };
                if !related {
                    crate::eval::check_process(self.eval.as_ref(), repo, &open)?;
                    policy.record(&open, session)?;
                    policy.save(&dir)?;
                    // Separate work moves to its own worktree and leaves the open run alone. The
                    // move wins over Undo: an Undo during the move may not stop the new run.
                    let target = match (approved_work, request.as_deref()) {
                        (None, Some(text)) => self.separate_work(repo, &open, text),
                        _ => Err(Stay::belongs(
                            "the owner already chose to check these commits",
                        )),
                    };
                    let target = target.map_err(|stay| {
                        why = stay.why;
                        fix = stay.fix;
                    });
                    if let Some(text) = request.as_deref()
                        && let Ok(target) = target
                    {
                        drop(policy_lock);
                        if phased {
                            check_start_git_deadline(phased)?;
                        }
                        crate::named_issue::check_repository(&repo.top, text)?;
                        if phased {
                            check_start_git_deadline(phased)?;
                            announce(ReplyBudget::Staged(
                                worktree::FETCH_LIMIT + Duration::from_secs(10),
                                "git",
                            ));
                        }
                        // After a failed OpenChamber move, ADLC makes the worktree itself and
                        // the agent opens a new session there.
                        let host = if move_failed {
                            worktree::Host::Other
                        } else {
                            host
                        };
                        let files = crate::handoff_files::carry(
                            &repo.top,
                            &[Some(text), context.as_deref()]
                                .into_iter()
                                .flatten()
                                .collect::<Vec<_>>(),
                            &crate::handoff_files::new_id(),
                        );
                        let text = &files.request(text);
                        let mut reply =
                            Self::hand_off_open_run(repo, &open, &target, host, text, move_failed)
                                .inspect_err(|_| files.discard())?;
                        Self::with_files(&mut reply, &files);
                        adapter::keep_start_fields(
                            &mut reply,
                            &[
                                ("artifacts", artifacts.as_deref().map(Value::from)),
                                ("diagram", diagram.as_deref().map(Value::from)),
                                (
                                    crate::run_models::FIELD,
                                    obj.get(crate::run_models::FIELD)
                                        .filter(|_| !named_models.is_empty())
                                        .cloned(),
                                ),
                                (
                                    crate::run_settings::FIELD,
                                    obj.get(crate::run_settings::FIELD)
                                        .filter(|value| !value.is_null())
                                        .cloned(),
                                ),
                                (
                                    crate::run_settings::SET_FIELD,
                                    obj.get(crate::run_settings::SET_FIELD)
                                        .filter(|value| !value.is_null())
                                        .cloned(),
                                ),
                                (
                                    crate::start_context::FIELD,
                                    crate::start_context::carried(
                                        obj.get(crate::start_context::FIELD),
                                    )
                                    .map(Value::from),
                                ),
                            ],
                        );
                        return Ok(reply);
                    }
                } else {
                    why = format!("this session is part of run {}", open.run);
                }
            }
            let blocked = policy.blocks_session(&repo.common_dir, &open, session)?;
            if state::load(&repo.common_dir, &open.run)?.status != RunStatus::Open {
                return Err(Refusal::new(
                    "run-closed",
                    format!("Run {} closed while start was checking it.", open.run),
                    "Call start again for the new work.",
                ));
            }
            let next = if blocked && open.eval {
                "Continue in the eval run's holder session, or stop the eval and start it again."
                    .into()
            } else if let Some(fix) = fix {
                fix
            } else {
                open_run_next(&open.run, blocked)
            };
            let idle = Self::idle_note(repo, &open)
                .map(|note| format!(" {note}"))
                .unwrap_or_default();
            return Err(Refusal::new(
                "run-open",
                format!(
                    "Branch `{branch}` already has an open run, {}.{idle} adlc-next did not start this request in its own worktree: {why}.",
                    open.run
                ),
                next,
            ));
        }
        // A new run in a long chat pays for the chat on every call (contract §7.2, "A long chat
        // at `start`"). An answer that resumes start was already asked in this chat.
        let mut long_chat_here = None;
        if self.eval.is_none() && approved_work.is_none() {
            if crate::handoff::fresh_session(obj)? {
                return crate::handoff::save(
                    repo,
                    session,
                    request.as_deref(),
                    context.as_deref(),
                    obj,
                );
            }
            long_chat_here = crate::long_chat::check(
                &repo.common_dir,
                session,
                obj.get(crate::long_chat::FIELD),
                request.as_deref(),
                context
                    .as_deref()
                    .is_some_and(|context| !context.trim().is_empty()),
                crate::long_chat::Judges {
                    primary: harness_judge.as_ref(),
                    fallback: long_chat_fallback.as_ref(),
                    fresh_route: crate::worktree::Host::detect()
                        == crate::worktree::Host::OpenChamber,
                },
            )?;
        }
        // Eval runs skip issue reads, so they never compare the issue's repository.
        if self.eval.is_none()
            && approved_work.is_none()
            && let Some(request) = &request
        {
            crate::named_issue::check_repository(&repo.top, request)?;
        }
        if approved_work.is_none()
            && let Some(refusal) = crate::reopen::certified_on_branch(repo, branch)
        {
            return Err(refusal);
        }
        // A request that only asks to start a new run, such as `New run`, names no work. With
        // no context, ADLC asks the owner what the run should change before any run, folder
        // or worktree exists. Their answer starts the run. A later start replaces the question.
        crate::start_goal::clear(repo, session);
        let names_no_change = crate::start_goal::names_no_change(obj, request.as_deref())?;
        if self.eval.is_none() && context.is_none() && approved_work.is_none() && names_no_change {
            return crate::start_goal::ask(repo, session, obj);
        }
        let clean_next = (
            crate::retroactive::entry::DIRTY_NEXT,
            crate::retroactive::entry::DIRTY_HIDDEN_NEXT,
        );
        // Decide before the ignore-file repair can commit anything. A refusal or
        // owner question must leave the branch and its unchecked work alone.
        let mut screened_work = None;
        let mut merged_here = false;
        let mut worktree_notice = None;
        // A pull request link selects retroactive mode before any new-work hand-off or
        // ignore-file repair. In particular, a failed move must not start on main.
        let mut pr_head = None;
        if approved_work.is_none()
            && let Some(text) = request.as_deref()
            && crate::named_issue::pr::parse(text).is_some_and(|reference| {
                reference.origin_match(&repo.top) != crate::named_issue::pr::OriginMatch::Different
            })
        {
            if self.eval.is_some() {
                return Err(Refusal::new(
                    "eval-pull-request",
                    "An eval cannot read the pull request or select its branch.",
                    "Start outside eval mode to check the pull request.",
                ));
            }
            let mode = crate::settings::effective_worktree_mode(&repo.top)?;
            if phased {
                check_start_git_deadline(phased)?;
                announce(ReplyBudget::Staged(
                    crate::named_issue::TIMEOUT + worktree::FETCH_LIMIT + Duration::from_secs(10),
                    "git",
                ));
            } else {
                announce(ReplyBudget::Work(
                    HOST_REPLY_LIMIT
                        + crate::named_issue::TIMEOUT
                        + worktree::FETCH_LIMIT
                        + Duration::from_secs(10),
                ));
            }
            match worktree::decide_pr_on(
                host,
                repo,
                mode,
                text,
                worktree::now_secs(),
                move_failed,
                session,
            ) {
                worktree::PrRoute::NoMatch => {
                    return Err(Refusal::new(
                        "pull-request-origin-changed",
                        "The origin repository changed while checking the pull request.",
                        "Check origin, then repeat the request.",
                    ));
                }
                worktree::PrRoute::SameBranch(head) => pr_head = Some(head),
                worktree::PrRoute::Refusal(refusal) => return Err(refusal),
                worktree::PrRoute::Decision(worktree::Decision::Ask(choice)) => {
                    return worktree::choice::ask_with_prompt(
                        repo,
                        session,
                        choice,
                        text,
                        capabilities.get("questions") == Some(&true),
                    );
                }
                worktree::PrRoute::Decision(decision) => {
                    return Ok(Self::decision_reply(decision, text));
                }
            }
            if phased {
                check_start_git_deadline(phased)?;
                announce(ReplyBudget::Staged(Duration::from_secs(20), "git"));
            }
        }
        let dirty =
            || crate::statements::require_clean_with_baseline(repo, "start", clean_next).is_err();
        // New work on a dirty checkout of another branch cannot start here. It starts in a
        // fresh worktree from origin's default branch, and the checkout stays as it is. A
        // request about this branch, a go-ahead and a stacked run keep the clean-tree check.
        let dirty_elsewhere = |text: &str| {
            self.table.signal_driven()
                && parent.is_none()
                && !crate::start_context::go_ahead(text)
                && worktree::about(text) != Some(worktree::Work::ThisBranch)
                && !crate::worktree::carried(repo, text)
                && dirty()
        };
        let default_checkout = worktree::is_default_branch_checkout(repo, branch);
        if pr_head.is_none()
            && approved_work.is_none()
            && let Some(text) = request.as_deref()
            && self.eval.is_none()
            // After a failed OpenChamber move, a clean checkout starts here. A dirty one
            // cannot, so ADLC creates a managed worktree in place of the move.
            && ((default_checkout && (!move_failed || dirty()))
                || (!default_checkout && dirty_elsewhere(text)))
            && let Some(base_branch) = if default_checkout {
                Some(branch.to_owned())
            } else {
                worktree::default_branch(&repo.top)
            }
        {
            let host = if move_failed {
                worktree::Host::Other
            } else {
                host
            };
            match crate::settings::effective_worktree_mode(&repo.top) {
                Ok(mode)
                    if matches!(
                        mode,
                        crate::settings::WorktreeMode::Reuse | crate::settings::WorktreeMode::New
                    ) =>
                {
                    if phased {
                        check_start_git_deadline(phased)?;
                        announce(ReplyBudget::Staged(
                            worktree::FETCH_LIMIT + Duration::from_secs(10),
                            "git",
                        ));
                    }
                    match worktree::hand_off_default_branch(
                        host,
                        repo,
                        &base_branch,
                        mode,
                        worktree::now_secs(),
                    ) {
                        worktree::Decision::Here(_, notice) => worktree_notice = notice,
                        decision => {
                            return Ok(Self::decision_reply(decision, text));
                        }
                    }
                    if phased {
                        check_start_git_deadline(phased)?;
                        announce(ReplyBudget::Staged(Duration::from_secs(20), "git"));
                    }
                }
                Ok(_) => {}
                Err(refusal) => worktree_notice = Some(refusal.message),
            }
        }
        // The parent branch's commits are the parent's work, not unchecked commits of this run.
        let work = if parent.is_some() {
            Err(no_retroactive_with_parent())
        } else {
            crate::retroactive::local::gather(repo)
        };
        if pr_head.is_none()
            && approved_work.is_none()
            && let Ok(work) = &work
        {
            let head = work["head"].as_str().unwrap();
            if phased {
                check_start_git_deadline(phased)?;
                announce(ReplyBudget::Staged(
                    worktree::FETCH_LIMIT + Duration::from_secs(10),
                    "git",
                ));
            }
            let merged = crate::retroactive::merged::merged(repo, head);
            if phased {
                check_start_git_deadline(phased)?;
                announce(ReplyBudget::Staged(Duration::from_secs(20), "git"));
            }
            if let Some(merged) = merged {
                if git::discover(&repo.top)?.branch != repo.branch
                    || crate::retroactive::local::read(&repo.top, &["rev-parse", "HEAD"])? != head
                {
                    return Err(stale_retroactive_choice());
                }
                crate::statements::require_clean_with_baseline(repo, "start", clean_next)?;
                if self.eval.is_none() && !move_failed {
                    match crate::settings::effective_worktree_mode(&repo.top) {
                        Ok(mode) => match worktree::hand_off_merged(
                            host,
                            repo,
                            merged,
                            mode,
                            worktree::now_secs(),
                        ) {
                            worktree::Decision::Here(_, notice) => worktree_notice = notice,
                            decision => {
                                return Ok(Self::decision_reply(
                                    decision,
                                    request.as_deref().unwrap_or(""),
                                ));
                            }
                        },
                        Err(refusal) => worktree_notice = Some(refusal.message),
                    }
                }
                if request.is_none() {
                    return Ok(json!({
                        "ok": true, "waitingFor": "owner", "text": "Ask the owner for the next request.",
                    }));
                }
                merged_here = true;
            }
        }
        // A go-ahead request names no work. On a branch with unchecked commits it acts as a start
        // with no request: the start context, not its words, says what the work is for.
        let go_ahead = names_no_change
            || request
                .as_deref()
                .is_some_and(crate::start_context::go_ahead);
        if let Some(text) = request.as_deref().filter(|_| !merged_here) {
            match work {
                Ok(work) => {
                    if pr_head
                        .as_deref()
                        .is_some_and(|head| work["head"].as_str() != Some(head))
                    {
                        return Err(stale_retroactive_choice());
                    }
                    if self.table.signal_driven() {
                        crate::statements::require_clean_with_baseline(repo, "start", clean_next)
                            .map_err(|refusal| {
                            with_hand_off_reason(refusal, worktree_notice.as_deref())
                        })?;
                    }
                    let relation = if let Some(approved) = approved_work {
                        if approved != &work {
                            return Err(stale_retroactive_choice());
                        }
                        crate::retroactive::relation::Relation::Related
                    } else if pr_head.is_some() || crate::worktree::carried(repo, text) {
                        // The pull request names this branch, or the owner already chose it.
                        crate::retroactive::relation::Relation::Related
                    } else if go_ahead && context.is_none() {
                        // A go-ahead with nothing agreed in the chat can only mean these commits.
                        crate::retroactive::relation::Relation::Related
                    } else {
                        crate::retroactive::relation::classify(
                            repo,
                            text,
                            context.as_deref(),
                            &work,
                            harness_judge.as_ref(),
                        )?
                    };
                    if git::discover(&repo.top)?.branch != repo.branch
                        || crate::retroactive::local::gather(repo).ok().as_ref() != Some(&work)
                    {
                        return Err(stale_retroactive_choice());
                    }
                    if state::find_run(&repo.common_dir, branch)
                        .is_some_and(|run| run.status == RunStatus::Open)
                    {
                        return Err(Refusal::new(
                            "run-open",
                            format!("Branch `{branch}` already has an open run."),
                            "Call next to resume it.",
                        ));
                    }
                    match relation {
                        crate::retroactive::relation::Relation::Related => {
                            screened_work = Some(work);
                        }
                        crate::retroactive::relation::Relation::Unrelated => {
                            return Err(unrelated_retroactive());
                        }
                        crate::retroactive::relation::Relation::Unclear => {
                            if self.eval.is_some() {
                                return Err(Refusal::new(
                                    "eval-retroactive-unclear",
                                    "The eval request cannot be matched to the unchecked commits.",
                                    "Use an unambiguous request or start on a branch without unchecked commits.",
                                ));
                            }
                            let mut start = Map::new();
                            start.insert("request".into(), json!(text));
                            start.insert("capabilities".into(), json!(capabilities));
                            if let Some(context) = &context {
                                start.insert(crate::start_context::FIELD.into(), json!(context));
                            }
                            if let Some(message) = &start_message {
                                start.insert("startMessage".into(), json!(message));
                            }
                            if let Some(context) = &start_context {
                                start.insert("startContext".into(), json!(context));
                            }
                            if let Some(compaction) = &start_compaction {
                                start.insert("startCompaction".into(), compaction.clone());
                            }
                            if let Some(at) = started_at {
                                start.insert("startedAt".into(), json!(at));
                            }
                            if let Some(harness) = &harness {
                                start.insert("harness".into(), harness.clone());
                            }
                            return crate::retroactive::pending::ask(repo, session, &start, &work);
                        }
                    }
                }
                Err(_) if approved_work.is_some() => return Err(stale_retroactive_choice()),
                // A pull request is retroactive, never a request for a new run at HEAD.
                Err(error) if pr_head.is_some() => return Err(error),
                Err(error)
                    if matches!(
                        error.code,
                        "no-retroactive"
                            | "retroactive-has-ticket"
                            | "retroactive-no-base"
                            | "retroactive-many-bases"
                            | "retroactive-on-default-branch"
                    ) => {}
                Err(error) => return Err(error),
            }
        } else if approved_work.is_some() {
            return Err(stale_retroactive_choice());
        }
        let repair_notice = crate::run_documents::repair_for_start(repo, clean_next)
            .map_err(|refusal| with_hand_off_reason(refusal, worktree_notice.as_deref()))?;
        let report_repair = |mut refusal: Refusal| {
            if let Some(notice) = &repair_notice {
                refusal.message = format!("{notice} {}", refusal.message);
            }
            refusal
        };
        let mut ignore_baseline = None;
        if self.table.signal_driven() || request.is_none() || repair_notice.is_some() {
            ignore_baseline = crate::statements::require_clean_with_baseline(
                repo, "start", clean_next,
            )
            .map_err(|refusal| {
                report_repair(with_hand_off_reason(refusal, worktree_notice.as_deref()))
            })?;
        }
        check_start_git_deadline(phased).map_err(&report_repair)?;
        if repair_notice.is_some() && !phased {
            crate::run_documents::finish_start_repair(repo).map_err(&report_repair)?;
        }
        // A start that skips the clean check still saves what it can; without a
        // baseline, later checks use the strict rule (#509).
        let ignore_baseline =
            ignore_baseline.or_else(|| crate::ignore_baseline::current(repo).ok());
        let mut retroactive = if merged_here || parent.is_some() {
            None
        } else {
            match crate::retroactive::local::gather(repo) {
                Ok(work) => Some(work),
                Err(error)
                    if request.is_some()
                        && matches!(
                            error.code,
                            "no-retroactive"
                                | "retroactive-has-ticket"
                                | "retroactive-no-base"
                                | "retroactive-many-bases"
                                | "retroactive-on-default-branch"
                        ) =>
                {
                    None
                }
                Err(error) => return Err(report_repair(error)),
            }
        };
        if request.is_some() && screened_work.is_some() && retroactive.is_none() {
            return Err(report_repair(stale_retroactive_choice()));
        }
        if request.is_some()
            && let Some(work) = &retroactive
        {
            let Some(screened) = &screened_work else {
                return Err(report_repair(stale_retroactive_choice()));
            };
            let same_work = if repair_notice.is_none() {
                screened == work
            } else {
                let old = screened["head"].as_str().unwrap_or("");
                let new = work["head"].as_str().unwrap_or("");
                screened["base"] == work["base"]
                    && crate::retroactive::local::read(
                        &repo.top,
                        &["rev-list", "--count", &format!("{old}..{new}")],
                    )? == "1"
                    && crate::retroactive::local::read(
                        &repo.top,
                        &["diff", "--name-only", old, new, "--"],
                    )? == ".gitignore"
                    && crate::retroactive::local::output(
                        &repo.top,
                        &["merge-base", "--is-ancestor", old, new],
                    )?
                    .status
                    .success()
            };
            if !same_work {
                return Err(report_repair(stale_retroactive_choice()));
            }
        }
        if request.is_some()
            && !go_ahead
            && let Some(work) = &mut retroactive
        {
            work["intent"] = json!({"source":"request"});
        }
        let request = request.unwrap_or_else(|| {
            format!(
                "Check the {} commits on this branch that no run has checked.",
                retroactive.as_ref().unwrap()["commitCount"]
            )
        });
        let settings = if self.eval.is_some() {
            Settings::default()
        } else {
            Settings::load().unwrap_or_else(|_| Settings {
                session_title_rule: String::new(),
                ..Settings::default()
            })
        };
        check_start_git_deadline(phased).map_err(&report_repair)?;
        // A request that only says to begin names no change. The agent has the chat that agreed
        // the plan, so the agent sends it as context; the owner is not asked again.
        if context.is_none()
            && self.eval.is_none()
            && retroactive.is_none()
            && crate::start_context::go_ahead(&request)
        {
            return Err(report_repair(crate::start_context::missing()));
        }
        let (run, dir) = new_run_dir(&repo.common_dir, &repo.top).map_err(&report_repair)?;
        // The dashboard shows the run as `starting` from here, before the run has a state
        // (contract §13, "Dashboard"). A failed write must not refuse the start.
        let _ = crate::dashboard::starting::write(
            &dir,
            &crate::dashboard::starting::Note {
                request: request.clone(),
                branch: branch.clone(),
                session: session.to_string(),
                started_at: crate::engine::now_millis(),
            },
        );
        // This fresh ticket's folder was created exclusively by this start, so its
        // new refs belong to it. Refs already present in the snapshot are never touched.
        // Both snapshots read live: a git process of this start can create a ref.
        let before = adlc_evidence::local_refs_live(&repo.top, &run);
        let id = run.clone();
        // The release that an automatic update installs after the reply (contract §7.1,
        // "Automatic updates").
        let mut auto_update: Option<String> = None;
        let mut result: Result<_, Refusal> = (|| {
            check_start_git_deadline(phased)?;
            let recorded = if let Some(work) = &retroactive {
                adlc_packs::changes::record_base_at(&repo.top, &dir, work["base"].as_str().unwrap())
            } else {
                adlc_packs::changes::record_base(&repo.top, &dir)
            };
            recorded.map_err(|e| Refusal::new("state-io", e.message, e.next))?;
            check_start_git_deadline(phased)?;
            if let Some(baseline) = &ignore_baseline {
                crate::ignore_baseline::save(&dir, baseline)?;
            }
            // A base test run of this base's tree, from doctor, and matching required CI for
            // the exact run base commit: both only inform (§6).
            let base_tests_notice = crate::base_tests::adopt(repo, &dir);
            let base_ci_notice =
                crate::base_ci::adopt(repo, &dir, self.eval.is_some(), retroactive.is_some());
            self.table.bind(&dir).map_err(|e| state_io(&dir, &e))?;
            let mut st = RunState {
                eval: self.eval.is_some(),
                interventions: self.eval.as_ref().map(|_| BTreeMap::new()),
                stopped: None,
                last_notified_moment: None,
                retroactive,
                named_issue: None,
                folder: Some(crate::named_issue::folder_name(&run, &request)),
                run,
                request,
                branch: Some(branch.clone()),
                session: session.to_string(),
                start_session: Some(session.to_string()),
                start_message,
                start_context,
                start_compaction,
                started_at,
                routes: crate::routes::pin_at_start(self.eval.is_some()),
                routes_pending: None,
                route_change: None,
                route_repins: Vec::new(),
                root_session: Some(session.to_string()),
                builder: None,
                builder_step: None,
                planner: None,
                sessions: Default::default(),
                open: 0,
                status: RunStatus::Open,
                close: None,
                certificate_deferred: false,
                pull_request_held: false,
                pull_request: None,
                flail: BTreeMap::new(),
                build_failure_ms: 0,
                setup_refusals: BTreeMap::new(),
                auto_retried: std::collections::BTreeSet::new(),
                rounds: BTreeMap::new(),
                recommended_changes: Vec::new(),
                recommended_frozen: false,
                waits: BTreeMap::new(),
                last_intro_phase: None,
                counted_refusal: None,
                pending_mutation_skip: None,
                retried: None,
                build_fix_scope: None,
                planning_dirty: None,
                plan_problems: BTreeMap::new(),
                tried: BTreeMap::new(),
                rerun_failures: BTreeMap::new(),
                test_command_commit: None,
                test_command_recovery: false,
                waiting_for: WaitingFor::Agent,
                questions: Vec::new(),
                shown_questions: Vec::new(),
                shown_finished: Vec::new(),
                answers: Vec::new(),
                refused_replies: Vec::new(),
                proxy_sources: Default::default(),
                proxy_notes: Default::default(),
                leader_decisions: Vec::new(),
                stopped_at: None,
                stopped_step: None,
                stopped_head: None,
                resumes: Vec::new(),
                run_record: None,
                follow_ups: Vec::new(),
                related_tests: BTreeMap::new(),
                flaky_tests: BTreeMap::new(),
                unrelated_tests: BTreeMap::new(),
                head_failures: Vec::new(),
                plan_warnings: Vec::new(),
                stats: None,
                review_level: None,
                level: None,
                run_files: Default::default(),
                run_file_digests: Default::default(),
                team_review_skip: None,
                rebases: Vec::new(),
                base_move: None,
                asked: BTreeMap::new(),
                planning_questions: BTreeMap::new(),
                capabilities,
                harness_name: harness_name(&repo.common_dir, session, harness.is_some()),
                harness,
                nudges: BTreeMap::new(),
                ended_turns: BTreeMap::new(),
                turn_epoch: 0,
                turn_wakes: BTreeMap::new(),
                stop_repeats: BTreeMap::new(),
                pending_turns: BTreeMap::new(),
                observed_size: None,
                pending_sizes: Vec::new(),
                size_raises: Vec::new(),
                observed_size_steps: Vec::new(),
                observed_size_reviewers: Vec::new(),
                observed_size_signals: Vec::new(),
                observed_level_rule: None,
                signal_base: None,
                minimal_head: None,
                minimal_head_advanced: false,
                signals_sha256: None,
                previous_signals_sha256: None,
                published_refs: vec![],
                branch_pushed: None,
                publication: adlc_evidence::Namespace::Adlc,
                review_autofix: None,
                mutation_mode: None,
                test_first_mode: None,
                pull_request_artifacts: artifacts,
                plan_diagram: diagram,
                overrides: vec![],
            };
            // The run fixes its autofix level now, so a later change of a setting cannot
            // change it (contract §6, "Review: rounds").
            st.review_autofix = Some(crate::settings::run_autofix(
                settings.review_autofix,
                repo,
                &st,
                self.eval.as_ref(),
            )?);
            // The run fixes its mutation mode now. Only the owner's words change it, until
            // the plan approval (contract §6, "Mutation: off").
            st.mutation_mode = Some(crate::settings::run_mutation(
                settings.mutation_mode,
                repo,
                &st,
                self.eval.as_ref(),
            )?);
            // The run fixes its test-first mode now. Only the owner's words change it, until
            // the plan approval (contract §6, "Test-first: off").
            st.test_first_mode = Some(crate::settings::run_test_first(
                settings.test_first_mode,
                repo,
                &st,
                self.eval.as_ref(),
            )?);
            if let Some(mode) = &self.eval {
                mode.write_record(&dir)?;
            }
            st.include_session(&repo.common_dir, session);
            if self.table.steps().iter().any(|s| s.dispatch.is_some()) {
                let path = dir.join("request.txt");
                std::fs::write(&path, st.request.as_bytes()).map_err(|e| state_io(&path, &e))?;
            }
            if let Some(context) = &context {
                crate::start_context::save(&dir, context)
                    .map_err(|e| state_io(&dir.join(crate::start_context::FILE), &e))?;
            }
            // The decisions that the chat agreed before the run are answers from the start
            // context, with that source. Eval runs and retroactive runs take none, and neither
            // does an owner who turned agent answers off (contract §7.2, "Agreed decisions").
            if !st.eval && st.retroactive.is_none() && settings.agent_answers {
                crate::start_context::record(&mut st, &agreed, crate::engine::now_millis());
            }
            check_start_git_deadline(phased)?;
            let mut issue_budget = false;
            let mut issue_notice = None;
            if st.eval
                && let Some(reference) = crate::named_issue::first(&st.request)
            {
                // Eval runs stay hermetic: no issue read, no issue.md and no named-issue question.
                issue_notice = Some(format!(
                    "Eval: issue {} was not read; the planner uses the request alone.",
                    reference.label()
                ));
            } else if !st.eval
                && let Some(reference) = crate::named_issue::first(&st.request)
            {
                let crate::named_issue::Capture {
                    issue,
                    markdown,
                    failure,
                } = reference.capture(repo, || {
                    issue_budget = true;
                    if phased {
                        announce(ReplyBudget::Staged(
                            crate::named_issue::TIMEOUT + Duration::from_secs(5),
                            "issue",
                        ));
                    } else {
                        // Legacy adapters accept one work frame per request.
                        announce(ReplyBudget::Work(
                            crate::named_issue::TIMEOUT
                                + crate::signals::START_JUDGE_LIMIT
                                + Duration::from_secs(10),
                        ));
                    }
                });
                check_start_git_deadline(phased)?;
                if phased && issue_budget {
                    announce(ReplyBudget::Staged(Duration::from_secs(20), "git"));
                }
                let path = dir.join("issue.md");
                std::fs::write(&path, markdown).map_err(|e| state_io(&path, &e))?;
                if let Some(reason) = failure {
                    if crate::named_issue::alone(&st.request) {
                        st.questions
                            .push(crate::named_issue::question(&issue.reference, &reason));
                        st.waiting_for = WaitingFor::Owner;
                    } else {
                        issue_notice = Some(format!(
                            "ADLC could not read issue {}: {reason}. The planner uses the request alone.",
                            issue.reference
                        ));
                    }
                }
                st.named_issue = Some(issue);
            } else if !st.eval
                && let Some(issue) = crate::named_issue::linear(&st.request)
            {
                // ADLC never reads a Linear issue. links.txt lists it, and the planner
                // reads it with the Linear MCP tools.
                st.named_issue = Some(issue);
            }
            if let Some(work) = &st.retroactive {
                // Only a GitHub origin can need the optional host read.
                let host_possible = !st.eval && crate::named_issue::origin(&repo.top).is_some();
                if host_possible {
                    if phased {
                        announce(ReplyBudget::Staged(Duration::from_secs(40), "issue"));
                    } else {
                        announce(ReplyBudget::Work(
                            Duration::from_secs(35)
                                + crate::signals::START_JUDGE_LIMIT
                                + Duration::from_secs(10),
                        ));
                        issue_budget = true;
                    }
                }
                let text =
                    crate::retroactive::planning_read::start_context(repo, work, branch, st.eval)?;
                if phased && host_possible {
                    announce(ReplyBudget::Staged(Duration::from_secs(20), "git"));
                }
                let path = dir.join("intent.txt");
                std::fs::write(&path, text).map_err(|e| state_io(&path, &e))?;
            }
            // Eval runs stay hermetic: they list no links, so no link rule applies.
            if self.table.steps().iter().any(|s| s.dispatch.is_some()) {
                Self::save_links(&mut st, repo, &dir)?;
            }
            // Eval runs keep the models config and the owner's settings, and log each change
            // as dropped.
            let mut setting_lines = Vec::new();
            if st.eval {
                let named: Vec<(String, String)> = named_models
                    .iter()
                    .map(|n| {
                        (
                            format!("{}.{}", crate::run_models::FIELD, n.role),
                            n.words.clone(),
                        )
                    })
                    .chain(
                        models
                            .unread
                            .iter()
                            .map(|_| (crate::run_models::FIELD.to_string(), String::new())),
                    )
                    .collect();
                crate::run_settings::drop_in_eval(&dir, &asked_settings, &named);
            } else {
                setting_lines = crate::run_settings::apply(repo, &mut st, &asked_settings, None);
            }
            if !st.eval {
                let step = crate::state::step_id(&dir, st.open).unwrap_or_else(|| "start".into());
                let (set, unmatched) =
                    crate::run_models::place(&named_models, &harness_models, &step);
                if let Some(here) = long_chat_here.take() {
                    let _ = crate::state::append_log(&dir, &here.event());
                }
                for reason in models.unread.iter().chain(&unmatched) {
                    let _ = crate::state::append_log(
                        &dir,
                        &json!({"ts":crate::engine::now_millis(),"event":"run-override","status":"dropped","key":crate::run_models::FIELD,"value":"","reason":reason}),
                    );
                }
                setting_lines.extend(crate::run_models::notice(&set));
                crate::run_models::apply(&mut st.overrides, set);
            }
            let base_notice = crate::signals::start(
                repo,
                &mut st,
                &self.table,
                self.eval.as_ref(),
                &mut |budget| {
                    if phased {
                        match budget {
                            ReplyBudget::Work(limit) => {
                                announce(ReplyBudget::Staged(limit, "judge"))
                            }
                            other => announce(other),
                        }
                    } else if !issue_budget || !matches!(budget, ReplyBudget::Work(_)) {
                        announce(budget);
                    }
                },
                harness_judge.as_ref(),
                |announce| {
                    check_start_git_deadline(phased)?;
                    announce(ReplyBudget::Publication(HOST_REPLY_LIMIT));
                    Ok(())
                },
                parent.as_deref(),
            )?;
            check_start_git_deadline(phased)?;
            self.probe(&mut st, repo);
            check_start_git_deadline(phased)?;
            self.refresh_team_review(&st, repo, announce)?;
            check_start_git_deadline(phased)?;
            // A grant binds only to a real run; eval mode settles by its own config.
            let mut grant_notice = None;
            if !st.eval {
                grant_notice = self.bind_grant(repo, &st, obj)?;
            }
            // The run key, made and published before the run's first statement, so that
            // the owner can delegate it for a run without a person's remote plan approval
            // (contract §9.3, "Delegated run signers").
            let delegate_elsewhere = if st.eval {
                None
            } else {
                adlc_evidence::with_git_deadline(None, || {
                    crate::run_signer::offer_at_start(repo, &st)
                })
            };
            if let Some(mode) = &self.eval {
                if phased {
                    // Eval settlement can sign or write refs; do not kill its children.
                    adlc_evidence::with_git_deadline(None, || {
                        self.settle_eval(repo, &mut st, mode, None)
                    });
                } else {
                    self.settle_eval(repo, &mut st, mode, None);
                }
            } else {
                adlc_evidence::with_git_deadline(None, || self.settle_policy(repo, &mut st, None))?;
            }
            let settings = settings.with_run(&st.overrides);
            let mut reply = timing::phase("packet", || self.packet_inner(&st, repo, &settings))?;
            crate::run_settings::add_notices(&mut reply, &setting_lines);
            if let Some(notice) = crate::human_gates::notice(repo, &st) {
                reply["notice"] = json!(notice);
            }
            if st.eval {
                crate::eval::update_reply(&mut reply, &st);
            }
            let delegate_notice = delegate_elsewhere
                .as_ref()
                .and_then(|elsewhere| elsewhere["text"].as_str().map(str::to_string));
            if let Some(elsewhere) = delegate_elsewhere {
                reply["delegateElsewhere"] = elsewhere;
            }
            let route_notice =
                crate::remote_decision::no_route_notice(repo, &st, self.cloud_session);
            // A base key that this core does not know: ADLC is older than the repository.
            let claude_code = no_approve_action(&st)
                || crate::claude_code::inside_claude_code(&|name| std::env::var(name).ok());
            let core_notice = crate::stale_adlc::start_notice(repo, &st, claude_code);
            // A core built from another commit than the run's base.
            let build_notice = crate::stale_adlc::build_base_notice(repo, &st, claude_code);
            // One update check for this start: its notices and the automatic update share it,
            // so a check file that cannot be written does not make each of them wait for GitHub.
            let updates = crate::update_settings::UpdateSettings::at_run_base(repo, &st);
            let update_check = crate::stale_adlc::check_with(repo, &st, &updates);
            // A newer build of this ADLC's own source: a release, or main.
            let old_adlc_notice = update_check
                .as_ref()
                .and_then(crate::stale_adlc::old_adlc_start_notice);
            // An advisory that names this ADLC: a known problem, or a version below the minimum.
            let advisory_notice = update_check
                .as_ref()
                .and_then(crate::stale_adlc::advisory_start_notice);
            // What the last automatic update did, and the release to install after this reply.
            let (update_notice, install) = crate::auto_update::at_start(
                &st,
                settings.update_auto,
                &updates,
                update_check.as_ref(),
            );
            auto_update = install;
            let origin_notice = start_origin
                .as_deref()
                .filter(|origin| {
                    !origin.trim().is_empty()
                        && *origin != session
                        && matches!(
                            state::leader_checked(&repo.common_dir, session),
                            Ok(None)
                        )
                })
                .map(|_| {
                    "This session was started by another session and is not linked to it, so the owner's prompts for this run show only in this chat.".to_string()
                });
            for notice in [
                base_notice,
                base_tests_notice,
                base_ci_notice,
                issue_notice,
                grant_notice,
                delegate_notice,
                route_notice,
                core_notice,
                build_notice,
                old_adlc_notice,
                advisory_notice,
                update_notice,
                origin_notice,
                worktree_notice.map(|why| {
                    format!("Could not prepare a worktree ({why}). The request runs here.")
                }),
            ]
            .into_iter()
            .flatten()
            {
                let combined = reply["notice"]
                    .as_str()
                    .map_or_else(|| notice.clone(), |existing| format!("{existing} {notice}"));
                reply["notice"] = json!(combined);
            }
            self.add_session_title_with_settings(&mut reply, &st, repo, session, &settings);
            // Ask once whether to notify the owner (contract §12, "Notifications").
            if !st.eval
                && let Some(question) = crate::settings::notify_question()
            {
                reply["notifyQuestion"] = question;
            }
            check_start_git_deadline(phased)?;
            // A timed-out phased start must leave a completed repair pending for retry.
            if phased && repair_notice.is_some() {
                crate::run_documents::finish_start_repair(repo)?;
            }
            check_start_git_deadline(phased)?;
            let request = Value::Object(
                obj.iter()
                    .filter(|(key, _)| {
                        (!context_discarded
                            || !matches!(key.as_str(), "startContext" | "startCompaction"))
                            && !crate::signals::harness_judge::is_replies_field(key)
                    })
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
            );
            super::size_notice::update(&repo.top, &dir, &mut st, &mut reply, true)?;
            crate::phase_intro::record(&mut st, &reply);
            notifier::Transition::start(settings.notify_waiting)
                .persist(repo, &dir, &mut st, &request, &mut reply, None)?;
            let _ = record_dispatch(&dir, &st, &reply);
            Ok(reply)
        })();
        if phased && adlc_evidence::git_deadline_expired() && result.is_ok() {
            result = Err(start_git_timeout());
        }
        if let Err(refusal) = &mut result {
            // Cleanup must finish even when the read deadline expired.
            if phased {
                adlc_evidence::set_git_deadline(None);
            }
            match adlc_evidence::local_refs_live(&repo.top, &id) {
                Ok(seen) => {
                    if let Ok(before) = &before {
                        let created = created_start_refs(before, &seen);
                        let remaining =
                            adlc_evidence::remove_created_refs(&repo.top, &id, before, &seen)
                                .err()
                                .map(|_| {
                                    adlc_evidence::local_refs_live(&repo.top, &id).map_err(|_| ())
                                });
                        refusal.next.push_str(&failed_start_refs_note(
                            &created,
                            remaining
                                .as_ref()
                                .map(|result| result.as_deref().map_err(|_| ())),
                            crate::publication::has_origin(repo).unwrap_or(false),
                        ));
                    } else {
                        refusal.next.push_str(" Could not snapshot local evidence refs before start; check them by hand.");
                    }
                }
                Err(_) => refusal.next.push_str(
                    " Could not read local evidence refs after start; check them by hand.",
                ),
            }
            let spend = dir.join("spend.jsonl");
            if spend.try_exists().unwrap_or(true) {
                let id = dir.file_name().unwrap().to_string_lossy();
                let archive = repo.common_dir.join("adlc-next/refused-starts");
                let saved = archive.join(format!("{id}.jsonl"));
                let saved = if std::fs::create_dir_all(&archive)
                    .and_then(|()| std::fs::rename(&spend, &saved))
                    .is_ok()
                {
                    saved
                } else {
                    // This path is not a ticket, and only spend needs to survive cleanup.
                    let fallback = dir.with_file_name(format!(".refused-start-{id}.jsonl"));
                    if std::fs::rename(&spend, &fallback).is_err() {
                        // If the filesystem refuses both moves, don't delete paid evidence.
                        refusal.next.push_str(&format!(" Restore write access and move {} out of runs before retrying start; keep its spend.jsonl.", dir.display()));
                        return result.map_err(&report_repair);
                    }
                    fallback
                };
                refusal
                    .next
                    .push_str(&format!(" Paid usage is in {}.", saved.display()));
            }
            // Preserve the startup refusal even if cleanup also fails.
            if std::fs::remove_dir_all(&dir).is_err() {
                crate::dashboard::starting::remove(&dir);
                // Lookups skip folders without state.json; otherwise the next start refuses run-open.
                let state = dir.join("state.json");
                if std::fs::remove_file(&state)
                    .is_err_and(|error| error.kind() != std::io::ErrorKind::NotFound)
                {
                    refusal.next.push_str(&format!(" Remove {} by hand before retrying start; otherwise start refuses run-open.", state.display()));
                }
            }
        } else {
            // The run has its state now, so the dashboard reads that.
            crate::dashboard::starting::remove(&dir);
            if let Some(path) = &self.repo_list
                && crate::dashboard::repos::kept(&repo.common_dir, path)
            {
                // A personal-state failure must not refuse a persisted start.
                let _ = if crate::dashboard::repos::named_by_environment() {
                    crate::dashboard::repos::add_named(path, &repo.common_dir)
                } else {
                    crate::dashboard::repos::add_at(path, &repo.common_dir)
                };
            }
        }
        if let (Some(notice), Ok(reply)) = (&repair_notice, &mut result) {
            let combined = reply["notice"]
                .as_str()
                .map_or_else(|| notice.clone(), |existing| format!("{existing} {notice}"));
            reply["notice"] = json!(combined);
        }
        // Name the files that only a clone-local exclude hides; start accepted them.
        if let (Some(notice), Ok(reply)) = (
            ignore_baseline
                .as_ref()
                .and_then(crate::ignore_baseline::Baseline::local_notice),
            &mut result,
        ) {
            let combined = reply["notice"]
                .as_str()
                .map_or_else(|| notice.clone(), |existing| format!("{existing} {notice}"));
            reply["notice"] = json!(combined);
        }
        // A run that git signs without a key is never certified. Say so at the start, while
        // a fix still saves the run (contract §12, "Signing").
        if self.eval.is_none()
            && let Ok(reply) = &mut result
            && let Some(run) = reply["run"].as_str().map(str::to_owned)
            && let Some(notice) = crate::signing::no_key_notice(repo, &run)
        {
            let combined = reply["notice"].as_str().map_or_else(
                || notice.to_owned(),
                |existing| format!("{existing} {notice}"),
            );
            reply["notice"] = json!(combined);
        }
        // Name the tool-owned folders that the clean check of start dropped.
        if let Ok(reply) = &mut result
            && let Some(notice) = crate::tool_ignore::take_notice(repo)
        {
            let combined = reply["notice"]
                .as_str()
                .map_or_else(|| notice.clone(), |existing| format!("{existing} {notice}"));
            reply["notice"] = json!(combined);
        }
        // The install runs in a process of its own, never inside this request.
        if let (Ok(_), Some(tag)) = (&result, &auto_update) {
            crate::auto_update::spawn(&repo.top, tag);
        }
        result.map_err(report_repair)
    }
}

/// Separate work that leaves a branch with an open run: the worktree mode and origin's default
/// branch, from which the request gets its own worktree.
pub(super) struct SeparateWork {
    mode: crate::settings::WorktreeMode,
    default: String,
}

/// An open run with no activity for this many hours gets its age and open step in the reply of a
/// separate request.
const IDLE_HOURS: u64 = 24;

/// Why a request stays with the open run instead of going to its own worktree.
pub(super) struct Stay {
    /// Why, for the `run-open` message.
    why: String,
    /// The one next action when the request is separate work but no worktree can be made.
    /// `None` when the request belongs to the open run.
    fix: Option<String>,
}

impl Stay {
    /// A request that belongs to the open run.
    fn belongs(why: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            fix: None,
        }
    }
    /// Separate work for which no worktree can be made.
    fn cannot(why: impl Into<String>, fix: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            fix: Some(fix.into()),
        }
    }
}

/// The one next action of a `run-open` refusal (contract §7.1, "A branch with an open run"). A
/// request that belongs to the open run `run` resumes it. A `blocked` session cannot take the
/// run back with `next`: the owner confirms the resume.
pub(super) fn open_run_next(run: &str, blocked: bool) -> String {
    if blocked {
        format!(
            "To resume {run}, request confirm in the session whose start was refused, with kind `resume-run`, params containing that run id, and a reason. A child session must relay the page to an eligible ancestor."
        )
    } else {
        format!("Call next to resume {run}.")
    }
}

impl Engine {
    /// Where a request from outside the open run `open` goes instead of the occupied branch
    /// (contract §7.1, "A branch with an open run"). `None` keeps the `run-open` rules. The
    /// caller has checked that the session does not belong to the run.
    pub(super) fn separate_work_target(
        &self,
        repo: &Repo,
        open: &RunState,
        request: &str,
    ) -> Option<SeparateWork> {
        self.separate_work(repo, open, request).ok()
    }

    /// Like [`Self::separate_work_target`], with why the request stays with the open run.
    pub(super) fn separate_work(
        &self,
        repo: &Repo,
        open: &RunState,
        request: &str,
    ) -> Result<SeparateWork, Stay> {
        use crate::settings::WorktreeMode;
        if self.eval.is_some() || open.eval {
            return Err(Stay::belongs("an eval run keeps its branch"));
        }
        let text = request.trim();
        if text.is_empty() || text == open.request.trim() {
            return Err(Stay::belongs("the request is the open run's request"));
        }
        let mode = crate::settings::effective_worktree_mode(&repo.top).map_err(|refusal| {
            Stay::cannot(
                format!("the worktree setting cannot be read: {}", refusal.message),
                format!("{} Then call start again.", refusal.next),
            )
        })?;
        // Separate work always goes to its own worktree, with no question: `ask` makes a new
        // one. Only `off`, which the owner set on purpose, keeps ADLC from making one.
        let mode = match mode {
            WorktreeMode::Ask => WorktreeMode::New,
            WorktreeMode::Off => {
                let separate = !crate::start_context::go_ahead(text)
                    && crate::named_issue::pr::parse(text).is_none()
                    && worktree::about(text) != Some(worktree::Work::ThisBranch);
                return Err(if separate {
                    Stay::cannot(
                        "worktree.mode is off, so adlc-next makes no worktree",
                        "Ask the owner to set worktree.mode to new or reuse in their personal settings, then call start again.",
                    )
                } else {
                    Stay::belongs("worktree.mode is off, and the request is about the open run")
                });
            }
            mode => mode,
        };
        let default = worktree::default_branch(&repo.top).ok_or_else(|| {
            Stay::cannot(
                "origin has no default branch ref (origin/HEAD, origin/main or origin/master) to start a worktree from",
                "Run git fetch origin, then git remote set-head origin --auto, then call start again.",
            )
        })?;
        let occupied = worktree::Occupied::of(repo, Some(&default)).ok_or_else(|| {
            Stay::cannot(
                "the checkout is on no branch",
                "Check out a branch in this checkout, then call start again.",
            )
        })?;
        if worktree::open_run_target(&occupied, mode, request, &open.request) {
            return Ok(SeparateWork { mode, default });
        }
        Err(Stay::belongs(if crate::start_context::go_ahead(text) {
            "the request is a go-ahead for the open run"
        } else if crate::named_issue::pr::parse(text).is_some() {
            "the request is a pull request link"
        } else {
            "the request asks to continue this branch"
        }))
    }

    /// The age and the open step of `open` when it has been idle for more than a day, for the
    /// owner, who may want to stop it (contract §7.1, "A branch with an open run").
    pub(super) fn idle_note(repo: &Repo, open: &RunState) -> Option<String> {
        let dir = state::run_dir(&repo.common_dir, &open.run);
        let last = ["log.jsonl", "state.json"]
            .iter()
            .filter_map(|file| {
                std::fs::metadata(dir.join(file))
                    .and_then(|m| m.modified())
                    .ok()
            })
            .max()?;
        let idle = adlc_base::clock::system_now().duration_since(last).ok()?;
        let hours = idle.as_secs() / 3600;
        if hours < IDLE_HOURS {
            return None;
        }
        let age = if hours >= 48 {
            format!("{} days", hours / 24)
        } else {
            format!("{hours} hours")
        };
        let step = state::step_id(&dir, open.open).unwrap_or_else(|| "unknown".into());
        Some(format!(
            "Run {} has had no activity for {age}. Its open step is `{step}`. The owner can stop it with the `confirm` action, kind `stop`.",
            open.run
        ))
    }

    /// Hands `request` off to its own worktree from origin's default branch. It never starts
    /// here: a failed hand-off refuses `run-open` and names why. After a failed OpenChamber
    /// move, `new_session` makes the agent open a new session in the worktree instead.
    pub(super) fn hand_off_open_run(
        repo: &Repo,
        open: &RunState,
        target: &SeparateWork,
        host: worktree::Host,
        request: &str,
        new_session: bool,
    ) -> Result<Value, Refusal> {
        let branch = repo.branch.as_deref().unwrap_or_default();
        let why = match worktree::hand_off_default_branch(
            host,
            repo,
            &target.default,
            target.mode,
            worktree::now_secs(),
        ) {
            decision @ worktree::Decision::Move(_) => {
                return Ok(Self::with_idle_note(
                    repo,
                    open,
                    Self::decision_reply(decision, request),
                ));
            }
            worktree::Decision::HandOff(hand_off) => {
                let text = new_session.then(|| worktree::new_session_text(&hand_off, request));
                let mut reply =
                    Self::decision_reply(worktree::Decision::HandOff(hand_off), request);
                if let Some(text) = text {
                    reply["text"] = json!(text);
                }
                return Ok(Self::with_idle_note(repo, open, reply));
            }
            worktree::Decision::Here(_, Some(why)) => why,
            _ => "the worktree mode does not hand off".into(),
        };
        let idle = Self::idle_note(repo, open)
            .map(|note| format!(" {note}"))
            .unwrap_or_default();
        Err(Refusal::new(
            "run-open",
            format!(
                "Branch `{branch}` already has an open run, {}.{idle} adlc-next could not prepare a separate worktree for this request ({why}), so it did not start here.",
                open.run
            ),
            "Fix the cause named above, then call start again.",
        ))
    }

    /// Adds the files of the hand-off to `reply`: the `attachments` field, and a note for the
    /// agent before the hand-off text.
    fn with_files(reply: &mut Value, files: &crate::handoff_files::HandOffFiles) {
        if reply["ok"] != true {
            return;
        }
        reply["attachments"] = files.to_json();
        if let Some(text) = reply["text"].as_str() {
            // The idle note stays first.
            let text = match text.split_once("\n\n") {
                Some((idle, rest)) if idle.starts_with("Tell the owner first: ") => {
                    format!("{idle}\n\n{}\n\n{rest}", files.note())
                }
                _ => format!("{}\n\n{text}", files.note()),
            };
            reply["text"] = json!(text);
        }
    }

    /// Puts the idle note of `open` first in a hand-off reply, so the owner hears about the old
    /// run that the new request leaves alone.
    fn with_idle_note(repo: &Repo, open: &RunState, mut reply: Value) -> Value {
        if let Some(note) = Self::idle_note(repo, open) {
            if let Some(text) = reply["text"].as_str() {
                reply["text"] = json!(format!("Tell the owner first: {note}\n\n{text}"));
            }
            reply["idleRun"] = json!(note);
        }
        reply
    }

    /// The `command` reply for a separate request on a branch with an open run, or `None` for
    /// the usual routing. An error names its cause; it never falls through to a start here.
    pub(super) fn open_run_command_reply(
        &self,
        repo: &Repo,
        session: &str,
        request: &str,
        announce: &mut dyn FnMut(ReplyBudget),
    ) -> Option<Value> {
        let branch = repo.branch.as_deref()?;
        let open = state::find_run(&repo.common_dir, branch)
            .filter(|run| run.status == RunStatus::Open)?;
        // A quick check first, so a request that stays here takes no lock.
        self.separate_work_target(repo, &open, request)?;
        let (open, target) = match self.claim_separate_work(repo, &open.run, session, request) {
            Ok(Some(claimed)) => claimed,
            Ok(None) => return None,
            Err(refusal) => return Some(refusal.to_json()),
        };
        announce(ReplyBudget::Work(
            crate::named_issue::TIMEOUT + worktree::FETCH_LIMIT + Duration::from_secs(10),
        ));
        if let Err(refusal) = crate::named_issue::check_repository(&repo.top, request) {
            return Some(refusal.to_json());
        }
        let host = worktree::Host::detect();
        let files =
            crate::handoff_files::carry(&repo.top, &[request], &crate::handoff_files::new_id());
        let request = files.request(request);
        Some(
            Self::hand_off_open_run(repo, &open, &target, host, &request, false)
                .map(|mut reply| {
                    Self::with_files(&mut reply, &files);
                    reply
                })
                .unwrap_or_else(|refusal| {
                    files.discard();
                    refusal.to_json()
                }),
        )
    }

    /// Under the run's policy lock: checks the run again, then records the block that a
    /// different request from outside the run gets (contract §8, "Guarded sessions").
    fn claim_separate_work(
        &self,
        repo: &Repo,
        run: &str,
        session: &str,
        request: &str,
    ) -> Result<Option<(RunState, SeparateWork)>, Refusal> {
        let dir = state::run_dir(&repo.common_dir, run);
        let _policy_lock = crate::adoption::lock(&dir)?;
        let open = state::load(&repo.common_dir, run)?;
        if open.status != RunStatus::Open {
            return Ok(None);
        }
        self.table.check_binding(&dir)?;
        // `start` records the block for an unreadable chain and names the cause.
        if crate::adoption::related(&repo.common_dir, &open, session).unwrap_or(true) {
            return Ok(None);
        }
        let target = match self.separate_work_target(repo, &open, request) {
            Some(target) => target,
            None => return Ok(None),
        };
        crate::eval::check_process(self.eval.as_ref(), repo, &open)?;
        let mut policy = crate::adoption::Policy::load(&dir)?;
        policy.record(&open, session)?;
        policy.save(&dir)?;
        Ok(Some((open, target)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_replaced_start_lock_is_opened_again_not_refused() {
        let dir = crate::testutil::temp_dir("start-lock-replaced");
        let path = dir.join("start.lock");
        let first = open_start_lock(&path).unwrap();
        // Another start finishes and a third start makes a new lock file.
        std::fs::remove_file(&path).unwrap();
        let second = open_start_lock(&path).unwrap();
        let error = verify_start_lock(&first, &path).unwrap_err();
        assert!(start_lock_gone(&error), "{error}");
        assert!(verify_start_lock(&second, &path).is_ok());
        std::fs::remove_file(&path).unwrap();
        let error = verify_start_lock(&second, &path).unwrap_err();
        assert!(start_lock_gone(&error), "{error}");
        // A lock that is not a regular file is still an error.
        std::fs::create_dir(&path).unwrap();
        let error = open_start_lock(&path).unwrap_err();
        assert!(!start_lock_gone(&error), "{error}");
    }

    #[test]
    fn failed_start_ref_notes_only_name_created_refs_once() {
        let refs = |names: &[&str]| -> Vec<(String, String)> {
            names
                .iter()
                .map(|name| (name.to_string(), "oid".into()))
                .collect()
        };
        let before = refs(&["refs/adlc/cert/T-one"]);
        let seen = refs(&[
            "refs/adlc/cert/T-one",
            "refs/adlc/reviewed/T-one",
            "refs/adlc/evidence/shard/T-one",
        ]);
        let created = created_start_refs(&before, &seen);
        let remaining = refs(&["refs/adlc/cert/T-one", "refs/adlc/reviewed/T-one"]);
        let both = failed_start_refs_note(&created, Some(Ok(&remaining)), true);
        assert!(!both.contains("refs/adlc/cert/T-one"), "{both}");
        assert_eq!(
            both.matches("refs/adlc/reviewed/T-one").count(),
            1,
            "{both}"
        );
        assert_eq!(
            both.matches("refs/adlc/evidence/shard/T-one").count(),
            1,
            "{both}"
        );
        assert!(both.contains("may still hold"), "{both}");
        assert!(
            both.contains("refs/adlc/reviewed/T-one (still local)"),
            "{both}"
        );
        let local = failed_start_refs_note(&created, Some(Ok(&remaining)), false);
        assert!(local.contains("refs/adlc/reviewed/T-one"), "{local}");
        assert!(!local.contains("refs/adlc/evidence/shard/T-one"), "{local}");
        let empty = created_start_refs(&seen, &seen);
        assert!(failed_start_refs_note(&empty, None, true).is_empty());
        let unknown = failed_start_refs_note(&created, Some(Err(())), true);
        assert!(unknown.contains("Could not verify"), "{unknown}");
        assert!(!unknown.contains("still local"), "{unknown}");
    }
}
