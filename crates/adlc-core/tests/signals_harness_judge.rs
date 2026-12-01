//! A `start` without a provider asks the signal judge through a harness dispatch (contract 5).
#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod signing_fixture;
mod support;

use adlc_conformance::core::Serve;
use adlc_models::stub::Stub;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

fn serve(repo: &Path, stub: &Stub) -> Serve {
    support::signing::signal_repo(repo);
    let commit = std::process::Command::new("git")
        .args([
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "Fixture",
        ])
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(commit.status.success());
    Serve::start_with_env(
        Path::new(support::BIN),
        repo,
        &[
            ("ADLC_NEXT_STEP_TABLE", "signals-fixture"),
            ("ADLC_AI_GATEWAY_URL", &stub.url()),
            ("AI_GATEWAY_API_KEY", ""),
        ],
    )
    .unwrap()
}

fn start(serve: &mut Serve, request: &str, extra: Value) -> Value {
    let mut fields = json!({
        "id": "start",
        "op": "start",
        "session": "harness-judge",
        "request": request,
        "capabilities": {"judgeDispatch": true},
    });
    for (key, value) in extra.as_object().unwrap() {
        fields[key] = value.clone();
    }
    serve
        .ask(&fields.to_string(), Duration::from_secs(30))
        .unwrap()
}

/// The packet file and its id, from a `judge-dispatch` refusal.
fn packet(reply: &Value) -> (std::path::PathBuf, String) {
    assert_eq!(reply["ok"], false, "{reply}");
    let refusal = &reply["refusal"];
    assert_eq!(refusal["code"], "judge-dispatch", "{reply}");
    let dispatch = &refusal["dispatch"];
    assert_eq!(dispatch["role"], "judge", "{reply}");
    assert_eq!(dispatch["title"], "start · judge", "{reply}");
    let brief = dispatch["brief"].as_str().unwrap();
    let path = brief
        .split_once("Read the file ")
        .and_then(|(_, rest)| rest.split_once(" and follow it."))
        .map(|(path, _)| std::path::PathBuf::from(path))
        .expect("the brief names the packet file");
    let id = path.file_stem().unwrap().to_str().unwrap().to_string();
    assert!(refusal["next"].as_str().unwrap().contains(&id), "{reply}");
    (path, id)
}

fn signals(repo: &Path, run: &str) -> Value {
    serde_json::from_slice(
        &std::fs::read(repo.join(format!(".git/adlc-next/runs/{run}/signals.json"))).unwrap(),
    )
    .unwrap()
}

fn reason(signals: &Value, id: &str) -> Option<String> {
    signals["signals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == id)
        .map(|s| s["reason"].as_str().unwrap().to_string())
}

fn verdicts(items: &[(&str, &str)]) -> String {
    json!({"verdicts": items
        .iter()
        .map(|(signal, verdict)| json!({"signal": signal, "verdict": verdict, "reason": "synthetic"}))
        .collect::<Vec<_>>()})
    .to_string()
}

#[test]
fn a_clear_reply_through_the_harness_leaves_out_only_ungated_signals() {
    if signing_fixture::isolated(
        "a_clear_reply_through_the_harness_leaves_out_only_ungated_signals",
    ) {
        return;
    }
    let repo = support::scratch_repo("harness-judge-clear");
    let stub = Stub::start(vec![]);
    let mut serve = serve(&repo, &stub);
    let refused = start(&mut serve, "Edit README.md", json!({}));
    let (path, id) = packet(&refused);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("JSON Schema"), "{text}");
    assert!(text.contains("Edit README.md"), "{text}");
    assert!(text.contains("unclear-request"), "{text}");
    let reply = verdicts(&[("behavior-change", "none"), ("unclear-request", "none")]);
    let started = start(
        &mut serve,
        "Edit README.md",
        json!({"judgeReplies": {id: reply}}),
    );
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap();
    let signals = signals(&repo, run);
    assert_eq!(reason(&signals, "behavior-change"), None, "{signals}");
    // `unclear-request` gates `questions` and `plan-approval`, so an agent's `none` cannot remove it.
    let unclear = reason(&signals, "unclear-request").expect("unclear-request stays");
    assert!(unclear.contains("cannot leave out"), "{unclear}");
    assert_eq!(signals["startJudge"], "harness", "{signals}");
    let log =
        std::fs::read_to_string(repo.join(format!(".git/adlc-next/runs/{run}/log.jsonl"))).unwrap();
    assert!(
        log.lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .any(|event| event["event"] == "judge" && event["source"] == "harness"),
        "{log}"
    );
    assert!(stub.requests().is_empty());
}

