//! Person approval entry points: `adlc-next approve` in a terminal, and
//! `adlc-next approve --chat` for the harness chat prompt. No engine or serve
//! operation calls this module.
use crate::{
    git::Repo,
    planning,
    refusal::Refusal,
    signing,
    state::{self, Answer, RunStatus, WaitingFor},
};
pub use adlc_evidence::ApprovalSource as Source;
use adlc_ticket::{
    approval::{self, Covered},
    plan,
    program::Lookup,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The header of the chat approval prompt. A `question` call with another
/// header is not an approval prompt.
pub const PROMPT_HEADER: &str = "Plan approval";

pub trait Confirm {
    /// Show all covered text and its digest; return true only for `approve`.
    fn confirm(&mut self, text: &str, digest: &str) -> bool;
}

/// The covered text that a person approves, the same in every source.
pub fn covered_text(covered: &Covered) -> String {
    format!(
        "## Done when\n{}\n\n## Out of scope\n{}\n\nDecisions\n{}",
        covered.done_when,
        covered.out_of_scope,
        covered
            .decisions
            .iter()
            .map(|(id, a)| format!("{id}: {a}"))
            .collect::<Vec<_>>()
            .join("\n")
    )
}

/// The `question` tool arguments that show the covered plan in the harness chat.
pub fn prompt(run: &str, covered: &Covered) -> Value {
    json!({"questions": [{
        "question": format!(
            "Approve the plan for run {run}?\n\n{}\n\nDigest: {}\n\nApprove signs this plan with your git signing key. Change asks for edits first.",
            covered_text(covered),
            covered.hash()
        ),
        "header": PROMPT_HEADER,
        "options": [
            {"label": "Approve", "description": "Sign this plan with your key"},
            {"label": "Change", "description": "Ask for changes before you approve"}
        ]
    }]})
}

/// Terminal approval.
pub fn approve(repo: &Repo, run: &str, confirm: &mut dyn Confirm) -> Result<String, Refusal> {
    approve_from(repo, run, Source::Terminal, confirm)
}

fn again(source: Source) -> &'static str {
    match source {
        Source::Terminal => "run adlc-next approve again",
        Source::Chat => "approve in the chat prompt again, or run adlc-next approve in a terminal",
    }
}

/// Signs the open plan approval of `run` for a person, from `source`.
pub fn approve_from(
    repo: &Repo,
    run: &str,
    source: Source,
    confirm: &mut dyn Confirm,
) -> Result<String, Refusal> {
    if !crate::ids::is_ticket_id(run) {
        return Err(Refusal::new(
            "bad-request",
            "The run id is not a ticket id.",
            format!("Use the run id returned by start, then {}.", again(source)),
        ));
    }
    let st = state::load(&repo.common_dir, run)?;
    let dir = state::run_dir(&repo.common_dir, run);
    let covered = planning::covered_plan(&repo.top, run)?;
    let id = format!("approval-{}", &covered.hash()[7..19]);
    if st.status != RunStatus::Open || !st.questions.iter().any(|q| q.id == id) {
        return Err(Refusal::new(
            "no-open-approval",
            "There is no open approval for this covered plan.",
            format!(
                "Call next to get the current approval request, then {}.",
                again(source)
            ),
        ));
    }
    let plan = plan::check_plan(&repo.top, run, &Lookup::from_env(&repo.top))
        .map_err(planning::problems)?;
    let answers: Vec<_> = st
        .answers
        .iter()
        .map(|a| (a.question.as_str(), a.text.as_str()))
        .collect();
    let errors = plan::check_decisions(&plan, &dir, &answers);
    if !errors.is_empty() {
        return Err(planning::problems(errors));
    }
    let text = covered_text(&covered);
    let digest = covered.hash();
    if !confirm.confirm(&text, &digest) {
        return Err(match source {
            Source::Terminal => Refusal::new(
                "approval-cancelled",
                "The plan was not approved.",
                "Run adlc-next approve when the covered plan is ready.",
            ),
            Source::Chat => Refusal::new(
                "approval-prompt-mismatch",
                "The chat prompt did not show the core's covered text and digest, so the plan was not signed.",
                "Call the question tool again with the packet's approvalPrompt args exactly, or ask the owner to run adlc-next approve in a terminal.",
            ),
        });
    }
    // Do not hold a lock while the person reads. Reload under the same lock as
    // engine operations, so approval cannot overwrite their newer state.
    // A concurrent fork may retain a dropped lock until exec. Retry briefly,
    // but still refuse when another operation keeps the run busy.
    let deadline = Instant::now() + Duration::from_secs(3);
    let _lock = loop {
        match state::try_lock(&dir) {
            Ok(lock) => break lock,
            Err(error) if error.code == "run-busy" && Instant::now() < deadline => {
                std::thread::sleep(
                    Duration::from_millis(25)
                        .min(deadline.saturating_duration_since(Instant::now())),
                );
            }
            Err(error) => return Err(error),
        }
    };
    let mut st = state::load(&repo.common_dir, run)?;
    if st.status != RunStatus::Open
        || !st.questions.iter().any(|q| q.id == id)
        || planning::covered_plan(&repo.top, run)?.hash() != digest
    {
        return Err(Refusal::new(
            "no-open-approval",
            "The run, approval question or covered plan changed during confirmation.",
            format!(
                "Call next to get the current approval request, then {}.",
                again(source)
            ),
        ));
    }
    let plan = plan::check_plan(&repo.top, run, &Lookup::from_env(&repo.top))
        .map_err(planning::problems)?;
    let answers: Vec<_> = st
        .answers
        .iter()
        .map(|a| (a.question.as_str(), a.text.as_str()))
        .collect();
    let errors = plan::check_decisions(&plan, &dir, &answers);
    if !errors.is_empty() {
        return Err(planning::problems(errors));
    }
    let signer = signing::load_for_approval(&repo.top)?.signer;
    let statement = planning::approval_statement(&repo.top, run, &covered)?;
    let commit = adlc_evidence::append_person_from(&repo.top, run, statement, &signer, source)
        .map_err(signing::evidence_error)?;
    crate::publication::remember(repo, &mut st)?;
    st.answers.push(Answer {
        question: id.clone(),
        text: "approve".into(),
    });
    st.questions.retain(|q| q.id != id);
    st.waiting_for = WaitingFor::Agent;
    state::save_atomic(&dir, &st).map_err(|_| {
        Refusal::new(
            "state-io",
            "Approval was written but run state could not be saved.",
            "Make the run state writable, then call next.",
        )
    })?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    state::append_log(
        &dir,
        &json!({"ts": ts, "event": "plan-approved", "source": source.as_str(), "commit": commit, "digest": digest}),
    )
    .map_err(|_| {
        Refusal::new(
            "state-io",
            "Approval was written but the run log could not be saved.",
            "Make the run folder writable, then call next.",
        )
    })?;
    // Keep the canonical request for the next covered-text diff.
    let _ = approval::decide(&dir, &covered, &[]).map_err(|_| {
        Refusal::new(
            "state-io",
            "Cannot save the approval request.",
            "Make the approval folder writable, then call next.",
        )
    })?;
    approval::record_person_approval(&dir, &covered).map_err(|_| {
        Refusal::new(
            "state-io",
            "Cannot close the planner's ticket-writing phase.",
            "Make the approval folder writable, then call next.",
        )
    })?;
    Ok(commit)
}

