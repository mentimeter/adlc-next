//! The request dispatch: one request in, one reply out, by op.

use super::{
    Adoption, Engine, HANDOVER_PREFIX, HOST_REPLY_LIMIT, OPS, ReplyBudget, SIGNED_APPROVAL_CLOSED,
    adapter, announce_publication, bad_request, check_pending_ancestor, check_start_git_deadline,
    holds_explicit_run, lock_start, log_refused_before_save, log_refused_reply, log_relay_approval,
    no_approve_action, notifier, now_millis, pending_retroactive_conflict, record_dispatch,
    serve_native_refusal, stale_retroactive_choice, state_io, unrelated_retroactive,
};
use crate::git;
use crate::refusal::Refusal;
use crate::state::{self, RunStatus, WaitingFor};
use crate::timing;
use serde_json::{Map, Value, json};
use std::time::Duration;

/// Keep the first cause, not later owner-choice instructions, in signed evidence.
pub(super) fn mutation_blocker_reason(report: &str) -> Option<String> {
    let candidate = report
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("```"))?;
    let candidate = candidate
        .split_once(". ")
        .map_or(candidate, |(first, _)| first);
    let lower = candidate.to_ascii_lowercase();
    if lower.starts_with("reply ")
        || lower.starts_with("decide:")
        || lower.starts_with("retry ")
        || lower.starts_with("stop ")
        || lower.starts_with("please retry")
        || lower.starts_with("please stop")
        || lower.contains("`retry`")
        || lower.contains("`stop`")
        || (lower.contains("retry") && lower.contains("stop"))
        || lower.contains("reply with one choice")
    {
        return None;
    }
    let reason: String = candidate
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(400)
        .collect();
    let reason = adlc_review::scrub::evidence_text(reason.trim());
    (!reason.trim().is_empty()).then_some(reason)
}

/// The details of a question, from a folded owner note or an older five-part wrapper.
fn legacy_text(question: &state::Question) -> &str {
    const SUMMARY: &str = "<summary>Details</summary>\n\n";
    const END: &str = "\n\n</details>";
    if let Some(start) = question.text.find(SUMMARY) {
        let rest = &question.text[start + SUMMARY.len()..];
        return rest.strip_suffix(END).unwrap_or(rest);
    }
    question
        .text
        .split_once("\nDetails:\n")
        .map_or(question.text.as_str(), |(_, details)| details)
}

/// The cause in an old handover, without its instructions to the owner.
pub(super) fn saved_mutation_reason(question: &state::Question) -> Option<String> {
    let text = legacy_text(question);
    let intro = text.lines().next()?.trim();
    let candidate = if question.owner_required {
        let prefix = "The agent cannot finish step `mutation` without a decision or action. Its report is below.\n\n";
        let report = text.strip_prefix(prefix)?;
        let report = report
            .rsplit_once("\n\nReply with one choice:")
            .map_or(report, |(report, _)| report);
        report
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty() && !line.starts_with("```"))?
    } else if let Some((_, cause)) = intro.split_once(": ") {
        cause
    } else {
        text.lines().skip(1).map(str::trim).find_map(|line| {
            let line = line.strip_prefix("- ").unwrap_or(line).trim();
            (!line.is_empty()
                && !line.starts_with("```")
                && !line.starts_with("Reply with")
                && !line.starts_with("`retry`")
                && !line.starts_with("`stop`")
                && !matches!(line, "Problem:" | "Output:"))
            .then_some(line)
        })?
    };
    mutation_blocker_reason(candidate)
}

/// The old runaway question identifies a paused check without recording an owner answer.
pub(super) fn saved_runaway_reason(question: &state::Question) -> Option<String> {
    let text = legacy_text(question);
    if question.id != "handover-mutation"
        || question.owner_required
        || question.options != ["retry", "continue"]
        || !text.contains("Mutation paused")
    {
        return None;
    }
    text.lines()
        .find_map(|line| {
            [
                "Mutation paused before running",
                "Mutation paused after about",
            ]
            .iter()
            .find_map(|prefix| {
                line.find(prefix)
                    .and_then(|at| mutation_blocker_reason(&line[at..]))
            })
        })
        .or_else(|| Some("Mutation paused before completion.".into()))
}

/// Only recognized mutation blockers are released. Source, evidence, dirty and ignore-file
/// handovers remain owner decisions, including older handovers without enough provenance.
pub(super) fn saved_mutation_blocker(st: &state::RunState, question: &state::Question) -> bool {
    if question.id != "handover-mutation"
        || question.options != ["retry", "stop"]
        || saved_mutation_reason(question).is_none()
        || st
            .planning_dirty
            .as_ref()
            .is_some_and(|dirty| dirty.step == "mutation")
        || st.counted_refusal.as_ref().is_some_and(|failure| {
            failure.step == "mutation"
                && (failure.next.ends_with(crate::statements::OUT_OF_SCOPE_NEXT)
                    || failure.facts.as_ref().is_some_and(|facts| {
                        facts.owner_fix.is_some()
                            || matches!(
                                facts.cause.as_deref(),
                                Some("code-changed" | "tests-changed" | "evidence")
                            )
                    }))
        })
    {
        return false;
    }
    let text = legacy_text(question);
    if question.owner_required {
        return text.starts_with(
            "The agent cannot finish step `mutation` without a decision or action. Its report is below.\n\n",
        );
    }
    let Some(intro) = text.lines().next() else {
        return false;
    };
    if !intro.starts_with("The agent could not finish step `mutation` after ") {
        return false;
    }
    [
        ": the test command fails without mutants.",
        ": mutants were still pending when the step time limit ran out.",
        ": the step time limit ran out before the checks finished.",
        ": the test command failed.",
        ": a static check failed.",
        ": the lint failed.",
    ]
    .iter()
    .any(|ending| intro.ends_with(ending))
        || (intro.ends_with(" tries.")
            && (text.contains("Surviving mutants") || text.contains("mutation.json needs schema")))
}

