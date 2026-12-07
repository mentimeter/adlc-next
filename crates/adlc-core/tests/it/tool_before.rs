//! `tool-before` against a real run: the open step decides what the run's
//! whole session tree may write, regardless of its current holder.

use crate::support;

use serde_json::{Value, json};
use support::model::{Call, Model, note_path};

fn tool_before(model: &mut Model, session: &str, parent: Option<&str>, path: &str) -> Value {
    let mut request = json!({
        "session": session,
        "tool": "write",
        "args": { "filePath": path, "content": "x" },
    });
    if let Some(parent) = parent {
        request["parentSession"] = json!(parent);
    }
    model.one(Call::send_with("tool-before", request))
}

/// The root as git prints it, which is the form the core compares against.
fn repository_root(model: &Model) -> String {
    let out = adlc_conformance::test_env::git()
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(&model.repo)
        .output()
        .expect("git is needed for these tests");
    assert!(out.status.success(), "git rev-parse failed");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn a_parent_learned_after_start_guards_its_other_children() {
    let mut model = Model::new("tool-before-late-parent");
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap();
    let state_path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    let before = std::fs::read(&state_path).unwrap();
    let log_before = model.log(run);
    let linked = tool_before(&mut model, "s-1", Some("root"), "src/lib.rs");
    assert_eq!(linked["decision"], "deny", "{linked}");
    for (session, parent) in [
        ("root", None),
        ("sibling", Some("root")),
        ("descendant", Some("sibling")),
    ] {
        let reply = tool_before(&mut model, session, parent, "src/lib.rs");
        assert_eq!(reply["decision"], "deny", "{session}: {reply}");
    }
    assert_eq!(std::fs::read(state_path).unwrap(), before);
    assert_eq!(model.log(run), log_before);
}

#[test]
fn blocked_session_keeps_independent_coverage_from_the_original_holder() {
    let mut model = Model::new("tool-before-blocked-late-parent");
    model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let refused = model.one(Call::send_with(
        "start",
        json!({"session":"other", "request":"Change a different feature"}),
    ));
    assert_eq!(refused["refusal"]["code"], "run-open", "{refused}");
    let holder = tool_before(&mut model, "s-1", Some("root"), "src/lib.rs");
    assert_eq!(holder["decision"], "deny", "{holder}");
    let other = tool_before(&mut model, "other", Some("root"), "src/lib.rs");
    assert_eq!(other["decision"], "deny", "{other}");
    let next = model.one(Call::send_with("next", json!({"session":"other"})));
    assert_eq!(
        next["refusal"]["code"], "resume-confirmation-required",
        "{next}"
    );
}

#[test]
fn a_step_decides_what_the_session_and_its_subagents_may_write() {
    let mut model = Model::new("tool-before-step");
    let started = model.one(Call::send_with("start", json!({ "request": "Add a note" })));
    let run = started["run"].as_str().expect("run id").to_string();
    let inside = note_path(&run, "stub-one");

    let reply = tool_before(&mut model, "s-1", None, &inside);
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["decision"], "allow", "{reply}");

    let reply = tool_before(&mut model, "s-1", None, "src/lib.rs");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["decision"], "deny", "{reply}");
    let (why, next) = (reply["reason"].as_str(), reply["next"].as_str());
    assert!(why.is_some_and(|r| r.contains("src/lib.rs")), "{reply}");
    assert!(next.is_some_and(|n| n.contains(&inside)), "{reply}");

    // A subagent is held to the step of the session that started it.
    let reply = tool_before(&mut model, "child", Some("s-1"), &inside);
    assert_eq!(reply["decision"], "allow", "{reply}");
    let reply = tool_before(&mut model, "child", Some("s-1"), "src/lib.rs");
    assert_eq!(reply["decision"], "deny", "{reply}");

    // So is a subagent of that subagent, which the harness names only by its
    // own parent: the core follows the link it saw on the child's first call.
    let reply = tool_before(&mut model, "grandchild", Some("child"), &inside);
    assert_eq!(reply["decision"], "allow", "{reply}");
    let reply = tool_before(&mut model, "grandchild", Some("child"), "src/lib.rs");
    assert_eq!(reply["decision"], "deny", "{reply}");

    // An absolute path is read against the root of the repository.
    let root = repository_root(&model);
    let absolute = |path: &str| format!("{root}/{path}");
    let reply = tool_before(&mut model, "s-1", None, &absolute(&inside));
    assert_eq!(reply["decision"], "allow", "{reply}");
    let reply = tool_before(&mut model, "s-1", None, &absolute("src/lib.rs"));
    assert_eq!(reply["decision"], "deny", "{reply}");
    let reply = tool_before(&mut model, "s-1", None, &format!("{root}/../elsewhere.txt"));
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert!(
        reply["reason"]
            .as_str()
            .is_some_and(|r| r.contains("outside the repository")),
        "{reply}"
    );

    // Another step has another mayWrite: the second note is outside this one.
    let reply = tool_before(&mut model, "s-1", None, &note_path(&run, "stub-two"));
    assert_eq!(reply["decision"], "deny", "{reply}");

    // The calls changed nothing: the run is still on its first step, and no
    // subagent took it over.
    let status = model.one(Call::send("status"));
    assert_eq!(status["step"], "stub-one", "{status}");
    let adopted = model
        .log(&run)
        .iter()
        .filter(|entry| entry["event"] == "session-adopted")
        .count();
    assert_eq!(adopted, 0, "a tool-before call must not adopt the run");
}

