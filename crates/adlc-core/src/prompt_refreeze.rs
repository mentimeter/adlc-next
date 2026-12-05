//! A re-freeze confirmed through the harness's native question prompt (contract §6,
//! "Re-freezing at build", and §8, "Re-freeze through the prompt"). It is off unless the
//! run's trusted base sets `humanGates.promptRefreeze` to `allowed`.
//!
//! The agent asks for a stage with the `refreeze` action, as it would ask for the
//! confirmation page. The core checks the request as for the page and keeps it pending.
//! Instead of the page, it offers one prompt, bound to that exact pending request through
//! a one-time code in a core-owned file. As for a plan approval, the `PreToolUse` hook
//! records the exact prompt that the guard let through, and the `PostToolUse` hook acts
//! only for that prompt, with the person's pick from the tool's result. The pick then
//! goes through the page's own checks, with `source: prompt`.
use crate::git::Repo;
use crate::native_question as ask;
use crate::prompt_approval::{Allowed, LIFETIME_MS, prompt_digest, run_base, short_digest};
use crate::refusal::Refusal;
use crate::state::{self, RunState, RunStatus};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

/// The core-owned file next to `state.json`.
pub const FILE: &str = "prompt-refreeze.json";
/// The header of the re-freeze prompt. It fits the tool's 12 characters.
pub const HEADER: &str = "Re-freeze";
/// The first option, so a client that picks the first option on its own changes nothing.
pub const REFUSE: &str = "Refuse";
pub const REFREEZE: &str = "Re-freeze";
pub const STOP: &str = "Stop the run";
/// The question of the unlock stage.
pub const UNLOCK_QUESTION: &str = "Allow changes to these frozen tests?";
/// The question of the accept stage.
pub const ACCEPT_QUESTION: &str = "Freeze the changed tests again?";

/// The longest list of file names in the unlock option, in characters.
const NAMES_LIMIT: usize = 300;

/// One code: for one pending re-freeze request and one use.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Code {
    pub code: String,
    /// `unlock` or `accept`.
    pub stage: String,
    /// The session whose pending confirmation request the code is for.
    pub requester: String,
    /// The generation of that request.
    pub generation: u64,
    /// [`binding`] of that request.
    pub digest: String,
    /// The run's trusted base when the core drew the code.
    pub base: String,
    pub issued: u64,
    pub used: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed: Option<Allowed>,
    /// Why the last prompt changed nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

impl Code {
    /// Whether the code still holds for the request `digest` on `base` at `now`.
    pub fn holds(&self, digest: &str, base: &str, now: u64) -> bool {
        !self.used
            && self.digest == digest
            && !base.is_empty()
            && self.base == base
            && now < self.issued.saturating_add(LIFETIME_MS)
    }
}

pub fn read(dir: &Path) -> Option<Code> {
    serde_json::from_slice(&std::fs::read(dir.join(FILE)).ok()?).ok()
}

fn write(dir: &Path, code: &Code) -> std::io::Result<()> {
    state::save_json_atomic(dir, FILE, code)
}

/// Whether the run's trusted base allows a re-freeze through the prompt. Never the
/// working tree.
pub fn allowed_by_base(repo: &Repo, st: &RunState) -> bool {
    if st.eval {
        return false;
    }
    crate::signals::trusted_run_base(repo, st)
        .ok()
        .flatten()
        .and_then(|base| adlc_gate::policy::BasePolicy::read(&repo.top, &base, None).ok())
        .and_then(|policy| policy.human_gates)
        .is_some_and(|table| table.prompt_refreeze_allowed && !table.remote_approval_required)
}

/// The SHA-256 of what a pending re-freeze request binds: its run, requester, generation,
/// files and reason, accepted change digest, state snapshot and the text the core rendered.
pub fn binding(pending: &Value) -> String {
    let bound = json!({
        "kind": pending["kind"],
        "run": pending["run"],
        "session": pending["session"],
        "generation": pending["generation"],
        "params": pending["params"],
        "planDigest": pending["planDigest"],
        "snapshot": pending["snapshot"],
        "question": pending["question"],
    });
    adlc_evidence::sha256(bound.to_string().as_bytes())
}

fn stage(pending: &Value) -> &'static str {
    if pending["params"].get("files").is_some() {
        "unlock"
    } else {
        "accept"
    }
}