#[cfg(test)]
thread_local! {
    static BEFORE_VIEW_LOCK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
    static BEFORE_VIEW_PRELOCK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
    static AFTER_STATUS_SNAPSHOT_BUSY: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
    static BEFORE_WAIT_WRITER_READ: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(super) fn before_view_lock(f: impl FnOnce() + 'static) {
    BEFORE_VIEW_LOCK.with(|slot| *slot.borrow_mut() = Some(Box::new(f)));
}

#[cfg(test)]
pub(super) fn before_view_prelock(f: impl FnOnce() + 'static) {
    BEFORE_VIEW_PRELOCK.with(|slot| *slot.borrow_mut() = Some(Box::new(f)));
}

#[cfg(test)]
pub(super) fn after_status_snapshot_busy(f: impl FnOnce() + 'static) {
    AFTER_STATUS_SNAPSHOT_BUSY.with(|slot| *slot.borrow_mut() = Some(Box::new(f)));
}

#[cfg(test)]
pub(super) fn before_wait_writer_read(f: impl FnOnce() + 'static) {
    BEFORE_WAIT_WRITER_READ.with(|slot| *slot.borrow_mut() = Some(Box::new(f)));
}

#[cfg(test)]
fn run_before_wait_writer_read() {
    BEFORE_WAIT_WRITER_READ.with(|slot| {
        if let Some(f) = slot.borrow_mut().take() {
            f();
        }
    });
}

fn check_adoption(
    dir: &std::path::Path,
    repo: &git::Repo,
    st: &state::RunState,
    session: &str,
) -> Result<(), Refusal> {
    let policy = crate::adoption::Policy::load(dir)?;
    if !policy.blocks_session(&repo.common_dir, st, session)? {
        return Ok(());
    }
    if st.status != RunStatus::Open {
        return Err(Refusal::new(
            "run-closed",
            format!("Run {} is no longer open.", st.run),
            "Call start again for the new work.",
        ));
    }
    let next = if st.eval {
        "Continue in the eval run's holder session, or stop the eval and start it again."
            .to_string()
    } else {
        format!(
            "Ask the owner whether to resume {}. Request confirm in the session whose start was refused, with kind `resume-run`, params containing that run id, and a reason. A child session must relay the page to an eligible ancestor.",
            st.run
        )
    };
    Err(Refusal::new(
        "resume-confirmation-required",
        format!(
            "A session in this session tree tried to start different work while run {} was open.",
            st.run
        ),
        next,
    ))
}

const INTERRUPTED_INSTRUCTION: &str = "A previous done was interrupted. Its result is uncertain and may already be recorded. Check the current step with status, then call done again when appropriate.";

fn interrupted_check(marker: &Value) -> Value {
    let mut check = json!({
        "step": marker["step"],
        "since": marker["startedAt"],
        "pid": marker["pid"],
        "instruction": INTERRUPTED_INSTRUCTION,
    });
    if let Some(position) = marker.get("stepIndex").and_then(Value::as_u64) {
        check["stepIndex"] = json!(position);
    }
    check
}

/// Bind a read-only lock probe to a regular file, never a planted final-component link.
fn verify_snapshot_lock(file: &std::fs::File, path: &std::path::Path) -> std::io::Result<()> {
    let opened = file.metadata()?;
    let current = std::fs::symlink_metadata(path)?;
    if !opened.is_file() || !current.file_type().is_file() {
        return Err(std::io::Error::other("The run lock is not a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (opened.dev(), opened.ino()) != (current.dev(), current.ino()) {
            return Err(std::io::Error::other(
                "The run lock changed during the snapshot",
            ));
        }
    }
    Ok(())
}

fn wait_reply(
    run: Option<&str>,
    check: Option<Value>,
    mutant: Option<&str>,
    unavailable: Option<&str>,
) -> Value {
    let mut instruction = String::from(
        "A run operation may be queued or running. If a done call has not returned, wait for its reply. Do not start another done or dispatch work. Do not edit, commit, stash, revert or push changes until the operation returns. If its reply has already arrived, call next again.",
    );
    if check.is_none()
        && let Some(unavailable) = unavailable
    {
        instruction.push_str(unavailable);
    }
    if let Some(file) = mutant {
        instruction.push_str(&format!(
            " A mutation journal names `{file}`. Leave it untouched and wait for done; it may restore the file."
        ));
    }
    if let Some(check) = &check
        && crate::worktree::Host::detect() == crate::worktree::Host::OpenChamber
    {
        instruction.push_str(&crate::done_running::openchamber_wait(check));
    }
    let mut reply = json!({"ok":true,"instruction":instruction});
    if let Some(run) = run {
        reply["run"] = json!(run);
    }
    if let Some(check) = check {
        reply["step"] = check["step"].clone();
        reply["runningCheck"] = check;
    }
    reply
}

impl Engine {
    fn status_wait(
        &self,
        repo: &git::Repo,
        st: &state::RunState,
        session: &str,
    ) -> Result<Value, Refusal> {
        #[cfg(test)]
        run_before_wait_writer_read();
        let st = state::load_snapshot(&repo.common_dir, &st.run)?;
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let mut reply = self.status_snapshot(&st, repo, true);
        if let Some(check) = crate::done_running::lock_busy(&dir)
            .then(|| crate::done_running::running_check(&dir, now_millis()))
            .flatten()
        {
            if let Some(step) = check["step"].as_str() {
                let mutants = check["mutants"]["completed"]
                    .as_u64()
                    .zip(check["mutants"]["total"].as_u64());
                let command = &check["command"];
                let targets = command["progress"]["finished"]
                    .as_u64()
                    .zip(command["progress"]["started"].as_u64());
                let label = crate::session_title::check_label(step, mutants, targets);
                self.add_checking_title(&mut reply, &st, repo, session, &label);
            }
            reply["instruction"] = json!(
                "A done call is running. Wait for its reply. Do not start another done or edit, commit, stash, revert or push changes while it runs."
            );
            if let Some(file) = crate::done_running::applied_mutant(&dir) {
                reply["liveMutant"] = json!({
                    "file": file,
                    "instruction": "A mutation journal names this file. Leave it untouched; do not edit, commit, stash, revert or push it. Wait for the running done to return.",
                });
            }
            reply["runningCheck"] = check;
        } else {
            reply["instruction"] = json!(format!(
                "A run operation may be holding the lock, but the check state is uncertain.{} Wait for any outstanding reply, then call status again.",
                crate::done_running::unavailable_hint(&dir)
            ));
            if let Some(file) = crate::done_running::applied_mutant(&dir) {
                reply["uncertainMutant"] = json!({
                    "file": file,
                    "instruction": "A mutation journal names this file. Leave it untouched; do not edit, commit, stash, revert or push it. Wait for the operation to finish, then check status.",
                });
            }
        }
        Ok(reply)
    }

    /// An adapter snapshot never writes, even if the run becomes free during this call.
    fn adapter_status_snapshot(
        &self,
        repo: &git::Repo,
        st: &state::RunState,
        session: &str,
    ) -> Result<Value, Refusal> {
        let st = state::load_snapshot(&repo.common_dir, &st.run)?;
        let dir = state::run_dir(&repo.common_dir, &st.run);
        crate::eval::check_run(self.eval.as_ref(), repo, &st)?;
        check_adoption(&dir, repo, &st, session)?;
        // Opening read-only does not create the lock file. Keep the shared lock until after
        // reading the marker, so an interrupted marker cannot be confused with a live one.
        let lock_path = dir.join("state.lock");
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Permit read/write sharing, but prevent replacement while this handle is open.
            options.share_mode(0x0000_0001 | 0x0000_0002);
        }
        let file = options
            .open(&lock_path)
            .map_err(|error| state_io(&dir, &error))?;
        verify_snapshot_lock(&file, &lock_path).map_err(|error| state_io(&dir, &error))?;
        match file.try_lock_shared() {
            Ok(()) => self.adapter_status_locked(repo, &st, session, file),
            Err(std::fs::TryLockError::WouldBlock) => {
                #[cfg(test)]
                AFTER_STATUS_SNAPSHOT_BUSY.with(|slot| {
                    if let Some(f) = slot.borrow_mut().take() {
                        f();
                    }
                });
                // The holder may have ended already. Try once more without waiting so an
                // interrupted marker can be read safely, but never switch to a mutating path.
                match file.try_lock_shared() {
                    Ok(()) => self.adapter_status_locked(repo, &st, session, file),
                    Err(std::fs::TryLockError::WouldBlock) => self.status_wait(repo, &st, session),
                    Err(std::fs::TryLockError::Error(error)) => Err(state_io(&dir, &error)),
                }
            }
            Err(std::fs::TryLockError::Error(error)) => Err(state_io(&dir, &error)),
        }
    }

    /// `file` holds the shared run lock for this read-only snapshot.
    fn adapter_status_locked(
        &self,
        repo: &git::Repo,
        st: &state::RunState,
        session: &str,
        file: std::fs::File,
    ) -> Result<Value, Refusal> {
        use std::io::Read;
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let lock_path = dir.join("state.lock");
        let _lock = crate::file_lock::Held::new(file);
        verify_snapshot_lock(_lock.file(), &lock_path).map_err(|error| state_io(&dir, &error))?;
        let mut mark = Vec::with_capacity(10);
        _lock
            .file()
            .take(10)
            .read_to_end(&mut mark)
            .map_err(|error| state_io(&dir, &error))?;
        if mark == b"archiving\n" {
            return Err(Refusal::new(
                "run-busy",
                "The run is being archived.",
                "Wait for the archive to finish, then call status again.",
            ));
        }
        let st = state::load_snapshot(&repo.common_dir, &st.run)?;
        crate::eval::check_run(self.eval.as_ref(), repo, &st)?;
        check_adoption(&dir, repo, &st, session)?;
        let mut reply = self.status_snapshot(&st, repo, true);
        if let Some(leftover) = crate::mutant_leftover::status(repo, &st, &dir) {
            reply["mutantLeftover"] = leftover;
        }
        if let Some(marker) =
            crate::done_running::interrupted(&dir).map_err(|error| state_io(&dir, &error))?
        {
            reply["interruptedCheck"] = interrupted_check(&marker);
        }
        verify_snapshot_lock(_lock.file(), &lock_path).map_err(|error| state_io(&dir, &error))?;
        self.add_session_title(&mut reply, &st, repo, session, None);
        Ok(reply)
    }

    fn view_wait(
        &self,
        op: &str,
        repo: &git::Repo,
        st: &state::RunState,
        session: &str,
    ) -> Result<Value, Refusal> {
        if op == "status" {
            self.status_wait(repo, st, session)
        } else {
            self.next_wait(repo, st, session)
        }
    }

    fn next_wait(
        &self,
        repo: &git::Repo,
        st: &state::RunState,
        session: &str,
    ) -> Result<Value, Refusal> {
        #[cfg(test)]
        run_before_wait_writer_read();
        let st = state::load_snapshot(&repo.common_dir, &st.run)?;
        let dir = state::run_dir(&repo.common_dir, &st.run);
        crate::eval::check_run(self.eval.as_ref(), repo, &st)?;
        check_adoption(&dir, repo, &st, session)?;
        let mutant = crate::done_running::applied_mutant(&dir);
        // Probe after the state and policy reads, not before them: an earlier live check may
        // have ended and another operation may now hold the run lock.
        let check = crate::done_running::lock_busy(&dir)
            .then(|| crate::done_running::running_check(&dir, now_millis()))
            .flatten();
        Ok(wait_reply(
            Some(&st.run),
            check,
            mutant.as_deref(),
            Some(crate::done_running::unavailable_hint(&dir)),
        ))
    }

    pub(super) fn dispatch(
        &self,
        req: &Value,
        announce: &mut dyn FnMut(ReplyBudget),
        phased: bool,
        progress: bool,
    ) -> Result<Value, Refusal> {
        let Some(obj) = req.as_object() else {
            return Err(bad_request(
                "A request must be a JSON object.",
                "Send an object like {\"id\": \"1\", \"session\": \"s\", \"op\": \"next\"}.",
            ));
        };
        let session = match obj.get("session").and_then(Value::as_str) {
            Some(s) if !s.trim().is_empty() => s.to_string(),
            _ => {
                return Err(bad_request(
                    "The request has no `session`.",
                    "Add a `session` field with the harness session id, then repeat the request.",
                ));
            }
        };
        let op = match obj.get("op").and_then(Value::as_str) {
            Some(op) => op,
            None => {
                return Err(bad_request(
                    "The request has no `op`.",
                    format!(
                        "Add an `op` field: one of {}, {}.",
                        OPS.join(", "),
                        adapter::ADAPTER_OPS.join(", ")
                    ),
                ));
            }
        };
        // The harness replies of the packet-only roles that settle after `done` (contract §7.2,
        // "The model approver", and §7.5). Read before any state changes, so a bad shape
        // refuses with nothing to undo.
        let done_replies = (op == "done")
            .then(|| crate::signals::harness_judge::replies_from(obj))
            .transpose()?;
        if let Some(reply) = self.adapter_handle(op, obj, &session, announce) {
            return reply;
        }
        // Only ADLC's own routes record an answer's `source`, such as `prompt` for the
        // native question hook. The one exception is `proxy` (contract §12, "Proxy answers"),
        // which ADLC checks against the run's trusted base before it records anything.
        if crate::proxy_answer::request(op, obj)?.is_some()
            && obj
                .get("question")
                .and_then(Value::as_str)
                .is_some_and(|id| {
                    id.starts_with(crate::worktree::choice::PREFIX)
                        || id.starts_with(crate::start_goal::PREFIX)
                        || id.starts_with("retroactive-choice-")
                })
        {
            return Err(crate::proxy_answer::not_allowed(
                "choose where or whether a run starts",
            ));
        }
        // The chat stop is an op only for Claude Code's `adlc_next` tool. Every other route
        // stops a run as before (contract §8, "Stop in the chat under Claude Code").
        let chat_stop = op == crate::chat_approval::STOP_OP && self.claude_mcp;
        // A leader answer is an op only for the harness tools: the OpenCode tool through
        // serve and Claude Code's `adlc_next` tool (contract §12, "Leader answers").
        let leader_answer = op == crate::leader_answer::OP
            && (self.serve || self.claude_mcp)
            && self.eval.is_none();
        // The leader opt-in through the native prompt is an op only for Claude Code's
        // `adlc_next` tool, which has no confirmation page (contract §12, "Leader answers").
        let leader_opt_in =
            op == crate::leader_answer::OPT_IN_OP && self.claude_mcp && self.eval.is_none();
        let snapshot_only = matches!(op, "next-snapshot" | "status-snapshot");
        if !OPS.contains(&op) && !chat_stop && !snapshot_only && !leader_answer && !leader_opt_in {
            return Err(Refusal::new(
                "unknown-op",
                format!("`{op}` is not an op."),
                format!(
                    "Use one of: {}, {}.",
                    OPS.join(", "),
                    adapter::ADAPTER_OPS.join(", ")
                ),
            ));
        }
        if phased {
            announce(ReplyBudget::Staged(Duration::from_secs(20), "git"));
        } else if op == "approve" {
            // Team review and a signing key can both need time to respond.
            announce(ReplyBudget::Work(HOST_REPLY_LIMIT));
        } else if op == "confirm"
            && matches!(
                obj.get("kind").and_then(Value::as_str),
                Some(crate::adlc_update::KIND | crate::reopen_page::KIND)
            )
        {
            // The page names a release checksum or a commit, read through gh, or the
            // pull request feedback of a feedback round, read from GitHub.
            announce(ReplyBudget::Work(Duration::from_secs(120)));
        }
        if op == "tool-before" && self.eval.is_none() && git::outside_any_checkout(&self.cwd) {
            // No checkout holds a run, so the guard has nothing to protect. The adapters'
            // outage rule lets the same calls pass (contract section 8).
            return Ok(json!({"ok": true, "decision": "allow"}));
        }
        let repo = git::discover(&self.cwd)?;
        let _owner_dir = crate::owner_message::set_common_dir(&repo.common_dir);
        Self::note_leader(&repo, obj, &session, op == "tool-before")?;
        check_start_git_deadline(phased)?;
        // The adapter uses a distinct op while its done is queued or running. An older core
        // refuses the unknown op instead of accidentally dispatching work during that window.
        if snapshot_only {
            adapter::parse_harness(obj.get("harness"))?;
            if !holds_explicit_run(&repo, &session, obj) {
                state::with_nonblocking_run_locks(|| {
                    check_pending_ancestor(&repo, &session, false)
                })?;
            }
            return match self.locate(&repo, obj) {
                Ok(st) if op == "status-snapshot" => {
                    self.adapter_status_snapshot(&repo, &st, &session)
                }
                Ok(st) => self.next_wait(&repo, &st, &session),
                Err(refusal) if op == "next-snapshot" && refusal.code == "no-run" => {
                    Ok(wait_reply(None, None, None, None))
                }
                Err(refusal) => Err(refusal),
            };
        }
        // The question of where a request runs comes before any run exists.
        if op == "answer"
            && obj
                .get("question")
                .and_then(Value::as_str)
                .is_some_and(|id| id.starts_with(crate::worktree::choice::PREFIX))
        {
            // A pull request answer can re-read GitHub and fetch its branch.
            announce(ReplyBudget::Work(
                crate::named_issue::TIMEOUT
                    + crate::worktree::FETCH_LIMIT
                    + Duration::from_secs(10),
            ));
            return self.worktree_answer(&repo, &session, obj);
        }
        if op == "start" && crate::worktree::choice::pending(&repo, &session) {
            return Err(crate::worktree::choice::pending_refusal());
        }
        // The question of what a new run should change also comes before any run exists. The
        // owner's words become the request of an ordinary start, with every check of a start.
        if op == "answer"
            && obj
                .get("question")
                .and_then(Value::as_str)
                .is_some_and(|id| id.starts_with(crate::start_goal::PREFIX))
        {
            let (answer, mut start) = crate::start_goal::take(&repo, &session, obj)?;
            return match answer {
                crate::start_goal::Answer::Stop => Ok(json!({
                    "ok": true,
                    "text": "No run started. Tell the owner that in one line. Do not call start until the owner asks for a run.",
                })),
                crate::start_goal::Answer::Goal(words) => {
                    start.insert("op".into(), json!("start"));
                    start.insert("session".into(), json!(session));
                    start.insert("request".into(), json!(words));
                    self.dispatch(&Value::Object(start), announce, phased, progress)
                }
            };
        }
        if op == "next"
            && let Some(reply) = crate::worktree::choice::peek(&repo, &session)
        {
            return Ok(reply);
        }
        if op == "next"
            && let Some(reply) = crate::start_goal::peek(&repo, &session)
        {
            return Ok(reply);
        }
        let explicit_holder = op != "start"
            && !obj
                .get("question")
                .and_then(Value::as_str)
                .is_some_and(|id| id.starts_with("retroactive-choice-"))
            && holds_explicit_run(&repo, &session, obj);
        if !explicit_holder
            && matches!(
                op,
                "start" | "next" | "done" | "answer" | "approve" | "status" | "why"
            )
        {
            if matches!(op, "status" | "next") {
                state::with_nonblocking_run_locks(|| {
                    check_pending_ancestor(&repo, &session, false)
                })?;
            } else {
                check_pending_ancestor(&repo, &session, op == "start")?;
            }
        }
        let (_start_lock, waited_for_start) = if op == "start"
            || (op == "answer"
                && obj
                    .get("question")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.starts_with("retroactive-choice-")))
        {
            lock_start(&repo, announce, phased)?
        } else {
            (None, false)
        };
        if waited_for_start {
            check_pending_ancestor(&repo, &session, op == "start")?;
        }
        let harness = if op == "next" {
            adapter::parse_harness(obj.get("harness"))?
        } else {
            None
        };
        if op == "start" {
            if waited_for_start && !phased {
                return self.start(
                    &repo,
                    obj,
                    &session,
                    &mut |budget| {
                        if !matches!(budget, ReplyBudget::Work(_)) {
                            announce(budget);
                        }
                    },
                    false,
                    None,
                );
            }
            return self.start(&repo, obj, &session, announce, phased, None);
        }
        if op == "tool-before" {
            return self.tool_before(&repo, obj, &session);
        }
        if leader_answer {
            return crate::leader_answer::handle(&repo, obj, &session, self.claude_mcp);
        }
        if leader_opt_in {
            return crate::leader_answer::native_opt_in(&repo, obj, &session);
        }
        if op == "confirm" {
            if self.eval.is_some() {
                return Err(if obj.get("kind").and_then(Value::as_str) == Some("stop") {
                    crate::approve::eval_stop_refusal()
                } else {
                    crate::approve::eval_refusal()
                });
            }
            match obj.get("parentSession") {
                None | Some(Value::Null) => {}
                Some(Value::String(parent)) if !parent.trim().is_empty() && parent != &session => {
                    let existing =
                        state::parent_checked(&repo.common_dir, &session).map_err(|error| {
                            state_io(&state::sessions_dir(&repo.common_dir), &error)
                        })?;
                    if existing.as_deref() != Some(parent.as_str()) {
                        return Err(bad_request(
                            "The parent is not recorded for this session.",
                            "Use the harness's recorded session ancestry, then call confirm with the appropriate kind: stop, archive, skip-team-review, setting or resume-run.",
                        ));
                    }
                }
                Some(_) => {
                    return Err(bad_request(
                        "`parentSession` must name a different session.",
                        "Pass the session that started this one, or omit it.",
                    ));
                }
            }
            return if obj.contains_key("promptRefused") {
                crate::confirm::prompt_refused(&repo, obj, &session)
            } else if obj.contains_key("reply") {
                crate::confirm::relay(&repo, obj, &session, self.serve)
            } else {
                crate::confirm::request(&repo, obj, &session)
            };
        }
        if !explicit_holder
            && matches!(
                op,
                "next" | "done" | "answer" | "approve" | "status" | "why"
            )
            && if matches!(op, "status" | "next") {
                state::with_nonblocking_run_locks(|| {
                    crate::retroactive::pending::exists(&repo, &session)
                })?
            } else {
                crate::retroactive::pending::exists(&repo, &session)?
            }
        {
            if repo.branch.as_deref().is_some_and(|branch| {
                state::find_run(&repo.common_dir, branch)
                    .is_some_and(|run| run.status == RunStatus::Open)
            }) {
                return Err(pending_retroactive_conflict());
            }
            if op == "next"
                && let Some(reply) = state::with_nonblocking_run_locks(|| {
                    crate::retroactive::pending::peek(&repo, &session)
                })?
            {
                return Ok(reply);
            }
            if op != "answer"
                || !obj
                    .get("question")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.starts_with("retroactive-choice-"))
            {
                return Err(Refusal::new(
                    "retroactive-choice-pending",
                    "This session has a pending question about unchecked commits.",
                    "Call next and answer that question before resuming a run.",
                ));
            }
        }
        if op == "answer"
            && obj
                .get("question")
                .and_then(Value::as_str)
                .is_some_and(|id| id.starts_with("retroactive-choice-"))
        {
            if repo.branch.as_deref().is_some_and(|branch| {
                state::find_run(&repo.common_dir, branch)
                    .is_some_and(|run| run.status == RunStatus::Open)
            }) {
                return Err(pending_retroactive_conflict());
            }
            if self.table.signal_driven() {
                crate::statements::require_clean_with_baseline(
                    &repo,
                    "start",
                    (
                        crate::retroactive::entry::DIRTY_NEXT,
                        crate::retroactive::entry::DIRTY_HIDDEN_NEXT,
                    ),
                )?;
            }
            use crate::retroactive::pending::PendingAnswer;
            if let Some(answer) = crate::retroactive::pending::take(&repo, &session, obj)? {
                let question_id = obj["question"].as_str().unwrap();
                return match answer {
                    PendingAnswer::Existing {
                        start,
                        work,
                        branch,
                    } => {
                        if repo.branch.as_deref() != Some(&branch) {
                            return Err(stale_retroactive_choice());
                        }
                        let result =
                            if !phased && obj.get("replyBudget") == Some(&Value::Bool(true)) {
                                // Older adapters cannot accept publication frames on answer.
                                // One unmarked frame covers the resumed start and publication.
                                if !waited_for_start {
                                    announce(ReplyBudget::Work(
                                        HOST_REPLY_LIMIT
                                            + crate::signals::START_JUDGE_LIMIT
                                            + crate::named_issue::TIMEOUT
                                            + super::start::RETRO_CONTEXT_HOST_LIMIT
                                            + Duration::from_secs(20),
                                    ));
                                }
                                self.start(&repo, &start, &session, &mut |_| {}, false, Some(&work))
                            } else {
                                self.start(&repo, &start, &session, announce, phased, Some(&work))
                            };
                        if let Ok(reply) = &result
                            && let Err(error) =
                                crate::retroactive::pending::finish(&repo, &session, question_id)
                        {
                            return Err(Refusal::new(
                                "retroactive-pending-io",
                                format!(
                                    "Run {} started, but the pending question could not be cleared: {}",
                                    reply["run"], error.message
                                ),
                                "Do not start again. Ask the owner to restore access and remove this session's pending question state in the Git common directory, then resume the existing run.",
                            ));
                        }
                        result
                    }
                    PendingAnswer::NewWork { work, branch, .. } => {
                        if repo.branch.as_deref() != Some(&branch)
                            || crate::retroactive::local::gather(&repo).ok().as_ref() != Some(&work)
                        {
                            return Err(stale_retroactive_choice());
                        }
                        crate::retroactive::pending::finish(&repo, &session, question_id)?;
                        Err(unrelated_retroactive())
                    }
                };
            }
        }
        let st = self.locate(&repo, obj).map_err(|mut refusal| {
            if op == "status" {
                match refusal.code {
                    "no-run" => {
                        refusal.next = "Start a run only when the owner asks for /adlc-next.".into();
                    }
                    "unknown-run" => {
                        refusal.next = "Check the run id or branch. Start a run only when the owner asks for /adlc-next.".into();
                    }
                    _ => {}
                }
            }
            refusal
        })?;
        // When `done-running.json` exists beside a busy lock, treat `next` and `status` as
        // nonblocking waits before remote decisions, repairs, adoption, or a dispatch packet.
        // Without a marker, another short operation holds the lock and ordinary reads wait.
        let dir = state::run_dir(&repo.common_dir, &st.run);
        if op == "next"
            && crate::done_running::lock_busy_or_unknown(&dir)
            && crate::done_running::has_active_marker(&dir)
        {
            return self.next_wait(&repo, &st, &session);
        }
        if op == "status"
            && crate::done_running::lock_busy_or_unknown(&dir)
            && crate::done_running::has_active_marker(&dir)
        {
            return self.status_wait(&repo, &st, &session);
        }
        // A reopen that stopped after its statement was signed completes first, from the
        // statement's round evidence (contract §6).
        let view = matches!(op, "next" | "status");
        #[cfg(test)]
        if view {
            BEFORE_VIEW_PRELOCK.with(|slot| {
                if let Some(f) = slot.borrow_mut().take() {
                    f();
                }
            });
        }
        let recovered = if matches!(op, "next" | "done" | "status")
            && self.eval.is_none()
            && st.status == state::RunStatus::Finished
        {
            let recover = || crate::reopen::recover(&repo, &st.run, &self.table);
            let result = if view {
                state::with_nonblocking_run_locks(recover)
            } else {
                recover()
            };
            match result {
                Ok(recovered) => recovered,
                Err(error) if view && error.code == "run-busy" => {
                    return self.view_wait(op, &repo, &st, &session);
                }
                Err(error) => return Err(error),
            }
        } else {
            false
        };
        // `next` on a certified run whose branch holds an edited conflict resolution opens a
        // resolution round (contract §6, "Conflict resolutions after the certificate").
        let recovered = recovered
            || if op == "next" && self.eval.is_none() && st.status == state::RunStatus::Finished {
                match state::with_nonblocking_run_locks(|| {
                    crate::resolution_round::start(&repo, &st.run, &self.table)
                }) {
                    Ok(opened) => opened,
                    Err(error) if error.code == "run-busy" => {
                        return self.view_wait(op, &repo, &st, &session);
                    }
                    Err(error) => return Err(error),
                }
            } else {
                false
            };
        let st = if recovered {
            state::load(&repo.common_dir, &st.run)?
        } else {
            st
        };
        let dir = state::run_dir(&repo.common_dir, &st.run);
        // These verbs would wait behind a long `done`, so they refuse at once. `why` reads the
        // run as it was when the `done` began. A stop ends the `done` (contract §8, "Cancel a
        // running done").
        if matches!(op, "answer" | "approve" | "rebase")
            && let Some(refusal) = crate::done_running::busy_refusal(&dir)
        {
            return Err(refusal);
        }
        if op == "why" && crate::done_running::busy_refusal(&dir).is_some() {
            return self.why(&st, &repo, obj);
        }
        // A harness cancelled its `done` call. Its process ends, and the mutant that it left
        // goes back before the reply (contract §8, "Cancel a running done").
        if op == "cancel" {
            let cancelled = crate::done_cancel::end(&dir, &session)?;
            if matches!(cancelled, crate::done_cancel::Cancelled::Ended { .. }) {
                // The bound child that ran this `done` ended with it, so the next packet may
                // offer its role again (contract §7.2, "Running planners and builders").
                let _ = crate::dispatch_state::record_cancel(&dir, &session);
            }
            let restored = match &cancelled {
                crate::done_cancel::Cancelled::Ended { .. } => {
                    crate::mutant_leftover::recover_for_done(&repo, &st, &dir)
                }
                crate::done_cancel::Cancelled::Nothing(_) => Ok(None),
            };
            return Ok(crate::done_cancel::reply(&cancelled, restored));
        }
        // A chat stop only ends the run, so it needs no route check: it is accepted after
        // `route-changed` too.
        if chat_stop {
            let result = crate::chat_approval::stop(&repo, &st, &session, obj, self.eval.is_some());
            return match result {
                Ok(reply) => Ok(reply),
                refused => log_relay_approval(&dir, req, refused, self.eval.is_some() || st.eval),
            };
        }
        // An owner's signed decision from another machine acts before the run lock is
        // taken here, because it takes the lock itself (contract §7.2, "Remote decisions").
        if matches!(op, "next" | "done" | "status") && self.eval.is_none() {
            let pickup = || crate::remote_decision::pickup(self, &repo, &st);
            let result = if view {
                state::with_nonblocking_run_locks(pickup)
            } else {
                pickup()
            };
            match result {
                Ok(true) => {
                    return Ok(json!({
                        "ok": true,
                        "run": st.run,
                        "status": "archived",
                        "text": "The owner's signed remote decision archived this run. Start new work only when the owner asks.",
                    }));
                }
                Ok(false) => {}
                Err(error) if view && error.code == "run-busy" => {
                    return self.view_wait(op, &repo, &st, &session);
                }
                Err(error) => return Err(error),
            }
        }
        // These operations may call a model, the advisory database or GitHub, so the route
        // variables must be those of run start. Status and stop stay open.
        if matches!(op, "next" | "done" | "answer" | "approve") {
            let now = crate::routes::for_run();
            // The owner's chat words that accept a re-pin of the routes, where the run base
            // allows chat approval (contract §8, "Re-pinning a run's routes").
            if op == "approve"
                && let Some(question) = obj
                    .get("question")
                    .and_then(Value::as_str)
                    .filter(|id| id.starts_with(crate::routes::REPIN_PREFIX))
            {
                let reply = obj.get("reply").and_then(Value::as_str);
                return crate::repin::chat(&repo, &st, &session, question, reply, &now);
            }
            if let Err(refusal) = crate::routes::check_run(&st.run, st.routes.as_ref(), &now) {
                // Keep a digest-only route notice and any eligible owner re-pin offer.
                if self.eval.is_none() {
                    let record = || crate::repin::record_route_change(&repo, &st.run, &now);
                    let result = if view {
                        state::with_nonblocking_run_locks(record)
                    } else {
                        record()
                    };
                    if let Err(error) = result {
                        if view && error.code == "run-busy" {
                            return self.view_wait(op, &repo, &st, &session);
                        }
                        return Err(error);
                    }
                }
                return Err(refusal);
            } else if self.eval.is_none()
                && (st.routes_pending.is_some() || st.route_change.is_some())
            {
                let clear = || crate::repin::clear_restored(&repo, &st.run, &now);
                let result = if view {
                    state::with_nonblocking_run_locks(clear)
                } else {
                    clear()
                };
                if let Err(error) = result {
                    if view && error.code == "run-busy" {
                        return self.view_wait(op, &repo, &st, &session);
                    }
                    return Err(error);
                }
            }
        }
        if op == "approve" {
            let result = (|| {
                if self.eval.is_some() || st.eval {
                    return Err(crate::approve::eval_refusal());
                }
                if self.serve && no_approve_action(&st) {
                    return Err(serve_native_refusal("approve"));
                }
                // Under Claude Code, a relayed approval needs the trusted base's opt-in
                // before ADLC reads anything else. The relay checks it again under the
                // run lock (contract §8, "Plan approval in the chat under Claude Code").
                let opt_in = self.claude_mcp || no_approve_action(&st);
                if opt_in && !crate::chat_approval::allowed_by_base(&repo, &st) {
                    return Err(crate::chat_approval::off());
                }
                // The owner's chat words that reopen a finished run for a feedback round
                // (contract §6, "`pull-request`: a feedback round").
                if let Some(question) = obj
                    .get("question")
                    .and_then(Value::as_str)
                    .filter(|id| id.starts_with(crate::reopen::QUESTION_PREFIX))
                {
                    return crate::reopen_page::relay(
                        &repo,
                        &st,
                        &session,
                        question,
                        obj.get("items"),
                        obj.get("reply").and_then(Value::as_str),
                    );
                }
                let (Some(question), Some(reply)) = (
                    obj.get("question")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty()),
                    obj.get("reply")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty()),
                ) else {
                    let next = match st.questions.iter().find(|q| q.id.starts_with("approval-")) {
                        Some(open) => format!(
                            "Pass `{}` as question and the owner's words verbatim as reply.",
                            open.id
                        ),
                        None => {
                            "Pass the open approval id and the owner's words verbatim.".to_string()
                        }
                    };
                    return Err(bad_request(
                        "approve needs a `question` and a nonempty `reply`.",
                        next,
                    ));
                };
                let commit = crate::approve::approve_relayed(
                    &repo,
                    &st.run,
                    &session,
                    question,
                    reply,
                    &self.table,
                    opt_in,
                )
                .map_err(|error| {
                    if error.code == "team-review-pending" {
                        error.for_owner()
                    } else {
                        error
                    }
                })?;
                Ok(
                    json!({"ok":true,"run":st.run,"commit":commit,"text":"ADLC signed the plan approval. Call adlc_next with action done."}),
                )
            })();
            return log_relay_approval(&dir, req, result, self.eval.is_some() || st.eval);
        }
        // A typed chat answer that waits for the harness judge settles first, with the judge's
        // reply in this `done`. Signing takes the run lock itself (contract §7.1, "Other typed
        // answers go to the judge").
        if op == "done"
            && self.eval.is_none()
            && !st.eval
            && let Some(reply) = crate::approve::settle_typed(
                &repo,
                &st,
                done_replies.as_ref().unwrap_or(&Default::default()),
            )
        {
            return reply;
        }
        let _lock = if matches!(op, "status" | "next") {
            #[cfg(test)]
            BEFORE_VIEW_LOCK.with(|slot| {
                if let Some(f) = slot.borrow_mut().take() {
                    f();
                }
            });
            match timing::phase("lock", || state::try_lock(&dir)) {
                Ok(lock) => lock,
                Err(error)
                    if error.code == "run-busy" && crate::done_running::has_active_marker(&dir) =>
                {
                    return if op == "status" {
                        self.status_wait(&repo, &st, &session)
                    } else {
                        self.next_wait(&repo, &st, &session)
                    };
                }
                Err(error) if error.code == "run-busy" => {
                    timing::phase("lock", || state::lock(&dir))?
                }
                Err(error) => return Err(error),
            }
        } else {
            timing::phase("lock", || state::lock(&dir))?
        };
        // Refusals from here until persist() still reach the log, without saving state.
        let logged = |refusal: Refusal| log_refused_before_save(&dir, req, refusal);
        let mut st = state::load(&repo.common_dir, &st.run).map_err(logged)?;
        // This call holds the run lock, so a `done` marker beside it is stale. Keep its
        // uncertain result until a valid retry reaches its check.
        crate::done_running::clear_stale(&dir).map_err(|error| logged(state_io(&dir, &error)))?;
        let interrupted = crate::done_running::interrupted(&dir)
            .map_err(|error| logged(state_io(&dir, &error)))?;
        let mut done_running = None;
        crate::eval::check_run(self.eval.as_ref(), &repo, &st).map_err(logged)?;
        if matches!(op, "next" | "done" | "answer") {
            check_adoption(&dir, &repo, &st, &session).map_err(logged)?;
        }
        if op == "answer"
            && obj
                .get("question")
                .and_then(Value::as_str)
                .is_some_and(|id| {
                    st.planning_questions
                        .get(id)
                        .is_some_and(|q| q.asked_by_agent)
                        || st
                            .questions
                            .iter()
                            .any(|q| q.id == id && crate::agent_question::marked(&st, q))
                })
        {
            return Err(logged(Refusal::new(
                "confirmation-required",
                "An agent relay cannot answer a question marked as previously asked by the agent.",
                if no_approve_action(&st) {
                    crate::agent_question::NATIVE_UNAVAILABLE
                } else {
                    "Request confirm with kind agent-question and this question id in params.question. Call the question tool with confirmPrompt.args unchanged, or show confirmPage unchanged when no question tool is available. With neither, wait for the owner."
                },
            )));
        }
        if op == "answer" && st.eval {
            return Err(logged(Refusal::new(
                "eval-owner-answers",
                "Agent answers are refused in eval runs.",
                "Let the process-owned eval policy settle owner moments.",
            )));
        }
        // An answer on a stopped run, such as a late `retry`, names the resumption (contract
        // 7.1, "Resume a stopped run").
        if ((st.eval && matches!(op, "next" | "done")) || op == "answer")
            && st.status == RunStatus::Stopped
        {
            let mut reply = crate::resume::stopped_refusal(&st).to_json();
            self.add_session_title(&mut reply, &st, &repo, &session, None);
            return Ok(log_refused_reply(&dir, req, reply));
        }
        // This call lends its run lock, so a newer step table can take the run back to a
        // changed step (contract §13, "Going back to a changed step").
        let bound = state::with_borrowed_run_lock(state::borrow_run_lock(&dir, &_lock), || {
            self.table.check_binding(&dir)
        });
        match bound {
            Err(refusal)
                if refusal.code == crate::steps::WENT_BACK && matches!(op, "next" | "status") =>
            {
                st = state::load(&repo.common_dir, &st.run).map_err(logged)?;
            }
            other => other.map_err(logged)?,
        }
        crate::signals::ids(&dir, &self.table).map_err(logged)?;
        crate::signals::check_retroactive(&repo.top, &dir, &st).map_err(logged)?;
        // A moved run continues only in its new worktree, and a rebase by hand refuses with
        // its recovery (contract 7.1, "Move an approved run onto a newer base").
        if matches!(op, "next" | "done" | "answer" | "rebase") {
            crate::branch_rename::sync(&repo, &dir, &mut st).map_err(logged)?;
            crate::base_move::check_run(&repo, &dir, &st).map_err(logged)?;
        }
        if op == "rebase" {
            // The move checks, fetches and saves under this lock, before any other op work.
            return crate::rebase::rebase(
                &repo,
                &dir,
                &mut st,
                &session,
                req,
                &self.table,
                self.eval.as_ref(),
            )
            .map_err(logged);
        }
        if matches!(op, "done" | "answer") {
            crate::retroactive::local::check_moved(&repo, &st).map_err(logged)?;
        }
        // Older pending skips may hold the whole question as their reason. Keep the question
        // for recovery, but never sign its owner-choice instructions as the blocker reason.
        if matches!(op, "next" | "done")
            && let Some(pending) = st.pending_mutation_skip.as_mut()
            && let Some(question) = pending.question.as_ref()
            && pending.reason == adlc_review::scrub::evidence_text(question.text.trim())
        {
            pending.reason = saved_mutation_reason(question).ok_or_else(|| {
                logged(Refusal::new(
                    "mutation-skip-evidence",
                    "The saved mutation handover has no clear blocker reason.",
                    "Keep the handover and resolve it, or report the blocker again.",
                ))
            })?;
        }
        // A try handover saved before handovers named a need goes through the stop decision.
        // ADLC writes no answer (contract §7.2, "Rules for `done`: the automatic retry").
        if op == "next"
            && interrupted.is_none()
            && st.status == RunStatus::Open
            && st.waiting_for == WaitingFor::Owner
        {
            self.settle_saved_handover(&mut st, &repo, &dir);
        }
        // Release only recognized old mutation questions, without inventing an answer.
        // A saved blocker becomes a tree-bound pending skip, not a passed check.
        if matches!(op, "next" | "done")
            && interrupted.is_none()
            && st.status == RunStatus::Open
            && st.waiting_for == WaitingFor::Owner
            && self.table.signal_driven()
            && self
                .open_step(&st, &repo)
                .is_some_and(|step| step.id == "mutation")
        {
            let pending_matches = st.pending_mutation_skip.as_ref().is_none_or(|pending| {
                pending.position == st.open
                    && adlc_evidence::subject(&repo.top, "HEAD", None)
                        .is_ok_and(|subject| subject.git_tree == pending.tree)
            });
            let mutation_dir = dir.join("mutation");
            let safe_dir = match std::fs::symlink_metadata(&mutation_dir) {
                Err(error) => error.kind() == std::io::ErrorKind::NotFound,
                Ok(metadata) => metadata.file_type().is_dir(),
            };
            let no_saved_records = safe_dir
                && ["result.json", "explained.json"].iter().all(|name| {
                    std::fs::symlink_metadata(mutation_dir.join(name))
                        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                });
            let index = st.questions.iter().position(|question| {
                // A question already held by the pending skip was restored after a refusal.
                // Leave it open for the owner instead of automatically releasing it again.
                let restored = st
                    .pending_mutation_skip
                    .as_ref()
                    .and_then(|pending| pending.question.as_ref())
                    == Some(question);
                !restored
                    && ((pending_matches
                        && (saved_mutation_blocker(&st, question)
                            || saved_runaway_reason(question).is_some()))
                        || (no_saved_records
                            && question.id == crate::build_steps::MUTATION_NOT_RUN))
            });
            if let Some(index) = index {
                let question = &st.questions[index];
                let reason = if saved_mutation_blocker(&st, question) {
                    saved_mutation_reason(question)
                } else {
                    saved_runaway_reason(question)
                };
                if let Some(reason) = reason {
                    let question = question.clone();
                    if let Some(pending) = st.pending_mutation_skip.as_mut() {
                        if pending.question.is_none() {
                            pending.question = Some(question);
                        }
                    } else {
                        let mut pending =
                            Self::pending_mutation_skip(&st, &repo, &reason).map_err(logged)?;
                        pending.question = Some(question);
                        st.pending_mutation_skip = Some(pending);
                    }
                }
                st.questions.remove(index);
                if st.questions.is_empty() {
                    st.waiting_for = WaitingFor::Agent;
                }
            }
        }
        let settings = Self::open_personal_settings(&st);
        let notify = settings
            .as_ref()
            .is_some_and(|value| value.as_ref().is_ok_and(|settings| settings.notify_waiting));
        let notifications = notifier::Transition::before(&st, notify);
        if !st.eval && matches!(op, "next" | "done" | "answer" | "status") {
            // An answer keeps its own questions from the away answer, one or a whole batch.
            let except: Vec<&str> = if op == "answer" {
                obj.get("question")
                    .and_then(Value::as_str)
                    .into_iter()
                    .chain(
                        obj.get("answers")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(|entry| entry["question"].as_str()),
                    )
                    .collect()
            } else {
                Vec::new()
            };
            if let Err(error) = self.take_away_answers(&mut st, &repo, &except)
                && !(op == "answer" && error.refusal.code == "settings-invalid")
            {
                return Err(logged(error.refusal));
            }
        }
        let recovered = matches!(op, "next" | "done" | "answer")
            && crate::test_command::recover(&repo, &mut st).map_err(logged)?;
        // The run's checks follow the config of origin's default branch (contract §6, "The
        // run's config"), before any check reads it.
        let config_notice = matches!(op, "next" | "done")
            .then(|| crate::run_config::follow_default_branch(&repo, &dir, &st))
            .flatten();
        // A run that an older core started has no mutation mode. The first `next` or `done`
        // fixes it and tells the owner why mutation runs or not (contract §6, "Mutation: off").
        let mutation_notice = if matches!(op, "next" | "done") {
            crate::settings::fix_missing_mutation(&repo, &dir, &mut st, self.eval.as_ref())
                .map_err(logged)?
        } else {
            None
        };
        crate::next_step::prune_shown(&mut st, &[]);
        let original = st.clone();
        let handovers_before: Vec<String> = st
            .questions
            .iter()
            .filter(|q| q.id.starts_with(HANDOVER_PREFIX))
            .map(|q| q.id.clone())
            .collect();
        let subagent_caller = Self::is_run_subagent(&st, &repo, &session);
        // The answers before this call, to find the questions it closed.
        let answers_before = original.answers.clone();
        let was_open = original.status == RunStatus::Open;
        if let Some(harness) = harness {
            st.harness = Some(harness.to_value());
        }
        // Check before including the new holder and its ancestors in the run.
        if op == "next"
            && st
                .root_session
                .as_deref()
                .is_some_and(|root| root != session)
            && !st.has_recorded_ancestor(&repo.common_dir, &session)
        {
            st.root_session = Some(session.clone());
        }
        let mut adopted =
            (matches!(op, "next" | "done" | "answer") && st.session != session).then(|| {
                let step = self.open_step(&st, &repo).map(|s| s.id);
                Adoption::new(&dir, &st.session, &session, step)
            });
        if let Some(Adoption {
            from: old, to: new, ..
        }) = &adopted
        {
            if !crate::dispatch_state::in_flight(&dir, st.open, now_millis())
                .is_some_and(|flight| flight.held_by(new))
                && st.builder.as_deref() != Some(old.as_str())
                && st.builder.as_deref() != Some(new.as_str())
                && st.builder.as_deref().is_none_or(|builder| {
                    !state::is_self_or_ancestor(&repo.common_dir, new, builder)
                })
                && state::parent_of(&repo.common_dir, new).as_ref() == Some(old)
                && self.open_step(&st, &repo).is_some_and(|step| {
                    matches!(
                        step.id,
                        "test-first" | "build" | "static-checks" | "mutation"
                    )
                })
            {
                st.builder = Some(new.clone());
                st.builder_step = self.open_step(&st, &repo).map(|step| step.id.into());
            }
            // A direct child that acts at a plan step is the planner: it calls `done` itself
            // and returns to the main agent (contract §7.2, "Running planners and builders").
            // The main agent taking the run back ends it.
            if st.builder.as_deref() != Some(new.as_str())
                && state::parent_of(&repo.common_dir, new).as_ref() == Some(old)
                && self
                    .open_step(&st, &repo)
                    .is_some_and(|step| matches!(step.id, "plan" | "questions" | "plan-approval"))
            {
                st.planner = Some(new.clone());
            } else if st.planner.as_deref() != Some(new.as_str()) {
                st.planner = None;
            }
            // Add the old holder too: older states lack it, and its ancestors may be newly known.
            st.include_session(&repo.common_dir, &st.session.clone());
            st.include_session(&repo.common_dir, &session);
            st.session.clone_from(&session);
        }
        let continuing_work_subagent = Self::is_subagent_holder(&st);
        // Do not build a normal packet while an interrupted check left a mutant. Packet
        // construction can itself prepare reviewer dispatches before adding the warning.
        let interrupted_mutant = (op == "next" && interrupted.is_some())
            .then(|| crate::mutant_leftover::packet(&repo, &st, &dir))
            .flatten();
        // A schema 2 approval covers nothing in an open run (contract §4).
        let reopened = matches!(op, "next" | "done" | "status")
            && crate::signals::reopen_for_schema_2_approval(&repo, &mut st, &self.table)
                .map_err(logged)?;
        if reopened && op == "status" {
            self.probe(&mut st, &repo);
        }
        let refresh_approval = matches!(op, "next" | "done")
            && interrupted_mutant.is_none()
            && !st
                .questions
                .iter()
                .any(|q| q.id.starts_with(HANDOVER_PREFIX))
            && self
                .open_step(&st, &repo)
                .is_some_and(|s| s.id == "plan-approval");
        // Approval refresh can return a packet without entering done(). Check first,
        // before probing the revised plan or publishing it for team review.
        let approval_hygiene = if refresh_approval {
            crate::plan_hygiene::check(&repo.top, st.folder(), st.run_record.as_ref()).err()
        } else {
            None
        };
        if refresh_approval && approval_hygiene.is_none() {
            st.questions.clear();
            st.waiting_for = WaitingFor::Agent;
            self.probe(&mut st, &repo);
            self.refresh_team_review(&st, &repo, announce)
                .map_err(logged)?;
        }
        // A signed plan approval needs no more work from the agent, so `next` closes the step.
        // An approval reply that never reached the agent then cannot leave the run asking the
        // owner again (contract §7.1, "Plan approval in the chat").
        let closes_approval = op == "next"
            && interrupted.is_none()
            && refresh_approval
            && approval_hygiene.is_none()
            && self.plan_approval_signed(&st, &repo)
            && Self::run_refs_published(&st, &repo);
        timing::step(self.open_step(&st, &repo).map(|step| step.id));
        let previous_eval_notice = self.eval.as_ref().map(|_| crate::eval::notice(&st));
        // Pre-check refusals are known outcomes, not interrupted checks. Publish only after
        // those checks and still before any step check can run.
        if op == "done" && interrupted.is_none() {
            let step = self.open_step(&st, &repo).map(|step| step.id);
            let tip = crate::done_running::chain_tip(&repo.top, &st.run)
                .map_err(|error| logged(Refusal::new("evidence", error.message, error.next)))?;
            done_running = Some(
                crate::done_running::Marker::begin_call_with_tip(
                    &dir,
                    &session,
                    step,
                    crate::done_running::call_id(obj.get("checkCallId")),
                    step.map(|_| st.open),
                    Some(&tip),
                )
                .map_err(|error| logged(state_io(&dir, &error)))?,
            );
        }
        // The main agent's `done` asks the judge itself, so a dispatch that a subagent handed
        // back is used up (contract §6, "Related test selection").
        if op == "done" && !Self::is_subagent_holder(&st) && !subagent_caller {
            let selecting = self.open_step(&st, &repo).is_some_and(|step| {
                crate::related_handoff::pending(&dir, step.id, st.open).unwrap_or(false)
            });
            crate::related_handoff::clear_handback(&dir, selecting);
        }
        let result = match op {
            "next" if interrupted_mutant.is_some() => {
                let (leftover, warning) = interrupted_mutant.as_ref().expect("checked above");
                let mut instruction = warning.clone();
                if !st.questions.is_empty() {
                    instruction.push_str(" If the run waits for the owner, show the open questions and submit the reply before retrying done.");
                }
                Ok(json!({
                    "ok": true,
                    "run": st.run,
                    "folder": st.folder(),
                    "handle": st.handle(),
                    "step": self.open_step(&st, &repo).map(|step| step.id),
                    "stepPhase": super::phase_field(self.open_step(&st, &repo).map(|step| step.id)),
                    "position": self.position(&st, &repo),
                    "waitingFor": st.waiting_for,
                    "questions": st.questions,
                    "mayWrite": [],
                    "dispatch": null,
                    "mutantLeftover": leftover,
                    "instruction": instruction,
                }))
            }
            "next" if approval_hygiene.is_some() => Err(approval_hygiene.expect("checked above")),
            "done" if approval_hygiene.is_some() => {
                let refusal = approval_hygiene.expect("checked above");
                Err(self.flail(
                    &mut st,
                    &repo,
                    "plan-approval",
                    refusal.code,
                    refusal.message,
                    refusal.next,
                ))
            }
            "next" if closes_approval => self
                .done(
                    &mut st,
                    &repo,
                    &Map::new(),
                    announce,
                    super::done::DoneCall {
                        may_settle_express: true,
                        progress,
                    },
                )
                .map(|mut reply| {
                    if let Some(instruction) = reply["instruction"].as_str() {
                        reply["instruction"] =
                            json!(format!("{SIGNED_APPROVAL_CLOSED} {instruction}"));
                    }
                    reply
                }),
            // The owner's words can change a setting of this run at any `next` (contract §12,
            // "Settings for one run"). Eval runs keep their settings and log each change as dropped.
            "next" => {
                let parsed = crate::run_settings::parse(obj);
                // The owner's words can release the hold of a finished run's pull request: the
                // run reopens at `pull-request` only (contract §6, "`pull-request`: a held pull
                // request").
                let released = if crate::pull_request_step::release::asked(&st, &parsed) {
                    crate::pull_request_step::release::reopen(&repo, &mut st, &self.table)
                } else {
                    Ok(())
                };
                released.and_then(|()| {
                    let lines = if st.eval {
                        let dir = crate::state::run_dir(&repo.common_dir, &st.run);
                        crate::run_settings::drop_in_eval(&dir, &parsed, &[]);
                        vec![]
                    } else {
                        crate::run_settings::apply(&repo, &mut st, &parsed, Some(&self.table))
                    };
                    self.packet(&st, &repo).map(|mut reply| {
                        crate::run_settings::add_notices(&mut reply, &lines);
                        reply
                    })
                })
            }
            "done"
                if self
                    .eval
                    .as_ref()
                    .is_some_and(|mode| mode.owner_model_pending(&st)) =>
            {
                self.packet(&st, &repo)
            }
            "done" if refresh_approval && !st.questions.is_empty() => {
                if st.questions.iter().any(|question| {
                    !original
                        .questions
                        .iter()
                        .any(|previous| previous.id == question.id)
                }) {
                    self.settle_express(&mut st, &repo).and_then(|settled| {
                        if settled {
                            if interrupted.is_some() {
                                let mut retry = Map::new();
                                if let Some(step) = obj.get("step") {
                                    retry.insert("step".into(), step.clone());
                                }
                                if let Some(call) = obj.get("checkCallId") {
                                    retry.insert("checkCallId".into(), call.clone());
                                }
                                self.done_retry(
                                    &mut st,
                                    &repo,
                                    &retry,
                                    announce,
                                    super::done::DoneCall {
                                        may_settle_express: false,
                                        progress,
                                    },
                                    &mut done_running,
                                )
                            } else {
                                self.done(
                                    &mut st,
                                    &repo,
                                    &Map::new(),
                                    announce,
                                    super::done::DoneCall {
                                        may_settle_express: false,
                                        progress,
                                    },
                                )
                            }
                        } else {
                            self.packet(&st, &repo)
                        }
                    })
                } else {
                    self.packet(&st, &repo)
                }
            }
            "done" if interrupted.is_some() => self.done_retry(
                &mut st,
                &repo,
                obj,
                announce,
                super::done::DoneCall {
                    may_settle_express: true,
                    progress,
                },
                &mut done_running,
            ),
            "done" => self.done(
                &mut st,
                &repo,
                obj,
                announce,
                super::done::DoneCall {
                    may_settle_express: true,
                    progress,
                },
            ),
            "answer"
                if recovered
                    && obj.get("question").and_then(Value::as_str)
                        == Some(crate::test_command::QUESTION) =>
            {
                self.packet(&st, &repo)
            }
            "answer" => {
                if obj.get("question").and_then(Value::as_str) == Some(crate::named_issue::QUESTION)
                {
                    announce(ReplyBudget::Work(
                        crate::named_issue::TIMEOUT + Duration::from_secs(10),
                    ));
                }
                self.answer(&mut st, &repo, obj)
            }
            "status" => Ok(self.status(&st, &repo)),
            _ => self.why(&st, &repo, obj),
        };
        let mutation_skip_refused =
            op == "done" && result.is_err() && st.pending_mutation_skip.is_some();
        let recover_skip = op == "done"
            && st.open == original.open
            && result.as_ref().is_err_and(|refusal| {
                !matches!(
                    refusal.code,
                    "waiting-for-owner"
                        | "waiting-for-ci"
                        | "waiting-for-engineer"
                        | "judge-dispatch"
                        | "judge-timeout"
                )
            });
        // A new exhausted-tries handover creates a pending skip in this refusal; keep it.
        // A skip that was already pending, or was explicitly reported, must not trap the
        // agent after its checks refuse. The next done runs ordinary mutation instead.
        let fresh_pending = |st: &state::RunState| {
            st.pending_mutation_skip.as_ref().is_some_and(|pending| {
                pending.position == original.open && pending.question.is_none()
            })
        };
        let clear_fresh_skip = recover_skip
            && (fresh_pending(&original) || (obj.contains_key("reason") && fresh_pending(&st)));
        let mut restored_skip = None;
        if recover_skip
            && let Some(pending) = st.pending_mutation_skip.as_ref()
            && pending.position == st.open
            && let Some(question) = pending.question.as_ref()
        {
            restored_skip = Some(pending.clone());
            if !st.questions.iter().any(|open| open.id == question.id) {
                st.questions.push(question.clone());
            }
            st.waiting_for = WaitingFor::Owner;
        }
        if clear_fresh_skip {
            st.pending_mutation_skip = None;
        }
        if let Err(refusal) = &result
            && refusal.code == "away-question-missing"
        {
            // This refusal changes no file, the log included.
            let mut reply = refusal.to_json();
            self.add_session_title(&mut reply, &st, &repo, &session, settings.as_ref());
            return Ok(reply);
        }
        let judge_timeout = result
            .as_ref()
            .is_err_and(|refusal| matches!(refusal.code, "judge-timeout" | "judge-dispatch"));
        let hygiene_refusal = result.as_ref().is_err_and(|refusal| {
            matches!(refusal.code, "plan-extra-files" | "plan-folder-unreadable")
        });
        let after_done = done_replies.map(|replies| {
            crate::signals::harness_judge::AfterDone::new(
                &st.session,
                &repo.common_dir,
                self.open_step(&st, &repo).map_or("done", |step| step.id),
                &st.capabilities,
                adapter::parse_harness(st.harness.as_ref()).unwrap_or(None),
                replies,
            )
        });
        let (settled, settle_error) = match &self.eval {
            _ if judge_timeout
                || hygiene_refusal
                || mutation_skip_refused
                || interrupted_mutant.is_some() =>
            {
                (false, None)
            }
            Some(mode) => self.settle_eval_reporting(&repo, &mut st, mode, after_done.as_ref()),
            None => (false, None),
        };
        // The human gate policy settles its gates in a real run (contract §12).
        // A `done` that waits for the owner still lets the model approver decide an
        // open question that a grant opens: only `done` asks it (contract §7.2).
        let waiting_done = op == "done"
            && result
                .as_ref()
                .is_err_and(|refusal| refusal.code == "waiting-for-owner");
        let (policy_settled, unrecorded) = if self.eval.is_none()
            && interrupted_mutant.is_none()
            && !(judge_timeout || hygiene_refusal || mutation_skip_refused)
            && (result.is_ok() || waiting_done)
        {
            match self.settle_policy(&repo, &mut st, after_done.as_ref()) {
                Ok(settled) => (settled, None),
                // The model approver escalated, but the log cannot make it final. Or its
                // packet waits for a harness dispatch: the reply carries that refusal, and
                // the step that passed stays passed.
                Err(refusal) => (true, Some(refusal)),
            }
        } else {
            (false, None)
        };
        // In a run with a later `plan-approval`, ADLC takes the recommendations of the
        // planner questions that are still open, so the owner sees them once, with the plan
        // (contract §7.2, "Recommended answers").
        let recommended_taken = matches!(op, "next" | "done" | "answer")
            && self.eval.is_none()
            && !policy_settled
            && interrupted_mutant.is_none()
            && unrecorded.is_none()
            && result.is_ok()
            && self.take_recommended_answers(&repo, &mut st);
        let result = match unrecorded {
            Some(refusal) => Err(refusal),
            None if waiting_done && policy_settled => Ok(json!({})),
            None => result,
        };
        // A refusal that stopped the run during settlement is the reply to a
        // packet request, as if the packet itself had refused.
        let result = match (result, settle_error) {
            (Ok(_), Some(refusal)) if matches!(op, "next" | "done" | "answer") => Err(refusal),
            // An eval-owner packet waits for its dispatch, whatever the step replied.
            (_, Some(refusal)) if refusal.code == "judge-dispatch" => Err(refusal),
            (result, _) => result,
        };
        // A carried build failure keeps its saved refusal while `handover-build` stays open
        // through the later steps (contract §6, "Build failure: fix or continue").
        if st.open != original.open
            && !st
                .questions
                .iter()
                .any(|question| question.id == "handover-build")
        {
            st.counted_refusal = None;
        }
        // The answer's Git commit cannot roll back with a failed packet.
        let committed_test_answer = crate::test_command::pending(&original)
            && crate::test_command::answered(&st)
            && !crate::test_command::pending(&st);
        let mutation_blocker_done = op == "done"
            && obj.contains_key("reason")
            && st.open != original.open
            && self
                .open_step(&original, &repo)
                .is_some_and(|step| step.id == "mutation");
        let rolls_back = !settled
            && !policy_settled
            && !recommended_taken
            && !committed_test_answer
            && result.as_ref().is_err_and(|refusal| {
                matches!(refusal.code, "config" | "judge-timeout" | "judge-dispatch")
            });
        // A subagent cannot start a judge. It returns, and the main agent's next packet holds
        // the judge dispatch (contract §6, "Related test selection"). A refusal that rolls back
        // keeps the dispatch at the open step. A dispatch after the step passed, such as the
        // approver's, is kept at the step that is open now.
        let result = match result {
            Err(mut refusal)
                if op == "done"
                    && (!rolls_back || st.open == original.open)
                    && refusal.code == "judge-dispatch"
                    && refusal.dispatch.is_some()
                    && (Self::is_subagent_holder(&st)
                        || continuing_work_subagent
                        || subagent_caller) =>
            {
                let at = if rolls_back { &original } else { &st };
                if let Some(step) = self.open_step(at, &repo) {
                    crate::related_handoff::hand_back(
                        &dir,
                        step.id,
                        at.open,
                        &st.session,
                        &mut refusal,
                    );
                }
                Err(refusal)
            }
            result => result,
        };
        let selection_handoff = rolls_back
            && op == "done"
            && st.open == original.open
            && original.root_session.as_deref() == Some(session.as_str())
            && result.as_ref().is_err_and(|refusal| {
                refusal.code == "judge-dispatch" && refusal.dispatch.is_some()
            })
            && self.open_step(&original, &repo).is_some_and(|step| {
                crate::related_handoff::pending(&dir, step.id, original.open).unwrap_or(false)
            });
        if rolls_back {
            // A missing dispatch packet must not consume the verb or session adoption.
            // A selection judge offered to the main agent is the exception: that agent must
            // hold the run while it waits, so an abandoned judge can reach the owner.
            let close = st.close.take();
            let counted = std::mem::replace(&mut st, original);
            // A refused close must not revive the previous pass on rollback.
            st.close = close;
            // A blocker report with a saved refusal does not accept a done, so a rolled-back
            // judge dispatch keeps the refusal for its next packet.
            if op == "done" && !obj.contains_key("reason") {
                st.counted_refusal = None;
            }
            let step = self.open_step(&st, &repo).map(|step| step.id);
            Self::keep_counted_tries(&mut st, counted, step);
            // signals::after may already have committed a digest transition.
            // Roll back workflow progress, not that write-ahead recovery record.
            let saved = state::load(&repo.common_dir, &st.run)?;
            st.signals_sha256 = saved.signals_sha256;
            st.previous_signals_sha256 = saved.previous_signals_sha256;
            st.retroactive = saved.retroactive;
            // A record commit that a passing done made stays on the branch, so the state keeps
            // naming it (contract §7.2, "Folded run files").
            st.run_record = saved.run_record;
            st.run_files = saved.run_files;
            if st
                .retroactive
                .as_ref()
                .is_some_and(|w| w["intent"]["source"] == "none")
            {
                st.questions = saved.questions;
                st.waiting_for = saved.waiting_for;
            }
            if selection_handoff {
                st.include_session(&repo.common_dir, &session);
                st.session.clone_from(&session);
            } else {
                adopted = None;
            }
        }
        // A rollback must not revive a refused fresh skip or hide a restored owner question.
        if clear_fresh_skip {
            st.pending_mutation_skip = None;
        }
        if let Some(pending) = restored_skip
            && st.status == RunStatus::Open
            && pending.position == st.open
            && let Some(question) = pending.question.as_ref()
        {
            if !st.questions.iter().any(|open| open.id == question.id) {
                st.questions.push(question.clone());
            }
            st.waiting_for = WaitingFor::Owner;
            st.pending_mutation_skip = Some(pending);
        }
        let uncertain_io = result
            .as_ref()
            .is_err_and(|error| error.code.ends_with("-io"));
        let original_notice = result
            .as_ref()
            .ok()
            .and_then(|reply| reply["notice"].as_str())
            .filter(|notice| Some(*notice) != previous_eval_notice.as_deref())
            .map(str::to_owned);
        let mut reply = match result {
            result if settled => crate::eval::settled_reply(
                op,
                result,
                original_notice,
                &st,
                || self.status(&st, &repo),
                || self.packet(&st, &repo),
            ),
            result if policy_settled => crate::human_gates::settled_reply(
                op,
                result,
                crate::human_gates::notice(&repo, &st),
                || self.status(&st, &repo),
                || self.packet(&st, &repo),
            ),
            // The packet of the state with the recommended answers.
            Ok(_) if recommended_taken => self
                .packet(&st, &repo)
                .unwrap_or_else(|refusal| refusal.to_json()),
            Ok(reply) => reply,
            Err(refusal) => refusal.to_json(),
        };
        if op == "status" && reply["ok"] == true {
            self.leader_status_wait(&repo, &st, &session, req, &mut reply);
        }
        let handover_opened = op == "done"
            && st
                .questions
                .iter()
                .any(|q| q.id.starts_with(HANDOVER_PREFIX) && !handovers_before.contains(&q.id));
        super::owner_ask::open_question_refusal(&st, &mut reply, handover_opened);
        if !st.eval {
            super::owner_ask::owner_refusal(&mut reply, Some(&st.run), Some(op));
        }
        if matches!(op, "status" | "next")
            && let Some(marker) = &interrupted
        {
            reply["interruptedCheck"] = interrupted_check(marker);
            if op == "next"
                && let Some(instruction) = reply["instruction"].as_str()
            {
                reply["instruction"] = json!(format!("{INTERRUPTED_INSTRUCTION} {instruction}"));
            }
        }
        if let Some(notice) = mutation_notice {
            reply["notice"] = json!(match reply["notice"].as_str() {
                Some(previous) if !previous.is_empty() => format!("{notice} {previous}"),
                _ => notice,
            });
        }
        if let Some(notice) = config_notice {
            reply["notice"] = json!(match reply["notice"].as_str() {
                Some(previous) if !previous.is_empty() => format!("{notice} {previous}"),
                _ => notice,
            });
        }
        // Name each tool-owned folder that a clean check of this request dropped (contract
        // §9.2, "Folders that tools own").
        if let Some(notice) = crate::tool_ignore::take_notice(&repo) {
            reply["notice"] = json!(match reply["notice"].as_str() {
                Some(previous) if !previous.is_empty() => format!("{previous} {notice}"),
                _ => notice,
            });
        }
        if op != "why" {
            self.add_session_title(&mut reply, &st, &repo, &session, settings.as_ref());
        }
        // Name each tool that a check of this request found through a pack's `setup.bins`
        // (contract §11, "Tool setup").
        if let Some(notice) = crate::tool_bins::take_notice(&repo) {
            reply["notice"] = json!(match reply["notice"].as_str() {
                Some(previous) if !previous.is_empty() => format!("{previous} {notice}"),
                _ => notice,
            });
        }
        // ADLC pushes the run branch so that commits survive a lost checkout (contract §9.1,
        // "The run branch at done"). The push never changes the reply's result.
        // A mutation blocker can finish after its preflight; other blocker reports cannot.
        let did_done = (op == "done" && (!obj.contains_key("reason") || mutation_blocker_done))
            || closes_approval;
        // A commit whose subject breaks the repository's pattern never leaves the machine.
        let subject_refused =
            reply["refusal"]["code"].as_str() == Some(crate::commit_subjects::REFUSAL);
        if did_done && !subject_refused && self.eval.is_none() && st.status == RunStatus::Open {
            crate::publication::push_branch_after_done(
                &repo,
                &mut st,
                &mut reply,
                self.cloud_session,
                &mut || {
                    announce_publication(&repo, announce);
                },
            );
            // Before the first review step, ADLC opens a draft pull request (contract §6,
            // "`pull-request`: the early draft"). Personal settings that cannot be read open
            // none, because they may hold the pull request.
            let hold = settings
                .as_ref()
                .is_none_or(|read| !read.as_ref().is_ok_and(|s| !s.pull_request_hold));
            if reply["ok"] != false
                && let Some(step) = self.open_step(&st, &repo)
            {
                crate::pull_request_step::early_draft::after_done(
                    &repo, &mut st, step.id, hold, &mut reply,
                );
            }
        }
        if matches!(op, "next" | "done" | "status") {
            crate::approve::tell_approval(&dir, &mut reply);
        }
        // A subagent's `done` reply holds no dispatch: only the main agent dispatches. A
        // reviewer or verifier reports the result to its parent. A planner or builder may
        // continue its assigned work in the same session, unless the reply held a dispatch.
        if op == "done" && (subagent_caller || continuing_work_subagent) {
            let held = !reply["dispatch"].is_null() || reply.get("dispatches").is_some();
            if let Some(object) = reply.as_object_mut() {
                if object.contains_key("dispatch") {
                    object.insert("dispatch".into(), Value::Null);
                }
                object.remove("dispatches");
            }
            if reply["ok"] == true && (held || !continuing_work_subagent) {
                reply["instruction"] = json!(crate::build_steps::HAND_BACK);
            }
        }
        // Each question reaches the owner once per session (contract §7.2, "Packet field:
        // `shown`").
        if matches!(op, "next" | "done" | "answer") {
            let answered: Vec<String> = st
                .answers
                .iter()
                .filter(|answer| !answers_before.contains(answer))
                .map(|answer| answer.question.clone())
                .collect();
            let answered: Vec<&str> = answered.iter().map(String::as_str).collect();
            crate::next_step::prune_shown(&mut st, &answered);
            crate::next_step::mark_shown(&mut st, &session, &mut reply);
        }
        // The finished message reaches each session once (contract §7.2, "Packet field:
        // `quiet`").
        if matches!(op, "next" | "done") {
            crate::next_step::mark_finished(&mut st, &session, &mut reply, &repo);
        }
        // A `signals-state` refusal means signals.json does not match its digest, so the
        // size notice must not read it: the refusal keeps run state as it was.
        if matches!(op, "next" | "done" | "answer" | "status")
            && reply["refusal"]["code"] != "signals-state"
        {
            let relay_size = op != "status" && !subagent_caller && !continuing_work_subagent;
            super::size_notice::update(&repo.top, &dir, &mut st, &mut reply, relay_size)?;
        }
        if !subagent_caller && !continuing_work_subagent {
            crate::phase_intro::record(&mut st, &reply);
        }
        notifications.persist(&repo, &dir, &mut st, req, &mut reply, adopted)?;
        if !uncertain_io
            && !reply["refusal"]["code"]
                .as_str()
                .is_some_and(|code| code.ends_with("-io"))
            && let Some(marker) = &mut done_running
        {
            marker.complete();
        }
        if was_open && st.status == RunStatus::Stopped {
            crate::run_record::after_stop(&repo, &mut st);
        }
        if did_done && reply["ok"] == false {
            self.reoffer_open_dispatch(&dir, &st, &repo);
        }
        // A builder that reported a blocker was told to return, not to keep working. Release
        // only that builder's dispatch after the owner question is durable. The retry path
        // repeats this release if dispatch tracking could not be updated here.
        let builder_handed_back = op == "done"
            && reply["ok"] == true
            && st.builder.as_deref() == Some(session.as_str())
            && st.questions.iter().any(|question| {
                question.owner_required
                    && question.blocker_builder.as_deref() == Some(session.as_str())
            });
        let planner_handed_back =
            op == "done" && reply["ok"] == true && st.waiting_for == WaitingFor::Owner;
        if builder_handed_back {
            if crate::dispatch_state::record_builder_handover(&dir, st.open, &session)
                .is_ok_and(|result| result != crate::dispatch_state::BuilderHandover::Other)
            {
                let _ = crate::dispatch_wait::mark_role_returned(&dir, st.open, "builder");
            }
        } else if planner_handed_back
            && crate::dispatch_state::record_child_handback(&dir, st.open, &session, "planner")
                .is_ok_and(|result| result != crate::dispatch_state::BuilderHandover::Other)
        {
            let _ = crate::dispatch_wait::mark_role_returned(&dir, st.open, "planner");
        } else {
            // A builder or planner that continues still holds its dispatch.
            let _ = crate::dispatch_state::record_child_request(&dir, &session);
        }
        let _ = record_dispatch(&dir, &st, &reply);
        // A judge can also be offered in a refusal, rather than in a step packet.
        if reply["refusal"]["code"] == "judge-dispatch"
            && let Some(role) = reply["refusal"]["dispatch"]["role"].as_str()
            && let Some(step) = self.open_step(&st, &repo)
            && crate::related_handoff::pending(&dir, step.id, st.open).unwrap_or(false)
        {
            let _ =
                crate::dispatch_wait::record_offer(&dir, &st.run, step.id, st.open, role, &session);
        }
        Ok(reply)
    }
}
