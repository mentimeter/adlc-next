//! The contract says when only a remote approval is left, and what `start` and `doctor`
//! say when the run base lists no key that can sign it. Vectors pin the behavior.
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
fn contract_states_when_only_a_remote_approval_is_left() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let rule = section(
        &contract,
        "#### When only a remote approval is left",
        "### 7.2 For the agent",
    );
    for text in [
        "The run base sets `humanGates.remoteApproval` to `required` (§12).",
        "The session is a Claude Code cloud session (§8, \"The `adlc_next` MCP tool\"). The owner has no terminal on that machine. The run's adapter reports no chat approval: neither `approvalPage` nor `approvalPrompt` (§8).",
        "In either case, a run base that lists no key in `humanGates.grantKeys` leaves no route, so the run cannot pass plan approval.",
        "And the prompt cannot approve: the adapter does not report `nativeQuestion`, or the base does not allow `humanGates.promptApproval`",
        "`start` adds a notice to its reply.",
        "add the owner's SSH public key to `humanGates.grantKeys` in `.adlc/config.json` on the default branch, then stop the run and start a new one.",
        "`doctor` prints a `remote-approval` line in either case, for the local default branch ref.",
        "These values decide only whether the notice and the line show. They never approve, sign or open a gate.",
        "In a cloud session, it also names the other fix: allow `humanGates.promptApproval` on the default branch.",
    ] {
        assert!(rule.contains(text), "§7.1 must say {text}");
    }
    let ids: Vec<String> = vectors::load("adapter/claude-code.jsonl")
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .collect();
    for id in [
        "claude-code.cloud-start-without-grant-key",
        "claude-code.local-start-without-grant-key",
        "claude-code.cloud-start-with-grant-key",
        "claude-code.required-remote-start-without-grant-key",
        "claude-code.doctor-cloud-without-grant-key",
        "claude-code.doctor-cloud-with-grant-key",
        "claude-code.cloud-start-with-prompt-approval",
    ] {
        assert!(ids.iter().any(|known| known == id), "missing vector {id}");
    }
}
