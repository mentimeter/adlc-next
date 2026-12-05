//! A stop of the run through the harness's native question prompt (contract §8, "Stop
//! through the prompt"). It lets an owner who has no terminal, such as one in a Claude
//! Code cloud session, stop the run from the chat at any step.
//!
//! The `status` reply offers the prompt to a session that holds the run while a person
//! answers its prompts. The prompt names the run, so it binds one run. As for a plan
//! approval, the `PreToolUse` hook records the exact prompt that the guard let through,
//! and the `PostToolUse` hook stops the run only for that prompt, with the person's
//! `Stop the run` from the tool's result. The agent never records the stop itself.
use crate::git::Repo;
use crate::native_question::{self as ask, HookText};
use crate::prompt_approval::{ANSWER_WINDOW_MS, Allowed, prompt_digest};
use crate::refusal::Refusal;
use crate::state::{self, RunState};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

/// The core-owned file next to `state.json`.
pub const FILE: &str = "prompt-stop.json";
/// The header of the stop prompt. It fits the tool's 12 characters.
pub const HEADER: &str = "Stop run";
/// The first option, so a client that picks the first option on its own changes nothing.
pub const KEEP: &str = "Keep the run";
pub const STOP: &str = crate::prompt_approval::STOP;

/// The last stop prompt that the `PreToolUse` hook let through.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// The run that the prompt names.
    pub run: String,
    pub allowed: Allowed,
}

pub fn read(dir: &Path) -> Option<Record> {
    serde_json::from_slice(&std::fs::read(dir.join(FILE)).ok()?).ok()
}

fn write(dir: &Path, record: &Record) -> std::io::Result<()> {
    state::save_json_atomic(dir, FILE, record)
}

/// The prompt's one entry for the run `run`.
pub fn entry(run: &str) -> Value {
    json!({
        "question": format!("Stop run {run}?"),
        "header": HEADER,
        // Keep comes first: a prompt that resolves without the person changes nothing.
        "options": [
            {"label": KEEP, "description": "Changes nothing. The run goes on."},
            {"label": STOP, "description": format!("Stops run {run} as you, from this prompt. Its commits and run folder stay. It certifies nothing.")},
        ],
        "multiSelect": false,
    })
}

/// Whether a prompt is shaped as a stop prompt: exactly one entry, with [`HEADER`]. A
/// prompt that mixes it with other questions goes to the answer binding, which refuses it.
pub fn is_stop_prompt(questions: &Value) -> bool {
    questions
        .as_array()
        .is_some_and(|entries| entries.len() == 1 && entries[0]["header"] == HEADER)
}

/// The instruction of the `stopPrompt` field.
const INSTRUCTION: &str = "Use this only when the owner asks to stop the run. Call the tool in stopPrompt.tool with stopPrompt.args exactly, with no change and no answers field. The adlc-next hook stops the run only when the owner picks `Stop the run` in that prompt; never answer it yourself, and never stop the run in any other way. Then follow the hook's text.";

/// The instruction when no person may answer the session's prompt.
const UNATTENDED: &str = "This session runs in a permission mode where a prompt can return without a person, so the core cannot stop the run from a prompt now. If the owner asks to stop the run, tell them to switch this session to the Default, Accept edits or Plan permission mode and ask again. They can also run adlc-next stop in their own terminal, or the stop --remote command in their own clone.";

/// The `stopPrompt` field of a `status` reply for `session`, or `None` when the run's
/// harness has no native prompt or the session does not hold the run.
pub fn field(repo: &Repo, st: &RunState, session: &str) -> Option<Value> {
    if !ask::reported(st) || !state::is_self_or_ancestor(&repo.common_dir, &st.session, session) {
        return None;
    }
    if !state::attended(&repo.common_dir, session) {
        return Some(json!({"unattended": true, "instruction": UNATTENDED}));
    }
    Some(json!({
        "tool": ask::TOOL,
        "args": {"questions": [entry(&st.run)]},
        "answeredBy": "hook",
        "instruction": INSTRUCTION,
    }))
}

