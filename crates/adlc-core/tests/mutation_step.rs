mod support;
use adlc_core::engine::FLAIL_LIMIT;
use serde_json::{Value, json};
use support::model::assert_refusal;
use support::scenario::Scenario;
fn building(label: &str) -> Scenario {
    let mut s = Scenario::new(label, true, "");
    std::fs::write(s.top.join("tests/free.rs"),"use shipping::shipping_fee;\n\n#[test]\nfn zero_weight_is_free() {\n    assert!(shipping_fee(0, false) < 100);\n}\n").unwrap();
    s.spec("cargo test --offline", &support::file_check("Cargo.toml"));
    assert_eq!(s.done()["step"], "build");
    s
}
fn prepared(label: &str) -> Scenario {
    let mut s = building(label);
    let file = s.top.join("src/lib.rs");
    let source = std::fs::read_to_string(&file).unwrap().replace(
        "    if weight_kg > 30 {",
        "    if weight_kg == 0 {\n        return 0;\n    }\n    if weight_kg > 30 {",
    );
    std::fs::write(file, source).unwrap();
    assert_eq!(s.done()["step"], "static-checks");
    assert_eq!(s.done()["step"], "mutation");
    s
}

fn flip_tests_required(s: &Scenario) -> (std::path::PathBuf, Vec<u8>) {
    let path = s.top.join(format!(".adlc/changes/{}/ticket.json", s.run));
    let original = std::fs::read(&path).unwrap();
    let mut ticket: Value = serde_json::from_slice(&original).unwrap();
    ticket["tests"] = json!({"required":false,"skipReason":"Attempted late skip"});
    std::fs::write(&path, ticket.to_string()).unwrap();
    (path, original)
}

fn assert_ticket_frozen(reply: &Value, run: &str) {
    assert_refusal(reply, "not-ready");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains(&format!(".adlc/changes/{run}/ticket.json")),
        "{reply}"
    );
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("Restore"),
        "{reply}"
    );
}

#[test]
fn handover_after_invalid_notes_names_the_fix_and_retry_grants_fresh_tries() {
    let mut s = prepared("mutation-invalid-notes-handover");
    std::fs::write(
        s.top.join(format!(".adlc/changes/{}/mutation.json", s.run)),
        json!({"survivors":[{"location":"x","reason":"y"}]}).to_string(),
    )
    .unwrap();
    for round in 0..2 {
        for count in 1..=FLAIL_LIMIT {
            let reply = s.done();
            assert_refusal(&reply, "not-ready");
            let status = s.ask("status", json!({}));
            assert_eq!(status["flail"]["count"], count, "{status}");
            let packet = s.ask("next", json!({}));
            if count < FLAIL_LIMIT {
                assert_eq!(packet["waitingFor"], "agent", "{packet}");
                assert!(packet["questions"].is_null(), "{packet}");
                assert!(
                    !reply["refusal"]["next"]
                        .as_str()
                        .unwrap()
                        .contains("Tell the owner"),
                    "{reply}"
                );
            } else {
                assert_eq!(
                    reply["refusal"]["message"],
                    "mutation.json needs schema adlc.mutation-notes/1.",
                    "{reply}"
                );
                assert_eq!(packet["waitingFor"], "owner", "{packet}");
                assert_eq!(packet["questions"][0]["id"], "handover-mutation");
                assert_eq!(packet["questions"][0]["options"], json!(["retry", "stop"]));
                let text = packet["questions"][0]["text"].as_str().unwrap();
                assert!(
                    text.contains("needs schema adlc.mutation-notes/1"),
                    "{text}"
                );
                assert!(text.contains("\nTo fix it, the agent should: "), "{text}");
                assert!(
                    text.contains(&format!(
                        "\nReply retry to give the agent {FLAIL_LIMIT} more tries"
                    )),
                    "{text}"
                );
                for text in [text, reply["refusal"]["next"].as_str().unwrap()] {
                    for part in ["adlc.mutation-notes/1", "explanations", "{mutant, reason}"] {
                        assert!(text.contains(part), "missing {part}: {text}");
                    }
                }
            }
        }
        if round == 0 {
            let reply = s.ask(
                "answer",
                json!({"question":"handover-mutation","text":"retry"}),
            );
            assert_eq!(reply["ok"], true, "{reply}");
            assert_eq!(reply["waitingFor"], "agent", "{reply}");
            assert_eq!(s.ask("status", json!({}))["flail"]["count"], 0);
        }
    }
}

#[test]
fn tests_required_flip_during_build_cannot_bypass_mutation() {
    let mut s = building("mutation-ticket-build");
    let file = s.top.join("src/lib.rs");
    let source = std::fs::read_to_string(&file).unwrap().replace(
        "    if weight_kg > 30 {",
        "    if weight_kg == 0 {\n        return 0;\n    }\n    if weight_kg > 30 {",
    );
    std::fs::write(file, source).unwrap();
    let (path, original) = flip_tests_required(&s);
    assert_ticket_frozen(&s.done(), &s.run);
    assert_eq!(s.ask("next", json!({}))["step"], "build");
    std::fs::write(path, original).unwrap();
    assert_eq!(s.done()["step"], "static-checks");
    assert_eq!(s.done()["step"], "mutation");
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("integer-plus-one"),
        "{reply}"
    );
}

