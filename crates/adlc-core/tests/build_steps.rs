#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod evidence_support;
mod support;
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
            "A builder is already running for build. Do not dispatch it again. Wait for it to return, then call next."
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
    assert_eq!(
        builder_request(&engine, "child-builder", "done")["step"],
        "build"
    );
    let main = builder_request(&engine, "builder-scenario", "next");
    assert_eq!(main["step"], "build", "{main}");
    assert_builder_dispatch_wait(&main, false);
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
    let ticket_path = s.top.join(format!(".adlc/changes/{}/ticket.json", s.run));
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&ticket_path).unwrap()).unwrap();
    ticket["decisions"] = json!([]);
    std::fs::write(ticket_path, ticket.to_string()).unwrap();
    adlc_packs::freeze::accept_planner_ticket(&s.top, &s.run, &s.state()).unwrap();
    let state = s.state();
    let ctx = adlc_core::steps::CheckCtx {
        eval: None,
        top: &s.top,
        run: &s.run,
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
fn build_refuses_a_check_changed_after_approval_contract() {
    let mut s = Scenario::new("build-frozen-check", false, "Synthetic check-only change");
    evidence_support::write_executable(
        &s.top.join("record"),
        "#!/bin/sh\nprintf 'ran\\n' >> .git/frozen-check-runs\n",
        0o755,
    );
    s.spec("./record", "git --version");
    // The approval names the plan commit that holds the approved checks.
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
    let mut log = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(s.state().join("log.jsonl"))
        .unwrap();
    std::io::Write::write_all(
        &mut log,
        format!(
            "{}\n",
            json!({"event":"plan-approved","planCommit":plan_commit})
        )
        .as_bytes(),
    )
    .unwrap();
    s.spec("./record", "git --help");
    assert_eq!(s.done()["step"], "build");
    let reply = s.done();
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(
            "Check 2 changed after the owner approved the plan. The approved check is `git --version`."
        ),
        "{reply}"
    );
    let next = reply["refusal"]["next"].as_str().unwrap_or_default();
    assert!(
        next.contains("Restore Check 2: `git --version` under ### Checks in the Appendix"),
        "{reply}"
    );
    assert!(
        !s.top.join(".git/frozen-check-runs").exists(),
        "no check may run"
    );

    s.spec("./record", "git --version");
    let reply = s.done();
    assert_eq!(reply["step"], "static-checks", "{reply}");
    assert_eq!(
        std::fs::read_to_string(s.top.join(".git/frozen-check-runs")).unwrap(),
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
fn build_refuses_a_check_script_changed_after_approval_contract() {
    let mut s = Scenario::new("build-frozen-script", false, "Synthetic check-only change");
    let script = "#!/bin/sh\nprintf 'ran\\n' >> .git/frozen-script-runs\n";
    std::fs::create_dir_all(s.top.join("scripts")).unwrap();
    std::fs::write(s.top.join("scripts/check.sh"), script).unwrap();
    s.spec("sh scripts/check.sh", "git --version");
    approve_at_head(&s);
    std::fs::write(s.top.join("scripts/check.sh"), "#!/bin/sh\nexit 0\n").unwrap();
    assert_eq!(s.done()["step"], "build");
    let reply = s.done();
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(
            "Check 1 runs `scripts/check.sh`, which changed after the owner approved the plan."
        ),
        "{reply}"
    );
    let next = reply["refusal"]["next"].as_str().unwrap_or_default();
    assert!(
        next.contains("Restore `scripts/check.sh` with `git checkout "),
        "{reply}"
    );
    assert!(
        !s.top.join(".git/frozen-script-runs").exists(),
        "no check may run"
    );

    std::fs::remove_file(s.top.join("scripts/check.sh")).unwrap();
    let reply = s.done();
    let message = reply["refusal"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(
            "Check 1 runs `scripts/check.sh`, which was removed after the owner approved the plan."
        ),
        "{reply}"
    );

    std::fs::write(s.top.join("scripts/check.sh"), script).unwrap();
    let reply = s.done();
    assert_eq!(reply["step"], "static-checks", "{reply}");
    assert_eq!(
        std::fs::read_to_string(s.top.join(".git/frozen-script-runs")).unwrap(),
        "ran\n"
    );
}

#[cfg(unix)]
#[test]
fn build_refuses_a_check_script_added_after_approval_contract() {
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
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(
            "Check 1 runs `scripts/new.sh`, which was added after the owner approved the plan."
        ),
        "{reply}"
    );
    assert!(
        !s.top.join(".git/added-script-runs").exists(),
        "no check may run"
    );
}

