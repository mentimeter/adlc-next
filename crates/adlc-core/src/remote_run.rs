//! Remote run actions: stop, retry, answer or approve a plan, for a run that another
//! chat holds (contract §7.2, "Remote run actions").
//!
//! Only ADLC's confirmation page confirms these actions. The page binds the
//! requesting chat, the exact action and a snapshot of the run. The click is
//! checked again under the run lock and acts once through the existing paths.
use crate::leader_answer::LeaderMark;
use crate::{
    confirm::state_digest,
    git::Repo,
    refusal::Refusal,
    state::{self, Ancestry, RunState, RunStatus},
};
use serde_json::{Value, json};
use std::path::PathBuf;

pub(crate) const KIND: &str = "remote-run";
const BOUND: &str = "What the click does (checked again before it acts):";
const PARAMS: [&str; 6] = ["run", "action", "question", "answer", "reply", "commonDir"];
const ANSWER_LIMIT: usize = 2000;

/// What a request shows and binds.
pub(crate) struct Prepared {
    pub detail: String,
    pub yes: &'static str,
    pub no: &'static str,
    pub params: Value,
    pub run: String,
    pub snapshot: String,
    pub binding: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Stop,
    Answer,
    Retry,
    Approve,
}

impl Action {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "stop" => Some(Self::Stop),
            "answer" => Some(Self::Answer),
            "retry" => Some(Self::Retry),
            "approve" => Some(Self::Approve),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Answer => "answer",
            Self::Retry => "retry",
            Self::Approve => "approve",
        }
    }
}

/// Shows text on one line: line breaks and other control characters become escapes. Then the
/// terminal escape of approval prompts shows every other hidden, format or bidirectional
/// character as an escape too.
pub(crate) fn one_line(text: &str) -> String {
    crate::remote_decision::escaped(&line_breaks_escaped(text))
}

fn line_breaks_escaped(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' => shown.push_str("\\n"),
            '\r' => shown.push_str("\\r"),
            '\t' => shown.push_str("\\t"),
            c if c.is_control()
                || matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}') =>
            {
                shown.push_str(&format!("\\u{{{:04X}}}", u32::from(c)));
            }
            c => shown.push(c),
        }
    }
    shown
}

fn refused(code: &'static str, message: impl Into<String>, next: impl Into<String>) -> Refusal {
    Refusal::new(code, message, next)
}

fn bad(message: impl Into<String>) -> Refusal {
    refused(
        "bad-request",
        message,
        "Pass params.run with a run id from `adlc-next runs`, params.action as stop, answer, retry or approve, and for answer params.question and params.answer.",
    )
}

fn stale() -> Refusal {
    refused(
        "confirmation-stale",
        "The run, its question or its worktree changed after the confirmation was shown, so the owner's click did not act.",
        "From this chat, request a new confirmation with `confirm` kind remote-run, the same params, and show its page to the owner. Do not call `next` for this: it moves the run.",
    )
    .explained_in_chat()
}

/// Mirrors the question kinds whose `stop` answer ends the run in `record_answer`.
/// They must use the stop path, which checks and restores a leftover mutant.
pub(crate) fn stop_ends_run(id: &str) -> bool {
    id.starts_with(crate::engine::HANDOVER_PREFIX)
        || id.starts_with("not-run-")
        || id.starts_with(crate::advisory_step::QUESTION_PREFIX)
        || id == "pull-request-merged"
        || id == crate::named_issue::QUESTION
        || crate::links::is_mcp_question(id)
        || crate::links::hosts::is_question(id)
        || crate::run_models::is_question(id)
}

fn approval_session(repo: &Repo, st: &RunState, session: &str) -> Result<(), Refusal> {
    if top_level(repo, session)
        && state::is_self_or_ancestor(&repo.common_dir, &st.session, session)
    {
        Ok(())
    } else {
        Err(refused(
            "confirmation-session",
            "Only the run holder or a checked ancestor can approve this plan.",
            "Request approval in the holder's top-level chat or its leader chat.",
        ))
    }
}

/// A recommendation change needs the same forwarded page proof as an approval.
fn recommendation_session(repo: &Repo, st: &RunState, session: &str) -> Result<(), Refusal> {
    approval_session(repo, st, session)?;
    if crate::engine::no_approve_action(st) {
        return Err(refused(
            "confirmation-unavailable",
            "This run's harness does not forward proof for a remote approval page.",
            "Use the holder's native approval prompt when available; otherwise leave the decision pending.",
        ));
    }
    Ok(())
}

/// Page approvals are chat approvals, not signed remote decisions. Read only the run's
/// trusted base and refuse when the gate would require a remote signature.
/// A leader approval forwards no page proof, so `leader` skips the harness check; every other
/// check holds.
fn approval_policy(repo: &Repo, st: &RunState, leader: bool) -> Result<(), Refusal> {
    if !leader && crate::engine::no_approve_action(st) {
        return Err(refused(
            "confirmation-unavailable",
            "This run's harness does not forward proof for a remote approval page.",
            "Use the holder's native approval prompt or the owner's remote-decision route.",
        ));
    }
    let base = crate::signals::trusted_run_base(repo, st)?.ok_or_else(|| {
        refused(
            "approval-policy",
            "Cannot read the run's trusted base, so the page cannot approve the plan.",
            "Restore the run base and request approval again.",
        )
    })?;
    let policy = adlc_gate::policy::BasePolicy::read(&repo.top, &base, None).map_err(|error| {
        refused(
            "approval-policy",
            format!("Cannot read the run's trusted policy: {}", error.message),
            error.next,
        )
    })?;
    if policy
        .human_gates
        .is_some_and(|gates| gates.remote_approval_required || gates.owner_countersign_required)
    {
        return Err(refused(
            "person-remote-required",
            "The run base requires a signed remote approval, so this page cannot approve the plan.",
            "Ask the owner to use the remote-decision approval page in their own clone or adlc-next approve --remote.",
        ));
    }
    Ok(())
}

