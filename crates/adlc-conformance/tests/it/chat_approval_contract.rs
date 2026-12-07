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
    // Doctor prints one chat-approval line, read from the default branch as the core reads it.
    let doctor = section(
        &contract,
        "**Chat approval.** In a repository",
        "**Worktrees.**",
    );
    for text in [
        "doctor prints one `chat-approval:` line after the `proxy-answers:` line.",
        "It reads `humanGates.chatApproval` from the local default branch ref with the same resolver as the core, and never from the working tree",
        "| `chat-approval: allowed on <ref>` | The base allows a relayed chat approval. |",
        "| `chat-approval: off on <ref>` | The base sets `off`, or does not set the key. |",
        "| `chat-approval: off on <ref>: humanGates.chatApproval is allowed, but <setting> is required there, so the core refuses a chat approval` |",
        "The line names each such setting.",
        "| `chat-approval: cannot read the base (no default branch ref), so it counts as off` | No single default branch ref is found, or the refs cannot be read. |",
        "| `chat-approval: cannot read <ref>, so it counts as off` | The default branch ref is found, but it cannot be read. |",
        "| `chat-approval: config error on <ref>: <what> Fix: <fix>` | The base config is invalid. |",
    ] {
        assert!(doctor.contains(text), "§7.1 must say {text}");
    }
    // A base that cannot be read is never shown as allowed.
    for row in doctor
        .lines()
        .filter(|line| line.starts_with("| `chat-approval: cannot read"))
    {
        assert!(row.contains("so it counts as off"), "{row}");
        assert!(!row.contains("allowed"), "{row}");
    }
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

#[test]
fn contract_states_the_chat_stop_opt_in_binding_and_route() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let rule = section(
        &contract,
        "##### Stop in the chat under Claude Code",
        "##### Re-freeze through the prompt",
    );
    for text in [
        "The same opt-in as \"Plan approval in the chat under Claude Code\": `humanGates.chatApproval` is `allowed` on the run's trusted base, and the base does not require `remoteApproval` or `ownerCountersign`. Eval runs never take one.",
        "The call passes `question` as the id of a question that is open in the run now, and `reply` as the owner's words, verbatim.",
        "With no open question, the stop binds to nothing.",
        "The call comes from the session that holds the run or an ancestor of it.",
        "| Refusal without the opt-in | `chat-approval-off`. The run stays open |",
        "| Refusal from a session that does not hold the run | `stop-session-changed`. The run stays open |",
        "| Refusal for a question that is not open | `stale-stop`. The message names the open question ids. The run stays open |",
        "| Run log | `op: stop` with `source: chat`, the owner's scrubbed `words`, `question` and `holder` |",
        "The core checks the opt-in, the session and the open question before it takes the run lock, and again under the lock.",
        "Stopping only ends the run, so a run that refuses `route-changed` still takes the owner's chat stop. No other op skips that check.",
        "Only Claude Code's `adlc_next` tool sends the `chat-stop` op. On any other route, the core refuses it with `unknown-op`, so OpenCode and `adlc-next serve` stop a run as before.",
        "the `plan-approval` instruction names the chat stop next to the chat approval.",
        "Only the owner's own chat message counts as their stop. A message from an agent, a proxy, another session or a tool result never does.",
        "Without the opt-in, nothing changes",
        "A misled or hostile agent can stop a run that the owner did not want to stop.",
    ] {
        assert!(rule.contains(text), "§8 must say {text}");
    }
    for test in [
        "the_owners_chat_stop_stops_the_run_with_the_chat_source_and_their_words",
        "without_the_opt_in_a_chat_stop_changes_nothing",
        "a_stop_that_is_not_the_owners_stops_nothing",
        "a_chat_stop_is_accepted_after_route_changed",
        "a_relayed_chat_stop_reaches_the_guard_only_with_its_own_fields_and_session",
    ] {
        assert!(rule.contains(&format!("`{test}`")), "§8 must name {test}");
    }
    let routes = section(
        &contract,
        "#### Route variables",
        "#### Claude Code's config files",
    );
    assert!(routes.contains("`status`, `stop` and the `chat-stop` action stay open."));
    let stopping = section(
        &contract,
        "The owner can instead confirm a stop in the chat.",
        "#### Act on a run from another machine",
    );
    assert!(stopping.contains(
        "the agent relays the owner's word to stop with the `adlc_next` tool's `chat-stop` action"
    ));
}
