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
        "Claude Code starts it as `adlc-next mcp`, with `ADLC_NEXT_HARNESS=claude-code` from the server entry.",
        "The server refuses to start when `ADLC_NEXT_HARNESS` is not `claude-code`.",
        "A subagent's child session `<session_id>:<agent_id>` has no record of its own. The record of `<session_id>` covers it.",
        "Without a covering record, or with an unusable one, the server replies with a `launch-environment` refusal, and no verb runs.",
        "The action is the core op of the same name, as in the OpenCode tool.",
        "The tool has two owner actions, `approve` and `chat-stop`. `approve` relays the owner's chat approval of a plan, and signs only where the run's trusted base allows it",
        "`chat-stop` relays the owner's word to stop the run, under the same opt-in (see \"Stop in the chat under Claude Code\").",
        "Each takes only `session`, `action`, `run`, `question` and `reply`; the hook and the server deny any other field. The tool has no `confirm`, `stop`, `grant`, `update` or `archive` action.",
        "The `pre-tool-use` hook judges every call to the tool:",
        "A call with `agent_id` must name its child session `<session_id>:<agent_id>`.",
        "Such an input never reaches the reading of unmapped tools.",
        "An input that the hook would deny gets a `bad-request` refusal as an error result, and no core request.",
        "the server applies the check of \"The launch environment under Claude Code\" with the covering record, before it reads a grant or an eval config.",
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
        "The **agent verbs** are `start`, `next`, `done`, `answer`, `status`, `why` and `rebase`. As a fallback, the agent runs them in the shell"
    ));
    let lifecycle = section(
        &contract,
        "#### Disable, enable or uninstall",
        "#### Update the core",
    );
    for text in [
        "Enable adds the entry under `mcpServers` only when no server has the name `adlc-next`.",
        "Removal removes the entry only when it is exactly the adapter's entry.",
        "Also merges the hooks into `.claude/settings.json` of the current repository, and the MCP server into `.mcp.json` at its root.",
        "Removes the adapter's MCP server from the user's config file and from `.mcp.json` of the current repository.",
        "The same rules apply to `.mcp.json` at the repository root, with the rules for a repository file: a symlinked `.mcp.json` is refused.",
    ] {
        assert!(lifecycle.contains(text), "§7.1 must say {text}");
    }

    let config = section(
        &contract,
        "#### Claude Code's config files",
        "#### Stopping a run and the dashboard",
    );
    for text in [
        "With or without an open run, the guard denies a tool call that names a write to a file that sets Claude Code's hooks, MCP servers or launch environment.",
        "`.claude.json` in `CLAUDE_CONFIG_DIR` and in the home folder;",
        "`.mcp.json` in the repository root and in `CLAUDE_PROJECT_DIR`.",
        "The denial says \"Agents must not write Claude Code's settings or MCP server config.\"",
    ] {
        assert!(config.contains(text), "§8 must say {text}");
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
        "claude-code.mcp-server-needs-claude-code",
        "claude-code.mcp-session-without-record",
        "claude-code.config-write-denied",
        "claude-code.config-write-denied-in-run",
        "tool-before.mcp-server-verb",
        "tool-before.mcp-server-verb-inline",
    ] {
        assert!(ids.iter().any(|known| known == id), "missing vector {id}");
    }
}

