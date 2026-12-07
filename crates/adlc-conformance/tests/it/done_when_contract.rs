//! A Done-when list settles `unclear-request` only when no judge exists (contract 5).
use adlc_conformance::vectors;
use std::fs;

#[test]
fn signals_contract_states_the_done_when_rule() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract.find("## 5. Signals").unwrap();
    let end = start + contract[start..].find("## 6. Steps").unwrap();
    let signals = contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for text in [
        "#### A Done-when list without a judge",
        "When no judge exists, a request with an explicit Done-when list does not get `unclear-request` from the request judgment.",
        "It applies only to `unclear-request`. Every other undecided signal is added conservatively, as before.",
        "A provider route or a harness judge still decides `unclear-request`.",
        "`judgeRoute: \"none\"` pin this rule.",
    ] {
        assert!(signals.contains(text), "§5 must say {text}");
    }
}

#[test]
fn done_when_vectors_cover_each_judge_route_and_each_shape() {
    let text =
        fs::read_to_string(vectors::repo_root().join("conformance/vectors/signals/rules.jsonl"))
            .unwrap();
    let ids: Vec<String> = text
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .map(|v| v["id"].as_str().unwrap().to_string())
        .collect();
    for id in [
        "signals.done-when.no-judge-skips-unclear",
        "signals.done-when.no-judge-bold-numbered",
        "signals.done-when.no-judge-plain-dash",
        "signals.done-when.no-judge-no-list",
        "signals.done-when.no-judge-empty-item",
        "signals.done-when.no-judge-inline-words",
        "signals.done-when.no-judge-no-heading",
        "signals.done-when.no-judge-other-signals-stay",
        "signals.done-when.provider-judge-still-asked",
        "signals.done-when.harness-judge-still-gated",
    ] {
        assert!(ids.iter().any(|known| known == id), "missing vector {id}");
    }
}