/// The prompt's one entry for `pending` with `code`.
pub fn entry(pending: &Value, code: &str) -> Value {
    let (question, description) = if stage(pending) == "unlock" {
        let files: Vec<&str> = pending["params"]["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        // The names show in the prompt itself, so the person sees them even without the
        // hook's message. A long list is cut; the message holds all of it.
        let mut names = files.join(", ");
        if names.chars().count() > NAMES_LIMIT {
            names = names.chars().take(NAMES_LIMIT).collect::<String>() + "…";
        }
        (
            UNLOCK_QUESTION,
            format!(
                "Lets the agent change {} frozen test file{} as you, from this prompt: {names} (request {}, code {code}).",
                files.len(),
                if files.len() == 1 { "" } else { "s" },
                short_digest(&binding(pending))
            ),
        )
    } else {
        (
            ACCEPT_QUESTION,
            format!(
                "Accepts change {} as you, from this prompt (code {code}). The core freezes the tests again only if they still fail on the code frozen at test-first.",
                short_digest(pending["planDigest"].as_str().unwrap_or_default())
            ),
        )
    };
    json!({
        "question": question,
        "header": HEADER,
        // Refuse comes first: a prompt that resolves without the person changes nothing.
        "options": [
            {"label": REFUSE, "description": "Changes nothing. The tests stay frozen."},
            {"label": REFREEZE, "description": description},
            {"label": STOP, "description": "Stops the run as you, from this prompt. Its work stays."},
        ],
        "multiSelect": false,
    })
}

/// The core's own text of the request, for the harness to show the person beside the
/// prompt: the files, the reason and, at accept, the diff, as the page shows them.
pub fn message(pending: &Value, code: &str) -> String {
    let detail = pending["question"]["questions"][0]["question"]
        .as_str()
        .unwrap_or_default();
    // The reason and the diff are the agent's words. Control characters, such as terminal
    // escapes, could hide or rewrite what the person reads, so they go.
    let detail: String = detail
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect();
    format!(
        "adlc-next: the re-freeze that this prompt confirms, as the core renders it.\n\n{detail}\n\nRequest {} · code {code}.",
        binding(pending)
    )
}

/// Offers the prompt for the pending re-freeze request that the core just saved: draws a
/// code and returns the `nativeQuestion` field. `None` when the run's harness has no
/// native prompt, the trusted base does not allow it, or no code can be drawn.
pub fn offer(repo: &Repo, st: &RunState, pending: &Value) -> Option<Value> {
    if !ask::reported(st) || !allowed_by_base(repo, st) || st.status != RunStatus::Open {
        return None;
    }
    let base = run_base(repo, st);
    if base.is_empty() {
        return None;
    }
    let random = crate::forward::random().ok()?;
    let code = Code {
        code: random[..6].iter().map(|b| format!("{b:02x}")).collect(),
        stage: stage(pending).into(),
        requester: pending["session"].as_str()?.into(),
        generation: pending["generation"].as_u64()?,
        digest: binding(pending),
        base,
        issued: crate::engine::now_millis(),
        used: false,
        allowed: None,
        refused: None,
    };
    let dir = state::run_dir(&repo.common_dir, &st.run);
    {
        let _lock = state::lock(&dir).ok()?;
        write(&dir, &code).ok()?;
    }
    Some(json!({
        "tool": ask::TOOL,
        "args": {"questions": [entry(pending, &code.code)]},
        "answeredBy": "hook",
        "refreeze": code.stage,
    }))
}

/// The instruction for [`offer`].
pub fn instruction() -> String {
    format!(
        "The trusted base allows a re-freeze through the prompt. Show the owner the files and the reason in chat, then call the tool in nativeQuestion.tool with nativeQuestion.args exactly, with no change and no answers field. The adlc-next hook acts only when the owner picks `{REFREEZE}` or `{STOP}` in that prompt; never answer it yourself. Then follow the hook's text."
    )
}

/// The pending request and code that `questions` must match now, or why not.
fn current(repo: &Repo, st: &RunState) -> Result<(Code, Value), String> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let Some(code) = read(&dir) else {
        return Err("The core has no re-freeze code for this run.".into());
    };
    let Some(pending) = crate::confirm::pending_refreeze(repo, &code.requester) else {
        return Err(
            "The re-freeze request is no longer pending: it was answered, replaced or expired."
                .into(),
        );
    };
    if pending["run"] != st.run.as_str()
        || pending["generation"].as_u64() != Some(code.generation)
        || binding(&pending) != code.digest
    {
        return Err("The prompt is for another re-freeze request than the pending one.".into());
    }
    Ok((code, pending))
}

