use crate::existing_steps;
use crate::fixture;

// Adapted from the review's hollow-extra-test reproduction.
#[test]
fn extra_work_tests_that_pass_at_head_are_refused() {
    if fixture::isolated(
        "existing_work_regressions::extra_work_tests_that_pass_at_head_are_refused",
    ) {
        return;
    }
    let run = existing_steps::Run::open_with_request(
        true,
        false,
        false,
        false,
        Some("Also return seven from an extra answer"),
    );
    run.repo
        .commit("tests/extra.rs", "#[test]\nfn extra() { assert!(true); }\n");
    let reply = run.call(&["done"]);
    assert_eq!(
        reply["refusal"]["code"], "base-proof-passes-at-head",
        "{reply}"
    );
    assert_eq!(
        reply["refusal"]["message"],
        "These new tests already pass, so they prove nothing about the extra work."
    );
    assert_eq!(
        reply["refusal"]["next"],
        "If the request asks for more than the commits do, make a test fail until `build` writes the code, then call done. If it does not, ask the owner to stop this run with the `confirm` action, kind `stop`, commit these tests, and start again."
    );
    assert!(run.dir().join("output/base-proof/run-c1.log").exists());
    assert!(run.dir().join("output/base-proof/run-c2.log").exists());
    assert!(!run.dir().join("frozen.json").exists());
}

#[test]
fn no_new_tests_after_head_skips_the_head_run() {
    if fixture::isolated("existing_work_regressions::no_new_tests_after_head_skips_the_head_run") {
        return;
    }
    let run = existing_steps::Run::open_with_request(
        true,
        false,
        false,
        false,
        Some("Check the existing answer behavior"),
    );
    run.prove();
    assert!(run.evidence("base-proof", "base-proof")["runC"].is_null());
    assert!(!run.dir().join("output/base-proof/run-c1.log").exists());
    assert!(!run.dir().join("output/base-proof/run-c2.log").exists());
}

#[test]
fn head_run_is_not_used_for_other_intent_sources() {
    if fixture::isolated("existing_work_regressions::head_run_is_not_used_for_other_intent_sources")
    {
        return;
    }
    let run = existing_steps::Run::open(true, false, false, false);
    run.repo
        .commit("tests/extra.rs", "#[test]\nfn extra() {}\n");
    run.prove();
    assert!(!run.dir().join("output/base-proof/run-c1.log").exists());
    assert!(!run.dir().join("output/base-proof/run-c2.log").exists());
}

#[test]
fn default_branch_with_nothing_ahead_is_no_existing_work() {
    let facts = serde_json::from_value(serde_json::json!({
        "detached":false,"openRun":false,"dirty":false,"originHead":true,"mergeBaseCount":1,
        "commitsAhead":0,"patchId":false,"otherTicket":false,"defaultBranch":"main"
    }))
    .unwrap();
    assert_eq!(
        adlc_core::existing_work::entry::decide(&facts)
            .unwrap_err()
            .code,
        "no-existing-work"
    );
}

#[test]
fn base_proof_evidence_write_failure_stays_not_ready() {
    if fixture::isolated(
        "existing_work_regressions::base_proof_evidence_write_failure_stays_not_ready",
    ) {
        return;
    }
    let run = existing_steps::Run::open(true, false, false, false);
    std::fs::create_dir(run.dir().join("base-proof.json")).unwrap();
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("Cannot save base-proof evidence"),
        "{reply}"
    );
}

#[test]
fn planner_question_with_the_reserved_intent_id_is_refused() {
    if fixture::isolated(
        "existing_work_regressions::planner_question_with_the_reserved_intent_id_is_refused",
    ) {
        return;
    }
    let run = existing_steps::Run::open_config_only(false);
    let questions = run
        .repo
        .0
        .join(format!(".adlc/changes/{}/questions.json", run.id));
    let write = |id: &str| {
        let question = serde_json::json!([{
            "id": id, "text": "Which format?", "options": ["Plain", "Rich"],
            "recommended": "Plain", "reason": "Fewer changes"
        }]);
        std::fs::write(&questions, question.to_string()).unwrap();
        run.commit_all();
        run.call(&["done"])
    };
    let reply = write("D1");
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    assert_eq!(
        reply["refusal"]["message"],
        "questions.json: Question D1 uses an id that is reserved for the intent answer. Planner questions start at D2."
    );
    assert_eq!(
        reply["refusal"]["next"],
        "Renumber the question to D2, the next free id, then call done."
    );
    let reply = write("D2");
    assert!(
        !reply["refusal"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("reserved"),
        "{reply}"
    );
}
