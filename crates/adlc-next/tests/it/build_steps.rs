#[cfg(unix)]
use crate::fixture as evidence_support;
use crate::support;
use serde_json::{Value, json};
use support::BUILDER_RUNNING;
use support::model::assert_refusal;
use support::scenario::Scenario;

fn builder_request(engine: &adlc_core::engine::Engine, session: &str, op: &str) -> Value {
    support::handle(engine, &json!({"session":session,"op":op}))
}

fn assert_builder_dispatch_wait(packet: &Value, should_wait: bool) {
    assert_eq!(packet["ok"], true, "{packet}");
    assert_eq!(packet["dispatch"]["role"], "builder", "{packet}");
    let instruction = packet["instruction"].as_str().unwrap();
    assert_eq!(
        instruction.starts_with(BUILDER_RUNNING),
        should_wait,
        "{packet}"
    );
    assert!(
        adlc_core::steps::word_count(instruction) <= adlc_core::steps::MAX_INSTRUCTION_WORDS,
        "{instruction}"
    );
}

fn register_builder_child(s: &Scenario, engine: &adlc_core::engine::Engine) {
    let reply = support::handle(
        engine,
        &json!({
            "session":"child-builder","op":"tool-before","parentSession":"builder-scenario",
            "tool":"read","args":{"filePath":s.top.join("src/lib.rs")}
        }),
    );
    assert_eq!(reply["decision"], "allow", "{reply}");
}

#[test]
fn main_packet_waits_for_the_builder_already_serving_build() {
    let mut s = Scenario::new(
        "builder-running-build",
        false,
        "Synthetic metadata-only change",
    );
    assert_eq!(s.done()["step"], "build");
    let engine = adlc_core::engine::Engine::new(s.top.clone(), adlc_core::steps::build_steps());
    register_builder_child(&s, &engine);
    let child = builder_request(&engine, "child-builder", "next");
    assert!(child["dispatch"].is_null(), "{child}");
    let main = builder_request(&engine, "builder-scenario", "next");
    assert_eq!(main["step"], "build", "{main}");
    for packet in [main, builder_request(&engine, "builder-scenario", "next")] {
        assert_eq!(packet["ok"], true, "{packet}");
        assert!(packet["dispatch"].is_null(), "{packet}");
        assert_eq!(packet["waitingFor"], "subagent", "{packet}");
        let instruction = packet["instruction"].as_str().unwrap();
        assert_eq!(
            instruction,
            "A builder is already running for build. Do not dispatch it again. Nothing changed for the owner, so write no message to the owner about it, unless they asked you something. Wait for it to return, then call next."
        );
        assert!(
            !instruction.starts_with("Continue as the builder"),
            "{packet}"
        );
        assert!(
            adlc_core::steps::word_count(instruction) <= adlc_core::steps::MAX_INSTRUCTION_WORDS,
            "{instruction}"
        );
        let repo = adlc_core::git::discover(&s.top).unwrap();
        assert_eq!(
            adlc_core::state::load(&repo.common_dir, &s.run)
                .unwrap()
                .builder
                .as_deref(),
            Some("child-builder")
        );
    }
}

#[test]
fn first_builder_dispatch_does_not_say_a_builder_is_running() {
    let mut s = Scenario::new(
        "builder-running-first",
        false,
        "Synthetic metadata-only change",
    );
    assert_eq!(s.done()["step"], "build");
    assert_builder_dispatch_wait(&s.ask("next", json!({})), false);
}

#[test]
fn main_packet_does_not_wait_for_a_nonjoined_test_first_builder_at_build() {
    let s = Scenario::new(
        "builder-running-returned",
        false,
        "Synthetic metadata-only change",
    );
    let engine = adlc_core::engine::Engine::new(s.top.clone(), adlc_core::steps::build_steps());
    register_builder_child(&s, &engine);
    let child = builder_request(&engine, "child-builder", "next");
    assert_eq!(child["step"], "test-first", "{child}");
    assert!(child["dispatch"].is_null(), "{child}");
    let done = builder_request(&engine, "child-builder", "done");
    assert_eq!(done["step"], "build", "{done}");
    assert!(
        done["instruction"]
            .as_str()
            .unwrap()
            .starts_with("Return to the main agent now"),
        "{done}"
    );
    // The builder was told to return: its turn end gets no nudge for the main agent.
    let turn = builder_request(&engine, "child-builder", "turn-ended");
    assert_eq!(turn["ok"], true, "{turn}");
    assert!(turn["nudge"].is_null(), "{turn}");
    let main = builder_request(&engine, "builder-scenario", "next");
    assert_eq!(main["step"], "build", "{main}");
    assert_builder_dispatch_wait(&main, false);
}

