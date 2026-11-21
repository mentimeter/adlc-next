use adlc_core::{run_usage, state::RunState};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "usage-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn state() -> RunState {
    serde_json::from_value(json!({"run":"T-00000000000000000000000001","request":"sample","branch":null,"session":"holder","open":0,"status":"open","flail":{},"waiting_for":"agent","questions":[],"answers":[]})).unwrap()
}
fn log() -> Vec<Value> {
    vec![
        json!({"ts":100,"request":{"op":"start"},"reply":{"ok":true,"step":"build","dispatch":{"brief":"Build it","role":"builder","model":"provider/model"}}}),
        json!({"ts":200,"request":{"op":"done"},"reply":{"ok":true,"step":"review","dispatch":{"brief":"Review it","role":"reviewer","model":"provider/review"}}}),
        json!({"ts":300,"request":{"op":"done"},"reply":{"ok":true,"step":null,"position":[2,2]}}),
    ]
}
fn message(id: &str, created: u64, completed: Option<u64>, input: u64) -> Value {
    json!({"id":id,"model":{"providerID":"provider","id":"model"},"agent":"agent","time":{"created":created,"completed":completed},"finish":null,"error":false,"tokens":{"input":input,"output":5,"reasoning":1,"cache":{"read":0,"write":0}},"cost":0.5})
}
fn report(session: &str, parent: Option<&str>, dispatch: Value, messages: Vec<Value>) -> Value {
    json!({"op":"usage","session":session,"parentSession":parent,"source":"opencode","semantics":"opencode-v2","dispatch":dispatch,"messages":messages})
}
fn dispatch(call: &str, model: &str, brief: &str) -> Value {
    json!({"call":call,"agent":"agent","model":model,"briefSha256":format!("{:x}",Sha256::digest(brief.as_bytes()))})
}
#[test]
fn record_validates_before_append_and_reports_next_action() {
    let dir = Dir::new();
    let mut request = report(
        "holder",
        None,
        Value::Null,
        vec![message("one", 110, Some(120), 1)],
    );
    request["messages"][0]["time"]["created"] = json!("bad");
    let refusal = run_usage::record(&dir.0, &request).unwrap_err();
    assert!(!refusal.code.is_empty() && !refusal.message.is_empty() && !refusal.next.is_empty());
    assert!(!dir.0.join("usage.jsonl").exists());
    request["messages"] = json!(vec![message("id", 110, Some(120), 1); 10001]);
    assert!(run_usage::record(&dir.0, &request).is_err());
    assert!(!dir.0.join("usage.jsonl").exists());
    let valid = report(
        "holder",
        None,
        Value::Null,
        vec![message("one", 110, Some(120), 1)],
    );
    run_usage::record(&dir.0, &valid).unwrap();
    let before = fs::read(dir.0.join("usage.jsonl")).unwrap();
    let mut bad = valid;
    bad["session"] = json!("   ");
    assert!(run_usage::record(&dir.0, &bad).is_err());
    assert_eq!(fs::read(dir.0.join("usage.jsonl")).unwrap(), before);
}
#[test]
fn summaries_keep_sources_separate_attribute_and_union_time() {
    let dir = Dir::new();
    fs::write(dir.0.join("spend.jsonl"), "{\"step\":\"build\",\"role\":\"judge\",\"model\":\"provider/model\",\"tokens_in\":10,\"tokens_out\":3,\"cost_usd\":1.0}\n").unwrap();
    let direct = report(
        "holder",
        None,
        Value::Null,
        vec![message("main", 110, Some(150), 100_000)],
    );
    run_usage::record(&dir.0, &direct).unwrap();
    run_usage::record(&dir.0, &direct).unwrap();
    run_usage::record(
        &dir.0,
        &report(
            "child",
            Some("holder"),
            dispatch("c1", "provider/model", "Build it"),
            vec![
                message("child", 130, Some(170), 200_001),
                message("outside", 99, Some(100), 7),
            ],
        ),
    )
    .unwrap();
    run_usage::record(
        &dir.0,
        &report(
            "child2",
            Some("holder"),
            dispatch("c2", "provider/review", "other"),
            vec![message("review", 210, Some(220), 100_001)],
        ),
    )
    .unwrap();
    run_usage::record(
        &dir.0,
        &report(
            "child3",
            Some("holder"),
            Value::Null,
            vec![message("unknown", 225, Some(230), 1)],
        ),
    )
    .unwrap();
    let result = run_usage::summary(&dir.0, &log(), &state(), 350);
    assert_eq!(result["core"]["run"]["calls"], 1);
    assert_eq!(result["harness"]["run"]["messages"], 4);
    assert_eq!(result["costUsd"], json!({"value":3.0,"complete":true}));
    assert_eq!(result["harness"]["outsideRun"], 1);
    assert_eq!(
        result["harness"]["byRole"]["main"]["context"]["over100k"],
        0
    );
    assert_eq!(
        result["harness"]["byRole"]["builder"]["context"]["over200k"],
        1
    );
    assert_eq!(
        result["harness"]["byRole"]["builder"]["attribution"]["brief"],
        1
    );
    assert_eq!(
        result["harness"]["byRole"]["reviewer"]["attribution"]["model"],
        1
    );
    assert_eq!(
        result["harness"]["byRole"]["unknown"]["attribution"]["no-matching-dispatch"],
        1
    );
    assert_eq!(
        result["harness"]["byStep"]["build"]["modelMs"],
        json!({"value":60,"complete":true})
    );
    assert_eq!(result["harness"]["byStep"]["build"]["otherMs"]["value"], 40);
}
#[test]
fn incomplete_and_old_and_unreadable_evidence_are_not_zero() {
    let dir = Dir::new();
    assert_eq!(
        run_usage::summary(&dir.0, &log(), &state(), 350)["harness"]["status"],
        "not-recorded"
    );
    let mut partial = message("partial", 110, None, 1);
    partial["cost"] = Value::Null;
    run_usage::record(&dir.0, &report("holder", None, Value::Null, vec![partial])).unwrap();
    let result = run_usage::summary(&dir.0, &log(), &state(), 350);
    assert_eq!(result["costUsd"]["complete"], false);
    assert_eq!(
        result["harness"]["byStep"]["build"]["otherMs"]["reason"],
        "model-time-partial"
    );
    assert_eq!(result["harness"]["byRole"]["main"]["context"]["missing"], 1);
    fs::write(dir.0.join("usage.jsonl"), "broken\n").unwrap();
    assert!(run_usage::summary(&dir.0, &log(), &state(), 350).is_null());
}
