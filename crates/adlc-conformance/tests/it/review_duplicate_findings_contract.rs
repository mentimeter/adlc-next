use adlc_conformance::vectors;
use std::fs;

#[test]
fn review_contract_states_how_duplicate_findings_merge() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let start = contract
        .find("#### Review: duplicate findings")
        .expect("contract has the duplicate findings section");
    let end = contract[start..]
        .find("#### Review: verifier verdicts")
        .map(|end| start + end)
        .expect("the verifier verdicts section follows");
    let section = contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for text in [
        "the core merges the round's findings that have the same `path`, the same `line` and the same normalized `text` into one finding.",
        "Normalized text ignores letter case and counts each run of white space as one space.",
        "It takes the highest severity of its sources.",
        "Its `merged` list holds `{\"id\", \"reviewer\"}` for each other source",
        "A finding that differs in path, line or normalized text stays a separate finding.",
        "The verifier gives one verdict under the merged finding's id.",
        "with `mergedInto` set to the judged id.",
        "including the reviewers in `merged`.",
    ] {
        assert!(
            section.contains(text),
            "the duplicate findings section must say {text}"
        );
    }
    let test = "fn identical_findings_from_two_reviewers_merge_and_near_duplicates_stay_apart()";
    let tests = fs::read_to_string(root.join("crates/adlc-review/tests/it/duplicates.rs")).unwrap();
    assert!(tests.contains(test), "duplicates.rs must keep {test}");
}
