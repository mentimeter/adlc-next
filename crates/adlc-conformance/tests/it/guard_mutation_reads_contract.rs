//! Contract §8 states the read forms that the mutation step needs: wait loops with `!` and a
//! discard after `done`, `jq` file globs from the run folder, reads that may follow an agent
//! verb in a command list, and inline Python that stays refused. Vectors pin each allowed
//! form and the nearby forms that stay denied.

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

fn assert_says(section: &str, heading: &str, texts: &[&str]) {
    for text in texts {
        assert!(section.contains(text), "§8 {heading} must say {text}");
    }
}

#[test]
fn contract_states_the_wait_loop_and_glob_forms_in_build_steps() {
    let heading = "Read-only forms in build steps";
    assert_says(
        &section(&contract(), heading),
        heading,
        &[
            "After `done`, only a redirect that writes no file may follow, such as `2>/dev/null` or `2>&1`.",
            "`!` before a pipeline, such as `while ! test -s out.log; do sleep 1; done`. It only inverts the exit status.",
            "a `jq` read form (\"Read forms\") whose file operands may be globs, such as `jq -r .status output/*.json`.",
            "holds a `/` and does not start with `-`.",
            "`until … done 2>err.log`, `until … done > copy.log`",
            "`!` before a command that the proof refuses, such as `while ! touch out.log; do sleep 1; done`",
            "such as `jq . *.json` or `jq . -*/a.json`;",
        ],
    );
}

#[test]
fn contract_limits_inline_python_to_read_only_code() {
    let contract = contract();
    let heading = "Inline interpreter writes";
    assert_says(
        &section(&contract, heading),
        heading,
        &[
            "So such a command has unknown writes, in every step and with every option, `-I` included, unless the code passes",
            "\"Read-only inline code\". Where a step denies unknown writes",
            "For Python, it also names the fixed read forms `jq` and `python3 -I -m json.tool` (\"Read forms\").",
        ],
    );
    assert!(
        !contract.contains("#### Inline Python reads"),
        "§8 has no read form for inline Python code"
    );
}

#[test]
fn contract_states_the_reads_that_may_follow_an_agent_verb() {
    let contract = contract();
    let heading = "Agent verbs in a command list";
    assert_says(
        &section(&contract, heading),
        heading,
        &[
            "Parts that read no state may follow it, such as `adlc-next status; date`.",
            "The exception is a part that reads no file, no folder and no state of the run: `date` in its read form without `-r`, `-rFILE`, `--reference` or `--reference=`, `echo` with literal words, and `pwd` or `true` alone, each with no assignment and no redirect.",
            "So `adlc-next done; cat out.log`, `adlc-next done; date > now.txt` and `adlc-next status; adlc-next done` do not qualify.",
        ],
    );
    let heading = "Command lists";
    assert_says(
        &section(&contract, heading),
        heading,
        &["Only parts that read no state of the run may follow the verb, such as `date`."],
    );
}

#[test]
fn vectors_pin_each_form_and_the_forms_that_stay_denied() {
    let cases = vectors::load("path-rules/tool-before.jsonl").unwrap();
    let mut tools = vectors::load("adapter/claude-code-tools.jsonl").unwrap();
    tools.extend(cases);
    let decision = |id: &str| {
        tools
            .iter()
            .find(|case| case.value["id"] == id)
            .unwrap_or_else(|| panic!("missing vector {id}"))
            .value["expect"]["decision"]
            .as_str()
            .unwrap()
            .to_string()
    };
    for id in [
        "tool-before.mutation-while-not-test-loop-allowed",
        "tool-before.mutation-until-loop-discard-after-done-allowed",
        "tool-before.mutation-while-not-loop-in-run-folder-allowed",
        "claude-code-tools.monitor-wait-loop-not-test-allowed",
        "tool-before.mutation-jq-file-glob-in-run-folder-allowed",
        "tool-before.mutation-jq-version-in-run-folder-allowed",
        "tool-before.mutation-jq-color-in-run-folder-allowed",
        "tool-before.build-jq-file-glob-in-run-folder-opencode-allowed",
        "tool-before.mutation-agent-verb-then-date-allowed",
        "tool-before.mutation-agent-verb-done-then-date-allowed",
        "tool-before.questions-agent-verb-done-and-date-allowed",
        "tool-before.mutation-agent-verb-then-pwd-allowed",
        "tool-before.mutation-inline-python-isolated-read-allowed",
        "tool-before.opencode-agent-verb-then-date-allowed",
    ] {
        assert_eq!(decision(id), "allow", "{id}");
    }
    for id in [
        "tool-before.mutation-while-not-writer-loop-denied",
        "tool-before.mutation-not-writer-redirect-denied",
        "tool-before.mutation-until-loop-file-redirect-after-done-denied",
        "tool-before.mutation-while-not-loop-run-folder-write-denied",
        "tool-before.questions-not-pipeline-denied",
        "claude-code-tools.monitor-wait-loop-not-writer-denied",
        "tool-before.mutation-jq-bare-glob-in-run-folder-denied",
        "tool-before.mutation-jq-dash-glob-in-run-folder-denied",
        "tool-before.mutation-jq-glob-in-place-in-run-folder-denied",
        "tool-before.mutation-jq-expanded-glob-in-run-folder-denied",
        "tool-before.mutation-jq-glob-redirect-in-run-folder-denied",
        "tool-before.mutation-inline-python-class-pattern-module-denied",
        "tool-before.mutation-inline-python-class-pattern-raw-io-denied",
        "tool-before.mutation-inline-python-scratchpad-write-denied",
        "tool-before.mutation-agent-verb-then-date-joined-reference-denied",
        "tool-before.mutation-inline-python-source-write-denied",
        "tool-before.mutation-inline-python-frozen-write-denied",
        "tool-before.mutation-inline-python-built-path-write-denied",
        "tool-before.mutation-inline-python-mode-variable-denied",
        "tool-before.mutation-inline-python-os-denied",
        "tool-before.mutation-inline-python-module-attribute-denied",
        "tool-before.mutation-inline-python-dunder-denied",
        "tool-before.mutation-inline-python-eval-denied",
        "tool-before.mutation-inline-python-fstring-field-write-denied",
        "tool-before.mutation-inline-python-not-isolated-names-form",
        "tool-before.mutation-inline-python-substitution-writer-denied",
        "tool-before.mutation-agent-verb-then-cat-denied",
        "tool-before.mutation-agent-verb-then-date-reference-denied",
        "tool-before.mutation-agent-verb-then-date-redirect-denied",
        "tool-before.mutation-agent-verb-then-verb-denied",
        "tool-before.mutation-agent-verb-then-expansion-denied",
        "tool-before.mutation-agent-verb-then-touch-denied",
    ] {
        assert_eq!(decision(id), "deny", "{id}");
    }
}
