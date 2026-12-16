//! The request dispatch: one request in, one reply out, by op.

use super::{
    Adoption, Engine, HANDOVER_PREFIX, HOST_REPLY_LIMIT, OPS, ReplyBudget, SIGNED_APPROVAL_CLOSED,
    adapter, announce_publication, bad_request, check_pending_ancestor, check_start_git_deadline,
    holds_explicit_run, lock_start, log_refused_before_save, log_refused_reply, log_relay_approval,
    no_approve_action, notifier, now_millis, pending_existing_work_conflict, record_dispatch,
    serve_native_refusal, stale_existing_work_choice, state_io, unrelated_existing_work,
};
use crate::git;
use crate::refusal::Refusal;
use crate::state::{self, RunStatus, WaitingFor};
use crate::timing;
use serde_json::{Map, Value, json};
use std::time::Duration;

impl Engine {
    pub(super) fn dispatch(
        &self,
        req: &Value,
        announce: &mut dyn FnMut(ReplyBudget),
        phased: bool,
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
            .then(|| {
                crate::signals::harness_judge::replies(
                    obj.get(crate::signals::harness_judge::REPLIES_FIELD),
                )
            })
            .transpose()?;
        if let Some(reply) = self.adapter_handle(op, obj, &session, announce) {
            return reply;
        }
        // Only the core's own routes record an answer's `source`, such as `prompt` for the
        // native question hook. The one exception is `proxy` (contract §12, "Proxy answers"),
        // which the core checks against the run's trusted base before it records anything.
        if crate::proxy_answer::request(op, obj)?.is_some()
            && obj
                .get("question")
                .and_then(Value::as_str)
                .is_some_and(|id| {
                    id.starts_with(crate::worktree::choice::PREFIX)
                        || id.starts_with("existing-work-choice-")
                })
        {
            return Err(crate::proxy_answer::not_allowed(
                "choose where or whether a run starts",
            ));
        }
        // The chat stop is an op only for Claude Code's `adlc_next` tool. Every other route
        // stops a run as before (contract §8, "Stop in the chat under Claude Code").
        let chat_stop = op == crate::chat_approval::STOP_OP && self.claude_mcp;
        if !OPS.contains(&op) && !chat_stop {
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
                Some(crate::core_update::KIND | crate::reopen_page::KIND)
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
        check_start_git_deadline(phased)?;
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
        let explicit_holder = op != "start"
            && !obj
                .get("question")
                .and_then(Value::as_str)
                .is_some_and(|id| id.starts_with("existing-work-choice-"))
            && holds_explicit_run(&repo, &session, obj);
        if !explicit_holder
            && matches!(
                op,
                "start" | "next" | "done" | "answer" | "approve" | "status" | "why"
            )
        {
            check_pending_ancestor(&repo, &session, op == "start")?;
        }
        let (_start_lock, waited_for_start) = if op == "start"
            || (op == "answer"
                && obj
                    .get("question")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.starts_with("existing-work-choice-")))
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
            return if obj.contains_key("reply") {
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
            && crate::existing_work::pending::exists(&repo, &session)?
        {
            if repo.branch.as_deref().is_some_and(|branch| {
                state::find_run(&repo.common_dir, branch)
                    .is_some_and(|run| run.status == RunStatus::Open)
            }) {
                return Err(pending_existing_work_conflict());
            }
            if op == "next"
                && let Some(reply) = crate::existing_work::pending::peek(&repo, &session)?
            {
                return Ok(reply);
            }
            if op != "answer"
                || !obj
                    .get("question")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.starts_with("existing-work-choice-"))
            {
                return Err(Refusal::new(
                    "existing-work-choice-pending",
                    "This session has a pending question about unchecked commits.",
                    "Call next and answer that question before resuming a run.",
                ));
            }
        }
        if op == "answer"
            && obj
                .get("question")
                .and_then(Value::as_str)
                .is_some_and(|id| id.starts_with("existing-work-choice-"))
        {
            if repo.branch.as_deref().is_some_and(|branch| {
                state::find_run(&repo.common_dir, branch)
                    .is_some_and(|run| run.status == RunStatus::Open)
            }) {
                return Err(pending_existing_work_conflict());
            }
            if self.table.signal_driven() {
                crate::statements::require_clean_with_baseline(
                    &repo,
                    "start",
                    (
                        crate::existing_work::entry::DIRTY_NEXT,
                        crate::existing_work::entry::DIRTY_HIDDEN_NEXT,
                    ),
                )?;
            }
            use crate::existing_work::pending::PendingAnswer;
            if let Some(answer) = crate::existing_work::pending::take(&repo, &session, obj)? {
                let question_id = obj["question"].as_str().unwrap();
                return match answer {
                    PendingAnswer::Existing {
                        start,
                        work,
                        branch,
                    } => {
                        if repo.branch.as_deref() != Some(&branch) {
                            return Err(stale_existing_work_choice());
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
                                            + Duration::from_secs(20),
                                    ));
                                }
                                self.start(&repo, &start, &session, &mut |_| {}, false, Some(&work))
                            } else {
                                self.start(&repo, &start, &session, announce, phased, Some(&work))
                            };
                        if let Ok(reply) = &result
                            && let Err(error) =
                                crate::existing_work::pending::finish(&repo, &session, question_id)
                        {
                            return Err(Refusal::new(
                                "existing-work-pending-io",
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
                            || crate::existing_work::local::gather(&repo).ok().as_ref()
                                != Some(&work)
                        {
                            return Err(stale_existing_work_choice());
                        }
                        crate::existing_work::pending::finish(&repo, &session, question_id)?;
                        Err(unrelated_existing_work())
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
        // A reopen that stopped after its statement was signed completes first, from the
        // statement's round evidence (contract §6).
        let st = if matches!(op, "next" | "done" | "status")
            && self.eval.is_none()
            && st.status == state::RunStatus::Finished
            && crate::reopen::recover(&repo, &st.run, &self.table)?
        {
            state::load(&repo.common_dir, &st.run)?
        } else {
            st
        };
        let dir = state::run_dir(&repo.common_dir, &st.run);
        // A harness cancelled its `done` call. Its process ends, and the mutant that it left
        // goes back before the reply (contract §8, "Cancel a running done").
        if op == "cancel" {
            let cancelled = crate::done_cancel::end(&dir, &session)?;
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
                refused => log_relay_approval(&dir, req, refused),
            };
        }
        // An owner's signed decision from another machine acts before the run lock is
        // taken here, because it takes the lock itself (contract §7.2, "Remote decisions").
        if matches!(op, "next" | "done" | "status")
            && self.eval.is_none()
            && crate::remote_decision::pickup(self, &repo, &st)
        {
            return Ok(json!({
                "ok": true,
                "run": st.run,
                "status": "archived",
                "text": "The owner's signed remote decision archived this run. Start new work only when the owner asks.",
            }));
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
                    crate::repin::record_route_change(&repo, &st.run, &now);
                }
                return Err(refusal);
            } else if self.eval.is_none()
                && (st.routes_pending.is_some() || st.route_change.is_some())
            {
                crate::repin::clear_restored(&repo, &st.run, &now);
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
                // before the core reads anything else. The relay checks it again under the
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
                    json!({"ok":true,"run":st.run,"commit":commit,"text":"The core signed the plan approval. Call adlc_next with action done."}),
                )
            })();
            return log_relay_approval(&dir, req, result);
        }
        // A `done` holds the run lock for its whole check, which can take many minutes. A
        // `status` then reads without the lock, writes nothing and names what the check
        // runs (contract §7.2, "`status`: a running check").
        if op == "status"
            && crate::done_running::lock_busy(&dir)
            && let Some(check) = crate::done_running::running_check(&dir, now_millis())
        {
            let mut reply = self.status(&st, &repo);
            if let Some(step) = check["step"].as_str() {
                let mutants = check["mutants"]["completed"]
                    .as_u64()
                    .zip(check["mutants"]["total"].as_u64());
                let elapsed_ms = check["elapsedMs"].as_u64().unwrap_or(0);
                let label = crate::session_title::check_label(step, mutants, elapsed_ms);
                self.add_checking_title(&mut reply, &st, &repo, &session, &label);
            }
            reply["runningCheck"] = check;
            return Ok(reply);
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
        let _lock = timing::phase("lock", || state::lock(&dir))?;
        // Refusals from here until persist() still reach the log, without saving state.
        let logged = |refusal: Refusal| log_refused_before_save(&dir, req, refusal);
        let mut st = state::load(&repo.common_dir, &st.run).map_err(logged)?;
        // This call holds the run lock, so a `done` marker beside it is stale. A `done` marks
        // itself until it returns, so a stop hook does not wait for it (contract §8).
        crate::done_running::clear_stale(&dir);
        let _done_running = (op == "done").then(|| {
            crate::done_running::Marker::begin(
                &dir,
                &session,
                self.open_step(&st, &repo).map(|step| step.id),
            )
        });
        crate::eval::check_run(self.eval.as_ref(), &repo, &st).map_err(logged)?;
        if matches!(op, "next" | "done" | "answer")
            && let Some(mode) = &self.eval
        {
            mode.check_privacy(&repo, &st).map_err(logged)?;
        }
        if op == "done"
            && let Some(mode) = &self.eval
        {
            // Only done may call the eval owner's model.
            mode.check_gateway(&repo, &st).map_err(logged)?;
        }
        if matches!(op, "next" | "done" | "answer") {
            let policy = crate::adoption::Policy::load(&dir).map_err(logged)?;
            if policy
                .blocks_session(&repo.common_dir, &st, &session)
                .map_err(logged)?
            {
                if st.status != RunStatus::Open {
                    return Err(logged(Refusal::new(
                        "run-closed",
                        format!("Run {} is no longer open.", st.run),
                        "Call start again for the new work.",
                    )));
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
                return Err(logged(Refusal::new(
                    "resume-confirmation-required",
                    format!(
                        "A session in this session tree tried to start different work while run {} was open.",
                        st.run
                    ),
                    next,
                )));
            }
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
                    "Request confirm with kind agent-question and this question id in params.question. Show confirmPage unchanged. If no page is available, wait for the owner."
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
        if st.eval && matches!(op, "next" | "done") && st.status == RunStatus::Stopped {
            let mut reply = Refusal::new(
                "run-stopped",
                if st.stopped.as_ref().is_some_and(|s| s["by"] == "eval") {
                    "The eval policy stopped this run."
                } else {
                    "The owner stopped this run."
                },
                "Call start <request> to begin a new run.",
            )
            .to_json();
            self.add_session_title(&mut reply, &st, &repo, &session, None);
            return Ok(log_refused_reply(&dir, req, reply));
        }
        self.table.check_binding(&dir).map_err(logged)?;
        crate::signals::ids(&dir, &self.table).map_err(logged)?;
        crate::signals::check_existing_work(&repo.top, &dir, &st).map_err(logged)?;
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
            crate::existing_work::local::check_moved(&repo, &st).map_err(logged)?;
        }
        let settings = Self::open_personal_settings(&st);
        let notify = settings
            .as_ref()
            .is_some_and(|value| value.as_ref().is_ok_and(|settings| settings.notify_waiting));
        let notifications = notifier::Transition::before(&dir, &st, notify);
        if !st.eval && matches!(op, "next" | "done" | "answer" | "status") {
            let except = (op == "answer")
                .then(|| obj.get("question").and_then(Value::as_str))
                .flatten();
            if let Err(error) = self.take_away_answers(&mut st, &repo, except)
                && !(op == "answer" && error.refusal.code == "settings-invalid")
            {
                return Err(logged(error.refusal));
            }
        }
        let recovered = matches!(op, "next" | "done" | "answer")
            && crate::test_command::recover(&repo, &mut st).map_err(logged)?;
        let original = st.clone();
        let was_open = original.status == RunStatus::Open;
        if let Some(harness) = harness {
            st.harness_base_gateway = adapter::harness_base_gateway(&harness);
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
            // Add the old holder too: older states lack it, and its ancestors may be newly known.
            st.include_session(&repo.common_dir, &st.session.clone());
            st.include_session(&repo.common_dir, &session);
            st.session.clone_from(&session);
        }
        // A schema 2 approval covers nothing in an open run (contract §4).
        let reopened = matches!(op, "next" | "done" | "status")
            && crate::signals::reopen_for_schema_2_approval(&repo, &mut st, &self.table)
                .map_err(logged)?;
        if reopened && op == "status" {
            self.probe(&mut st, &repo);
        }
        let refresh_approval = matches!(op, "next" | "done")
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
            crate::plan_hygiene::check(&repo.top, st.folder()).err()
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
            && refresh_approval
            && approval_hygiene.is_none()
            && self.plan_approval_signed(&st, &repo)
            && Self::run_refs_published(&st, &repo);
        timing::step(self.open_step(&st, &repo).map(|step| step.id));
        let previous_eval_notice = self.eval.as_ref().map(|_| crate::eval::notice(&st));
        let result = match op {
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
                .done(&mut st, &repo, &Map::new(), announce, true)
                .map(|mut reply| {
                    if let Some(instruction) = reply["instruction"].as_str() {
                        reply["instruction"] =
                            json!(format!("{SIGNED_APPROVAL_CLOSED} {instruction}"));
                    }
                    reply
                }),
            "next" => self.packet(&st, &repo),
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
                            self.done(&mut st, &repo, &Map::new(), announce, false)
                        } else {
                            self.packet(&st, &repo)
                        }
                    })
                } else {
                    self.packet(&st, &repo)
                }
            }
            "done" => self.done(&mut st, &repo, obj, announce, true),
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
            _ if judge_timeout || hygiene_refusal => (false, None),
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
            && !(judge_timeout || hygiene_refusal)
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
        if st.open != original.open {
            st.counted_refusal = None;
        }
        // The answer's Git commit cannot roll back with a failed packet.
        let committed_test_answer = crate::test_command::pending(&original)
            && crate::test_command::answered(&st)
            && !crate::test_command::pending(&st);
        if !settled
            && !policy_settled
            && !committed_test_answer
            && result.as_ref().is_err_and(|refusal| {
                matches!(refusal.code, "config" | "judge-timeout" | "judge-dispatch")
            })
        {
            // A missing dispatch packet must not consume the verb or session adoption.
            // Persist the original state, but still log the request and its refusal.
            let close = st.close.take();
            let counted = std::mem::replace(&mut st, original);
            // A refused close must not revive the previous pass on rollback.
            st.close = close;
            if op == "done" {
                st.counted_refusal = None;
            }
            let step = self.open_step(&st, &repo).map(|step| step.id);
            Self::keep_counted_tries(&mut st, counted, step);
            // signals::after may already have committed a digest transition.
            // Roll back workflow progress, not that write-ahead recovery record.
            let saved = state::load(&repo.common_dir, &st.run)?;
            st.signals_sha256 = saved.signals_sha256;
            st.previous_signals_sha256 = saved.previous_signals_sha256;
            st.existing_work = saved.existing_work;
            if st
                .existing_work
                .as_ref()
                .is_some_and(|w| w["intent"]["source"] == "none")
            {
                st.questions = saved.questions;
                st.waiting_for = saved.waiting_for;
            }
            adopted = None;
        }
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
            Ok(reply) => reply,
            Err(refusal) => refusal.to_json(),
        };
        if op != "why" {
            self.add_session_title(&mut reply, &st, &repo, &session, settings.as_ref());
        }
        // The core pushes the run branch so that commits survive a lost checkout (contract §9.1,
        // "The run branch at done"). The push never changes the reply's result.
        let did_done = op == "done" || closes_approval;
        if did_done && self.eval.is_none() && st.status == RunStatus::Open {
            crate::publication::push_branch_after_done(
                &repo,
                &mut st,
                &mut reply,
                self.cloud_session,
                &mut || {
                    announce_publication(&repo, announce);
                },
            );
        }
        if matches!(op, "next" | "done" | "status") {
            crate::approve::tell_approval(&dir, &mut reply);
        }
        notifications.persist(&repo, &dir, &mut st, req, &mut reply, adopted)?;
        if was_open && st.status == RunStatus::Stopped {
            crate::decision_record::after_stop(&repo, &mut st);
        }
        if did_done && reply["ok"] == false {
            self.reoffer_open_dispatch(&dir, &st, &repo);
        }
        let _ = record_dispatch(&dir, &st, &reply);
        Ok(reply)
    }
}
