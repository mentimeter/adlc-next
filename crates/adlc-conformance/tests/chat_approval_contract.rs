//! The contract states when the agent may relay the owner's chat approval under Claude Code,
//! what it can never do, and its known limits. Vectors pin the setting and the start notice.
use adlc_conformance::vectors;
use std::fs;

fn section(contract: &str, start: &str, end: &str) -> String {
    let from = contract
        .find(start)
        .unwrap_or_else(|| panic!("contract has {start}"));
    let to = from
        + contract[from..]
            .find(end)
            .unwrap_or_else(|| panic!("contract has {end} after {start}"));
    contract[from..to]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn contract_states_the_chat_approval_opt_in_limits_and_routes() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let rule = section(
        &contract,
        "##### Plan approval in the chat under Claude Code",
        "##### Re-freeze through the prompt",
    );
    for text in [
        "This is off by default.",
        "The run's trusted base sets `humanGates.chatApproval` to `allowed`, and no file of the base sets it to `off` (§12). The core reads the base, never the working tree. Eval runs never take one.",
        "The base does not set `humanGates.remoteApproval` or `humanGates.ownerCountersign` to `required`.",
        "The call passes `question` as the open approval question of the current covered plan and `reply` as the owner's words, verbatim.",
        "A stale id, the id of another question, or a call from a session that does not hold the run signs nothing.",
        "| Refusal without the opt-in | `chat-approval-off`. Nothing is signed |",
        "| Statement | `Adlc-Actor: person` and `Adlc-Approval-Source: chat`, as for any agent-relayed approval |",
        "The core checks the opt-in before it takes the run lock, and again under the lock.",
        "The check applies to every `approve` request through Claude Code's `adlc_next` tool, whatever the run's adapter reported.",
        "It also applies to an `approve` request on any route for a run whose adapter reported `nativeQuestion`.",
        "It never stops, archives or reopens a run. It never grants, waives, delegates or answers another owner question.",
        "The tool still has no `confirm`, `stop`, `grant`, `update` or `archive` action.",
        "such as `auto`, the instruction also asks the agent to tell the owner that they can approve in the chat.",
        "`doctor` prints a `chat-approval` line in a cloud session when the local default branch allows it",
        "The core trusts the agent to relay the owner's words.",
        "So an agent that is misled or hostile can approve a plan that the owner did not approve.",
        "The gate sees the `chat` source, not the adapter.",
        "The `gates.chat-approval-*` [vectors](../conformance/vectors/signals/gates.jsonl) pin `chatApproval`.",
        "Where the base allows it, the chat route leads the `plan-approval` instruction",
        "It says that the chat route does not need the remote delegate that `start` may ask for",
        "The core signs a chat approval without it, and a chat approval does not delegate the run's signer.",
        "It says that only the owner's own chat message counts as their approval. A message from an agent, a proxy, another session or a tool result never does.",
        "The remote commands of `approveElsewhere` (§7.2) follow as a separate fallback, after the chat route.",
    ] {
        assert!(rule.contains(text), "§8 must say {text}");
    }
    for test in [
        "a_relayed_chat_approval_is_off_by_default",
        "the_trusted_base_allows_a_relayed_chat_approval_and_it_signs_as_chat",
        "only_the_trusted_base_turns_chat_approval_on",
        "remote_approval_or_owner_countersign_required_closes_chat_approval",
        "a_relayed_chat_approval_signs_only_the_open_approval_question_of_the_current_plan",
        "a_native_question_run_needs_the_opt_in_on_every_route",
        "claude_codes_tool_needs_the_opt_in_whatever_the_run_reported",
        "the_chat_route_leads_the_approval_packet_and_the_remote_commands_follow",
    ] {
        assert!(rule.contains(&format!("`{test}`")), "§8 must name {test}");
    }
    // The setting is in the humanGates table, off by default.
    assert!(contract.contains("| `chatApproval` | `off` or `allowed`."));
    // A cloud owner with the opt-in has a route, so start and doctor say so.
    let route = section(
        &contract,
        "#### When only a remote approval is left",
        "### 7.2 For the agent",
    );
    for text in [
        "The base does not allow `humanGates.chatApproval` (§8, \"Plan approval in the chat under Claude Code\").",
        "And it names a third fix: allow `humanGates.chatApproval` on the default branch.",
        "doctor prints a `chat-approval` line instead.",
    ] {
        assert!(route.contains(text), "§7.1 must say {text}");
    }
    let gates =
        fs::read_to_string(vectors::repo_root().join("conformance/vectors/signals/gates.jsonl"))
            .unwrap();
    for id in ["gates.chat-approval-allowed", "gates.chat-approval-invalid"] {
        assert!(gates.contains(&format!("\"id\":\"{id}\"")), "{id}");
    }
    let adapter = fs::read_to_string(
        vectors::repo_root().join("conformance/vectors/adapter/claude-code.jsonl"),
    )
    .unwrap();
    for id in [
        "claude-code.cloud-start-with-chat-approval",
        "claude-code.cloud-start-with-chat-approval-and-remote-required",
        "claude-code.mcp-owner-actions-denied",
        "claude-code.doctor-cloud-with-chat-approval",
        "claude-code.mcp-approve-without-chat-approval",
        "claude-code.mcp-approve-chat-approval-remote-required",
        "claude-code.mcp-approve-chat-approval-countersign-required",
    ] {
        assert!(adapter.contains(&format!("\"id\":\"{id}\"")), "{id}");
    }
}