/// Records the prompt that the guard let through, when it is the current re-freeze prompt.
/// Called only from the `PreToolUse` hook, after the guard allowed the call. Returns the
/// core's text of the request for the person when it recorded the prompt.
pub fn record_allowed(repo: &Repo, session: &str, call: &str, questions: &Value) -> Option<String> {
    let st = state::find_open_run_of(&repo.common_dir, session)?;
    if call.is_empty()
        || !ask::reported(&st)
        || !state::is_self_or_ancestor(&repo.common_dir, &st.session, session)
        || !allowed_by_base(repo, &st)
    {
        return None;
    }
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let _lock = state::lock(&dir).ok()?;
    let (mut code, pending) = current(repo, &st).ok()?;
    if !code.holds(
        &binding(&pending),
        &run_base(repo, &st),
        crate::engine::now_millis(),
    ) || json!([entry(&pending, &code.code)]) != *questions
    {
        return None;
    }
    code.allowed = Some(Allowed {
        call: call.to_string(),
        session: session.to_string(),
        prompt: prompt_digest(questions),
        at: crate::engine::now_millis(),
    });
    write(&dir, &code).ok()?;
    Some(message(&pending, &code.code))
}

/// Whether a completed prompt is shaped as a re-freeze prompt: exactly one entry, with
/// [`HEADER`]. A prompt that mixes it with other questions goes to the answer binding,
/// which refuses it.
pub fn is_refreeze_prompt(questions: &Value) -> bool {
    questions
        .as_array()
        .is_some_and(|entries| entries.len() == 1 && entries[0]["header"] == HEADER)
}

/// Checks a completed re-freeze prompt against the code file and the pending request.
fn check(
    repo: &Repo,
    st: &RunState,
    session: &str,
    completed: &Value,
) -> Result<(Code, Value), String> {
    let checked = bound(repo, st, session, completed)?;
    // Fail closed: a prompt that can return without a person never acts.
    match crate::native_question::unattended_reason(completed) {
        Some(reason) => Err(reason),
        None => Ok(checked),
    }
}

/// The checks of [`check`] that bind the prompt to the pending request, without the
/// check that a person could answer it.
fn bound(
    repo: &Repo,
    st: &RunState,
    session: &str,
    completed: &Value,
) -> Result<(Code, Value), String> {
    if !allowed_by_base(repo, st) {
        return Err("The trusted base does not allow a re-freeze through the prompt (humanGates.promptRefreeze).".into());
    }
    if !state::is_self_or_ancestor(&repo.common_dir, &st.session, session) {
        return Err("This session does not hold the run.".into());
    }
    let questions = &completed["questions"];
    if completed["shown"] != *questions {
        return Err("The tool response does not hold the prompt that was asked.".into());
    }
    let (code, pending) = current(repo, st)?;
    if code.used {
        return Err("The re-freeze code was already used.".into());
    }
    let base = run_base(repo, st);
    if base.is_empty() || code.base != base {
        return Err("The re-freeze code is for another run base: the run moved onto a newer base after the core drew it.".into());
    }
    if crate::engine::now_millis() >= code.issued.saturating_add(LIFETIME_MS) {
        return Err("The re-freeze code is older than 30 minutes.".into());
    }
    if json!([entry(&pending, &code.code)]) != *questions {
        return Err(
            "The prompt is not the core's re-freeze prompt for the pending request.".into(),
        );
    }
    let allowed = code.allowed.as_ref().ok_or(
        "The adlc-next PreToolUse hook did not record this prompt, so the core cannot tell that Claude Code showed it.",
    )?;
    if completed["id"].as_str() != Some(allowed.call.as_str())
        || allowed.session != session
        || allowed.prompt != prompt_digest(questions)
    {
        return Err(
            "The prompt is not the one that the adlc-next PreToolUse hook let through.".into(),
        );
    }
    Ok((code, pending))
}

/// Keeps the reason for the agent's next request.
fn remember_refusal(repo: &Repo, st: &RunState, reason: &str) {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    if let Ok(_lock) = state::lock(&dir)
        && let Some(mut code) = read(&dir)
    {
        code.refused = Some(reason.to_string());
        let _ = write(&dir, &code);
    }
}

/// Checks again under the run lock and uses the code up, so one prompt acts once.
fn use_code(
    repo: &Repo,
    st: &RunState,
    session: &str,
    completed: &Value,
) -> Result<(Code, Value), Refusal> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let _lock = state::lock(&dir)?;
    let current = state::load(&repo.common_dir, &st.run)?;
    use_code_locked(repo, &current, session, completed)
}

