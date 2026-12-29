//! The start context vectors (contract §7.2, "The start context"): the agent's context of the
//! chat reaches the planner and the start judge, a go-ahead request without context is refused
//! to the agent, and secrets never reach the run file.

use crate::support;
use adlc_conformance::core::{HarnessJudge, Serve};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;

const FILE: &str = "planning/start-context.jsonl";
const SESSION: &str = "start-context";
const REPLY: Duration = Duration::from_secs(120);

fn repo(label: &str) -> adlc_conformance::fixture::Scratch {
    let repo = support::scratch_repo(label);
    std::fs::create_dir_all(repo.join(".adlc")).unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    )
    .unwrap();
    if label.contains("agreed-decision-stays-light") {
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/rows.rs"), "pub fn rows() {}\n").unwrap();
    }
    support::git(&repo, &["add", "."]);
    support::git(&repo, &["commit", "-m", "Synthetic base"]);
    repo
}

/// A GitHub-token-shaped value, built here so no committed file holds one.
fn secret() -> String {
    let body: String = ('a'..='z').chain('0'..='9').take(36).collect();
    ["ghp", &body].join("_")
}

fn texts(value: &Value, field: &str) -> Vec<String> {
    value[field]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item[field_key(field)].as_str().or(item.as_str()))
        .map(str::to_string)
        .collect()
}

fn field_key(field: &str) -> &'static str {
    if field == "questions" { "text" } else { "id" }
}

fn includes(text: &str, expect: &Value, field: &str, at: &str) {
    for part in expect[field].as_array().into_iter().flatten() {
        let part = part.as_str().unwrap();
        assert!(text.contains(part), "{at}: {field} {part:?} in {text}");
    }
}

fn check_packet(reply: &Value, expect: &Value, at: &str) {
    if let Some(questions) = expect.get("questions") {
        assert_eq!(
            json!(texts(reply, "questions")),
            *questions,
            "{at}: {reply}"
        );
    }
    match expect["dispatch"].as_str() {
        Some("planner") => assert_eq!(reply["dispatch"]["role"], "planner", "{at}: {reply}"),
        Some("none") => assert!(reply["dispatch"].is_null(), "{at}: {reply}"),
        _ => {}
    }
    let brief = reply["dispatch"]["brief"].as_str().unwrap_or("");
    includes(brief, expect, "briefIncludes", at);
}

