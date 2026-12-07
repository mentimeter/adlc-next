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

    // A run held by one session does not govern an unrelated session.
    model.one(Call::send_with("start", json!({ "request": "x" })));
    let reply = tool_before(&mut model, "stranger", None, "src/lib.rs");
    assert_eq!(reply["decision"], "allow", "{reply}");

    tool_before(&mut model, "child", Some("s-1"), "src/lib.rs");
    let adopted = model.one(Call::send_with("next", json!({"session":"child"})));
    assert_eq!(adopted["ok"], true, "{adopted}");
    for (session, parent) in [("stranger", None), ("stranger-child", Some("stranger"))] {
        let reply = tool_before(&mut model, session, parent, "src/lib.rs");
        assert_eq!(reply["decision"], "allow", "{reply}");
    }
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

/// Commands that change the checkout or run a Git helper. A session outside the run's
/// tree may run all of them: the run guards only its own session tree.
const OUTSIDE_COMMANDS: [&str; 12] = [
    "git pull",
    "git checkout -b unrelated",
    "git checkout --detach",
    "git switch -c unrelated",
    "git switch --detach",
    "git -C . switch -c unrelated",
    "git status && git switch -c unrelated",
    "timeout 30 git checkout -b unrelated",
    "git diff --ext-diff",
    "git log --show-signature -1",
    "echo x > notes.txt",
    "some-tool --fix",
];

fn assert_stranger_is_free(model: &mut Model, label: &str) {
    for (session, parent) in [("other", None), ("other-child", Some("other"))] {
        for command in OUTSIDE_COMMANDS {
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
        for (tool, args) in [
            ("write", json!({"filePath":"src/lib.rs","content":"x"})),
            (
                "edit",
                json!({"filePath":"README.md","oldString":"a","newString":"b"}),
            ),
            ("read", json!({"filePath":"README.md"})),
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
    }
}

#[test]
fn a_session_outside_the_run_tree_writes_and_switches_branches_freely() {
    for unresolved in [false, true] {
        for detached in [false, true] {
            let label = format!("tool-before-stranger-{unresolved}-{detached}");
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
                git_for_tool_before(&model, &["checkout", "--quiet", "--detach"]);
                model.replay(vec![Call::Restart {
                    session: "s-1".into(),
                }]);
            }
            let branch = git_for_tool_before(&model, &["branch", "--show-current"]);
            assert_eq!(branch.is_empty(), detached, "{label}");
            assert_stranger_is_free(&mut model, &label);
            // The commands were only submitted to the guard, never run.
            assert_eq!(
                git_for_tool_before(&model, &["branch", "--show-current"]),
                branch
            );
            // The holder stays guarded, even when its open step cannot be read.
            let holder = tool_before(&mut model, "s-1", None, "src/lib.rs");
            assert_eq!(holder["decision"], "deny", "{label}: {holder}");
            assert!(
                holder["reason"].as_str().unwrap_or_default().contains(&run),
                "{label}: {holder}"
            );
        }
    }
}

#[test]
fn a_signal_driven_run_without_signals_does_not_guard_a_session_outside_it() {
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
    std::fs::remove_file(dir.join("signals.json")).unwrap();

    // A session outside the run writes, pulls and switches branches.
    assert_stranger_is_free(&mut model, "missing signals, matching branch");
    // A member of the run still fails closed.
    let holder = tool_before(&mut model, "s-1", None, "src/lib.rs");
    assert_eq!(holder["decision"], "deny", "{holder}");
    assert!(
        holder["reason"].as_str().unwrap_or_default().contains(&run),
        "{holder}"
    );

    git_for_tool_before(&model, &["checkout", "--quiet", "--detach"]);
    model.replay(vec![Call::Restart {
        session: "s-1".into(),
    }]);
    assert_stranger_is_free(&mut model, "missing signals, detached");
    let holder = tool_before(&mut model, "s-1", None, "src/lib.rs");
    assert_eq!(holder["decision"], "deny", "{holder}");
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

/// OpenCode names no scratchpad, so the core names a folder for a session that a run
/// governs. A session that no run governs gets none, and so makes no folder.
#[cfg(unix)]
#[test]
fn the_core_names_a_scratch_folder_for_a_governed_session() {
    let mut model = Model::new("tool-before-core-scratch");
    let session = "s-core-scratch";
    // The core makes the folder only for a governed session, so remove any earlier one.
    let folder = adlc_core::core_scratch::folder(session, &[]).expect("a temp folder");
    let _ = std::fs::remove_dir(&folder);
    let reply = tool_before(&mut model, session, None, "/nonexistent-elsewhere/x.md");
    assert_eq!(reply["decision"], "allow", "{reply}");
    assert!(!std::path::Path::new(&folder).exists());
    model.one(Call::send_with(
        "start",
        json!({ "session": session, "request": "Add a note" }),
    ));
    let notes = format!("{folder}/notes.md");
    let reply = tool_before(&mut model, session, None, &notes);
    assert_eq!(reply["decision"], "allow", "{reply}");
    assert!(std::path::Path::new(&folder).is_dir());
    // A link out of the folder, a `..` part and another place keep the denial.
    let other = adlc_conformance::fixture::Scratch::temp("tool-before-core-scratch-out");
    std::os::unix::fs::symlink(&*other, format!("{folder}/out")).unwrap();
    for path in [
        format!("{folder}/out/notes.md"),
        format!("{folder}/../notes.md"),
        other.join("notes.md").to_string_lossy().into_owned(),
    ] {
        let reply = tool_before(&mut model, session, None, &path);
        assert_eq!(reply["decision"], "deny", "{path}: {reply}");
    }
    let reply = tool_before(&mut model, session, None, "/nonexistent-elsewhere/x.md");
    assert!(
        reply["next"].as_str().unwrap_or_default().contains(&folder),
        "{reply}"
    );
    let _ = std::fs::remove_dir_all(&folder);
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
