//! Contract §8 states the harness read tools, the message ids, the command lists, the `jq` and
//! `json.tool` read forms and the subagent verb segments, and vectors pin each rule.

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

fn ids(file: &str) -> Vec<String> {
    vectors::load(file)
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .collect()
}

#[test]
fn contract_states_the_harness_read_tools_and_message_ids() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let reads = section(&contract, "Harness read tools");
    for text in [
        "| `claude-code` | `ToolSearch` |",
        "| `claude-code` | `ReadNotifications` | None |",
        "| `opencode` | None | |",
        "A name matches only under its own harness, exactly, in the same letter case.",
        "A call with any other shape is an unmapped tool.",
        "A harness read tool is a read in every step.",
        "The signing scan of command-like arguments still applies.",
    ] {
        assert!(
            reads.contains(text),
            "§8 Harness read tools must say {text}"
        );
    }
    let messages = section(&contract, "Message tools");
    for text in [
        "the `to` argument of `SendMessage` names an agent, not a path.",
        "Every other argument keeps the rule for unmapped tools.",
        "The tool stays denied in `questions` and `plan-approval`.",
        "Every string of such a tool's arguments passes the signing scan, as for a message tool.",
    ] {
        assert!(messages.contains(text), "§8 Message tools must say {text}");
    }
    let planning = section(&contract, "Planning steps");
    assert!(
        planning.contains("So are the harness read tools of the harness in use"),
        "§8 Planning steps must allow the harness read tools"
    );
}

#[test]
fn contract_states_command_lists_and_the_new_read_forms() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let lists = section(&contract, "Command lists");
    for text in [
        "it judges each part on its own. The line then passes when every part passes alone.",
        "a scoped commit form, `git add -- <path>…` or `git commit -m <message> -- <path>…`",
        "So `git add -- P && git commit -m M -- P` passes when each command passes alone.",
        "A part of any other kind keeps the rule for the whole line.",
        "that writes nothing, not even through a redirect;",
        "Known gap: the guard judges every part before any part runs.",
        "a line with more than 32 parts;",
        "a background job",
        "a line with a signing command or an update of the core anywhere in it.",
    ] {
        assert!(lists.contains(text), "§8 Command lists must say {text}");
    }
    let forms = section(&contract, "Read forms");
    for text in [
        "| `jq` |",
        "`python3 -I [-B] -m json.tool [OPTIONS] [FILE]`",
        "`jq -i`, `jq --in-place` and every other `jq` option are not read forms.",
        "`json.tool` with a second operand writes that file",
        "So `python3 -m json.tool` is a read only in `questions` and `plan-approval`",
        "no folder with any `__init__.*` file",
    ] {
        assert!(forms.contains(text), "§8 Read forms must say {text}");
    }
    let adapter = section(&contract, "The Claude Code adapter");
    for text in [
        "each command segment that holds the program word only looks at it by name.",
        "A pipeline stays one segment.",
        "So `cd /src/adlc-next && git status` names no verb.",
        "`cp /usr/local/bin/adlc-next /tmp/x && /tmp/x done` do.",
    ] {
        assert!(
            adapter.contains(text),
            "§8 The Claude Code adapter must say {text}"
        );
    }
}