#[test]
fn contract_states_the_mcp_line_of_doctor() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let section = section(
        &contract,
        "#### The `adlc_next` MCP tool",
        "#### Chat approval",
    );
    for text in [
        "Doctor then prints one `claude-code-mcp:` line.",
        "A Claude Code **cloud session** is one whose shell has `CLAUDECODE` set and `CLAUDE_CODE_REMOTE` set to `true`.",
        "It loads the servers of `.mcp.json` at the repository root. It does not always load MCP servers from the user's config file (§7.1), even when `claude mcp list` shows them.",
        "A cloud session can give the agent the `adlc_next` tool as a **deferred tool**: the tool is in the session's list of deferred tools, and the agent loads it with `ToolSearch` before the first call.",
        "So in a cloud session, doctor and the session-start hook never say that the session has no `adlc_next` tool, unless `.mcp.json` names the server. They say how to load the tool: `ToolSearch` with query `select:mcp__adlc-next__adlc_next`. When `ToolSearch` finds no such tool, the agent runs the agent verbs in the shell.",
        "`claude-code-mcp: ok (<file>)` when `.mcp.json` at the repository root has an `adlc-next` server, or otherwise when the user's config file has one and the session is not a cloud session.",
        "`claude-code-mcp: unsure: this is a Claude Code cloud session, and the `adlc-next` server is only in <file>, which a cloud session does not always load when it starts. …` when only the user's config file has the server, in a cloud session.",
        "`claude-code-mcp: missing: …. Fix: …` when no file has the server, in a Claude Code shell. In a cloud session, it also says how to load the tool.",
        "| Only the user's config file has the server, and `CLAUDE_CODE_REMOTE` is `true` | Says that the session may hold the `adlc_next` tool as a deferred tool, and why the core is not sure. It says to load the tool with `ToolSearch` query `select:mcp__adlc-next__adlc_next`, and names the session id for it. When `ToolSearch` finds no such tool, it gives the shell verbs. |",
        "| No file has the server, and `CLAUDE_CODE_REMOTE` is `true` | The same, with its own reason. |",
        "the fix says that a person runs `adlc-next enable --only claude-code --project` in the repository, which adds the `adlc-next` entry of [mcp.json](../adapters/claude-code/mcp.json) under `mcpServers` in `.mcp.json` at the repository root, commits `.mcp.json`, and starts a new session.",
    ] {
        assert!(section.contains(text), "§8 must say {text}");
    }
    let ids: Vec<String> = vectors::load("adapter/claude-code.jsonl")
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .collect();
    for id in [
        "claude-code.mcp-cloud-session-user-config-deferred-tool",
        "claude-code.session-start-cloud-user-file-deferred-tool",
        "claude-code.session-start-cloud-no-server-deferred-tool",
        "claude-code.mcp-local-session-loads-user-config",
        "claude-code.mcp-cloud-session-loads-project-config",
    ] {
        assert!(ids.iter().any(|known| known == id), "missing vector {id}");
    }
}

#[test]
fn contract_states_the_reply_window_the_reply_field_and_the_relay() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let rule = section(
        &contract,
        "#### The `adlc_next` MCP tool",
        "#### Chat approval",
    );
    for text in [
        "| `reply` | Only for `answer`, `approve` and `chat-stop`: the owner's own words, as in the OpenCode tool. |",
        "The hook and the server deny `reply` on any other action.",
        "Claude Code gives up on a tool call after 60 s. So the server runs each call in its own thread, with a reply window of 45 s,",
        "Otherwise the result is `ok: true` with `running`, which holds `action` and `seconds`, and a `text`.",
        "The same call again, with the same `session`, waits for the running request, within a new window. It does not start a new core request.",
        "A core request that panics or cannot start replies `core-failed`, so the session never stays blocked.",
        "`status` from the session gets the `running` reply without a core request.",
        "The server writes the replies in the order of the requests.",
        "Any other call from the session gets a `call-running` refusal as an error result, and no core request.",
        "At the end of its input, the server waits for the core requests that still run.",
    ] {
        assert!(rule.contains(text), "§8 must say {text}");
    }
    let relay = section(
        &contract,
        "#### Packet field: `answerElsewhere`",
        "#### Status field: `updateElsewhere`",
    );
    assert!(relay.contains(
        "the run id and the generation in words, without the commands. A message tool refuses a message that holds them"
    ));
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
        "claude-code.mcp-answer-takes-reply",
        "tool-before.build-message-tool-relayed-owner-question-allowed",
        "tool-before.build-message-tool-relayed-answer-command-denied",
    ] {
        assert!(ids.iter().any(|known| known == id), "missing vector {id}");
    }
}