fn session_refusal() -> Refusal {
    refused(
        "confirmation-session",
        "Only a top-level chat can request or confirm a remote run action, and only the chat that requested it can confirm it.",
        "Request the confirmation in a top-level chat and answer its page there.",
    )
}

/// The requesting chat must be a reported top-level session.
pub(crate) fn top_level(repo: &Repo, session: &str) -> bool {
    matches!(
        state::ancestry_checked(&repo.common_dir, session),
        Ok(Ancestry::Root)
    )
}

/// The repository of the worktree that has the run's branch checked out, for a request from
/// another checkout of the same Git common folder. A request already on the run's branch uses
/// its own repository.
pub(crate) fn target_worktree(repo: &Repo, st: &RunState) -> Result<Repo, Refusal> {
    if repo.branch.is_some() && repo.branch == st.branch {
        return Ok(repo.clone());
    }
    worktree(repo, st)?.ok_or_else(|| {
        refused(
            "remote-worktree-missing",
            "The worktree that has the run's branch checked out is missing.",
            "Check out the run's branch in a worktree again, then call status.",
        )
    })
}

/// The worktree that has the run's branch checked out. `None` when no worktree
/// has it. More than one, or a worktree that is not of this repository, refuses.
pub(crate) fn worktree(repo: &Repo, st: &RunState) -> Result<Option<Repo>, Refusal> {
    let Some(branch) = st.branch.as_deref() else {
        return Ok(None);
    };
    let found: Vec<PathBuf> = crate::dashboard::worktrees(&repo.common_dir)
        .into_iter()
        .filter(|(_, b)| b.as_deref() == Some(branch))
        .map(|(path, _)| path)
        .collect();
    let path = match found.as_slice() {
        [] => return Ok(None),
        [path] => path,
        _ => {
            return Err(refused(
                "remote-worktree-ambiguous",
                format!("More than one worktree has branch `{branch}`."),
                "Remove the extra worktree, then request the confirmation again.",
            ));
        }
    };
    let changed = || {
        refused(
            "remote-worktree-changed",
            format!("The worktree for branch `{branch}` does not match the run."),
            "Check the worktree with git worktree list, then request the confirmation again.",
        )
    };
    let target = crate::git::discover(path).map_err(|_| changed())?;
    let same_common = match (
        target.common_dir.canonicalize(),
        repo.common_dir.canonicalize(),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if !same_common || target.branch.as_deref() != Some(branch) {
        return Err(changed());
    }
    Ok(Some(target))
}

fn require_open(st: &RunState) -> Result<(), Refusal> {
    match st.status {
        RunStatus::Open => Ok(()),
        RunStatus::Finished => Err(refused(
            "run-finished",
            "The run has finished.",
            "Start a new run if needed.",
        )),
        RunStatus::Stopped => Err(refused(
            "run-stopped",
            "The run is already stopped.",
            crate::resume::stopped_next(st),
        )),
    }
}

/// A listed owner wait, or one of ADLC's planning questions.
fn known_question(repo: &Repo, st: &RunState, id: &str) -> Result<bool, Refusal> {
    let digest_id = |prefix: &str| {
        id.strip_prefix(prefix).is_some_and(|rest| {
            rest.len() == 12 && rest.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
    };
    if id.starts_with("approval-") || id.starts_with("change-") {
        return Ok(digest_id("approval-") || digest_id("change-"));
    }
    if id == crate::named_issue::QUESTION
        || id == crate::test_command::QUESTION
        || id == crate::pull_request_step::DESCRIPTION_QUESTION
        || crate::links::is_question(id)
        || crate::links::is_mcp_question(id)
        || crate::links::hosts::is_question(id)
        || crate::run_models::is_question(id)
    {
        return Ok(true);
    }
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let engine = crate::cli_support::engine_for(repo.top.clone())?;
    engine.table.check_binding(&dir)?;
    let steps = crate::signals::ids(&dir, &engine.table)?;
    let at = crate::owner_waits::at(&steps, st.open).unwrap_or(crate::owner_waits::At {
        open: steps.get(st.open).map(String::as_str),
        reopened: false,
    });
    Ok(crate::owner_waits::pattern(
        id,
        &steps,
        at,
        None,
        adlc_packs::config::OnFailureSetting::Flag,
    )
    .is_some())
}

/// The selected recommendation, when this answer replaces it rather than an open question.
fn selected_recommendation<'a>(
    st: &'a RunState,
    question: Option<&state::Question>,
) -> Option<&'a state::Answer> {
    let id = &question?.id;
    st.answers
        .iter()
        .find(|answer| answer.question == *id && answer.by == state::AnswerBy::Recommended)
}

/// The question that the action names, checked against the open questions.
/// With `leader`, a planner question that the agent asked takes a leader answer here: its page
/// exists so that the owner never confirms agent-provided text, and a leader answer is never
/// the owner's.
fn target_question<'a>(
    repo: &Repo,
    st: &'a RunState,
    action: Action,
    question: Option<&str>,
    leader: bool,
) -> Result<Option<&'a state::Question>, Refusal> {
    let unsupported = |id: &str| {
        refused(
            "remote-question-unsupported",
            format!("Question `{id}` cannot be answered from another chat."),
            "List the run's open questions again. Use its offered answer or confirmation route for a recognized question.",
        )
    };
    match action {
        Action::Stop => Ok(None),
        Action::Approve => {
            let mut open = st
                .questions
                .iter()
                .filter(|q| q.id.starts_with("approval-"));
            let found = open.next().ok_or_else(|| {
                refused(
                    "no-open-approval",
                    "There is no open plan approval.",
                    "Continue the run until it asks for plan approval.",
                )
            })?;
            if open.next().is_some() || question.is_some_and(|id| id != found.id) {
                return Err(stale());
            }
            Ok(Some(found))
        }
        Action::Answer => {
            let id = question.ok_or_else(|| bad("A remote answer needs params.question."))?;
            // A recommended answer is no longer an open question, but remains changeable
            // at the first approval and during its change round.
            if st
                .answers
                .iter()
                .any(|a| a.question == id && a.by == state::AnswerBy::Recommended)
            {
                if st.recommended_frozen {
                    return Err(crate::recommended::final_refusal(id));
                }
                let dir = state::run_dir(&repo.common_dir, &st.run);
                if state::step_id(&dir, st.open).as_deref() != Some("plan-approval")
                    || (!st.questions.iter().any(|q| q.id.starts_with("approval-"))
                        && st.recommended_changes.is_empty())
                {
                    return Err(refused(
                        "unknown-question",
                        format!("Question `{id}` is not open in run {}.", st.run),
                        "List the runs again with `adlc-next runs` to see the open questions.",
                    ));
                }
                let found = st.planning_questions.get(id).ok_or_else(|| {
                    refused(
                        "unknown-question",
                        format!("Question `{id}` is not open in run {}.", st.run),
                        "List the runs again with `adlc-next runs` to see the open questions.",
                    )
                })?;
                if !leader && crate::agent_question::marked(st, found) {
                    return Err(refused(
                        "confirmation-required",
                        format!("Question `{id}` needs its own confirmation page."),
                        "Request confirm with kind agent-question for this question.",
                    ));
                }
                return Ok(Some(found));
            }
            let found = st.questions.iter().find(|q| q.id == id).ok_or_else(|| {
                refused(
                    "unknown-question",
                    format!("There is no open question `{id}`."),
                    "List the runs again with `adlc-next runs` to see the open questions.",
                )
            })?;
            if !known_question(repo, st, id)? {
                return Err(unsupported(id));
            }
            // Marked planner questions need their own page, which lets the owner
            // choose or type an answer instead of confirming agent-provided text.
            if !leader && crate::agent_question::marked(st, found) {
                return Err(refused(
                    "confirmation-required",
                    format!("Question `{id}` needs its own confirmation page."),
                    "Request confirm with kind agent-question for this question.",
                ));
            }
            if st
                .answers
                .iter()
                .any(|answer| answer.question == id && answer.by != state::AnswerBy::Owner)
            {
                return Err(refused(
                    "confirmation-required",
                    format!("Question `{id}` already has an answer that the owner did not give."),
                    "Ask the owner to answer the question in the run's chat.",
                ));
            }
            Ok(Some(found))
        }
        Action::Retry => {
            let offers_retry = |q: &&state::Question| {
                q.id.starts_with(crate::engine::HANDOVER_PREFIX)
                    && q.options
                        .iter()
                        .any(|o| o.trim().eq_ignore_ascii_case("retry"))
            };
            let offered: Vec<&state::Question> = st.questions.iter().filter(offers_retry).collect();
            match (question, offered.as_slice()) {
                (Some(id), _) => {
                    if !known_question(repo, st, id)? {
                        return Err(unsupported(id));
                    }
                    if !st.questions.iter().any(|q| q.id == id) {
                        return Err(refused(
                            "unknown-question",
                            format!("Question `{id}` is not open in run {}.", st.run),
                            "List the runs again with `adlc-next runs` to see the open questions.",
                        ));
                    }
                    offered.iter().find(|q| q.id == id).copied().map(Some).ok_or_else(|| refused(
                        "remote-action",
                        format!("Question `{id}` does not offer retry."),
                        "List the runs again with `adlc-next runs` and choose an offered action.",
                    ))
                }
                (None, [one]) => {
                    if !known_question(repo, st, &one.id)? {
                        return Err(unsupported(&one.id));
                    }
                    Ok(Some(one))
                }
                (None, []) => Err(refused(
                    "remote-action",
                    "The run offers no retry.",
                    "List the runs again with `adlc-next runs` to see what the run waits for.",
                )),
                (None, _) => Err(bad(
                    "The run offers more than one retry. Pass the handover id in params.question.",
                )),
            }
        }
    }
}

