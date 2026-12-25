//! Plan approval through the harness's native question prompt (contract §8, "Plan
//! approval through the prompt"). It is on unless a file of the run's trusted base sets
//! `humanGates.promptApproval` to `off`.
//!
//! The core binds one prompt to one plan through a one-time code in a core-owned
//! file. The agent can read the code, so the code is not a secret. It makes a prompt
//! hold for one plan, one use and a short time. The `PreToolUse` hook records the
//! exact prompt that the guard let through, and the `PostToolUse` hook signs only for
//! that prompt, with the person's `Approve plan` from the tool's result.
//!
//! A code must open its prompt within [`LIFETIME_MS`] of being drawn. The person then
//! has [`ANSWER_WINDOW_MS`] from the moment that the prompt opened, so a normal owner
//! wait does not expire the prompt. A prompt that signs nothing tells the person in the
//! hook's own message, and tells the agent to ask again at once.
use crate::git::Repo;
use crate::native_question::{self as ask, HookText};
use crate::refusal::Refusal;
use crate::state::{self, RunState, RunStatus};
use adlc_ticket::approval::Covered;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

/// The core-owned file next to `state.json`.
pub const FILE: &str = "prompt-approval.json";
/// The header of the approval prompt. It fits the tool's 12 characters.
pub const HEADER: &str = "Approve plan";
pub const APPROVE: &str = "Approve plan";
pub const CHANGE: &str = "Change the plan";
pub const STOP: &str = "Stop the run";
/// How long a code holds after the core draws it: the prompt must open in this time.
pub const LIFETIME_MS: u64 = 30 * 60 * 1000;
/// How long the person has to answer a prompt after the `PreToolUse` hook recorded it.
pub const ANSWER_WINDOW_MS: u64 = 24 * 60 * 60 * 1000;

/// The prompt that the `PreToolUse` hook let through.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Allowed {
    /// The harness's id of the tool call.
    pub call: String,
    pub session: String,
    /// The SHA-256 of the prompt's questions, as JSON.
    pub prompt: String,
    /// When the hook recorded the prompt, in Unix milliseconds. A record without it
    /// never signs.
    #[serde(default)]
    pub at: u64,
}

impl Allowed {
    /// Whether the person can still answer this prompt of `code` at `now`: the prompt
    /// opened while the code held, and less than [`ANSWER_WINDOW_MS`] ago.
    pub fn answerable(&self, issued: u64, now: u64) -> Result<(), String> {
        if self.at < issued || self.at >= issued.saturating_add(LIFETIME_MS) {
            return Err(
                "The approval prompt expired: its code was older than 30 minutes when the prompt opened.".into(),
            );
        }
        if now >= self.at.saturating_add(ANSWER_WINDOW_MS) {
            return Err(
                "The approval prompt expired: the answer came more than 24 hours after the prompt opened.".into(),
            );
        }
        Ok(())
    }
}

/// One code: for one approval question, one plan digest and one use.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Code {
    pub code: String,
    pub question: String,
    pub digest: String,
    /// The run's trusted base when the core drew the code. A move onto a newer base
    /// (`rebase`) voids it.
    #[serde(default)]
    pub base: String,
    pub issued: u64,
    pub used: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed: Option<Allowed>,
    /// Why the last prompt signed nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// The last prompt signed nothing because no person may have answered it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unattended: bool,
}

impl Code {
    /// Whether the code still holds for `question` and `digest` at `now`.
    pub fn holds(&self, question: &str, digest: &str, base: &str, now: u64) -> bool {
        !self.used
            && self.question == question
            && self.digest == digest
            && !base.is_empty()
            && self.base == base
            && now < self.issued.saturating_add(LIFETIME_MS)
    }
}

pub fn read(dir: &Path) -> Option<Code> {
    serde_json::from_slice(&std::fs::read(dir.join(FILE)).ok()?).ok()
}

pub fn write(dir: &Path, code: &Code) -> std::io::Result<()> {
    state::save_json_atomic(dir, FILE, code)
}