#[test]
fn builder_handover_refusal_tells_the_builder_to_return_to_the_main_agent() {
    let s = Scenario::new("builder-handover", true, "Synthetic behaviour change");
    let engine = adlc_core::engine::Engine::new(s.top.clone(), adlc_core::steps::build_steps());
    register_builder_child(&s, &engine);
    let child = builder_request(&engine, "child-builder", "next");
    assert_eq!(child["step"], "test-first", "{child}");
    // The first sets of tries end in the automatic rounds. They open no handover, so the
    // builder keeps working.
    for attempt in 1..=3 * adlc_paths::config::ROUNDS_PER_CAUSE_DEFAULT {
        let refused = builder_request(&engine, "child-builder", "done");
        assert_eq!(refused["ok"], false, "try {attempt}: {refused}");
        assert!(
            !refused["refusal"]["next"]
                .as_str()
                .unwrap()
                .starts_with("Return to the main agent now"),
            "try {attempt} should not hand back early: {refused}"
        );
    }
    assert_eq!(
        crate::support::auto_retries(&s.top, &s.run, "test-first"),
        adlc_paths::config::ROUNDS_PER_CAUSE_DEFAULT as usize
    );
    // Tries 1 and 2 of the next set refuse without opening a handover; the builder keeps working.
    for attempt in 1..=2 {
        let refused = builder_request(&engine, "child-builder", "done");
        assert_eq!(refused["ok"], false, "try {attempt}: {refused}");
        assert!(
            !refused["refusal"]["next"]
                .as_str()
                .unwrap()
                .starts_with("Return to the main agent now"),
            "try {attempt} should not hand back early: {refused}"
        );
    }
    // Try 3 ends the run with no question and tells the builder to return (contract §7.2,
    // "Rules for `done`: an unresolved end").
    let third = builder_request(&engine, "child-builder", "done");
    assert_eq!(third["ok"], false, "{third}");
    let third_next = third["refusal"]["next"].as_str().unwrap();
    assert!(
        third_next.starts_with("Return to the main agent now"),
        "try 3 must hand back to the main agent: {third}"
    );
    assert!(
        !third_next.contains("answer handover-test-first"),
        "builder must not be told to answer handover questions: {third}"
    );
    // A follow-up done from the builder finds the run stopped.
    let fourth = builder_request(&engine, "child-builder", "done");
    assert_eq!(fourth["refusal"]["code"], "run-stopped", "{fourth}");
    // The main agent's packet holds the report for the owner, and no question.
    let main = builder_request(&engine, "builder-scenario", "next");
    assert!(main["questions"].is_null(), "{main}");
    assert!(
        main["instruction"]
            .as_str()
            .unwrap()
            .contains("The run ended at step `test-first`."),
        "{main}"
    );

    // After a refused check, a blocker report never runs the check or advances the step. The
    // core asks the owner;
    // a builder subagent returns to the holder instead of presenting the question itself.
    for (case, child, build, policy) in [
        ("holder", false, false, false),
        ("builder", true, false, false),
        ("claude-no-turn-end", true, false, false),
        ("unbound-builder", true, false, false),
        ("changed-builder", true, false, false),
        ("build", false, true, false),
        ("policy", false, false, true),
    ] {
        let mut s = Scenario::with_files(
            &format!("blocker-{case}"),
            !build,
            "Synthetic metadata change",
            &[
                (
                    ".adlc/config.json",
                    if policy {
                        "{\"test\":{\"command\":\"sh check.sh\"},\"humanGates\":{\"level\":\"autonomous\",\"onPersonNeeded\":\"stop\"}}"
                    } else {
                        "{\"test\":{\"command\":\"sh check.sh\"}}"
                    },
                ),
                ("check.sh", "#!/bin/sh\ntouch check-ran\nexit 1\n"),
            ],
        );
        if build {
            assert_eq!(s.done()["step"], "build");
        }
        let engine = adlc_core::engine::Engine::new(s.top.clone(), adlc_core::steps::build_steps());
        let session = if child {
            register_builder_child(&s, &engine);
            let packet = if case == "claude-no-turn-end" {
                support::handle(
                    &engine,
                    &json!({
                        "session":"child-builder", "op":"next",
                        "harness":adlc_core::claude_code::harness_report(None)
                    }),
                )
            } else {
                builder_request(&engine, "child-builder", "next")
            };
            assert_eq!(packet["step"], "test-first", "{case}: {packet}");
            "child-builder"
        } else {
            "builder-scenario"
        };
        let step = if build { "build" } else { "test-first" };
        // A report counts only after a refused check at the step. Without one, the core runs
        // the step's checks (contract §7.2, "Refusals").
        let refused = support::handle(&engine, &json!({"session":session, "op":"done"}));
        assert!(refused["refusal"].is_object(), "{case}: {refused}");
        let _ = std::fs::remove_file(s.top.join("check-ran"));
        let secret = format!("{}{}{}", "gh", "p_", "Z".repeat(36));
        for extra in [
            json!({"reason":" "}),
            json!({"reason":"terminal\u{1b}[2J"}),
            json!({"reason":"carriage\rreturn"}),
            json!({"reason":"Blocked\r"}),
            json!({"reason":"\tBlocked"}),
            json!({"reason":"hidden\u{202e}text"}),
            json!({"reason":secret.clone(), "text":"Other report"}),
            json!({"reason":"x".repeat(2001)}),
            json!({"reason":1}),
            json!({"reason":"Blocked", "text":"Other report"}),
            json!({"reason":"Blocked", "question":"D1"}),
            json!({"reason":"The approved change needs an unavailable input."}),
            json!({"reason":"The static-checks step stopped.\n```bash\ntouch input.txt\n```"}),
        ] {
            let mut request = extra;
            request["session"] = json!(session);
            request["op"] = json!("done");
            let refused = support::handle(&engine, &request);
            assert_eq!(
                refused["refusal"]["code"], "bad-request",
                "{case}: {refused}"
            );
            assert!(!s.top.join("check-ran").exists(), "{case}");
        }
        if case == "unbound-builder" {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64;
            std::fs::write(
                s.state().join("dispatch.json"),
                json!({
                    "step":step, "open":0, "role":"builder", "holder":"builder-scenario",
                    "offeredAt":now, "startedAt":now, "child":null, "lastSeen":now
                })
                .to_string(),
            )
            .unwrap();
        }
        let report = format!(
            "The approved change needs an unavailable input.\n\nRun this in the repository root folder:\n\n```bash\ntouch input.txt\n```\n\nIt adds `input.txt`; delete it to undo. Then reply `retry`.\n````\n{secret}"
        );
        let packet = support::handle(
            &engine,
            &json!({
                "session":session, "op":"done", "reason":report
            }),
        );
        assert_eq!(packet["step"], step, "{case}: {packet}");
        if child {
            assert!(
                packet["instruction"]
                    .as_str()
                    .unwrap()
                    .starts_with("Return to the main agent now"),
                "{packet}"
            );
            assert_eq!(packet["questions"], json!([]), "{packet}");
            assert!(packet.get("nextStep").is_none(), "{packet}");
            assert!(packet.get("nativeQuestion").is_none(), "{packet}");
        } else {
            let question = packet["questions"][0]["text"].as_str().unwrap();
            assert!(
                packet["instruction"]
                    .as_str()
                    .unwrap()
                    .contains(question.trim()),
                "{case}: {packet}"
            );
            assert!(packet["dispatch"].is_null(), "{case}: {packet}");
        }
        assert!(!s.top.join("check-ran").exists(), "{case}");
        if child && !matches!(case, "claude-no-turn-end" | "unbound-builder") {
            // Other harnesses can report that the builder returned.
            let ended = builder_request(&engine, "child-builder", "turn-ended");
            assert_eq!(ended["ok"], true, "{case}: {ended}");
        }
        let main = builder_request(&engine, "builder-scenario", "next");
        assert_eq!(main["step"], step, "{case}: {main}");
        assert_eq!(main["waitingFor"], "owner", "{case}: {main}");
        assert_eq!(
            main["questions"][0]["id"],
            format!("handover-{step}"),
            "{case}: {main}"
        );
        let question = main["questions"][0]["text"].as_str().unwrap();
        assert!(
            question.contains("The approved change needs an unavailable input."),
            "{case}: {main}"
        );
        assert!(question.contains("`````text\n"), "{case}: {main}");
        assert!(!question.contains(&secret), "{case}: {main}");
        assert!(main["dispatch"].is_null(), "{case}: {main}");
        assert!(
            main["instruction"]
                .as_str()
                .unwrap()
                .contains(question.trim()),
            "{case}: {main}"
        );
        let log = std::fs::read_to_string(s.state().join("log.jsonl")).unwrap();
        assert!(!log.contains(&secret), "{case}: report leaked to the log");
        for line in log
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        {
            if line["request"]["op"] == "done" && line["request"].get("reason").is_some() {
                assert_eq!(
                    line["request"]["reason"], "<blocker report omitted>",
                    "{case}"
                );
            }
        }
        if case == "changed-builder" {
            // The run holder may change, and another builder may be running before retry.
            // The question must keep the reporter's identity, not use this new builder.
            assert_eq!(main["questions"][0]["blockerBuilder"], "child-builder");
            let repo = adlc_core::git::discover(&s.top).unwrap();
            let mut state = adlc_core::state::load(&repo.common_dir, &s.run).unwrap();
            state.builder = Some("replacement-builder".into());
            state.builder_step = Some(step.into());
            adlc_core::state::save_atomic(&s.state(), &state).unwrap();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64;
            std::fs::write(
                s.state().join("dispatch.json"),
                json!({
                    "step":step, "open":state.open, "role":"builder", "holder":"builder-scenario",
                    "offeredAt":now, "startedAt":now, "child":"replacement-builder", "lastSeen":now
                })
                .to_string(),
            )
            .unwrap();
            std::fs::write(
                s.state().join("dispatch-wait.json"),
                json!({
                    "step":step, "open":state.open, "role":"builder", "holder":"builder-scenario",
                    "output":null, "issuedAt":now, "told":false, "returned":false
                })
                .to_string(),
            )
            .unwrap();
        }
        let retry = support::handle(
            &engine,
            &json!({
                "session":"builder-scenario", "op":"answer",
                "question":format!("handover-{step}"), "text":"retry"
            }),
        );
        assert_eq!(retry["step"], step, "{case}: {retry}");
        if case == "unbound-builder" {
            assert_eq!(retry["waitingFor"], "subagent", "{case}: {retry}");
            assert!(retry["dispatch"].is_null(), "{case}: {retry}");
            let repo = adlc_core::git::discover(&s.top).unwrap();
            let state = adlc_core::state::load(&repo.common_dir, &s.run).unwrap();
            assert_eq!(state.builder.as_deref(), Some("child-builder"));
            let flight: Value =
                serde_json::from_slice(&std::fs::read(s.state().join("dispatch.json")).unwrap())
                    .unwrap();
            assert!(flight["child"].is_null());
        } else if case == "changed-builder" {
            assert_eq!(retry["waitingFor"], "subagent", "{case}: {retry}");
            assert!(retry["dispatch"].is_null(), "{case}: {retry}");
            let repo = adlc_core::git::discover(&s.top).unwrap();
            let state = adlc_core::state::load(&repo.common_dir, &s.run).unwrap();
            assert_eq!(state.builder.as_deref(), Some("replacement-builder"));
            let flight: Value =
                serde_json::from_slice(&std::fs::read(s.state().join("dispatch.json")).unwrap())
                    .unwrap();
            assert_eq!(flight["child"], "replacement-builder");
            let wait: Value = serde_json::from_slice(
                &std::fs::read(s.state().join("dispatch-wait.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(wait["returned"], false);
        } else {
            assert_eq!(retry["waitingFor"], "agent", "{case}: {retry}");
        }
        if child && !matches!(case, "changed-builder" | "unbound-builder") {
            assert_eq!(retry["dispatch"]["role"], "builder", "{case}: {retry}");
            assert!(
                !retry["instruction"]
                    .as_str()
                    .unwrap()
                    .starts_with(BUILDER_RUNNING),
                "{case}: {retry}"
            );
            let next = builder_request(&engine, "builder-scenario", "next");
            assert_eq!(next["waitingFor"], "agent", "{case}: {next}");
            assert_eq!(next["dispatch"]["role"], "builder", "{case}: {next}");
            assert!(
                !next["instruction"]
                    .as_str()
                    .unwrap()
                    .starts_with(BUILDER_RUNNING),
                "{case}: {next}"
            );
        }
        assert!(!s.top.join("check-ran").exists(), "{case}");
    }
}

#[test]
fn builder_wait_packet_follows_same_step_and_continuation_rules() {
    let s = Scenario::new(
        "builder-running-steps",
        false,
        "Synthetic metadata-only change",
    );
    let repo = adlc_core::git::discover(&s.top).unwrap();
    let engine = adlc_core::engine::Engine::new(s.top.clone(), adlc_core::steps::build_steps());
    let mut state = adlc_core::state::load(&repo.common_dir, &s.run).unwrap();
    state.builder = Some("child-builder".into());
    for (open, builder_step, should_wait) in [
        (0, "test-first", true),
        (0, "build", true),
        (1, "test-first", false),
        (1, "build", true),
        (1, "static-checks", true),
        (1, "mutation", true),
        (3, "test-first", true),
        (3, "build", true),
        (3, "static-checks", true),
        (3, "mutation", true),
        (3, "plan", true),
    ] {
        state.open = open;
        state.builder_step = Some(builder_step.into());
        assert_builder_dispatch_wait(&engine.packet(&state, &repo).unwrap(), should_wait);
    }
    state.open = 3;
    state.builder_step = None;
    assert_builder_dispatch_wait(&engine.packet(&state, &repo).unwrap(), true);
    state.open = 2;
    state.builder_step = Some("build".into());
    let packet = engine.packet(&state, &repo).unwrap();
    assert!(packet["dispatch"].is_null(), "{packet}");
    assert!(
        !packet["instruction"]
            .as_str()
            .unwrap()
            .starts_with(BUILDER_RUNNING)
    );
}

#[test]
fn builder_wait_packet_does_not_wait_after_handing_back() {
    use adlc_core::state::WaitingFor;

    let s = Scenario::new(
        "builder-handed-back",
        false,
        "Synthetic metadata-only change",
    );
    let repo = adlc_core::git::discover(&s.top).unwrap();
    let engine = adlc_core::engine::Engine::new(s.top.clone(), adlc_core::steps::build_steps());
    let mut state = adlc_core::state::load(&repo.common_dir, &s.run).unwrap();
    state.open = 1;
    state.builder = Some("child-builder".into());
    state.builder_step = Some("build".into());
    for waiting in [WaitingFor::Owner, WaitingFor::Ci, WaitingFor::Engineer] {
        state.waiting_for = waiting;
        assert_builder_dispatch_wait(&engine.packet(&state, &repo).unwrap(), false);
    }
    state.waiting_for = WaitingFor::Agent;
    state.questions =
        serde_json::from_value(json!([{"id":"synthetic","text":"Choose?","options":[]}])).unwrap();
    assert_builder_dispatch_wait(&engine.packet(&state, &repo).unwrap(), false);
}

#[cfg(unix)]
fn check_scenario_plan(s: &Scenario) -> adlc_core::steps::Outcome {
    let ticket_path = s.top.join(format!(
        ".adlc/changes/{}/ticket.json",
        adlc_evidence::run_folder::name(&s.run, None)
    ));
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&ticket_path).unwrap()).unwrap();
    ticket["decisions"] = json!([]);
    std::fs::write(ticket_path, ticket.to_string()).unwrap();
    adlc_packs::test_record::accept_planner_ticket(
        &s.top,
        &adlc_evidence::run_folder::name(&s.run, None),
        &s.state(),
    )
    .unwrap();
    let state = s.state();
    let ctx = adlc_core::steps::CheckCtx {
        eval: None,
        top: &s.top,
        run: &s.run,
        folder: &adlc_evidence::run_folder::name(&s.run, None),
        state_dir: &state,
        answers: &[],
        on_done: true,
    };
    let table = adlc_core::steps::planning();
    let plan = table.steps().iter().find(|step| step.id == "plan").unwrap();
    (plan.check)(&ctx)
}

#[cfg(unix)]
#[test]
fn build_packet_announces_the_whole_suite_and_the_first_outside_failure_once() {
    let untouched = "use shipping::shipping_fee;\n\n#[test]\nfn old_contract_keeps_zero() {\n    assert_eq!(shipping_fee(0, false), 500);\n}\n";
    let mut s = Scenario::with_files(
        "build-notices",
        true,
        "",
        &[("tests/untouched.rs", untouched)],
    );
    s.spec(
        &support::file_check("Cargo.toml"),
        &support::file_check("Cargo.lock"),
    );
    let failing = "use shipping::shipping_fee;\n\n#[test]\nfn zero_weight_is_free() {\n    assert_eq!(shipping_fee(0, false), 0);\n}\n";
    std::fs::write(s.top.join("tests/free.rs"), failing).unwrap();
    let first = s.done();
    assert_eq!(first["step"], "build", "{first}");
    let notice = first["notice"].as_str().unwrap_or_default();
    assert!(
        notice.contains("is the whole suite")
            && notice.contains("no `test.scopes` entry covers")
            && notice.contains("`tests/free.rs`")
            && notice.contains("add a `test.scopes` entry on the base branch"),
        "the first build packet names the whole-suite selection and its fix: {first}"
    );
    let second = s.ask("next", json!({}));
    assert_eq!(second["step"], "build", "{second}");
    assert!(
        !second["notice"]
            .as_str()
            .unwrap_or_default()
            .contains("is the whole suite"),
        "the whole-suite notice shows once: {second}"
    );

    // The base run and exact base required CI evidence combine with the failed test.
    let base = std::fs::read_to_string(s.state().join("base"))
        .unwrap()
        .trim()
        .to_string();
    std::fs::write(
        s.state().join(adlc_core::base_ci::FILE),
        json!({
            "schema": "adlc.base-ci/1",
            "commit": base,
            "source": "github-ci",
            "scope": "configured",
            "status": "passed",
            "required": ["tests (ubuntu-latest)"],
            "checks": []
        })
        .to_string(),
    )
    .unwrap();
    let source = s.top.join("src/lib.rs");
    let implementation = std::fs::read_to_string(&source).unwrap().replace(
        "    if weight_kg > 30 {",
        "    if weight_kg == 0 {\n        return 0;\n    }\n    if weight_kg > 30 {",
    );
    std::fs::write(&source, implementation).unwrap();
    let failed = s.done();
    assert_refusal(&failed, "not-ready");
    let after = s.ask("next", json!({}));
    assert_eq!(after["step"], "build", "{after}");
    let notice = after["notice"].as_str().unwrap_or_default();
    assert!(
        notice.contains("The first `build` check failed in tests outside the change")
            && notice.contains("`old_contract_keeps_zero`")
            && notice.contains("The base verdict is `passes-on-base`")
            && notice.contains("Required CI on this run's exact base")
            && notice.contains("`tests (ubuntu-latest)`")
            && notice.contains("this is a notice, not a question"),
        "the first outside failure names the test, the verdict and the base CI: {after}"
    );
    let again = s.ask("next", json!({}));
    assert!(
        !again["notice"]
            .as_str()
            .unwrap_or_default()
            .contains("failed in tests outside the change"),
        "the outside-failure notice shows once: {again}"
    );
}

#[test]
fn build_runs_a_check_with_quoted_arguments() {
    let mut s = Scenario::new("build-quoted-check", false, "Synthetic check-only change");
    evidence_support::write_executable(
        &s.top.join("record"),
        "#!/bin/sh\n[ \"$#\" -eq 3 ] && [ \"$1\" = '--x=a b' ] && [ -z \"$2\" ] && [ \"$3\" = \"it's\" ] || exit 1\nprintf 'ran\\n' >> .git/quoted-check-runs\n",
        0o755,
    );
    s.spec(r#"./record --x="a b" "" "it's""#, "git --version");
    let planned = check_scenario_plan(&s);
    assert!(
        matches!(planned, adlc_core::steps::Outcome::Pass),
        "{planned:?}"
    );
    let count = s.top.join(".git/quoted-check-runs");
    assert!(!count.exists(), "plan must never execute the check");
    assert_eq!(s.done()["step"], "build");
    let reply = s.done();
    assert_eq!(reply["step"], "static-checks", "{reply}");
    assert_eq!(std::fs::read_to_string(count).unwrap(), "ran\n");
}

#[cfg(unix)]
#[test]
fn a_piped_check_is_refused_at_plan_not_build() {
    let s = Scenario::new("plan-piped-check", false, "Synthetic check-only change");
    s.spec("touch .git/piped-check-ran | cat", "git --version");
    let planned = check_scenario_plan(&s);
    let adlc_core::steps::Outcome::NotReady { message, next } = planned else {
        panic!("plan must refuse a pipe: {planned:?}");
    };
    assert!(message.contains("shell character '|'"), "{message}");
    assert!(
        next.contains("Fix Check 1") && next.contains("repository script"),
        "{next}"
    );
    assert!(!s.top.join(".git/piped-check-ran").exists());
    assert!(!s.state().join("output/build").exists());
}

#[cfg(unix)]
#[test]
fn build_runs_a_check_changed_after_approval_contract() {
    let mut s = Scenario::new("build-changed-check", false, "Synthetic check-only change");
    evidence_support::write_executable(
        &s.top.join("record"),
        "#!/bin/sh\nprintf 'ran\\n' >> .git/changed-check-runs\n",
        0o755,
    );
    s.spec("git --version", "git --version");
    approve_at_head(&s);
    // Build runs the checks as they are now; the review packet names the change.
    s.spec("./record", "git --help");
    assert_eq!(s.done()["step"], "build");
    let reply = s.done();
    assert_eq!(reply["step"], "static-checks", "{reply}");
    assert_eq!(
        std::fs::read_to_string(s.top.join(".git/changed-check-runs")).unwrap(),
        "ran\n"
    );
}

/// Commits the scenario as the approved plan and logs its plan commit.
#[cfg(unix)]
fn approve_at_head(s: &Scenario) {
    let git = |args: &[&str]| {
        let out = adlc_conformance::test_env::git()
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
            ])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&s.top)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    git(&["add", "."]);
    git(&["commit", "--quiet", "-m", "Synthetic approved plan"]);
    let plan_commit = git(&["rev-parse", "HEAD"]);
    log_approval(s, json!({"event":"plan-approved","planCommit":plan_commit}));
}