#[cfg(unix)]
#[test]
fn build_refuses_a_check_whose_files_the_core_cannot_name_contract() {
    let mut s = Scenario::new("build-unnamed-script", false, "Synthetic check-only change");
    s.spec("sh -s", "git --version");
    approve_at_head(&s);
    assert_eq!(s.done()["step"], "build");
    let reply = s.done();
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("Check 1 runs a file that the core cannot name"),
        "{reply}"
    );
    let next = reply["refusal"]["next"].as_str().unwrap_or_default();
    assert!(
        next.contains("Ask the owner to approve the plan again with Check 1 rewritten"),
        "{reply}"
    );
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
fn build_refuses_an_unreadable_plan_commit_contract() {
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
    let head = adlc_conformance::test_env::git()
        .args(["rev-parse", "HEAD"])
        .current_dir(&s.top)
        .output()
        .unwrap();
    let head = String::from_utf8(head.stdout).unwrap().trim().to_string();
    assert_eq!(s.done()["step"], "build");
    for (commit, reason) in [
        ("1".repeat(40), "git cannot find it"),
        // The fixture commit has no spec.md for this run.
        (head, "git cannot find it"),
    ] {
        log_approval(&s, json!({"event":"plan-approved","planCommit":commit}));
        let reply = s.done();
        let message = reply["refusal"]["message"].as_str().unwrap_or_default();
        assert!(
            message.contains(&format!(
                "Cannot read spec.md at the approved plan commit {commit}: {reason}."
            )),
            "{reply}"
        );
        assert!(!s.top.join(".git/bad-commit-check-runs").exists());
    }
}

#[cfg(unix)]
#[test]
fn test_first_takes_no_machine_lock() {
    use adlc_conformance::core::Serve;
    use std::{path::Path, time::Duration};

    let s = Scenario::new("test-first-no-machine-lock", true, "");
    let temp = adlc_conformance::fixture::Scratch::temp("test-first-no-machine-lock");
    let lock = std::fs::File::create(temp.join("adlc-next-heavy-step.lock")).unwrap();
    lock.lock().unwrap();
    let mut serve = Serve::start_with_env(
        Path::new(support::BIN),
        &s.top,
        &[
            ("ADLC_NEXT_STEP_TABLE", "build-steps"),
            ("TMPDIR", temp.to_str().unwrap()),
        ],
    )
    .unwrap();
    // No changed test: this refuses without running a build, even while locked.
    let reply = serve.ask(
        &json!({"op":"done","session":"builder-scenario","id":"held-lock"}).to_string(),
        Duration::from_secs(2),
    );
    drop(lock);
    drop(serve);
    let reply = reply.expect("test-first must answer while the machine lock is held");
    assert_refusal(&reply, "not-ready");
    assert_eq!(
        reply["refusal"]["message"],
        "No test file changed since the run started."
    );
}

/// A check of `done build` that drives a nested `serve`, as a serve-driven test does.
/// The outer core holds the machine-wide lock for the whole check, so a nested core
/// that waited for it would never answer.
#[cfg(unix)]
#[test]
fn a_serve_driven_check_does_not_deadlock_on_the_machine_lock() {
    let mut nested = Scenario::new("nested-serve", false, "Synthetic check-only change");
    nested.spec("git --version", "git --version");
    assert_eq!(nested.done()["step"], "build");
    let tools = support::tool_dir("nested-serve-tools");
    let replies = tools.join("nested-replies");
    let script = tools.join("drive-nested-serve");
    // Without a fix the nested wait lasts 30 minutes; `timeout` keeps the test bounded.
    support::write_executable(
        &script,
        &format!(
            "#!/bin/sh\ncd '{}' || exit 9\nlimit=''\ncommand -v timeout >/dev/null 2>&1 && limit='timeout 60'\nprintf '%s\\n' '{{\"op\":\"done\",\"session\":\"builder-scenario\",\"id\":\"nested\"}}' | $limit '{}' serve > '{}'\n",
            nested.top.display(),
            support::BIN,
            replies.display()
        ),
        0o755,
    );
    let mut s = Scenario::new("serve-in-build", false, "Synthetic check-only change");
    s.spec(script.to_str().unwrap(), "git --version");
    assert_eq!(s.done()["step"], "build");
    let started = std::time::Instant::now();
    let outer = s.done();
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
    assert!(
        started.elapsed() < std::time::Duration::from_secs(60),
        "{outer}"
    );
}

