use adlc_core::{run_usage, state::RunState};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "usage-more-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn state() -> RunState {
    serde_json::from_value(json!({"run":"T-00000000000000000000000001","request":"sample","session":"holder","open":0,"status":"open","flail":{},"waiting_for":"agent","questions":[],"answers":[]})).unwrap()
}
fn entries() -> Vec<Value> {
    vec![
        json!({"ts":100,"request":{"op":"start"},"reply":{"ok":true,"step":"build","dispatch":{"brief":"one","role":"builder","model":"provider/model"}}}),
        json!({"ts":200,"request":{"op":"done"},"reply":{"ok":true,"step":null,"position":[1,1]}}),
    ]
}
#[test]
fn unreported_dispatch_makes_step_and_cost_partial() {
    let dir = Dir::new();
    fs::write(dir.0.join("usage.jsonl"), format!("{}\n", json!({"source":"opencode","semantics":"opencode-v2","session":"child","parentSession":"holder","call":"call","agent":null,"model":"provider/model","briefSha256":null,"reportedAt":150}))).unwrap();
    let summary = run_usage::summary(&dir.0, &entries(), &state(), 250);
    let step = &summary["harness"]["byStep"]["build"];
    assert_eq!(step["dispatches"][0]["usage"], Value::Null);
    assert_eq!(step["dispatches"][0]["reason"], "no-usage-reported");
    assert_eq!(step["complete"], false);
    assert_eq!(step["modelMs"]["complete"], false);
    assert_eq!(step["otherMs"]["reason"], "model-time-partial");
    assert_eq!(summary["costUsd"]["complete"], false);
}
#[test]
fn failed_message_is_retained_and_missing_fields_are_partial() {
    let dir = Dir::new();
    let request = json!({"op":"usage","session":"holder","parentSession":null,"source":"opencode","semantics":"opencode-v2","dispatch":null,"messages":[{"id":"failed","time":{"created":120,"completed":140},"error":true,"tokens":{"input":100001,"output":3,"cache":{"read":null,"write":0}},"cost":0}]});
    run_usage::record(&dir.0, &request).unwrap();
    let summary = run_usage::summary(&dir.0, &entries(), &state(), 250);
    let main = &summary["harness"]["byRole"]["main"];
    assert_eq!(main["failed"], 1);
    assert_eq!(main["input"]["value"], 100001);
    assert_eq!(main["context"]["peak"], Value::Null);
    assert_eq!(main["context"]["missing"], 1);
    assert_eq!(main["costUsd"]["value"], Value::Null);
    assert_eq!(summary["costUsd"]["complete"], false);
    let written = fs::read_to_string(dir.0.join("usage.jsonl")).unwrap();
    let line: Value = serde_json::from_str(written.trim()).unwrap();
    assert_eq!(line["reportedCostUsd"], 0.0);
    assert_eq!(line["unknown"]["costUsd"], "zero-cost-reported");
}