/// Accepts a chat approval only when the prompt showed the covered text and
/// its digest, and the person picked `Approve`.
struct ChatConfirm<'a> {
    shown: &'a str,
}

impl Confirm for ChatConfirm<'_> {
    fn confirm(&mut self, text: &str, digest: &str) -> bool {
        self.shown.contains(text) && self.shown.contains(digest)
    }
}

/// Handles one answered `question` call from the harness chat:
/// `{"session": S, "input": <question args>, "answers": [[<label>]]}`.
/// The reply is `{"ok": true, "text": <text for the agent> | null}`; `null`
/// means the call was not an approval prompt, so the harness keeps its result.
pub fn chat(repo: &Repo, request: &Value) -> Value {
    let text = |text: String| json!({"ok": true, "text": text});
    let questions = request["input"]["questions"].as_array();
    let Some([question]) = questions.map(Vec::as_slice) else {
        return json!({"ok": true, "text": null});
    };
    if question["header"] != PROMPT_HEADER {
        return json!({"ok": true, "text": null});
    }
    let Some(session) = request["session"].as_str().filter(|s| !s.trim().is_empty()) else {
        return text("The approval prompt came without a session id, so nothing was signed. Ask the owner to run adlc-next approve in a terminal.".into());
    };
    let Some(st) = state::find_open_run_of(&repo.common_dir, session) else {
        return text(
            "This chat has no open run, so nothing was signed. Call adlc_next with action next."
                .into(),
        );
    };
    if st.session != session {
        return text(format!(
            "This chat does not hold run {}, so nothing was signed. Show the approval prompt in the chat that holds the run, or ask the owner to run adlc-next approve in a terminal.",
            st.run
        ));
    }
    let Some(approval) = st.questions.iter().find(|q| q.id.starts_with("approval-")) else {
        return text("There is no open plan approval, so nothing was signed. Call adlc_next with action next.".into());
    };
    let answers = request["answers"].as_array().map(Vec::as_slice);
    let answer = match answers {
        Some([Value::Array(picked)]) => match picked.as_slice() {
            [Value::String(picked)] => picked.trim(),
            _ => "",
        },
        _ => "",
    };
    if !answer.eq_ignore_ascii_case("approve") || question["multiple"] == true {
        return text(format!(
            "The owner answered `{answer}` in the approval prompt, so nothing was signed. If they want changes, submit `change` with answer for question {}, then submit their change word for word for the follow-up question.",
            approval.id
        ));
    }
    let shown = question["question"].as_str().unwrap_or_default();
    match approve_from(repo, &st.run, Source::Chat, &mut ChatConfirm { shown }) {
        Ok(commit) => text(format!(
            "The owner approved the plan in the chat. The core wrote the signed plan-approval statement {commit}. Call adlc_next with action done."
        )),
        Err(refusal) => text(format!(
            "The core did not sign the plan: {} {}{}",
            refusal.message,
            refusal.next,
            if refusal.code == "signing" {
                " If the signing key asks for a passphrase in a terminal, ask the owner to run adlc-next approve there."
            } else {
                ""
            }
        )),
    }
}
