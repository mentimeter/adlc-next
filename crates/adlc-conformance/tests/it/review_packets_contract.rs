//! Contract: review packets give the instruction for their phase, a build that
//! review reopens offers no builder, and review refusals name a concrete action.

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

#[test]
fn contract_describes_review_packets_and_refusals() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let fixes = section(&contract, "#### Review: fixes");
    for text in [
        "The reopened build packet has `dispatch: null`",
        "records no builder offer for it",
        "call `done` to rerun the checks",
    ] {
        assert!(fixes.contains(text), "Review: fixes must say {text}");
    }
    let instruction = section(&contract, "#### Review: the packet instruction");
    for row in [
        "| No review state | Call `done` to start the review. |",
        "| `answering` | Run the reviewer dispatch. |",
        "| `verifying` | Run the verifier dispatch. |",
        "| `fixing` | Run the fixer dispatch. |",
        "| `owner` | Relay the owner question. |",
        "puts the concrete recovery action in `next`",
    ] {
        assert!(
            instruction.contains(row),
            "instruction section must list {row}"
        );
    }
    let verdicts = section(&contract, "#### Review: verifier verdicts");
    assert!(
        verdicts.contains("names each bad\nverdict or finding by its id"),
        "verdict refusals must name each bad id"
    );
    assert!(
        contract.contains("A passing `review` or `second-opinion` step clears both fields."),
        "the builder fields must end at a passing review"
    );
    for (path, test) in [
        (
            "crates/adlc-core/tests/it/run_passes_gate.rs",
            "fn review_pass_reopens_build_without_a_builder_dispatch()",
        ),
        (
            "crates/adlc-review/src/verify.rs",
            "fn verdict_errors_name_each_bad_id_and_reason()",
        ),
        (
            "crates/adlc-core/src/review_step.rs",
            "fn review_refusal_next_is_the_concrete_action()",
        ),
    ] {
        let text = fs::read_to_string(root.join(path)).unwrap();
        assert!(text.contains(test), "{path} must keep {test}");
    }
}
