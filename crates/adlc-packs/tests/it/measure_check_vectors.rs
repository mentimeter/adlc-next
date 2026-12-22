//! The gate's check of a signed measurement, against the conformance vectors (contract §10,
//! "Practices at the gate").
use adlc_evidence::measure::Rules;
use adlc_packs::external::{At, Gate, Measure, Mode, TargetEntry, TargetJudge};
use adlc_packs::measure_check::{Facts, check};
use adlc_packs::measure_run::Changes;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn strings(vector: &Value, key: &str) -> Vec<String> {
    serde_json::from_value(vector.get(key).cloned().unwrap_or(json!([]))).unwrap()
}

fn run(vector: &Value) -> Result<(), String> {
    let entries: Vec<TargetEntry> = vector
        .get("entries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|entry| TargetEntry {
            paths: serde_json::from_value(entry["paths"].clone()).unwrap(),
            exclude: serde_json::from_value(entry.get("exclude").cloned().unwrap_or(json!([])))
                .unwrap(),
            run: serde_json::from_value(entry["run"].clone()).unwrap(),
            judge: entry["judge"].as_str().map(|anchor| TargetJudge {
                anchor: anchor.to_owned(),
                text: "Does this file need the measurement?".to_owned(),
            }),
        })
        .collect();
    let measure = Measure {
        at: At::AfterReview,
        mode: Mode::Enforce,
        command: "sh tools/measure.sh".into(),
        rules: Rules::parse(&vector["rules"]).map_err(|e| format!("rules refused: {e}"))?,
        targets: entries,
        timeout_seconds: 60,
        report: None,
        gate: Gate::Advisory,
        pack_dir: String::new(),
    };
    let mut results = BTreeMap::new();
    for (name, observations) in vector["results"].as_object().unwrap() {
        let (side, trial) = name.split_once('-').expect("a result is <side>-<trial>");
        let file = json!({"schema": "adlc.measurement/1", "observations": observations});
        results.insert(
            (side.to_owned(), trial.parse::<usize>().unwrap()),
            file.to_string().into_bytes(),
        );
    }
    let replies: BTreeMap<usize, String> = vector["replies"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(entry, text)| (entry.parse().unwrap(), text.as_str().unwrap().to_owned()))
        .collect();
    let blobs: BTreeMap<String, String> = vector["blobs"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(path, id)| (path.clone(), id.as_str().unwrap().to_owned()))
        .collect();
    let added: BTreeSet<String> = strings(vector, "added").into_iter().collect();
    let extra: BTreeSet<String> = strings(vector, "extra").into_iter().collect();
    check(&Facts {
        measure: &measure,
        record: &vector["record"],
        changed: &Changes {
            paths: strings(vector, "changed"),
            deleted: strings(vector, "deleted").into_iter().collect(),
            added: strings(vector, "addedFiles").into_iter().collect(),
        },
        added: &added,
        extra: &extra,
        results: &results,
        replies: &replies,
        blob: &|path| blobs.get(path).cloned(),
    })
}

#[test]
fn measure_check_vectors_pass() {
    let text = include_str!("../../../../conformance/vectors/packs/measure-check.jsonl");
    let mut failures = vec![];
    for line in text.lines() {
        let vector: Value = serde_json::from_str(line).unwrap();
        let got = run(&vector);
        let expect = &vector["expect"];
        let wrong = match (expect.get("ok"), expect["mismatch"].as_str(), &got) {
            (Some(_), _, Ok(())) => None,
            (_, Some(part), Err(error)) if error.contains(part) => None,
            _ => Some(format!("got {got:?}")),
        };
        if let Some(wrong) = wrong {
            failures.push(format!("{}: {wrong}", vector["id"]));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