#[test]
fn invalid_missing_and_unsure_replies_add_the_signals() {
    if signing_fixture::isolated("invalid_missing_and_unsure_replies_add_the_signals") {
        return;
    }
    let cases = [
        ("invalid", "not json".to_string(), "judge reply invalid"),
        ("missing", String::new(), "judge reply missing"),
        (
            "extra-field",
            json!({"verdicts": [], "note": "x"}).to_string(),
            "judge reply invalid",
        ),
        (
            "unknown-verdict",
            json!({"verdicts": [{"signal": "unclear-request", "verdict": "drop", "reason": "x"}]})
                .to_string(),
            "judge reply invalid",
        ),
        (
            // A reply may not speak for a signal that is not in the packet.
            "outside-packet",
            verdicts(&[
                ("behavior-change", "none"),
                ("unclear-request", "none"),
                ("sensitive-code", "none"),
            ]),
            "judge reply invalid",
        ),
        (
            "unsure",
            verdicts(&[("behavior-change", "none"), ("unclear-request", "unsure")]),
            "harness judge: synthetic",
        ),
        (
            "absent",
            verdicts(&[("behavior-change", "none")]),
            "missing or conflicting verdicts",
        ),
        (
            "conflicting",
            verdicts(&[
                ("behavior-change", "none"),
                ("unclear-request", "none"),
                ("unclear-request", "add"),
            ]),
            "missing or conflicting verdicts",
        ),
    ];
    for (name, reply, expected) in cases {
        let repo = support::scratch_repo(&format!("harness-judge-{name}"));
        let stub = Stub::start(vec![]);
        let mut serve = serve(&repo, &stub);
        let (_, id) = packet(&start(&mut serve, "Edit README.md", json!({})));
        let started = start(
            &mut serve,
            "Edit README.md",
            json!({"judgeReplies": {id: reply}}),
        );
        assert_eq!(started["ok"], true, "{name}: {started}");
        let signals = signals(&repo, started["run"].as_str().unwrap());
        let unclear = reason(&signals, "unclear-request")
            .unwrap_or_else(|| panic!("{name}: unclear-request was left out: {signals}"));
        assert!(unclear.contains(expected), "{name}: {unclear}");
        assert!(stub.requests().is_empty());
    }
}

#[test]
fn a_harness_reply_never_removes_a_signal_that_the_rules_added() {
    if signing_fixture::isolated("a_harness_reply_never_removes_a_signal_that_the_rules_added") {
        return;
    }
    let repo = support::scratch_repo("harness-judge-rules");
    let stub = Stub::start(vec![]);
    let mut serve = serve(&repo, &stub);
    let request = "Edit .github/workflows/ci.yml";
    let (_, id) = packet(&start(&mut serve, request, json!({})));
    let reply = verdicts(&[("behavior-change", "none"), ("unclear-request", "none")]);
    let started = start(&mut serve, request, json!({"judgeReplies": {id: reply}}));
    assert_eq!(started["ok"], true, "{started}");
    let signals = signals(&repo, started["run"].as_str().unwrap());
    assert!(reason(&signals, "trust-root-change").is_some(), "{signals}");
    assert_eq!(reason(&signals, "behavior-change"), None, "{signals}");
}

#[test]
fn a_reply_for_another_packet_asks_again() {
    if signing_fixture::isolated("a_reply_for_another_packet_asks_again") {
        return;
    }
    let repo = support::scratch_repo("harness-judge-stale");
    let stub = Stub::start(vec![]);
    let mut serve = serve(&repo, &stub);
    let (_, id) = packet(&start(&mut serve, "Edit README.md", json!({})));
    let reply = verdicts(&[("behavior-change", "none"), ("unclear-request", "none")]);
    let again = start(
        &mut serve,
        "Edit README.md",
        json!({"judgeReplies": {"0000000000000000": reply}}),
    );
    let (_, second) = packet(&again);
    assert_eq!(second, id);
    assert!(
        again["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("for other packets"),
        "{again}"
    );
    let bad = start(
        &mut serve,
        "Edit README.md",
        json!({"judgeReplies": {id: 1}}),
    );
    assert_eq!(bad["refusal"]["code"], "bad-request", "{bad}");
}

#[test]
fn without_the_capability_the_reason_names_a_missing_judge() {
    if signing_fixture::isolated("without_the_capability_the_reason_names_a_missing_judge") {
        return;
    }
    let repo = support::scratch_repo("harness-judge-off");
    let stub = Stub::start(vec![]);
    let mut serve = serve(&repo, &stub);
    let started = start(
        &mut serve,
        "Edit README.md",
        json!({"capabilities": {"judgeDispatch": false}}),
    );
    assert_eq!(started["ok"], true, "{started}");
    let signals = signals(&repo, started["run"].as_str().unwrap());
    let unclear = reason(&signals, "unclear-request").unwrap();
    assert!(unclear.contains("judge not configured"), "{unclear}");
    assert!(signals.get("startJudge").is_none(), "{signals}");
}
