//! Conformance vectors for owner confirmations, lead-chat stops, marked questions and
//! `start` `run` validation (`conformance/vectors/run-state/confirmations.jsonl`).
use super::*;
use crate::{engine::Engine, steps, testutil};

const FILE: &str = "run-state/confirmations.jsonl";

fn report_root(engine: &Engine, session: &str) {
    let reply = engine.handle(&json!({
        "op": "tool-before",
        "session": session,
        "tool": "read",
        "args": {"filePath": "README.md"},
        "parentSession": null
    }));
    assert_eq!(reply["ok"], true, "{reply}");
}

fn link_child(engine: &Engine, child: &str, leader: &str) {
    let reply = engine.handle(&json!({
        "op": "tool-before",
        "session": child,
        "tool": "read",
        "args": {"filePath": "README.md"},
        "parentSession": null,
        "leaderSession": leader
    }));
    assert_eq!(reply["ok"], true, "{reply}");
}

fn has_stop_route(reply: &Value) -> bool {
    reply["ask"]["options"].as_array().is_some_and(|options| {
        options.iter().any(|option| {
            option["label"] == "Stop run"
                || option["call"]["kind"] == "stop"
                || option["leaderCall"]["params"]["kind"] == "stop"
        })
    })
}

fn check_next_step(case: &adlc_conformance::vectors::Case) {
    let top = testutil::temp_repo(&format!("vec-{}", case.id().replace('.', "-")));
    let _settings = crate::settings::test_settings(&top.join("personal-settings.json"));
    let engine = Engine::new(top.to_path_buf(), steps::stubs());
    let caps = case.get("capabilities");
    let started = engine.handle(&json!({
        "op": "start",
        "session": "s-1",
        "request": "Fix the parser",
        "capabilities": caps
    }));
    let run = started["run"].as_str().unwrap().to_owned();
    let repo = crate::git::discover(&top).unwrap();
    let mut st = state::load(&repo.common_dir, &run).unwrap();
    st.waiting_for = state::WaitingFor::Owner;
    st.questions = vec![state::Question {
        id: "D1".into(),
        text: "Which format?".into(),
        options: vec!["CSV".into(), "TSV".into()],
        effects: vec!["Portable.".into(), "Keeps commas.".into()],
        recommended: Some("CSV".into()),
        reason: Some("Works in any spreadsheet.".into()),
        asked_by_agent: true,
        ..Default::default()
    }];
    state::save_atomic(&state::run_dir(&repo.common_dir, &run), &st).unwrap();
    let packet = engine.handle(&json!({"op": "next", "session": "s-1"}));
    assert_eq!(
        packet["nextStep"],
        case.get("expect")["nextStep"],
        "{}: {packet}",
        case.at()
    );
}

fn check_done_marked(case: &adlc_conformance::vectors::Case) {
    let top = testutil::temp_repo(&format!("vec-{}", case.id().replace('.', "-")));
    let _settings = crate::settings::test_settings(&top.join("personal-settings.json"));
    let engine = Engine::new(top.to_path_buf(), steps::stubs());
    let caps = case.get("capabilities");
    let started = engine.handle(&json!({
        "op": "start",
        "session": "main",
        "request": "Fix the parser",
        "capabilities": caps
    }));
    let run = started["run"].as_str().unwrap().to_owned();
    let repo = crate::git::discover(&top).unwrap();
    let mut st = state::load(&repo.common_dir, &run).unwrap();
    st.waiting_for = state::WaitingFor::Owner;
    st.questions = vec![state::Question {
        id: "D1".into(),
        text: "Which format?".into(),
        options: vec!["CSV".into(), "TSV".into()],
        recommended: Some("CSV".into()),
        asked_by_agent: true,
        ..Default::default()
    }];
    let caller = if case.get("holder") == "subagent" {
        st.planner = Some("planner".into());
        st.session = "planner".into();
        "planner"
    } else {
        "main"
    };
    state::save_atomic(&state::run_dir(&repo.common_dir, &run), &st).unwrap();
    let reply = engine.handle(&json!({"op": "done", "session": caller}));
    let expect = case.get("expect");
    assert_eq!(
        reply["refusal"]["code"],
        expect["code"],
        "{}: {reply}",
        case.at()
    );
    let next = reply["refusal"]["next"].as_str().unwrap_or_default();
    for needle in expect["nextIncludes"].as_array().unwrap() {
        let needle = needle.as_str().unwrap();
        assert!(
            next.contains(needle),
            "{}: missing {needle:?} in {next}",
            case.at()
        );
    }
    for needle in expect["nextExcludes"].as_array().unwrap() {
        let needle = needle.as_str().unwrap();
        assert!(
            !next.contains(needle),
            "{}: unexpected {needle:?} in {next}",
            case.at()
        );
    }
}

