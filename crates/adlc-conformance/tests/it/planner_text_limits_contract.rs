//! The contract says that the planner brief states each plan text limit, that a count of
//! existing tests must match `## Changed tests`, and what the agent does when a planner
//! ends without a report. Vectors pin the count rule and wrapped `## Changed tests` lines.
//! It also pins the child-wait next action and the version line.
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

fn contract() -> String {
    fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap()
}

#[test]
fn contract_says_the_brief_states_each_plan_text_limit() {
    let rule = section(
        &contract(),
        "#### Readability of the approved text",
        "#### Length of the approved text",
    );
    for text in [
        "Each planner brief states the targets of this table and of \"Length of the approved text\", not the refusal limits.",
        "It also states the rules against a parenthetical of three or more items and against a nested list in `## Behavior choices` and `## Out of scope`.",
        "The core builds that brief text from the same values that the checks use.",
    ] {
        assert!(rule.contains(text), "§4 must say {text}");
    }
}

#[test]
fn contract_says_a_count_of_existing_tests_matches_changed_tests() {
    let rule = section(
        &contract(),
        "#### Count of changed tests",
        "#### Behavior choices and implementation choices",
    );
    for text in [
        "a count of existing tests in the text above `---` must match `## Changed tests`.",
        "A count is a number followed by `existing tests` or `existing test files`. The number is in digits or a word from `zero` to `twenty`.",
        "Other phrases are not counts. Examples are `no existing tests`, `two existing test fixtures`",
        "The count must equal the number of files that `## Changed tests` lists, or zero without that section.",
        "Other counts, such as a count of new tests, are not checked.",
        "The refusal names the section and the line, quotes the phrase that it matched, and gives both numbers.",
    ] {
        assert!(rule.contains(text), "§4 must say {text}");
    }
    let ids: Vec<String> = vectors::load("planning/spec-readability.jsonl")
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .collect();
    for id in [
        "spec-readability.changed-tests-count-match",
        "spec-readability.changed-tests-count-mismatch",
        "spec-readability.changed-tests-count-digits",
        "spec-readability.changed-tests-count-without-section",
        "spec-readability.changed-tests-count-new-tests",
        "spec-readability.changed-tests-count-near-miss-no",
        "spec-readability.changed-tests-count-near-miss-fixtures",
        "spec-readability.changed-tests-count-near-miss-helpers",
        "spec-readability.changed-tests-count-near-miss-sentence-break",
    ] {
        assert!(ids.iter().any(|known| known == id), "missing vector {id}");
    }
}

#[test]
fn contract_says_what_to_do_when_a_planner_ends_without_a_report() {
    let rule = section(
        &contract(),
        "#### Running planners and builders",
        "#### Packet field: `questions`",
    );
    for text in [
        "A planner can end without a report to the agent. Each packet with a planner `dispatch` says what to do then:",
        "The agent calls `done` anyway. The core checks the plan files, not the report.",
        "When `ticket.json` or `spec.md` is missing, `done` refuses with `<file> is missing.` The next action says to call `next`, dispatch the planner again with that brief, then call `done`.",
    ] {
        assert!(rule.contains(text), "§7.2 must say {text}");
    }
}

#[test]
fn contract_says_a_wrapped_changed_tests_line_continues_its_entry() {
    let rule = section(&contract(), "#### Changed tests", "The checks in");
    for text in [
        "Each entry must have a test path and a reason on its first line.",
        "An indented line that is not a list item continues the line above it, as when an editor wraps a long line.",
        "A nested item or a continued line without a valid entry above it is refused.",
    ] {
        assert!(rule.contains(text), "§4 must say {text}");
    }
    let ids: Vec<String> = vectors::load("planning/spec-readability.jsonl")
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .collect();
    for id in [
        "spec-readability.changed-tests-wrapped-reason",
        "spec-readability.changed-tests-wrapped-nested-item",
    ] {
        assert!(ids.iter().any(|known| known == id), "missing vector {id}");
    }
}

#[test]
fn contract_says_a_child_wait_does_not_claim_the_child_has_not_returned() {
    let contract = contract();
    let rule = section(
        &contract,
        "For the holder's `done`, a `not-ready` or refused step-check result",
        "These count as before:",
    );
    assert!(
        rule.contains(
            "The next action starts with \"The <role> for <step> may still be running. If it is, wait for it to return, then call done. If it has returned, act on the refusal:\"."
        ),
        "{rule}"
    );
    assert!(!contract.contains("has not seen the"), "{rule}");
}

#[test]
fn contract_says_a_build_with_a_commit_prints_it() {
    let rule = section(
        &contract(),
        "**Version line.**",
        "#### Report a problem: `adlc-next report`",
    );
    for text in [
        "A build without a build commit prints `adlc-next <version>`.",
        "A build that knows only its commit, from `ADLC_BUILD_COMMIT`, prints `adlc-next <version> (<short commit>)`. It adds the branch and the time when the build knows them.",
        "A commit that is not 40 hex digits is never printed.",
    ] {
        assert!(rule.contains(text), "§ Version line must say {text}");
    }
}