#[cfg(unix)]
#[test]
fn build_runs_a_check_script_changed_after_approval_contract() {
    let mut s = Scenario::new("build-changed-script", false, "Synthetic check-only change");
    std::fs::create_dir_all(s.top.join("scripts")).unwrap();
    std::fs::write(s.top.join("scripts/check.sh"), "#!/bin/sh\nexit 1\n").unwrap();
    s.spec("sh scripts/check.sh", "git --version");
    approve_at_head(&s);
    std::fs::write(
        s.top.join("scripts/check.sh"),
        "#!/bin/sh\nprintf 'ran\\n' >> .git/changed-script-runs\n",
    )
    .unwrap();
    assert_eq!(s.done()["step"], "build");
    let reply = s.done();
    assert_eq!(reply["step"], "static-checks", "{reply}");
    assert_eq!(
        std::fs::read_to_string(s.top.join(".git/changed-script-runs")).unwrap(),
        "ran\n"
    );
}

#[cfg(unix)]
#[test]
fn build_runs_a_check_script_added_after_approval_contract() {
    let mut s = Scenario::new("build-added-script", false, "Synthetic check-only change");
    s.spec("./scripts/new.sh", "git --version");
    approve_at_head(&s);
    std::fs::create_dir_all(s.top.join("scripts")).unwrap();
    evidence_support::write_executable(
        &s.top.join("scripts/new.sh"),
        "#!/bin/sh\nprintf 'ran\\n' >> .git/added-script-runs\n",
        0o755,
    );
    assert_eq!(s.done()["step"], "build");
    let reply = s.done();
    assert_eq!(reply["step"], "static-checks", "{reply}");
    assert_eq!(
        std::fs::read_to_string(s.top.join(".git/added-script-runs")).unwrap(),
        "ran\n"
    );
}