/// The digest of everything the page shows about the action and its target.
fn binding(
    action: Action,
    st: &RunState,
    question: Option<&state::Question>,
    answer: Option<&str>,
    reply: Option<&str>,
    worktree: Option<&Repo>,
    approval: Option<&str>,
) -> String {
    let value = json!({
        "action": action.as_str(),
        "run": st.run,
        "holder": st.session,
        "branch": st.branch,
        "question": question.map(|q| json!({"id":q.id,"text":q.text,"options":q.options})),
        "answer": answer,
        "reply": reply,
        "worktree": worktree.map(|w| w.top.to_string_lossy().into_owned()),
        "approval": approval,
    });
    adlc_evidence::sha256(&serde_json::to_vec(&value).expect("binding serializes"))
}

/// The exact plan and notices shown, tied to the covered digest and open question.
fn approval_content(
    repo: &Repo,
    st: &RunState,
    question: &state::Question,
) -> Result<(String, String), Refusal> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    if state::step_id(&dir, st.open).as_deref() != Some("plan-approval") {
        return Err(stale());
    }
    let covered = crate::planning::covered_plan(&repo.top, &st.run)?;
    let digest = covered.hash();
    if question.id != format!("approval-{}", &digest[7..19]) {
        return Err(stale());
    }
    let text = crate::approve::covered_text(&covered) + &crate::approve::prompt_notices(repo, st)?;
    Ok((text, digest))
}

