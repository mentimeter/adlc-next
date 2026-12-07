//! Contract §8 "Signing actions in messages", "Resuming the run's subagent" and "Agent
//! verbs in a command list", the leading `cd` of "Command lists", `-q` in "Scoped commit
//! forms", and the search exception of the subagent verb check: the contract states each
//! rule, and a vector pins each allowed form and each form that stays denied.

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

fn contract() -> String {
    fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap()
}

fn ids(file: &str) -> Vec<String> {
    vectors::load(file)
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .collect()
}

fn assert_says(section_text: &str, heading: &str, texts: &[&str]) {
    for text in texts {
        assert!(section_text.contains(text), "§8 {heading} must say {text}");
    }
}

#[test]
fn contract_states_how_a_message_is_read_for_signing_actions() {
    let contract = contract();
    let heading = "Signing actions in messages";
    assert_says(
        &section(&contract, heading),
        heading,
        &[
            "denies a signing action: a command that would sign, write certificate refs or take a reserved action if the reader ran it. Words that only name a signing step pass.",
            "A backtick marks a code span, not a substitution.",
            "A parse error alone is not an action",
            "So quotes, prose and code around a command do not hide it.",
            "A command that writes a file under `refs/adlc` or a `packed-refs` file is an action.",
            "A line with reserved markers may hold at most 512 words.",
            "The scan starts at most 2048 readings across all strings of one call.",
            "It joins line continuations",
            "So a substitution or a here-document that spans lines is read whole.",
            "with each backslash as `/` (a Windows path)",
            "comes before a word that starts with a capital letter.",
            "`adlc-next grant`, `confirm`, `reopen` and `archive` are actions in a message",
            "percent escapes decoded.",
            "A message cannot carry a runnable signing command to a peer, in prose, in quotes or in code.",
            "Under Claude Code, the `adlc_next` tool's `approve` action signs nothing without `humanGates.chatApproval`, and the shell form stays denied.",
            "With that opt-in, the core trusts the agent's relay, so a peer's words can become an approval",
            "Under OpenCode, the agent can relay an owner's approval with `approve`, but OpenCode has no message tools.",
            "The scan cannot tell a request from a quote. A runnable signing command is denied in both.",
            "Rendered pages keep the marker scan",
        ],
    );
    let heading = "Message tools";
    assert_says(
        &section(&contract, heading),
        heading,
        &[
            "The scan reads a message for signing actions",
            "The one exception resumes the caller's own subagent",
        ],
    );
}

#[test]
fn contract_states_when_send_message_resumes_the_run_s_subagent() {
    let heading = "Resuming the run's subagent";
    assert_says(
        &section(&contract(), heading),
        heading,
        &[
            "the caller resumes its own subagent while the step's packet dispatches the planner.",
            "the harness is `claude-code`;",
            "the arguments are `to`, `message` and an optional `summary`, all text;",
            "`to` is an agent id: letters, digits, `-` and `_`, at most 128 characters;",
            "the core has recorded the session `<caller>:<to>` with the caller as its parent.",
            "The guard reads the planner offer that the core records for the caller, and the offer has not expired.",
            "the packet that it sends the caller has a planner dispatch (\"Running planners and builders\");",
            "the hook records the owner's answers from the harness's own question prompt, and the open step then dispatches the planner.",
            "so it can resume its planner before it calls `next`;",
            "when a planner already runs for that offer, `<caller>:<to>` is that planner.",
            "The `tool-before.*-send-message-resume-planner-*` vectors pin that the same resume is allowed in `plan` and in `questions`.",
            "`prompt_answers_let_the_agent_resume_its_own_planner_before_next`",
            "The message text still passes the scan of \"Signing actions in messages\".",
            "Their context field `ownAgents` lists the agent ids that the core would find.",
            "Its reason starts with ``SendMessage cannot resume `<to>` here:`` and names the first rule that fails",
            "They also pin the resume with a raw agent id and a `summary`, and the denial that says why.",
            "`the_plan_step_planner_resumes_at_questions_in_the_dogfood_order`",
        ],
    );
}

#[test]
fn contract_states_agent_verbs_in_lists_the_leading_cd_and_quiet_commits() {
    let contract = contract();
    let heading = "Agent verbs in a command list";
    assert_says(
        &section(&contract, heading),
        heading,
        &[
            "the agent verb command piped into `head` or `tail`, such as `adlc-next done | head`;",
            "that command as the last part of a command list, such as `date && adlc-next done | head`.",
            "the command is `adlc-next [--run <id>] <verb> <word>…` with an agent verb and literal words, and no `--session`;",
            "`head` and `tail` take only a line or byte count",
            "in a list, the verb comes last, and only once.",
        ],
    );
    let heading = "Command lists";
    assert_says(
        &section(&contract, heading),
        heading,
        &[
            "A first part `cd <folder>` passes when `<folder>` is the repository root, written as one literal absolute path, and every separator of the line is `&&`.",
            "as the last part, under Claude Code, an agent verb",
        ],
    );
    let heading = "Scoped commit forms";
    assert_says(
        &section(&contract, heading),
        heading,
        &["`-q` or `--quiet` may come once before `--`, in either form"],
    );
    let heading = "The Claude Code adapter";
    assert_says(
        &section(&contract, heading),
        heading,
        &[
            "Searching text for the word counts as looking at it by name.",
            "each later program of the pipeline is `grep`, `egrep`, `fgrep`, `head`, `tail`, `wc` or `cut`.",
            "Text inside single quotes is data",
            "`ls /usr/local/bin/adlc-next | xargs -I X X done`",
        ],
    );
}