#[test]
fn start_context_vectors() {
    long_chat_retries();
    long_chat_fallback_cases();
    pre_run_prompts();
    let cases = adlc_conformance::vectors::load(FILE).unwrap();
    assert!(!cases.is_empty());
    for case in &cases {
        adlc_conformance::schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let at = case.at();
        let expect = case.get("expect");
        let repo = repo(&format!(
            "start-context-{}",
            case.str("id").replace('.', "-")
        ));
        let secret = secret();
        let context = match case.value.get("contextBytes").and_then(Value::as_u64) {
            Some(bytes) => Some("x".repeat(bytes as usize)),
            None => case
                .value
                .get("context")
                .and_then(Value::as_str)
                .map(|text| text.replace("{secret}", &secret)),
        };
        let issue = case.value.get("namedIssue");
        if issue.is_some() && cfg!(windows) {
            eprintln!(
                "Skipping {at}: the stand-in gh is a shell script, so it runs only on Linux and macOS."
            );
            continue;
        }
        let tools = support::tool_dir("start-context-gh");
        let mut env = vec![("ADLC_NEXT_STEP_TABLE", "builtin".to_string())];
        if let Some(issue) = issue {
            env.push(("ADLC_NEXT_GH", stand_in_gh(&tools.path, issue)));
        }
        let handoff = case.value.get("route").and_then(Value::as_str) == Some("handoff");
        if handoff {
            // OpenChamber can open a fresh session without the owner.
            env.push(("OPENCHAMBER_RUNTIME", "1".to_string()));
        }
        if let Some(settings) = case.value.get("settings") {
            let file = tools.path.join("settings.json");
            std::fs::write(&file, settings.to_string()).unwrap();
            env.push(("ADLC_NEXT_SETTINGS", file.to_str().unwrap().to_string()));
        }
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let mut serve = Serve::start_with_env(Path::new(support::BIN), &repo, &env).unwrap();
        let mut judge = HarnessJudge::answering([json!({"verdicts":[
            {"signal":"behavior-change","verdict":"add","reason":"Synthetic change"},
            {"signal":"unclear-request","verdict":"none","reason":"The context holds the plan"}
        ]})]);
        let started = if case.value.get("route").and_then(Value::as_str) == Some("cli") {
            // Outside the working tree, so the clean-tree check at start does not see it.
            let file = repo.join(".git/context.txt");
            std::fs::write(&file, context.as_deref().unwrap_or("")).unwrap();
            let out = support::command()
                .args(["start", "--context-file"])
                .arg(&file)
                .arg(case.str("request"))
                .current_dir(&repo)
                .env("ADLC_NEXT_SESSION", SESSION)
                .env("ADLC_NEXT_STEP_TABLE", "builtin")
                .output()
                .unwrap();
            std::fs::remove_file(&file).unwrap();
            serde_json::from_slice(&out.stdout)
                .unwrap_or_else(|_| panic!("{at}: {}", String::from_utf8_lossy(&out.stderr)))
        } else if handoff {
            // In a long chat, the judge chooses a fresh session. The agent saves the request and
            // the context for it, and the fresh session starts from them with only the hand-off
            // id. The owner answers nothing.
            judge.push_decision_reply(Some(
                json!({"verdict":"fresh","reason":"A summary carries what the run needs."})
                    .to_string(),
            ));
            let refused = judge.ask(
                &mut serve,
                json!({"id":"long","op":"start","session":"long-chat",
                    "request":case.str("request"),"context":context,"contextTokens":200000}),
                REPLY,
            );
            assert_eq!(refused["refusal"]["code"], "long-chat", "{at}: {refused}");
            assert_eq!(judge.decision_packets(), 1, "{at}");
            assert!(refused["questions"].is_null(), "{at}: {refused}");
            let mut ask = |request: Value| serve.ask(&request.to_string(), REPLY).unwrap();
            let saved = ask(json!({"id":"fresh","op":"start","session":"long-chat",
                "request":case.str("request"),"context":context,"longChat":"fresh-session"}));
            let id = saved["freshSession"]["id"]
                .as_str()
                .unwrap_or_else(|| panic!("{at}: {saved}"));
            ask(json!({"id":"start","op":"start","session":SESSION,"handoff":id}))
        } else {
            let mut request =
                json!({"id":"start","op":"start","session":SESSION,"request":case.str("request")});
            if let Some(context) = &context {
                request["context"] = json!(context);
            }
            if let Some(kind) = case.value.get("requestKind") {
                request["requestKind"] = kind.clone();
            }
            if case.value.get("judge") == Some(&json!(true)) {
                judge.ask(&mut serve, request, REPLY)
            } else {
                serve.ask(&request.to_string(), REPLY).unwrap()
            }
        };
        if let Some(code) = expect.get("code") {
            assert_eq!(started["refusal"]["code"], *code, "{at}: {started}");
            assert!(!repo.join(".git/adlc-next/runs").exists(), "{at}");
            continue;
        }
        // A request that names no work asks what the run should change, before any run
        // exists. The owner's words become the request, or the stop option starts nothing.
        let mut request_text = case.str("request").to_owned();
        let started = if expect.get("asksGoal") == Some(&json!(true)) {
            let question = &started["questions"][0];
            let id = question["id"].as_str().unwrap_or_default();
            assert!(id.starts_with("start-goal-"), "{at}: {started}");
            assert_eq!(question["freeText"], true, "{at}: {started}");
            assert_eq!(question["options"], json!(["Stop, I'm not ready"]), "{at}");
            assert!(!repo.join(".git/adlc-next/runs").exists(), "{at}");
            let Some(words) = case.value.get("goalAnswer").and_then(Value::as_str) else {
                continue;
            };
            // Before the answer, `next` shows the same question again.
            let again = serve
                .ask(
                    &json!({"id":"again","op":"next","session":SESSION}).to_string(),
                    REPLY,
                )
                .unwrap();
            assert_eq!(again["questions"][0]["id"], id, "{at}: {again}");
            let answer = json!({"id":"goal","op":"answer","session":SESSION,
                "question":id,"text":words,"reply":words});
            let reply = if case.value.get("judge") == Some(&json!(true)) {
                judge.ask(&mut serve, answer, REPLY)
            } else {
                serve.ask(&answer.to_string(), REPLY).unwrap()
            };
            if expect.get("noRun") == Some(&json!(true)) {
                assert_eq!(reply["ok"], true, "{at}: {reply}");
                assert!(reply["run"].is_null(), "{at}: {reply}");
                assert!(!repo.join(".git/adlc-next/runs").exists(), "{at}");
                continue;
            }
            request_text = words.to_owned();
            reply
        } else {
            started
        };
        assert_eq!(started["ok"], true, "{at}: {started}");
        let run = started["run"].as_str().unwrap();
        let dir = repo.join(".git/adlc-next/runs").join(run);
        // The request stays the owner's words; the context lives in its own file.
        assert_eq!(
            std::fs::read_to_string(dir.join("request.txt")).unwrap(),
            request_text,
            "{at}"
        );
        // A `start` reply on the command line holds the packet; check it the same way.
        let packet = if started["dispatch"].is_null() && started["questions"].is_null() {
            serve
                .ask(
                    &json!({"id":"next","op":"next","session":SESSION}).to_string(),
                    REPLY,
                )
                .unwrap()
        } else {
            started.clone()
        };
        check_packet(&packet, expect, &at);
        let saved = std::fs::read_to_string(dir.join("context.md")).unwrap_or_default();
        assert_eq!(saved.is_empty(), context.is_none(), "{at}: {saved}");
        includes(&saved, expect, "contextIncludes", &at);
        if expect.get("contextExcludesSecret") == Some(&json!(true)) {
            assert!(!saved.contains(&secret), "{at}: {saved}");
            assert!(!started.to_string().contains(&secret), "{at}: {started}");
        }
        let signals: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("signals.json")).unwrap())
                .unwrap();
        let ids = texts(&signals, "signals");
        for id in expect["signalsExclude"].as_array().into_iter().flatten() {
            assert!(!ids.iter().any(|s| s == id), "{at}: {signals}");
        }
        if let Some(level) = expect.get("level") {
            assert_eq!(signals["size"], *level, "{at}: {signals}");
        }
        if expect.get("raiseNotice") == Some(&json!(false)) {
            assert!(!raises_level(&started), "{at}: {started}");
        }
        for part in expect["judgeIncludes"].as_array().into_iter().flatten() {
            let part = part.as_str().unwrap();
            assert!(
                judge.packets.iter().any(|packet| packet.contains(part)),
                "{at}: {:?}",
                judge.packets
            );
        }
        // The decisions that the context lists with the owner's answers are recorded answers,
        // with the start context as their source.
        let state: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("state.json")).unwrap())
                .unwrap();
        let recorded: Vec<&str> = state["answers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| a["by"] == "context")
            .filter_map(|a| a["question"].as_str())
            .collect();
        assert_eq!(
            json!(recorded),
            expect.get("contextAnswers").cloned().unwrap_or(json!([])),
            "{at}: {state}"
        );
        if expect.get("reachesApproval") == Some(&json!(true)) {
            reach_approval(
                &mut serve,
                &repo,
                (run, &dir),
                &state,
                expect,
                &at,
                "plan-approval",
            );
        } else if expect.get("reachesBuild") == Some(&json!(true)) {
            reach_approval(&mut serve, &repo, (run, &dir), &state, expect, &at, "build");
        }
        for part in expect["judgeExcludes"].as_array().into_iter().flatten() {
            let part = part.as_str().unwrap();
            assert!(!judge.packets.is_empty(), "{at}: the judge was not asked");
            assert!(
                !judge.packets.iter().any(|packet| packet.contains(part)),
                "{at}: {:?}",
                judge.packets
            );
        }
    }
}

