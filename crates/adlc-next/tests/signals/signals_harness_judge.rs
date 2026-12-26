//! A `start` without a provider asks the signal judge through a harness dispatch (contract 5).
use crate::fixture as signing_fixture;
use crate::support;

use adlc_conformance::core::Serve;
use adlc_conformance::model_stub::Stub;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

fn serve(repo: &Path, stub: &Stub) -> Serve {
    support::signing::signal_repo(repo);
    let commit = adlc_conformance::test_env::git()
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
    assert_eq!(dispatch["title"], "P0 Triage · Triage request", "{reply}");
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
fn a_clear_reply_through_the_harness_leaves_out_both_signals() {
    if signing_fixture::isolated(
        "signals_harness_judge::a_clear_reply_through_the_harness_leaves_out_both_signals",
    ) {
        return;
    }
    let repo = support::scratch_repo("harness-judge-clear");
    let stub = Stub::start(vec![]);
    let mut serve = serve(&repo, &stub);
    let refused = start(&mut serve, "Edit README.md", json!({}));
    let (path, id) = packet(&refused);
    let brief = refused["refusal"]["dispatch"]["brief"]
        .as_str()
        .unwrap()
        .to_owned();
    let titled = serve
        .ask(
            &json!({
                "id": "title",
                "op": "tool-before",
                "session": "harness-judge",
                "tool": "subagent",
                "args": {"description": "Run triage judge request", "prompt": brief},
            })
            .to_string(),
            Duration::from_secs(30),
        )
        .unwrap();
    assert_eq!(titled["title"], "P0 Triage · Triage request", "{titled}");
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
    // A harness judge may leave out `unclear-request`, although it gates `questions`.
    assert_eq!(reason(&signals, "unclear-request"), None, "{signals}");
    assert_eq!(started["step"], "minimal", "{started}");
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
    if signing_fixture::isolated(
        "signals_harness_judge::invalid_missing_and_unsure_replies_add_the_signals",
    ) {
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
    if signing_fixture::isolated(
        "signals_harness_judge::a_harness_reply_never_removes_a_signal_that_the_rules_added",
    ) {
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
fn a_reply_for_another_packet_spends_the_one_try() {
    if signing_fixture::isolated(
        "signals_harness_judge::a_reply_for_another_packet_spends_the_one_try",
    ) {
        return;
    }
    let repo = support::scratch_repo("harness-judge-stale");
    let stub = Stub::start(vec![]);
    let mut serve = serve(&repo, &stub);
    let bad = start(
        &mut serve,
        "Edit README.md",
        json!({"judgeReplies": {"0123456789abcdef": 1}}),
    );
    assert_eq!(bad["refusal"]["code"], "bad-request", "{bad}");
    let reply = verdicts(&[("behavior-change", "none"), ("unclear-request", "none")]);
    let stale = start(
        &mut serve,
        "Edit README.md",
        json!({"judgeReplies": {"0000000000000000": reply}}),
    );
    let (path, _) = packet(&stale);
    assert!(
        stale["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("for other packets"),
        "{stale}"
    );
    // The dispatch went out once. A repeat with only the stale reply does not ask again.
    let again = start(
        &mut serve,
        "Edit README.md",
        json!({"judgeReplies": {"0000000000000000": reply}}),
    );
    assert_eq!(again["ok"], true, "{again}");
    assert!(!path.exists(), "the spent packet file must go");
    let signals = signals(&repo, again["run"].as_str().unwrap());
    for id in ["behavior-change", "unclear-request"] {
        let reason = reason(&signals, id).unwrap_or_else(|| panic!("{id} stays: {signals}"));
        assert!(reason.contains("judge reply missing"), "{reason}");
    }
}

#[test]
fn the_judge_gets_one_try_per_packet() {
    if signing_fixture::isolated("signals_harness_judge::the_judge_gets_one_try_per_packet") {
        return;
    }
    let repo = support::scratch_repo("harness-judge-one-try");
    let stub = Stub::start(vec![]);
    let mut serve = serve(&repo, &stub);
    let (path, _) = packet(&start(&mut serve, "Edit README.md", json!({})));
    assert!(path.is_file());
    let refused = start(&mut serve, "Edit README.md", json!({}));
    assert_eq!(refused["ok"], true, "{refused}");
    assert!(!path.exists(), "the spent packet file must go");
    let signals = signals(&repo, refused["run"].as_str().unwrap());
    let behavior = reason(&signals, "behavior-change").expect("behavior-change stays");
    assert!(behavior.contains("judge reply missing"), "{behavior}");
    assert_eq!(signals["startJudge"], "harness", "{signals}");
}

/// A `minimal` run that a harness judge started, with a committed change, and a `serve` for
/// `done`. The start has a gateway key, which the judge never uses.
fn minimal_run(label: &str) -> (adlc_conformance::fixture::Scratch, Serve, Stub) {
    let repo = support::scratch_repo(label);
    let answer = json!({"verdicts": [
        {"signal": "behavior-change", "verdict": "none", "reason": "docs"},
        {"signal": "unclear-request", "verdict": "none", "reason": "clear"}
    ]});
    let gateway = Stub::start(vec![]);
    // `serve` prepares the repository; this test needs its own processes.
    drop(serve(&repo, &gateway));
    let key = ["test", "key"].join("-");
    let mut keyed = Serve::start_with_env(
        Path::new(support::BIN),
        &repo,
        &[
            ("ADLC_NEXT_STEP_TABLE", "signals-fixture"),
            ("ADLC_AI_GATEWAY_URL", &gateway.url()),
            ("AI_GATEWAY_API_KEY", &key),
        ],
    )
    .unwrap();
    let started = adlc_conformance::core::HarnessJudge::answering([answer]).ask(
        &mut keyed,
        json!({"id": "start", "op": "start", "session": "harness-judge", "request": "Edit README.md"}),
        Duration::from_secs(30),
    );
    assert_eq!(started["step"], "minimal", "{started}");
    assert!(gateway.requests().is_empty());
    drop(keyed);
    std::fs::write(repo.join("Guide.mdx"), "# A guide\n").unwrap();
    for args in [
        &["add", "Guide.mdx"][..],
        &["-c", "commit.gpgsign=false", "commit", "-q", "-m", "Guide"],
    ] {
        let out = adlc_conformance::test_env::git()
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }
    let stub = Stub::start(vec![]);
    let keyless = Serve::start_with_env(
        Path::new(support::BIN),
        &repo,
        &[
            ("ADLC_NEXT_STEP_TABLE", "signals-fixture"),
            ("ADLC_AI_GATEWAY_URL", &stub.url()),
            ("AI_GATEWAY_API_KEY", ""),
        ],
    )
    .unwrap();
    (repo, keyless, stub)
}

fn done(serve: &mut Serve, extra: Value) -> Value {
    let mut fields = json!({"id": "done", "op": "done", "session": "harness-judge"});
    for (key, value) in extra.as_object().unwrap() {
        fields[key] = value.clone();
    }
    serve
        .ask(&fields.to_string(), Duration::from_secs(60))
        .unwrap()
}

fn status(serve: &mut Serve) -> Value {
    serve
        .ask(
            &json!({"id": "status", "op": "status", "session": "harness-judge"}).to_string(),
            Duration::from_secs(30),
        )
        .unwrap()
}

#[test]
fn the_diff_judgment_at_done_goes_through_the_harness() {
    if signing_fixture::isolated(
        "signals_harness_judge::the_diff_judgment_at_done_goes_through_the_harness",
    ) {
        return;
    }
    let (repo, mut serve, stub) = minimal_run("harness-judge-done");
    let refused = done(&mut serve, json!({}));
    assert_eq!(refused["ok"], false, "{refused}");
    let refusal = &refused["refusal"];
    assert_eq!(refusal["code"], "judge-dispatch", "{refused}");
    assert_eq!(refusal["dispatch"]["role"], "judge", "{refused}");
    assert_eq!(
        refusal["dispatch"]["title"], "P4 Build · Triage diff",
        "{refused}"
    );
    assert!(
        refusal["next"]
            .as_str()
            .unwrap()
            .contains("call done again"),
        "{refused}"
    );
    let brief = refusal["dispatch"]["brief"].as_str().unwrap();
    let titled = serve
        .ask(
            &json!({
                "id": "title",
                "op": "tool-before",
                "session": "harness-judge",
                "tool": "subagent",
                "args": {"description": "Run the judge", "prompt": brief},
            })
            .to_string(),
            Duration::from_secs(30),
        )
        .unwrap();
    assert_eq!(titled["title"], "P4 Build · Triage diff", "{titled}");
    let path = brief
        .split_once("Read the file ")
        .and_then(|(_, rest)| rest.split_once(" and follow it."))
        .map(|(path, _)| std::path::PathBuf::from(path))
        .expect("the brief names the packet file");
    let id = path.file_stem().unwrap().to_str().unwrap().to_string();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("Guide.mdx"), "{text}");
    // The refusal changes no run state: the step stays open.
    assert_eq!(status(&mut serve)["step"], "minimal");
    let reply = verdicts(&[("behavior-change", "none")]);
    let passed = done(&mut serve, json!({"judgeReplies": {id: reply}}));
    assert_eq!(passed["ok"], true, "{passed}");
    assert!(passed["step"].is_null(), "{passed}");
    assert!(!path.exists());
    let run = std::fs::read_dir(repo.join(".git/adlc-next/runs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let log = std::fs::read_to_string(run.join("log.jsonl")).unwrap();
    assert!(
        log.lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .any(|event| event["event"] == "judge"
                && event["source"] == "harness"
                && event["note"].as_str().unwrap().contains("diff")),
        "{log}"
    );
    assert!(stub.requests().is_empty());
}

#[test]
fn a_done_without_the_judge_reply_adds_the_signal_after_one_try() {
    if signing_fixture::isolated(
        "signals_harness_judge::a_done_without_the_judge_reply_adds_the_signal_after_one_try",
    ) {
        return;
    }
    let (repo, mut serve, stub) = minimal_run("harness-judge-done-missing");
    let refused = done(&mut serve, json!({}));
    assert_eq!(refused["refusal"]["code"], "judge-dispatch", "{refused}");
    let again = done(&mut serve, json!({}));
    assert_eq!(again["ok"], true, "{again}");
    assert!(
        !again["step"].is_null(),
        "behavior-change adds steps: {again}"
    );
    let run = std::fs::read_dir(repo.join(".git/adlc-next/runs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let saved: Value =
        serde_json::from_slice(&std::fs::read(run.join("signals.json")).unwrap()).unwrap();
    let behavior = reason(&saved, "behavior-change").expect("behavior-change is added");
    assert!(behavior.contains("judge reply missing"), "{behavior}");
    assert!(stub.requests().is_empty());
}

#[test]
fn without_the_capability_the_reason_names_a_missing_judge() {
    if signing_fixture::isolated(
        "signals_harness_judge::without_the_capability_the_reason_names_a_missing_judge",
    ) {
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

const DONE_WHEN: &str =
    "Edit README.md\n\n## Done when\n- [ ] README.md names the install command.";

#[test]
fn without_any_judge_a_done_when_list_leaves_out_unclear_request() {
    if signing_fixture::isolated(
        "signals_harness_judge::without_any_judge_a_done_when_list_leaves_out_unclear_request",
    ) {
        return;
    }
    let repo = support::scratch_repo("harness-judge-done-when-off");
    let stub = Stub::start(vec![]);
    let mut serve = serve(&repo, &stub);
    let started = start(
        &mut serve,
        DONE_WHEN,
        json!({"capabilities": {"judgeDispatch": false}}),
    );
    assert_eq!(started["ok"], true, "{started}");
    let signals = signals(&repo, started["run"].as_str().unwrap());
    assert_eq!(reason(&signals, "unclear-request"), None, "{signals}");
    let behavior = reason(&signals, "behavior-change").expect("behavior-change stays");
    assert!(behavior.contains("judge not configured"), "{behavior}");
    assert!(stub.requests().is_empty());
}

#[test]
fn a_harness_judge_decides_unclear_request_for_a_done_when_list() {
    if signing_fixture::isolated(
        "signals_harness_judge::a_harness_judge_decides_unclear_request_for_a_done_when_list",
    ) {
        return;
    }
    let repo = support::scratch_repo("harness-judge-done-when-on");
    let stub = Stub::start(vec![]);
    let mut serve = serve(&repo, &stub);
    let refused = start(&mut serve, DONE_WHEN, json!({}));
    let (path, id) = packet(&refused);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("unclear-request"), "{text}");
    let reply = verdicts(&[("behavior-change", "none"), ("unclear-request", "none")]);
    let started = start(&mut serve, DONE_WHEN, json!({"judgeReplies": {id: reply}}));
    assert_eq!(started["ok"], true, "{started}");
    let signals = signals(&repo, started["run"].as_str().unwrap());
    assert_eq!(reason(&signals, "unclear-request"), None, "{signals}");
}

/// Starts a run with no judge at all, with `files` committed in the repository first.
fn start_without_judge(name: &str, files: &[(&str, &str)], request: &str) -> Value {
    let repo = support::scratch_repo(name);
    for (path, text) in files {
        let full = repo.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    }
    let add = adlc_conformance::test_env::git()
        .args(["add", "-A"])
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(add.status.success());
    let stub = Stub::start(vec![]);
    let mut serve = serve(&repo, &stub);
    let started = start(
        &mut serve,
        request,
        json!({"capabilities": {"judgeDispatch": false}}),
    );
    assert_eq!(started["ok"], true, "{started}");
    assert!(stub.requests().is_empty());
    let signals = signals(&repo, started["run"].as_str().unwrap());
    assert_eq!(signals["judge"], "unavailable", "{signals}");
    let behavior = reason(&signals, "behavior-change").expect("behavior-change stays");
    assert!(behavior.contains("judge not configured"), "{behavior}");
    signals
}

#[test]
fn without_any_judge_local_code_in_scope_leaves_out_outside_dependency() {
    if signing_fixture::isolated(
        "signals_harness_judge::without_any_judge_local_code_in_scope_leaves_out_outside_dependency",
    ) {
        return;
    }
    let signals = start_without_judge(
        "no-judge-scope-local",
        &[("src/list.rs", "pub fn rows() -> Vec<u8> {\n    vec![]\n}\n")],
        "Sort the list in src/list.rs",
    );
    assert_eq!(reason(&signals, "outside-dependency"), None, "{signals}");
    assert_eq!(
        signals["outsideFacts"], "no judge: scope read (1 file), no outside dependency found.",
        "{signals}"
    );
}

#[test]
fn without_any_judge_a_client_in_a_named_folder_raises_outside_dependency() {
    if signing_fixture::isolated(
        "signals_harness_judge::without_any_judge_a_client_in_a_named_folder_raises_outside_dependency",
    ) {
        return;
    }
    let signals = start_without_judge(
        "no-judge-scope-client",
        &[
            ("web/rows.js", "export const rows = [];\n"),
            ("web/list.js", "export const load = () => fetch(url);\n"),
        ],
        "Sort the list in web/",
    );
    let outside = reason(&signals, "outside-dependency").expect("raised");
    assert_eq!(
        outside,
        "no judge: web/list.js names an outside dependency."
    );
    assert!(signals.get("outsideFacts").is_none(), "{signals}");
}

#[test]
fn without_any_judge_no_file_in_scope_fails_closed_with_the_cause() {
    if signing_fixture::isolated(
        "signals_harness_judge::without_any_judge_no_file_in_scope_fails_closed_with_the_cause",
    ) {
        return;
    }
    let signals = start_without_judge(
        "no-judge-scope-empty",
        &[("src/list.rs", "fn rows() {}\n")],
        "Sort the list",
    );
    let outside = reason(&signals, "outside-dependency").expect("added");
    assert!(outside.contains("no file in scope"), "{outside}");
}

#[cfg(unix)]
#[test]
fn without_any_judge_a_symbolic_link_in_scope_fails_closed_with_the_cause() {
    if signing_fixture::isolated(
        "signals_harness_judge::without_any_judge_a_symbolic_link_in_scope_fails_closed_with_the_cause",
    ) {
        return;
    }
    let repo = support::scratch_repo("no-judge-scope-link");
    std::fs::write(repo.join("rows.rs"), "fn rows() {}\n").unwrap();
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::os::unix::fs::symlink("../rows.rs", repo.join("src/list.rs")).unwrap();
    let add = adlc_conformance::test_env::git()
        .args(["add", "-A"])
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(add.status.success());
    let stub = Stub::start(vec![]);
    let mut serve = serve(&repo, &stub);
    let started = start(
        &mut serve,
        "Sort the list in src/list.rs",
        json!({"capabilities": {"judgeDispatch": false}}),
    );
    assert_eq!(started["ok"], true, "{started}");
    let signals = signals(&repo, started["run"].as_str().unwrap());
    let outside = reason(&signals, "outside-dependency").expect("added");
    assert!(
        outside.contains("cannot read the scope (src/list.rs is a symbolic link)"),
        "{outside}"
    );
}

#[cfg(unix)]
#[test]
fn without_any_judge_a_path_through_a_linked_folder_outside_the_worktree_fails_closed() {
    if signing_fixture::isolated(
        "signals_harness_judge::without_any_judge_a_path_through_a_linked_folder_outside_the_worktree_fails_closed",
    ) {
        return;
    }
    let outside = support::scratch_repo("no-judge-scope-outside-target");
    std::fs::write(outside.join("list.rs"), "fn rows() {}\n").unwrap();
    let repo = support::scratch_repo("no-judge-scope-outside");
    std::os::unix::fs::symlink(&outside, repo.join("lib")).unwrap();
    let add = adlc_conformance::test_env::git()
        .args(["add", "-A"])
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(add.status.success());
    let stub = Stub::start(vec![]);
    let mut serve = serve(&repo, &stub);
    let started = start(
        &mut serve,
        "Sort the list in lib/list.rs",
        json!({"capabilities": {"judgeDispatch": false}}),
    );
    assert_eq!(started["ok"], true, "{started}");
    let signals = signals(&repo, started["run"].as_str().unwrap());
    let reason = reason(&signals, "outside-dependency").expect("added");
    assert!(
        reason.contains("cannot read the scope (lib/list.rs resolves outside the worktree)"),
        "{reason}"
    );
    assert!(signals.get("outsideFacts").is_none(), "{signals}");
}

/// A subagent cannot start the diff judge. Its `done` returns it to the main agent, and the main
/// agent's next packet holds the judge dispatch (contract §11.1, "Related test selection").
#[test]
fn a_builder_hands_the_diff_judge_back_to_the_main_agent() {
    if signing_fixture::isolated(
        "signals_harness_judge::a_builder_hands_the_diff_judge_back_to_the_main_agent",
    ) {
        return;
    }
    for (case, builder) in [("builder", true), ("other-subagent", false)] {
        let (repo, mut serve, stub) = minimal_run(&format!("harness-judge-hand-back-{case}"));
        let git = adlc_core::git::discover(&repo).unwrap();
        let run = std::fs::read_dir(repo.join(".git/adlc-next/runs"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .file_name()
            .into_string()
            .unwrap();
        let dir = adlc_core::state::run_dir(&git.common_dir, &run);
        adlc_core::state::record_parent(&git.common_dir, "harness-judge", "main-agent").unwrap();
        let set = |builder: bool| {
            let mut st = adlc_core::state::load(&git.common_dir, &run).unwrap();
            st.capabilities.insert("subagents".into(), true);
            st.root_session = Some("main-agent".into());
            st.builder = builder.then(|| st.session.clone());
            adlc_core::state::save_atomic(&dir, &st).unwrap();
        };
        set(builder);
        let returned = done(&mut serve, json!({}));
        assert_eq!(returned["refusal"]["code"], "judge-dispatch", "{returned}");
        assert!(returned["refusal"]["dispatch"].is_null(), "{returned}");
        assert!(
            returned["refusal"]["next"]
                .as_str()
                .unwrap()
                .starts_with("Return to the main agent now"),
            "{returned}"
        );
        set(false);
        let packet = serve
            .ask(
                &json!({"id": "next", "op": "next", "session": "main-agent"}).to_string(),
                Duration::from_secs(30),
            )
            .unwrap();
        assert_eq!(packet["dispatch"]["role"], "judge", "{packet}");
        let instruction = packet["instruction"].as_str().unwrap();
        assert!(instruction.starts_with("A judge for this step"), "{packet}");
        let brief = packet["dispatch"]["brief"].as_str().unwrap();
        let path = brief
            .split_once("Read the file ")
            .and_then(|(_, rest)| rest.split_once(" and follow it."))
            .map(|(path, _)| std::path::PathBuf::from(path))
            .expect("the brief names the packet file");
        let id = path.file_stem().unwrap().to_str().unwrap().to_string();
        let reply = verdicts(&[("behavior-change", "none")]);
        let passed = serve
            .ask(
                &json!({"id":"done", "op":"done", "session":"main-agent", "judgeReplies":{id:reply}})
                    .to_string(),
                Duration::from_secs(30),
            )
            .unwrap();
        assert_eq!(passed["ok"], true, "{passed}");
        assert!(!dir.join("judge-handback.json").exists());
        assert!(stub.requests().is_empty());
    }
}