/// The run's trusted base commit, or an empty string when it cannot be read.
pub fn run_base(repo: &Repo, st: &RunState) -> String {
    crate::signals::trusted_run_base(repo, st)
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// Whether the run's trusted base allows prompt approvals. Never the working tree. It is
/// on unless a file sets `off`; a base that requires remote approvals accepts no prompt
/// approval at the gate.
pub fn allowed_by_base(repo: &Repo, st: &RunState) -> bool {
    if st.eval {
        return false;
    }
    crate::signals::trusted_run_base(repo, st)
        .ok()
        .flatten()
        .and_then(|base| adlc_gate::policy::BasePolicy::read(&repo.top, &base, None).ok())
        .is_some_and(|policy| {
            policy.human_gates.as_ref().is_none_or(|table| {
                table.prompt_approval_allowed && !table.remote_approval_required
            })
        })
}

/// The open approval of the current covered plan: the plan and its question id.
pub fn open(repo: &Repo, st: &RunState) -> Option<(Covered, String)> {
    if st.status != RunStatus::Open {
        return None;
    }
    let dir = state::run_dir(&repo.common_dir, &st.run);
    if state::step_id(&dir, st.open).as_deref() != Some("plan-approval") {
        return None;
    }
    let covered = crate::planning::covered_plan(&repo.top, &st.run).ok()?;
    let id = format!("approval-{}", &covered.hash()[7..19]);
    st.questions
        .iter()
        .any(|q| q.id == id)
        .then_some((covered, id))
}

/// The prompt's one entry for `covered` with `code`. The person reads the plan once, in the
/// approval reply text above the prompt. The entry names the plan's short digest and the
/// code, which bind the prompt to the plan.
pub fn entry(repo: &Repo, st: &RunState, covered: &Covered, code: &str) -> Option<Value> {
    // The notices must still render, so the prompt holds only for the current notices.
    crate::approve::prompt_notices(repo, st).ok()?;
    Some(json!({
        "question": QUESTION,
        "header": HEADER,
        // The client shows the question as a headline, so it stays short. The short digest
        // and the code go in the description; the code file holds the full digest.
        "options": [
            {"label": APPROVE, "description": format!("Signs plan {} (code {code}) as you, from this prompt.", short_digest(&covered.hash()))},
            {"label": CHANGE, "description": "Signs nothing. Tell the agent what to change."},
            {"label": STOP, "description": "Stops the run as you, from this prompt. Its work stays."},
        ],
        "multiSelect": false,
    }))
}

/// The approval prompt's question.
pub const QUESTION: &str = "Approve this plan?";

/// `sha256:<first 8 hex>…<last 4 hex>` of a plan digest.
pub fn short_digest(digest: &str) -> String {
    let hex = digest.strip_prefix("sha256:").unwrap_or(digest);
    if hex.len() <= 12 {
        return digest.to_string();
    }
    format!("sha256:{}…{}", &hex[..8], &hex[hex.len() - 4..])
}

/// What the harness shows the person beside the approval prompt. The plan is in the reply
/// text above the prompt, once, so this names only the spec, not the plan text.
pub fn plan_message(repo: &Repo, st: &RunState, _covered: &Covered, _code: &str) -> Option<String> {
    crate::approve::prompt_notices(repo, st).ok()?;
    Some(format!(
        "adlc-next: this prompt approves the plan above. Full spec: {}",
        crate::approve::spec_path(repo, st.folder()).display()
    ))
}

/// The SHA-256 of a prompt's questions, as JSON.
pub fn prompt_digest(questions: &Value) -> String {
    adlc_evidence::sha256(questions.to_string().as_bytes())
}

/// The code that holds now for the open approval, drawn again when the last one is
/// used, old or for another plan. `None` when no random bytes can be read or the file
/// cannot be written: then the packet offers no approval prompt.
fn current_code(dir: &Path, id: &str, digest: &str, base: &str, now: u64) -> Option<Code> {
    if base.is_empty() {
        return None;
    }
    if let Some(code) = read(dir).filter(|code| code.holds(id, digest, base, now)) {
        return Some(code);
    }
    let random = crate::forward::random().ok()?;
    let old = read(dir);
    let code = Code {
        code: random[..6].iter().map(|b| format!("{b:02x}")).collect(),
        question: id.to_string(),
        digest: digest.to_string(),
        base: base.to_string(),
        issued: now,
        used: false,
        allowed: None,
        // A refusal of the last prompt stays readable for the next packet.
        refused: old.as_ref().and_then(|old| old.refused.clone()),
        unattended: old.is_some_and(|old| old.unattended),
    };
    write(dir, &code).ok()?;
    Some(code)
}

/// The `nativeQuestion` field at plan approval when the trusted base allows prompt
/// approvals, or `None`.
pub fn packet(repo: &Repo, st: &RunState) -> Option<Value> {
    if !ask::reported(st) || !allowed_by_base(repo, st) {
        return None;
    }
    let (covered, id) = open(repo, st)?;
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let code = current_code(
        &dir,
        &id,
        &covered.hash(),
        &run_base(repo, st),
        crate::engine::now_millis(),
    )?;
    let entry = entry(repo, st, &covered, &code.code)?;
    let mut field = json!({
        "tool": ask::TOOL,
        "args": {"questions": [entry]},
        "questionIds": [id],
        "answeredBy": "hook",
        "approval": true,
        "chat": [],
    });
    if let Some(reason) = code.refused {
        field["refused"] = json!(reason);
        if code.unattended {
            field["unattended"] = json!(true);
        }
    }
    Some(field)
}

/// The instruction for [`packet`].
pub fn instruction(field: &Value) -> String {
    let mut text = String::new();
    if let Some(reason) = field["refused"].as_str() {
        if field["unattended"] == true {
            return format!("The last approval prompt signed nothing: {reason} {UNATTENDED_NEXT}");
        }
        text.push_str(&format!(
            "The last approval prompt signed nothing: {reason} "
        ));
    }
    text.push_str("The trusted base allows plan approval through the prompt. Show the approval request in chat, then call the tool in nativeQuestion.tool with nativeQuestion.args exactly, with no change and no answers field. The adlc-next hook signs the approval only when the owner picks `Approve plan` in that prompt; never answer it yourself and never call approve or answer for it. On `Change the plan` or other words, use the change flow. Then call next. Tell the owner once: the approval moves the run forward, and where the run's signer is outside signing.emailDomain, as in a cloud container, the gate records it as evidence-only, like the run's other statements.");
    text
}

/// Records the prompt that the guard let through, when it is the current approval prompt.
/// Called only from the `PreToolUse` hook, after the guard allowed the call.
/// Returns the core's plan text for the person when it recorded the prompt.
pub fn record_allowed(repo: &Repo, session: &str, call: &str, questions: &Value) -> Option<String> {
    let st = state::find_open_run_of(&repo.common_dir, session)?;
    if call.is_empty()
        || !ask::reported(&st)
        || !state::is_self_or_ancestor(&repo.common_dir, &st.session, session)
        || !allowed_by_base(repo, &st)
    {
        return None;
    }
    let (covered, id) = open(repo, &st)?;
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let _lock = state::lock(&dir).ok()?;
    let now = crate::engine::now_millis();
    let base = run_base(repo, &st);
    let mut code = read(&dir).filter(|code| code.holds(&id, &covered.hash(), &base, now))?;
    if entry(repo, &st, &covered, &code.code).map(|entry| json!([entry])) != Some(questions.clone())
    {
        return None;
    }
    code.allowed = Some(Allowed {
        call: call.to_string(),
        session: session.to_string(),
        prompt: prompt_digest(questions),
        at: now,
    });
    write(&dir, &code).ok()?;
    plan_message(repo, &st, &covered, &code.code)
}

/// Whether a completed prompt is shaped as an approval prompt: exactly one entry, with
/// [`HEADER`]. A prompt that mixes it with other questions goes to the answer binding,
/// which refuses it.
pub fn is_approval_prompt(questions: &Value) -> bool {
    questions
        .as_array()
        .is_some_and(|entries| entries.len() == 1 && entries[0]["header"] == HEADER)
}

/// Checks a completed approval prompt against the code file under the run lock. The
/// same checks run before and after the lock is taken.
fn check(
    repo: &Repo,
    st: &RunState,
    session: &str,
    completed: &Value,
    covered: &Covered,
    id: &str,
) -> Result<(), String> {
    bound(repo, st, session, completed, covered, id)?;
    // Fail closed: a prompt that can return without a person never signs.
    match crate::native_question::unattended_reason(completed) {
        Some(reason) => Err(reason),
        None => Ok(()),
    }
}

/// The checks of [`check`] that bind the prompt to the open approval, without the
/// check that a person could answer it.
fn bound(
    repo: &Repo,
    st: &RunState,
    session: &str,
    completed: &Value,
    covered: &Covered,
    id: &str,
) -> Result<(), String> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    if !allowed_by_base(repo, st) {
        return Err("The trusted base does not allow plan approval through the prompt (humanGates.promptApproval).".into());
    }
    if !state::is_self_or_ancestor(&repo.common_dir, &st.session, session) {
        return Err("This session does not hold the run.".into());
    }
    let questions = &completed["questions"];
    if completed["shown"] != *questions {
        return Err("The tool response does not hold the prompt that was asked.".into());
    }
    let now = crate::engine::now_millis();
    let Some(code) = read(&dir) else {
        return Err("The core has no approval code for this run.".into());
    };
    if code.used {
        return Err("The approval code was already used.".into());
    }
    if code.question != id || code.digest != covered.hash() {
        return Err("The prompt is for another plan than the open one.".into());
    }
    let base = run_base(repo, st);
    if base.is_empty() || code.base != base {
        return Err("The approval code is for another run base: the run moved onto a newer base after the core drew it.".into());
    }
    if entry(repo, st, covered, &code.code).map(|entry| json!([entry])) != Some(questions.clone()) {
        return Err("The prompt is not the core's approval prompt for the open plan.".into());
    }
    let allowed = code.allowed.as_ref().ok_or(
        "The adlc-next PreToolUse hook did not record this prompt, so the core cannot tell that Claude Code showed it.",
    )?;
    if completed["id"].as_str() != Some(allowed.call.as_str())
        || allowed.session != session
        || allowed.prompt != prompt_digest(questions)
    {
        return Err(
            "The prompt is not the one that the adlc-next PreToolUse hook let through. This happens when the agent asked again, or the worker restarted, while the prompt was open.".into(),
        );
    }
    allowed.answerable(code.issued, now)
}