/// Whether a packet carries a notice that the run level rose.
fn raises_level(reply: &Value) -> bool {
    reply["sizeNotices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .any(|notice| notice.contains("now needs more checks"))
}

fn packet_id(reply: &Value) -> &str {
    assert_eq!(reply["refusal"]["code"], "judge-dispatch", "{reply}");
    let brief = reply["refusal"]["dispatch"]["brief"].as_str().unwrap();
    let path = brief
        .split_once("Read the file ")
        .unwrap()
        .1
        .split_once(" and follow it.")
        .unwrap()
        .0;
    Path::new(path).file_stem().unwrap().to_str().unwrap()
}

fn open_chamber_serve(repo: &Path) -> Serve {
    Serve::start_with_env(
        Path::new(support::BIN),
        repo,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("OPENCHAMBER_RUNTIME", "1"),
        ],
    )
    .unwrap()
}

fn long_chat_retries() {
    let repo = repo("long-chat-growing-context");
    let mut serve = open_chamber_serve(&repo);
    let mut start = json!({"id":"start","op":"start","session":"long-chat-retry",
        "request":"Add a note","contextTokens":200000,"capabilities":{"judgeDispatch":true}});
    let first = serve.ask(&start.to_string(), REPLY).unwrap();
    let id = packet_id(&first).to_string();
    start["contextTokens"] = json!(201000);
    start["judgeReplies"] =
        json!({id: json!({"verdict":"fresh","reason":"A summary is enough."}).to_string()});
    let retry = serve.ask(&start.to_string(), REPLY).unwrap();
    assert_eq!(retry["refusal"]["code"], "long-chat", "{retry}");
}

