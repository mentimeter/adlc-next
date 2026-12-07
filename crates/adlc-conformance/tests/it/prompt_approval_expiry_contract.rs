//! The contract states how long a plan approval prompt holds, and that a prompt whose
//! answer acted on nothing tells the person and asks again.
use adlc_conformance::vectors;
use std::fs;

#[test]
fn contract_states_the_prompt_approval_expiry_and_the_owner_message() {
    let contract = &fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract
        .find("##### Plan approval through the prompt")
        .unwrap();
    let end = contract.find("##### Re-freeze through the prompt").unwrap();
    let section = &contract[start..end];
    for text in [
        "and `at`, when the hook recorded it in Unix milliseconds",
        "A prompt must open while its code holds. The person then has 24 hours from `at` to answer it",
        "A new prompt still needs a code that holds.",
        "A packet built after the code's 30 minutes\n  draws a new code, which voids a prompt that is still open.",
        "A prompt from before the agent asked\n  again, such as after a worker restart, fails this check.",
        "`allowed.at` is from `issued` until before 30 minutes after it, and the answer came less than 24 hours after\n  `allowed.at`. Otherwise the prompt expired.",
        "A failed check, a failed signature or a failed stop is never silent for the person.",
        "starts `adlc-next: your answer in this plan approval prompt did nothing.`",
        "tells it to ask the\n  owner again now, without waiting for a chat reply.",
    ] {
        assert!(
            section.contains(text),
            "The plan approval through the prompt section must say {text}"
        );
    }
    // The code still binds one prompt to one plan and one use.
    assert!(section.contains("A used code never signs again."));
    assert!(!section.contains("less than 30 minutes old"));
}
