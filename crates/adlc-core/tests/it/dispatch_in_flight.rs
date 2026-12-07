use crate::support;

use adlc_core::{
    engine::Engine,
    git, state,
    steps::{CheckCtx, Dispatch, Outcome, Step, StepTable},
};
use serde_json::{Value, json};
use std::{fs, path::PathBuf};

/// What a Claude Code stop says while the child works.
const HOLD: &str = "A subagent you dispatched is still working. To wait for it, end your turn now: this hook lets the next turn end pass, and the subagent's return wakes you. Do not poll it with a shell loop. When it returns, call done. The subagent may still be editing the working tree. Until it returns, do not commit, stash or push, even when another hook asks you to: the run's steps decide commits and pushes, and done's reply names what to commit.";

fn planner(_: &CheckCtx) -> Option<Dispatch> {
    Some(Dispatch {
        role: "planner".into(),
        model: None,
        effort: None,
        brief: "Make a plan.",
        input: None,
    })
}

fn builder(_: &CheckCtx) -> Option<Dispatch> {
    Some(Dispatch {
        role: "builder".into(),
        model: None,
        effort: None,
        brief: "Build the change.",
        input: None,
    })
}

fn check(ctx: &CheckCtx) -> Outcome {
    if ctx.top.join("ready").exists() {
        Outcome::Pass
    } else if ctx.top.join("config").exists() {
        Outcome::Refused(adlc_core::refusal::Refusal::new(
            "config",
            "Synthetic config problem.",
            "Fix the synthetic config.",
        ))
    } else if ctx.top.join("refuse").exists() {
        Outcome::NotReady {
            message: "No work yet.".into(),
            next: "Do the work.".into(),
        }
    } else {
        Outcome::Waiting {
            message: "Not ready.".into(),
        }
    }
}

struct Fixture {
    path: PathBuf,
    dir: PathBuf,
    engine: Engine,
    run: String,
    step: &'static str,
    // Keep the guard last so its dependents drop first.
    _scratch: adlc_conformance::fixture::Scratch,
}

impl Fixture {
    fn new(role: &str) -> (Self, Value) {
        let scratch = support::scratch_repo("in-flight");
        let path = scratch.path.clone();
        let (step, dispatch): (_, fn(&CheckCtx) -> Option<Dispatch>) = if role == "planner" {
            ("draft", planner)
        } else {
            ("build", builder)
        };
        let table = StepTable::new(vec![
            Step {
                id: step,
                instruction: "Dispatch.",
                may_write: &["**"],
                why: "Test dispatch.",
                check,
                dispatch: Some(dispatch),
            },
            Step {
                id: "after",
                instruction: "Continue.",
                may_write: &[],
                why: "Test progress.",
                check: |_| Outcome::Continue,
                dispatch: None,
            },
        ])
        .unwrap();
        let engine = Engine::new(path.clone(), table);
        let started = support::handle(
            &engine,
            &json!({"op":"start","session":"holder","request":"Add a synthetic note"}),
        );
        assert_eq!(started["ok"], true, "{started}");
        let run = started["run"].as_str().unwrap().to_string();
        let repo = git::discover(&path).unwrap();
        let dir = state::run_dir(&repo.common_dir, &run);
        (
            Self {
                path,
                dir,
                engine,
                run,
                step,
                _scratch: scratch,
            },
            started,
        )
    }

    fn ask(&self, session: &str, op: &str, extra: Value) -> Value {
        let mut request = extra;
        request["session"] = json!(session);
        request["op"] = json!(op);
        support::handle(&self.engine, &request)
    }

    fn tool(&self, session: &str, parent: Option<&str>, tool: &str) -> Value {
        self.ask(
            session,
            "tool-before",
            json!({"parentSession":parent,"tool":tool,"args":{"filePath":"note.txt"}}),
        )
    }

    fn waiting(&self, reply: &Value, role: &str) {
        assert_eq!(reply["waitingFor"], "subagent", "{reply}");
        assert!(reply["dispatch"].is_null(), "{reply}");
        assert_eq!(
            reply["instruction"],
            format!(
                "A {role} is already running for {}. Do not dispatch it again. Wait for it to return, then call next.",
                self.step
            )
        );
        let repo = git::discover(&self.path).unwrap();
        assert_eq!(
            state::load(&repo.common_dir, &self.run)
                .unwrap()
                .waiting_for,
            state::WaitingFor::Agent
        );
    }
}

#[test]
fn duplicate_holder_turn_does_not_clear_a_later_dispatch() {
    let (f, _) = Fixture::new("planner");
    let first = f.ask("holder", "turn-ended", json!({"turnId":"event-a"}));
    assert!(first["nudge"].is_string(), "{first}");
    f.tool("holder", None, "subagent");
    f.waiting(&f.ask("holder", "next", json!({})), "planner");
    let duplicate = f.ask("holder", "turn-ended", json!({"turnId":"event-a"}));
    assert_eq!(duplicate["duplicate"], true, "{duplicate}");
    f.waiting(&f.ask("holder", "next", json!({})), "planner");
}

#[test]
fn duplicate_child_completion_does_not_clear_a_later_dispatch() {
    for role in ["planner", "builder"] {
        let (f, _) = Fixture::new(role);
        f.tool("holder", None, "subagent");
        f.tool("child", Some("holder"), "read");
        let repo = git::discover(&f.path).unwrap();
        assert!(
            !state::load(&repo.common_dir, &f.run)
                .unwrap()
                .sessions
                .contains("child")
        );
        f.ask("child", "turn-ended", json!({"turnId":"event-a"}));
        assert!(!f.dir.join("dispatch.json").exists());

        assert_eq!(f.ask("holder", "next", json!({}))["dispatch"]["role"], role);
        f.tool("holder", None, "subagent");
        f.tool("child", Some("holder"), "read");
        f.ask("child", "turn-ended", json!({"turnId":"event-a"}));
        f.waiting(&f.ask("holder", "next", json!({})), role);
        f.ask("child", "turn-ended", json!({"turnId":"event-b"}));
        assert!(!f.dir.join("dispatch.json").exists());
    }
}

#[test]
fn duplicate_child_completion_before_binding_does_not_block_a_later_binding() {
    let (f, _) = Fixture::new("planner");
    f.tool("holder", None, "subagent");
    f.ask("child", "turn-ended", json!({"turnId":"event-a"}));
    assert_eq!(f.usage("child")["ok"], true);

    // A new holder call permits the child to be resumed. A replay of the old
    // completion must not prevent the new dispatch report from binding it.
    f.tool("holder", None, "subagent");
    f.ask("child", "turn-ended", json!({"turnId":"event-a"}));
    assert_eq!(f.usage("child")["ok"], true);
    let record: Value =
        serde_json::from_slice(&fs::read(f.dir.join("dispatch.json")).unwrap()).unwrap();
    assert_eq!(record["child"], "child", "{record}");
    f.ask("child", "turn-ended", json!({"turnId":"event-b"}));
    assert!(!f.dir.join("dispatch.json").exists());
}

#[test]
fn offered_then_started_waits_until_child_ends_for_both_roles() {
    for role in ["planner", "builder"] {
        let (f, start) = Fixture::new(role);
        assert_eq!(start["dispatch"]["role"], role, "{start}");
        let again = f.ask("holder", "next", json!({}));
        assert_eq!(again["dispatch"]["brief"], start["dispatch"]["brief"]);
        f.tool("stranger", None, "task");
        assert_eq!(f.ask("holder", "next", json!({}))["dispatch"]["role"], role);
        f.tool("child", Some("holder"), "read");
        for _ in 0..2 {
            f.waiting(&f.ask("holder", "next", json!({})), role);
        }
        f.waiting(&f.ask("holder", "done", json!({})), role);
        fs::write(f.path.join("refuse"), "no work").unwrap();
        let refusal = f.ask("holder", "done", json!({}));
        assert_eq!(refusal["refusal"]["code"], "not-ready", "{refusal}");
        fs::remove_file(f.path.join("refuse")).unwrap();
        f.ask("child", "turn-ended", json!({}));
        let reply = f.ask("holder", "next", json!({}));
        assert_eq!(reply["dispatch"]["role"], role, "{reply}");
        f.tool("holder", None, "subagent");
        f.waiting(&f.ask("holder", "next", json!({})), role);
        fs::write(f.path.join("ready"), "done").unwrap();
        let reply = f.ask("holder", "done", json!({}));
        assert_eq!(reply["step"], "after", "{reply}");
        assert!(!f.dir.join("dispatch.json").exists());
    }
}

