use serde_json::Value;

fn check(text: &str, reply: fn(&Value) -> Value) {
    let mut failures = Vec::new();
    for line in text.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        let actual = reply(&v);
        for (key, expected) in v["expect"].as_object().unwrap() {
            if key == "reasonHas" || key == "reasonIs" {
                for (id, needle) in expected.as_object().unwrap() {
                    let reason = actual["signals"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|s| s["id"] == *id)
                        .and_then(|s| s["reason"].as_str())
                        .unwrap_or("");
                    let needle = needle.as_str().unwrap();
                    let matched = if key == "reasonIs" {
                        reason == needle
                    } else {
                        reason.contains(needle)
                    };
                    assert!(matched, "{} ({key}): {actual}", v["id"]);
                }
            } else if key == "signals" {
                let stripped: Vec<_> = actual["signals"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|s| serde_json::json!({"id":s["id"],"from":s["from"]}))
                    .collect();
                if serde_json::json!(stripped) != *expected {
                    failures.push(format!("{}: {actual}", v["id"]));
                }
            } else if actual[key] != *expected {
                failures.push(format!("{} ({key}): {actual}", v["id"]));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn rule_vectors_pass() {
    check(
        include_str!("../../../../conformance/vectors/signals/rules.jsonl"),
        adlc_signals::conformance::rules_reply,
    );
}
#[test]
fn step_vectors_pass() {
    check(
        include_str!("../../../../conformance/vectors/signals/steps.jsonl"),
        adlc_signals::conformance::steps_reply,
    );
}
#[test]
fn approval_vectors_pass() {
    check(
        include_str!("../../../../conformance/vectors/signals/approval.jsonl"),
        adlc_signals::conformance::approval_reply,
    );
}
#[test]
fn why_vectors_pass() {
    check(
        include_str!("../../../../conformance/vectors/signals/why.jsonl"),
        adlc_signals::conformance::reply,
    );
}
#[test]
fn grant_vectors_pass() {
    check(
        include_str!("../../../../conformance/vectors/signals/grants.jsonl"),
        adlc_signals::conformance::grants_reply,
    );
}
#[test]
fn remote_decision_vectors_pass() {
    check(
        include_str!("../../../../conformance/vectors/signing/remote-decision.jsonl"),
        adlc_signals::conformance::remote_decision_reply,
    );
}
#[test]
fn human_gate_vectors_pass() {
    check(
        include_str!("../../../../conformance/vectors/signals/gates.jsonl"),
        adlc_signals::conformance::gates_reply,
    );
}
#[test]
fn retraction_vectors_pass() {
    check(
        include_str!("../../../../conformance/vectors/signals/retract.jsonl"),
        adlc_signals::conformance::reply,
    );
}
#[test]
fn practice_vectors_pass() {
    check(
        include_str!("../../../../conformance/vectors/signals/practices.jsonl"),
        adlc_signals::conformance::practices_reply,
    );
}
