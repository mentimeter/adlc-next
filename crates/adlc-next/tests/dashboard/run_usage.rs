use adlc_core::{run_usage, state::RunState};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;

struct Dir(adlc_conformance::fixture::Scratch);
impl Dir {
    fn new() -> Self {
        Self(adlc_conformance::fixture::Scratch::temp("usage-test"))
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
    json!({"call":call,"agent":"agent","model":model,"briefSha256":adlc_evidence::lower_hex(&Sha256::digest(brief.as_bytes()))})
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
    request["source"] = json!("invalid");
    let refusal = run_usage::record(&dir.0, &request).unwrap_err();
    assert!(!refusal.code.is_empty() && !refusal.message.is_empty() && !refusal.next.is_empty());
    assert!(!dir.0.join("usage.jsonl").exists());
    request["source"] = json!("opencode");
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
fn invalid_messages_are_skipped_without_losing_valid_messages() {
    let dir = Dir::new();
    let mut bad = message("bad", 110, Some(120), 1);
    bad["time"]["created"] = json!("invalid");
    let result = run_usage::record(
        &dir.0,
        &report(
            "holder",
            None,
            Value::Null,
            vec![bad, message("good", 110, Some(120), 2)],
        ),
    )
    .unwrap();
    assert_eq!(result["skipped"], 1);
    assert_eq!(result["skipReasons"][0]["reason"], "invalid-message");
    assert_eq!(
        run_usage::summary(&dir.0, &log(), &state(), 350)["harness"]["run"]["messages"],
        1
    );
}

#[test]
fn full_usage_file_is_refused_and_marks_summary_incomplete() {
    let dir = Dir::new();
    let path = dir.0.join("usage.jsonl");
    let file = fs::File::create(&path).unwrap();
    file.set_len(16 * 1024 * 1024).unwrap();
    let refusal = run_usage::record(
        &dir.0,
        &report(
            "holder",
            None,
            Value::Null,
            vec![message("x", 110, Some(120), 1)],
        ),
    )
    .unwrap_err();
    assert_eq!(refusal.code, "usage-file-full");
    fs::remove_file(path).unwrap();
    let summary = run_usage::summary(&dir.0, &log(), &state(), 350);
    assert_eq!(summary["harness"]["reason"], "usage-file-full");
    assert_eq!(summary["costUsd"]["complete"], false);
}

#[test]
fn messages_in_a_revisited_step_are_not_silently_lost() {
    let dir = Dir::new();
    run_usage::record(
        &dir.0,
        &report(
            "holder",
            None,
            Value::Null,
            vec![message("x", 250, Some(260), 1)],
        ),
    )
    .unwrap();
    let entries = vec![
        json!({"ts":100,"request":{"op":"start"},"reply":{"ok":true,"step":"build"}}),
        json!({"ts":200,"request":{"op":"done"},"reply":{"ok":true,"step":"review"}}),
        json!({"ts":240,"request":{"op":"done"},"reply":{"ok":true,"step":"build"}}),
        json!({"ts":300,"request":{"op":"done"},"reply":{"ok":true,"step":null,"position":[2,2]}}),
    ];
    let result = run_usage::summary(&dir.0, &entries, &state(), 350);
    assert!(
        result["harness"]["byStep"]["build"]["messages"] == 1
            || result["harness"]["unattributedMessages"] == 1,
        "{result}"
    );
}

#[test]
fn summaries_keep_sources_separate_attribute_and_union_time() {
    let dir = Dir::new();
    // A harness premortem line counts nowhere: ADLC's total keeps one call and a complete cost.
    fs::write(dir.0.join("spend.jsonl"), "{\"step\":\"build\",\"role\":\"judge\",\"model\":\"provider/model\",\"tokens_in\":10,\"tokens_out\":3,\"cost_usd\":1.0}\n{\"step\":\"premortem\",\"role\":\"premortem\",\"model\":\"harness\",\"family\":\"harness\",\"tokens_in\":0,\"tokens_out\":0,\"cost_usd\":null,\"check\":\"premortem\",\"items\":1}\n").unwrap();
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
    // Match dispatch receipt times to this synthetic run's clock.
    let path = dir.0.join("usage.jsonl");
    let mut entries: Vec<Value> = fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for entry in &mut entries {
        if entry["call"] == "c1" {
            entry["reportedAt"] = json!(120);
        }
        if entry["call"] == "c2" {
            entry["reportedAt"] = json!(205);
        }
    }
    fs::write(
        &path,
        entries.iter().map(|e| format!("{e}\n")).collect::<String>(),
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

#[test]
fn reopened_review_round_and_variant_models_attribute_spend_to_their_roles() {
    let dir = Dir::new();
    let entries = vec![
        json!({"ts":100,"request":{"op":"start"},"reply":{"ok":true,"step":"build",
            "dispatch":{"role":"builder","model":"team/mid","gatewayModel":"vmc/adlc-mid","brief":"Build round 1"}}}),
        json!({"ts":200,"request":{"op":"done"},"reply":{"ok":true,"step":"review",
            "dispatches":[{"role":"reviewer.correctness","model":"team/correctness","brief":"Review round 1"}]}}),
        // Review reopens build, then reopens review for round 2.
        json!({"ts":300,"request":{"op":"done"},"reply":{"ok":true,"step":"build",
            "dispatch":{"role":"builder","model":"team/mid","gatewayModel":"vmc/adlc-mid","brief":"Build round 2"}}}),
        json!({"ts":400,"request":{"op":"done"},"reply":{"ok":true,"step":"review",
            "dispatches":[{"role":"reviewer.correctness","model":"team/correctness","brief":"Review round 2"}]}}),
        json!({"ts":500,"request":{"op":"done"},"reply":{"ok":true,"step":null,"finished":true}}),
    ];
    // Round 1 reviewer matched by brief, reopened round 2 reviewer matched by model with #high
    // variant (even though two different briefs were issued for reviewer.correctness), and
    // reopened round 2 builder matched by gatewayModel.
    for (session, call, model, prompt, msg_id, created, completed) in [
        (
            "rev-1",
            "c-rev-1",
            "team/correctness",
            "Review round 1",
            "m-rev-1",
            220,
            250,
        ),
        (
            "build-2",
            "c-build-2",
            "vmc/adlc-mid",
            "altered prompt",
            "m-build-2",
            320,
            350,
        ),
        (
            "rev-2",
            "c-rev-2",
            "team/correctness#high",
            "altered prompt 2",
            "m-rev-2",
            420,
            460,
        ),
        (
            // A late message whose brief matches Review round 1 after the step moved.
            "rev-late",
            "c-rev-late",
            "other/model",
            "Review round 1",
            "m-rev-late",
            310,
            315,
        ),
    ] {
        run_usage::record(
            &dir.0,
            &report(
                session,
                Some("holder"),
                dispatch(call, model, prompt),
                vec![message(msg_id, created, Some(completed), 1000)],
            ),
        )
        .unwrap();
    }
    let path = dir.0.join("usage.jsonl");
    let mut lines: Vec<Value> = fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for entry in &mut lines {
        match entry["call"].as_str() {
            Some("c-rev-1") => entry["reportedAt"] = json!(210),
            Some("c-build-2") => entry["reportedAt"] = json!(310),
            Some("c-rev-2") => entry["reportedAt"] = json!(410),
            Some("c-rev-late") => entry["reportedAt"] = json!(305),
            _ => {}
        }
    }
    fs::write(
        &path,
        lines.iter().map(|e| format!("{e}\n")).collect::<String>(),
    )
    .unwrap();
    let result = run_usage::summary(&dir.0, &entries, &state(), 600);
    let harness = &result["harness"];
    assert!(
        harness["byRole"].get("unknown").is_none(),
        "no unknown spend expected: {harness}"
    );
    assert_eq!(harness["byRole"]["reviewer.correctness"]["messages"], 3);
    assert_eq!(harness["byRole"]["builder"]["messages"], 1);
    assert_eq!(harness["unattributedMessages"], 0);
    // Both visits of review (200..300 and 400..500) aggregate into byStep["review"].
    assert_eq!(harness["byStep"]["review"]["wallMs"], 200);
    assert_eq!(harness["byStep"]["review"]["messages"], 2);
    assert_eq!(
        harness["byStep"]["review"]["byRole"]["reviewer.correctness"]["messages"],
        2
    );
    assert_eq!(harness["byStep"]["build"]["wallMs"], 200);
    assert_eq!(
        harness["byStep"]["build"]["byRole"]["builder"]["messages"],
        1
    );
}