#[test]
fn named_builder_dispatch_is_offered_after_child_ends_or_record_expires() {
    for recovery in ["turn-ended", "stale"] {
        let (f, _) = Fixture::new("builder");
        f.tool("child", Some("holder"), "read");
        let child = f.ask("child", "next", json!({}));
        assert!(child["dispatch"].is_null(), "{child}");
        f.waiting(&f.ask("holder", "next", json!({})), "builder");
        if recovery == "turn-ended" {
            f.ask("child", "turn-ended", json!({}));
        } else {
            let path = f.dir.join("dispatch.json");
            let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            record["lastSeen"] = json!(1);
            fs::write(path, record.to_string()).unwrap();
        }
        let reply = f.ask("holder", "next", json!({}));
        assert_eq!(reply["dispatch"]["role"], "builder", "{reply}");
        let instruction = reply["instruction"].as_str().unwrap();
        if recovery == "stale" {
            assert!(instruction.starts_with("The earlier builder made no tool call for 10 minutes. Make sure it has stopped, then dispatch it again."), "{reply}");
        } else {
            assert!(instruction.starts_with(support::BUILDER_RUNNING), "{reply}");
        }
        let repo = git::discover(&f.path).unwrap();
        assert_eq!(
            state::load(&repo.common_dir, &f.run)
                .unwrap()
                .builder
                .as_deref(),
            Some("child")
        );
    }
}

#[test]
fn stale_started_dispatch_is_explained_and_offered_again() {
    for (role, op) in [
        ("planner", "next"),
        ("planner", "done"),
        ("builder", "next"),
        ("builder", "done"),
    ] {
        let (f, _) = Fixture::new(role);
        f.tool("holder", None, "task");
        f.waiting(&f.ask("holder", "next", json!({})), role);
        let path = f.dir.join("dispatch.json");
        let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        record["lastSeen"] = json!(1);
        fs::write(path, record.to_string()).unwrap();
        let reply = f.ask("holder", op, json!({}));
        assert_eq!(reply["dispatch"]["role"], role, "{reply}");
        assert!(reply["instruction"].as_str().unwrap().starts_with(&format!("The earlier {role} made no tool call for 10 minutes. Make sure it has stopped, then dispatch it again.")), "{reply}");
        assert_eq!(f.ask("holder", "next", json!({}))["dispatch"]["role"], role);
    }
}

#[test]
fn a_later_offer_uses_the_recorded_child_parent() {
    let scratch = support::scratch_repo("later-offer");
    let path = scratch.path.clone();
    let table = StepTable::new(vec![
        Step {
            id: "first",
            instruction: "Finish.",
            may_write: &["**"],
            why: "Test progress.",
            check,
            dispatch: None,
        },
        Step {
            id: "draft",
            instruction: "Dispatch.",
            may_write: &["**"],
            why: "Test dispatch.",
            check,
            dispatch: Some(planner),
        },
    ])
    .unwrap();
    let engine = Engine::new(path.clone(), table);
    let start = support::handle(
        &engine,
        &json!({"op":"start","session":"holder","request":"Add a synthetic note"}),
    );
    let run = start["run"].as_str().unwrap().to_string();
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    let f = Fixture {
        path,
        dir,
        engine,
        run,
        step: "draft",
        _scratch: scratch,
    };
    fs::write(f.path.join("ready"), "done").unwrap();
    let reply = f.ask("holder", "done", json!({}));
    assert_eq!(reply["dispatch"]["role"], "planner", "{reply}");
    state::record_parent(&repo.common_dir, "child", "holder").unwrap();
    f.tool("child", None, "read");
    f.waiting(&f.ask("holder", "next", json!({})), "planner");
}

#[test]
fn denied_holder_task_does_not_start_an_offer() {
    let (f, _) = Fixture::new("planner");
    let repo = git::discover(&f.path).unwrap();
    let mut st = state::load(&repo.common_dir, &f.run).unwrap();
    let open = st.open;
    st.open = 99;
    state::save_atomic(&f.dir, &st).unwrap();
    let reply = f.tool("holder", None, "task");
    assert_eq!(reply["decision"], "deny", "{reply}");
    let record: Value =
        serde_json::from_slice(&fs::read(f.dir.join("dispatch.json")).unwrap()).unwrap();
    assert!(record["startedAt"].is_null(), "{record}");
    st.open = open;
    state::save_atomic(&f.dir, &st).unwrap();
    assert_eq!(
        f.ask("holder", "next", json!({}))["dispatch"]["role"],
        "planner"
    );
}

#[test]
fn holder_turn_end_clears_only_a_started_offer_without_a_child() {
    let (f, _) = Fixture::new("planner");
    f.tool("holder", None, "task");
    f.waiting(&f.ask("holder", "next", json!({})), "planner");
    f.ask("holder", "turn-ended", json!({}));
    assert_eq!(
        f.ask("holder", "next", json!({}))["dispatch"]["role"],
        "planner"
    );
    f.tool("holder", None, "task");
    f.tool("child", Some("holder"), "read");
    f.ask("holder", "turn-ended", json!({}));
    f.waiting(&f.ask("holder", "next", json!({})), "planner");
}

#[test]
fn dispatch_io_errors_do_not_change_replies_or_guard_decisions() {
    let (f, _) = Fixture::new("planner");
    let expected = f.tool("holder", None, "task");
    assert_eq!(expected["decision"], "allow", "{expected}");
    f.ask("holder", "turn-ended", json!({}));
    f.ask("holder", "next", json!({}));
    let denied_request = json!({"parentSession":"holder","tool":"write","args":{"filePath":f.dir.join("state.json"),"content":"x"}});
    let denied = f.ask("child", "tool-before", denied_request.clone());
    assert_eq!(denied["decision"], "deny", "{denied}");
    f.waiting(&f.ask("holder", "next", json!({})), "planner");
    f.ask("child", "turn-ended", json!({}));
    f.ask("holder", "next", json!({}));
    fs::create_dir(f.dir.join("dispatch.json.tmp")).unwrap();
    let allowed = f.tool("holder", None, "task");
    assert_eq!(allowed, expected);
    assert_eq!(f.ask("child", "tool-before", denied_request), denied);
    fs::remove_dir(f.dir.join("dispatch.json.tmp")).unwrap();
    f.tool("holder", None, "task");
    f.waiting(&f.ask("holder", "next", json!({})), "planner");
    fs::remove_file(f.dir.join("dispatch.lock")).unwrap();
    fs::create_dir(f.dir.join("dispatch.lock")).unwrap();
    let ended = f.ask("holder", "turn-ended", json!({}));
    assert_eq!(ended["ok"], true, "{ended}");
    fs::remove_dir(f.dir.join("dispatch.lock")).unwrap();
    fs::remove_file(f.dir.join("dispatch.json")).unwrap();
    fs::create_dir(f.dir.join("dispatch.json")).unwrap();
    let reply = f.ask("holder", "next", json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["dispatch"]["role"], "planner", "{reply}");
}

