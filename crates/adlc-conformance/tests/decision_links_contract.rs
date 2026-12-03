//! Contract §3, ticket `decisions`: an answer links to a changed section, to an unchanged
//! section that already reflects it (`confirms: true`), or to no change. Vectors pin each link
//! and each refusal.

use adlc_conformance::vectors;
use std::fs;

/// The `decisions` rules of §3, with whitespace joined.
fn rules() -> String {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let from = contract
        .find("- `decisions` holds each owner question")
        .expect("§3 lists the decisions field");
    let body = &contract[from..];
    let to = body
        .find("\n#### The request source")
        .expect("§3 has #### The request source");
    body[..to].split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn contract_states_the_three_links_and_what_reflects_means() {
    let rules = rules();
    for text in [
        "Each decision links its answer in one of three ways. Planning cannot finish while an answer has no link.",
        "| Changed | `specSection` | The named section changed after the answer |",
        "| Confirmed | `specSection` and `\"confirms\": true` | The named section did not change after the answer, and it reflects the answer |",
        "| No change | `specSection: null` and `\"noChange\": true` | None |",
        "It counts as acted on, apart from a changed link.",
        "the core lowercases the text, removes each `` ` `` and `*`, and makes each run of whitespace one space.",
        "The section contains the answer, without one final period, as whole words.",
        "The section contains no other option of the question as whole words. An option that the answer contains does not count.",
        "An answer without a letter or a digit reflects nothing.",
        "The core refuses a confirmed link to a section that does not reflect the answer, or that changed after the answer.",
        "`confirms` without `specSection`, or with `noChange`, is refused.",
    ] {
        assert!(rules.contains(text), "§3 decisions must say {text}");
    }
}

#[test]
fn vectors_pin_each_link_and_each_refusal() {
    let cases = vectors::load("planning/decision-links.jsonl").unwrap();
    let id = |id: &str| {
        cases
            .iter()
            .find(|case| case.value["id"] == format!("decision-links.{id}"))
            .unwrap_or_else(|| panic!("restore the vector decision-links.{id}"))
            .value
            .clone()
    };
    for (name, outcome) in [
        ("confirm-pre-written", "confirmed"),
        ("changed-link", "changed"),
        ("no-change", "no-change"),
    ] {
        assert_eq!(id(name)["outcome"], outcome, "{name}");
    }
    for name in [
        "confirm-other-option",
        "confirm-missing-answer",
        "confirm-part-of-word",
        "confirm-no-letters",
        "confirm-changed",
        "confirm-no-section",
        "unchanged-plain-link",
    ] {
        assert_eq!(id(name)["expect"], "refuse", "{name}");
    }
}
