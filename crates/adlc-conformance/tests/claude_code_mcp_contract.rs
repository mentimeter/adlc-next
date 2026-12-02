//! The contract states the rules of the `adlc_next` MCP tool under Claude Code, and vectors pin them.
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
fn contract_states_the_mcp_tool_rules() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let rule = section(
        &contract,
        "#### The `adlc_next` MCP tool",
        "#### Chat approval",
    );
    for text in [
        "Claude Code starts it as `adlc-next mcp`.",
        "The action is the core op of the same name, as in the OpenCode tool.",
        "The tool has no owner action: no `approve`, `confirm`, `stop`, `grant`, `update` or `archive`.",
        "The `pre-tool-use` hook judges every call to the tool:",
        "A call with `agent_id` must name its child session `<session_id>:<agent_id>`.",
        "Such an input never reaches the reading of unmapped tools.",
        "An input that the hook would deny gets a `bad-request` refusal as an error result, and no core request.",
        "the server applies the check of \"The launch environment under Claude Code\" to the session that the call names, before it reads a grant or an eval config.",
        "The guard denies an agent command that runs `adlc-next mcp`, in the shell or in inline code.",
    ] {
        assert!(rule.contains(text), "§8 must say {text}");
    }
    let adapter = section(
        &contract,
        "#### The Claude Code adapter",
        "#### The `adlc_next` MCP tool",
    );
    assert!(adapter.contains(
        "The **agent verbs** are `start`, `next`, `done`, `answer`, `status` and `why`. As a fallback, the agent runs them in the shell"
    ));
    let lifecycle = section(
        &contract,
        "#### Disable, enable or uninstall",
        "#### Update the core",
    );
    for text in [
        "Enable adds the entry under `mcpServers` only when no server has the name `adlc-next`.",
        "Removal removes the entry only when it is exactly the adapter's entry.",
    ] {
        assert!(lifecycle.contains(text), "§7.1 must say {text}");
    }

    let ids: Vec<String> = vectors::load("adapter/claude-code.jsonl")
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .chain(
            vectors::load("path-rules/tool-before.jsonl")
                .unwrap()
                .iter()
                .filter_map(|case| case.value["id"].as_str().map(str::to_string)),
        )
        .collect();
    for id in [
        "claude-code.mcp-tool-runs-agent-verbs",
        "claude-code.mcp-owner-actions-denied",
        "claude-code.mcp-subagent-session",
        "claude-code.mcp-launch-grant-not-in-launch-environment",
        "claude-code.mcp-eval-not-in-launch-environment",
        "claude-code.mcp-server-verb-denied",
        "tool-before.mcp-server-verb",
        "tool-before.mcp-server-verb-inline",
    ] {
        assert!(ids.iter().any(|known| known == id), "missing vector {id}");
    }
}