#[test]
fn contract_states_the_hardened_adapter_rules() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let adapter = section(
        &contract,
        "#### The Claude Code adapter",
        "#### Owner questions under Claude Code",
    );
    for text in [
        "So the core denies an agent verb whose folder is in another repository, or in no repository it can read:",
        "The denial says \"The guard looks for runs only in the project's repository\".",
        "It covers every `Bash` line that names an agent verb",
        "The **effective folder** of a line is `cwd`, or the project folder without `cwd`, followed by each leading `cd`.",
        "Every folder that the line may run in must pass.",
        "After the leading `cd` commands, no command of the line may change the folder.",
        "A code runner runs an argument as code or as a command line:",
        "This hook rule is an early second layer.",
        "Known limit of this layer: it reads only the text of the line",
        "prove the folder it runs in\" when:",
        "`ADLC_NEXT_PROJECT=<folder>`, the real top-level folder of the project's Git repository, when the hook finds one.",
        "The command line also checks the folder of a **project verb** itself.",
        "The project verbs are `start`, `next`, `done`, `answer` and `rebase`",
        "The check reads where the verb runs, not the shell line",
        "It applies only with `ADLC_NEXT_HARNESS=claude-code`. OpenCode and a person at a terminal see no change.",
        "A nested repository, a sibling repository and a folder in no repository are refused.",
        "A missing, empty or relative `ADLC_NEXT_PROJECT`, or one in which the core cannot read a repository, is refused too.",
        "The refusal has the code `project-repository` and names both repositories.",
        "`status` and `why` only read, so they run in any folder.",
    ] {
        assert!(adapter.contains(text), "§8 must say {text}");
    }
    let files = section(
        &contract,
        "#### The adapter files",
        "#### Stopping a run and the dashboard",
    );
    for text in [
        "With or without an open run, and under both harnesses, the guard also denies a tool call that names a write to the installed adapter files or to the OpenCode config that loads them.",
        "The denial says \"Agents must not write the adlc-next adapter files or the harness config that loads them.\"",
        "A leading `~`, a leading `~/` in a word, and `$HOME` or `${HOME}`, bare or in double quotes, name the home folder.",
        "A line that names `HOME` in any other way, such as an assignment, keeps these spellings unresolved.",
        "A write target with an unresolved expansion is unproven.",
    ] {
        assert!(files.contains(text), "§8 must say {text}");
    }
    let outage = section(
        &contract,
        "`hook.mjs` selects the core in this order.",
        "`adlc-next doctor` reads the Claude Code settings files at every level:",
    );
    for text in [
        "It never runs a bare program name, because Windows looks for a bare name in the working folder first, and the agent can write there:",
        "The core also cannot start when it does not answer within 45 seconds.",
    ] {
        assert!(outage.contains(text), "§8 must say {text}");
    }
    let ids: Vec<String> = vectors::load("adapter/claude-code.jsonl")
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .collect();
    for id in [
        "claude-code.agent-verb-in-another-repository",
        "claude-code.agent-verb-line-in-another-repository",
        "claude-code.project-verb-in-another-repository",
        "claude-code.config-write-adapter-files",
        "claude-code.config-write-adapter-home-spellings",
    ] {
        assert!(ids.iter().any(|known| known == id), "missing vector {id}");
    }
}

#[test]
fn contract_states_the_outage_hardening() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let outage = section(
        &contract,
        "#### When the core cannot start",
        "#### Native owner questions",
    );
    for text in [
        "When `ADLC_NEXT_EVAL` is set in the adapter's environment, the adapter denies every guarded call during an outage, reads included, with or without a run entry.",
        "the first `.git` entry above the project path does not lead to a Git folder with a `HEAD` file",
        "| A `.git` entry that does not lead to a Git folder with a `HEAD` file | Blocked |",
    ] {
        assert!(outage.contains(text), "§8 must say {text}");
    }
    let late = section(
        &contract,
        "#### A missed reply limit",
        "The core answers in order.",
    );
    assert!(
        late.contains("the adapter denies the call, with or without a run entry. A late core is still running, so the outage rule of §8 does not apply."),
        "§7 must say that a late tool-before is denied"
    );
    let hook = section(
        &contract,
        "`hook.mjs` selects the core in this order.",
        "`adlc-next doctor` reads the Claude Code settings files at every level:",
    );
    for text in [
        "When the core fails for a reason other than the deadline, `hook.mjs` runs it once more within the same deadline.",
        "An error inside `hook.mjs` itself also counts as a core that cannot start",
    ] {
        assert!(hook.contains(text), "§8 must say {text}");
    }
    assert!(
        contract.contains("It keeps the nonce of a reply that arrives after its limit too, such as a late `start` reply."),
        "§7 must say that a late reply keeps its nonce"
    );
    assert!(
        contract.contains("`node` starts: a `node` path with a folder exists, and a bare `node` is in an absolute folder of doctor's `PATH`."),
        "§8 must say that doctor checks node"
    );
    let ids: Vec<String> = vectors::load("adapter/claude-code.jsonl")
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .collect();
    assert!(
        ids.iter()
            .any(|id| id == "claude-code.binary-missing.eval-denies-reads"),
        "missing vector claude-code.binary-missing.eval-denies-reads"
    );
}