fn approval_binding(content: &(String, String)) -> String {
    adlc_evidence::sha256(&serde_json::to_vec(content).expect("approval serializes"))
}

/// Keep every plan and notice line in the page body, even when it looks like a
/// confirmation reference or run field. The page renderer moves those to its footer.
fn approval_shown(text: &str) -> String {
    crate::approve::terminal_text(text)
        .split('\n')
        .map(|line| format!("| {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

struct Parsed<'a> {
    run: &'a str,
    action: Action,
    question: Option<&'a str>,
    answer: Option<&'a str>,
    reply: Option<&'a str>,
}

fn parse(params: &Value) -> Result<Parsed<'_>, Refusal> {
    let object = params
        .as_object()
        .ok_or_else(|| bad("Confirmation params must be an object."))?;
    if let Some(key) = object.keys().find(|key| !PARAMS.contains(&key.as_str())) {
        return Err(bad(format!("params.{key} is not a remote-run field.")));
    }
    let text = |key: &str| -> Result<Option<&str>, Refusal> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) if !text.trim().is_empty() => Ok(Some(text.as_str())),
            Some(_) => Err(bad(format!("params.{key} must be nonblank text."))),
        }
    };
    let run = text("run")?
        .filter(|run| crate::ids::is_ticket_id(run))
        .ok_or_else(|| bad("A remote run action needs a valid run id in params.run."))?;
    let action = text("action")?
        .and_then(Action::parse)
        .ok_or_else(|| bad("params.action must be stop, answer, retry or approve."))?;
    let question = text("question")?;
    let answer = text("answer")?;
    let reply = text("reply")?;
    match action {
        Action::Stop if question.is_some() || answer.is_some() || reply.is_some() => {
            return Err(bad("A remote stop takes no question or answer."));
        }
        Action::Retry | Action::Approve if answer.is_some() || reply.is_some() => {
            return Err(bad("A remote retry or approval takes no answer or reply."));
        }
        Action::Answer if answer.is_none() => {
            return Err(bad("A remote answer needs params.answer."));
        }
        _ => {}
    }
    if answer.is_some_and(|answer| answer.chars().count() > ANSWER_LIMIT) {
        return Err(bad("params.answer is longer than 2000 characters."));
    }
    if reply.is_some_and(|reply| reply.chars().count() > ANSWER_LIMIT) {
        return Err(bad("params.reply is longer than 2000 characters."));
    }
    Ok(Parsed {
        run,
        action,
        question,
        answer,
        reply,
    })
}

/// Checks and describes a remote run action. Nothing is acted on here.
pub(crate) fn request(
    repo: &Repo,
    params: &Value,
    reason: &str,
    session: &str,
) -> Result<Prepared, Refusal> {
    request_as(repo, params, reason, session, false)
}