fn use_code_locked(
    repo: &Repo,
    st: &RunState,
    session: &str,
    completed: &Value,
) -> Result<(Code, Value), Refusal> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let (mut code, pending) = check(repo, st, session, completed)
        .map_err(|reason| Refusal::new("prompt-refreeze", reason, AGAIN))?;
    code.used = true;
    code.refused = None;
    write(&dir, &code).map_err(|_| {
        Refusal::new(
            "state-io",
            "Cannot use up the re-freeze code, so nothing changed.",
            "Make the run folder writable, then request the re-freeze again.",
        )
    })?;
    Ok((code, pending))
}

const AGAIN: &str = "Request the re-freeze again with the adlc_next action refreeze, then call the tool with the reply's nativeQuestion.args exactly.";

/// Stops the run for the owner's `Stop the run`, under the same binding.
fn stop(repo: &Repo, st: &RunState, session: &str, completed: &Value) -> String {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let code = read(&dir).map(|code| code.code).unwrap_or_default();
    let mut bound = |current: &RunState| -> Result<(), Refusal> {
        use_code_locked(repo, current, session, completed).map(|_| ())
    };
    match crate::stop::stop_confirmed(
        repo,
        &dir,
        &st.run,
        None,
        crate::stop::StopSource::Prompt {
            session,
            code: Some(&code),
            check: &mut bound,
        },
    ) {
        Ok(_) => "adlc-next stopped the run for the owner from this prompt. Its work stays on the branch. Tell the owner that the run is stopped, and do nothing more for it.".into(),
        Err(refusal) => {
            remember_refusal(repo, st, &refusal.message);
            format!(
                "adlc-next did not stop the run from this prompt: {} {}",
                refusal.message, refusal.next
            )
        }
    }
}

/// The text for a re-freeze prompt that no person may have answered, for `reason`.
/// The agent does not ask through the prompt again in this session.
fn unattended(repo: &Repo, st: &RunState, reason: &str) -> String {
    remember_refusal(repo, st, reason);
    format!(
        "adlc-next changed nothing from this prompt: {reason} Do not request the re-freeze through the prompt again in this session. Tell the owner in chat that the re-freeze needs their own answer in a prompt that Claude Code shows to them, and end your turn."
    )
}