/// Keeps the reason for the next packet.
fn remember_refusal(repo: &Repo, st: &RunState, reason: &str) {
    remember(repo, st, reason, false);
}

/// Keeps the reason, and whether no person may have answered the prompt, for the next packet.
fn remember(repo: &Repo, st: &RunState, reason: &str, unattended: bool) {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    if let Ok(_lock) = state::lock(&dir)
        && let Some(mut code) = read(&dir)
    {
        code.refused = Some(reason.to_string());
        code.unattended = unattended;
        let _ = write(&dir, &code);
    }
}

struct PromptConfirm<'a> {
    repo: &'a Repo,
    session: &'a str,
    completed: &'a Value,
}

impl crate::approve::Confirm for PromptConfirm<'_> {
    fn confirm(&mut self, _text: &str, _digest: &str) -> bool {
        // The prompt's text was checked against the core's rendering before signing.
        true
    }

    fn recheck(&self, st: &RunState, covered: &Covered) -> Result<(), Refusal> {
        let id = format!("approval-{}", &covered.hash()[7..19]);
        check(self.repo, st, self.session, self.completed, covered, &id)
            .map_err(|reason| Refusal::new("prompt-approval", reason, AGAIN))
    }

    fn before_sign(&self, st: &RunState, _question: &str) -> Result<(), Refusal> {
        // Use the code up before the statement is written, so it never signs twice.
        let dir = state::run_dir(&self.repo.common_dir, &st.run);
        let mut code = read(&dir)
            .ok_or_else(|| Refusal::new("prompt-approval", "The approval code is gone.", AGAIN))?;
        code.used = true;
        code.refused = None;
        code.unattended = false;
        write(&dir, &code).map_err(|_| {
            Refusal::new(
                "state-io",
                "Cannot use up the approval code, so nothing was signed.",
                "Make the run folder writable, then call next.",
            )
        })
    }
}