/// [`request`]. With `leader`, the action is a leader answer: no page is shown.
fn request_as(
    repo: &Repo,
    params: &Value,
    reason: &str,
    session: &str,
    leader: bool,
) -> Result<Prepared, Refusal> {
    let parsed = parse(params)?;
    if let Some(common) = params.get("commonDir") {
        let same = common
            .as_str()
            .and_then(|path| std::path::Path::new(path).canonicalize().ok())
            .zip(repo.common_dir.canonicalize().ok())
            .is_some_and(|(a, b)| a == b);
        if !same {
            return Err(refused(
                "remote-repository",
                "The run belongs to another repository.",
                "Request the confirmation in a chat of the run's repository.",
            ));
        }
    }
    if !top_level(repo, session) {
        return Err(session_refusal());
    }
    let st = state::load(&repo.common_dir, parsed.run)?;
    if st.eval {
        return Err(crate::approve::eval_refusal());
    }
    require_open(&st)?;
    if parsed.action == Action::Approve {
        approval_session(repo, &st, session)?;
    }
    let question = target_question(repo, &st, parsed.action, parsed.question, leader)?;
    let selected = if parsed.action == Action::Answer {
        selected_recommendation(&st, question)
    } else {
        None
    };
    if selected.is_some() {
        recommendation_session(repo, &st, session)?;
    }
    let answer = match (parsed.action, question) {
        (Action::Answer, Some(question)) => {
            let text = parsed.answer.expect("checked in parse");
            if let Some(step) = question.id.strip_prefix(crate::engine::HANDOVER_PREFIX)
                && crate::second_opinion_step::review_like(step)
                && adlc_review::step::OwnerDecision::parse(text).is_some()
            {
                return Err(refused(
                    "person-answer-required",
                    format!(
                        "Only the owner can accept or restart {step} on its confirmation page."
                    ),
                    crate::second_opinion_step::owner_only_next(step),
                ));
            }
            let chosen = crate::engine::Engine::check_answer_options(question, text)?.text;
            if selected.is_some_and(|selected| selected.text == chosen) {
                return Err(refused(
                    "remote-action",
                    "This option is already selected in the plan.",
                    "Use the plan approval page to accept the selected answers, or choose another option.",
                ));
            }
            crate::answer_choice::check_reply(question, &chosen, parsed.reply)?;
            crate::advisory_step::check_answer(&question.id, &chosen, parsed.reply)?;
            if question.id.starts_with("approval-") && !chosen.trim().eq_ignore_ascii_case("change")
            {
                return Err(refused(
                    "person-approval-required",
                    "A regular answer cannot approve a plan.",
                    "Use remote-run action approve for a real approval click, or answer change to request changes.",
                ));
            }
            if chosen.trim().eq_ignore_ascii_case("stop") && stop_ends_run(&question.id) {
                return Err(refused(
                    "remote-action",
                    "Use the remote stop action to stop the run.",
                    "Request kind remote-run with action stop so ADLC can restore any leftover mutant.",
                ));
            }
            Some(chosen)
        }
        _ => None,
    };
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let target = worktree(repo, &st)?;
    let branch = one_line(st.branch.as_deref().unwrap_or("(detached)"));
    if parsed.action != Action::Stop && target.is_none() {
        return Err(refused(
            "remote-worktree-missing",
            format!("No worktree has the run's branch `{branch}` checked out."),
            format!("Check out `{branch}` in a worktree, then request the confirmation again."),
        ));
    }
    if parsed.action == Action::Stop {
        // Refuse before the owner confirms when a mutant cannot be restored.
        crate::mutant_leftover::check_stop(repo, &st, &dir)?;
    }
    let approval = if parsed.action == Action::Approve {
        let target = target.as_ref().ok_or_else(stale)?;
        let _lock = crate::approve::lock_for_approval(&dir)?;
        let current = state::load(&repo.common_dir, parsed.run)?;
        approval_session(repo, &current, session)?;
        approval_policy(target, &current, leader)?;
        if state_digest(&current) != state_digest(&st)
            || worktree(repo, &current)?.as_ref().map(|w| &w.top) != Some(&target.top)
        {
            return Err(stale());
        }
        let content = approval_content(target, &current, question.expect("approval question"))?;
        crate::approve::preflight(target, &current)?;
        let covered = crate::planning::covered_plan(&target.top, &current.run)?;
        if crate::team_review::applies(target, &current, &covered)? {
            let skip = current.team_review_skip.as_deref() == Some(covered.hash().as_str());
            if let Some(review) =
                crate::team_review::refresh(target, &current, &covered, skip, || {})?
                && review.blocks_approval()
            {
                return Err(review.refusal());
            }
        }
        Some(content)
    } else {
        None
    };
    let recommendation_plan = if selected.is_some() {
        Some(
            crate::planning::covered_plan(&target.as_ref().ok_or_else(stale)?.top, &st.run)?.hash(),
        )
    } else {
        None
    };
    let step = state::step_id(&dir, st.open).unwrap_or_else(|| "(unknown)".into());
    let waiting = serde_json::to_value(st.waiting_for).expect("serializable waitingFor");
    let folder = target.as_ref().map_or_else(
        || "(no worktree has this branch)".to_string(),
        |target| one_line(&target.top.display().to_string()),
    );
    // Agent-written text (reason, request, question, options, answer, branch and worktree)
    // stays on one line each, so it cannot draw a fake field. The bound facts come first
    // under a fixed header; the agent's reason comes after them.
    let mut detail = format!(
        "{BOUND}\nAction: {}\nRun: {}\nIssue: {}\nRepository: {}\nBranch: {branch}\nWorktree: {folder}\nStep: {step}\nWaiting for: {}\nRequest: {}\nHolder chat: {}\n\nReason: {}\n",
        parsed.action.as_str(),
        st.run,
        one_line(
            st.named_issue
                .as_ref()
                .map_or("(none saved)", |issue| issue.reference.as_str())
        ),
        repo.common_dir.display(),
        waiting.as_str().unwrap_or("(unknown)"),
        one_line(&st.request),
        one_line(&st.session),
        one_line(reason),
    );
    if let Some(question) = question.filter(|_| parsed.action != Action::Approve) {
        detail.push_str(&format!(
            "Question {}: {}\nOptions: {}\n",
            question.id,
            one_line(&question.text),
            if question.options.is_empty() {
                "(free text)".to_string()
            } else {
                question
                    .options
                    .iter()
                    .map(|option| one_line(option))
                    .collect::<Vec<_>>()
                    .join(" | ")
            }
        ));
    }
    if let Some(selected) = selected {
        detail.push_str(&format!(
            "Selected answer in the plan: {}\n",
            one_line(&selected.text)
        ));
    }
    if let Some(reply) = parsed.reply {
        detail.push_str(&format!("Owner's reply: {}\n", one_line(reply)));
    }
    let (yes, no, effect) = match parsed.action {
        Action::Stop => (
            "Yes, stop this run",
            "Keep the run going",
            "Stopping clears pending questions. It keeps commits and the run folder, and certifies nothing. The owner can resume the run later, on ADLC's page in a chat or in a terminal. It does not end an agent that is already running in the holder chat.".to_string(),
        ),
        Action::Answer => (
            "Yes, send this answer",
            "Do not answer",
            format!(
                "Answer: {}\n{}",
                one_line(answer.as_deref().unwrap_or_default()),
                if selected.is_some() {
                    "ADLC records this answer as yours. The planner changes the plan. Nothing is signed."
                } else {
                    "ADLC records this answer as yours. The holder chat continues the run."
                }
            ),
        ),
        Action::Approve => {
            let (text, digest) = approval.as_ref().expect("approval content");
            let shown = approval_shown(text);
            (
                "Yes, approve this plan",
                "Do not approve",
                format!("Covered plan and notices:\nEach covered line starts with |.\n{shown}\nEnd of covered plan and notices.\nPlan digest: {digest}\nApproving signs this plan as the owner. The holder chat continues the run."),
            )
        }
        Action::Retry => (
            "Yes, retry this step",
            "Do not retry",
            "Retrying clears the step's failed tries and nudges. The holder chat continues the run."
                .to_string(),
        ),
    };
    detail.push_str(&format!(
        "{effect}\nThis page acts once, only for this chat. It does not move the run to this chat."
    ));
    let mut canonical = json!({"run": st.run, "action": parsed.action.as_str()});
    if let Some(question) = question {
        canonical["question"] = json!(question.id);
    }
    if let Some(answer) = &answer {
        canonical["answer"] = json!(answer);
    }
    if let Some(reply) = parsed.reply {
        canonical["reply"] = json!(reply);
    }
    Ok(Prepared {
        detail,
        yes,
        no,
        params: canonical,
        run: st.run.clone(),
        snapshot: state_digest(&st),
        binding: binding(
            parsed.action,
            &st,
            question,
            answer.as_deref(),
            parsed.reply,
            target.as_ref(),
            approval
                .as_ref()
                .map(approval_binding)
                .or(recommendation_plan)
                .as_deref(),
        ),
    })
}

