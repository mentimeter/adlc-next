use crate::existing_steps;
use crate::fixture;

// Adapted from the review's hollow-extra-test reproduction. A request that plans no extra work
// only certifies the commits, so the same passing test joins their proof without a restart.
#[test]
fn tests_that_pass_at_head_are_refused_only_for_extra_work() {
    if fixture::isolated(
        "retroactive_regressions::tests_that_pass_at_head_are_refused_only_for_extra_work",
    ) {
        return;
    }
    for (request, extra_work) in [
        ("Also return seven from an extra answer", true),
        ("Certify the commits on this branch", false),
    ] {
        let run = existing_steps::Run::open_with_request(true, false, false, false, Some(request));
        run.repo
            .commit("tests/extra.rs", "#[test]\nfn extra() { assert!(true); }\n");
        let reply = run.call(&["done"]);
        if !extra_work {
            assert_eq!(reply["step"], "build", "{reply}");
            assert!(
                run.evidence("base-proof", "base-proof")["runC"].is_null(),
                "{reply}"
            );
            assert!(!run.dir().join("output/base-proof/run-c1.log").exists());
            continue;
        }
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
            "The approved spec marks extra work `Not built yet:`. Make a test for that work fail until `build` writes the code, then call done."
        );
        assert!(run.dir().join("output/base-proof/run-c1.log").exists());
        assert!(run.dir().join("output/base-proof/run-c2.log").exists());
        assert!(!run.dir().join("frozen.json").exists());
    }
}

#[test]
fn base_proof_evidence_write_failure_stays_not_ready() {
    if fixture::isolated(
        "retroactive_regressions::base_proof_evidence_write_failure_stays_not_ready",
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
fn retroactive_build_names_the_premortem_cover_record() {
    if fixture::isolated(
        "retroactive_regressions::retroactive_build_names_the_premortem_cover_record",
    ) {
        return;
    }
    let run = existing_steps::Run::open(true, false, false, false);
    // The fixture's premortem accepts no item; give the run two accepted items, as an
    // accepted answer leaves them in the run folder.
    std::fs::write(
        run.dir().join("premortem.json"),
        serde_json::json!({"schema": "adlc.premortem/1", "source": "provider", "items": [
            {"kind": "ambiguity", "text": "The spec does not say what an empty answer returns."},
            {"kind": "failure-cause", "text": "A caller could read the old answer."}
        ]})
        .to_string(),
    )
    .unwrap();
    let packet = run.prove();
    let instruction = packet["instruction"].as_str().unwrap();
    assert!(instruction.contains("premortem-cover.json"), "{packet}");
    assert!(instruction.contains("premortem.json`"), "{packet}");
    assert!(!instruction.contains("{premortemFile}"), "{packet}");
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "premortem-cover", "{reply}");
    let reply = run.call(&["next"]);
    let brief = reply["dispatch"]["brief"].as_str().unwrap_or_default();
    assert!(brief.contains("premortem-cover.json"), "{reply}");
    assert!(!brief.contains("{premortemFile}"), "{reply}");
    run.repo.commit(
        &format!(
            ".adlc/changes/{}/premortem-cover.json",
            adlc_evidence::run_folder::name(&run.id, None)
        ),
        &serde_json::json!({"schema": "adlc.premortem-cover/1", "items": [
            {"item": 1, "status": "covered", "by": "tests/expected.rs: expected"},
            {"item": 2, "status": "dismissed", "reason": "The change keeps one answer."}
        ]})
        .to_string(),
    );
    assert_eq!(run.call(&["done"])["step"], "static-checks");
}

#[test]
fn planner_question_with_the_reserved_intent_id_is_refused() {
    if fixture::isolated(
        "retroactive_regressions::planner_question_with_the_reserved_intent_id_is_refused",
    ) {
        return;
    }
    let run = existing_steps::Run::open_config_only(false);
    let questions = run.repo.0.join(format!(
        ".adlc/changes/{}/questions.json",
        adlc_evidence::run_folder::name(&run.id, None)
    ));
    let write = |id: &str| {
        let question = serde_json::json!([{
            "id": id, "text": "Which format?", "options": [{"label":"Plain","effect":"Text shows without styles."},{"label":"Rich","effect":"Text keeps its styles."}],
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