/// Stops the run for the owner's `Stop the run`, under the same binding as an approval.
fn stop(repo: &Repo, st: &RunState, session: &str, completed: &Value) -> HookText {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let code = read(&dir).map(|code| code.code).unwrap_or_default();
    let mut bound = |current: &RunState| -> Result<(), Refusal> {
        let Some((covered, id)) = open(repo, current) else {
            return Err(Refusal::new(
                "prompt-approval",
                "The run has no open plan approval.",
                AGAIN,
            ));
        };
        check(repo, current, session, completed, &covered, &id)
            .map_err(|reason| Refusal::new("prompt-approval", reason, AGAIN))?;
        // Use the code up before the stop is saved, so it never acts twice.
        let mut used = read(&dir)
            .ok_or_else(|| Refusal::new("prompt-approval", "The approval code is gone.", AGAIN))?;
        used.used = true;
        used.refused = None;
        used.unattended = false;
        write(&dir, &used).map_err(|_| {
            Refusal::new(
                "state-io",
                "Cannot use up the approval code, so the run was not stopped.",
                "Make the run folder writable, then call next.",
            )
        })
    };
    match crate::stop::stop_confirmed(
        repo,
        &dir,
        &st.run,
        None,
        crate::stop::StopSource::Prompt {
            session,
            code: &code,
            check: &mut bound,
        },
    ) {
        Ok(_) => HookText::agent(
            "adlc-next stopped the run for the owner from this prompt. Its work stays on the branch. Tell the owner that the run is stopped, and do nothing more for it.",
        ),
        Err(refusal) => {
            remember_refusal(repo, st, &refusal.message);
            HookText {
                agent: Some(format!(
                    "adlc-next did not stop the run from this prompt: {} {}",
                    refusal.message, refusal.next
                )),
                person: Some(owner_refusal(&refusal.message)),
            }
        }
    }
}