/// The core's own text of what the prompt does, for the harness to show the person
/// beside the prompt: the run, branch, step, request and consequences.
fn message(repo: &Repo, st: &RunState) -> String {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let step = state::step_id(&dir, st.open).unwrap_or_else(|| "(unknown)".into());
    // The request is the owner's or the agent's words. Control characters could hide or
    // rewrite what the person reads, so they go.
    let request: String = st
        .request
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect();
    format!(
        "adlc-next: `{STOP}` in this prompt stops this run as you.\n\nRun: {}\nBranch: {}\nStep: {step}\nRequest: {request}\n\nStopping keeps the commits and the run folder. It removes nothing and certifies nothing. `{KEEP}` changes nothing.",
        st.run,
        st.branch.as_deref().unwrap_or("(detached)"),
    )
}

/// Records the prompt that the guard let through, when it is the stop prompt of the
/// session's open run. Called only from the `PreToolUse` hook, after the guard allowed
/// the call. Returns the core's text for the person when it recorded the prompt.
pub fn record_allowed(repo: &Repo, session: &str, call: &str, questions: &Value) -> Option<String> {
    let st = state::find_open_run_of(&repo.common_dir, session)?;
    if call.is_empty()
        || !ask::reported(&st)
        || !state::is_self_or_ancestor(&repo.common_dir, &st.session, session)
        || json!([entry(&st.run)]) != *questions
    {
        return None;
    }
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let _lock = state::lock(&dir).ok()?;
    let record = Record {
        run: st.run.clone(),
        allowed: Allowed {
            call: call.to_string(),
            session: session.to_string(),
            prompt: prompt_digest(questions),
            at: crate::engine::now_millis(),
        },
    };
    write(&dir, &record).ok()?;
    Some(message(repo, &st))
}

/// The checks that bind a completed prompt to the run and to the prompt that the hook
/// recorded, without the check that a person could answer it.
fn bound(repo: &Repo, st: &RunState, session: &str, completed: &Value) -> Result<(), String> {
    if !state::is_self_or_ancestor(&repo.common_dir, &st.session, session) {
        return Err("This session does not hold the run.".into());
    }
    let questions = &completed["questions"];
    if completed["shown"] != *questions {
        return Err("The tool response does not hold the prompt that was asked.".into());
    }
    if json!([entry(&st.run)]) != *questions {
        return Err("The prompt is not the core's stop prompt for this run.".into());
    }
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let record = read(&dir).filter(|record| record.run == st.run).ok_or(
        "The adlc-next PreToolUse hook did not record this prompt, so the core cannot tell that Claude Code showed it.",
    )?;
    let allowed = &record.allowed;
    if completed["id"].as_str() != Some(allowed.call.as_str())
        || allowed.session != session
        || allowed.prompt != prompt_digest(questions)
    {
        return Err(
            "The prompt is not the one that the adlc-next PreToolUse hook let through.".into(),
        );
    }
    if allowed.at == 0 || crate::engine::now_millis() >= allowed.at.saturating_add(ANSWER_WINDOW_MS)
    {
        return Err(
            "The stop prompt expired: the answer came more than 24 hours after the prompt opened."
                .into(),
        );
    }
    Ok(())
}

/// All checks, under the run lock, and the record used up, so one prompt acts once.
fn use_record(repo: &Repo, st: &RunState, session: &str, completed: &Value) -> Result<(), Refusal> {
    bound(repo, st, session, completed)
        .and_then(|()| match ask::unattended_reason(completed) {
            Some(reason) => Err(reason),
            None => Ok(()),
        })
        .map_err(|reason| Refusal::new("prompt-stop", reason, AGAIN))?;
    let dir = state::run_dir(&repo.common_dir, &st.run);
    std::fs::remove_file(dir.join(FILE)).map_err(|_| {
        Refusal::new(
            "state-io",
            "Cannot use up the stop prompt, so the run was not stopped.",
            "Make the run folder writable, then ask again.",
        )
    })
}