fn check_start_run(case: &adlc_conformance::vectors::Case) {
    let top = testutil::temp_repo(&format!("vec-{}", case.id().replace('.', "-")));
    let _settings = crate::settings::test_settings(&top.join("personal-settings.json"));
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    std::fs::write(
        top.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    )
    .unwrap();
    testutil::git(&top, &["add", ".adlc/config.json"]).unwrap();
    testutil::git(&top, &["commit", "-q", "-m", "config"]).unwrap();
    let engine = Engine::new(top.to_path_buf(), steps::builtin());
    let mode = case.get("run").as_str().unwrap();
    let reply = match mode {
        "session-id" => {
            std::fs::write(top.join("dirty.txt"), "uncommitted\n").unwrap();
            engine.handle(&json!({
                "op": "start",
                "session": "s-1",
                "run": "ses_abc123",
                "request": "Fix the parser"
            }))
        }
        "missing" => {
            std::fs::write(top.join("dirty.txt"), "uncommitted\n").unwrap();
            engine.handle(&json!({
                "op": "start",
                "session": "s-1",
                "run": "T-00000000000000000000000099",
                "request": "Fix the parser"
            }))
        }
        "none" => {
            std::fs::write(top.join("dirty.txt"), "uncommitted\n").unwrap();
            engine.handle(&json!({
                "op": "start",
                "session": "s-1",
                "request": "Fix the parser"
            }))
        }
        "existing" => {
            let started = engine.handle(&json!({
                "op": "start",
                "session": "s-1",
                "request": "Fix the parser"
            }));
            let run = started["run"].as_str().unwrap().to_owned();
            engine.handle(&json!({
                "op": "start",
                "session": "s-1",
                "run": run,
                "request": "Fix the parser"
            }))
        }
        "existing-other-branch" => {
            let started = engine.handle(&json!({
                "op": "start",
                "session": "s-1",
                "request": "Fix the parser"
            }));
            let run = started["run"].as_str().unwrap().to_owned();
            testutil::git(&top, &["checkout", "-q", "-b", "other"]).unwrap();
            std::fs::write(top.join("dirty.txt"), "uncommitted\n").unwrap();
            engine.handle(&json!({
                "op": "start",
                "session": "s-2",
                "run": run,
                "request": "Another change"
            }))
        }
        "existing-refusal" => {
            let started = engine.handle(&json!({
                "op": "start",
                "session": "s-1",
                "request": "Fix the parser"
            }));
            let run = started["run"].as_str().unwrap().to_owned();
            let repo = crate::git::discover(&top).unwrap();
            let dir = state::run_dir(&repo.common_dir, &run);
            std::fs::write(
                dir.join(crate::base_move::JOURNAL),
                r#"{"schema":"adlc.move/1"}"#,
            )
            .unwrap();
            engine.handle(&json!({
                "op": "next",
                "session": "s-1",
                "run": run
            }))
        }
        other => panic!("unexpected start-run mode: {other}"),
    };
    let expect = case.get("expect");
    assert_eq!(
        reply["refusal"]["code"],
        expect["code"],
        "{}: {reply}",
        case.at()
    );
    assert_eq!(
        has_stop_route(&reply),
        expect["stopRoute"] == true,
        "{}: {reply}",
        case.at()
    );
}

