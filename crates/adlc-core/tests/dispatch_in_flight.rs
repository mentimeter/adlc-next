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
fn dispatching_holder_does_not_become_builder_on_return() {
    let (f, _) = Fixture::new("builder");
    f.tool("holder", None, "task");
    let repo = git::discover(&f.path).unwrap();
    state::record_parent(&repo.common_dir, "holder", "other").unwrap();
    let mut st = state::load(&repo.common_dir, &f.run).unwrap();
    st.session = "other".into();
    st.include_session(&repo.common_dir, "other");
    state::save_atomic(&f.dir, &st).unwrap();
    f.waiting(&f.ask("holder", "next", json!({})), "builder");
    let st = state::load(&repo.common_dir, &f.run).unwrap();
    assert_eq!(st.builder, None);
}
