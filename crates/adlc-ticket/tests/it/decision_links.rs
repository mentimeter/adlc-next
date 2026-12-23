//! Runs `conformance/vectors/planning/decision-links.jsonl`: how the core checks the link of
//! an answer to the spec (contract section 3).
use adlc_conformance::{fixture::Scratch, vectors};
use adlc_ticket::{
    plan::{
        check_decisions, check_plan, plan_warnings, record_missing_baselines,
        reset_answer_baseline, unlinked_answers,
    },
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
            json!([{"id":"D1","text":"Which format?","options":options(&v["options"]),"recommended":answer,"reason":"Common format."}])
                .to_string(),
        )
        .unwrap();
        let lookup = Lookup::from_env(&top);
        let first_done = v["baselineAt"] == "first-done";
        let save_missing = || {
            record_missing_baselines(&top, (RUN, RUN), &state, &["D1"])
                .unwrap_or_else(|p| panic!("{at}: {p:?}"));
        };
        if first_done {
            save_missing();
        } else {
            reset_answer_baseline(&top, RUN, RUN, &state, "D1")
                .unwrap_or_else(|p| panic!("{at}: {p:?}"));
        }
        if let Some(after) = v["after"].as_str() {
            std::fs::write(change.join("spec.md"), spec(after)).unwrap();
        }
        if first_done {
            save_missing();
        }
        let plan = check_plan(&top, RUN, RUN, &lookup).unwrap_or_else(|p| panic!("{at}: {p:?}"));
        let problems = check_decisions(&plan, &state, &[("D1", answer)]);
        if v["expect"] == "accept" {
            assert!(problems.is_empty(), "{at}: {problems:?}");
            let outcome = match v["outcome"].as_str().unwrap() {
                "changed" => Outcome::Changed,
                "confirmed" => Outcome::Confirmed,
                "unlinked" => Outcome::Unlinked,
                _ => Outcome::NoChange,
            };
            assert_eq!(
                ticket::decisions(&plan.ticket)[0].outcome(),
                outcome,
                "{at}"
            );
            let unlinked = unlinked_answers(&plan, &state);
            if outcome == Outcome::Unlinked {
                let changed: Vec<&str> = v["changed"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|name| name.as_str().unwrap())
                    .collect();
                assert_eq!(unlinked, vec![("D1".to_string(), changed)], "{at}");
            } else {
                assert!(unlinked.is_empty(), "{at}: {unlinked:?}");
            }
            if let Some(warnings) = v.get("warnings") {
                assert_eq!(
                    plan_warnings(&plan, &state)
                        .into_iter()
                        .filter(|warning| warning.starts_with("D1:"))
                        .collect::<Vec<_>>(),
                    warnings
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|warning| warning.as_str().unwrap().to_string())
                        .collect::<Vec<_>>(),
                    "{at}"
                );
            }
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

/// The vector's option labels as questions.json options, each with an effect.
fn options(labels: &Value) -> Value {
    labels
        .as_array()
        .unwrap()
        .iter()
        .map(|label| json!({"label": label, "effect": format!("Exports {}.", label.as_str().unwrap())}))
        .collect()
}
