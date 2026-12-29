//! The run stats section and its description block, checked against the conformance vectors.

use adlc::{record_stats, run_stats, run_usage, state::RunState};
use adlc_conformance::{fixture::Scratch, schema, vectors};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;

fn state() -> RunState {
    serde_json::from_value(json!({"run":"T-1","request":"sample","branch":null,"session":"holder","open":0,"status":"open","flail":{},"waiting_for":"agent","questions":[],"answers":[]})).unwrap()
}

/// A usage report whose dispatch names its brief as text gets that brief's digest.
fn with_digest(mut report: Value) -> Value {
    if let Some(brief) = report["dispatch"]["brief"].as_str().map(str::to_owned) {
        report["dispatch"]["briefSha256"] =
            json!(adlc_evidence::lower_hex(&Sha256::digest(brief.as_bytes())));
        report["dispatch"].as_object_mut().unwrap().remove("brief");
    }
    report
}

#[test]
fn run_stats_vectors_pass() {
    let file = "run-state/run-stats.jsonl";
    let cases = vectors::load(file).unwrap();
    assert!(!cases.is_empty(), "add vectors to {file}");
    for case in &cases {
        schema::check_vector(file, &case.value).unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let dir = Scratch::temp("run-stats-vector");
        for report in case.value["usage"].as_array().into_iter().flatten() {
            run_usage::record(&dir, &with_digest(report.clone()))
                .unwrap_or_else(|e| panic!("{}: {}", case.at(), e.message));
        }
        if let Some(lines) = case.value["spend"].as_array() {
            let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
            fs::write(dir.join("spend.jsonl"), text).unwrap();
        }
        if let Some(lines) = case.value["host"].as_array() {
            let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
            fs::write(dir.join(adlc::host_load::FILE), text).unwrap();
        }
        if let Some(lines) = case.value["telemetry"].as_array() {
            fs::create_dir_all(dir.join("mutation")).unwrap();
            let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
            fs::write(dir.join("mutation/telemetry.jsonl"), text).unwrap();
        }
        for (step, review) in case.value["reviewStates"].as_object().into_iter().flatten() {
            fs::write(dir.join(format!("{step}.json")), review.to_string()).unwrap();
        }
        if let Some(proof) = case.value.get("baseProof") {
            fs::write(dir.join("base-proof.json"), proof.to_string()).unwrap();
        }
        let mut st = state();
        st.retroactive = case.value.get("retroactive").cloned();
        let log = case.value["log"].as_array().unwrap();
        let now = case.value["now"].as_u64().unwrap();
        // A `record` is the section that the run record holds from an earlier finish.
        // `core` is the build that takes the section.
        let core = case.value.get("core");
        let got = match &case.value["record"] {
            Value::Object(section) => Some(run_stats::after_round(
                section.clone(),
                &dir,
                log,
                &st,
                now,
                core,
            )),
            _ => run_stats::build(&dir, log, &st, now, core),
        };
        // An empty `expect` stands for a run with no step of P1 to P5.
        let want = Some(case.value["expect"].clone()).filter(|want| want != &json!({}));
        assert_eq!(got, want, "{}", case.at());
    }
}

#[test]
fn run_stats_block_vectors_pass() {
    let file = "run-state/run-stats-block.jsonl";
    let cases = vectors::load(file).unwrap();
    assert!(!cases.is_empty(), "add vectors to {file}");
    for case in &cases {
        schema::check_vector(file, &case.value).unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        assert_eq!(
            run_stats::block(&case.value["stats"]),
            case.value["expect"].as_str().unwrap(),
            "{}",
            case.at()
        );
        if let Some(review) = case.value.get("review").and_then(Value::as_str) {
            assert_eq!(
                run_stats::review(&case.value["stats"]),
                review,
                "{} review",
                case.at()
            );
        }
    }
}

#[test]
fn record_totals_vectors_pass() {
    let file = "run-state/record-totals.jsonl";
    let cases = vectors::load(file).unwrap();
    assert!(!cases.is_empty(), "add vectors to {file}");
    for case in &cases {
        schema::check_vector(file, &case.value).unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let totals = record_stats::totals(case.value["stats"].as_array().unwrap());
        assert_eq!(totals, case.value["expect"], "{}", case.at());
        assert_eq!(
            record_stats::render_totals(&totals).0,
            case.value["text"].as_str().unwrap(),
            "{}",
            case.at()
        );
    }
}

#[test]
fn status_cost_vectors_pass() {
    let file = "run-state/status-cost.jsonl";
    let cases = vectors::load(file).unwrap();
    assert!(!cases.is_empty(), "add vectors to {file}");
    for case in &cases {
        schema::check_vector(file, &case.value).unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let dir = Scratch::temp("status-cost-vector");
        for report in case.value["usage"].as_array().into_iter().flatten() {
            run_usage::record(&dir, &with_digest(report.clone()))
                .unwrap_or_else(|e| panic!("{}: {}", case.at(), e.message));
        }
        if let Some(lines) = case.value["spend"].as_array() {
            let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
            fs::write(dir.join("spend.jsonl"), text).unwrap();
        }
        let log = case.value["log"].as_array().unwrap();
        let now = case.value["now"].as_u64().unwrap();
        let usage = adlc::lower_bound::with_cost_text(run_usage::summary(&dir, log, &state(), now));
        let got = json!({"costUsd": usage["costUsd"], "costText": usage["costText"]});
        assert_eq!(got, case.value["expect"], "{}", case.at());
    }
}