#[test]
fn start_succeeds_when_the_offer_cannot_be_recorded() {
    fn broken_dispatch(ctx: &CheckCtx) -> Option<Dispatch> {
        fs::create_dir_all(ctx.state_dir.join("dispatch.lock")).unwrap();
        planner(ctx)
    }
    let path = support::scratch_repo("dispatch-start-io");
    let table = StepTable::new(vec![Step {
        id: "draft",
        instruction: "Dispatch.",
        may_write: &[],
        why: "Test tracking failure.",
        check,
        dispatch: Some(broken_dispatch),
    }])
    .unwrap();
    let engine = Engine::new(path.to_path_buf(), table);
    let reply = support::handle(
        &engine,
        &json!({"op":"start","session":"holder","request":"Add a synthetic note"}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["dispatch"]["role"], "planner", "{reply}");
    let repo = git::discover(&path).unwrap();
    assert!(state::load(&repo.common_dir, reply["run"].as_str().unwrap()).is_ok());
}

#[test]
fn dispatching_holder_does_not_become_builder_on_return() {
    for op in ["next", "done", "answer"] {
        let (f, _) = Fixture::new("builder");
        f.tool("holder", None, "task");
        let repo = git::discover(&f.path).unwrap();
        state::record_parent(&repo.common_dir, "holder", "other").unwrap();
        let mut st = state::load(&repo.common_dir, &f.run).unwrap();
        st.session = "other".into();
        st.include_session(&repo.common_dir, "other");
        state::save_atomic(&f.dir, &st).unwrap();
        let reply = f.ask("holder", op, json!({"question":"missing","text":"reply"}));
        if op != "answer" {
            f.waiting(&reply, "builder");
        }
        let st = state::load(&repo.common_dir, &f.run).unwrap();
        assert_eq!(st.builder, None, "{op}: {reply}");
    }
}

// #613: a background planner or builder must not make the holder spend tries.
impl Fixture {
    fn flail(&self) -> Value {
        self.ask("holder", "status", json!({}))["flail"]["count"].clone()
    }

    fn running_next(&self, role: &str) -> String {
        format!(
            "The {role} for {} may still be running. If it is, wait for it to return, then call done. If it has returned, act on the refusal: ",
            self.step
        )
    }
}

#[test]
fn early_done_while_child_runs_adds_no_try() {
    for role in ["planner", "builder"] {
        let (f, _) = Fixture::new(role);
        f.tool("holder", None, "subagent");
        f.tool("child", Some("holder"), "read");
        fs::write(f.path.join("refuse"), "no work").unwrap();
        for _ in 0..3 {
            let reply = f.ask("holder", "done", json!({}));
            assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
            assert_eq!(reply["refusal"]["message"], "No work yet.", "{reply}");
            let next = reply["refusal"]["next"].as_str().unwrap();
            assert!(next.starts_with(&f.running_next(role)), "{reply}");
            assert!(next.ends_with("Do the work."), "{reply}");
        }
        assert_eq!(f.flail(), 0, "{role}");
        f.waiting(&f.ask("holder", "next", json!({})), role);
    }
}

#[test]
fn early_done_past_the_wait_limit_counts_tries() {
    let (f, _) = Fixture::new("planner");
    f.tool("holder", None, "subagent");
    f.tool("child", Some("holder"), "read");
    fs::write(f.path.join("refuse"), "no work").unwrap();
    for _ in 0..10 {
        f.ask("holder", "done", json!({}));
    }
    assert_eq!(f.flail(), 0);
    let reply = f.ask("holder", "done", json!({}));
    assert_eq!(reply["refusal"]["next"], "Do the work.", "{reply}");
    assert_eq!(f.flail(), 1);
}

#[test]
fn a_config_refused_done_keeps_the_wait_count() {
    let (f, _) = Fixture::new("planner");
    f.tool("holder", None, "subagent");
    f.tool("child", Some("holder"), "read");
    fs::write(f.path.join("config"), "synthetic").unwrap();
    // The refusal rolls the request back, but the wait stays counted.
    for _ in 0..10 {
        let reply = f.ask("holder", "done", json!({}));
        assert_eq!(reply["refusal"]["code"], "config", "{reply}");
        let next = reply["refusal"]["next"].as_str().unwrap();
        assert!(next.starts_with(&f.running_next("planner")), "{reply}");
        assert_eq!(f.flail(), 0);
    }
    let reply = f.ask("holder", "done", json!({}));
    assert_eq!(reply["refusal"]["code"], "config", "{reply}");
    assert_eq!(
        reply["refusal"]["next"], "Fix the synthetic config.",
        "{reply}"
    );
    assert_eq!(f.flail(), 1);
}

#[test]
fn child_done_while_in_flight_still_counts() {
    let (f, _) = Fixture::new("planner");
    f.tool("holder", None, "subagent");
    f.tool("child", Some("holder"), "read");
    fs::write(f.path.join("refuse"), "no work").unwrap();
    let reply = f.ask("child", "done", json!({}));
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    assert_eq!(reply["refusal"]["next"], "Do the work.", "{reply}");
    assert_eq!(f.flail(), 1);
}

#[test]
fn refused_done_offers_the_dispatch_again() {
    let (f, _) = Fixture::new("planner");
    f.tool("holder", None, "subagent");
    f.tool("child", Some("holder"), "read");
    f.ask("child", "turn-ended", json!({}));
    assert!(!f.dir.join("dispatch.json").exists());
    fs::write(f.path.join("refuse"), "no work").unwrap();
    let reply = f.ask("holder", "done", json!({}));
    assert_eq!(reply["refusal"]["next"], "Do the work.", "{reply}");
    assert_eq!(f.flail(), 1);
    let record: Value =
        serde_json::from_slice(&fs::read(f.dir.join("dispatch.json")).unwrap()).unwrap();
    assert_eq!(record["role"], "planner", "{record}");
    assert!(record["startedAt"].is_null(), "{record}");
    // The holder resumes the same child in the background.
    f.tool("holder", None, "subagent");
    f.tool("child", Some("holder"), "read");
    let turn = f.ask("holder", "turn-ended", json!({}));
    assert!(turn["nudge"].is_null(), "{turn}");
    assert_eq!(f.flail(), 1);
}

#[test]
fn usage_dispatch_report_binds_the_child_before_holder_turn_end() {
    let (f, _) = Fixture::new("planner");
    f.tool("holder", None, "subagent");
    let report = f.ask(
        "child",
        "usage",
        json!({"parentSession":"holder","source":"opencode","semantics":"opencode-v2",
            "dispatch":{"call":"call-1","startedAt":1,"agent":"general","model":null,"briefSha256":null},
            "messages":[]}),
    );
    assert_eq!(report["ok"], true, "{report}");
    f.ask("holder", "turn-ended", json!({}));
    f.waiting(&f.ask("holder", "next", json!({})), "planner");
}

#[test]
fn turn_end_while_child_runs_adds_no_try_and_no_nudge() {
    let (f, _) = Fixture::new("planner");
    fs::write(f.path.join("refuse"), "no work").unwrap();
    let reply = f.ask("holder", "done", json!({}));
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    assert_eq!(f.flail(), 1);
    f.tool("holder", None, "subagent");
    f.tool("child", Some("holder"), "read");
    for _ in 0..4 {
        let turn = f.ask("holder", "turn-ended", json!({}));
        assert_eq!(turn["ok"], true, "{turn}");
        assert!(turn["nudge"].is_null(), "{turn}");
    }
    assert_eq!(f.flail(), 1);
    assert_eq!(f.ask("holder", "status", json!({}))["waitingFor"], "agent");
}

#[test]
fn turn_end_after_child_returns_counts_again() {
    let (f, _) = Fixture::new("planner");
    fs::write(f.path.join("refuse"), "no work").unwrap();
    f.ask("holder", "done", json!({}));
    f.tool("holder", None, "subagent");
    f.tool("child", Some("holder"), "read");
    f.ask("holder", "turn-ended", json!({}));
    assert_eq!(f.flail(), 1);
    f.ask("child", "turn-ended", json!({}));
    f.ask("holder", "turn-ended", json!({}));
    assert_eq!(f.flail(), 2);
}

impl Fixture {
    fn usage(&self, child: &str) -> Value {
        self.ask(
            child,
            "usage",
            json!({"parentSession":"holder","source":"opencode","semantics":"opencode-v2",
                "dispatch":{"call":"call-1","startedAt":1,"agent":"general","model":null,"briefSha256":null},
                "messages":[]}),
        )
    }

    fn expire(&self) {
        let path = self.dir.join("dispatch.json");
        let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        record["lastSeen"] = json!(1);
        fs::write(path, record.to_string()).unwrap();
    }
}

#[test]
fn late_usage_report_does_not_bind_a_child_that_returned() {
    let (f, _) = Fixture::new("planner");
    f.tool("holder", None, "subagent");
    f.ask("child", "turn-ended", json!({}));
    assert_eq!(f.usage("child")["ok"], true);
    f.ask("holder", "turn-ended", json!({}));
    let reply = f.ask("holder", "next", json!({}));
    assert_eq!(reply["dispatch"]["role"], "planner", "{reply}");
}

#[test]
fn refused_done_keeps_a_stale_record_explained() {
    let (f, _) = Fixture::new("planner");
    f.tool("holder", None, "subagent");
    f.tool("child", Some("holder"), "read");
    f.expire();
    fs::write(f.path.join("refuse"), "no work").unwrap();
    let reply = f.ask("holder", "done", json!({}));
    assert_eq!(reply["refusal"]["next"], "Do the work.", "{reply}");
    fs::remove_file(f.path.join("refuse")).unwrap();
    let reply = f.ask("holder", "next", json!({}));
    assert!(
        reply["instruction"]
            .as_str()
            .unwrap()
            .starts_with("The earlier planner made no tool call for 10 minutes."),
        "{reply}"
    );
}

#[test]
fn duplicate_turns_share_a_wake_without_repeating_expiry() {
    let (f, _) = Fixture::new("planner");
    f.tool("holder", None, "subagent");
    f.tool("child", Some("holder"), "read");
    let turn = f.ask("holder", "turn-ended", json!({"turnId":"event-a"}));
    assert!(turn["wakeAfterMs"].is_number(), "{turn}");
    assert_eq!(turn["wakeId"], "event-a");
    assert_eq!(turn["wakeGeneration"], 0);
    let duplicate = f.ask("holder", "turn-ended", json!({"turnId":"event-a"}));
    assert_eq!(duplicate["duplicate"], true, "{duplicate}");
    assert!(duplicate["wakeAfterMs"].is_number(), "{duplicate}");
    assert_eq!(duplicate["wakeId"], "event-a");
    assert_eq!(duplicate["wakeGeneration"], 0);

    let early = f.ask(
        "holder",
        "turn-ended",
        json!({"wake":true,"turnId":"event-a","wakeGeneration":0}),
    );
    assert!(early["nudge"].is_null(), "{early}");
    assert_eq!(early["wakeGeneration"], 1);
    let duplicate_early = f.ask(
        "holder",
        "turn-ended",
        json!({"wake":true,"turnId":"event-a","wakeGeneration":0}),
    );
    assert_eq!(duplicate_early["duplicate"], true, "{duplicate_early}");
    assert_eq!(duplicate_early["wakeGeneration"], 1);

    f.expire();
    let expired = f.ask(
        "holder",
        "turn-ended",
        json!({"wake":true,"turnId":"event-a","wakeGeneration":1}),
    );
    assert!(expired["nudge"].is_string(), "{expired}");
    let duplicate_expiry = f.ask(
        "holder",
        "turn-ended",
        json!({"wake":true,"turnId":"event-a","wakeGeneration":1}),
    );
    assert_eq!(duplicate_expiry["duplicate"], true, "{duplicate_expiry}");
    assert!(duplicate_expiry["nudge"].is_null(), "{duplicate_expiry}");
}

#[test]
fn a_failed_tracked_wake_retries_its_identity() {
    let (f, _) = Fixture::new("planner");
    f.tool("holder", None, "subagent");
    f.tool("child", Some("holder"), "read");
    let turn = f.ask("holder", "turn-ended", json!({"turnId":"event-a"}));
    assert_eq!(turn["wakeGeneration"], 0, "{turn}");
    f.expire();
    let log = f.dir.join("log.jsonl");
    let backup = f.dir.join("log.backup");
    fs::rename(&log, &backup).unwrap();
    fs::create_dir(&log).unwrap();
    let wake = json!({"wake":true,"turnId":"event-a","wakeGeneration":0});
    let failed = f.ask("holder", "turn-ended", wake.clone());
    assert_eq!(failed["ok"], false, "{failed}");
    assert_eq!(failed["wakeAfterMs"], 5_000, "{failed}");
    assert_eq!(failed["wakeId"], "event-a", "{failed}");
    assert_eq!(failed["wakeGeneration"], 0, "{failed}");
    fs::remove_dir(&log).unwrap();
    fs::rename(&backup, &log).unwrap();
    let retry = f.ask("holder", "turn-ended", wake.clone());
    assert!(retry["nudge"].is_string(), "{retry}");
    let duplicate = f.ask("holder", "turn-ended", wake);
    assert_eq!(duplicate["duplicate"], true, "{duplicate}");
    assert!(duplicate["nudge"].is_null(), "{duplicate}");
}

#[test]
fn legacy_early_wake_rearms_the_managed_identity() {
    let (f, _) = Fixture::new("planner");
    f.tool("holder", None, "subagent");
    f.tool("child", Some("holder"), "read");
    let turn = f.ask("holder", "turn-ended", json!({"turnId":"event-a"}));
    assert_eq!(turn["wakeId"], "event-a", "{turn}");
    assert_eq!(turn["wakeGeneration"], 0, "{turn}");

    let legacy = f.ask("holder", "turn-ended", json!({"wake":true}));
    assert!(legacy["nudge"].is_null(), "{legacy}");
    assert!(legacy["wakeAfterMs"].is_u64(), "{legacy}");
    assert_eq!(legacy["wakeId"], "event-a", "{legacy}");
    assert_eq!(legacy["wakeGeneration"], 1, "{legacy}");

    let stale = f.ask(
        "holder",
        "turn-ended",
        json!({"wake":true,"turnId":"event-a","wakeGeneration":0}),
    );
    assert_eq!(stale["duplicate"], true, "{stale}");
    assert!(stale["nudge"].is_null(), "{stale}");
    assert!(stale["wakeAfterMs"].is_u64(), "{stale}");
    assert_eq!(stale["wakeId"], "event-a", "{stale}");
    assert_eq!(stale["wakeGeneration"], 1, "{stale}");

    f.expire();
    let expired = f.ask(
        "holder",
        "turn-ended",
        json!({"wake":true,"turnId":"event-a","wakeGeneration":1}),
    );
    assert!(expired["nudge"].is_string(), "{expired}");
}

#[test]
fn stale_turn_and_wake_follow_the_current_schedule() {
    let (f, _) = Fixture::new("planner");
    f.tool("holder", None, "subagent");
    f.tool("child", Some("holder"), "read");
    let first = f.ask("holder", "turn-ended", json!({"turnId":"event-a"}));
    assert_eq!(first["wakeId"], "event-a", "{first}");
    let second = f.ask("holder", "turn-ended", json!({"turnId":"event-b"}));
    assert_eq!(second["wakeId"], "event-b", "{second}");
    let old = f.ask("holder", "turn-ended", json!({"turnId":"event-a"}));
    assert_eq!(old["duplicate"], true, "{old}");
    assert_eq!(old["wakeId"], "event-b", "{old}");
    let old_wake = f.ask(
        "holder",
        "turn-ended",
        json!({"wake":true,"turnId":"event-a","wakeGeneration":0}),
    );
    assert_eq!(old_wake["duplicate"], true, "{old_wake}");
    assert_eq!(old_wake["wakeId"], "event-b", "{old_wake}");
    f.expire();
    let current = f.ask(
        "holder",
        "turn-ended",
        json!({"wake":true,"turnId":"event-b","wakeGeneration":0}),
    );
    assert!(current["nudge"].is_string(), "{current}");
    let again = f.ask(
        "holder",
        "turn-ended",
        json!({"wake":true,"turnId":"event-a","wakeGeneration":0}),
    );
    assert!(again["nudge"].is_null(), "{again}");
}

#[test]
fn silent_turn_end_wakes_the_holder_when_the_child_expires() {
    let (f, _) = Fixture::new("planner");
    f.tool("holder", None, "subagent");
    f.tool("child", Some("holder"), "read");
    let turn = f.ask("holder", "turn-ended", json!({}));
    assert!(turn["nudge"].is_null(), "{turn}");
    let wake = turn["wakeAfterMs"].as_u64().unwrap();
    assert!(wake > 9 * 60_000 && wake <= 10 * 60_000 + 1_000, "{turn}");
    let early = f.ask("holder", "turn-ended", json!({"wake":true}));
    assert!(early["nudge"].is_null(), "{early}");
    f.expire();
    let woken = f.ask("holder", "turn-ended", json!({"wake":true}));
    assert!(
        woken["nudge"]
            .as_str()
            .is_some_and(|nudge| nudge.starts_with("The open step is `draft`.")),
        "{woken}"
    );
}

#[test]
fn child_call_without_holder_dispatch_keeps_turn_end_nudges() {
    let (f, _) = Fixture::new("planner");
    f.tool("child", Some("holder"), "read");
    f.waiting(&f.ask("holder", "next", json!({})), "planner");
    let turn = f.ask("holder", "turn-ended", json!({}));
    assert!(
        turn["nudge"]
            .as_str()
            .is_some_and(|nudge| nudge.starts_with("The open step is `draft`.")),
        "{turn}"
    );
    fs::write(f.path.join("refuse"), "no work").unwrap();
    let reply = f.ask("holder", "done", json!({}));
    assert_eq!(reply["refusal"]["next"], "Do the work.", "{reply}");
}

const TIMEOUT_MS: u64 = 10 * 60_000;
const FIVE_MIN: u64 = 5 * 60_000;
/// The longest wake: the 10 minute timeout, and a second of margin.
const MAX_WAKE_MS: u64 = TIMEOUT_MS + 1_000;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

// #569: a child tool call refreshes the record's expiry. A wake that a holder
// turn end scheduled for the earlier expiry can then run while the child still
// works. It must not leave the run without a timer.
impl Fixture {
    /// Makes the record look as if the child's last tool call was `ago` ms
    /// ago, and returns that time.
    fn age(&self, ago: u64) -> u64 {
        let seen = now_ms() - ago;
        self.set_last_seen(seen);
        seen
    }

    fn set_last_seen(&self, seen: u64) {
        let path = self.dir.join("dispatch.json");
        let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        record["lastSeen"] = json!(seen);
        fs::write(path, record.to_string()).unwrap();
    }

    fn last_seen(&self) -> u64 {
        let record: Value =
            serde_json::from_slice(&fs::read(self.dir.join("dispatch.json")).unwrap()).unwrap();
        record["lastSeen"].as_u64().unwrap()
    }

    /// The holder dispatches, the child works, and the holder's turn ends. Then
    /// the first expiry is almost due, and a child tool call refreshes it.
    fn running_with_a_refreshed_expiry(role: &str) -> Self {
        let (f, _) = Fixture::new(role);
        f.tool("holder", None, "subagent");
        f.tool("child", Some("holder"), "read");
        let turn = f.ask("holder", "turn-ended", json!({}));
        assert!(turn["wakeAfterMs"].is_u64(), "{turn}");
        f.age(FIVE_MIN);
        let aged = f.last_seen();
        f.tool("child", Some("holder"), "read");
        assert!(f.last_seen() > aged, "the child call did not refresh");
        f
    }
}

#[test]
fn early_wake_while_child_runs_rearms_for_the_refreshed_expiry() {
    for role in ["planner", "builder"] {
        let f = Fixture::running_with_a_refreshed_expiry(role);
        for _ in 0..2 {
            let early = f.ask("holder", "turn-ended", json!({"wake":true}));
            assert!(early["nudge"].is_null(), "{role}: {early}");
            let wake = early["wakeAfterMs"]
                .as_u64()
                .unwrap_or_else(|| panic!("{role}: no new wake, so no timer is left: {early}"));
            assert!(
                wake > 9 * 60_000 && wake <= 10 * 60_000 + 1_000,
                "{role}: {early}"
            );
            f.age(FIVE_MIN);
            f.tool("child", Some("holder"), "read");
        }
        f.expire();
        let woken = f.ask("holder", "turn-ended", json!({"wake":true}));
        assert!(
            woken["nudge"]
                .as_str()
                .is_some_and(|nudge| nudge.starts_with(&format!("The open step is `{}`.", f.step))),
            "{role}: {woken}"
        );
    }
}

#[test]
fn early_wake_while_child_runs_spends_nothing_and_does_not_redispatch() {
    for role in ["planner", "builder"] {
        let f = Fixture::running_with_a_refreshed_expiry(role);
        let early = f.ask("holder", "turn-ended", json!({"wake":true}));
        assert!(early["nudge"].is_null(), "{role}: {early}");
        assert!(
            early.get("dispatch").is_none_or(Value::is_null),
            "{role}: {early}"
        );
        let repo = git::discover(&f.path).unwrap();
        let st = state::load(&repo.common_dir, &f.run).unwrap();
        assert!(st.nudges.is_empty(), "{role}: {:?}", st.nudges);
        assert!(st.flail.is_empty(), "{role}: {:?}", st.flail);
        let record: Value =
            serde_json::from_slice(&fs::read(f.dir.join("dispatch.json")).unwrap()).unwrap();
        assert_eq!(record["child"], "child", "{role}: {record}");
        f.waiting(&f.ask("holder", "next", json!({})), role);
    }
}

impl Fixture {
    fn edit_record(&self, change: impl FnOnce(&mut Value)) {
        let path = self.dir.join("dispatch.json");
        let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        change(&mut record);
        fs::write(path, record.to_string()).unwrap();
    }

    /// An early wake must be silent and leave no count, try or dispatch.
    fn assert_silent_wake(&self, label: &str, wake: &Value) {
        assert!(wake["nudge"].is_null(), "{label}: {wake}");
        assert!(
            wake.get("dispatch").is_none_or(Value::is_null),
            "{label}: {wake}"
        );
        let repo = git::discover(&self.path).unwrap();
        let st = state::load(&repo.common_dir, &self.run).unwrap();
        assert!(st.nudges.is_empty(), "{label}: {:?}", st.nudges);
        assert!(st.flail.is_empty(), "{label}: {:?}", st.flail);
        assert_eq!(st.status, state::RunStatus::Open, "{label}");
    }
}

#[test]
fn early_wake_rearms_only_for_the_holders_live_record_of_the_open_step() {
    type Change = fn(&mut Value);
    let cases: [(&str, Change); 3] = [
        ("another holder", |record| record["holder"] = json!("other")),
        ("another step", |record| record["step"] = json!("other")),
        ("another open index", |record| record["open"] = json!(99)),
    ];
    for (label, change) in cases {
        let f = Fixture::running_with_a_refreshed_expiry("planner");
        f.edit_record(change);
        let wake = f.ask("holder", "turn-ended", json!({"wake":true}));
        f.assert_silent_wake(label, &wake);
        assert!(wake.get("wakeAfterMs").is_none(), "{label}: {wake}");
    }
    let f = Fixture::running_with_a_refreshed_expiry("planner");
    let wake = f.ask("stranger", "turn-ended", json!({"wake":true}));
    f.assert_silent_wake("another session", &wake);
    assert!(wake.get("wakeAfterMs").is_none(), "{wake}");
}

#[test]
fn early_wake_while_the_run_waits_for_the_owner_does_not_rearm() {
    let f = Fixture::running_with_a_refreshed_expiry("planner");
    let repo = git::discover(&f.path).unwrap();
    let mut st = state::load(&repo.common_dir, &f.run).unwrap();
    st.waiting_for = state::WaitingFor::Owner;
    state::save_atomic(&f.dir, &st).unwrap();
    let wake = f.ask("holder", "turn-ended", json!({"wake":true}));
    f.assert_silent_wake("owner wait", &wake);
    assert!(wake.get("wakeAfterMs").is_none(), "{wake}");
}

#[test]
fn early_wake_rearms_from_the_record_without_the_holder_file() {
    let f = Fixture::running_with_a_refreshed_expiry("planner");
    fs::remove_file(f.dir.join("dispatch-holder")).unwrap();
    let wake = f.ask("holder", "turn-ended", json!({"wake":true}));
    f.assert_silent_wake("no holder file", &wake);
    assert!(wake["wakeAfterMs"].is_u64(), "{wake}");
}

#[test]
fn a_wake_is_set_for_the_time_that_remains() {
    for scheduled in [true, false] {
        let f = Fixture::running_with_a_refreshed_expiry("planner");
        let seen = f.age(FIVE_MIN);
        let before = now_ms();
        let wake = f.ask("holder", "turn-ended", json!({"wake":scheduled}));
        let after = now_ms();
        f.assert_silent_wake("remaining time", &wake);
        let ms = wake["wakeAfterMs"].as_u64().expect("a wake");
        let expires = seen + TIMEOUT_MS;
        assert!(
            (expires - after + 1_000..=expires - before + 1_000).contains(&ms),
            "scheduled {scheduled}: {wake}"
        );
    }
}

#[test]
fn a_future_record_never_schedules_a_wake_past_the_timeout() {
    for (label, seen) in [
        ("30 days ahead", now_ms() + 30 * 24 * 3_600_000),
        ("u64 maximum", u64::MAX),
    ] {
        for scheduled in [true, false] {
            let f = Fixture::running_with_a_refreshed_expiry("planner");
            f.set_last_seen(seen);
            let wake = f.ask("holder", "turn-ended", json!({"wake":scheduled}));
            f.assert_silent_wake(label, &wake);
            assert_eq!(
                wake["wakeAfterMs"].as_u64(),
                Some(MAX_WAKE_MS),
                "{label}, scheduled {scheduled}: {wake}"
            );
            assert_eq!(f.last_seen(), seen, "{label}: liveness is unchanged");
            let record: Value =
                serde_json::from_slice(&fs::read(f.dir.join("dispatch.json")).unwrap()).unwrap();
            assert_eq!(record["child"], "child", "{label}: {record}");
        }
    }
}

#[test]
fn wake_after_expiry_nudges_with_a_warning_and_never_redispatches() {
    for role in ["planner", "builder"] {
        let f = Fixture::running_with_a_refreshed_expiry(role);
        f.age(10 * 60_000 + 1_000);
        let woken = f.ask("holder", "turn-ended", json!({"wake":true}));
        let nudge = woken["nudge"].as_str().expect("a nudge");
        assert!(
            nudge.starts_with(&format!("The open step is `{}`.", f.step)),
            "{role}: {woken}"
        );
        assert!(
            nudge.contains(&format!(
                "The {role} for this step made no tool call for 10 minutes."
            )) && nudge.contains("It may still be running.")
                && nudge.contains("Do not dispatch another one unless you know it has stopped."),
            "{role}: {woken}"
        );
        assert!(woken.get("wakeAfterMs").is_none(), "{role}: {woken}");
        assert!(
            woken.get("dispatch").is_none_or(Value::is_null),
            "{role}: {woken}"
        );
        let record: Value =
            serde_json::from_slice(&fs::read(f.dir.join("dispatch.json")).unwrap()).unwrap();
        assert_eq!(record["child"], "child", "{role}: {record}");
        let repo = git::discover(&f.path).unwrap();
        let st = state::load(&repo.common_dir, &f.run).unwrap();
        assert_eq!(st.nudges.get(f.step), Some(&1), "{role}");
        assert!(st.flail.is_empty(), "{role}");
    }
}

#[test]
fn away_wake_keeps_its_own_timer_beside_a_live_dispatch_record() {
    let (mut model, run, _) = support::planning::waiting_away("rearm-away", "5m");
    let run_dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let st: Value = serde_json::from_slice(&fs::read(run_dir.join("state.json")).unwrap()).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    fs::write(
        run_dir.join("dispatch.json"),
        json!({"step":"questions","open":st["open"],"role":"planner","holder":"s-1",
            "offeredAt":now,"startedAt":now,"child":"child","lastSeen":now})
        .to_string(),
    )
    .unwrap();
    let wake = model.one(support::model::Call::send_with(
        "turn-ended",
        json!({"wake":true}),
    ));
    assert!(wake["nudge"].is_null(), "{wake}");
    let ms = wake["wakeAfterMs"].as_u64().expect("the away timer");
    assert!(
        ms <= 300_000,
        "the away timer, not the dispatch timer: {wake}"
    );
}

impl Fixture {
    /// Three unscheduled nudges are spent first. Then the holder dispatches, the
    /// child works, and the holder's turn end schedules a wake. The record then
    /// expires, and the scheduled wake runs.
    fn spent_nudges_then_an_expired_wake(role: &str) -> (Self, Value) {
        let (f, _) = Fixture::new(role);
        for _ in 0..3 {
            let reply = f.ask("holder", "turn-ended", json!({}));
            assert!(reply["nudge"].is_string(), "{reply}");
        }
        f.tool("holder", None, "subagent");
        f.tool("child", Some("holder"), "read");
        let live = f.ask("holder", "turn-ended", json!({}));
        assert!(live["nudge"].is_null(), "{live}");
        assert!(live["wakeAfterMs"].is_u64(), "{live}");
        f.expire();
        let woken = f.ask("holder", "turn-ended", json!({"wake":true}));
        (f, woken)
    }
}

#[test]
fn expired_wake_with_spent_nudges_opens_only_the_owner_handover() {
    for role in ["planner", "builder"] {
        let (f, woken) = Fixture::spent_nudges_then_an_expired_wake(role);
        let id = format!("handover-{}", f.step);
        assert_eq!(
            woken["nudge"],
            format!("Call adlc_next with action next to see the owner question `{id}`."),
            "{role}: {woken}"
        );
        assert!(
            woken.get("dispatch").is_none_or(Value::is_null),
            "{role}: {woken}"
        );
        assert!(woken.get("wakeAfterMs").is_none(), "{role}: {woken}");
        let repo = git::discover(&f.path).unwrap();
        let st = state::load(&repo.common_dir, &f.run).unwrap();
        assert_eq!(st.waiting_for, state::WaitingFor::Owner, "{role}");
        assert_eq!(st.questions.len(), 1, "{role}");
        assert_eq!(st.questions[0].id, id, "{role}");
        assert_eq!(st.questions[0].options, ["retry", "stop"], "{role}");
        assert!(st.answers.is_empty(), "{role}: no answer is recorded");
        assert_eq!(st.nudges.get(f.step), Some(&3), "{role}: no nudge or try");
        assert!(st.flail.is_empty(), "{role}");
        assert_eq!(
            st.status,
            state::RunStatus::Open,
            "{role}: the run is not stopped"
        );
        let record: Value =
            serde_json::from_slice(&fs::read(f.dir.join("dispatch.json")).unwrap()).unwrap();
        assert_eq!(record["child"], "child", "{role}: the child is not cleared");
        assert_eq!(record["holder"], "holder", "{role}: {record}");
        let again = f.ask("holder", "turn-ended", json!({"wake":true}));
        assert!(again["nudge"].is_null(), "{role}: {again}");
        assert!(again.get("wakeAfterMs").is_none(), "{role}: {again}");
        let st = state::load(&repo.common_dir, &f.run).unwrap();
        assert_eq!(st.questions.len(), 1, "{role}");
        assert!(st.answers.is_empty(), "{role}");
    }
}

fn plain_handover(step: &str) -> String {
    format!(
        "The agent ended its turn at step `{step}` after 3 reminders without calling done.\n\nReply retry to give the agent 3 more reminders, or stop to end the run."
    )
}

/// What the owner reads after the usual question when the holder's own record
/// for the step has expired.
fn expiry_warning(role: &str) -> String {
    format!(
        "\n\nThe {role} for this step made no tool call for 10 minutes, but it may still be running.\n\n- If you reply `retry`, the next packet can offer to dispatch that {role} again.\n- If you reply `stop`, the run ends, but the core does not stop a {role} that is still running."
    )
}

/// The whole question when the holder's own record has expired. Every line is
/// short, so that a reader that wraps or truncates long lines still shows it.
fn warned_handover(step: &str, role: &str) -> String {
    format!(
        "The agent ended its turn at step `{step}` after 3 reminders without calling done.\n\nThe {role} for this step made no tool call for 10 minutes, but it may still be running.\n\nReply with one choice:\n\n- `retry`: give the agent 3 more reminders. The next packet can offer to dispatch that {role} again.\n- `stop`: end the run. The core does not stop a {role} that is still running."
    )
}

impl Fixture {
    fn question_text(&self) -> String {
        let repo = git::discover(&self.path).unwrap();
        let st = state::load(&repo.common_dir, &self.run).unwrap();
        assert_eq!(st.questions.len(), 1, "{:?}", st.questions);
        st.questions[0].text.clone()
    }
}

#[test]
fn expired_wake_handover_tells_the_owner_the_child_may_still_be_running() {
    for role in ["planner", "builder"] {
        let (f, _) = Fixture::spent_nudges_then_an_expired_wake(role);
        assert_eq!(f.question_text(), warned_handover(f.step, role), "{role}");
    }
}

#[test]
fn every_line_of_the_expired_spent_nudge_question_is_short() {
    for role in ["planner", "builder"] {
        let (f, _) = Fixture::spent_nudges_then_an_expired_wake(role);
        let text = f.question_text();
        assert!(text.contains("may still be running"), "{role}: {text:?}");
        for line in text.lines() {
            assert!(
                line.chars().count() <= 120,
                "{role}: {} chars: {line}",
                line.len()
            );
        }
    }
}

#[test]
fn handover_text_is_unchanged_without_a_matching_expired_record() {
    type Change = fn(&mut Value);
    let cases: [(&str, Change); 3] = [
        ("another holder", |record| record["holder"] = json!("other")),
        ("another step", |record| record["step"] = json!("other")),
        ("another open index", |record| record["open"] = json!(99)),
    ];
    for (label, change) in cases {
        let (f, _) = Fixture::new("planner");
        for _ in 0..3 {
            f.ask("holder", "turn-ended", json!({}));
        }
        f.tool("holder", None, "subagent");
        f.tool("child", Some("holder"), "read");
        f.expire();
        f.edit_record(change);
        let reply = f.ask("holder", "turn-ended", json!({}));
        assert!(reply["nudge"].is_string(), "{label}: {reply}");
        assert_eq!(f.question_text(), plain_handover(f.step), "{label}");
    }
    let (f, _) = Fixture::new("planner");
    for _ in 0..3 {
        f.ask("holder", "turn-ended", json!({}));
    }
    fs::remove_file(f.dir.join("dispatch.json")).ok();
    let reply = f.ask("holder", "turn-ended", json!({}));
    assert!(reply["nudge"].is_string(), "{reply}");
    assert_eq!(f.question_text(), plain_handover(f.step), "no record");
}

#[test]
fn live_record_stays_silent_and_another_holders_expired_record_opens_no_handover_on_a_wake() {
    let (f, _) = Fixture::new("planner");
    for _ in 0..3 {
        f.ask("holder", "turn-ended", json!({}));
    }
    f.tool("holder", None, "subagent");
    f.tool("child", Some("holder"), "read");
    let live = f.ask("holder", "turn-ended", json!({}));
    assert!(live["nudge"].is_null(), "{live}");
    f.expire();
    f.edit_record(|record| record["holder"] = json!("other"));
    let wake = f.ask("holder", "turn-ended", json!({"wake":true}));
    f.assert_no_new_question("another holder's wake", &wake);
}

impl Fixture {
    fn assert_no_new_question(&self, label: &str, reply: &Value) {
        assert!(reply["nudge"].is_null(), "{label}: {reply}");
        let repo = git::discover(&self.path).unwrap();
        let st = state::load(&repo.common_dir, &self.run).unwrap();
        assert!(st.questions.is_empty(), "{label}: {:?}", st.questions);
        assert_eq!(st.waiting_for, state::WaitingFor::Agent, "{label}");
    }
}

#[test]
fn owner_retry_after_the_warned_handover_clears_reminders_and_may_offer_the_role_again() {
    for role in ["planner", "builder"] {
        let (f, _) = Fixture::spent_nudges_then_an_expired_wake(role);
        let id = format!("handover-{}", f.step);
        let reply = f.ask("holder", "answer", json!({"question":id,"text":"retry"}));
        assert_eq!(reply["ok"], true, "{role}: {reply}");
        let repo = git::discover(&f.path).unwrap();
        let st = state::load(&repo.common_dir, &f.run).unwrap();
        assert!(st.questions.is_empty(), "{role}");
        assert_eq!(st.waiting_for, state::WaitingFor::Agent, "{role}");
        assert!(!st.nudges.contains_key(f.step), "{role}: {:?}", st.nudges);
        assert_eq!(st.answers.len(), 1, "{role}");
        assert_eq!(st.answers[0].text, "retry", "{role}");
        assert_eq!(reply["dispatch"]["role"], role, "{role}: {reply}");
        let instruction = reply["instruction"].as_str().unwrap();
        assert!(
            instruction.starts_with(&format!(
                "The earlier {role} made no tool call for 10 minutes. Make sure it has stopped, then dispatch it again."
            )),
            "{role}: {reply}"
        );
    }
}

#[test]
fn owner_stop_after_the_warned_handover_stops_the_run_and_dispatches_nothing() {
    let (f, _) = Fixture::spent_nudges_then_an_expired_wake("builder");
    let id = format!("handover-{}", f.step);
    let before = fs::read(f.dir.join("dispatch.json")).unwrap();
    let reply = f.ask("holder", "answer", json!({"question":id,"text":"stop"}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply.get("dispatch").is_none_or(Value::is_null), "{reply}");
    let repo = git::discover(&f.path).unwrap();
    let st = state::load(&repo.common_dir, &f.run).unwrap();
    assert_eq!(st.status, state::RunStatus::Stopped);
    assert_eq!(fs::read(f.dir.join("dispatch.json")).unwrap(), before);
}

impl Fixture {
    /// Two counted refusals, then a dispatch whose record expires (or does not
    /// exist). The holder's next turn end counts the saved refusal as the
    /// third try. Returns the owner question text and its options.
    fn refusal_handover(expired: bool, change: Option<fn(&mut Value)>) -> (String, Vec<String>) {
        let (f, _) = Fixture::new("planner");
        fs::write(f.path.join("refuse"), "no work").unwrap();
        for _ in 0..2 {
            let refused = f.ask("holder", "done", json!({}));
            assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
        }
        if expired {
            f.tool("holder", None, "subagent");
            f.tool("child", Some("holder"), "read");
            let live = f.ask("holder", "turn-ended", json!({}));
            assert!(live["nudge"].is_null(), "{live}");
            f.expire();
            if let Some(change) = change {
                f.edit_record(change);
            }
        }
        let reply = f.ask("holder", "turn-ended", json!({}));
        assert_eq!(
            reply["nudge"],
            format!(
                "Call adlc_next with action next to see the owner question `handover-{}`.",
                f.step
            ),
            "{reply}"
        );
        let repo = git::discover(&f.path).unwrap();
        let st = state::load(&repo.common_dir, &f.run).unwrap();
        assert_eq!(st.flail.get(f.step), Some(&3));
        assert_eq!(st.questions.len(), 1);
        (
            st.questions[0].text.clone(),
            st.questions[0].options.clone(),
        )
    }
}

#[test]
fn a_counted_refusal_handover_warns_only_for_a_matching_expired_record() {
    let (plain, options) = Fixture::refusal_handover(false, None);
    assert_eq!(options, ["retry", "stop"]);
    assert!(!plain.contains("may still be running"), "{plain}");
    let (warned, options) = Fixture::refusal_handover(true, None);
    assert_eq!(options, ["retry", "stop"]);
    assert_eq!(warned, format!("{plain}{}", expiry_warning("planner")));
    // Only the appended note is checked. The usual refusal text is not.
    for line in expiry_warning("planner").lines() {
        assert!(line.chars().count() <= 120, "{} chars: {line}", line.len());
    }
    type Change = fn(&mut Value);
    let cases: [(&str, Change); 3] = [
        ("another holder", |record| record["holder"] = json!("other")),
        ("another step", |record| record["step"] = json!("other")),
        ("another open index", |record| record["open"] = json!(99)),
    ];
    for (label, change) in cases {
        let (text, options) = Fixture::refusal_handover(true, Some(change));
        assert_eq!(options, ["retry", "stop"], "{label}");
        assert_eq!(text, plain, "{label}");
    }
}

#[test]
fn an_unscheduled_turn_end_after_expiry_nudges_with_the_warning() {
    for role in ["planner", "builder"] {
        let f = Fixture::running_with_a_refreshed_expiry(role);
        f.age(TIMEOUT_MS + 1_000);
        let reply = f.ask("holder", "turn-ended", json!({}));
        let nudge = reply["nudge"].as_str().expect("a nudge");
        assert!(
            nudge.starts_with(&format!("The open step is `{}`.", f.step)),
            "{role}: {reply}"
        );
        assert!(
            nudge.contains(&format!(
                "The {role} for this step made no tool call for 10 minutes. It may still be running. Do not dispatch another one unless you know it has stopped."
            )),
            "{role}: {reply}"
        );
        assert!(
            reply.get("dispatch").is_none_or(Value::is_null),
            "{role}: {reply}"
        );
        assert!(reply.get("wakeAfterMs").is_none(), "{role}: {reply}");
    }
}

#[test]
fn tool_before_decision_does_not_depend_on_dispatch_tracking() {
    let (f, _) = Fixture::new("builder");
    let calls: [(&str, Option<&str>, &str, Value); 4] = [
        ("holder", None, "subagent", json!({"description":"Build"})),
        (
            "child",
            Some("holder"),
            "read",
            json!({"filePath":"note.txt"}),
        ),
        (
            "child",
            Some("holder"),
            "write",
            json!({"filePath":"note.txt","content":"x"}),
        ),
        (
            "child",
            Some("holder"),
            "bash",
            json!({"command":"git push --force"}),
        ),
    ];
    let decide = |f: &Fixture| -> Vec<Value> {
        calls
            .iter()
            .map(|(session, parent, tool, args)| {
                let reply = f.ask(
                    session,
                    "tool-before",
                    json!({"parentSession":parent,"tool":tool,"args":args}),
                );
                assert_eq!(reply["ok"], true, "{reply}");
                reply
            })
            .collect()
    };
    let path = f.dir.join("dispatch.json");
    let lock = f.dir.join("dispatch.lock");

    // No record.
    let _ = fs::remove_file(&path);
    let baseline = decide(&f);
    assert!(baseline.iter().any(|r| r["decision"] == "allow"));
    assert!(baseline.iter().any(|r| r["decision"] == "deny"));

    // A live record.
    assert_eq!(
        f.ask("holder", "next", json!({}))["dispatch"]["role"],
        "builder"
    );
    assert!(path.exists());
    assert_eq!(decide(&f), baseline);

    // A record that cannot be read or replaced.
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert_eq!(decide(&f), baseline);
    fs::remove_dir(&path).unwrap();

    // A tracking lock that another process holds.
    assert_eq!(
        f.ask("holder", "next", json!({}))["dispatch"]["role"],
        "builder"
    );
    let held = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock)
        .unwrap();
    held.lock().unwrap();
    assert_eq!(decide(&f), baseline);
    drop(held);
}

// A child's tool call can start the record without the holder's own dispatch
// call. With spent nudges the holder's turn end stays silent while it runs, so
// the record's expiry must wake the holder and reach the owner.
#[test]
fn undispatched_child_with_spent_nudges_wakes_the_holder_and_reaches_the_owner() {
    for role in ["planner", "builder"] {
        let (f, _) = Fixture::new(role);
        for _ in 0..3 {
            let reply = f.ask("holder", "turn-ended", json!({}));
            assert!(reply["nudge"].is_string(), "{role}: {reply}");
        }
        f.tool("child", Some("holder"), "read");
        let live = f.ask("holder", "turn-ended", json!({}));
        assert!(live["nudge"].is_null(), "{role}: {live}");
        let wake = live["wakeAfterMs"]
            .as_u64()
            .unwrap_or_else(|| panic!("{role}: no timer is left: {live}"));
        assert!(wake <= MAX_WAKE_MS, "{role}: {live}");
        f.assert_no_new_question(role, &live);
        f.expire();
        let woken = f.ask("holder", "turn-ended", json!({"wake":true}));
        let id = format!("handover-{}", f.step);
        assert_eq!(
            woken["nudge"],
            format!("Call adlc_next with action next to see the owner question `{id}`."),
            "{role}: {woken}"
        );
        let repo = git::discover(&f.path).unwrap();
        let st = state::load(&repo.common_dir, &f.run).unwrap();
        assert_eq!(st.waiting_for, state::WaitingFor::Owner, "{role}");
        assert_eq!(st.questions.len(), 1, "{role}");
        assert_eq!(st.questions[0].id, id, "{role}");
        assert_eq!(f.question_text(), warned_handover(f.step, role), "{role}");
    }
}

// Another session's live record cannot be woken for this holder, so it does
// not hold the spent-nudge handover back.
#[test]
fn another_holders_live_record_does_not_hold_back_the_handover() {
    let (f, _) = Fixture::new("planner");
    for _ in 0..3 {
        f.ask("holder", "turn-ended", json!({}));
    }
    f.tool("child", Some("holder"), "read");
    f.edit_record(|record| record["holder"] = json!("other"));
    let reply = f.ask("holder", "turn-ended", json!({}));
    assert_eq!(
        reply["nudge"],
        "Call adlc_next with action next to see the owner question `handover-draft`.",
        "{reply}"
    );
    assert_eq!(f.question_text(), plain_handover(f.step));
}

#[test]
fn claude_code_stop_while_child_runs_says_to_wait_not_to_commit() {
    for role in ["planner", "builder"] {
        let (f, _) = Fixture::new(role);
        f.tool("holder", None, "subagent");
        f.tool("child", Some("holder"), "read");
        // The first stop of a turn: another Stop hook may ask for a commit at the same time.
        for _ in 0..2 {
            let stop = f.ask("holder", "turn-ended", json!({"harness":"claude-code"}));
            assert_eq!(stop["nudge"], HOLD, "{stop}");
            assert!(stop["wakeAfterMs"].is_number(), "{stop}");
            // The stop after that block passes, so the agent ends its turn and waits.
            let blocked = f.ask(
                "holder",
                "turn-ended",
                json!({"harness":"claude-code","stopHookActive":true}),
            );
            assert!(blocked["nudge"].is_null(), "{blocked}");
            assert!(blocked["wakeAfterMs"].is_number(), "{blocked}");
        }
        // Another harness keeps the silent turn end.
        let other = f.ask("holder", "turn-ended", json!({}));
        assert!(other["nudge"].is_null(), "{other}");
        assert_eq!(f.flail(), 0);
        let st = state::load(&git::discover(&f.path).unwrap().common_dir, &f.run).unwrap();
        assert!(st.nudges.is_empty(), "{:?}", st.nudges);
        // Once the child returns, the stop nudges for the step as before.
        f.ask("child", "turn-ended", json!({}));
        let after = f.ask("holder", "turn-ended", json!({"harness":"claude-code"}));
        let nudge = after["nudge"].as_str().unwrap();
        assert!(nudge.contains(f.step), "{after}");
        assert!(!nudge.contains("do not commit, stash or push"), "{after}");
    }
}

#[test]
fn claude_code_stop_outside_a_run_stays_silent() {
    let scratch = support::scratch_repo("no-run");
    let engine = Engine::new(
        scratch.path.clone(),
        StepTable::new(vec![Step {
            id: "draft",
            instruction: "Dispatch.",
            may_write: &["**"],
            why: "Test dispatch.",
            check,
            dispatch: Some(planner),
        }])
        .unwrap(),
    );
    for active in [false, true] {
        let stop = support::handle(
            &engine,
            &json!({"op":"turn-ended","session":"holder","harness":"claude-code","stopHookActive":active}),
        );
        assert_eq!(stop["ok"], true, "{stop}");
        assert!(stop["nudge"].is_null(), "{stop}");
    }
}
