//! Runs `conformance/vectors/planning/decision-links.jsonl`: how the core checks the link of
//! an answer to the spec (contract section 3).
use adlc_conformance::{fixture::Scratch, vectors};
use adlc_ticket::{
    plan::{check_decisions, check_plan, reset_answer_baseline},
    program::Lookup,
    ticket::{self, Outcome},
};
use serde_json::{Value, json};

const RUN: &str = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";
const BEHAVIOR: &str = "- Rows export as plain text.";

fn spec(behavior: &str) -> String {
    let text = include_str!("../fixtures/specs/listed.md");
    assert!(text.contains(BEHAVIOR), "restore {BEHAVIOR} in listed.md");
    text.replace(BEHAVIOR, behavior)
}

#[test]
fn decision_link_vectors() {
    let cases = vectors::load("planning/decision-links.jsonl").unwrap_or_else(|e| panic!("{e}"));
    assert!(!cases.is_empty());
    for case in cases {
        let v = &case.value;
        let at = case.at();
        let top = Scratch::temp("adlc-ticket-links");
        let change = top.join(".adlc/changes").join(RUN);
        let state = top.join("state");
        std::fs::create_dir_all(&change).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        let answer = v["answer"].as_str().unwrap();
        let mut ticket: Value =
            serde_json::from_str(include_str!("../fixtures/tickets/good/basic.json")).unwrap();
        let mut decision =
            json!({"id":"D1","question":"Which format?","answer":answer,"by":"owner"});
        for (key, value) in v["link"].as_object().unwrap() {
            decision[key] = value.clone();
        }
        ticket["decisions"] = json!([decision]);
        std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
        std::fs::write(change.join("spec.md"), spec(v["before"].as_str().unwrap())).unwrap();
        std::fs::write(
            change.join("questions.json"),
            json!([{"id":"D1","text":"Which format?","options":v["options"],"recommended":answer,"reason":"Common format."}])
                .to_string(),
        )
        .unwrap();
        let lookup = Lookup::from_env(&top);
        reset_answer_baseline(&top, RUN, &state, "D1").unwrap_or_else(|p| panic!("{at}: {p:?}"));
        if let Some(after) = v["after"].as_str() {
            std::fs::write(change.join("spec.md"), spec(after)).unwrap();
        }
        let plan = check_plan(&top, RUN, &lookup).unwrap_or_else(|p| panic!("{at}: {p:?}"));
        let problems = check_decisions(&plan, &state, &[("D1", answer)]);
        if v["expect"] == "accept" {
            assert!(problems.is_empty(), "{at}: {problems:?}");
            let outcome = match v["outcome"].as_str().unwrap() {
                "changed" => Outcome::Changed,
                "confirmed" => Outcome::Confirmed,
                _ => Outcome::NoChange,
            };
            assert_eq!(
                ticket::decisions(&plan.ticket)[0].outcome(),
                outcome,
                "{at}"
            );
        } else {
            let refusal = v["refusal"].as_str().unwrap();
            assert_eq!(problems.len(), 1, "{at}: {problems:?}");
            assert!(problems[0].message.contains(refusal), "{at}: {problems:?}");
            assert!(problems[0].next.contains("D1"), "{at}: {problems:?}");
        }
    }
}

#[test]
fn the_three_links_have_distinct_outcomes() {
    let outcome = |link: Value| {
        let mut decision = json!({"id":"D1","question":"Q?","answer":"CSV","by":"owner"});
        for (key, value) in link.as_object().unwrap() {
            decision[key] = value.clone();
        }
        ticket::decisions(&json!({"decisions":[decision]}))[0].outcome()
    };
    assert_eq!(outcome(json!({"specSection":"Intent"})), Outcome::Changed);
    assert_eq!(
        outcome(json!({"specSection":"Intent","confirms":true})),
        Outcome::Confirmed
    );
    assert_eq!(
        outcome(json!({"specSection":null,"noChange":true})),
        Outcome::NoChange
    );
    assert_eq!(outcome(json!({"specSection":null})), Outcome::Unlinked);
    assert_eq!(
        outcome(json!({"specSection":null,"confirms":true,"noChange":true})),
        Outcome::Unlinked
    );
}

/// Links D1 with a plain `specSection` to Behavior choices, where `behavior` stays unchanged,
/// and returns the single refusal.
fn unchanged_link_refusal(behavior: &str) -> adlc_ticket::Problem {
    let top = Scratch::temp("adlc-ticket-links-next");
    let change = top.join(".adlc/changes").join(RUN);
    let state = top.join("state");
    std::fs::create_dir_all(&change).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    let mut ticket: Value =
        serde_json::from_str(include_str!("../fixtures/tickets/good/basic.json")).unwrap();
    ticket["decisions"] = json!([{"id":"D1","question":"Which format?","answer":"CSV","by":"owner","specSection":"Behavior choices"}]);
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(change.join("spec.md"), spec(behavior)).unwrap();
    std::fs::write(
        change.join("questions.json"),
        json!([{"id":"D1","text":"Which format?","options":["CSV","TSV"],"recommended":"CSV","reason":"Common format."}])
            .to_string(),
    )
    .unwrap();
    let lookup = Lookup::from_env(&top);
    reset_answer_baseline(&top, RUN, &state, "D1").unwrap();
    let plan = check_plan(&top, RUN, &lookup).unwrap();
    let mut problems = check_decisions(&plan, &state, &[("D1", "CSV")]);
    assert_eq!(problems.len(), 1, "{problems:?}");
    problems.remove(0)
}

#[test]
fn an_unchanged_section_that_holds_the_answer_names_no_change_as_the_fix() {
    let refusal = unchanged_link_refusal("- Rows export as CSV.");
    assert!(
        refusal.message.contains("has not changed since the answer"),
        "{refusal:?}"
    );
    assert!(
        refusal.next.contains("already holds the chosen option"),
        "{refusal:?}"
    );
    assert!(refusal.next.contains("noChange to true"), "{refusal:?}");
    assert!(!refusal.next.contains("Restore"), "{refusal:?}");
}

#[test]
fn an_unchanged_section_without_the_answer_asks_to_write_it() {
    let refusal = unchanged_link_refusal("- Rows export as plain text.");
    assert!(
        refusal
            .next
            .contains("write the answer into `Behavior choices`"),
        "{refusal:?}"
    );
    assert!(!refusal.next.contains("Restore"), "{refusal:?}");
}