/// A core that a check's command started runs under the outer core's lock: it
/// answers at once even while the lock file in its TMPDIR is held.
#[cfg(unix)]
#[test]
fn a_core_started_by_a_check_takes_no_machine_lock() {
    use adlc_conformance::core::Serve;
    use std::{path::Path, time::Duration};

    let mut s = Scenario::new(
        "inherited-machine-lock",
        false,
        "Synthetic check-only change",
    );
    s.spec("git --version", "git --version");
    assert_eq!(s.done()["step"], "build");
    let temp = adlc_conformance::fixture::Scratch::temp("inherited-machine-lock");
    let uid = std::process::Command::new("id").arg("-u").output().unwrap();
    let name = format!(
        "adlc-next-heavy-step-{}.lock",
        String::from_utf8(uid.stdout).unwrap().trim()
    );
    let lock = std::fs::File::create(temp.join(name)).unwrap();
    lock.lock().unwrap();
    let mut serve = Serve::start_with_env(
        Path::new(support::BIN),
        &s.top,
        &[
            ("ADLC_NEXT_STEP_TABLE", "build-steps"),
            ("TMPDIR", temp.to_str().unwrap()),
            (
                adlc_packs::command::MACHINE_LOCK_ENV,
                adlc_packs::command::MACHINE_LOCK_HELD,
            ),
        ],
    )
    .unwrap();
    let reply = serve.ask(
        &json!({"op":"done","session":"builder-scenario","id":"inherited"}).to_string(),
        Duration::from_secs(60),
    );
    drop(lock);
    drop(serve);
    let reply = reply.expect("a nested core must answer while the outer core holds the lock");
    assert!(reply.get("waitsFor").is_none(), "{reply}");
    assert_eq!(reply["id"], "inherited", "{reply}");
    assert!(reply.get("ok").is_some(), "{reply}");
}

#[test]
fn turn_end_nudge_repeats_that_the_done_checks_are_the_cores_own() {
    let mut s = Scenario::new("turn-end-done-checks-note", true, "");
    let reply = s.ask("turn-ended", json!({}));
    let nudge = reply["nudge"].as_str().unwrap_or_else(|| panic!("{reply}"));
    assert!(nudge.contains("The open step is `test-first`."), "{nudge}");
    assert!(
        nudge.contains(
            "The checks at done are the core's own runs, not yours. Owner or project rules about what you run locally do not apply to them and are no reason to delay done."
        ),
        "{nudge}"
    );
}

