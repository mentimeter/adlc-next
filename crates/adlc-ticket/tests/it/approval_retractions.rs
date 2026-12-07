//! Plan approval covers the planner's retractions (contract §5, "Retracting a judgment signal").
use adlc_ticket::{approval, spec};
use serde_json::json;

const SPEC: &str = include_str!("../fixtures/specs/good.md");

fn covered(retractions: serde_json::Value) -> approval::Covered {
    let mut ticket = json!({"decisions": [], "tests": {"required": true, "skipReason": null}});
    if !retractions.is_null() {
        ticket["retractions"] = retractions;
    }
    approval::covered_ticket(&spec::parse(SPEC).unwrap(), &ticket)
}

#[test]
fn a_plan_without_retractions_keeps_its_digest() {
    assert_eq!(covered(json!(null)).hash(), covered(json!([])).hash());
    assert!(covered(json!(null)).retractions.is_empty());
}

#[test]
fn retractions_are_covered_by_the_approval_digest() {
    let none = covered(json!(null));
    let one = covered(json!([{"id": "unclear-request", "reason": "The spec names one outcome."}]));
    let other = covered(json!([{"id": "unclear-request", "reason": "Another reason."}]));
    let two = covered(json!([
        {"id": "unclear-request", "reason": "The spec names one outcome."},
        {"id": "outside-dependency", "reason": "Only local files are read."}
    ]));
    let digests = [none.hash(), one.hash(), other.hash(), two.hash()];
    for (i, a) in digests.iter().enumerate() {
        for b in &digests[i + 1..] {
            assert_ne!(a, b);
        }
    }
    // The order of the list does not matter; the text of a reason does.
    let reordered = covered(json!([
        {"id": "outside-dependency", "reason": "Only local files are read."},
        {"id": "unclear-request", "reason": "The spec names one outcome."}
    ]));
    assert_eq!(two.hash(), reordered.hash());
    // A schema 2 digest predates retractions and never covers them.
    assert_eq!(none.hash_v2(), one.hash_v2());
}

#[test]
fn the_retraction_digest_is_pinned() {
    let one =
        covered(json!([{"id": "outside-dependency", "reason": "Only local files are read."}]));
    assert_eq!(one.hash(), PINNED);
}
const PINNED: &str = "sha256:f132fece7994e38fa7ca6fa36db9a99aaf09a0e5187be6c7bb1a06516a757b80";

#[test]
fn retractions_show_in_the_request_and_in_what_changed() {
    let none = covered(json!(null));
    let one = covered(json!([{"id": "unclear-request", "reason": "The spec names one outcome."}]));
    let text = one.text();
    assert!(
        text.contains("## Retracted signals\n- `unclear-request`: The spec names one outcome."),
        "{text}"
    );
    assert!(!none.text().contains("Retracted signals"));
    let changed = approval::diff(&none, &one);
    assert!(changed.contains("## Retracted signals"), "{changed}");
}
