use serde_json::Value;

fn check(text: &str, reply: fn(&Value) -> Value) {
    let mut failures = Vec::new();
    for line in text.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        let actual = reply(&v);
        for (key, expected) in v["expect"].as_object().unwrap() {
            if key == "reasonHas" {
                for (id, needle) in expected.as_object().unwrap() {
                    let reason = actual["signals"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|s| s["id"] == *id)
                        .and_then(|s| s["reason"].as_str())
                        .unwrap_or("");
                    assert!(
                        reason.contains(needle.as_str().unwrap()),
                        "{}: {actual}",
                        v["id"]
                    );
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
        include_str!("../../../conformance/vectors/signals/rules.jsonl"),
        adlc_signals::conformance::rules_reply,
    );
}
#[test]
fn step_vectors_pass() {
    check(
        include_str!("../../../conformance/vectors/signals/steps.jsonl"),
        adlc_signals::conformance::steps_reply,
    );
}
#[test]
fn approval_vectors_pass() {
    check(
        include_str!("../../../conformance/vectors/signals/approval.jsonl"),
        adlc_signals::conformance::approval_reply,
    );
}
#[test]
fn why_vectors_pass() {
    check(
        include_str!("../../../conformance/vectors/signals/why.jsonl"),
        adlc_signals::conformance::reply,
    );
}
#[test]
fn grant_vectors_pass() {
    check(
        include_str!("../../../conformance/vectors/signals/grants.jsonl"),
        adlc_signals::conformance::grants_reply,
    );
}
#[test]
fn remote_decision_vectors_pass() {
    check(
        include_str!("../../../conformance/vectors/signing/remote-decision.jsonl"),
        adlc_signals::conformance::remote_decision_reply,
    );
}
#[test]
fn human_gate_vectors_pass() {
    check(
        include_str!("../../../conformance/vectors/signals/gates.jsonl"),
        adlc_signals::conformance::gates_reply,
    );
}
#[test]
fn retraction_vectors_pass() {
    check(
        include_str!("../../../conformance/vectors/signals/retract.jsonl"),
        adlc_signals::conformance::reply,
    );
}

/// The `signing/signer-delegation.jsonl` vectors: the judgement of a delegation file whose
/// signature check gave a known result (contract §10, "Delegated run signers").
#[test]
fn signer_delegation_vectors_pass() {
    use adlc_signals::delegation::{Expected, Signature, judge};
    let cases = adlc_conformance::vectors::load("signing/signer-delegation.jsonl").unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let case = &case.value;
        let signature = match case["signature"].as_str().unwrap() {
            "listed" => Signature::Listed("SHA256:synthetic".into()),
            "other-namespace" => Signature::OtherNamespace,
            _ => Signature::Unlisted,
        };
        let expected = Expected {
            allowed: case["allowed"].as_bool().unwrap(),
            repository: case["repository"].as_str(),
            run: case["run"].as_str().unwrap(),
        };
        let got = match judge(
            case["file"].as_str().unwrap().as_bytes(),
            &signature,
            &expected,
        ) {
            Ok(_) => "holds",
            Err((why, _)) => why.as_str(),
        };
        assert_eq!(got, case["expect"].as_str().unwrap(), "{}", case["id"]);
    }
}
