mod support;

use adlc_core::{
    engine::Engine,
    git, state,
    steps::{CheckCtx, Dispatch, Outcome, Step, StepTable},
};
use serde_json::{Value, json};
use std::{fs, path::PathBuf};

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
}

impl Fixture {
    fn new(role: &str) -> (Self, Value) {
        let path = support::scratch_repo("in-flight");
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
    let path = support::scratch_repo("later-offer");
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
    let engine = Engine::new(path.clone(), table);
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
            "A {role} is still running for {}. Wait for it to return, then call done.",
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