#[cfg(unix)]
#[test]
fn build_runs_a_check_whose_files_the_core_cannot_name_contract() {
    let mut s = Scenario::new("build-unnamed-script", false, "Synthetic check-only change");
    s.spec("sh -c true", "git --version");
    approve_at_head(&s);
    assert_eq!(s.done()["step"], "build");
    let reply = s.done();
    assert_eq!(reply["step"], "static-checks", "{reply}");
}

#[cfg(unix)]
fn log_approval(s: &Scenario, entry: Value) {
    let mut log = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(s.state().join("log.jsonl"))
        .unwrap();
    std::io::Write::write_all(&mut log, format!("{entry}\n").as_bytes()).unwrap();
}

#[cfg(unix)]
#[test]
fn build_runs_checks_for_an_approval_without_a_plan_commit_contract() {
    let mut s = Scenario::new("build-no-plan-commit", false, "Synthetic check-only change");
    evidence_support::write_executable(
        &s.top.join("record"),
        "#!/bin/sh\nprintf 'ran\\n' >> .git/unfrozen-check-runs\n",
        0o755,
    );
    // An approval recorded before the freeze names no plan commit.
    log_approval(&s, json!({"event":"plan-approved","commit":"0".repeat(40)}));
    s.spec("./record", "git --help");
    assert_eq!(s.done()["step"], "build");
    let reply = s.done();
    assert_eq!(reply["step"], "static-checks", "{reply}");
    assert_eq!(
        std::fs::read_to_string(s.top.join(".git/unfrozen-check-runs")).unwrap(),
        "ran\n"
    );
}

