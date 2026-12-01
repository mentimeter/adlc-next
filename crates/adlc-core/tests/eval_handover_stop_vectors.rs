//! Runs `conformance/vectors/planning/eval-handover-stop.jsonl`: each kind of
//! eval stop names its own reason, and a handover stop counts apart from the
//! granted retries.
#[path = "support/planning_hygiene_vectors.rs"]
mod planning_hygiene_vectors;
mod support;

use adlc_conformance::fixture::Scratch;
use adlc_core::{engine::Engine, eval::EvalMode, git, state, steps};
use serde_json::{Value, json};

const FILE: &str = "planning/eval-handover-stop.jsonl";

fn ask(engine: &Engine, op: &str) -> Value {
    support::handle(engine, &json!({"op":op,"session":"eval-handover-stop"}))
}

fn inject(repo: &std::path::Path, run: &str, id: &str, options: &[&str]) {
    let discovered = git::discover(repo).unwrap();
    let dir = state::run_dir(&discovered.common_dir, run);
    let mut st = state::load(&discovered.common_dir, run).unwrap();
    st.questions.push(state::Question {
        id: id.into(),
        text: "Synthetic owner moment.".into(),
        options: options.iter().map(|s| (*s).into()).collect(),
        recommended: None,
        reason: None,
    });
    st.waiting_for = state::WaitingFor::Owner;
    state::save_atomic(&dir, &st).unwrap();
}

/// Settles the scenario's owner moments and returns the final status.
fn run(scenario: &str) -> Value {
    let repo = support::scratch_repo(&format!("eval-handover-stop-{scenario}"));
    // The eval config lives in a sibling folder, never inside the clone.
    let folder = Scratch::under(repo.parent().unwrap(), "eval");
    let path = folder.canonicalize().unwrap().join("config.json");
    let config = match scenario {
        "budget-exhausted" => json!({"handover":{"policy":"retry","retries":1}}),
        "stop-only" => json!({"handover":{"policy":"retry","retries":10}}),
        _ => json!({"questions":{"policy":"recommended"}}),
    };
    let mut config = config;
    config["schema"] = json!("adlc.eval/1");
    std::fs::write(&path, config.to_string()).unwrap();
    let engine = Engine::new(repo.path.clone(), steps::stubs())
        .with_eval(Some(EvalMode::load(&repo, &path).unwrap()));
    let started = support::handle(
        &engine,
        &json!({"op":"start","session":"eval-handover-stop","request":"Synthetic change"}),
    );
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap();
    let rounds: &[(&str, &[&str])] = match scenario {
        "budget-exhausted" => &[
            ("handover-review", &["retry", "stop"]),
            ("handover-review", &["retry", "stop"]),
        ],
        "stop-only" => &[("handover-review", &["stop"])],
        _ => &[("D1", &["CSV", "TSV"])],
    };
    for (id, options) in rounds {
        inject(&repo, run, id, options);
        ask(&engine, "next");
    }
    let status = ask(&engine, "status");
    drop(folder);
    status
}

#[test]
fn each_stop_names_its_reason_and_counts_apart_from_retries() {
    for scenario in ["budget-exhausted", "stop-only", "invalid-answer"] {
        let case = planning_hygiene_vectors::case(FILE, scenario);
        let expect = case.get("expect");
        let at = case.at();
        let status = run(scenario);
        assert_eq!(status["status"], "stopped", "{at}: {status}");
        assert_eq!(status["stopped"]["by"], "eval", "{at}: {status}");
        assert_eq!(
            status["stopped"]["policy"], expect["stoppedPolicy"],
            "{at}: {status}"
        );
        assert_eq!(
            status["stopped"]["reason"], expect["reason"],
            "{at}: {status}"
        );
        assert_eq!(
            status["interventions"], expect["interventions"],
            "{at}: {status}"
        );
        // The notice reports the stop, not an earlier simulated answer.
        assert_eq!(
            status["notice"],
            json!(format!(
                "The eval policy stopped this run at `{}`: `{}`.",
                status["stopped"]["moment"].as_str().unwrap(),
                expect["reason"].as_str().unwrap()
            )),
            "{at}: {status}"
        );
    }
}
