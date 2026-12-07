use adlc_conformance::vectors;
use std::fs;

/// The text between two headings of the contract, with each run of white space as one space.
fn section(contract: &str, heading: &str, next: &str) -> String {
    let from = contract
        .find(heading)
        .unwrap_or_else(|| panic!("contract has {heading}"));
    let to = from
        + contract[from..]
            .find(next)
            .unwrap_or_else(|| panic!("{next} follows {heading}"));
    contract[from..to]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn contract() -> String {
    fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap()
}

#[test]
fn contract_states_the_proof_of_reviewer_answers_and_verdicts() {
    let contract = contract();
    let rule = section(
        &contract,
        "#### Review: proof of reviewer answers and verdicts",
        "#### Review: fixes",
    );
    for text in [
        "A harness-route reviewer answer and every verifier verdict file are files in the branch.",
        "The core cannot see who wrote a file.",
        "| Statement mark | Every statement with a harness-route reviewer answer | `missingCapabilities` holds `reviewer-model-proof` (§9.2).",
        "| Subagent call | The harness reports `toolHook` and `subagents` (§7.4) | `done` takes a reviewer answer or a verdict file only after the holder's allowed `task` or `subagent` call for that role. |",
        "| Provider check | A provider key exists | The provider checks each dismissal. A dismissal stands only when the provider upholds it. |",
        "| Owner | A dismissal that no provider checked, or a dismissed high or critical finding | The step hands over to the owner. |",
        "`done` refuses a changed answer or verdict file without that call.",
        "Only the core writes the record, from the tool hook.",
        "A record that is missing, unreadable or changed never counts as present.",
        "On a harness that does not report both capabilities, `done` does not refuse.",
        "The check is a packet-only call as `reviewer.dismissal`.",
        "A dismissal that the provider does not uphold counts as confirmed.",
        "A failed or invalid check refuses `done`.",
        "It does not show that the subagent wrote the file, that it read its packet, or which model ran.",
        "It does not read the repository or run code.",
        "The verifier does not check low findings.",
    ] {
        assert!(
            rule.contains(text),
            "§6 Review: proof of reviewer answers and verdicts must say {text}"
        );
    }
    let rounds = section(
        &contract,
        "#### Review: rounds",
        "#### Review: duplicate findings",
    );
    assert!(rounds.contains(
        "A medium finding that the verifier dismisses needs a person, unless a provider upheld the dismissal"
    ));
    for text in [
        "A handover for a dismissal can leave confirmed findings of the same round unfixed:",
        "Its reason names each such finding by id, severity, path and line, not by the reviewer's text.",
        "`accept` does not pass the step. The fixer gets the confirmed findings, and review goes on as after any fix.",
        "If the tree changed after the handover, `done` refuses. The next action is to restore the reviewed tree.",
        "`an_owner_accept_of_a_dismissal_sends_the_confirmed_findings_to_the_fixer`",
        "`owner_accept_of_a_mixed_dismissal_names_the_fix_and_sends_the_finding_to_the_fixer`",
        "The handover question and the confirmation page say this effect of `accept`.",
        "A dismissal handover with unfixed confirmed findings is the exception: see below. |",
    ] {
        assert!(rounds.contains(text), "§6 Review: rounds must say {text}");
    }
    let ids: Vec<String> = vectors::load("path-rules/tool-before.jsonl")
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .collect();
    for id in [
        "tool-before.review-dispatch-record-write-denied",
        "tool-before.review-dispatch-record-shell-write-denied",
    ] {
        assert!(ids.iter().any(|known| known == id), "missing vector {id}");
    }
    let statement = section(
        &contract,
        "### 9.2 A statement",
        "#### Stored bytes and the chain",
    );
    for text in [
        "`needsPerson` for a dismissed high or critical finding and for a dismissal that no provider checked",
        "| `reviewer-model-proof` | A reviewer answer came through the harness route. The core cannot prove which model wrote it",
    ] {
        assert!(statement.contains(text), "§9.2 must say {text}");
    }
}

#[test]
fn contract_states_the_reviewer_choice_of_a_fix_round() {
    let contract = contract();
    let rule = section(
        &contract,
        "#### Review: choosing reviewers",
        "#### Review: the later-round packet",
    );
    for text in [
        "A later round reviews the diff of the fix. The core chooses its reviewers again, from that diff:",
        "each reviewer that raised a confirmed finding;",
        "each reviewer of a signal that the diff rules (§5) raise on the diff of the fix, or cannot decide without a judgment;",
        "each reviewer that a path or size rule chooses for the diff of the fix.",
        "so a fix cannot turn them off.",
        "A fix that changes only run data adds no reviewer.",
    ] {
        assert!(
            rule.contains(text),
            "§6 Review: choosing reviewers must say {text}"
        );
    }
}