#[cfg(unix)]
#[test]
fn build_runs_checks_for_an_unreadable_plan_commit_contract() {
    let mut s = Scenario::new(
        "build-bad-plan-commit",
        false,
        "Synthetic check-only change",
    );
    evidence_support::write_executable(
        &s.top.join("record"),
        "#!/bin/sh\nprintf 'ran\\n' >> .git/bad-commit-check-runs\n",
        0o755,
    );
    s.spec("./record", "git --version");
    assert_eq!(s.done()["step"], "build");
    log_approval(
        &s,
        json!({"event":"plan-approved","planCommit":"1".repeat(40)}),
    );
    let reply = s.done();
    assert_eq!(reply["step"], "static-checks", "{reply}");
    assert_eq!(
        std::fs::read_to_string(s.top.join(".git/bad-commit-check-runs")).unwrap(),
        "ran\n"
    );
}

#[cfg(unix)]
fn serve_with_temp(s: &Scenario, temp: &std::path::Path) -> adlc_conformance::core::Serve {
    adlc_conformance::core::Serve::start_with_env(
        std::path::Path::new(support::BIN),
        &s.top,
        &[
            ("ADLC_NEXT_STEP_TABLE", "build-steps"),
            ("TMPDIR", temp.to_str().unwrap()),
            (
                "CARGO_TARGET_DIR",
                s.top.join(".git/check-target").to_str().unwrap(),
            ),
            // Exercise the private lock path even when the test runner holds the host lock.
            ("ADLC_NEXT_MACHINE_LOCK", ""),
        ],
    )
    .unwrap()
}

#[cfg(unix)]
fn finish_check(
    serve: &mut adlc_conformance::core::Serve,
    limit: std::time::Duration,
) -> Result<Value, String> {
    serve.ask(
        r#"{"op":"done","session":"builder-scenario","id":"check"}"#,
        limit,
    )
}

#[cfg(unix)]
#[test]
fn two_runs_run_their_build_checks_at_the_same_time() {
    use adlc_paths::quote::shell_quote;
    use std::time::Duration;

    let temp = adlc_conformance::fixture::Scratch::temp("parallel-build");
    let script = temp.join("meet");
    support::write_executable(
        &script,
        r#"#!/bin/sh
: > "$1" || exit 1
remaining=10
while [ "$remaining" -gt 0 ]; do
    [ ! -f "$2" ] || exit 0
    sleep 1
    remaining=$((remaining - 1))
done
echo 'The other build never entered its check.' >&2
exit 1
"#,
        0o755,
    );
    let prepare = |name, peer| {
        let s = Scenario::new(name, false, "Synthetic check-only change");
        s.spec(
            &format!(
                "{} {} {}",
                shell_quote(script.to_str().unwrap()),
                shell_quote(temp.join(name).to_str().unwrap()),
                shell_quote(temp.join(peer).to_str().unwrap()),
            ),
            "git --version",
        );
        s
    };
    let first = prepare("parallel-first", "parallel-second");
    let second = prepare("parallel-second", "parallel-first");
    let mut first_serve = serve_with_temp(&first, &temp);
    let mut second_serve = serve_with_temp(&second, &temp);
    for serve in [&mut first_serve, &mut second_serve] {
        let reply = finish_check(serve, Duration::from_secs(15)).unwrap();
        assert_eq!(reply["step"], "build", "{reply}");
    }
    let replies = std::thread::scope(|scope| {
        let limit = Duration::from_secs(45);
        let first = scope.spawn(move || finish_check(&mut first_serve, limit));
        let second = finish_check(&mut second_serve, limit);
        [first.join().unwrap(), second]
    });
    for reply in replies {
        let reply = reply.unwrap();
        assert_eq!(reply["step"], "static-checks", "{reply}");
    }
}

