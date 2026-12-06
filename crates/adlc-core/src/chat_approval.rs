//! Relayed plan approval in the chat under Claude Code (contract §8, "Plan approval in the
//! chat under Claude Code"). The agent may relay the owner's chat approval with the
//! `adlc_next` tool's `approve` action only where the run's trusted base sets
//! `humanGates.chatApproval` to `allowed`. The core signs it as a `chat` approval, as for
//! any agent-relayed approval.
use crate::{git::Repo, refusal::Refusal, state::RunState};

/// The refusal code when the run's trusted base does not allow a relayed chat approval.
pub const OFF: &str = "chat-approval-off";

/// Whether the run's trusted base allows a relayed chat approval. Never the working tree,
/// never in an eval run, and never where the base requires remote approvals or the owner's
/// countersignature: the gate accepts no `chat` approval there.
pub fn allowed_by_base(repo: &Repo, st: &RunState) -> bool {
    if st.eval {
        return false;
    }
    crate::signals::trusted_run_base(repo, st)
        .ok()
        .flatten()
        .and_then(|base| adlc_gate::policy::BasePolicy::read(&repo.top, &base, None).ok())
        .and_then(|policy| policy.human_gates)
        .is_some_and(|table| {
            table.chat_approval_allowed
                && !table.remote_approval_required
                && !table.owner_countersign_required
        })
}

/// Whether the agent of a run whose adapter has no relayed `approve` of its own (Claude
/// Code) may relay the owner's chat approval.
pub fn relay_open(repo: &Repo, st: &RunState) -> bool {
    crate::engine::no_approve_action(st) && allowed_by_base(repo, st)
}

/// What the agent tells a cloud owner in a session that no prompt can reach, such as one in
/// `auto` mode, when the base allows a relayed chat approval. It follows the routes of
/// [`crate::native_question::NOT_ATTENDED_APPROVAL`].
pub const NOT_ATTENDED: &str = " The run base also allows a relayed chat approval (humanGates.chatApproval), so tell the owner that they can approve the current plan in this chat, in their own words. When they do, call adlc_next with action approve, the open approval question id as question and their words verbatim as reply.";

/// The refusal of a relayed chat approval that the run's trusted base does not allow.
pub fn off() -> Refusal {
    Refusal::new(
        OFF,
        "The run's trusted base does not allow a relayed chat approval for this run (humanGates.chatApproval), so nothing was signed. It is off by default, and never holds where humanGates.remoteApproval or humanGates.ownerCountersign is required.",
        "Ask the owner to approve the current plan with adlc-next approve in their terminal, with the approveElsewhere command from their own clone, or in the approval prompt when the packet's nativeQuestion offers it. To allow chat approvals, a maintainer sets humanGates.chatApproval to allowed in .adlc/config.json on the base branch, and the owner starts a new run.",
    )
}