fn models_repo(label: &str) -> adlc_conformance::fixture::Scratch {
    let repo = repo(label);
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"models":{"strengths":{"cheap":"synthetic/cheap","mid":"synthetic/mid","frontier":"synthetic/frontier"},"roles":{"judge":"synthetic/judge"}},"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    )
    .unwrap();
    support::git(&repo, &["add", "."]);
    support::git(&repo, &["commit", "-m", "Synthetic models"]);
    repo
}

fn long_chat_fallback_cases() {
    for (label, first_reply, cheap_reply, fallback) in [
        (
            "long-chat-cheap-ok",
            "not a verdict",
            json!({"verdict":"here","reason":"The chat has the design."}).to_string(),
            true,
        ),
        (
            "long-chat-cheap-fails",
            "",
            "still not a verdict".to_string(),
            false,
        ),
    ] {
        let repo = models_repo(label);
        let mut serve = open_chamber_serve(&repo);
        let capabilities = json!({"judgeDispatch":true,"modelPerDispatch":true});
        let harness =
            json!({"modelNaming":"gateway","agents":["general"],"defaultAgent":"general"});
        let mut start = json!({"id":"start","op":"start","session":label,
            "request":"Add a note","contextTokens":200000,
            "capabilities":capabilities,"harness":harness});
        let first = serve.ask(&start.to_string(), REPLY).unwrap();
        assert_eq!(
            first["refusal"]["dispatch"]["model"], "synthetic/judge",
            "{first}"
        );
        let primary = packet_id(&first).to_string();
        start["judgeReplies"][primary.as_str()] = json!(first_reply);
        start["contextTokens"] = json!(201500);
        let fallback_dispatch = serve.ask(&start.to_string(), REPLY).unwrap();
        assert_eq!(
            fallback_dispatch["refusal"]["dispatch"]["model"], "synthetic/cheap",
            "{fallback_dispatch}"
        );
        let cheap = packet_id(&fallback_dispatch).to_string();
        assert_ne!(primary, cheap, "{fallback_dispatch}");
        start["judgeReplies"][cheap.as_str()] = json!(cheap_reply);
        start["contextTokens"] = json!(202000);
        let mut done = serve.ask(&start.to_string(), REPLY).unwrap();
        for _ in 0..8 {
            if done["refusal"]["code"] != "judge-dispatch" {
                break;
            }
            let id = packet_id(&done).to_string();
            start["judgeReplies"][id.as_str()] = json!("");
            done = serve.ask(&start.to_string(), REPLY).unwrap();
        }
        assert_eq!(done["ok"], true, "{done}");
        let run = done["run"].as_str().unwrap();
        let log =
            std::fs::read_to_string(repo.join(format!(".git/adlc-next/runs/{run}/log.jsonl")))
                .unwrap();
        let event = log
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|event| event["event"] == "long-chat")
            .unwrap_or_else(|| panic!("{label}: no long-chat event in {log}"));
        assert_eq!(event["fallback"], fallback, "{label}: {event}");
    }
}