#[cfg(unix)]
#[test]
fn a_held_old_lock_file_does_not_delay_a_heavy_step() {
    use std::time::Duration;

    let temp = adlc_conformance::fixture::Scratch::temp("held-old-lock");
    let uid = std::process::Command::new("id").arg("-u").output().unwrap();
    assert!(uid.status.success(), "{uid:?}");
    let uid = String::from_utf8(uid.stdout).unwrap();
    let lock =
        std::fs::File::create(temp.join(format!("adlc-next-heavy-step-{}.lock", uid.trim())))
            .unwrap();
    lock.lock().unwrap();

    for (step, required, reason) in [
        ("test-first", true, ""),
        ("build", false, "Synthetic check-only change"),
    ] {
        let mut s = Scenario::new(step, required, reason);
        if !required {
            s.spec("git --version", "git --version");
            assert_eq!(s.done()["step"], "build");
        }
        let reply = finish_check(&mut serve_with_temp(&s, &temp), Duration::from_secs(10))
            .unwrap_or_else(|error| {
                panic!("{step} must answer while the old lock is held: {error}")
            });
        if required {
            assert_refusal(&reply, "not-ready");
            assert_eq!(
                reply["refusal"]["message"],
                "No test file changed since the run started."
            );
        } else {
            assert_eq!(reply["step"], "static-checks", "{reply}");
        }
    }
}

/// A check of `done build` that drives a nested `serve`, as a serve-driven test does.
#[cfg(unix)]
#[test]
fn a_serve_driven_check_gets_its_nested_answer() {
    use adlc_paths::quote::shell_quote;
    use std::time::{Duration, Instant};

    let mut nested = Scenario::new("nested-serve", false, "Synthetic check-only change");
    nested.spec("git --version", "git --version");
    assert_eq!(nested.done()["step"], "build");
    let tools = support::tool_dir("nested-serve-tools");
    let replies = tools.join("nested-replies");
    let script = tools.join("drive-nested-serve");
    support::write_executable(
        &script,
        &format!(
            "#!/bin/sh\ncd {} || exit 9\nexport CARGO_TARGET_DIR=\"$PWD/.git/check-target\"\nlimit=''\ncommand -v timeout >/dev/null 2>&1 && limit='timeout 60'\nprintf '%s\\n' '{{\"op\":\"done\",\"session\":\"builder-scenario\",\"id\":\"nested\",\"replyBudget\":true}}' | $limit {} serve > {}\n",
            shell_quote(nested.top.to_str().unwrap()),
            shell_quote(support::BIN),
            shell_quote(replies.to_str().unwrap()),
        ),
        0o755,
    );
    let mut s = Scenario::new("serve-in-build", false, "Synthetic check-only change");
    s.spec(&shell_quote(script.to_str().unwrap()), "git --version");
    assert_eq!(s.done()["step"], "build");
    let temp = adlc_conformance::fixture::Scratch::temp("nested-serve-build");
    let mut serve = serve_with_temp(&s, &temp);
    let started = Instant::now();
    let outer = finish_check(&mut serve, Duration::from_secs(60)).unwrap();
    let text = std::fs::read_to_string(&replies)
        .unwrap_or_else(|e| panic!("the check did not run the nested serve ({e}): {outer}"));
    let lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(
        lines.iter().all(|line| line.get("waitsFor").is_none()),
        "the nested core waited for the outer core's lock: {text}"
    );
    let reply = lines
        .iter()
        .find(|line| line.get("ok").is_some())
        .unwrap_or_else(|| panic!("the nested serve did not answer: {text}\n{outer}"));
    assert_eq!(reply["id"], "nested", "{reply}");
    assert_eq!(reply["step"], "static-checks", "{reply}");
    assert_eq!(outer["step"], "static-checks", "{outer}");
    assert!(started.elapsed() < Duration::from_secs(60), "{outer}");
}

#[test]
fn turn_end_nudge_says_that_another_hook_does_not_change_the_order() {
    let mut s = Scenario::new("turn-end-hook-order", true, "");
    let reply = s.ask("turn-ended", json!({}));
    let nudge = reply["nudge"].as_str().unwrap_or_else(|| panic!("{reply}"));
    assert!(nudge.contains("The open step is `test-first`."), "{nudge}");
    assert!(
        nudge.contains(
            "The checks at done are the core's own runs, not yours. Owner or project rules about what you run locally do not apply to them and are no reason to delay done."
        ),
        "{nudge}"
    );
    assert!(
        nudge.contains("In this step, commit only the test files you changed, then call done."),
        "{nudge}"
    );
    assert!(
        nudge.contains(adlc_paths::decide::RUN_BRANCH_ORIGIN),
        "{nudge}"
    );
    assert!(nudge.contains("at the certificate step"), "{nudge}");
    assert!(
        nudge.contains(adlc_core::engine::adapter::HOOK_ORDER),
        "{nudge}"
    );
    for step in [
        "plan",
        "questions",
        "plan-approval",
        "premortem",
        "test-first",
    ] {
        assert!(adlc_core::engine::adapter::hook_order_step(step), "{step}");
    }
    for step in ["build", "review", "pull-request", "minimal"] {
        assert!(!adlc_core::engine::adapter::hook_order_step(step), "{step}");
        assert!(
            adlc_core::engine::adapter::hook_order_text(step).is_none(),
            "{step}"
        );
    }
}

#[test]
fn hook_order_text_names_each_steps_commit() {
    for (step, commit) in [
        (
            "plan",
            "commit only the plan files in the run folder when the planner returns",
        ),
        (
            "questions",
            "commit only the plan files in the run folder when the planner returns",
        ),
        ("plan-approval", "after the owner asks for changes"),
        ("premortem", "commit only premortem.json"),
        ("test-first", "commit only the test files you changed"),
    ] {
        let text = adlc_core::engine::adapter::hook_order_text(step).unwrap();
        assert!(
            text.starts_with(adlc_core::engine::adapter::HOOK_ORDER),
            "{step}: {text}"
        );
        assert!(text.contains(commit), "{step}: {text}");
        assert!(
            text.ends_with(adlc_paths::decide::RUN_BRANCH_ORIGIN),
            "{step}: {text}"
        );
    }
}

#[test]
fn commit_packets_name_the_scoped_commit_forms() {
    let scratch = adlc_conformance::target_scratch!("brief-top");
    let top: &std::path::Path = &scratch;
    let ctx = adlc_core::steps::CheckCtx {
        eval: None,
        top,
        run: "T-00000000000000000000000000",
        folder: "T-00000000000000000000000000",
        state_dir: top,
        answers: &[],
        on_done: false,
    };
    let table = adlc_core::steps::build_steps();
    for step in table.steps() {
        let mut texts = vec![step.instruction.to_string()];
        if let Some(dispatch) = step.dispatch {
            texts.push(dispatch(&ctx).unwrap().brief_for(
                ctx.run,
                ctx.folder,
                "Synthetic change",
                &top.join("request.md"),
            ));
        }
        for text in texts {
            for required in [
                "git add -- <paths>",
                "git commit -m \"<message>\" -- <paths>",
                "alone from the repository root",
                "Commit the change, then call done",
            ] {
                assert!(
                    text.contains(required),
                    "{} missing {required}: {text}",
                    step.id
                );
            }
            assert!(
                adlc_core::steps::word_count(&text) <= adlc_core::steps::MAX_INSTRUCTION_WORDS,
                "{text}"
            );
        }
    }
}