/// Handles one completed re-freeze prompt of `session`. Returns the text for the agent.
pub fn complete(repo: &Repo, st: &RunState, session: &str, completed: &Value) -> String {
    // A forged or stale prompt keeps its own reason.
    if let Err(reason) = bound(repo, st, session, completed) {
        remember_refusal(repo, st, &reason);
        return format!("adlc-next changed nothing from this prompt: {reason} {AGAIN}");
    }
    if let Some(reason) = crate::native_question::unattended_reason(completed) {
        return unattended(repo, st, &reason);
    }
    let text = completed["questions"][0]["question"]
        .as_str()
        .unwrap_or_default();
    let accept = match completed["answers"][text].as_str() {
        Some(REFREEZE) => true,
        Some(REFUSE) => false,
        Some(STOP) => return stop(repo, st, session, completed),
        Some(other) if !other.trim().is_empty() => {
            remember_refusal(repo, st, "The owner wrote an answer that is not an option.");
            return format!(
                "adlc-next changed nothing: only the options `{REFREEZE}`, `{REFUSE}` and `{STOP}` act. The owner wrote: {}. Reply to what they wrote. {AGAIN}",
                crate::approve::relay_words(other)
            );
        }
        _ => {
            return format!("adlc-next changed nothing: the prompt holds no answer. {AGAIN}");
        }
    };
    let (code, pending) = match use_code(repo, st, session, completed) {
        Ok(used) => used,
        Err(refusal) => {
            remember_refusal(repo, st, &refusal.message);
            return format!(
                "adlc-next changed nothing from this prompt: {} {}",
                refusal.message, refusal.next
            );
        }
    };
    let result =
        crate::confirm::prompt_refreeze(repo, &code.requester, code.generation, accept, session);
    match (accept, result) {
        // A refused stage ends with `confirmation-cancelled` once the request is dropped.
        (false, Err(refusal)) if refusal.code == "confirmation-cancelled" => "The owner refused the re-freeze in the prompt. The tests stay frozen, and the request is closed. Do not change frozen tests. Tell the owner, and ask what to do next.".into(),
        (false, Ok(_)) => "The owner refused the re-freeze in the prompt. The tests stay frozen. Do not change frozen tests. Tell the owner, and ask what to do next.".into(),
        (false, Err(refusal)) => format!(
            "The owner refused the re-freeze in the prompt, and the tests stay frozen, but the core could not close the request: {} {}",
            refusal.message, refusal.next
        ),
        (true, Ok(_)) if code.stage == "unlock" => format!(
            "The owner allowed changes to these frozen tests from the prompt: {}. Change only those tests and commit. Then ask for the accept stage with the adlc_next action refreeze, a short note as text and no files.",
            pending["params"]["files"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        (true, Ok(_)) => "The owner accepted the change to the frozen tests from the prompt. Call done: the core freezes the tests again only if they still fail on the code frozen at test-first.".into(),
        (true, Err(refusal)) => {
            remember_refusal(repo, st, &refusal.message);
            format!(
                "adlc-next changed nothing from this prompt: {} {}",
                refusal.message, refusal.next
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code() -> Code {
        Code {
            code: "0123456789ab".into(),
            stage: "unlock".into(),
            requester: "s-1".into(),
            generation: 3,
            digest: "sha256:x".into(),
            base: "b1".into(),
            issued: 1_000,
            used: false,
            allowed: None,
            refused: None,
        }
    }

    #[test]
    fn a_code_holds_for_one_request_one_use_one_base_and_thirty_minutes() {
        let code = code();
        assert!(code.holds("sha256:x", "b1", 1_000));
        assert!(code.holds("sha256:x", "b1", 1_000 + LIFETIME_MS - 1));
        assert!(!code.holds("sha256:x", "b1", 1_000 + LIFETIME_MS));
        assert!(!code.holds("sha256:y", "b1", 1_000));
        assert!(!code.holds("sha256:x", "b2", 1_000));
        assert!(!code.holds("sha256:x", "", 1_000));
        let used = Code { used: true, ..code };
        assert!(!used.holds("sha256:x", "b1", 1_000));
    }

    #[test]
    fn the_binding_covers_files_reason_digest_snapshot_and_generation() {
        let pending = json!({"kind":"refreeze-tests","run":"T-1","session":"s-1","generation":3,
            "params":{"files":["tests/a.rs"],"reason":"The fixture did not run."},
            "planDigest":null,"snapshot":"sha256:s","question":{"questions":[{"question":"detail"}]}});
        let base = binding(&pending);
        for (field, value) in [
            (
                "params",
                json!({"files":["tests/b.rs"],"reason":"The fixture did not run."}),
            ),
            (
                "params",
                json!({"files":["tests/a.rs"],"reason":"Another reason."}),
            ),
            ("planDigest", json!("sha256:d")),
            ("snapshot", json!("sha256:t")),
            ("generation", json!(4)),
            ("session", json!("s-2")),
            ("question", json!({"questions":[{"question":"other"}]})),
        ] {
            let mut changed = pending.clone();
            changed[field] = value;
            assert_ne!(binding(&changed), base, "{field}");
        }
    }

    #[test]
    fn refuse_comes_first_and_only_the_header_marks_a_refreeze_prompt() {
        let pending = json!({"params":{},"planDigest":"sha256:0123456789abcdef0123"});
        let entry = entry(&pending, "c0de");
        assert_eq!(entry["options"][0]["label"], REFUSE);
        assert_eq!(entry["options"][1]["label"], REFREEZE);
        assert_eq!(entry["options"][2]["label"], STOP);
        assert_eq!(entry["question"], ACCEPT_QUESTION);
        assert!(is_refreeze_prompt(&json!([entry])));
        assert!(!is_refreeze_prompt(
            &json!([{"header": HEADER}, {"header": "D1"}])
        ));
        assert!(!is_refreeze_prompt(&json!([{"header": "D1"}])));
        assert!(HEADER.chars().count() <= ask::MAX_HEADER);
        assert_ne!(HEADER, crate::prompt_approval::HEADER);
    }

    #[test]
    fn the_message_drops_control_characters() {
        let pending =
            json!({"question":{"questions":[{"question":"Reason: a\u{1b}[2Jb\nfile\tx"}]}});
        let text = message(&pending, "c0de");
        assert!(text.contains("Reason: a[2Jb\nfile\tx"), "{text}");
        assert!(!text.contains('\u{1b}'));
    }
}