fn check_short_prompt(case: &adlc_conformance::vectors::Case) {
    let kind = case.get("kind").as_str().unwrap();
    let top = testutil::temp_repo(&format!("vec-{}", case.id().replace('.', "-")));
    let _settings = crate::settings::test_settings(&top.join("personal-settings.json"));
    let needs_origin = matches!(kind, "leader-answers" | "remove-stopped-run");
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    std::fs::write(
        top.join(".adlc/config.json"),
        if kind == "leader-answers" {
            r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"},"humanGates":{"leaderAnswers":"allowed"}}"#
        } else {
            r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#
        },
    )
    .unwrap();
    testutil::git(&top, &["add", ".adlc/config.json"]).unwrap();
    testutil::git(&top, &["commit", "-q", "-m", "init"]).unwrap();
    let _origin = if needs_origin {
        let origin = testutil::Scratch::under(top.parent().unwrap(), "origin");
        testutil::git(&origin, &["init", "--bare", "-q"]).unwrap();
        let branch = crate::git::discover(&top).unwrap().branch.unwrap();
        testutil::git(&top, &["remote", "add", "origin", origin.to_str().unwrap()]).unwrap();
        testutil::git(&top, &["push", "-q", "-u", "origin", &branch]).unwrap();
        testutil::git(
            &top,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                &format!("refs/remotes/origin/{branch}"),
            ],
        )
        .unwrap();
        testutil::git(&top, &["checkout", "-q", "-b", "fix-parser"]).unwrap();
        Some(origin)
    } else {
        None
    };

    let engine = Engine::new(top.to_path_buf(), steps::builtin());
    report_root(&engine, "leader");
    report_root(&engine, "owner");
    if kind == "leader-answers" {
        link_child(&engine, "owner", "leader");
    }

    let huge_request = format!(
        "## Problem\n\nFix the parser for #242\n\n{}",
        "Long pasted issue body with **bold** and `code`.\n".repeat(120)
    );
    assert!(huge_request.len() > 5000);
    let started = engine.handle(&json!({
        "op": "start",
        "session": "owner",
        "request": huge_request
    }));
    let run = started["run"].as_str().unwrap().to_owned();
    let repo = crate::git::discover(&top).unwrap();
    let long_reason = "This reason is intentionally far longer than one short line so it should be omitted from the short owner confirmation prompt altogether.".repeat(2);

    let prompt = match kind {
        "stop" => testutil::serve_once(
            &engine,
            &json!({"op":"confirm","session":"owner","kind":"stop","params":{"run":run},"reason":"Stop to switch tasks"}),
        ),
        "resume-run" => {
            let refused =
                engine.handle(&json!({"op":"start","session":"other","request":"Unrelated work"}));
            assert_eq!(refused["refusal"]["code"], "run-open", "{refused}");
            testutil::serve_once(
                &engine,
                &json!({"op":"confirm","session":"other","kind":"resume-run","params":{"run":run},"reason":"Continue here"}),
            )
        }
        "resume" => {
            let stop_prompt = testutil::serve_once(
                &engine,
                &json!({"op":"confirm","session":"owner","kind":"stop","params":{"run":run},"reason":"Pause"}),
            );
            let stopped = chat(
                &repo,
                &json!({"session":"owner","tool":"openchamber_render","input":stop_prompt["confirmPage"],"data":{"button":STOP},"nonces":[stop_prompt["forward"]]}),
            );
            assert_eq!(stopped["status"], "stopped", "{stopped}");
            testutil::serve_once(
                &engine,
                &json!({"op":"confirm","session":"owner","kind":"resume","params":{"run":run},"reason":"Continue"}),
            )
        }
        "setting" => testutil::serve_once(
            &engine,
            &json!({"op":"confirm","session":"owner","kind":"setting","params":{"key":"questions.level","value":"close-calls"},"reason":"Fewer questions"}),
        ),
        "archive" => {
            let mut st = state::load(&repo.common_dir, &run).unwrap();
            st.status = RunStatus::Stopped;
            state::save_atomic(&state::run_dir(&repo.common_dir, &run), &st).unwrap();
            testutil::serve_once(
                &engine,
                &json!({"op":"confirm","session":"owner","kind":"archive","params":{"run":run},"reason":"Clean up"}),
            )
        }
        "remote-run-stop" => testutil::serve_once(
            &engine,
            &json!({"op":"confirm","session":"leader","kind":"remote-run","params":{"run":run,"action":"stop"},"reason":long_reason}),
        ),
        "remote-run-retry" => {
            let mut st = state::load(&repo.common_dir, &run).unwrap();
            st.waiting_for = state::WaitingFor::Owner;
            st.questions = vec![state::Question {
                id: "handover-plan".into(),
                text: "Step failed.".into(),
                options: vec!["retry".into(), "stop".into()],
                ..Default::default()
            }];
            state::save_atomic(&state::run_dir(&repo.common_dir, &run), &st).unwrap();
            testutil::serve_once(
                &engine,
                &json!({"op":"confirm","session":"leader","kind":"remote-run","params":{"run":run,"action":"retry"},"reason":"Try again"}),
            )
        }
        "remote-run-answer" => {
            let mut st = state::load(&repo.common_dir, &run).unwrap();
            st.waiting_for = state::WaitingFor::Owner;
            st.questions = vec![state::Question {
                id: "D1".into(),
                text: "Which format?\nChoose one.".into(),
                options: vec!["CSV".into(), "TSV".into()],
                ..Default::default()
            }];
            state::save_atomic(&state::run_dir(&repo.common_dir, &run), &st).unwrap();
            testutil::serve_once(
                &engine,
                &json!({"op":"confirm","session":"leader","kind":"remote-run","params":{"run":run,"action":"answer","question":"D1","answer":"CSV"},"reason":"Pick CSV"}),
            )
        }
        "leader-answers" => testutil::serve_once(
            &engine,
            &json!({"op":"confirm","session":"leader","kind":"leader-answers","params":{"run":run,"value":"all","hours":4},"reason":"Let leader answer"}),
        ),
        "remove-stopped-run" => {
            let folder = format!(".adlc/changes/{}", state::folder_of(&repo.common_dir, &run));
            std::fs::create_dir_all(top.join(&folder)).unwrap();
            std::fs::write(top.join(&folder).join("ticket.json"), r#"{"id":"x"}"#).unwrap();
            testutil::git(&top, &["add", &folder]).unwrap();
            testutil::git(&top, &["commit", "-q", "-m", "add run folder"]).unwrap();
            let mut st = state::load(&repo.common_dir, &run).unwrap();
            st.status = RunStatus::Stopped;
            state::save_atomic(&state::run_dir(&repo.common_dir, &run), &st).unwrap();
            testutil::serve_once(
                &engine,
                &json!({"op":"confirm","session":"owner","kind":"remove-stopped-run","params":{"run":run},"reason":"Start fresh"}),
            )
        }
        other => panic!("unexpected short-prompt kind: {other}"),
    };

    assert_eq!(prompt["ok"], true, "{}: {prompt}", case.at());
    assert!(
        prompt["ask"]["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("C-")),
        "{}: missing confirmation id in ask: {prompt}",
        case.at()
    );
    let form_q = prompt["confirmPrompt"]["args"]["questions"][0]["question"]
        .as_str()
        .unwrap();
    let html = prompt["confirmPage"]["parameters"]["html"]
        .as_str()
        .unwrap();
    let detail = form_q.split_once("\n\n").map_or(form_q, |(_, rest)| rest);
    let body_lines: Vec<&str> = detail.lines().filter(|l| !l.trim().is_empty()).collect();
    let expect = case.get("expect");
    let max_lines = expect["maxLines"].as_u64().unwrap() as usize;
    assert!(
        body_lines.len() <= max_lines,
        "{}: {} lines > {max_lines}:\n{detail}",
        case.at(),
        body_lines.len()
    );
    // Page and question form show the exact same short text.
    for line in &body_lines {
        assert!(
            html.contains(&html_escape(line)),
            "{}: page missing form line {line:?}\n{html}",
            case.at()
        );
    }
    // A 5,000+ character request never grows the confirmation text.
    assert!(
        detail.len() < 400,
        "{}: prompt grew to {} bytes:\n{detail}",
        case.at(),
        detail.len()
    );
    if expect["forbidPath"] == true {
        let top_str = top.to_string_lossy();
        let common_str = repo.common_dir.to_string_lossy();
        assert!(
            !detail.contains(top_str.as_ref())
                && !detail.contains(common_str.as_ref())
                && !detail.contains("Worktree:")
                && !html.contains(top_str.as_ref()),
            "{}: path leaked into owner text:\n{detail}",
            case.at()
        );
    }
    if expect["forbidRunId"] == true {
        assert!(
            !detail.contains(&run) && !html.contains(&run),
            "{}: run id {run} leaked into owner text:\n{detail}",
            case.at()
        );
    }
    if expect["forbidStep"] == true {
        assert!(
            !detail.contains("Step: ") && !detail.contains("Stopped at step:"),
            "{}: step leaked into owner text:\n{detail}",
            case.at()
        );
    }
    if expect["forbidEscapedNewline"] == true {
        assert!(
            !detail.contains("\\n") && !html.contains("\\n"),
            "{}: escaped newline in owner text:\n{detail}",
            case.at()
        );
    }
    if expect["forbidMarkdown"] == true {
        for mark in ["##", "**", "`"] {
            assert!(
                !detail.contains(mark),
                "{}: markdown {mark:?} in owner text:\n{detail}",
                case.at()
            );
        }
    }
}

fn check_lead_stop(case: &adlc_conformance::vectors::Case) {
    let top = testutil::temp_repo(&format!("vec-{}", case.id().replace('.', "-")));
    let _settings = crate::settings::test_settings(&top.join("personal-settings.json"));
    let engine = Engine::new(top.to_path_buf(), steps::stubs());
    report_root(&engine, "leader");
    link_child(&engine, "child", "leader");
    let started = engine.handle(&json!({
        "op": "start",
        "session": "child",
        "request": "Fix the parser"
    }));
    let run = started["run"].as_str().unwrap().to_owned();
    let repo = crate::git::discover(&top).unwrap();

    let prompt = match case.get("route").as_str().unwrap() {
        "nested" => testutil::serve_once(
            &engine,
            &json!({
                "op": "confirm",
                "session": "leader",
                "kind": "remote-run",
                "params": {"run": run, "action": "confirm", "kind": "stop", "params": {"run": run}},
                "reason": "Stop child run"
            }),
        ),
        "direct" => testutil::serve_once(
            &engine,
            &json!({
                "op": "confirm",
                "session": "leader",
                "kind": "remote-run",
                "params": {"run": run, "action": "stop"},
                "reason": "Stop child run"
            }),
        ),
        other => panic!("unexpected route: {other}"),
    };
    assert_eq!(prompt["ok"], true, "{}: {prompt}", case.at());

    match case.get("childState").as_str().unwrap() {
        "active-turns" => {
            // Child keeps working and mutating run state between prompt and click.
            let turn = engine.handle(&json!({"op": "turn-ended", "session": "child"}));
            assert_eq!(turn["ok"], true, "{turn}");
            let mut st = state::load(&repo.common_dir, &run).unwrap();
            st.nudges.insert("stub-one".into(), 2);
            st.questions.push(state::Question {
                id: "D1".into(),
                text: "Mid-run question?".into(),
                options: vec!["A".into(), "B".into()],
                ..Default::default()
            });
            state::save_atomic(&state::run_dir(&repo.common_dir, &run), &st).unwrap();
        }
        "finished" => {
            let mut st = state::load(&repo.common_dir, &run).unwrap();
            st.status = RunStatus::Finished;
            state::save_atomic(&state::run_dir(&repo.common_dir, &run), &st).unwrap();
        }
        "stopped" => {
            let mut st = state::load(&repo.common_dir, &run).unwrap();
            st.status = RunStatus::Stopped;
            state::save_atomic(&state::run_dir(&repo.common_dir, &run), &st).unwrap();
        }
        other => panic!("unexpected childState: {other}"),
    }

    let reply = chat(
        &repo,
        &json!({
            "session": "leader",
            "tool": "question",
            "input": prompt["confirmPrompt"]["args"],
            "answers": [[STOP]],
            "nonces": [prompt["forward"]]
        }),
    );
    let expect = case.get("expect");
    assert_eq!(reply["ok"], expect["ok"], "{}: {reply}", case.at());
    if let Some(status) = expect.get("status").and_then(Value::as_str) {
        assert_eq!(reply["status"], status, "{}: {reply}", case.at());
        assert_eq!(
            state::load(&repo.common_dir, &run).unwrap().status,
            RunStatus::Stopped
        );
    }
    if let Some(code) = expect.get("code").and_then(Value::as_str) {
        assert_eq!(reply["refusal"]["code"], code, "{}: {reply}", case.at());
    }
}

fn check_stale_stop(case: &adlc_conformance::vectors::Case) {
    let top = testutil::temp_repo(&format!("vec-{}", case.id().replace('.', "-")));
    let _settings = crate::settings::test_settings(&top.join("personal-settings.json"));
    let engine = Engine::new(top.to_path_buf(), steps::stubs());
    report_root(&engine, "leader");
    link_child(&engine, "child", "leader");
    let started = engine.handle(&json!({
        "op": "start",
        "session": "child",
        "request": "Fix the parser"
    }));
    let run = started["run"].as_str().unwrap().to_owned();
    let repo = crate::git::discover(&top).unwrap();

    let request = match case.get("route").as_str().unwrap() {
        "nested" => json!({
            "op": "confirm",
            "session": "leader",
            "kind": "remote-run",
            "params": {"run": run, "action": "confirm", "kind": "stop", "params": {"run": run}},
            "reason": "Stop child run"
        }),
        "direct" => json!({
            "op": "confirm",
            "session": "leader",
            "kind": "remote-run",
            "params": {"run": run, "action": "stop"},
            "reason": "Stop child run"
        }),
        other => panic!("unexpected stale-stop route: {other}"),
    };
    let prompt = testutil::serve_once(&engine, &request);
    assert_eq!(prompt["ok"], true, "{}: {prompt}", case.at());

    // Changing the bound holder session (even to another child under the same leader) makes a
    // remote stop confirmation stale and explains the lead route in chat.
    link_child(&engine, "other-holder", "leader");
    let mut st = state::load(&repo.common_dir, &run).unwrap();
    st.session = "other-holder".into();
    state::save_atomic(&state::run_dir(&repo.common_dir, &run), &st).unwrap();

    let reply = chat(
        &repo,
        &json!({
            "session": "leader",
            "tool": "question",
            "input": prompt["confirmPrompt"]["args"],
            "answers": [[STOP]],
            "nonces": [prompt["forward"]]
        }),
    );
    let expect = case.get("expect");
    assert_eq!(
        reply["refusal"]["code"],
        expect["code"],
        "{}: {reply}",
        case.at()
    );
    let text = reply["text"].as_str().unwrap_or_default();
    for needle in expect["textIncludes"].as_array().unwrap() {
        let needle = needle.as_str().unwrap();
        assert!(
            text.contains(needle),
            "{}: missing {needle:?} in {text:?}",
            case.at()
        );
    }
    for needle in expect["textExcludes"].as_array().unwrap() {
        let needle = needle.as_str().unwrap();
        assert!(
            !text.contains(needle),
            "{}: unexpected {needle:?} in {text:?}",
            case.at()
        );
    }
}

fn check_child_stop(case: &adlc_conformance::vectors::Case) {
    let top = testutil::temp_repo(&format!("vec-{}", case.id().replace('.', "-")));
    let _settings = crate::settings::test_settings(&top.join("personal-settings.json"));
    let engine = Engine::new(top.to_path_buf(), steps::stubs());
    report_root(&engine, "leader");
    link_child(&engine, "child", "leader");
    let started = engine.handle(&json!({
        "op": "start",
        "session": "child",
        "request": "Fix the parser"
    }));
    let run = started["run"].as_str().unwrap().to_owned();
    let repo = crate::git::discover(&top).unwrap();

    let turns = case.get("expect")["turns"].as_u64().unwrap() as usize;
    let mut asks = Vec::new();
    for _ in 0..turns {
        let reply = testutil::serve_once(
            &engine,
            &json!({
                "op": "confirm",
                "session": "child",
                "kind": "stop",
                "params": {"run": run},
                "reason": "Owner asked to stop",
                "capabilities": {"questions": false}
            }),
        );
        assert_eq!(reply["ok"], true, "{}: {reply}", case.at());
        assert!(reply.get("confirmPrompt").is_none(), "{reply}");
        assert!(reply.get("confirmPage").is_none(), "{reply}");
        assert!(reply["ask"].is_object(), "{reply}");
        asks.push(reply["ask"].clone());
    }
    if case.get("expect")["sameAsk"] == true {
        for ask in &asks[1..] {
            assert_eq!(
                ask,
                &asks[0],
                "{}: child ask changed across turns",
                case.at()
            );
        }
    }
    let dir = repo.common_dir.join("adlc-next/confirmations");
    let pending_files = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().and_then(|e| e.to_str()) == Some("json"))
        .count();
    assert_eq!(
        pending_files as u64,
        case.get("expect")["pendingFiles"].as_u64().unwrap(),
        "{}: unexpected pending confirmation files",
        case.at()
    );
}

#[test]
fn confirmation_vectors_pass() {
    let cases = adlc_conformance::vectors::load(FILE).unwrap();
    assert!(!cases.is_empty());
    for case in &cases {
        adlc_conformance::schema::check_vector(FILE, &case.value).unwrap();
        match case.get("scenario").as_str().unwrap() {
            "next-step" => check_next_step(case),
            "done-marked" => check_done_marked(case),
            "start-run" => check_start_run(case),
            "short-prompt" => check_short_prompt(case),
            "lead-stop" => check_lead_stop(case),
            "stale-stop" => check_stale_stop(case),
            "child-stop" => check_child_stop(case),
            other => panic!("unknown scenario {other}"),
        }
    }
}