#[test]
fn vectors_pin_each_rule_of_issue_1165() {
    let tool_before = ids("path-rules/tool-before.jsonl");
    for id in [
        // Messages: names pass.
        "tool-before.plan-send-message-approved-word-allowed",
        "tool-before.questions-message-tool-cert-ref-name-allowed",
        "tool-before.questions-message-tool-verb-name-allowed",
        "tool-before.questions-message-tool-git-log-cert-ref-allowed",
        "tool-before.render-page-cert-ref-name-still-denied",
        // Messages: actions stay denied.
        "tool-before.questions-message-tool-quoted-approve-command-denied",
        "tool-before.questions-message-tool-joined-quotes-approve-denied",
        "tool-before.questions-message-tool-code-block-approve-denied",
        "tool-before.questions-message-tool-pipe-into-program-denied",
        "tool-before.questions-message-tool-push-cert-refspec-denied",
        "tool-before.questions-message-tool-variable-program-denied",
        "tool-before.questions-message-tool-which-substitution-denied",
        "tool-before.questions-message-tool-redirect-into-cert-ref-denied",
        "tool-before.questions-message-tool-long-line-denied",
        "tool-before.build-send-message-quoted-approve-denied",
        // The #1142 and #1150 vectors stay.
        "tool-before.approval-message-tool-signing-text-denied",
        "tool-before.build-send-message-signing-text-denied",
        "tool-before.approval-send-message-denied",
        // Resuming the run's subagent.
        "tool-before.questions-send-message-own-agent-allowed",
        "tool-before.approval-send-message-own-agent-allowed",
        "tool-before.questions-send-message-other-agent-denied",
        "tool-before.questions-send-message-own-agent-signing-denied",
        "tool-before.questions-send-message-own-agent-extra-argument-denied",
        "tool-before.questions-send-message-own-agent-opencode-denied",
        "tool-before.questions-send-message-odd-agent-id-denied",
        // Agent verbs in a command list.
        "tool-before.build-agent-verb-list-head-allowed",
        "tool-before.questions-agent-verb-list-head-allowed",
        "tool-before.questions-agent-verb-pipe-opencode-denied",
        "tool-before.questions-agent-verb-list-session-denied",
        "tool-before.questions-agent-verb-list-head-file-denied",
        "tool-before.questions-agent-verb-list-not-last-denied",
        "tool-before.questions-agent-verb-list-export-part-denied",
        // Plan commits.
        "tool-before.questions-commit-cd-root-commit-allowed",
        "tool-before.questions-commit-quiet-commit-allowed",
        "tool-before.questions-commit-trailing-log-allowed",
        "tool-before.questions-commit-cd-root-semicolon-denied",
        "tool-before.questions-commit-cd-other-denied",
        "tool-before.questions-commit-quiet-all-denied",
        "tool-before.questions-commit-quiet-no-verify-denied",
        "tool-before.plan-command-list-cd-denied",
        "tool-before.questions-commit-cd-root-later-semicolon-denied",
        // The independent review's findings.
        "tool-before.questions-message-tool-continuation-denied",
        "tool-before.questions-message-tool-multiline-substitution-denied",
        "tool-before.questions-message-tool-prose-install-into-cert-ref-denied",
        "tool-before.questions-message-tool-windows-path-denied",
        "tool-before.questions-message-tool-dotted-run-id-denied",
        "tool-before.questions-message-tool-zero-width-space-denied",
        "tool-before.questions-message-tool-grant-verb-denied",
        "tool-before.questions-message-tool-percent-encoded-endpoint-denied",
        "tool-before.questions-message-tool-next-then-approve-allowed",
    ] {
        assert!(
            tool_before.iter().any(|known| known == id),
            "missing vector {id}"
        );
    }
    assert!(
        ids("adapter/claude-code.jsonl")
            .iter()
            .any(|id| id == "claude-code.subagent-grep-names-no-verb"),
        "missing vector claude-code.subagent-grep-names-no-verb"
    );
}

#[test]
fn vectors_pin_the_planner_resume_in_plan_and_questions() {
    let tool_before = ids("path-rules/tool-before.jsonl");
    for id in [
        "tool-before.plan-send-message-resume-planner-allowed",
        "tool-before.questions-send-message-resume-planner-allowed",
        "tool-before.questions-send-message-resume-planner-not-found-denied",
    ] {
        assert!(
            tool_before.iter().any(|known| known == id),
            "missing vector {id}"
        );
    }
}