const AGAIN: &str =
    "Run adlc-next status, then call the tool in stopPrompt.tool with stopPrompt.args exactly.";

/// The text for the person when their answer did nothing.
fn did_nothing(reason: &str) -> String {
    format!(
        "adlc-next: your answer in this stop prompt did nothing. {reason} The run goes on. The agent asks again with a new prompt."
    )
}

/// Handles one completed stop prompt of `session`. Returns the text for the agent and
/// for the person.
pub fn complete(repo: &Repo, st: &RunState, session: &str, completed: &Value) -> HookText {
    // A forged or stale prompt keeps its own reason.
    if let Err(reason) = bound(repo, st, session, completed) {
        return HookText {
            agent: Some(format!(
                "adlc-next did not stop the run from this prompt: {reason} If the owner still wants to stop the run, ask again now. {AGAIN}"
            )),
            person: Some(did_nothing(&reason)),
        };
    }
    if let Some(reason) = ask::unattended_reason(completed) {
        return HookText {
            agent: Some(format!(
                "adlc-next did not stop the run from this prompt: {reason} Do not ask through the stop prompt again in this permission mode. {UNATTENDED}"
            )),
            person: Some(format!(
                "adlc-next: your answer in this stop prompt did nothing. {reason} Switch this session to the Default, Accept edits or Plan permission mode, then ask the agent again."
            )),
        };
    }
    let text = completed["questions"][0]["question"]
        .as_str()
        .unwrap_or_default();
    match completed["answers"][text].as_str() {
        Some(STOP) => {}
        Some(KEEP) => {
            return HookText::agent(
                "The owner kept the run in the stop prompt. Nothing changed. Go on with the run.",
            );
        }
        Some(other) if !other.trim().is_empty() => {
            return HookText::agent(format!(
                "adlc-next did not stop the run: only the option `{STOP}` stops it. The owner wrote: {}. Reply to what they wrote.",
                crate::approve::relay_words(other)
            ));
        }
        _ => {
            return HookText::agent(format!(
                "adlc-next did not stop the run: the prompt holds no answer. {AGAIN}"
            ));
        }
    }
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let mut check = |current: &RunState| -> Result<(), Refusal> {
        use_record(repo, current, session, completed)
    };
    match crate::stop::stop_confirmed(
        repo,
        &dir,
        &st.run,
        None,
        crate::stop::StopSource::Prompt {
            session,
            code: None,
            check: &mut check,
        },
    ) {
        Ok(_) => HookText::agent(
            "adlc-next stopped the run for the owner from this prompt. Its work stays on the branch. Tell the owner that the run is stopped, and do nothing more for it.",
        ),
        Err(refusal) => HookText {
            agent: Some(format!(
                "adlc-next did not stop the run from this prompt: {} {}",
                refusal.message, refusal.next
            )),
            person: Some(did_nothing(&refusal.message)),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_comes_first_and_only_the_header_marks_a_stop_prompt() {
        let entry = entry("T-1");
        assert_eq!(entry["options"][0]["label"], KEEP);
        assert_eq!(entry["options"][1]["label"], STOP);
        assert_eq!(entry["question"], "Stop run T-1?");
        assert!(is_stop_prompt(&json!([entry])));
        assert!(!is_stop_prompt(
            &json!([{"header": HEADER}, {"header": "D1"}])
        ));
        assert!(!is_stop_prompt(&json!([{"header": "D1"}])));
        assert!(HEADER.chars().count() <= ask::MAX_HEADER);
        assert_ne!(HEADER, crate::prompt_approval::HEADER);
        assert_ne!(HEADER, crate::prompt_refreeze::HEADER);
        assert_ne!(HEADER, ask::HANDOVER_HEADER);
        assert_ne!(HEADER, ask::APPROVAL_HEADER);
    }

    #[test]
    fn the_prompt_binds_its_run() {
        assert_ne!(entry("T-1"), entry("T-2"));
    }
}