#[test]
fn dispatch_briefs_name_the_ticket_and_config_kept_after_test_first() {
    let scratch = adlc_conformance::target_scratch!("brief-top");
    let top: &std::path::Path = &scratch;
    let ctx = adlc_core::steps::CheckCtx {
        eval: None,
        top,
        run: "T-00000000000000000000000000",
        folder: "T-00000000000000000000000000",
        state_dir: top,
        answers: &[],
        on_done: false,
    };
    let table = adlc_core::steps::build_steps();
    for id in ["test-first", "build"] {
        let step = table.steps().iter().find(|step| step.id == id).unwrap();
        let dispatch = step.dispatch.unwrap()(&ctx).unwrap();
        let brief = dispatch.brief_for(
            ctx.run,
            ctx.folder,
            "Synthetic change",
            &top.join("request.md"),
        );
        assert!(
            adlc_core::steps::word_count(&brief) <= adlc_core::steps::MAX_INSTRUCTION_WORDS,
            "{brief}"
        );
        assert!(
            brief.contains(".adlc/config.json and ticket.json"),
            "name the inputs that stay as they are: {brief}"
        );
        assert!(brief.contains("test-first"), "{brief}");
        assert!(!brief.to_lowercase().contains("frozen"), "{brief}");
    }
}

#[test]
fn the_write_list_and_done_agree_on_a_source_file_with_a_test_module() {
    // A test-support crate keeps a schema and its inline tests in one source file.
    const SCHEMA: &str = "crates/vector-support/src/schema.rs";
    const TEXT: &str = "pub const ROWS: usize = 1;\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn rows() {\n        assert_eq!(super::ROWS, 1);\n    }\n}\n";
    let mut s = Scenario::with_files("write-list-and-done-agree", true, "", &[(SCHEMA, TEXT)]);
    let packet = s.ask("next", json!({}));
    assert_eq!(packet["step"], "test-first", "{packet}");

    // The write list holds whole test files only. The schema file is in its own list.
    assert_eq!(
        packet["mayWrite"],
        json!(["**/tests.rs", "**/tests/**/*.rs", "tests/**/*.rs"]),
        "{packet}"
    );
    assert_eq!(packet["mayWriteTestModules"], json!([SCHEMA]), "{packet}");
    assert!(
        packet["instruction"].as_str().unwrap().contains(
            "In a `mayWriteTestModules` file, change only its test modules; done refuses any other change there."
        ),
        "{packet}"
    );
    // The guard still lets the builder reach the test module.
    let guard = s.ask(
        "tool-before",
        json!({"tool":"write","args":{"filePath":SCHEMA,"content":"x"}}),
    );
    assert_eq!(guard["decision"], "allow", "{guard}");

    // A schema row outside the test module: done refuses it and names build.
    std::fs::write(s.top.join(SCHEMA), TEXT.replace("usize = 1;", "usize = 2;")).unwrap();
    let refused = s.done();
    assert_refusal(&refused, "not-ready");
    let message = refused["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains(&format!(
            "test-first changed code outside the #[cfg(test)] modules of `{SCHEMA}`."
        )),
        "{refused}"
    );
    assert!(
        refused["refusal"]["next"].as_str().unwrap().contains(
            "A schema, a protected file or other code that a test needs changes at build."
        ),
        "{refused}"
    );
    assert!(!s.state().join("frozen.json").exists());

    // A change inside the test module is a test change. done accepts the file and goes on
    // to the test command, which must fail first.
    std::fs::write(
        s.top.join(SCHEMA),
        TEXT.replace("fn rows()", "fn two_rows()"),
    )
    .unwrap();
    let inside = s.done();
    assert_refusal(&inside, "not-ready");
    let message = inside["refusal"]["message"].as_str().unwrap();
    assert!(!message.contains("changed code outside"), "{inside}");
    assert!(message.contains("passed; it must fail first"), "{inside}");
}

#[test]
fn test_first_refuses_green_accepts_red_and_build_lets_the_builder_fix_its_test() {
    let mut s = Scenario::new("build-red-green", true, "");
    std::fs::copy(s.top.join("tests/passing.rs"), s.top.join("tests/free.rs")).unwrap();
    s.ask("next", json!({}));
    assert!(!s.state().join("output/test-first").exists());
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("passed; it must fail first"),
        "{reply}"
    );
    let failing = "use shipping::shipping_fee;\n\n#[test]\nfn zero_weight_is_free() {\n    assert_eq!(shipping_fee(0, false), 0);\n}\n";
    std::fs::write(s.top.join("tests/free.rs"), failing).unwrap();
    s.spec("cargo test --offline", &support::file_check("Cargo.toml"));
    let reply = s.done();
    assert_eq!(reply["step"], "build", "{reply}");
    assert!(
        !s.state().join("output/build").exists(),
        "opening a step must not run commands"
    );
    // The builder may fix a test that test-first wrote.
    let allowed = s.ask(
        "tool-before",
        json!({"tool":"write","args":{"filePath":s.top.join("tests/free.rs"),"content":"changed"}}),
    );
    assert_eq!(allowed["decision"], "allow", "{allowed}");
    std::fs::write(
        s.top.join("tests/free.rs"),
        failing.replace("zero_weight_is_free", "zero_weight_ships_free"),
    )
    .unwrap();
    let file = s.top.join("src/lib.rs");
    let implementation = std::fs::read_to_string(&file).unwrap().replace(
        "    if weight_kg > 30 {",
        "    if weight_kg == 0 {\n        return 0;\n    }\n    if weight_kg > 30 {",
    );
    std::fs::write(file, implementation).unwrap();
    assert_eq!(s.done()["step"], "static-checks");
    assert_eq!(s.done()["step"], "mutation");
    assert!(s.done()["step"].is_null());
}

#[test]
fn build_runs_every_done_when_check_itself_and_skip_needs_a_reason() {
    let mut s = Scenario::new("build-checks", false, "  ");
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("tests.skipReason")
    );
    let ticket_path = s.top.join(format!(
        ".adlc/changes/{}/ticket.json",
        adlc_evidence::run_folder::name(&s.run, None)
    ));
    let mut ticket: Value =
        serde_json::from_str(&std::fs::read_to_string(&ticket_path).unwrap()).unwrap();
    ticket["tests"]["skipReason"] = json!("Documentation only");
    std::fs::write(ticket_path, ticket.to_string()).unwrap();
    // This isolated build table starts after approval; approve the repaired plan.
    adlc_packs::test_record::accept_planner_ticket(
        &s.top,
        &adlc_evidence::run_folder::name(&s.run, None),
        &s.state(),
    )
    .unwrap();
    assert_eq!(s.done()["step"], "build");
    assert!(s.state().join("ticket-lock.json").exists());
    s.ask("next", json!({}));
    assert!(!s.state().join("output/build").exists());
    s.spec(
        &support::file_check("FIRST.md"),
        &support::file_check("NOTES.md"),
    );
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("Check 1") && message.contains("Check 2"),
        "all checks must run after a failure: {message}"
    );
    s.spec("cargo test --offline", &support::file_check("NOTES.md"));
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("Check 2") && message.contains("exit code 1"),
        "{message}"
    );
    // A failed done-when check stops the test command from starting.
    assert!(
        message.contains("did not run the test command"),
        "{message}"
    );
    assert!(!s.state().join("output/build/test.log").exists());
    assert!(s.state().join("output/build/check-1.log").exists());
    assert!(s.state().join("output/build/check-2.log").exists());
    std::fs::write(s.top.join("NOTES.md"), "Synthetic notes.\n").unwrap();
    assert_eq!(s.done()["step"], "static-checks");
    assert_eq!(s.done()["step"], "mutation");
    assert!(s.done()["step"].is_null());
}