/// Only the requesting top-level chat may answer its own page.
pub(crate) fn allowed(repo: &Repo, pending: &Value, answerer: &str) -> bool {
    pending["session"].as_str() == Some(answerer) && top_level(repo, answerer)
}

/// The checks that must hold under the run lock, just before the action.
/// With `leader`, the action is a leader answer: no page was shown, so the leader's
/// authorization is checked again in place of the page's generation and the away setting.
fn recheck(
    repo: &Repo,
    pending: &Value,
    answerer: &str,
    st: &RunState,
    target: Option<&Repo>,
    leader: Option<&LeaderMark>,
) -> Result<(), Refusal> {
    if leader.is_none() {
        crate::confirm::away_off()?;
    }
    if st.eval {
        return Err(crate::approve::eval_refusal());
    }
    if !allowed(repo, pending, answerer) {
        return Err(session_refusal());
    }
    if let Some(mark) = leader {
        if mark.session != answerer {
            return Err(stale());
        }
        crate::leader_answer::authorize(repo, st, &mark.session, true)?;
        // The wait rules again, under the lock: the open step may have moved.
        let params = &pending["params"];
        let action = parse(params).map_err(|_| stale())?.action;
        match params["question"].as_str() {
            Some(question) => {
                let choice = params["answer"].as_str().unwrap_or(action.as_str());
                let step = state::step_id(&state::run_dir(&repo.common_dir, &st.run), st.open);
                crate::leader_answer::check_wait(question, choice, step.as_deref())?;
            }
            None if action != Action::Stop => return Err(stale()),
            None => {}
        }
    }
    require_open(st)?;
    let parsed = parse(&pending["params"]).map_err(|_| stale())?;
    // A stop is safe in any open state, so the run's other changes do not make it stale: the
    // child keeps working while the owner reads the page. The holder, branch and worktree stay
    // bound below.
    if st.run != parsed.run
        || pending["run"].as_str() != Some(parsed.run)
        || (parsed.action != Action::Stop
            && pending["snapshot"].as_str() != Some(state_digest(st).as_str()))
    {
        return Err(stale());
    }
    if parsed.action == Action::Approve {
        approval_session(repo, st, answerer)?;
        approval_policy(target.ok_or_else(stale)?, st, leader.is_some())?;
    }
    let question = target_question(repo, st, parsed.action, parsed.question, leader.is_some())
        .map_err(|_| stale())?;
    let selected =
        parsed.action == Action::Answer && selected_recommendation(st, question).is_some();
    if selected {
        recommendation_session(repo, st, answerer)?;
    }
    let approval = if parsed.action == Action::Approve {
        Some(approval_binding(
            &approval_content(target.ok_or_else(stale)?, st, question.ok_or_else(stale)?)
                .map_err(|_| stale())?,
        ))
    } else if selected {
        Some(
            crate::planning::covered_plan(&target.ok_or_else(stale)?.top, &st.run)
                .map_err(|_| stale())?
                .hash(),
        )
    } else {
        None
    };
    if pending["binding"].as_str()
        != Some(
            binding(
                parsed.action,
                st,
                question,
                parsed.answer,
                parsed.reply,
                target,
                approval.as_deref(),
            )
            .as_str(),
        )
    {
        return Err(stale());
    }
    // Look for the worktree again under the lock: a worktree added, moved or
    // removed since the page was answered makes the page stale.
    let current = worktree(repo, st).map_err(|_| stale())?;
    if current.as_ref().map(|w| &w.top) != target.map(|w| &w.top) {
        return Err(stale());
    }
    match leader {
        Some(_) => Ok(()),
        None => crate::confirm::check_generation(repo, pending),
    }
}