#[test]
fn with_no_active_run_every_write_is_allowed() {
    let mut model = Model::new("tool-before-no-run");
    let reply = tool_before(&mut model, "s-1", None, "src/lib.rs");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["decision"], "allow", "{reply}");
    let reply = tool_before(&mut model, "child", Some("s-1"), "src/lib.rs");
    assert_eq!(reply["decision"], "allow", "{reply}");

    // A run held by one session does not adopt an unrelated session, but its
    // writes are denied while the run is open in this worktree.
    model.one(Call::send_with("start", json!({ "request": "x" })));
    let reply = tool_before(&mut model, "stranger", None, "src/lib.rs");
    assert_outside(&reply);

    tool_before(&mut model, "child", Some("s-1"), "src/lib.rs");
    let adopted = model.one(Call::send_with("next", json!({"session":"child"})));
    assert_eq!(adopted["ok"], true, "{adopted}");
    for (session, parent) in [("stranger", None), ("stranger-child", Some("stranger"))] {
        let reply = tool_before(&mut model, session, parent, "src/lib.rs");
        assert_outside(&reply);
    }
}

/// A denial for a session outside the open run's tree, not one of the run's step rules.
fn assert_outside(reply: &serde_json::Value) {
    assert_eq!(reply["decision"], "deny", "{reply}");
    let reason = reply["reason"].as_str().unwrap_or_default();
    assert!(reason.contains("outside its session tree"), "{reply}");
}

#[test]
fn a_parent_stays_guarded_after_its_subagent_takes_the_run() {
    let mut model = Model::new("tool-before-adopted-parent");
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap();
    let inside = note_path(run, "stub-one");
    tool_before(&mut model, "child", Some("s-1"), &inside);
    let adopted = model.one(Call::send_with("next", json!({"session":"child"})));
    assert_eq!(adopted["ok"], true, "{adopted}");

    let state_path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    let before = std::fs::read(&state_path).unwrap();
    let log_before = model.log(run);
    let reply = tool_before(&mut model, "s-1", None, "src/lib.rs");
    assert_eq!(reply["decision"], "deny", "{reply}");
    let reply = tool_before(&mut model, "s-1", None, &inside);
    assert_eq!(reply["decision"], "allow", "{reply}");
    assert_eq!(std::fs::read(state_path).unwrap(), before);
    assert_eq!(model.log(run), log_before);
}

#[test]
fn adopting_an_older_run_keeps_its_previous_holder_guarded() {
    let mut model = Model::new("tool-before-older-adoption");
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap();
    let state_path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    let mut state: Value = serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    state.as_object_mut().unwrap().remove("sessions");
    std::fs::write(state_path, state.to_string()).unwrap();
    let adopted = model.one(Call::send_with("next", json!({"session":"cli"})));
    assert_eq!(adopted["ok"], true, "{adopted}");
    let reply = tool_before(&mut model, "s-1", None, "src/lib.rs");
    assert_eq!(reply["decision"], "deny", "{reply}");
}

#[test]
fn a_sibling_of_the_holder_is_guarded() {
    let mut model = Model::new("tool-before-adopted-sibling");
    // Learn the holder's ancestors before the run starts in the child.
    tool_before(&mut model, "s-1", Some("root"), "src/lib.rs");
    tool_before(&mut model, "holder", Some("s-1"), "src/lib.rs");
    let started = model.one(Call::send_with(
        "start",
        json!({"session":"holder", "request":"Add a note"}),
    ));
    assert_eq!(started["ok"], true, "{started}");
    for (session, parent) in [
        ("sibling", Some("s-1")),
        ("descendant", Some("sibling")),
        ("root-child", Some("root")),
    ] {
        let reply = tool_before(&mut model, session, parent, "src/lib.rs");
        assert_eq!(reply["decision"], "deny", "{session}: {reply}");
    }
}

#[test]
fn the_run_tree_stays_guarded_while_another_session_holds_it() {
    let mut model = Model::new("tool-before-cli-adoption");
    model.one(Call::send_with("start", json!({"request":"Add a note"})));
    tool_before(&mut model, "child", Some("s-1"), "src/lib.rs");
    let adopted = model.one(Call::send_with("next", json!({"session":"child"})));
    assert_eq!(adopted["ok"], true, "{adopted}");
    let status = model.one(Call::send_with("next", json!({"session":"cli"})));
    assert_eq!(status["ok"], true, "{status}");
    for (session, parent) in [
        ("s-1", None),
        ("child", None),
        ("sibling", Some("s-1")),
        ("grandchild", Some("sibling")),
    ] {
        let reply = tool_before(&mut model, session, parent, "src/lib.rs");
        assert_eq!(reply["decision"], "deny", "{session}: {reply}");
    }
}

#[test]
fn a_finished_run_no_longer_guards_its_tree() {
    let mut model = Model::new("tool-before-finished-tree");
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_string();
    tool_before(&mut model, "child", Some("s-1"), "src/lib.rs");
    let adopted = model.one(Call::send_with("next", json!({"session":"child"})));
    assert_eq!(adopted["ok"], true, "{adopted}");
    let guarded = tool_before(&mut model, "sibling", Some("s-1"), "src/lib.rs");
    assert_eq!(guarded["decision"], "deny", "{guarded}");
    for step in ["stub-one", "stub-two", "stub-three"] {
        model.replay(vec![
            Call::write(note_path(&run, step), "finished\n"),
            Call::send_with("done", json!({"session":"child"})),
        ]);
    }
    let status = model.one(Call::send_with("status", json!({"session":"child"})));
    assert_eq!(status["finished"], true, "{status}");
    for (session, parent) in [
        ("s-1", None),
        ("child", None),
        ("sibling", None),
        ("grandchild", Some("sibling")),
    ] {
        let reply = tool_before(&mut model, session, parent, "src/lib.rs");
        assert_eq!(reply["decision"], "allow", "{session}: {reply}");
    }
}

#[test]
fn a_finished_run_no_longer_governs_its_session() {
    let mut model = Model::new("tool-before-finished");
    let started = model.one(Call::send_with("start", json!({ "request": "x" })));
    let run = started["run"].as_str().expect("run id").to_string();
    let reply = tool_before(&mut model, "s-1", None, "src/lib.rs");
    assert_eq!(reply["decision"], "deny", "{reply}");

    for step in ["stub-one", "stub-two", "stub-three"] {
        model.replay(vec![
            Call::write(note_path(&run, step), "finished\n"),
            Call::send("done"),
        ]);
    }
    let status = model.one(Call::send("status"));
    assert_eq!(status["finished"], true, "{status}");
    let reply = tool_before(&mut model, "s-1", None, "src/lib.rs");
    assert_eq!(reply["decision"], "allow", "{reply}");
}