#[test]
fn build_attempts_other_checks_when_a_program_is_missing() {
    let mut s = Scenario::new(
        "build-missing-program",
        false,
        "Synthetic check-only change",
    );
    assert_eq!(s.done()["step"], "build");
    // Both commands create `checked`; only the Unix case needs `touch`.
    let marker = if cfg!(windows) {
        "git config --file checked fixture.checked true"
    } else {
        "touch checked"
    };
    s.spec("adlc-fixture-no-such-program", marker);
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    assert_eq!(s.ask("status", json!({}))["flail"]["count"], 1);
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("adlc-fixture-no-such-program")
    );
    assert!(
        s.top.join("checked").exists(),
        "a missing program must not stop the remaining checks"
    );
    assert!(s.state().join("output/build/test.log").exists());
}

/// A blocker report at a step where no check refused says nothing blocks the step. The core
/// runs the step's checks as for `done` without `reason`, advances when they pass, and asks the
/// owner nothing (contract §7.2, "Refusals").
#[test]
fn a_report_with_no_refusal_at_the_step_runs_the_checks() {
    let mut s = Scenario::new("blocker-report-checked", false, "Synthetic metadata change");
    let reply = s.ask(
        "done",
        json!({"reason":"Nothing stopped the run; the change and its checks are complete.\n\nDecide: No owner decision is needed."}),
    );
    assert!(
        reply["questions"].as_array().is_none_or(Vec::is_empty),
        "{reply}"
    );
    assert_ne!(reply["step"], "test-first", "{reply}");
    assert_ne!(reply["waitingFor"], "owner", "{reply}");
    let log = std::fs::read_to_string(s.state().join("log.jsonl")).unwrap();
    assert!(
        log.lines().any(|line| {
            let event: Value = serde_json::from_str(line).unwrap();
            event["event"] == "blocker-report" && event["outcome"] == "checked"
        }),
        "{log}"
    );
}

/// With a judge route, the judge sorts a blocker report after a refused check before any owner
/// question (contract §7.2, "Refusals"). `agent-fix` gives the work back to the agent,
/// `owner-needed` asks the owner, and `complete` or no usable answer runs the step's checks.
/// Where the harness names the model of a dispatch, a judge with no usable answer gets one
/// cheap fallback judge.
#[test]
fn the_judge_sorts_a_blocker_report_before_the_owner_sees_it() {
    let report = "The test command cannot reach the package registry.\n\nDecide: give the run a registry token, or stop.";
    let verdict =
        |verdict: &str| json!({"verdict":verdict,"reason":"Synthetic reason."}).to_string();
    // The row, the first reply, the cheap fallback's reply when there is a fallback judge, the
    // logged outcome and the logged `fallback`.
    type Row<'a> = (
        &'a str,
        String,
        Option<String>,
        Option<&'a str>,
        Option<bool>,
    );
    let rows: [Row; 8] = [
        (
            "agent-fix",
            verdict("agent-fix"),
            None,
            Some("agent-fix"),
            None,
        ),
        ("owner-needed", verdict("owner-needed"), None, None, None),
        (
            "complete",
            verdict("complete"),
            None,
            Some("complete"),
            None,
        ),
        ("no answer", String::new(), None, Some("no-verdict"), None),
        (
            "bad answer",
            "retry".to_owned(),
            None,
            Some("no-verdict"),
            None,
        ),
        (
            "cheap agent-fix",
            String::new(),
            Some(verdict("agent-fix")),
            Some("agent-fix"),
            Some(true),
        ),
        (
            "cheap owner-needed",
            "retry".to_owned(),
            Some(verdict("owner-needed")),
            None,
            None,
        ),
        (
            "cheap no answer",
            "retry".to_owned(),
            Some("still not a verdict".to_owned()),
            Some("no-verdict"),
            Some(false),
        ),
    ];
    for (row, reply, cheap, outcome, fallback) in rows {
        let mut s = if cheap.is_some() {
            Scenario::judged_cheap("blocker-judge", true, "Synthetic behaviour change")
        } else {
            Scenario::judged("blocker-judge", true, "Synthetic behaviour change")
        };
        let refused = s.done();
        assert_eq!(refused["ok"], false, "{row}: {refused}");
        let packet = |dispatch: &Value| {
            assert_eq!(
                dispatch["refusal"]["code"], "judge-dispatch",
                "{row}: {dispatch}"
            );
            let brief = dispatch["refusal"]["dispatch"]["brief"].as_str().unwrap();
            let path = brief
                .split_once("Read the file ")
                .and_then(|(_, rest)| rest.split_once(" and follow it."))
                .map(|(path, _)| std::path::PathBuf::from(path))
                .unwrap();
            path.file_stem().unwrap().to_string_lossy().into_owned()
        };
        let dispatch = s.ask("done", json!({"reason":report}));
        let mut replies = json!({packet(&dispatch): reply});
        let mut sorted = s.ask("done", json!({"reason":report,"judgeReplies":replies}));
        if let Some(cheap) = &cheap {
            assert_eq!(
                sorted["refusal"]["dispatch"]["model"], "synthetic/cheap",
                "{row}: {sorted}"
            );
            replies[packet(&sorted)] = json!(cheap);
            sorted = s.ask("done", json!({"reason":report,"judgeReplies":replies}));
        }
        let asked = sorted["questions"]
            .as_array()
            .is_some_and(|questions| !questions.is_empty());
        assert_eq!(asked, outcome.is_none(), "{row}: {sorted}");
        match outcome {
            Some("agent-fix") => {
                assert_eq!(
                    sorted["refusal"]["code"], "blocker-agent-fix",
                    "{row}: {sorted}"
                )
            }
            // The step's own check runs, and it still finds no test.
            Some(_) => assert_eq!(
                sorted["refusal"]["code"], refused["refusal"]["code"],
                "{row}: {sorted}"
            ),
            None => {}
        }
        let log = std::fs::read_to_string(s.state().join("log.jsonl")).unwrap();
        let logged = log.lines().any(|line| {
            let event: Value = serde_json::from_str(line).unwrap();
            event["event"] == "blocker-report"
                && Some(event["outcome"].as_str().unwrap()) == outcome
                && event.get("fallback").and_then(Value::as_bool) == fallback
        });
        assert_eq!(logged, outcome.is_some(), "{row}: {log}");
    }
}