#[test]
fn turn_end_nudge_says_that_another_hook_does_not_change_the_order() {
    let mut s = Scenario::new("turn-end-hook-order", true, "");
    let reply = s.ask("turn-ended", json!({}));
    let nudge = reply["nudge"].as_str().unwrap_or_else(|| panic!("{reply}"));
    assert!(nudge.contains("The open step is `test-first`."), "{nudge}");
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
fn turn_end_nudge_names_the_step_commit_and_how_the_branch_reaches_origin() {
    let mut s = Scenario::new("turn-end-hook-push", true, "");
    let reply = s.ask("turn-ended", json!({}));
    let nudge = reply["nudge"].as_str().unwrap_or_else(|| panic!("{reply}"));
    assert!(nudge.contains("The open step is `test-first`."), "{nudge}");
    assert!(
        nudge.contains("In this step, commit only the test files you changed, then call done."),
        "{nudge}"
    );
    assert!(
        nudge.contains(adlc_paths::decide::RUN_BRANCH_ORIGIN),
        "{nudge}"
    );
    assert!(nudge.contains("at the certificate step"), "{nudge}");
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
fn dispatch_briefs_name_the_ticket_tests_and_config_frozen_at_test_first() {
    let scratch = adlc_conformance::target_scratch!("brief-top");
    let top: &std::path::Path = &scratch;
    let ctx = adlc_core::steps::CheckCtx {
        eval: None,
        top,
        run: "T-00000000000000000000000000",
        state_dir: top,
        answers: &[],
        on_done: false,
    };
    let table = adlc_core::steps::build_steps();
    for id in ["test-first", "build"] {
        let step = table.steps().iter().find(|step| step.id == id).unwrap();
        let dispatch = step.dispatch.unwrap()(&ctx).unwrap();
        let brief = dispatch.brief_for(ctx.run, "Synthetic change", &top.join("request.md"));
        assert!(
            adlc_core::steps::word_count(&brief) <= adlc_core::steps::MAX_INSTRUCTION_WORDS,
            "{brief}"
        );
        assert!(
            brief.contains("test files, .adlc/config.json and ticket.json")
                || brief.contains("tests, .adlc/config.json and ticket.json"),
            "name every frozen input together: {brief}"
        );
        assert!(
            brief.contains("test-first"),
            "name when the inputs become frozen: {brief}"
        );
        assert!(
            brief.contains("freezes") || brief.contains("frozen"),
            "{brief}"
        );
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
fn test_first_refuses_green_accepts_red_persists_hashes_and_build_refuses_frozen_edits() {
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
    #[cfg(unix)]
    {
        let script = s.top.join("signal");
        evidence_support::write_executable(&script, "#!/bin/sh\nkill -TERM $$\n", 0o755);
        let config = s.top.join(".adlc/config.json");
        let original = std::fs::read(&config).unwrap();
        std::fs::write(&config, r#"{"test":{"command":"./signal"}}"#).unwrap();
        let reply = s.done();
        assert_refusal(&reply, "not-ready");
        assert!(
            reply["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains("Signal"),
            "{reply}"
        );
        std::fs::write(config, original).unwrap();
    }
    let failing = "use shipping::shipping_fee;\n\n#[test]\nfn zero_weight_is_free() {\n    assert_eq!(shipping_fee(0, false), 0);\n}\n";
    std::fs::write(s.top.join("tests/free.rs"), failing).unwrap();
    s.spec("cargo test --offline", &support::file_check("Cargo.toml"));
    let reply = s.done();
    assert_eq!(reply["step"], "build", "{reply}");
    assert!(
        !s.state().join("output/build").exists(),
        "opening a step must not run commands"
    );
    let frozen: Value =
        serde_json::from_str(&std::fs::read_to_string(s.state().join("frozen.json")).unwrap())
            .unwrap();
    for path in [
        "tests/free.rs".to_string(),
        ".adlc/config.json".to_string(),
        format!(".adlc/changes/{}/ticket.json", s.run),
    ] {
        let entry = frozen["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["path"] == path)
            .unwrap();
        assert_eq!(entry["sha256"].as_str().unwrap().len(), 64);
    }
    let denied = s.ask(
        "tool-before",
        json!({"tool":"write","args":{"filePath":s.top.join("tests/free.rs"),"content":"changed"}}),
    );
    assert_eq!(denied["decision"], "deny", "{denied}");
    assert!(
        denied["reason"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("frozen")
    );
    std::fs::write(s.top.join("tests/free.rs"), format!("{failing}// edited\n")).unwrap();
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("tests/free.rs"),
        "{reply}"
    );
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("Frozen test or config"),
        "{reply}"
    );
    assert!(
        !s.state().join("output/build").exists(),
        "drift must refuse before commands run"
    );
    std::fs::write(s.top.join("tests/free.rs"), failing).unwrap();
    let config = s.top.join(".adlc/config.json");
    let original = std::fs::read(&config).unwrap();
    std::fs::write(
        &config,
        json!({"test":{"command":support::file_check("Cargo.toml")}}).to_string(),
    )
    .unwrap();
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains(".adlc/config.json"),
        "{reply}"
    );
    std::fs::write(config, original).unwrap();
    let saved = std::fs::read(s.state().join("frozen.json")).unwrap();
    std::fs::write(s.state().join("frozen.json"), "broken").unwrap();
    let denied = s.ask(
        "tool-before",
        json!({"tool":"write","args":{"filePath":s.top.join("src/lib.rs"),"content":"changed"}}),
    );
    assert_eq!(denied["decision"], "deny", "{denied}");
    assert!(denied["reason"].as_str().unwrap().contains("frozen.json"));
    std::fs::write(s.state().join("frozen.json"), saved).unwrap();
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
    let ticket_path = s.top.join(format!(".adlc/changes/{}/ticket.json", s.run));
    let mut ticket: Value =
        serde_json::from_str(&std::fs::read_to_string(&ticket_path).unwrap()).unwrap();
    ticket["tests"]["skipReason"] = json!("Documentation only");
    std::fs::write(ticket_path, ticket.to_string()).unwrap();
    // This isolated build table starts after approval; approve the repaired plan.
    adlc_packs::freeze::accept_planner_ticket(&s.top, &s.run, &s.state()).unwrap();
    assert_eq!(s.done()["step"], "build");
    let frozen = adlc_packs::freeze::Frozen::load(&s.state())
        .unwrap()
        .expect("skip saves an explicit freeze");
    assert_eq!(frozen.files.len(), 2);
    for path in [
        ".adlc/config.json".to_string(),
        format!(".adlc/changes/{}/ticket.json", s.run),
    ] {
        assert!(
            frozen.files.iter().any(|file| file.path == path),
            "{path} must be frozen"
        );
    }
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
    assert!(s.state().join("output/build/test.log").exists());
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

#[test]
fn deleting_the_freeze_and_weakening_the_test_cannot_finish_build() {
    let mut s = Scenario::new("deleted-freeze", true, "");
    std::fs::write(
        s.top.join("tests/new.rs"),
        "#[test]\nfn missing() {\n    panic!(\"missing behaviour\");\n}\n",
    )
    .unwrap();
    assert_eq!(s.done()["step"], "build");
    s.spec("cargo test --offline", &support::file_check("Cargo.toml"));
    std::fs::remove_file(s.state().join("frozen.json")).unwrap();
    std::fs::write(s.top.join("tests/new.rs"), "#[test]\nfn missing() {}\n").unwrap();
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("frozen.json"),
        "{reply}"
    );
}