/// The three pre-run questions offer the owner-question form with `questionIds` when the
/// start request reported `questions` and away answers are off, and still take chat answers
/// without it.
fn pre_run_prompts() {
    // The question of what a new run should change.
    let goal_repo = repo("pre-run-goal");
    let off = goal_repo.join(".git/pre-run-off.json");
    std::fs::write(&off, "{}\n").unwrap();
    let mut serve = Serve::start_with_env(
        Path::new(support::BIN),
        &goal_repo,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_NEXT_SETTINGS", off.to_str().unwrap()),
        ],
    )
    .unwrap();
    let started = serve
        .ask(
            &json!({"id":"start","op":"start","session":"pre-run-goal","request":"New run",
                "capabilities":{"questions":true}})
            .to_string(),
            REPLY,
        )
        .unwrap();
    assert_eq!(started["ok"], true, "{started}");
    let id = started["questions"][0]["id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(id.starts_with("start-goal-"), "{started}");
    let goal_prompt = json!({
        "tool": "question",
        "args": {"questions": [{
            "question": started["questions"][0]["text"],
            "header": "Owner question",
            "options": [{"label": "Stop, I'm not ready", "description": "Option 1"}],
            "multiple": false,
        }]},
        "questionIds": [id],
    });
    assert_eq!(started["questionPrompt"], goal_prompt, "{started}");
    assert!(
        started["text"]
            .as_str()
            .unwrap()
            .contains("questionPrompt.args exactly"),
        "{started}"
    );
    // `next` shows the same question and the same prompt again.
    let again = serve
        .ask(
            &json!({"id":"next","op":"next","session":"pre-run-goal"}).to_string(),
            REPLY,
        )
        .unwrap();
    assert_eq!(again["questionPrompt"], goal_prompt, "{again}");
    // The owner's pick answers that same question and starts nothing.
    let stopped = serve
        .ask(
            &json!({"id":"stop","op":"answer","session":"pre-run-goal","question":id,
                "text":"Stop, I'm not ready","reply":"Stop, I'm not ready"})
            .to_string(),
            REPLY,
        )
        .unwrap();
    assert_eq!(stopped["ok"], true, "{stopped}");
    assert!(stopped["run"].is_null(), "{stopped}");

    // With away answers on, no prompt shows and the goal answer still starts the run.
    let away_repo = repo("pre-run-goal-away");
    let away = away_repo.join(".git/pre-run-away.json");
    std::fs::write(&away, r#"{"owner":{"away":"5m"}}"#).unwrap();
    let mut serve = Serve::start_with_env(
        Path::new(support::BIN),
        &away_repo,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_NEXT_SETTINGS", away.to_str().unwrap()),
        ],
    )
    .unwrap();
    let started = serve
        .ask(
            &json!({"id":"start","op":"start","session":"pre-run-goal-away","request":"New run",
                "capabilities":{"questions":true}})
            .to_string(),
            REPLY,
        )
        .unwrap();
    assert_eq!(started["ok"], true, "{started}");
    assert!(started.get("questionPrompt").is_none(), "{started}");
    assert!(
        started["text"]
            .as_str()
            .unwrap()
            .contains("Ask the owner this one question word for word"),
        "{started}"
    );
    let id = started["questions"][0]["id"].as_str().unwrap();
    let answered = serve
        .ask(
            &json!({"id":"goal","op":"answer","session":"pre-run-goal-away","question":id,
                "text":"Update docs","reply":"Update docs"})
            .to_string(),
            REPLY,
        )
        .unwrap();
    assert_eq!(answered["ok"], true, "{answered}");
    assert!(answered["run"].is_string(), "{answered}");

    // The question of where a request runs.
    let work_repo = repo("pre-run-worktree");
    let discovered = adlc::git::discover(&work_repo.path).unwrap();
    let reply = adlc::worktree::choice::ask_with_prompt(
        &discovered,
        "pre-run-worktree",
        adlc::worktree::Choice::HereOrNew,
        "Add a note",
        true,
    )
    .unwrap();
    let id = reply["questions"][0]["id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(id.starts_with("worktree-choice-"), "{reply}");
    let work_prompt = json!({
        "tool": "question",
        "args": {"questions": [{
            "question": "Run this request here, or as new work in its own worktree?",
            "header": "Owner question",
            "options": [
                {"label": "Here", "description": "Option 1"},
                {"label": "New work", "description": "Option 2"},
            ],
            "multiple": false,
        }]},
        "questionIds": [id],
    });
    assert_eq!(reply["questionPrompt"], work_prompt, "{reply}");
    assert!(
        reply["text"]
            .as_str()
            .unwrap()
            .contains("questionPrompt.args exactly"),
        "{reply}"
    );
    let again = adlc::worktree::choice::peek(&discovered, "pre-run-worktree").expect("peek");
    assert_eq!(again, reply, "{again}");
    let answer = |id: &str| {
        json!({"op":"answer","question":id,"text":"Here"})
            .as_object()
            .unwrap()
            .clone()
    };
    let (choice, request) =
        adlc::worktree::choice::take(&discovered, "pre-run-worktree", &answer(&id)).unwrap();
    assert_eq!(choice, adlc::worktree::choice::Answer::Here);
    assert_eq!(request, "Add a note");
    // Without the `questions` capability the reply has no prompt, and chat still answers.
    let reply = adlc::worktree::choice::ask_with_prompt(
        &discovered,
        "pre-run-worktree",
        adlc::worktree::Choice::HereOrNew,
        "Add a note",
        false,
    )
    .unwrap();
    assert!(reply.get("questionPrompt").is_none(), "{reply}");
    assert!(
        !reply["text"].as_str().unwrap().contains("questionPrompt"),
        "{reply}"
    );
    let id = reply["questions"][0]["id"].as_str().unwrap();
    let again = adlc::worktree::choice::peek(&discovered, "pre-run-worktree").expect("peek");
    assert!(again.get("questionPrompt").is_none(), "{again}");
    assert_eq!(again["questions"][0]["id"], json!(id), "{again}");
    let (choice, _) =
        adlc::worktree::choice::take(&discovered, "pre-run-worktree", &answer(id)).unwrap();
    assert_eq!(choice, adlc::worktree::choice::Answer::Here);

    // A `start` reply carries the prompt when its request reported `questions`, including a
    // pull request question that the start itself asks.
    let start_repo = repo("pre-run-worktree-start");
    let off = start_repo.join(".git/pre-run-off.json");
    std::fs::write(&off, "{}\n").unwrap();
    let mut serve = Serve::start_with_env(
        Path::new(support::BIN),
        &start_repo,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_NEXT_SETTINGS", off.to_str().unwrap()),
            ("GH_TOKEN", ""),
            ("GITHUB_TOKEN", ""),
            ("GIT_TERMINAL_PROMPT", "0"),
        ],
    )
    .unwrap();
    let started = serve
        .ask(
            &json!({"id":"start","op":"start","session":"pre-run-worktree-start",
                "request":"https://github.com/example/widgets/pull/7",
                "capabilities":{"questions":true}})
            .to_string(),
            REPLY,
        )
        .unwrap();
    assert_eq!(started["ok"], true, "{started}");
    let id = started["questions"][0]["id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(id.starts_with("worktree-choice-"), "{started}");
    assert_eq!(
        started["questionPrompt"],
        json!({
            "tool": "question",
            "args": {"questions": [{
                "question": started["questions"][0]["text"],
                "header": "Owner question",
                "options": [
                    {"label": "Retry PR", "description": "Option 1"},
                    {"label": "New work", "description": "Option 2"},
                ],
                "multiple": false,
            }]},
            "questionIds": [id],
        }),
        "{started}"
    );
    assert!(
        started["text"]
            .as_str()
            .unwrap()
            .contains("questionPrompt.args exactly"),
        "{started}"
    );
    // `next` shows the worktree question again with the same form.
    let again = serve
        .ask(
            &json!({"id":"next","op":"next","session":"pre-run-worktree-start"}).to_string(),
            REPLY,
        )
        .unwrap();
    assert_eq!(
        again["questionPrompt"], started["questionPrompt"],
        "{again}"
    );
    assert_eq!(again["questions"], started["questions"], "{again}");
    assert_eq!(again["text"], started["text"], "{again}");
    assert_eq!(again["waitingFor"], "owner", "{again}");

    // The question about commits that no run has checked yet.
    let retro = support::scratch_repo("pre-run-retro");
    std::fs::create_dir_all(retro.join(".adlc")).unwrap();
    std::fs::write(
        retro.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    )
    .unwrap();
    support::git(&retro, &["add", "."]);
    support::git(&retro, &["commit", "-m", "Base"]);
    let base = support::git(&retro, &["rev-parse", "HEAD"]);
    support::git(&retro, &["update-ref", "refs/remotes/origin/main", &base]);
    support::git(
        &retro,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    support::git(&retro, &["checkout", "-b", "topic"]);
    std::fs::write(retro.join("invoices.txt"), "Synthetic invoice export\n").unwrap();
    support::git(&retro, &["add", "invoices.txt"]);
    support::git(&retro, &["commit", "-m", "Add invoice export"]);
    let personal = retro.join(".git/personal");
    std::fs::create_dir_all(&personal).unwrap();
    let settings = personal.join("settings.json");
    std::fs::write(&settings, "{}\n").unwrap();
    let git_config = personal.join("gitconfig");
    std::fs::write(&git_config, "").unwrap();
    let mut serve = Serve::start_with_env(
        Path::new(support::BIN),
        &retro,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
            ("HOME", personal.to_str().unwrap()),
            ("USERPROFILE", personal.to_str().unwrap()),
            ("XDG_CONFIG_HOME", personal.to_str().unwrap()),
            ("GIT_CONFIG_GLOBAL", git_config.to_str().unwrap()),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GH_TOKEN", ""),
            ("GITHUB_TOKEN", ""),
        ],
    )
    .unwrap();
    let started = serve
        .ask(
            &json!({"id":"start","op":"start","session":"pre-run-retro","request":"Add a payment retry",
                "capabilities":{"questions":true}})
                .to_string(),
            REPLY,
        )
        .unwrap();
    assert_eq!(started["ok"], true, "{started}");
    assert!(started["run"].is_null(), "{started}");
    let id = started["questions"][0]["id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(id.starts_with("retroactive-choice-"), "{started}");
    let retro_prompt = json!({
        "tool": "question",
        "args": {"questions": [{
            "question": started["questions"][0]["text"],
            "header": "Owner question",
            "options": [
                {"label": "These commits", "description": "Option 1"},
                {"label": "New work", "description": "Option 2"},
            ],
            "multiple": false,
        }]},
        "questionIds": [id],
    });
    assert_eq!(started["questionPrompt"], retro_prompt, "{started}");
    assert!(
        started["instruction"]
            .as_str()
            .unwrap()
            .contains("questionPrompt.args exactly"),
        "{started}"
    );
    let again = serve
        .ask(
            &json!({"id":"next","op":"next","session":"pre-run-retro"}).to_string(),
            REPLY,
        )
        .unwrap();
    assert_eq!(again["questionPrompt"], retro_prompt, "{again}");
    let chosen = serve
        .ask(
            &json!({"id":"answer","op":"answer","session":"pre-run-retro","question":id,
                "text":"These commits","reply":"These commits"})
            .to_string(),
            REPLY,
        )
        .unwrap();
    assert_eq!(chosen["ok"], true, "{chosen}");
    assert!(chosen["run"].is_string(), "{chosen}");
}

/// Writes valid plan files, with a `### Links` line for each listed source, and calls `done`
/// until `target`. The ticket holds the `plannerLinks` decisions of `expect`, with the
/// answers of run `state`. No step may refuse, and the ticket keeps each `contextAnswers` id with
/// `by: context` and each planner link.
fn reach_approval(
    serve: &mut Serve,
    repo: &Path,
    (run, dir): (&str, &Path),
    state: &Value,
    expect: &Value,
    at: &str,
    target: &str,
) {
    support::planning::write_plan(repo, run);
    let links: Vec<String> = std::fs::read_to_string(dir.join("links.txt"))
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|link| format!("- `{link}`: read"))
        .collect();
    let change = repo
        .join(".adlc/changes")
        .join(support::planning::folder(repo, run));
    let planner_links = expect["plannerLinks"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let light = expect.get("level").and_then(Value::as_str) == Some("light");
    if !planner_links.is_empty() || light {
        let path = change.join("ticket.json");
        let mut ticket: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        if light {
            ticket["scope"] = json!(["src/rows.rs"]);
        }
        for (id, link) in &planner_links {
            let answer = state["answers"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["question"] == *id && a["by"] == "context")
                .unwrap_or_else(|| panic!("{at}: no context answer {id}"));
            let mut decision = json!({
                "id": id,
                "question": state["planning_questions"][id]["text"],
                "answer": answer["text"],
                "by": "context",
            });
            decision
                .as_object_mut()
                .unwrap()
                .extend(link.as_object().unwrap().clone());
            ticket["decisions"].as_array_mut().unwrap().push(decision);
        }
        std::fs::write(&path, ticket.to_string()).unwrap();
    }
    if !links.is_empty() {
        let spec = support::planning::SPEC.replacen(
            "## Appendix\n",
            &format!("## Appendix\n\n### Links\n{}\n", links.join("\n")),
            1,
        );
        std::fs::write(change.join("spec.md"), spec).unwrap();
    }
    let mut done = || {
        serve
            .ask(
                &json!({"id":"done","op":"done","session":SESSION}).to_string(),
                REPLY,
            )
            .unwrap()
    };
    let mut reply = done();
    for _ in 0..3 {
        if reply["step"] == target {
            break;
        }
        assert!(reply["refusal"].is_null(), "{at}: {reply}");
        reply = done();
    }
    assert_eq!(reply["step"], target, "{at}: {reply}");
    if target == "plan-approval" {
        assert_eq!(reply["waitingFor"], "owner", "{at}: {reply}");
    }
    let signals: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("signals.json")).unwrap()).unwrap();
    if let Some(level) = expect.get("level") {
        assert_eq!(signals["size"], *level, "{at}: {signals}");
    }
    if expect.get("raiseNotice") == Some(&json!(false)) {
        assert!(!raises_level(&reply), "{at}: {reply}");
    }
    let ticket: Value =
        serde_json::from_str(&std::fs::read_to_string(change.join("ticket.json")).unwrap())
            .unwrap();
    for id in expect["contextAnswers"].as_array().into_iter().flatten() {
        let decision = ticket["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["id"] == *id)
            .unwrap_or_else(|| panic!("{at}: {id} in {ticket}"));
        assert_eq!(decision["by"], "context", "{at}: {decision}");
        let id = id.as_str().unwrap();
        for (key, value) in planner_links
            .get(id)
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            assert_eq!(decision[key], *value, "{at}: {decision}");
        }
    }
}

