//! The run record built from run-state answers, checked against the conformance vectors.

use adlc_conformance::{schema, vectors};
use adlc_core::{run_record, state::RunState};
use serde_json::{Value, json};

#[test]
fn run_record_vectors_pass() {
    let file = "run-state/run-record.jsonl";
    let cases = vectors::load(file).unwrap();
    assert!(!cases.is_empty(), "add vectors to {file}");
    let mut failures = Vec::new();
    for case in &cases {
        schema::check_vector(file, &case.value).unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let stopped = case.value.get("stopped").cloned();
        let st: RunState = serde_json::from_value(json!({
            "run": "T-1",
            "request": "Synthetic request",
            "session": "s-1",
            "open": 0,
            "status": if stopped.is_some() { "stopped" } else { "open" },
            "stopped": stopped,
            "stoppedAt": case.value.get("stoppedAt"),
            "stoppedStep": case.value.get("stoppedStep"),
            "runRecord": case.value.get("runRecord"),
            "rebases": case.value.get("rebases").cloned().unwrap_or(json!([])),
            "resumes": case.value.get("resumes").cloned().unwrap_or(json!([])),
            "refusedReplies": refused_replies(case.value.get("refusedReplies"), case.at()),
            "flail": {},
            "waiting_for": "agent",
            "questions": [],
            "answers": case.value["answers"],
            "planning_questions": case.value.get("planningQuestions").cloned().unwrap_or(json!({})),
            "asked": case.value.get("asked").cloned().unwrap_or(json!({})),
            "followUps": case.value.get("followUps").cloned().unwrap_or(json!([])),
            "relatedTests": case.value.get("relatedTests").cloned().unwrap_or(json!({})),
            "flakyTests": case.value.get("flakyTests").cloned().unwrap_or(json!({})),
            "unrelatedTests": case.value.get("unrelatedTests").cloned().unwrap_or(json!({})),
            "headFailures": case.value.get("headFailures").cloned().unwrap_or(json!([])),
            "planWarnings": case.value.get("planWarnings").cloned().unwrap_or(json!([])),
            "stats": case.value.get("stats"),
            "reviewLevel": case.value.get("reviewLevel"),
            "level": case.value.get("level"),
            "runFiles": case.value.get("runFiles").cloned().unwrap_or(json!({})),
        }))
        .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let record = run_record::build(&st);
        if record["run"] != "T-1"
            || record["schema"] != "adlc.run-record/1"
            || record["decisions"] != case.value["expect"]
        {
            failures.push(format!("{}: got {}", case.at(), record["decisions"]));
        }
        // `followUps` is in the record exactly when the vector expects it.
        if record.get("followUps") != case.value.get("expectFollowUps") {
            failures.push(format!(
                "{}: got follow-ups {}",
                case.at(),
                record["followUps"]
            ));
        }
        if record.get("relatedTests") != case.value.get("expectRelatedTests") {
            failures.push(format!(
                "{}: got related tests {}",
                case.at(),
                record["relatedTests"]
            ));
        }
        // `flakyTests` and `unrelatedTests` are in the record exactly when the vector expects
        // them.
        for (key, expect) in [
            ("flakyTests", "expectFlakyTests"),
            ("unrelatedTests", "expectUnrelatedTests"),
            ("headFailures", "expectHeadFailures"),
        ] {
            if record.get(key) != case.value.get(expect) {
                failures.push(format!("{}: got {key} {}", case.at(), record[key]));
            }
        }
        // `planWarnings` is in the record exactly when the run state holds warnings.
        if record.get("planWarnings") != case.value.get("planWarnings") {
            failures.push(format!(
                "{}: got plan warnings {}",
                case.at(),
                record["planWarnings"]
            ));
        }
        // `stats` is in the record exactly when the run state holds it.
        if record.get("stats") != case.value.get("stats") {
            failures.push(format!("{}: got stats {}", case.at(), record["stats"]));
        }
        // `reviewLevel` is in the record exactly when the run state holds it. A state without
        // it, as an older run has, still parses.
        if record.get("reviewLevel") != case.value.get("reviewLevel") {
            failures.push(format!(
                "{}: got review level {}",
                case.at(),
                record["reviewLevel"]
            ));
        }
        // `level` is in the record exactly when run state holds it. A state without it, as an
        // older run has, still parses.
        if record.get("level") != case.value.get("level") {
            failures.push(format!("{}: got level {}", case.at(), record["level"]));
        }
        // `runFiles` is in the record exactly when the run state holds folded files.
        if record.get("runFiles") != case.value.get("runFiles") {
            failures.push(format!(
                "{}: got run files {}",
                case.at(),
                record["runFiles"]
            ));
        }
        if run_record::has_entries(&st)
            != (case.value["expect"] != json!([])
                || case.value.get("expectFollowUps").is_some()
                || case.value.get("expectRelatedTests").is_some()
                || case.value.get("expectFlakyTests").is_some()
                || case.value.get("expectUnrelatedTests").is_some()
                || case.value.get("expectHeadFailures").is_some()
                || case.value.get("stats").is_some())
        {
            failures.push(format!("{}: has_entries differs", case.at()));
        }
        let bytes: Value = serde_json::from_slice(&run_record::bytes(&st)).unwrap();
        if bytes != record {
            failures.push(format!("{}: bytes differ from the record", case.at()));
        }
        let digest = adlc_evidence::sha256(&run_record::bytes(&st));
        if let Some(expected) = case.value.get("sha256")
            && expected != digest.as_str()
        {
            failures.push(format!("{}: got digest {digest}", case.at()));
        }
        if let Some(expected) = case.value.get("stopCommits") {
            let tip = case.value["branchTip"].as_str().unwrap();
            let certified: Vec<&str> = case.value["certifiedCommits"]
                .as_array()
                .unwrap()
                .iter()
                .map(|commit| commit.as_str().unwrap())
                .collect();
            if run_record::stop_may_commit(tip, &certified) != expected.as_bool().unwrap() {
                failures.push(format!("{}: stop commit rule differs", case.at()));
            }
        }
        if let Some(expected) = case.value.get("commitsPlanFilesAtDone") {
            let step = case.value["doneStep"].as_str().unwrap();
            if adlc_core::planning::commits_plan_files_at_done(step) != expected.as_bool().unwrap()
            {
                failures.push(format!("{}: plan files commit at done differs", case.at()));
            }
        }
        // ADLC's own write record never enters the record.
        if case.value.get("runRecord").is_some() {
            let mut fresh = st.clone();
            fresh.run_record = None;
            if run_record::bytes(&fresh) != run_record::bytes(&st) {
                failures.push(format!("{}: runRecord changed the bytes", case.at()));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Joins a reply given as parts. A `{"gen": n}` part adds `n` letters and digits, so a
/// credential-shaped input is built at run time and no committed file holds one.
fn refused_replies(value: Option<&Value>, at: String) -> Value {
    let mut replies = value.cloned().unwrap_or(json!([]));
    for refused in replies.as_array_mut().unwrap() {
        let Some(parts) = refused["reply"].as_array() else {
            continue;
        };
        let mut state = at.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |state, byte| {
            (state ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
        let alphabet: Vec<char> = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789"
            .chars()
            .collect();
        let mut text = String::new();
        for part in parts {
            if let Some(literal) = part.as_str() {
                text.push_str(literal);
                continue;
            }
            let length = part["gen"]
                .as_u64()
                .unwrap_or_else(|| panic!("{at}: bad part"));
            for _ in 0..length {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                text.push(alphabet[((state >> 32) % alphabet.len() as u64) as usize]);
            }
        }
        refused["reply"] = json!(text);
    }
    replies
}