/// Consent was consumed by `confirm` only after the owner's nonce-bound click.
struct ApprovalConfirm<'a> {
    repo: &'a Repo,
    target: &'a Repo,
    pending: &'a Value,
    answerer: &'a str,
    leader: Option<&'a LeaderMark>,
}

impl crate::approve::Confirm for ApprovalConfirm<'_> {
    fn confirm(&mut self, text: &str, digest: &str) -> bool {
        let Some(run) = self.pending["run"].as_str() else {
            return false;
        };
        let Ok(st) = state::load(&self.repo.common_dir, run) else {
            return false;
        };
        let Ok(Some(question)) = target_question(
            self.repo,
            &st,
            Action::Approve,
            self.pending["params"]["question"].as_str(),
            self.leader.is_some(),
        ) else {
            return false;
        };
        recheck(
            self.repo,
            self.pending,
            self.answerer,
            &st,
            Some(self.target),
            self.leader,
        )
        .is_ok()
            && approval_content(self.target, &st, question)
                .is_ok_and(|content| content.0 == text && content.1 == digest)
    }

    fn recheck(
        &self,
        st: &RunState,
        covered: &adlc_ticket::approval::Covered,
    ) -> Result<(), Refusal> {
        recheck(
            self.repo,
            self.pending,
            self.answerer,
            st,
            Some(self.target),
            self.leader,
        )?;
        let question = target_question(
            self.repo,
            st,
            Action::Approve,
            self.pending["params"]["question"].as_str(),
            self.leader.is_some(),
        )?
        .ok_or_else(stale)?;
        if approval_content(self.target, st, question)?.1 != covered.hash() {
            return Err(stale());
        }
        Ok(())
    }

    fn before_sign(&self, st: &RunState, question: &str) -> Result<(), Refusal> {
        if self.pending["params"]["question"].as_str() != Some(question) {
            return Err(stale());
        }
        recheck(
            self.repo,
            self.pending,
            self.answerer,
            st,
            Some(self.target),
            self.leader,
        )
    }
}

/// Acts on a confirmed page, once. The confirmation record is already removed.
pub(crate) fn confirmed(repo: &Repo, pending: &Value, answerer: &str) -> Result<Value, Refusal> {
    confirmed_as(repo, pending, answerer, None)
}

/// A leader answer (contract §12, "Leader answers"): the same checks as a page request, then
/// the same action, recorded as the leader's. A plan approval is signed `Adlc-Actor: leader`,
/// never as a person's. `params` are the remote run params of the ask block's `leaderCall`.
pub(crate) fn leader_act(repo: &Repo, params: &Value, mark: &LeaderMark) -> Result<Value, Refusal> {
    let parsed = parse(params)?;
    if parsed.reply.is_some() {
        return Err(bad(
            "A leader answer takes no params.reply: reply holds only the owner's own words.",
        ));
    }
    let st = state::load(&repo.common_dir, parsed.run)?;
    if parsed.action == Action::Answer
        && let Some(id) = parsed.question
        && st
            .answers
            .iter()
            .any(|a| a.question == id && a.by == state::AnswerBy::Recommended)
    {
        return Err(crate::leader_answer::not_allowed(
            "change a recommended answer of the plan",
        ));
    }
    let prepared = request_as(repo, params, &mark.reason, &mark.session, true)?;
    if let Some(question) = prepared.params["question"].as_str() {
        let choice = prepared.params["answer"]
            .as_str()
            .unwrap_or(parsed.action.as_str());
        let step = state::step_id(&state::run_dir(&repo.common_dir, &st.run), st.open);
        crate::leader_answer::check_wait(question, choice, step.as_deref())?;
    }
    let pending = json!({
        "session": mark.session,
        "run": prepared.run,
        "snapshot": prepared.snapshot,
        "binding": prepared.binding,
        "params": prepared.params,
    });
    confirmed_as(repo, &pending, &mark.session, Some(mark))
}