#[test]
fn tests_required_flip_during_mutation_cannot_hide_a_survivor() {
    let mut s = prepared("mutation-ticket-survivor");
    let first = s.done();
    assert_refusal(&first, "not-ready");
    assert!(
        first["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("integer-plus-one"),
        "{first}"
    );
    flip_tests_required(&s);
    assert_ticket_frozen(&s.done(), &s.run);
    assert_eq!(s.ask("next", json!({}))["step"], "mutation");
}
#[test]
fn survivor_refused_blank_explanation_refused_nonblank_accepted_without_rerun() {
    let mut s = prepared("mutation-explain");
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    for part in ["adlc.mutation-notes/1", "explanations", "{mutant, reason}"] {
        assert!(
            reply["refusal"]["next"].as_str().unwrap().contains(part),
            "missing {part}: {reply}"
        );
    }
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("integer-plus-one"),
        "{reply}"
    );
    let next = s.ask("next", json!({}));
    assert_eq!(next["dispatch"]["role"], "builder");
    assert!(
        next["dispatch"]["brief"]
            .as_str()
            .unwrap()
            .contains("integer-plus-one"),
        "{next}"
    );
    let result = s.state().join("mutation/result.json");
    let report: Value = serde_json::from_slice(&std::fs::read(&result).unwrap()).unwrap();
    let survivors = report["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["outcome"] == "survived")
        .collect::<Vec<_>>();
    assert!(survivors.iter().any(|m| m["rule"] == "integer-plus-one"
        && m["original"] == "0"
        && m["replacement"] == "1"));
    let notes = s.top.join(format!(".adlc/changes/{}/mutation.json", s.run));
    let explanations = |reason: &str| json!({"schema":"adlc.mutation-notes/1","explanations":survivors.iter().map(|m|json!({"mutant":m["id"],"reason":reason})).collect::<Vec<_>>()});
    std::fs::write(&notes, explanations("  ").to_string()).unwrap();
    assert_refusal(&s.done(), "not-ready");
    let before = std::fs::read(&result).unwrap();
    let mut accepted = explanations("Any fee below 100 is acceptable for this synthetic case.");
    accepted["explanations"]
        .as_array_mut()
        .unwrap()
        .push(json!({"mutant":"retired-mutant","reason":"No longer generated."}));
    std::fs::write(&notes, accepted.to_string()).unwrap();
    let done = s.done();
    assert!(done["step"].is_null(), "{done}");
    assert_eq!(
        std::fs::read(result).unwrap(),
        before,
        "notes alone reuse outcomes"
    );
    let summary: Value =
        serde_json::from_slice(&std::fs::read(s.state().join("mutation/summary.json")).unwrap())
            .unwrap();
    assert!(
        summary["message"]
            .as_str()
            .unwrap()
            .contains("retired-mutant")
    );
}
#[test]
fn new_exact_test_kills_survivors_and_is_frozen() {
    let mut s = prepared("mutation-strengthen");
    assert_refusal(&s.done(), "not-ready");
    let file = s.top.join("tests/free_exact.rs");
    std::fs::write(&file,"use shipping::shipping_fee;\n\n#[test]\nfn zero_weight_is_exactly_free() {\n    assert_eq!(shipping_fee(0, false), 0);\n}\n").unwrap();
    let done = s.done();
    assert!(done["step"].is_null(), "{done}");
    assert!(
        adlc_packs::freeze::frozen_paths(&s.state())
            .unwrap()
            .contains(&"tests/free_exact.rs".into())
    );
    let report: Value =
        serde_json::from_slice(&std::fs::read(s.state().join("mutation/result.json")).unwrap())
            .unwrap();
    assert!(
        report["mutants"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["outcome"] != "survived")
    );
}
#[test]
fn implementation_edit_is_refused() {
    let mut s = prepared("mutation-no-code-edits");
    let file = s.top.join("src/lib.rs");
    let mut source = std::fs::read_to_string(&file).unwrap();
    source.push_str("// changed\n");
    std::fs::write(file, source).unwrap();
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("Restore the implementation"),
        "{reply}"
    );
}

#[test]
fn existing_unfrozen_test_cannot_be_edited_during_mutation() {
    let mut s = prepared("mutation-existing-test");
    let file = s.top.join("tests/passing.rs");
    let mut source = std::fs::read_to_string(&file).unwrap();
    source.push_str("// An edit is not a new test file.\n");
    std::fs::write(file, source).unwrap();
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("Restore the implementation"),
        "{reply}"
    );
}