#[test]
fn a_stopped_run_no_longer_governs_its_session() {
    let mut model = Model::new("tool-before-stopped");
    model.one(Call::send_with("start", json!({ "request": "x" })));
    let reply = tool_before(&mut model, "s-1", None, "src/lib.rs");
    assert_eq!(reply["decision"], "deny", "{reply}");

    // Three refused `done` calls hand the run to the owner, who stops it.
    for _ in 0..3 {
        model.one(Call::send("done"));
    }
    let stopped = model.one(Call::send_with(
        "answer",
        json!({ "question": "handover-stub-one", "text": "stop" }),
    ));
    assert_eq!(stopped["ok"], true, "{stopped}");
    let reply = tool_before(&mut model, "s-1", None, "src/lib.rs");
    assert_eq!(reply["decision"], "allow", "{reply}");
}

#[test]
fn a_stopped_run_no_longer_guards_its_tree() {
    let mut model = Model::new("tool-before-stopped-tree");
    model.one(Call::send_with("start", json!({"request":"Add a note"})));
    tool_before(&mut model, "holder", Some("s-1"), "src/lib.rs");
    let adopted = model.one(Call::send_with("next", json!({"session":"holder"})));
    assert_eq!(adopted["ok"], true, "{adopted}");
    let reply = tool_before(&mut model, "sibling", Some("s-1"), "src/lib.rs");
    assert_eq!(reply["decision"], "deny", "{reply}");
    for _ in 0..3 {
        model.one(Call::send_with("done", json!({"session":"holder"})));
    }
    let stopped = model.one(Call::send_with(
        "answer",
        json!({"session":"holder", "question":"handover-stub-one", "text":"stop"}),
    ));
    assert_eq!(stopped["ok"], true, "{stopped}");
    for (session, parent) in [
        ("s-1", None),
        ("holder", None),
        ("sibling", None),
        ("descendant", Some("sibling")),
    ] {
        let reply = tool_before(&mut model, session, parent, "src/lib.rs");
        assert_eq!(reply["decision"], "allow", "{session}: {reply}");
    }
}

