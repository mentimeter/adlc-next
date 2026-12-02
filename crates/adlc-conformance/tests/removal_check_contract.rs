//! The contract states the `removal` signal and the `removal-check` step, and vectors pin them.
use adlc_conformance::vectors;
use std::fs;

fn read(path: &str) -> String {
    fs::read_to_string(vectors::repo_root().join(path)).unwrap()
}

/// The text between two headings, with whitespace collapsed.
fn section(contract: &str, start: &str, end: &str) -> String {
    let from = contract
        .find(start)
        .unwrap_or_else(|| panic!("contract has {start}"));
    let to = from
        + contract[from..]
            .find(end)
            .unwrap_or_else(|| panic!("contract has {end}"));
    contract[from..to]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn signals_contract_states_the_removal_rules() {
    let contract = read("docs/contract.md");
    assert!(contract.contains("| `removal` | `plan`, `build` and `removal-check` |"));
    assert!(
        contract.contains("| `removal` | Yes |"),
        "a harness judge may leave out removal"
    );
    let text = section(&contract, "#### `removal`", "#### `lint-ignore`");
    for line in [
        "These words raise `removal`: `deprecate`,",
        "These words join the request judgment: `remove`,",
        "When that judgment is unavailable or unsure, the core adds the signal.",
        "It deletes a code file. A move does not count",
        "It removes a name that a code file defined at the base, and no changed file defines that name now.",
        "names that start with `test`, in any letter case;",
    ] {
        assert!(text.contains(line), "§5 `removal` must say {line}");
    }
}

#[test]
fn steps_contract_states_the_removal_check() {
    let contract = read("docs/contract.md");
    let steps = section(
        &contract,
        "## 6. Steps",
        "#### The core's checks and the agent's own runs",
    );
    assert!(steps.contains(
        "| `removal-check` | Deletes or rewrites new tests of removed behavior | No added test line uses a removed name or file, unless its test asserts the absence | `removal` |"
    ));
    assert!(
        !steps.contains("`rollback-note`, `removal-check`"),
        "removal-check is built"
    );
    let text = section(
        &contract,
        "#### `removal-check`",
        "#### The core's checks and the agent's own runs",
    );
    for line in [
        "A removed name counts only when no code file at `HEAD` still uses it as a whole word.",
        "The test asserts the absence when that line, or a line up to three lines before or after it, holds an absence mark:",
        "`done` refuses and lists up to ten such lines",
        "delete each listed test, or rewrite it to assert that the removed behavior is gone.",
        "A pass writes no statement. The gate does not repeat the check.",
    ] {
        assert!(text.contains(line), "§6 `removal-check` must say {line}");
    }
}

#[test]
fn vectors_pin_the_removal_signal_and_its_step() {
    let rules = read("conformance/vectors/signals/rules.jsonl");
    for id in [
        "signals.removal.request-strong",
        "signals.removal.request-weak-judge-add",
        "signals.removal.request-weak-judge-none",
        "signals.removal.request-weak-no-key",
        "signals.removal.diff-deleted-code-file",
        "signals.removal.diff-removed-name",
        "signals.removal.diff-moved-name",
        "signals.removal.diff-moved-file",
        "signals.removal.diff-deleted-test-file",
    ] {
        assert!(
            rules.contains(&format!("{{\"id\":\"{id}\"")),
            "rules vector {id}"
        );
    }
    let steps = read("conformance/vectors/signals/steps.jsonl");
    assert!(steps.contains("{\"id\":\"steps.removal-adds-removal-check\""));
}
