//! Remote run actions: stop, an offered retry, or an answer to a current planner
//! question, for a run that another chat holds (contract §7.2, "Remote run actions").
//!
//! Only the core's confirmation page confirms these actions. The page binds the
//! requesting chat, the exact action and a snapshot of the run. The click is
//! checked again under the run lock and acts once through the existing paths.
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
const PARAMS: [&str; 5] = ["run", "action", "question", "answer", "commonDir"];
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
}

impl Action {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "stop" => Some(Self::Stop),
            "answer" => Some(Self::Answer),
            "retry" => Some(Self::Retry),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Answer => "answer",
            Self::Retry => "retry",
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
        "Pass params.run with a run id from `adlc-next runs`, params.action as stop, answer or retry, and for answer params.question and params.answer.",
    )
}

fn stale() -> Refusal {
    refused(
        "confirmation-stale",
        "The run, its question or its worktree changed after the confirmation was shown.",
        "List the runs again with `adlc-next runs`, then request a new confirmation with kind remote-run.",
    )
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
            "Start a new run if needed.",
        )),
    }
}

/// The question that the action names, checked against the open questions.
fn target_question<'a>(
    st: &'a RunState,
    action: Action,
    question: Option<&str>,
) -> Result<Option<&'a state::Question>, Refusal> {
    let unsupported = |id: &str| {
        refused(
            "remote-question-unsupported",
            format!("Question `{id}` cannot be answered from another chat."),
            "Answer it in the chat that holds the run. A remote answer covers open planner questions (D1, D2, …); a remote retry covers an open handover that offers retry.",
        )
    };
    match action {
        Action::Stop => Ok(None),
        Action::Answer => {
            let id = question.ok_or_else(|| bad("A remote answer needs params.question."))?;
            let found = st.questions.iter().find(|q| q.id == id).ok_or_else(|| {
                refused(
                    "unknown-question",
                    format!("There is no open question `{id}`."),
                    "List the runs again with `adlc-next runs` to see the open questions.",
                )
            })?;
            // Plan approval, handovers, review decisions and other owner moments
            // keep their own paths.
            if !crate::answer_choice::is_planner_question(id)
                || crate::agent_question::marked(st, found)
                || st
                    .answers
                    .iter()
                    .any(|answer| answer.question == id && answer.by != state::AnswerBy::Owner)
            {
                return Err(unsupported(id));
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
                (Some(id), _) => offered
                    .iter()
                    .find(|q| q.id == id)
                    .copied()
                    .map(Some)
                    .ok_or_else(|| unsupported(id)),
                (None, [one]) => Ok(Some(one)),
                (None, []) => Err(refused(
                    "remote-question-unsupported",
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
    worktree: Option<&Repo>,
) -> String {
    let value = json!({
        "action": action.as_str(),
        "run": st.run,
        "holder": st.session,
        "branch": st.branch,
        "question": question.map(|q| json!({"id":q.id,"text":q.text,"options":q.options})),
        "answer": answer,
        "worktree": worktree.map(|w| w.top.to_string_lossy().into_owned()),
    });
    adlc_evidence::sha256(&serde_json::to_vec(&value).expect("binding serializes"))
}

struct Parsed<'a> {
    run: &'a str,
    action: Action,
    question: Option<&'a str>,
    answer: Option<&'a str>,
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
        .ok_or_else(|| bad("params.action must be stop, answer or retry."))?;
    let question = text("question")?;
    let answer = text("answer")?;
    match action {
        Action::Stop if question.is_some() || answer.is_some() => {
            return Err(bad("A remote stop takes no question or answer."));
        }
        Action::Retry if answer.is_some() => {
            return Err(bad("A remote retry takes no answer."));
        }
        Action::Answer if answer.is_none() => {
            return Err(bad("A remote answer needs params.answer."));
        }
        _ => {}
    }
    if answer.is_some_and(|answer| answer.chars().count() > ANSWER_LIMIT) {
        return Err(bad("params.answer is longer than 2000 characters."));
    }
    Ok(Parsed {
        run,
        action,
        question,
        answer,
    })
}

/// Checks and describes a remote run action. Nothing is acted on here.
pub(crate) fn request(
    repo: &Repo,
    params: &Value,
    reason: &str,
    session: &str,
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
    let question = target_question(&st, parsed.action, parsed.question)?;
    let answer = match (parsed.action, question) {
        (Action::Answer, Some(question)) => {
            let text = parsed.answer.expect("checked in parse");
            Some(crate::engine::Engine::check_answer_options(question, text)?.text)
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
    if let Some(question) = question {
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
    let (yes, no, effect) = match parsed.action {
        Action::Stop => (
            "Yes, stop this run",
            "Keep the run going",
            "Stopping clears pending questions. It keeps commits and the run folder, and certifies nothing. It does not end an agent that is already running in the holder chat.".to_string(),
        ),
        Action::Answer => (
            "Yes, send this answer",
            "Do not answer",
            format!(
                "Answer: {}\nThe core records this answer as yours. The holder chat continues the run.",
                one_line(answer.as_deref().unwrap_or_default())
            ),
        ),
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
            target.as_ref(),
        ),
    })
}

/// Only the requesting top-level chat may answer its own page.
pub(crate) fn allowed(repo: &Repo, pending: &Value, answerer: &str) -> bool {
    pending["session"].as_str() == Some(answerer) && top_level(repo, answerer)
}

/// The checks that must hold under the run lock, just before the action.
fn recheck(
    repo: &Repo,
    pending: &Value,
    answerer: &str,
    st: &RunState,
    target: Option<&Repo>,
) -> Result<(), Refusal> {
    crate::confirm::away_off()?;
    if st.eval {
        return Err(crate::approve::eval_refusal());
    }
    if !allowed(repo, pending, answerer) {
        return Err(session_refusal());
    }
    require_open(st)?;
    let parsed = parse(&pending["params"]).map_err(|_| stale())?;
    let question = target_question(st, parsed.action, parsed.question).map_err(|_| stale())?;
    if pending["snapshot"].as_str() != Some(state_digest(st).as_str())
        || pending["binding"].as_str()
            != Some(binding(parsed.action, st, question, parsed.answer, target).as_str())
    {
        return Err(stale());
    }
    // Look for the worktree again under the lock: a worktree added, moved or
    // removed since the page was answered makes the page stale.
    let current = worktree(repo, st).map_err(|_| stale())?;
    if current.as_ref().map(|w| &w.top) != target.map(|w| &w.top) {
        return Err(stale());
    }
    crate::confirm::check_generation(repo, pending)
}

/// Acts on a confirmed page, once. The confirmation record is already removed.
pub(crate) fn confirmed(repo: &Repo, pending: &Value, answerer: &str) -> Result<Value, Refusal> {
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
        if let Some(question) = parsed.question {
            request["question"] = json!(question);
        }
        request
    };
    let mut reply = match parsed.action {
        Action::Stop => {
            let mut check = |st: &RunState| recheck(repo, pending, answerer, st, target.as_ref());
            crate::stop::stop_confirmed(
                repo,
                &dir,
                parsed.run,
                None,
                crate::stop::StopSource::Remote {
                    session: answerer,
                    check: &mut check,
                },
            )?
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
            let engine = crate::cli::engine_for(target.top.clone())?;
            let mut check = |st: &RunState| recheck(repo, pending, answerer, st, Some(&target));
            let mut reply = engine.remote_answer(
                &target,
                parsed.run,
                question,
                text,
                &mut check,
                &request("answer"),
            )?;
            reply["action"] = json!(parsed.action.as_str());
            reply
        }
    };
    let holder = &st.session;
    let scheduled = reply["holder"]["scheduledWake"] == true;
    reply["text"] = json!(match parsed.action {
        Action::Stop => format!(
            "The owner stopped run {}. An agent that is already running in the holder chat is not ended; its next call refuses run-stopped.",
            parsed.run
        ),
        _ if scheduled => format!(
            "The owner's {} is recorded in run {}. A wake is scheduled for the holder chat {holder}; it may continue then. To continue now, send any message in that chat. Do not call next for this run here: it would move the run to this chat.",
            parsed.action.as_str(),
            parsed.run
        ),
        _ => format!(
            "The owner's {} is recorded in run {}. The core cannot wake the holder chat {holder} from here. To continue, send any message in that chat. Do not call next for this run here: it would move the run to this chat.",
            parsed.action.as_str(),
            parsed.run
        ),
    });
    Ok(reply)
}
