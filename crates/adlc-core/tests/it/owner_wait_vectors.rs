//! Runs `conformance/vectors/planning/owner-wait.jsonl`: a packet that waits
//! for the owner has no planner dispatch, and an eval answer names the policy.
use crate::planning_hygiene_vectors;
use crate::support;

use adlc_conformance::{fixture::Scratch, vectors::Case};
use adlc_core::{engine::Engine, eval::EvalMode};
use serde_json::{Value, json};

const FILE: &str = "planning/owner-wait.jsonl";

fn ask(engine: &Engine, op: &str) -> Value {
    support::handle(engine, &json!({"op":op,"session":"owner-wait"}))
}

/// Plans with one planner question and returns the reply to the second
/// `done`, after the plan files are committed.
fn plan_with_a_question(label: &str, eval: bool) -> Value {
    let repo = support::scratch_repo(label);
    let mut _folder: Option<Scratch> = None;
    let mut engine = Engine::new(repo.path.clone(), adlc_core::planning::table());
    if eval {
        // The eval config lives in a sibling folder, never inside the clone.
        let folder = Scratch::under(repo.parent().unwrap(), "eval");
        let path = folder.canonicalize().unwrap().join("config.json");
        std::fs::write(
            &path,
            json!({"schema":"adlc.eval/1","questions":{"policy":"recommended"}}).to_string(),
        )
        .unwrap();
        engine = engine.with_eval(Some(EvalMode::load(&repo, &path).unwrap()));
        _folder = Some(folder);
    }
    let started = support::handle(
        &engine,
        &json!({"op":"start","session":"owner-wait","request":"Synthetic change"}),
    );
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    support::planning::write_plan(&repo, run);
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
    let reply = ask(&engine, "done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["step"], "questions", "{reply}");
    // `next` must build the same packet as the reply to `done`.
    let next = ask(&engine, "next");
    for field in ["waitingFor", "dispatch", "instruction"] {
        assert_eq!(reply[field], next[field], "{field}: {reply}");
    }
    reply
}

fn check(case: &Case, reply: &Value) {
    let expect = case.get("expect");
    assert_eq!(reply["waitingFor"], expect["waitingFor"], "{}", case.at());
    match expect["dispatch"].as_str().unwrap() {
        "none" => assert!(reply["dispatch"].is_null(), "{}: {reply}", case.at()),
        role => assert_eq!(reply["dispatch"]["role"], role, "{}: {reply}", case.at()),
    }
    let instruction = reply["instruction"].as_str().unwrap();
    for part in expect["instructionIncludes"].as_array().unwrap() {
        let part = part.as_str().unwrap();
        assert!(
            instruction.contains(part),
            "{}: {part}: {instruction}",
            case.at()
        );
    }
    for part in expect["instructionExcludes"].as_array().unwrap() {
        let part = part.as_str().unwrap();
        assert!(
            !instruction.contains(part),
            "{}: {part}: {instruction}",
            case.at()
        );
    }
}

#[test]
fn planner_questions_wait_for_the_owner_without_a_dispatch() {
    let case = planning_hygiene_vectors::case(FILE, "planner-questions");
    let reply = plan_with_a_question("owner-wait-questions", false);
    assert_eq!(reply["questions"][0]["id"], "D1", "{reply}");
    check(&case, &reply);
}

#[test]
fn eval_answers_name_the_policy_and_dispatch_the_planner() {
    let case = planning_hygiene_vectors::case(FILE, "eval-answered");
    let reply = plan_with_a_question("owner-wait-eval", true);
    assert!(reply["questions"].is_null(), "{reply}");
    check(&case, &reply);
}
