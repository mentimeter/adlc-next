//! Runs `conformance/vectors/planning/eval-stop-reply.jsonl`: an eval stop
//! caused by a refusal replies with that refusal; a policy stop replies with
//! the stopped packet.
use crate::planning_hygiene_vectors;
use crate::support;

use adlc_conformance::{fixture::Scratch, vectors::Case};
use adlc_core::{engine::Engine, eval::EvalMode, git, state};
use serde_json::{Value, json};

const FILE: &str = "planning/eval-stop-reply.jsonl";

fn ask(engine: &Engine, op: &str) -> Value {
    support::handle(engine, &json!({"op":op,"session":"eval-stop"}))
}

/// Plans with one planner question under `policy`. With `broken_models`, the
/// models config is broken before the `done` that opens the question, so the
/// settlement fails when it builds the planner dispatch.
fn settle(label: &str, policy: Value, broken_models: bool) -> (Value, state::RunState) {
    let repo = support::scratch_repo(label);
    // The eval config lives in a sibling folder, never inside the clone.
    let folder = Scratch::under(repo.parent().unwrap(), "eval");
    let path = folder.canonicalize().unwrap().join("config.json");
    std::fs::write(
        &path,
        json!({"schema":"adlc.eval/1","questions":policy}).to_string(),
    )
    .unwrap();
    let engine = Engine::new(repo.path.clone(), adlc_core::planning::table())
        .with_eval(Some(EvalMode::load(&repo, &path).unwrap()));
    let started = support::handle(
        &engine,
        &json!({"op":"start","session":"eval-stop","request":"Synthetic change",
            "capabilities":{"modelPerDispatch":true}}),
    );
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap().to_owned();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    support::planning::write_plan(&repo, &run);
    std::fs::write(
        repo.join(format!(".adlc/changes/{run_folder}/questions.json")),
        json!([{
            "id":"D1","text":"Which format?","options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],
            "recommended":"CSV","reason":"Portable."
        }])
        .to_string(),
    )
    .unwrap();
    let first = ask(&engine, "done");
    assert!(
        support::planning::commit_after_refusal(&repo, &first),
        "{first}"
    );
    if broken_models {
        std::fs::write(repo.join(".adlc/config.json"), "{").unwrap();
    }
    let reply = ask(&engine, "done");
    let discovered = git::discover(&repo).unwrap();
    let st = state::find_run(
        &discovered.common_dir,
        discovered.branch.as_deref().unwrap(),
    )
    .unwrap();
    drop(folder);
    (reply, st)
}

fn check(case: &Case, reply: &Value, st: &state::RunState) {
    let expect = case.get("expect");
    let at = case.at();
    assert_eq!(reply["ok"], expect["ok"], "{at}: {reply}");
    match expect.get("refusalCode") {
        Some(code) => assert_eq!(reply["refusal"]["code"], *code, "{at}: {reply}"),
        None => assert!(reply["refusal"].is_null(), "{at}: {reply}"),
    }
    assert_eq!(reply["status"], "stopped", "{at}: {reply}");
    assert_eq!(reply["stopped"]["by"], "eval", "{at}: {reply}");
    assert_eq!(
        reply["stopped"]["policy"], expect["stoppedPolicy"],
        "{at}: {reply}"
    );
    assert!(reply["questions"].is_null(), "{at}: {reply}");
    // Either reply leaves the same terminal state.
    assert_eq!(st.status, state::RunStatus::Stopped, "{at}");
    assert!(st.questions.is_empty(), "{at}");
    assert_eq!(
        st.stopped.as_ref().unwrap()["policy"],
        expect["stoppedPolicy"],
        "{at}"
    );
}

#[test]
fn a_refusal_that_stops_the_run_is_the_reply() {
    let case = planning_hygiene_vectors::case(FILE, "error-stop");
    let (reply, st) = settle("eval-stop-error", json!({"policy":"recommended"}), true);
    assert!(
        reply["stopped"]["reason"]
            .as_str()
            .unwrap()
            .starts_with("config: "),
        "{reply}"
    );
    check(&case, &reply, &st);
}

#[test]
fn a_policy_stop_replies_with_the_stopped_packet() {
    let case = planning_hygiene_vectors::case(FILE, "policy-stop");
    let (reply, st) = settle("eval-stop-policy", json!({"policy":"stop"}), false);
    assert!(
        reply["instruction"]
            .as_str()
            .unwrap()
            .starts_with("The eval policy stopped this run at `questions`:"),
        "{reply}"
    );
    check(&case, &reply, &st);
}