#[test]
fn vectors_pin_each_new_rule() {
    let tool_before = ids("path-rules/tool-before.jsonl");
    for id in [
        "tool-before.questions-harness-read-tool-search-allowed",
        "tool-before.approval-harness-read-notifications-allowed",
        "tool-before.questions-harness-read-tool-other-harness-denied",
        "tool-before.questions-harness-read-tool-letter-case-denied",
        "tool-before.questions-harness-read-tool-extra-argument-denied",
        "tool-before.questions-harness-read-notifications-argument-denied",
        "tool-before.questions-harness-other-tool-denied",
        "tool-before.build-send-message-id-not-a-path-allowed",
        "tool-before.build-send-message-path-argument-denied",
        "tool-before.build-send-message-other-harness-denied",
        "tool-before.approval-send-message-denied",
        "tool-before.questions-command-list-reads-allowed",
        "tool-before.plan-command-list-scoped-commit-allowed",
        "tool-before.build-command-list-scoped-commit-allowed",
        "tool-before.questions-command-list-reads-and-commit-allowed",
        "tool-before.plan-git-chain-allowed",
        "tool-before.build-git-chain-allowed",
        "tool-before.plan-command-list-writer-and-commit-denied",
        "tool-before.build-command-list-copy-and-commit-denied",
        "tool-before.plan-command-list-substitution-in-commit-denied",
        "tool-before.plan-command-list-frozen-commit-denied",
        "tool-before.build-command-list-redirect-and-commit-denied",
        "tool-before.plan-command-list-redirect-and-commit-denied",
        "tool-before.plan-command-list-part-outside-denied",
        "tool-before.plan-command-list-link-denied",
        "tool-before.plan-command-list-background-denied",
        "tool-before.plan-command-list-substitution-denied",
        "tool-before.questions-command-list-signing-denied",
        "tool-before.questions-command-list-printf-assign-denied",
        "tool-before.questions-command-list-module-then-json-tool-denied",
        "tool-before.plan-command-list-redirect-part-denied",
        "tool-before.questions-printf-assign-denied",
        "tool-before.read-form-json-tool-bare-extension-package-denied",
        "tool-before.build-send-message-signing-text-denied",
        "tool-before.read-form-jq-questions-allowed",
        "tool-before.read-form-jq-in-place-denied",
        "tool-before.read-form-jq-unknown-option-denied",
        "tool-before.read-form-json-tool-isolated-plan-allowed",
        "tool-before.read-form-json-tool-bare-questions-allowed",
        "tool-before.read-form-json-tool-bare-module-in-root-denied",
        "tool-before.read-form-json-tool-bare-plan-denied",
        "tool-before.read-form-json-tool-output-file-denied",
    ] {
        assert!(
            tool_before.iter().any(|known| known == id),
            "missing vector {id}"
        );
    }
    assert!(
        ids("adapter/claude-code.jsonl")
            .iter()
            .any(|id| id == "claude-code.subagent-verb-word-in-other-segment"),
        "missing vector claude-code.subagent-verb-word-in-other-segment"
    );
}

#[test]
fn contract_states_timeout_inline_code_and_here_document_data() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let lists = section(&contract, "Command lists");
    assert!(
        lists.contains("A redirect to a plain `/dev/null`, such as `> /dev/null` or `2>/dev/null`, writes no file."),
        "§8 Command lists must say that a /dev/null redirect writes no file"
    );
    let forms = section(&contract, "Read forms");
    assert!(
        forms.contains("| `git` | `git --version`, with `--version` as the last word."),
        "§8 Read forms must list `git --version`"
    );
    let timeout = section(&contract, "Commands under `timeout`");
    for text in [
        "The guard judges `timeout <duration> <command>` by `<command>`.",
        "`<command>` starts with a known runner, `git`, a program from the read-only list or a read form",
        "Every other `timeout` command keeps the rule for unknown commands.",
        "so `timeout 5 cd src` is not a move.",
    ] {
        assert!(
            timeout.contains(text),
            "§8 Commands under `timeout` must say {text}"
        );
    }
    let inline = section(&contract, "Inline interpreter writes");
    for text in [
        "The guard does not read inline interpreter code for the files it writes",
        "The next action names write, edit or apply_patch for that path instead of inline code.",
    ] {
        assert!(
            inline.contains(text),
            "§8 Inline interpreter writes must say {text}"
        );
    }
    let hidden = section(&contract, "Hidden code, heredocs and nesting");
    for text in [
        "Reserved text in a here-document body is data, and is not denied, when all of these hold:",
        "each here-document goes to a plain `cat` or `tee`",
        "that command writes only data files: names that end in `.md` or `.txt`, with no path part that starts with `.`, or `/dev/null`.",
        "the line has exactly one here-document and no carriage return.",
        "It writes at least one such file, so the body does not only go to the screen.",
        "the command is not in a pipe, so the body reaches no other program;",
        "the line is one command.",
        "outside the bodies, the line holds only printable ASCII, tabs and line breaks.",
        "A `#` can start a comment, and `<<` in a comment starts no here-document;",
        "each delimiter is `NAME`, `'NAME'` or `\"NAME\"`, with only ASCII letters, digits and `_`.",
        "A line that writes a file from the body and then runs it has a second command, so it stays denied.",
        "Any other here-document with reserved text is denied as a parse error.",
    ] {
        assert!(
            hidden.contains(text),
            "§8 Hidden code, heredocs and nesting must say {text}"
        );
    }
}
