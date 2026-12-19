//! A turn end while a dispatched subagent still works is no reminder (contract §7.2).
use crate::support;

use adlc_core::{
    engine::Engine,
    git, state,
    steps::{CheckCtx, Dispatch, Outcome, Step, StepTable},
};
use serde_json::{Value, json};
use std::{fs, path::PathBuf};

const WAIT: &str = "A subagent you dispatched is still working. To wait for it, end your turn now: this hook lets the next turn end pass, and the subagent's return wakes you. Do not poll it with a shell loop. When it returns, call done.";
const HOLD: &str = "The subagent may still be editing the working tree. Until it returns, do not commit, stash or push, even when another hook asks you to: the run's steps decide commits and pushes, and done's reply names what to commit.";

fn output(run: &str) -> String {
    let run_folder = adlc_evidence::run_folder::name(run, None);
    format!(".adlc/changes/{run_folder}/premortem.json")
}

fn premortem(_: &CheckCtx) -> Option<Dispatch> {
    Some(Dispatch {
        role: "premortem".into(),
        model: None,
        effort: None,
        brief: "Write the premortem.",
        input: None,
    })
}

fn planner(_: &CheckCtx) -> Option<Dispatch> {
    Some(Dispatch {
        role: "planner".into(),
        model: None,
        effort: None,
        brief: "Make a plan.",
        input: None,
    })
}

fn fixer(_: &CheckCtx) -> Option<Dispatch> {
    Some(Dispatch {
        role: "fixer".into(),
        model: None,
        effort: None,
        brief: "Fix the confirmed findings.",
        input: None,
    })
}

fn check(ctx: &CheckCtx) -> Outcome {
    if ctx.top.join(output(ctx.run)).exists() {
        Outcome::Pass
    } else {
        Outcome::Waiting {
            message: "The premortem subagent has not written its file.".into(),
        }
    }
}

fn fix_check(_: &CheckCtx) -> Outcome {
    Outcome::NotReady {
        message: "The test rerun after the last fix failed.".into(),
        next: "Call next to dispatch the fixer again.".into(),
    }
}

struct Fixture {
    path: PathBuf,
    dir: PathBuf,
    engine: Engine,
    run: String,
    // Keep the guard last so its dependents drop first.
    _scratch: adlc_conformance::fixture::Scratch,
}

impl Fixture {
    fn new() -> Self {
        Self::with("premortem")
    }