#[test]
fn session_search_does_not_exempt_other_steps_or_sessions() {
    let mut model = Model::new("session-search-settings-scope");
    let args = json!({"code":r#"return await tools.openchamber({"action":"session.list","parameters":{"query":"approval.express"}})"#});
    for start in [false, true] {
        if start {
            let reply = model.one(Call::send_with("start", json!({"request":"Add a note"})));
            assert_eq!(reply["ok"], true, "{reply}");
        }
        for (session, parent) in [("s-1", None), ("child", Some("s-1"))] {
            let reply = model.one(Call::send_with(
                "tool-before",
                json!({
                    "session":session, "parentSession":parent, "tool":"execute", "args":args
                }),
            ));
            assert_eq!(reply["decision"], "deny", "{session}: {reply}");
        }
    }
}

#[test]
fn signing_commands_are_denied_even_with_broad_writes() {
    use adlc_paths::decide::{Decision, StepContext, decide};
    let ctx = StepContext {
        harness: "opencode".into(),
        root: "/repo".into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        frozen: vec![],
        harness_owned: vec![],
        scratchpad: None,
    };
    for command in [
        "adlc-next approve",
        "adlc-next --run T-x approve",
        "sh -c 'adlc-next approve'",
        "git commit-tree -S tree",
        "git update-ref refs/adlc/cert/T-x HEAD",
        "git update-ref --stdin",
    ] {
        assert!(
            matches!(
                decide(&ctx, "bash", &serde_json::json!({"command":command})),
                Decision::Deny { .. }
            ),
            "{command}"
        );
    }
    let Decision::Deny { reason, next } = decide(
        &ctx,
        "bash",
        &serde_json::json!({"command":"adlc-next approve"}),
    ) else {
        panic!("the agent must not run the terminal approval command");
    };
    assert!(reason.contains("reserved for the core"), "{reason}");
    for part in [
        "action approve",
        "id of the plan they approved as question",
        "words verbatim as reply",
        "If the id is stale or you cannot identify the plan, ask for approval of the current plan",
    ] {
        assert!(next.contains(part), "{next}");
    }
    assert!(!next.to_lowercase().contains("terminal"), "{next}");
}

#[test]
fn team_review_skip_is_terminal_only_and_marking_ready_is_step_scoped() {
    use adlc_paths::decide::{Decision, StepContext, decide};
    let mut ctx = StepContext {
        harness: "opencode".into(),
        root: "/repo".into(),
        step: "plan-approval".into(),
        may_write: vec![".adlc/changes/**".into()],
        frozen: vec![],
        harness_owned: vec![],
        scratchpad: None,
    };
    for command in [
        "adlc-next approve --without-team-review",
        "adlc-next approve --waive review",
        "gh pr ready 7",
    ] {
        assert!(matches!(
            decide(&ctx, "bash", &serde_json::json!({"command":command})),
            Decision::Deny { .. }
        ));
    }
    ctx.step = "pull-request".into();
    ctx.may_write.clear();
    // Without a team review draft, `gh pr edit N` keeps the pull-request step's rule.
    for command in [
        "gh pr ready",
        "gh pr edit --body 'Description'",
        "gh pr edit 7 --body 'Description'",
    ] {
        assert!(
            matches!(
                decide(&ctx, "bash", &serde_json::json!({"command":command})),
                Decision::Allow
            ),
            "{command}"
        );
    }
    for command in [
        "gh pr ready 7",
        "gh pr ready --undo",
        "gh pr ready 7 --undo",
    ] {
        assert!(matches!(
            decide(&ctx, "bash", &serde_json::json!({"command":command})),
            Decision::Deny { .. }
        ));
    }
}

/// A model whose personal settings file is a synthetic path outside its repository.
/// The first value keeps the settings folder until the test ends.
fn model_with_settings_outside(
    label: &str,
) -> (
    adlc_conformance::fixture::Scratch,
    Model,
    std::path::PathBuf,
) {
    let home = support::scratch_repo(&format!("{label}-home"));
    let settings = home.join(".config/adlc/settings.json");
    let model = Model::new(label).with_env(vec![(
        "ADLC_NEXT_SETTINGS",
        settings.to_str().unwrap().to_string(),
    )]);
    (home, model, settings)
}

fn shell_before(model: &mut Model, command: &str, workdir: &std::path::Path) -> Value {
    model.one(Call::send_with(
        "tool-before",
        json!({
            "session": "s-1",
            "tool": "bash",
            "args": { "command": command, "workdir": workdir.to_str().unwrap() },
        }),
    ))
}

const SETTINGS_DIRECT_REASON: &str = "Agents must not write the personal settings file directly.";
const SETTINGS_DIRECT_NEXT: &str =
    "Use the `confirm` action with kind `setting`, or ask the owner to change it in a terminal.";
const SETTINGS_UNPROVEN_REASON: &str = "The guard cannot prove that this command leaves the personal settings file alone, so it did not run the command.";
const SETTINGS_UNPROVEN_NEXT: &str = "Do not retry it in another form to get past the guard. Ask the owner to run it in a terminal. To change a setting, use the `confirm` action with kind `setting`.";

#[test]
fn an_unproven_command_is_refused_without_claiming_a_settings_write() {
    let (_home, mut model, settings) = model_with_settings_outside("tool-before-settings-unproven");
    let work = support::scratch_repo("tool-before-settings-unproven-work");
    let sha = "0123456789abcdef0123456789abcdef01234567";
    let clone_and_checkout = format!(
        "git clone --quiet --local example-source isolated-copy && git -C isolated-copy checkout --quiet --detach {sha}"
    );
    // The second case has a folder the guard cannot read, so not every unproven cause is a clone or a Git checkout.
    for command in [
        clone_and_checkout.as_str(),
        "git -C \"$COPY\" rm unrelated.txt",
    ] {
        let args = json!({ "command": command, "workdir": work.to_str().unwrap() });
        assert!(
            adlc_paths::decide::writes_protected_file(&model.repo, &settings, "bash", &args),
            "the scan answer must stay yes: {command}"
        );
        let reply = shell_before(&mut model, command, &work);
        assert_eq!(reply["decision"], "deny", "{command}: {reply}");
        assert_eq!(
            reply["reason"], SETTINGS_UNPROVEN_REASON,
            "{command}: {reply}"
        );
        assert_eq!(reply["next"], SETTINGS_UNPROVEN_NEXT, "{command}: {reply}");
    }
}

#[test]
fn a_git_writer_in_a_plain_scratch_repository_passes_the_settings_guard() {
    let (_home, mut model, settings) = model_with_settings_outside("tool-before-settings-separate");
    let work = support::scratch_repo("tool-before-settings-separate-work");
    for command in [
        "git -C . checkout --quiet -b topic".to_string(),
        format!("git -C '{}' rm --cached unrelated.txt", work.display()),
    ] {
        let reply = shell_before(&mut model, &command, &work);
        assert_eq!(reply["decision"], "allow", "{command}: {reply}");
    }
    // The settings file is in the worktree of this repository, so a checkout there is a direct write.
    let home = settings
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let command = format!("git -C '{}' checkout master", home.display());
    let reply = shell_before(&mut model, &command, &work);
    assert_eq!(reply["decision"], "deny", "{command}: {reply}");
    assert_eq!(
        reply["reason"], SETTINGS_DIRECT_REASON,
        "{command}: {reply}"
    );
    // A filter in the repository config could run a program, so the guard cannot prove the checkout.
    let config = work.join(".git/config");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str("[filter \"x\"]\n\tsmudge = some-program\n");
    std::fs::write(&config, text).unwrap();
    let reply = shell_before(&mut model, "git -C . checkout --quiet -b other", &work);
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert_eq!(reply["reason"], SETTINGS_UNPROVEN_REASON, "{reply}");
}

#[test]
fn a_direct_settings_write_keeps_its_refusal() {
    let (_home, mut model, settings) = model_with_settings_outside("tool-before-settings-direct");
    let work = support::scratch_repo("tool-before-settings-direct-work");
    let path = settings.display();
    for command in [
        format!("echo x > '{path}'"),
        format!("cp seed '{path}'"),
        format!(
            "git -C '{}' rm settings.json",
            settings.parent().unwrap().display()
        ),
    ] {
        let reply = shell_before(&mut model, &command, &work);
        assert_eq!(reply["decision"], "deny", "{command}: {reply}");
        assert_eq!(
            reply["reason"], SETTINGS_DIRECT_REASON,
            "{command}: {reply}"
        );
        assert_eq!(reply["next"], SETTINGS_DIRECT_NEXT, "{command}: {reply}");
    }
    let reply = model.one(Call::send_with(
        "tool-before",
        json!({
            "session": "s-1",
            "tool": "write",
            "args": { "filePath": settings.to_str().unwrap(), "content": "{}" },
        }),
    ));
    assert_eq!(reply["reason"], SETTINGS_DIRECT_REASON, "{reply}");
    assert_eq!(reply["next"], SETTINGS_DIRECT_NEXT, "{reply}");
}

#[test]
fn an_unproven_part_never_hides_a_direct_settings_write() {
    let (_home, mut model, settings) = model_with_settings_outside("tool-before-settings-combined");
    let work = support::scratch_repo("tool-before-settings-combined-work");
    let path = settings.display();
    let sha = "0123456789abcdef0123456789abcdef01234567";
    let unproven = format!(
        "git clone --quiet --local example-source isolated-copy && git -C isolated-copy checkout --quiet --detach {sha}"
    );
    for command in [
        format!("{unproven} && echo x > '{path}'"),
        format!("echo x > '{path}' && {unproven}"),
        format!("{unproven}; cp seed '{path}'"),
        format!("mystery-tool && echo x > '{path}'"),
    ] {
        let reply = shell_before(&mut model, &command, &work);
        assert_eq!(reply["decision"], "deny", "{command}: {reply}");
        assert_eq!(
            reply["reason"], SETTINGS_DIRECT_REASON,
            "{command}: {reply}"
        );
        assert_eq!(reply["next"], SETTINGS_DIRECT_NEXT, "{command}: {reply}");
    }
}

/// A run whose state does not load may govern any caller. The guard, `next`
/// and `start` refuse. They do not read the run as absent.
#[test]
fn a_run_state_that_does_not_load_denies_writes_and_refuses_a_second_start() {
    for (name, damage) in [
        ("truncated", "{"),
        (
            "wrong-type",
            r#"{"run":"RUN","status":"open","open":"text"}"#,
        ),
    ] {
        let mut model = Model::new(&format!("tool-before-damaged-state-{name}"));
        let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
        let run = started["run"].as_str().unwrap().to_string();
        let runs = model.repo.join(".git/adlc-next/runs");
        let before = tool_before(&mut model, "s-1", None, "src/lib.rs");
        assert_eq!(before["decision"], "deny", "{name}: {before}");
        std::fs::write(
            runs.join(&run).join("state.json"),
            damage.replace("RUN", &run),
        )
        .unwrap();

        let guarded = tool_before(&mut model, "s-1", None, "src/lib.rs");
        assert_eq!(guarded["decision"], "deny", "{name}: {guarded}");
        let other = tool_before(&mut model, "another-session", None, "src/lib.rs");
        assert_eq!(other["decision"], "deny", "{name}: {other}");
        let next = model.one(Call::send("next"));
        assert_eq!(
            next["refusal"]["code"], "state-unreadable",
            "{name}: {next}"
        );
        let second = model.one(Call::send_with("start", json!({"request":"Add a note"})));
        assert_eq!(
            second["refusal"]["code"], "state-unreadable",
            "{name}: {second}"
        );
        assert_eq!(std::fs::read_dir(&runs).unwrap().count(), 1, "{name}");
    }
}

/// Start a real run, then make its open index point past the saved step table.
fn run_with_unresolved_open_step(label: &str) -> (Model, String) {
    let mut model = Model::new(label);
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap().to_string();
    let path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["status"], "open", "{state}");
    assert_eq!(
        state["branch"],
        git_for_tool_before(&model, &["branch", "--show-current"])
    );

    // Prove this is an outside session in the run's worktree before damaging the index.
    let before = tool_before(&mut model, "other", None, "src/lib.rs");
    assert_outside(&before);
    assert!(
        before["reason"].as_str().unwrap().contains(&run),
        "{before}"
    );
    state["open"] = json!(9999);
    std::fs::write(path, state.to_string()).unwrap();
    (model, run)
}

fn git_for_tool_before(model: &Model, args: &[&str]) -> String {
    let output = adlc_conformance::test_env::git()
        .current_dir(&model.repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

#[test]
fn an_outside_session_cannot_change_the_guarded_checkout_branch() {
    for unresolved in [false, true] {
        for detached in [false, true] {
            let label = format!("tool-before-branch-change-{unresolved}-{detached}");
            let (mut model, run) = if unresolved {
                run_with_unresolved_open_step(&label)
            } else {
                let mut model = Model::new(&label);
                let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
                assert_eq!(started["ok"], true, "{started}");
                let run = started["run"].as_str().unwrap().to_string();
                (model, run)
            };
            if detached {
                // This represents the owner changing HEAD outside the guard.
                git_for_tool_before(&model, &["checkout", "--quiet", "--detach"]);
                model.replay(vec![Call::Restart {
                    session: "s-1".into(),
                }]);
            }
            let branch = git_for_tool_before(&model, &["branch", "--show-current"]);
            assert_eq!(branch.is_empty(), detached, "{label}");
            let root = repository_root(&model);
            let commands = [
                "git checkout -b unrelated".to_string(),
                "git checkout -B unrelated".to_string(),
                "git checkout --orphan unrelated".to_string(),
                "git checkout --detach".to_string(),
                "git switch -c unrelated".to_string(),
                "git switch -C unrelated".to_string(),
                "git switch --detach".to_string(),
                "git -C . checkout -b unrelated".to_string(),
                format!("git -C '{root}' checkout -B unrelated"),
                "git -C . switch -c unrelated".to_string(),
                format!("git -C '{root}' switch --detach"),
                "git status && git checkout -b unrelated".to_string(),
                "git switch -c unrelated && git status".to_string(),
                "git status; git checkout -B unrelated".to_string(),
                "timeout 30 git checkout -b unrelated".to_string(),
                "timeout --signal=TERM 30 git -C . switch -c unrelated".to_string(),
                "git status && timeout 10 git switch --detach".to_string(),
                "git diff --ext-diff".to_string(),
                "git diff --ext".to_string(),
                "git log --textconv".to_string(),
                "git log --show-signature -1".to_string(),
                "git log -1 --format='%G?'".to_string(),
                "git log -1 --format='%+G?'".to_string(),
                "git log -1 --format='%+%G?'".to_string(),
                "git for-each-ref --format='%(signature:grade)' refs/heads".to_string(),
                "git for-each-ref --sort=version:signature:grade refs/heads".to_string(),
                "git diff \"$DIFF_OPTION\"".to_string(),
                "git status && git diff --ext-diff".to_string(),
                "git status && git diff \"$DIFF_OPTION\"".to_string(),
            ];
            for (session, parent) in [("other", None), ("other-child", Some("other"))] {
                for command in &commands {
                    let reply = model.one(Call::send_with(
                        "tool-before",
                        json!({"session":session,"parentSession":parent,"tool":"bash",
                            "args":{"command":command}}),
                    ));
                    assert_eq!(
                        reply["decision"], "deny",
                        "{label} {session} {command}: {reply}"
                    );
                    let reason = reply["reason"].as_str().unwrap_or_default();
                    assert!(reason.contains(&run), "{label} {command}: {reply}");
                    if unresolved {
                        assert!(reason.contains("open step cannot be read"), "{reply}");
                    } else {
                        assert_outside(&reply);
                    }
                }
                for command in [
                    "git status --short",
                    "git branch --show-current",
                    "git log -1 --oneline",
                    "git diff",
                    "git -C . status --short",
                    "git status && git branch --show-current",
                    "timeout 10 git status --short",
                ] {
                    let reply = model.one(Call::send_with(
                        "tool-before",
                        json!({"session":session,"parentSession":parent,"tool":"bash",
                            "args":{"command":command}}),
                    ));
                    assert_eq!(
                        reply["decision"], "allow",
                        "{label} {session} {command}: {reply}"
                    );
                }
            }
            // The denied commands were only submitted to the guard, never run.
            assert_eq!(
                git_for_tool_before(&model, &["branch", "--show-current"]),
                branch
            );
        }
    }
}

#[test]
fn a_separate_worktree_remains_writable_with_an_outside_run() {
    use adlc_conformance::core::Serve;
    use std::time::Duration;

    for unresolved in [false, true] {
        let label = format!("tool-before-other-worktree-{unresolved}");
        let (mut model, _) = if unresolved {
            run_with_unresolved_open_step(&label)
        } else {
            let mut model = Model::new(&label);
            let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
            assert_eq!(started["ok"], true, "{started}");
            let run = started["run"].as_str().unwrap().to_string();
            (model, run)
        };
        let scratch = adlc_conformance::fixture::Scratch::temp(&label);
        let other = scratch.join("other");
        let output = adlc_conformance::test_env::git()
            .current_dir(&model.repo)
            .args(["worktree", "add", "--quiet", "-b", "other-work"])
            .arg(&other)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let guarded = tool_before(&mut model, "other", None, "src/lib.rs");
        assert_eq!(guarded["decision"], "deny", "{label}: {guarded}");

        let settings = model.repo.join(".git/personal/settings.json");
        let mut serve = Serve::start_with_env(
            std::path::Path::new(support::BIN),
            &other,
            &[
                ("ADLC_NEXT_STEP_TABLE", "stubs"),
                ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
            ],
        )
        .unwrap();
        for (tool, args) in [
            ("write", json!({"filePath":"src/lib.rs","content":"x"})),
            ("bash", json!({"command":"git checkout -b independent"})),
            ("bash", json!({"command":"git -C . switch -c independent"})),
        ] {
            let reply = serve.ask(
                &json!({"id":"guard","op":"tool-before","session":"other","tool":tool,"args":args}).to_string(),
                Duration::from_secs(30),
            ).unwrap();
            assert_eq!(reply["decision"], "allow", "{label} {tool} {args}: {reply}");
        }
    }
}

#[test]
fn an_outside_run_with_an_unresolved_open_step_still_guards_writes() {
    for detached in [false, true] {
        let label = if detached { "detached" } else { "matching" };
        let (mut model, run) =
            run_with_unresolved_open_step(&format!("tool-before-unresolved-{label}"));
        if detached {
            git_for_tool_before(&model, &["checkout", "--quiet", "--detach"]);
            assert_eq!(
                git_for_tool_before(&model, &["branch", "--show-current"]),
                ""
            );
            model.replay(vec![Call::Restart {
                session: "s-1".into(),
            }]);
        }

        assert_unresolved_outside_run(&mut model, &run, label);
    }
}

fn assert_unresolved_outside_run(model: &mut Model, run: &str, label: &str) {
    for (session, parent) in [("other", None), ("other-child", Some("other"))] {
        for (tool, args) in [
            ("read", json!({"filePath":"README.md"})),
            ("grep", json!({"pattern":"note"})),
            ("glob", json!({"pattern":"**/*.rs"})),
            ("bash", json!({"command":"git status"})),
            ("adlc_next", json!({"action":"next"})),
            (
                "question",
                json!({"questions":[{"question":"Which format?"}]}),
            ),
        ] {
            let reply = model.one(Call::send_with(
                "tool-before",
                json!({"session":session,"parentSession":parent,"tool":tool,"args":args}),
            ));
            assert_eq!(
                reply["decision"], "allow",
                "{label} {session} {tool}: {reply}"
            );
        }
        for (tool, args) in [
            ("write", json!({"filePath":"src/lib.rs","content":"x"})),
            (
                "edit",
                json!({"filePath":"README.md","oldString":"a","newString":"b"}),
            ),
            ("bash", json!({"command":"echo x > notes.txt"})),
            ("bash", json!({"command":"some-tool --fix"})),
        ] {
            let reply = model.one(Call::send_with(
                "tool-before",
                json!({"session":session,"parentSession":parent,"tool":tool,"args":args}),
            ));
            assert_eq!(
                reply["decision"], "deny",
                "{label} {session} {tool}: {reply}"
            );
            let reason = reply["reason"].as_str().unwrap_or_default();
            assert!(reason.contains(run), "{label} {session}: {reply}");
            assert!(
                reason.contains("open step cannot be read"),
                "{label} {session}: {reply}"
            );
            let next = reply["next"].as_str().unwrap_or_default();
            assert!(
                next.contains(&format!("adlc-next stop --run {run}")),
                "{reply}"
            );
            assert!(next.contains("another worktree"), "{reply}");
        }

        // A separate eval boundary must still deny, rather than being treated as a read.
        let boundary = model.one(Call::send_with(
            "tool-before",
            json!({"session":session,"parentSession":parent,"tool":"bash",
                "args":{"command":"ADLC_NEXT_EVAL=/outside/config adlc-next next"}}),
        ));
        assert_eq!(
            boundary["decision"], "deny",
            "{label} {session}: {boundary}"
        );
        assert!(
            boundary["reason"]
                .as_str()
                .unwrap_or_default()
                .contains("Eval mode is set only"),
            "{label} {session}: {boundary}"
        );
    }

    // An unresolved step still fails closed for a member of the run.
    let holder = tool_before(model, "s-1", None, "src/lib.rs");
    assert_eq!(holder["decision"], "deny", "{label}: {holder}");
    assert!(
        holder["reason"].as_str().unwrap_or_default().contains(run),
        "{holder}"
    );
}

#[test]
fn an_outside_run_with_an_incompatible_binding_does_not_name_a_guessed_step() {
    for damage in [
        "table",
        "changed-passed",
        "missing-table",
        "newer-writer",
        "bad-writer",
    ] {
        let mut model = Model::new(&format!("tool-before-outside-binding-{damage}"));
        let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
        let run = started["run"].as_str().unwrap().to_owned();
        let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
        let table_path = dir.join("step-table.json");
        let state_path = dir.join("state.json");
        let mut table: Value =
            serde_json::from_slice(&std::fs::read(&table_path).unwrap()).unwrap();
        let mut state: Value =
            serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
        assert_eq!(state["open"], 0);
        match damage {
            "table" => {
                // The current table's index is valid but its step is not the saved one.
                table["steps"][0] = json!("different-step");
                std::fs::write(&table_path, table.to_string()).unwrap();
            }
            "changed-passed" => {
                state["open"] = json!(1);
                table["binds"]["stub-one"] = json!("an older note file");
                std::fs::write(&state_path, state.to_string()).unwrap();
                std::fs::write(&table_path, table.to_string()).unwrap();
            }
            "missing-table" => std::fs::remove_file(&table_path).unwrap(),
            "newer-writer" => {
                state["writer"] = json!({"version":"999.0.0", "build":"999.0.0+synthetic"});
                std::fs::write(&state_path, state.to_string()).unwrap();
            }
            "bad-writer" => {
                state["writer"] = json!("invalid");
                std::fs::write(&state_path, state.to_string()).unwrap();
            }
            _ => unreachable!(),
        }
        let state_before = std::fs::read(&state_path).unwrap();
        let table_before = std::fs::read(&table_path).ok();
        let log_before = model.log(&run);

        let read = model.one(Call::send_with(
            "tool-before",
            json!({"session":"other", "tool":"read", "args":{"filePath":"README.md"}}),
        ));
        assert_eq!(read["decision"], "allow", "{damage}: {read}");
        let write = tool_before(&mut model, "other", None, "src/lib.rs");
        assert_eq!(write["decision"], "deny", "{damage}: {write}");
        let reason = write["reason"].as_str().unwrap();
        assert!(reason.contains(&run), "{damage}: {write}");
        assert!(
            reason.contains("open step cannot be read"),
            "{damage}: {write}"
        );
        assert!(!reason.contains("stub-one"), "{damage}: {write}");
        assert!(!reason.contains("stub-two"), "{damage}: {write}");
        let next = write["next"].as_str().unwrap();
        assert!(
            next.contains(&format!("adlc-next stop --run {run}")),
            "{write}"
        );
        assert!(next.contains("another worktree"), "{write}");
        if damage == "newer-writer" {
            assert!(next.contains("same or a newer core"), "{write}");
        }
        assert_eq!(
            std::fs::read(&state_path).unwrap(),
            state_before,
            "{damage}"
        );
        assert_eq!(std::fs::read(&table_path).ok(), table_before, "{damage}");
        assert_eq!(model.log(&run), log_before, "{damage}");

        let holder = tool_before(&mut model, "s-1", None, "src/lib.rs");
        assert_eq!(holder["decision"], "deny", "{damage}: {holder}");
        let reason = holder["reason"].as_str().unwrap();
        let expected = match damage {
            "table" | "changed-passed" => "step table differs",
            "missing-table" => "no recorded step table",
            "newer-writer" => "newer than this adlc-next",
            "bad-writer" => "not a core build",
            _ => unreachable!(),
        };
        assert!(reason.contains(expected), "{damage}: {holder}");
        assert_eq!(
            std::fs::read(&state_path).unwrap(),
            state_before,
            "{damage}"
        );
        assert_eq!(std::fs::read(&table_path).ok(), table_before, "{damage}");
        assert_eq!(model.log(&run), log_before, "{damage}");
    }
}

#[test]
fn a_carry_compatible_outside_binding_is_read_without_moving_the_run() {
    let mut model = Model::new("tool-before-outside-compatible-carry");
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let table_path = dir.join("step-table.json");
    let state_path = dir.join("state.json");
    let table: Value = serde_json::from_slice(&std::fs::read(&table_path).unwrap()).unwrap();
    let older = json!({"name":"stubs", "steps":["stub-one"],
        "binds":{"stub-one":table["binds"]["stub-one"]}});
    std::fs::write(&table_path, older.to_string()).unwrap();
    let table_before = std::fs::read(&table_path).unwrap();
    let state_before = std::fs::read(&state_path).unwrap();
    let log_before = model.log(&run);

    let read = model.one(Call::send_with(
        "tool-before",
        json!({"session":"other", "tool":"read", "args":{"filePath":"README.md"}}),
    ));
    assert_eq!(read["decision"], "allow", "{read}");
    let write = tool_before(&mut model, "other", None, "src/lib.rs");
    assert_outside(&write);
    assert!(
        write["reason"].as_str().unwrap().contains("stub-one"),
        "{write}"
    );
    assert_eq!(std::fs::read(table_path).unwrap(), table_before);
    assert_eq!(std::fs::read(state_path).unwrap(), state_before);
    assert_eq!(model.log(&run), log_before);
}

#[test]
fn a_carry_cannot_verify_an_open_step_absent_from_the_saved_table() {
    let mut model = Model::new("tool-before-outside-carry-missing-open");
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let table_path = dir.join("step-table.json");
    let state_path = dir.join("state.json");
    let table: Value = serde_json::from_slice(&std::fs::read(&table_path).unwrap()).unwrap();
    let older = json!({"name":"stubs", "steps":["stub-one"],
        "binds":{"stub-one":table["binds"]["stub-one"]}});
    std::fs::write(&table_path, older.to_string()).unwrap();
    let mut state: Value = serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    state["open"] = json!(1);
    std::fs::write(&state_path, state.to_string()).unwrap();
    let table_before = std::fs::read(&table_path).unwrap();
    let state_before = std::fs::read(&state_path).unwrap();
    let log_before = model.log(&run);

    let write = tool_before(&mut model, "other", None, "src/lib.rs");
    assert_eq!(write["decision"], "deny", "{write}");
    assert!(
        write["reason"]
            .as_str()
            .unwrap()
            .contains("open step cannot be read"),
        "{write}"
    );
    assert_eq!(std::fs::read(table_path).unwrap(), table_before);
    assert_eq!(std::fs::read(state_path).unwrap(), state_before);
    assert_eq!(model.log(&run), log_before);
}

#[test]
fn a_signal_driven_outside_run_without_signals_still_guards_writes() {
    use adlc_models::stub::{Response, Stub};

    let answer = json!({"verdicts": [
        {"signal":"behavior-change", "verdict":"none", "reason":"docs"},
        {"signal":"unclear-request", "verdict":"none", "reason":"clear"}
    ]});
    let judge = Stub::start(vec![Response::json(
        200,
        json!({
            "model":"synthetic/judge",
            "choices":[{"message":{"content":answer.to_string()}}],
            "usage":{"prompt_tokens":1,"completion_tokens":1}
        }),
    )]);
    let mut model = Model::signal_driven("tool-before-missing-signals").with_env(vec![
        (adlc_models::GatewayProvider::BASE_ENV, judge.url()),
        (adlc_models::ApiKey::ENV, ["synthetic", "key"].join("-")),
    ]);
    git_for_tool_before(&model, &["add", "--", ".adlc/config.json"]);
    git_for_tool_before(
        &model,
        &["commit", "--quiet", "--no-gpg-sign", "-m", "Config"],
    );
    let started = model.one(Call::send_with("start", json!({"request":"Update docs"})));
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap().to_string();
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let state: Value =
        serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
    assert_eq!(state["status"], "open", "{state}");
    assert_eq!(
        state["branch"],
        git_for_tool_before(&model, &["branch", "--show-current"])
    );
    assert!(dir.join("signals.json").is_file());
    let before = tool_before(&mut model, "other", None, "src/lib.rs");
    assert_outside(&before);
    std::fs::remove_file(dir.join("signals.json")).unwrap();
    assert_unresolved_outside_run(&mut model, &run, "missing signals, matching branch");

    git_for_tool_before(&model, &["checkout", "--quiet", "--detach"]);
    assert_eq!(
        git_for_tool_before(&model, &["branch", "--show-current"]),
        ""
    );
    model.replay(vec![Call::Restart {
        session: "s-1".into(),
    }]);
    assert_unresolved_outside_run(&mut model, &run, "missing signals, detached");
}

#[test]
fn an_unresolved_open_step_on_another_branch_does_not_block_outside_work() {
    let (mut model, _) = run_with_unresolved_open_step("tool-before-unresolved-other-branch");
    git_for_tool_before(&model, &["checkout", "--quiet", "-b", "other-work"]);
    assert_eq!(
        git_for_tool_before(&model, &["branch", "--show-current"]),
        "other-work"
    );
    model.replay(vec![Call::Restart {
        session: "s-1".into(),
    }]);
    for (session, parent) in [("other", None), ("other-child", Some("other"))] {
        let reply = tool_before(&mut model, session, parent, "src/lib.rs");
        assert_eq!(reply["decision"], "allow", "{session}: {reply}");
    }
}

/// A closed run that an older core saved in another shape governs no call.
#[test]
fn a_closed_run_state_that_does_not_load_does_not_block_other_work() {
    let mut model = Model::new("tool-before-damaged-closed-state");
    let runs = model.repo.join(".git/adlc-next/runs");
    let old = runs.join("T-00000000000000000000000000");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(
        old.join("state.json"),
        r#"{"status":"finished","open":"text"}"#,
    )
    .unwrap();
    // A folder without a state file is the leftover of a refused start.
    std::fs::create_dir_all(runs.join("T-00000000000000000000000001")).unwrap();

    let reply = tool_before(&mut model, "s-1", None, "src/lib.rs");
    assert_eq!(reply["decision"], "allow", "{reply}");
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    assert!(started["run"].is_string(), "{started}");
}

/// The guard uses the scratchpad only where it checks real places on disk.
#[cfg(unix)]
#[test]
fn the_harness_scratchpad_takes_plain_notes_but_no_escapes() {
    let mut model = Model::new("tool-before-scratchpad");
    model.one(Call::send_with("start", json!({ "request": "Add a note" })));
    let guard = adlc_conformance::fixture::Scratch::temp("tool-before-scratchpad");
    let elsewhere = adlc_conformance::fixture::Scratch::temp("tool-before-elsewhere");
    let pad = std::fs::canonicalize(&*guard).unwrap();
    let mut write = |path: &str, scratchpad: Value| {
        model.one(Call::send_with(
            "tool-before",
            json!({
                "session": "s-1",
                "tool": "write",
                "args": { "filePath": path, "content": "x" },
                "scratchpad": scratchpad,
            }),
        ))
    };
    let folder = pad.to_string_lossy().into_owned();
    let notes = pad.join("notes.md").to_string_lossy().into_owned();
    let reply = write(&notes, json!(folder));
    assert_eq!(reply["decision"], "allow", "{reply}");
    // Without the harness's folder, the same write is outside the repository.
    let reply = write(&notes, Value::Null);
    assert_eq!(reply["decision"], "deny", "{reply}");
    // A link out of the folder keeps the denial.
    std::os::unix::fs::symlink(&*elsewhere, pad.join("out")).unwrap();
    let out = pad.join("out/notes.md").to_string_lossy().into_owned();
    let reply = write(&out, json!(folder));
    assert_eq!(reply["decision"], "deny", "{reply}");
    let reply = write(&notes, json!(7));
    assert_eq!(reply["ok"], false, "{reply}");
}
