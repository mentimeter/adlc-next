//! The verdict of a measurement, checked against the conformance vectors (contract §11.2,
//! "Measurement results and verdict").
use adlc_evidence::measure::{Measurement, Rules};
use adlc_packs::measure_verdict::{Trial, verdict};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// One side of a trial: a list of observations, raw file text, or a missing file.
fn side(spec: &Value) -> Result<Measurement, String> {
    if let Some(text) = spec.get("file").and_then(Value::as_str) {
        return Measurement::parse(text);
    }
    if let Some(reason) = spec.get("missing").and_then(Value::as_str) {
        return Err(reason.to_owned());
    }
    let file = json!({"schema": "adlc.measurement/1", "observations": spec});
    Measurement::parse(&file.to_string())
}

fn strings(vector: &Value, key: &str) -> Vec<String> {
    serde_json::from_value(vector.get(key).cloned().unwrap_or(json!([]))).unwrap()
}

fn check(vector: &Value) -> Result<(), String> {
    let expect = &vector["expect"];
    let rules = Rules::parse(&vector["rules"]).and_then(|mut rules| {
        for set in strings(vector, "set") {
            let (key, value) = set.split_once('=').expect("a set entry is key=value");
            rules.set(key, value)?;
        }
        Ok(rules)
    });
    if let Some(part) = expect.get("refused").and_then(Value::as_str) {
        return match rules {
            Err(error) if error.contains(part) => Ok(()),
            other => Err(format!("expected a refusal with {part:?}, got {other:?}")),
        };
    }
    let rules = rules.map_err(|error| format!("rules refused: {error}"))?;
    let trials: Vec<Trial> = vector["trials"]
        .as_array()
        .unwrap()
        .iter()
        .map(|trial| Trial {
            base: side(&trial["base"]),
            head: side(&trial["head"]),
        })
        .collect();
    let added: BTreeSet<String> = strings(vector, "added").into_iter().collect();
    let got = verdict(&rules, &strings(vector, "targets"), &added, &trials);
    let reasons: Vec<_> = got.reasons().collect();
    let wanted = expect["reasons"].as_array().unwrap();
    let shown = || {
        got.reasons()
            .map(|line| format!("{}: {}", line.subject, line.detail))
            .collect::<Vec<_>>()
            .join(" | ")
    };
    if got.outcome.as_str() != expect["outcome"] {
        return Err(format!("outcome {} ({})", got.outcome.as_str(), shown()));
    }
    if reasons.len() != wanted.len() {
        return Err(format!("reasons: {}", shown()));
    }
    for (line, want) in reasons.iter().zip(wanted) {
        let has = want.get("has").and_then(Value::as_str).unwrap_or("");
        if want["subject"] != line.subject.as_str() || !line.detail.contains(has) {
            return Err(format!("reason {}: {}", line.subject, line.detail));
        }
    }
    let reported: Vec<_> = got.reported().collect();
    let wanted = expect["reported"].as_array().map_or(&[][..], Vec::as_slice);
    if reported.len() != wanted.len() {
        return Err(format!(
            "{} groups reported, {} expected",
            reported.len(),
            wanted.len()
        ));
    }
    for (line, want) in reported.iter().zip(wanted) {
        let has = want.get("has").and_then(Value::as_str).unwrap_or("");
        if want["subject"] != line.subject.as_str() || !line.detail.contains(has) {
            return Err(format!("reported {}: {}", line.subject, line.detail));
        }
    }
    if let Some(count) = expect.get("trials")
        && *count != got.trials
    {
        return Err(format!("{} trials pooled", got.trials));
    }
    Ok(())
}

#[test]
fn measure_verdict_vectors_pass() {
    let text = include_str!("../../../../conformance/vectors/packs/measure-verdict.jsonl");
    let mut failures = vec![];
    for line in text.lines() {
        let vector: Value = serde_json::from_str(line).unwrap();
        if let Err(error) = check(&vector) {
            failures.push(format!("{}: {error}", vector["id"]));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