    fn with(step: &'static str) -> Self {
        let scratch = support::scratch_repo("dispatch-wait");
        let path = scratch.path.clone();
        let (role, dispatch): (_, fn(&CheckCtx) -> Option<Dispatch>) = match step {
            "premortem" => ("premortem", premortem),
            "fix" => ("fixer", fixer),
            _ => ("planner", planner),
        };
        let step_check: fn(&CheckCtx) -> Outcome = if step == "fix" { fix_check } else { check };
        let table = StepTable::new(vec![
            Step {
                id: step,
                instruction: "Dispatch the subagent, then call done.",
                may_write: &["**"],
                why: "Test a background subagent.",
                check: step_check,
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
        assert_eq!(started["dispatch"]["role"], role, "{started}");
        let run = started["run"].as_str().unwrap().to_string();
        let repo = git::discover(&path).unwrap();
        let dir = state::run_dir(&repo.common_dir, &run);
        Self {
            path,
            dir,
            engine,
            run,
            _scratch: scratch,
        }
    }

    fn ask(&self, session: &str, op: &str, extra: Value) -> Value {
        let mut request = extra;
        request["session"] = json!(session);
        request["op"] = json!(op);
        support::handle(&self.engine, &request)
    }

    fn dispatch_call(&self) {
        let reply = self.ask(
            "holder",
            "tool-before",
            json!({"parentSession":null,"tool":"task","args":{"prompt":"Write the premortem."}}),
        );
        assert_eq!(reply["decision"], "allow", "{reply}");
    }

    /// A Claude Code stop: the first stop of a turn, then the stop after a block.
    fn stop(&self, active: bool) -> Value {
        let extra = if active {
            json!({"stopHookActive":true})
        } else {
            json!({})
        };
        let reply = self.ask("holder", "turn-ended", extra);
        assert_eq!(reply["ok"], true, "{reply}");
        reply
    }

    fn state(&self) -> state::RunState {
        let repo = git::discover(&self.path).unwrap();
        state::load(&repo.common_dir, &self.run).unwrap()
    }

    fn nudges(&self) -> u32 {
        self.state().nudges.get("premortem").copied().unwrap_or(0)
    }

    fn write_output(&self) {
        let file = self.path.join(output(&self.run));
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, r#"{"items":[]}"#).unwrap();
    }

    /// Moves the dispatch call back in time by `ms`.
    fn age(&self, ms: u64) {
        let path = self.dir.join("dispatch-wait.json");
        let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let issued = record["issuedAt"].as_u64().unwrap();
        record["issuedAt"] = json!(issued.saturating_sub(ms));
        fs::write(path, record.to_string()).unwrap();
    }
}

const LIMIT_MS: u64 = 30 * 60_000;

#[test]
fn a_slow_subagent_across_several_turn_ends_raises_no_handover() {
    let f = Fixture::new();
    f.dispatch_call();
    let first = f.stop(false);
    assert_eq!(first["nudge"], WAIT, "{first}");
    let wake = first["wakeAfterMs"].as_u64().unwrap();
    assert!(
        wake > LIMIT_MS - 60_000 && wake <= LIMIT_MS + 1_000,
        "{first}"
    );
    // The agent answers the block and stops again, then wakes and stops more.
    for active in [true, true, false, true, false, false, true] {
        let reply = f.stop(active);
        assert!(reply["nudge"].is_null(), "{reply}");
    }
    let st = f.state();
    assert!(st.questions.is_empty(), "{:?}", st.questions);
    assert_eq!(st.waiting_for, state::WaitingFor::Agent);
    assert_eq!(f.nudges(), 0);
    assert!(st.flail.is_empty());
    // The file lands; the agent calls done and the step passes.
    f.write_output();
    let done = f.ask("holder", "done", json!({}));
    assert_eq!(done["step"], "after", "{done}");
}

#[test]
fn the_reminder_count_resets_when_the_output_lands() {
    let f = Fixture::new();
    // Two reminders before the dispatch call count as before.
    for _ in 0..2 {
        assert!(
            f.stop(false)["nudge"]
                .as_str()
                .unwrap()
                .starts_with("The open step is `premortem`.")
        );
    }
    assert_eq!(f.nudges(), 2);
    f.dispatch_call();
    assert_eq!(f.stop(false)["nudge"], WAIT);
    assert_eq!(f.nudges(), 2);
    f.write_output();
    // The dispatch returned: the next turn end is the first reminder again.
    for count in 1..=3 {
        let reply = f.stop(false);
        assert!(
            reply["nudge"]
                .as_str()
                .unwrap()
                .starts_with("The open step is `premortem`."),
            "{reply}"
        );
        assert_eq!(f.nudges(), count);
    }
    assert!(f.state().questions.is_empty());
    assert!(!f.dir.join("dispatch-wait.json").exists());
}

#[test]
fn a_child_turn_end_is_the_return() {
    let f = Fixture::new();
    f.stop(false);
    assert_eq!(f.nudges(), 1);
    f.dispatch_call();
    assert_eq!(f.stop(false)["nudge"], WAIT);
    f.ask("child", "turn-ended", json!({"parentSession":"holder"}));
    let reply = f.stop(false);
    assert!(
        reply["nudge"]
            .as_str()
            .unwrap()
            .starts_with("The open step is `premortem`."),
        "{reply}"
    );
    assert_eq!(f.nudges(), 1);
}

#[test]
fn a_subagent_hung_past_the_limit_raises_the_handover() {
    let f = Fixture::new();
    f.dispatch_call();
    assert_eq!(f.stop(false)["nudge"], WAIT);
    assert!(f.stop(true)["nudge"].is_null());
    f.age(LIMIT_MS);
    for count in 1..=3 {
        let reply = f.stop(false);
        assert!(
            reply["nudge"]
                .as_str()
                .unwrap()
                .starts_with("The open step is `premortem`."),
            "{reply}"
        );
        assert_eq!(f.nudges(), count);
    }
    let reply = f.stop(false);
    assert_eq!(
        reply["nudge"],
        "Call adlc_next with action next to see the owner question `handover-premortem`.",
        "{reply}"
    );
    let st = f.state();
    assert_eq!(st.waiting_for, state::WaitingFor::Owner);
    assert_eq!(st.questions[0].id, "handover-premortem");
}

#[test]
fn a_wake_past_the_limit_counts_as_a_turn_end() {
    let f = Fixture::new();
    f.dispatch_call();
    f.stop(false);
    let early = f.ask("holder", "turn-ended", json!({"wake":true}));
    assert!(early["nudge"].is_null(), "{early}");
    assert!(early["wakeAfterMs"].as_u64().is_some(), "{early}");
    assert_eq!(f.nudges(), 0);
    f.age(LIMIT_MS);
    let late = f.ask("holder", "turn-ended", json!({"wake":true}));
    assert!(
        late["nudge"]
            .as_str()
            .unwrap()
            .starts_with("The open step is `premortem`."),
        "{late}"
    );
    assert_eq!(f.nudges(), 1);
}

#[test]
fn an_offer_without_a_dispatch_call_counts_as_before() {
    let f = Fixture::new();
    for count in 1..=3 {
        f.stop(false);
        assert_eq!(f.nudges(), count);
    }
    let reply = f.stop(false);
    assert_eq!(
        reply["nudge"],
        "Call adlc_next with action next to see the owner question `handover-premortem`.",
        "{reply}"
    );
}

#[test]
fn a_planner_without_a_bound_child_waits_too() {
    let f = Fixture::with("draft");
    f.dispatch_call();
    // No child tool call yet: the holder's turn end keeps the planner record, so the turn
    // end stays silent until the child returns or the record expires.
    let first = f.stop(false);
    assert!(first["nudge"].is_null(), "{first}");
    assert!(first["wakeAfterMs"].as_u64().is_some(), "{first}");
    assert!(f.dir.join("dispatch.json").exists());
    for active in [true, false, false] {
        assert!(f.stop(active)["nudge"].is_null());
    }
    assert_eq!(f.state().nudges.get("draft").copied().unwrap_or(0), 0);
    assert!(f.state().questions.is_empty());
}

#[test]
fn a_claude_code_stop_while_the_subagent_works_says_to_wait_not_to_commit() {
    let f = Fixture::new();
    f.dispatch_call();
    let hold = format!("{WAIT} {HOLD}");
    let claude = |active: bool| {
        let reply = f.ask(
            "holder",
            "turn-ended",
            json!({"harness":"claude-code","stopHookActive":active}),
        );
        assert_eq!(reply["ok"], true, "{reply}");
        reply
    };
    // Each first stop of a turn says to wait, so another Stop hook's commit request waits too.
    for _ in 0..3 {
        let stop = claude(false);
        assert_eq!(stop["nudge"], hold, "{stop}");
        assert!(stop["wakeAfterMs"].is_number(), "{stop}");
        let blocked = claude(true);
        assert!(blocked["nudge"].is_null(), "{blocked}");
        assert!(blocked["wakeAfterMs"].is_number(), "{blocked}");
    }
    // Another harness keeps the told-once rule.
    assert!(f.stop(false)["nudge"].is_null());
    assert_eq!(f.nudges(), 0);
    assert!(f.state().questions.is_empty());
    // The output lands: the stop nudges for the step, without the hold.
    f.write_output();
    let after = claude(false);
    let nudge = after["nudge"].as_str().unwrap_or_default().to_string();
    assert!(nudge.contains("`premortem`"), "{after}");
    assert!(!nudge.contains(HOLD), "{after}");
}

/// A second fixer waits while the first one's dispatch is outstanding, for every session.
/// Each row brings the record to a state, then asks `next` from the holder and from a
/// resumed session. `true` means the packet still offers the fixer.
#[test]
fn a_second_fixer_waits_while_the_first_is_outstanding() {
    type Setup = fn(&Fixture);
    let rows: &[(&str, Setup, bool)] = &[
        ("offer without a dispatch call", |_| {}, true),
        ("dispatch call", |f| f.dispatch_call(), false),
        (
            "child turn end",
            |f| {
                f.dispatch_call();
                f.ask("child", "turn-ended", json!({"parentSession":"holder"}));
            },
            true,
        ),
        (
            "refused done without child turn end",
            |f| {
                f.dispatch_call();
                let done = f.ask("holder", "done", json!({}));
                assert_eq!(done["ok"], false, "{done}");
            },
            true,
        ),
        (
            "done naming a wrong step",
            |f| {
                f.dispatch_call();
                let done = f.ask("holder", "done", json!({"step":"after"}));
                assert_eq!(done["ok"], false, "{done}");
            },
            false,
        ),
        (
            "wait limit passed",
            |f| {
                f.dispatch_call();
                f.age(LIMIT_MS);
            },
            true,
        ),
        (
            "record missing",
            |f| {
                f.dispatch_call();
                fs::remove_file(f.dir.join("dispatch-wait.json")).unwrap();
            },
            true,
        ),
        (
            "replacement dispatch after child turn end",
            |f| {
                f.dispatch_call();
                f.ask("child", "turn-ended", json!({"parentSession":"holder"}));
                let reoffer = f.ask("holder", "next", json!({}));
                assert_eq!(reoffer["dispatch"]["role"], "fixer", "{reoffer}");
                f.dispatch_call();
            },
            false,
        ),
        (
            "replacement dispatch after refused done",
            |f| {
                f.dispatch_call();
                let done = f.ask("holder", "done", json!({}));
                assert_eq!(done["ok"], false, "{done}");
                let reoffer = f.ask("holder", "next", json!({}));
                assert_eq!(reoffer["dispatch"]["role"], "fixer", "{reoffer}");
                f.dispatch_call();
            },
            false,
        ),
        (
            "direct replacement dispatch after refused done",
            |f| {
                f.dispatch_call();
                let done = f.ask("holder", "done", json!({}));
                assert_eq!(done["ok"], false, "{done}");
                f.dispatch_call();
            },
            false,
        ),
        (
            "direct replacement dispatch after refused done and holder turn end",
            |f| {
                f.dispatch_call();
                let done = f.ask("holder", "done", json!({}));
                assert_eq!(done["ok"], false, "{done}");
                f.stop(false);
                assert!(!f.dir.join("dispatch-wait.json").exists());
                f.dispatch_call();
            },
            false,
        ),
        (
            "replacement dispatch after wait limit",
            |f| {
                f.dispatch_call();
                f.age(LIMIT_MS);
                let reoffer = f.ask("holder", "next", json!({}));
                assert_eq!(reoffer["dispatch"]["role"], "fixer", "{reoffer}");
                f.dispatch_call();
            },
            false,
        ),
        (
            "replacement dispatch after future call time",
            |f| {
                f.dispatch_call();
                let path = f.dir.join("dispatch-wait.json");
                let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                let issued = record["issuedAt"].as_u64().unwrap();
                record["issuedAt"] = json!(issued.saturating_add(60_000));
                fs::write(path, record.to_string()).unwrap();
                let reoffer = f.ask("holder", "next", json!({}));
                assert_eq!(reoffer["dispatch"]["role"], "fixer", "{reoffer}");
                f.dispatch_call();
            },
            false,
        ),
    ];
    for (case, setup, offered) in rows {
        let f = Fixture::with("fix");
        setup(&f);
        for session in ["holder", "resumed"] {
            let reply = f.ask(session, "next", json!({}));
            assert_eq!(reply["ok"], true, "{case}, {session}: {reply}");
            if *offered {
                assert_eq!(
                    reply["dispatch"]["role"], "fixer",
                    "{case}, {session}: {reply}"
                );
            } else {
                assert!(reply["dispatch"].is_null(), "{case}, {session}: {reply}");
                assert_eq!(
                    reply["waitingFor"], "subagent",
                    "{case}, {session}: {reply}"
                );
                assert_eq!(reply["quiet"], true, "{case}, {session}: {reply}");
                let instruction = reply["instruction"].as_str().unwrap_or_default();
                assert!(
                    instruction.contains(
                        "If it already returned, failed to start, or stopped, commit any fix and call done."
                    ),
                    "{case}, {session}: {reply}"
                );
            }
        }
    }
    // A fixer re-offer on `next` keeps the pending turn-end reminder reset.
    let fix = Fixture::with("fix");
    fix.stop(false);
    assert_eq!(fix.state().nudges.get("fix").copied().unwrap_or(0), 1);
    fix.dispatch_call();
    fix.ask("child", "turn-ended", json!({"parentSession":"holder"}));
    let reoffer = fix.ask("holder", "next", json!({}));
    assert_eq!(reoffer["dispatch"]["role"], "fixer", "{reoffer}");
    let stop = fix.stop(false);
    assert!(
        stop["nudge"]
            .as_str()
            .unwrap()
            .starts_with("The open step is `fix`."),
        "{stop}"
    );
    assert_eq!(fix.state().nudges.get("fix").copied().unwrap_or(0), 1);
    // Non-fixer dispatches keep their existing packet and turn-end return behaviour,
    // including a second dispatch call after return without re-arming.
    let other = Fixture::new();
    other.stop(false);
    assert_eq!(other.nudges(), 1);
    other.dispatch_call();
    let reply = other.ask("holder", "next", json!({}));
    assert_eq!(reply["dispatch"]["role"], "premortem", "{reply}");
    other.ask("child", "turn-ended", json!({"parentSession":"holder"}));
    let after_return = other.ask("holder", "next", json!({}));
    assert_eq!(
        after_return["dispatch"]["role"], "premortem",
        "{after_return}"
    );
    other.dispatch_call();
    let stop = other.stop(false);
    assert!(
        stop["nudge"]
            .as_str()
            .unwrap()
            .starts_with("The open step is `premortem`."),
        "{stop}"
    );
    assert_eq!(other.nudges(), 1);
}
