use adlc_conformance::vectors;
use std::fs;

/// The text of a `####` section of the contract, with whitespace joined.
fn section(contract: &str, heading: &str) -> String {
    let from = contract
        .find(&format!("#### {heading}\n"))
        .unwrap_or_else(|| panic!("contract has #### {heading}"));
    let body = &contract[from + 5..];
    let to = body.find("\n#### ").map_or(body.len(), |at| at);
    body[..to].split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn contract_states_the_message_tools_and_the_push_rule() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let tools = section(&contract, "Message tools");
    for text in [
        "| `claude-code` | `mcp__claude-code-remote__send_message` |",
        "| `opencode` | None |",
        "A name matches only under its own harness, exactly, in the same letter case.",
        "A message tool is a read in every step.",
        "Every string of its arguments passes the signing scan, as for a rendered page.",
        "Its arguments still pass the launch-variable checks",
        "Known limit: the tool can also reach the owner's other sessions",
        "The harness in use is the `harness` field of `tool-before`",
    ] {
        assert!(tools.contains(text), "§8 Message tools must say {text}");
    }
    let planning = section(&contract, "Planning steps");
    for text in [
        "`adlc_next` and the message tools of the harness in use",
        "The denial's next action names only tools of the harness in use.",
        "`git push`, in any form, is denied.",
        "The next action says that pushing waits until a later step.",
        "A harness hook, such as a Stop hook of a cloud session that asks for unpushed commits, does not change this rule.",
    ] {
        assert!(planning.contains(text), "§8 Planning steps must say {text}");
    }
    let adapter = section(&contract, "The Claude Code adapter");
    assert!(
        adapter.contains("`tool-before` carries `harness: \"claude-code\"`."),
        "§8 The Claude Code adapter must name the harness field"
    );

    let ids: Vec<String> = vectors::load("path-rules/tool-before.jsonl")
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .collect();
    for id in [
        "tool-before.questions-message-tool-allowed",
        "tool-before.approval-message-tool-allowed",
        "tool-before.questions-message-tool-other-harness-denied",
        "tool-before.approval-message-tool-other-harness-denied",
        "tool-before.questions-message-tool-letter-case-denied",
        "tool-before.questions-message-tool-other-server-denied",
        "tool-before.questions-message-tool-prefix-denied",
        "tool-before.questions-claude-code-session-tool-denied",
        "tool-before.questions-claude-code-builtin-message-denied",
        "tool-before.questions-claude-code-openchamber-denied",
        "tool-before.questions-message-tool-signing-command-denied",
        "tool-before.approval-message-tool-signing-text-denied",
        "tool-before.build-message-tool-path-message-allowed",
        "tool-before.build-message-tool-other-harness-path-denied",
        "tool-before.questions-git-push-waits",
        "tool-before.approval-git-push-waits",
        "tool-before.questions-opencode-git-push-waits",
    ] {
        assert!(ids.iter().any(|known| known == id), "missing vector {id}");
    }
    let adapter_ids: Vec<String> = vectors::load("adapter/claude-code.jsonl")
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .collect();
    assert!(
        adapter_ids
            .iter()
            .any(|id| id == "claude-code.message-tool-launch-checks"),
        "missing vector claude-code.message-tool-launch-checks"
    );
}