fn confirmed_as(
    repo: &Repo,
    pending: &Value,
    answerer: &str,
    leader: Option<&LeaderMark>,
) -> Result<Value, Refusal> {
    // The serving process refuses confirm in eval mode; check here too, so the
    // action does not depend on how the page answer arrived.
    if crate::eval::process_env().is_some() {
        return Err(crate::approve::eval_refusal());
    }
    let parsed = parse(&pending["params"]).map_err(|_| stale())?;
    let st = state::load(&repo.common_dir, parsed.run)?;
    let target = worktree(repo, &st).map_err(|_| stale())?;
    let dir = state::run_dir(&repo.common_dir, parsed.run);
    // The snapshot binds the holder, so the logged holder is the one the action keeps.
    let request = |op: &str| {
        let mut request = json!({"op":op,"session":answerer,"holder":st.session,"run":parsed.run,"source":"remote-page","kind":KIND});
        if let Some(mark) = leader {
            request["source"] = json!(crate::leader_answer::OP);
            request["reason"] = json!(mark.reason);
        }
        if let Some(question) = parsed.question {
            request["question"] = json!(question);
        }
        if let Some(reply) = parsed.reply {
            request["reply"] = json!(reply);
        }
        request
    };
    let mut reply = match parsed.action {
        Action::Stop => {
            let mut check =
                |st: &RunState| recheck(repo, pending, answerer, st, target.as_ref(), leader);
            crate::stop::stop_confirmed(
                repo,
                &dir,
                parsed.run,
                None,
                crate::stop::StopSource::Remote {
                    session: answerer,
                    check: &mut check,
                    leader,
                },
            )?
        }
        Action::Approve => {
            let target = target.as_ref().ok_or_else(stale)?;
            // The click is already complete, so keep the run locked from the first
            // recheck through signing. Otherwise approve_signed could take its retry
            // publication path after another actor closed this question.
            let lock = crate::approve::lock_for_approval(&dir)?;
            let current = state::load(&repo.common_dir, parsed.run)?;
            recheck(repo, pending, answerer, &current, Some(target), leader)?;
            let mut confirm = ApprovalConfirm {
                repo,
                target,
                pending,
                answerer,
                leader,
            };
            let source = match leader {
                Some(mark) => crate::approve::Source::Leader { mark },
                None => crate::approve::Source::Chat,
            };
            let token = state::borrow_run_lock(&dir, &lock);
            let signed = state::with_borrowed_run_lock(token, || {
                crate::approve::approve_signed(target, parsed.run, source, &mut confirm)
            })?;
            let saved = state::load(&repo.common_dir, parsed.run).map_err(|error| refused(
                error.code,
                format!("The approval is signed in commit {}, but the run state could not be read: {}", signed.commit, error.message),
                "Do not approve again. Inspect the run state, then let the holder continue.",
            ))?;
            let mut summary = json!({
                "ok": true, "run": parsed.run, "action": "approve", "question": parsed.question,
                "answer": "approve", "commit": signed.commit, "status": saved.status,
                "waitingFor": saved.waiting_for,
                "openQuestions": saved.questions.iter().map(|q| q.id.clone()).collect::<Vec<_>>(),
                "holder": {"session": saved.session, "scheduledWake": saved.turn_wakes.contains_key(&saved.session)}
            });
            if let Some(refusal) = signed.unpublished {
                summary["publicationWarning"] = json!(format!(
                    "The approval is signed, but publishing failed: {} {} Do not approve again; the holder must call done to publish it.",
                    refusal.message, refusal.next
                ));
            }
            summary
        }
        Action::Answer | Action::Retry => {
            let target = target.ok_or_else(stale)?;
            let question = match parsed.question {
                Some(question) => question,
                None => return Err(stale()),
            };
            let text = match parsed.action {
                Action::Answer => parsed.answer.ok_or_else(stale)?,
                _ => "retry",
            };
            let engine = crate::cli_support::engine_for(target.top.clone())?;
            let mut check =
                |st: &RunState| recheck(repo, pending, answerer, st, Some(&target), leader);
            let mut reply = engine.remote_answer_by(
                &target,
                parsed.run,
                question,
                text,
                &mut check,
                &request("answer"),
                leader,
            )?;
            reply["action"] = json!(parsed.action.as_str());
            reply
        }
    };
    let holder = &st.session;
    let scheduled = reply["holder"]["scheduledWake"] == true;
    let decider = if leader.is_some() {
        "leader chat"
    } else {
        "owner"
    };
    reply["text"] = json!(match parsed.action {
        Action::Stop if leader.is_some() => format!(
            "The leader chat stopped run {} in the owner's place; the run records the stop as the leader's, not the owner's. An agent that is already running in the holder chat is not ended; its next call refuses run-stopped.",
            parsed.run
        ),
        Action::Stop => format!(
            "The owner stopped run {}. An agent that is already running in the holder chat is not ended; its next call refuses run-stopped.",
            parsed.run
        ),
        _ if scheduled => format!(
            "The {decider}'s {} is recorded in run {}. A wake is scheduled for the holder chat {holder}; it may continue then. To continue now, send `continue` to that chat. Do not call next for this run here: it would move the run to this chat.",
            parsed.action.as_str(),
            parsed.run
        ),
        _ => format!(
            "The {decider}'s {} is recorded in run {}. ADLC cannot wake the holder chat {holder} from here. To continue, send `continue` to that chat. Do not call next for this run here: it would move the run to this chat.",
            parsed.action.as_str(),
            parsed.run
        ),
    });
    if let Some(warning) = reply["publicationWarning"].as_str() {
        reply["text"] = json!(format!(
            "{} {warning}",
            reply["text"].as_str().unwrap_or_default()
        ));
    }
    Ok(reply)
}