const AGAIN: &str = "Ask the owner again now, without waiting for a chat reply: call next, show the approval request, and call the tool with the packet's nativeQuestion.args exactly.";

/// The hook's message to the person when their answer in an approval prompt acted on
/// nothing. The core writes it, so the agent cannot hide it.
fn owner_refusal(reason: &str) -> String {
    // As in the plan message, control characters could hide or rewrite what the person reads.
    let reason: String = reason.chars().filter(|c| !c.is_control()).collect();
    format!(
        "adlc-next: your answer in this plan approval prompt did nothing. {reason} The agent asks you again with a new prompt now. Answer that one."
    )
}

/// The texts for a prompt that acted on nothing for `reason`: the agent asks again at
/// once, and the person reads why their answer did not count.
fn refused(reason: &str) -> HookText {
    HookText {
        agent: Some(format!(
            "adlc-next signed nothing from this prompt: {reason} The owner's answer did not count, and the hook told the owner so. {AGAIN}"
        )),
        person: Some(owner_refusal(reason)),
    }
}

/// What the agent does after an approval prompt that no person may have answered.
const UNATTENDED_NEXT: &str = "Do not ask through the approval prompt again in this session. Tell the owner that the plan waits for their approval: in their own words in this chat, which you relay where the run base allows a relayed chat approval (humanGates.chatApproval); on the approval page; on the core's remote-decision page in an OpenCode chat on their own clone; with `adlc-next approve --remote` from that clone; or with `adlc-next approve` in a terminal. Then end your turn.";

