//! Contract: a surviving mutant that passes on an explanation is counted, capped, recorded
//! in evidence, sent to the `tests` reviewer and shown to the owner.

use adlc_conformance::vectors;
use std::fs;

fn section<'a>(contract: &'a str, heading: &str) -> &'a str {
    let start = contract
        .find(heading)
        .unwrap_or_else(|| panic!("contract must have {heading}"));
    let section = &contract[start..];
    &section[..section[4..]
        .find("\n#")
        .map_or(section.len(), |end| end + 4)]
}

fn assert_contains(section: &str, texts: &[&str]) {
    for text in texts {
        assert!(section.contains(text), "section must describe {text}");
    }
}

#[test]
fn contract_states_the_rules_for_explained_survivors() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    assert_contains(
        section(&contract, "#### Mutation: explained survivors"),
        &[
            "A run can explain at most 10 survivors",
            "control, zero-width and bidirectional characters show as escapes",
            "`not-ready` with the cause `mutants-survived`",
            "`explained` list of the statement's `mutation` evidence\n  record",
            "`mutant`, `path`, `line`, `original`, `replacement` and `reason`",
            "| `status` | `mutationExplanations`, the list of entries. Absent when the run has none. |",
            "| The `pull-request` instruction |",
            "| The finished packet | `mutationExplanations`",
        ],
    );
    assert_contains(
        section(&contract, "#### `tests` reviewer: `mutationExplanations`"),
        &[
            "statement's `mutation` evidence\nrecord, and nothing else",
            "The list has at most 10 entries",
            "only when the packet's diff holds its `path` and `line`",
            "The field is absent when no entry stays",
        ],
    );
    assert_contains(
        section(&contract, "#### Review: choosing reviewers"),
        &["name `mutation-explanation` as a reason"],
    );
    assert_contains(
        section(
            &contract,
            "#### `tests` reviewer: evidence and packet hashes",
        ),
        &["`mutationTests`, `mutationExplanations` or `flakyTests`"],
    );
    // The code holds the same cap and the same reviewer instruction.
    let mutation = fs::read_to_string(root.join("crates/adlc-packs/src/mutation.rs")).unwrap();
    assert!(mutation.contains("pub const MAX_EXPLAINED: usize = 10;"));
    let prompt = fs::read_to_string(root.join("crates/adlc-review/reviewers/tests.md")).unwrap();
    assert!(
        prompt.contains(
            "- Each entry in `mutationExplanations` is a mutant that the tests do not kill"
        )
    );
}