/// A stand-in `gh` that answers the issue read with the vector's `namedIssue` and no comments. A
/// `bodyBytes` body ends with a line past the cut.
/// Returns its path, for `ADLC_NEXT_GH`.
fn stand_in_gh(dir: &Path, issue: &Value) -> String {
    let body = match issue.get("bodyBytes").and_then(Value::as_u64) {
        Some(bytes) => format!(
            "{}\nThe synthetic issue ends here.",
            "y".repeat(bytes as usize)
        ),
        None => issue["body"].as_str().unwrap().to_string(),
    };
    let reply = dir.join("issue.json");
    std::fs::write(
        &reply,
        json!({
            "number":17, "title":"A synthetic issue", "body":body,
            "html_url":"https://github.com/example/widgets/issues/17",
            "user":{"login":"fixture-author"}, "author_association":issue["association"],
        })
        .to_string(),
    )
    .unwrap();
    let comments = dir.join("comments.json");
    std::fs::write(&comments, "[]").unwrap();
    let gh = dir.join("gh");
    support::write_executable(
        &gh,
        &format!(
            "#!/bin/sh\ncase \"$2\" in\n*/comments*) exec /bin/cat '{}' ;;\n*) exec /bin/cat '{}' ;;\nesac\n",
            comments.display(),
            reply.display()
        ),
        0o700,
    );
    gh.to_str().unwrap().to_string()
}