/// The texts for an approval prompt that no person may have answered, for `reason`.
/// The agent does not ask through the prompt again: the owner approves another way.
fn unattended(repo: &Repo, st: &RunState, reason: &str) -> HookText {
    remember(repo, st, reason, true);
    let reason: String = reason.chars().filter(|c| !c.is_control()).collect();
    HookText {
        agent: Some(format!(
            "adlc-next signed nothing from this prompt: {reason} {UNATTENDED_NEXT}"
        )),
        person: Some(format!(
            "adlc-next: this plan approval prompt signed nothing. {reason} Approve in your own words in this chat where the run base allows it, on the approval page, on the core's remote-decision page in an OpenCode chat on your own clone, with `adlc-next approve --remote`, or with `adlc-next approve` in a terminal."
        )),
    }
}

/// Handles one completed approval prompt of `session`: signs the plan approval for the
/// person's `Approve plan`, or says why it signed nothing. Returns the text for the agent
/// and, when the person's answer acted on nothing, the text for the person.
pub fn complete(repo: &Repo, st: &RunState, session: &str, completed: &Value) -> HookText {
    let Some((covered, id)) = open(repo, st) else {
        if crate::approve::already_signed(repo, st) {
            return HookText {
                agent: Some(format!(
                    "adlc-next: {} {}",
                    crate::approve::ALREADY_APPROVED,
                    crate::approve::ALREADY_APPROVED_NEXT
                )),
                person: Some(
                    "adlc-next: your earlier approval of this plan is already signed and counts. The run moves on to the next step.".into(),
                ),
            };
        }
        return HookText {
            agent: Some(format!(
                "adlc-next signed nothing from this prompt: the run has no open plan approval. {AGAIN}"
            )),
            person: Some(
                "adlc-next: your answer in this plan approval prompt did nothing. The run has no open plan approval.".into(),
            ),
        };
    };
    // A forged or stale prompt keeps its own reason.
    if let Err(reason) = bound(repo, st, session, completed, &covered, &id) {
        remember_refusal(repo, st, &reason);
        return refused(&reason);
    }
    if let Some(reason) = crate::native_question::unattended_reason(completed) {
        return unattended(repo, st, &reason);
    }
    let text = completed["questions"][0]["question"]
        .as_str()
        .unwrap_or_default();
    match completed["answers"][text].as_str() {
        Some(APPROVE) => {}
        Some(STOP) => return stop(repo, st, session, completed),
        Some(CHANGE) => {
            return HookText::agent(
                "adlc-next signed nothing: the owner asked to change the plan. Ask what to change and use the change flow.",
            );
        }
        Some(other) if !other.trim().is_empty() => {
            return HookText::agent(format!(
                "adlc-next signed nothing: only the options `{APPROVE}` and `{STOP}` act. The owner wrote: {}. Reply to what they wrote; if they asked for a change, use the change flow. {AGAIN}",
                crate::approve::relay_words(other)
            ));
        }
        _ => {
            return HookText::agent(format!(
                "adlc-next signed nothing: the prompt holds no answer. {AGAIN}"
            ));
        }
    }
    let mut confirm = PromptConfirm {
        repo,
        session,
        completed,
    };
    let code = read(&state::run_dir(&repo.common_dir, &st.run))
        .map(|code| code.code)
        .unwrap_or_default();
    match crate::approve::approve_signed(
        repo,
        &st.run,
        crate::approve::Source::Prompt { code: &code },
        &mut confirm,
    ) {
        Ok(crate::approve::Signed {
            commit,
            unpublished: None,
        }) => HookText::agent(format!(
            "adlc-next signed the owner's plan approval from this prompt in {}. Do not call approve. Call done.",
            &commit[..commit.len().min(12)]
        )),
        // The approval stands; only its push failed. done publishes it again.
        Ok(crate::approve::Signed {
            commit,
            unpublished: Some(refusal),
        }) => HookText::agent(format!(
            "adlc-next signed the owner's plan approval from this prompt in {} and recorded it, but publishing it failed: {} Do not ask the owner again and do not call approve. Call done: done publishes the approval again through the run's own publication route.",
            &commit[..commit.len().min(12)],
            refusal.message
        )),
        // Signing itself failed. The code is spent, so the next packet offers a new prompt.
        Err(refusal) => {
            remember_refusal(repo, st, &refusal.message);
            HookText {
                agent: Some(format!(
                    "adlc-next signed nothing from this prompt: {} {}",
                    refusal.message, refusal.next
                )),
                person: Some(owner_refusal(&refusal.message)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_holds_for_one_plan_one_use_and_thirty_minutes() {
        let code = Code {
            code: "0123456789ab".into(),
            question: "approval-aaaaaaaaaaaa".into(),
            digest: "sha256:x".into(),
            base: "b1".into(),
            issued: 1_000,
            used: false,
            allowed: None,
            refused: None,
            unattended: false,
        };
        assert!(code.holds("approval-aaaaaaaaaaaa", "sha256:x", "b1", 1_000));
        assert!(code.holds(
            "approval-aaaaaaaaaaaa",
            "sha256:x",
            "b1",
            1_000 + LIFETIME_MS - 1
        ));
        assert!(!code.holds(
            "approval-aaaaaaaaaaaa",
            "sha256:x",
            "b1",
            1_000 + LIFETIME_MS
        ));
        assert!(!code.holds("approval-bbbbbbbbbbbb", "sha256:x", "b1", 1_000));
        assert!(!code.holds("approval-aaaaaaaaaaaa", "sha256:y", "b1", 1_000));
        // A move onto a newer base voids the code.
        assert!(!code.holds("approval-aaaaaaaaaaaa", "sha256:x", "b2", 1_000));
        assert!(!code.holds("approval-aaaaaaaaaaaa", "sha256:x", "", 1_000));
        let used = Code { used: true, ..code };
        assert!(!used.holds("approval-aaaaaaaaaaaa", "sha256:x", "b1", 1_000));
    }

    #[test]
    fn a_prompt_opened_while_its_code_held_can_be_answered_for_24_hours() {
        let opened = |at| Allowed {
            call: "call-1".into(),
            session: "s-1".into(),
            prompt: "sha256:p".into(),
            at,
        };
        let issued = 1_000;
        // A long owner wait after the prompt opened still counts.
        let prompt = opened(issued + LIFETIME_MS - 1);
        assert!(prompt.answerable(issued, issued + 5 * LIFETIME_MS).is_ok());
        assert!(
            prompt
                .answerable(issued, issued + LIFETIME_MS - 1 + ANSWER_WINDOW_MS - 1)
                .is_ok()
        );
        let late = prompt
            .answerable(issued, issued + LIFETIME_MS - 1 + ANSWER_WINDOW_MS)
            .unwrap_err();
        assert!(late.starts_with("The approval prompt expired"), "{late}");
        // A prompt that opened after the code's 30 minutes, or before it was drawn, or a
        // record without its time, never counts.
        for at in [issued + LIFETIME_MS, issued - 1, 0] {
            let reason = opened(at)
                .answerable(issued, issued + LIFETIME_MS)
                .unwrap_err();
            assert!(reason.contains("older than 30 minutes"), "{at}: {reason}");
        }
        const { assert!(ANSWER_WINDOW_MS > LIFETIME_MS) };
        let message = owner_refusal("Bad\u{1b}[2J reason.");
        assert!(message.contains("Bad[2J reason."), "{message}");
        assert!(!message.chars().any(char::is_control), "{message}");
    }

    #[test]
    fn only_an_entry_with_the_approval_header_is_an_approval_prompt() {
        assert!(is_approval_prompt(&json!([{"header": HEADER}])));
        assert!(!is_approval_prompt(
            &json!([{"header": HEADER}, {"header": "D1"}])
        ));
        assert!(!is_approval_prompt(&json!([{"header": "D1"}])));
        assert!(!is_approval_prompt(&json!({})));
        assert!(HEADER.chars().count() <= ask::MAX_HEADER);
        assert_ne!(HEADER, crate::approve::PROMPT_HEADER);
    }
}
