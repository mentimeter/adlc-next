//! Terminal approval entry point. No engine or adapter operation calls this module.
use crate::{
    git::Repo,
    planning,
    refusal::Refusal,
    signing,
    state::{self, Answer, RunStatus, WaitingFor},
};
use adlc_ticket::{approval, plan, program::Lookup};
use std::time::{Duration, Instant};

pub trait Confirm {
    /// Show all covered text and its digest; return true only for `approve`.
    fn confirm(&mut self, text: &str, digest: &str) -> bool;
}
pub fn approve(repo: &Repo, run: &str, confirm: &mut dyn Confirm) -> Result<String, Refusal> {
    if !crate::ids::is_ticket_id(run) {
        return Err(Refusal::new(
            "bad-request",
            "The run id is not a ticket id.",
            "Use the run id returned by start, then run adlc-next approve again.",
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
            "Call next to get the current approval request, then run adlc-next approve again.",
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
    let text = format!(
        "## Done when\n{}\n\n## Out of scope\n{}\n\nDecisions\n{}",
        covered.done_when,
        covered.out_of_scope,
        covered
            .decisions
            .iter()
            .map(|(id, a)| format!("{id}: {a}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let digest = covered.hash();
    if !confirm.confirm(&text, &digest) {
        return Err(Refusal::new(
            "approval-cancelled",
            "The plan was not approved.",
            "Run adlc-next approve when the covered plan is ready.",
        ));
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
            "Call next to get the current approval request, then run adlc-next approve again.",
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
    let commit = adlc_evidence::append_person(&repo.top, run, statement, &signer)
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
    // Keep the canonical request for the next covered-text diff.
    let _ = approval::decide(&dir, &covered, &[]).map_err(|_| {
        Refusal::new(
            "state-io",
            "Cannot save the approval request.",
            "Make the approval folder writable, then call next.",
        )
    })?;
    approval::record_terminal_approval(&dir, &covered).map_err(|_| {
        Refusal::new(
            "state-io",
            "Cannot close the planner's ticket-writing phase.",
            "Make the approval folder writable, then call next.",
        )
    })?;
    Ok(commit)
}
