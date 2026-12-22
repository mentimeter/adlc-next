//! The judgment of a target, against the conformance vectors (contract §11.2, "A judgment per
//! target").
use adlc_evidence::measure::Rules;
use adlc_packs::external::{At, Gate, Measure, Mode, TargetEntry, TargetJudge};
use adlc_packs::measure_judgment::{Binding, Entry, Status, decide};
use adlc_packs::measure_run::{Changes, judged_candidates};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn strings(vector: &Value, key: &str) -> Vec<String> {
    serde_json::from_value(vector.get(key).cloned().unwrap_or(json!([]))).unwrap()
}

fn decided(vector: &Value) -> Value {
    let got = decide(
        &strings(vector, "candidates"),
        vector["reply"].as_str().unwrap(),
    );
    let mut out = json!({"dropped": got.dropped});
    if let Some(problem) = got.problem {
        out["problem"] = json!(problem);
    }
    out
}

fn holds(vector: &Value) -> Value {
    let stored = &vector["stored"];
    let entry = Entry {
        status: match stored["status"].as_str().unwrap() {
            "pending" => Status::Pending,
            "failed" => Status::Failed,
            _ => Status::Done,
        },
        candidates: strings(stored, "candidates"),
        blobs: BTreeMap::new(),
        packet: String::new(),
        packet_digest: adlc_evidence::sha256(b""),
        base: stored["base"].as_str().unwrap_or("b0").to_owned(),
        criterion: adlc_evidence::sha256(stored["criterion"].as_str().unwrap_or("c0").as_bytes()),
        reply: None,
        dropped: stored["dropped"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| adlc_packs::measure_judgment::Drop {
                target: d["target"].as_str().unwrap().to_owned(),
                reason: "reason".into(),
                blob: d["blob"].as_str().unwrap().to_owned(),
            })
            .collect(),
        note: String::new(),
    };
    let blobs: BTreeMap<String, String> = vector["blobs"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(path, id)| (path.clone(), id.as_str().unwrap().to_owned()))
        .collect();
    let binding = Binding {
        base: vector["base"].as_str().unwrap_or("b0"),
        criterion: vector["criterion"].as_str().unwrap_or("c0"),
    };
    json!({"holds": entry.holds(&strings(vector, "candidates"), &blobs, &binding)})
}

fn candidates(vector: &Value) -> Value {
    let entries: Vec<TargetEntry> = vector["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| TargetEntry {
            paths: serde_json::from_value(entry["paths"].clone()).unwrap(),
            exclude: serde_json::from_value(entry.get("exclude").cloned().unwrap_or(json!([])))
                .unwrap(),
            run: serde_json::from_value(entry["run"].clone()).unwrap(),
            judge: entry["judge"].as_str().map(|anchor| TargetJudge {
                anchor: anchor.to_owned(),
                text: "Does it need proof?".into(),
            }),
        })
        .collect();
    let measure = Measure {
        at: At::AfterReview,
        mode: Mode::Enforce,
        command: "sh tools/measure.sh".into(),
        rules: Rules::parse(
            &json!({"groupBy": ["k"], "thresholds": {"existing": {"maxDropPoints": 5}}}),
        )
        .unwrap(),
        targets: entries,
        timeout_seconds: 60,
        report: None,
        gate: Gate::Advisory,
        pack_dir: String::new(),
    };
    let changes = Changes {
        paths: strings(vector, "changed"),
        deleted: strings(vector, "deleted").into_iter().collect(),
        added: strings(vector, "addedFiles").into_iter().collect(),
    };
    let added: BTreeSet<String> = strings(vector, "added").into_iter().collect();
    let extra: BTreeSet<String> = strings(vector, "extra").into_iter().collect();
    let got: Vec<Value> = judged_candidates(&measure, &changes, &added, &extra)
        .into_iter()
        .map(|judged| json!({"entry": judged.entry, "targets": judged.targets}))
        .collect();
    json!({"candidates": got})
}

#[test]
fn measure_judgment_vectors_pass() {
    let text = include_str!("../../../../conformance/vectors/packs/measure-judgment.jsonl");
    let mut failures = vec![];
    for line in text.lines() {
        let vector: Value = serde_json::from_str(line).unwrap();
        let got = match vector["kind"].as_str().unwrap() {
            "decide" => decided(&vector),
            "holds" => holds(&vector),
            _ => candidates(&vector),
        };
        let mut want = vector["expect"].clone();
        // A problem is matched as a part of the text.
        if let Some(part) = want.get("problem").and_then(Value::as_str) {
            let ok = got["problem"]
                .as_str()
                .is_some_and(|text| text.contains(part));
            if !ok {
                failures.push(format!("{}: got {got}", vector["id"]));
            }
            want.as_object_mut().unwrap().remove("problem");
            let mut compared = got.clone();
            compared.as_object_mut().unwrap().remove("problem");
            if compared != want {
                failures.push(format!("{}: got {got}", vector["id"]));
            }
            continue;
        }
        if got != want {
            failures.push(format!("{}: got {got}, want {want}", vector["id"]));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
