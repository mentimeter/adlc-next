// adlc-lint-ignore-file run-data-reference -- The tests name synthetic run folder paths in their fixtures.
use crate::review_support as support;
use adlc::{
    engine::Engine,
    steps::{CheckCtx, Outcome, Step, StepTable},
};
use serde_json::{Value, json};
use support::{Repo, StandIn};

fn check(ctx: &CheckCtx) -> Outcome {
    adlc::review_step::check_with_provider(
        ctx,
        Some(&StandIn {
            finding: true,
            ..Default::default()
        }),
    )
}
fn engine_step() -> Step {
    Step {
        id: "review",
        instruction: "Call done to review.",
        may_write: &["**"],
        why: "Synthetic review",
        check,
        dispatch: Some(adlc::review_step::dispatch),
    }
}
fn engine(repo: &Repo) -> Engine {
    Engine::new(
        repo.top.clone(),
        StepTable::new(vec![engine_step()]).unwrap(),
    )
}
fn ask(engine: &Engine, op: &str) -> Value {
    engine.handle(&json!({"session":"review-fixture","op":op,"request":"Synthetic change"}))
}
fn start(repo: &Repo, engine: &Engine) -> String {
    let reply = ask(engine, "start");
    let run = reply["run"].as_str().unwrap().to_owned();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    repo.write(
        &format!(".adlc/changes/{run_folder}/spec.md"),
        "Synthetic spec\n",
    );
    repo.write(&format!(".adlc/changes/{run_folder}/ticket.json"), "{}\n");
    adlc_packs::test_record::accept_planner_ticket(
        &repo.top,
        &adlc_evidence::run_folder::name(&run, None),
        &repo.top.join(format!(".git/adlc-next/runs/{run}")),
    )
    .unwrap();
    run
}
fn verdict(repo: &Repo, run: &str, outcome: &str) {
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let state = adlc_review::state::load(&dir).unwrap().unwrap();
    let verdicts = state
        .verifier_findings()
        .iter()
        .map(|f| json!({"id":f.id,"verdict":outcome,"reason":"Checked synthetic behavior","checked":{"paths":[f.path],"commands":[{"command":"cargo test","exit":0}]}}))
        .collect::<Vec<_>>();
    let changes = repo.top.join(format!(".adlc/changes/{run_folder}"));
    std::fs::create_dir_all(&changes).unwrap();
    std::fs::write(
        changes.join("review-verdicts.json"),
        json!({"verdicts":verdicts}).to_string(),
    )
    .unwrap();
    commit(repo);
}
fn commit(repo: &Repo) {
    support::git(&repo.top, &["add", "."]);
    support::git(
        &repo.top,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Synthetic committed review work",
        ],
    );
}

fn changed_tests_review_packet(case: &str) -> Value {
    let repo = Repo::default();
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check: |ctx| adlc::review_step::check_with_provider(ctx, None),
            ..adlc::review_step::step()
        }])
        .unwrap(),
    );
    let started = ask(&engine, "start");
    assert_eq!(started["step"], "review", "{started}");
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    review_signals(&repo, run, &["review"]);
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    repo.write(
        &format!(".adlc/changes/{run_folder}/ticket.json"),
        &ticket.to_string(),
    );
    adlc_packs::test_record::accept_planner_ticket(
        &repo.top,
        &adlc_evidence::run_folder::name(run, None),
        &dir,
    )
    .unwrap();
    let spec_path = format!(".adlc/changes/{run_folder}/spec.md");
    let spec = "# Ready\n\n## Intent\nRename a check.\n\n## Done when\nThe check keeps its behavior.\n\n## Out of scope\n- Other changes.\n\n## Changed tests\n- `tests/z.rs`: Rename the check.\n- `tests/a.rs`: Update the default.\n\n---\n\n## Appendix\n### Checks\nCheck 1: `git --version`\n";
    let spec = if case == "long-approved" {
        spec.replace(
            "Rename a check.\n\n## Done when",
            &format!("{}.\n\n## Done when", vec!["word"; 28].join(" ")),
        )
    } else {
        spec.to_string()
    };
    repo.write(&spec_path, &spec);
    commit(&repo);
    let covered = adlc::planning::covered_plan(&repo.top, run).unwrap();
    if case == "long-approved" {
        let parsed = adlc_ticket::spec::parse(&spec).unwrap();
        assert_eq!(
            covered.hash(),
            adlc_ticket::approval::covered_ticket(&parsed, &ticket).hash()
        );
    }
    let approval = adlc::planning::approval_statement(&repo.top, run, &covered).unwrap();
    adlc_evidence::append_person(&repo.top, run, approval, &adlc_evidence::Signer::Unsigned)
        .unwrap();
    assert!(adlc::planning::has_approval(&repo.top, run).unwrap());
    match case {
        "approved" | "long-approved" => {}
        "changed" => {
            repo.write(
                &spec_path,
                &spec.replace("Rename the check.", "Rename the test."),
            );
            assert!(!adlc::planning::has_approval(&repo.top, run).unwrap());
        }
        "broken-plan" => {
            repo.write(&spec_path, "The spec no longer parses.\n");
            assert!(adlc::planning::covered_plan(&repo.top, run).is_err());
        }
        "broken-approval" => {
            support::git(
                &repo.top,
                &["update-ref", &format!("refs/adlc/cert/{run}"), "HEAD"],
            );
            assert!(adlc::planning::has_approval(&repo.top, run).is_err());
        }
        _ => unreachable!(),
    }
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    if case == "broken-approval" {
        let ctx_folder = adlc_evidence::run_folder::name(run, None);
        // Isolate the optional review lookup from the engine's mandatory chain checks.
        let outcome = adlc::review_step::check_with_provider(
            &CheckCtx {
                eval: None,
                top: &repo.top,
                run,
                folder: &ctx_folder,
                state_dir: &dir,
                answers: &[],
                on_done: true,
            },
            None,
        );
        assert!(matches!(outcome, Outcome::Continue), "{outcome:?}");
    } else {
        let reviewing = ask(&engine, "done");
        assert_eq!(reviewing["ok"], true, "{reviewing}");
        assert_eq!(reviewing["step"], "review", "{reviewing}");
    }
    let packet = std::fs::read_to_string(dir.join("review-packet-tests.txt")).unwrap();
    let (_, data) = packet.split_once(adlc_review::packet::DATA_HEADER).unwrap();
    serde_json::from_str(data).unwrap()
}

#[test]
fn review_accepts_an_approved_long_spec_without_changing_its_digest() {
    assert_eq!(
        changed_tests_review_packet("long-approved")["changedTests"],
        json!([
            {"path":"tests/z.rs","reason":"Rename the check."},
            {"path":"tests/a.rs","reason":"Update the default."}
        ])
    );
}

#[test]
fn review_changed_tests_needs_the_current_approval_digest() {
    assert_eq!(
        changed_tests_review_packet("approved")["changedTests"],
        json!([
            {"path":"tests/z.rs","reason":"Rename the check."},
            {"path":"tests/a.rs","reason":"Update the default."}
        ])
    );
    assert!(
        changed_tests_review_packet("changed")
            .get("changedTests")
            .is_none()
    );
}

#[test]
fn review_changed_tests_ignores_a_broken_approval_record() {
    assert!(
        changed_tests_review_packet("broken-approval")
            .get("changedTests")
            .is_none()
    );
}

#[test]
fn why_and_review_select_tests_for_an_approved_fixture_edit() {
    let mut repo = Repo::default();
    repo.write("__tests__/cases.txt", "before\n");
    commit(&repo);
    repo.base = support::git(&repo.top, &["rev-parse", "HEAD"]);
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check: |ctx| adlc::review_step::check_with_provider(ctx, None),
            ..adlc::review_step::step()
        }])
        .unwrap(),
    );
    let started = ask(&engine, "start");
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    review_signals(&repo, run, &["review"]);
    let mut signals: Value =
        serde_json::from_slice(&std::fs::read(dir.join("signals.json")).unwrap()).unwrap();
    signals["signals"] =
        json!([{"id":"sensitive-code","from":"request","reason":"Synthetic risk"}]);
    signals["reviewers"] = json!(["security"]);
    std::fs::write(dir.join("signals.json"), signals.to_string()).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    repo.write(
        &format!(".adlc/changes/{run_folder}/ticket.json"),
        &ticket.to_string(),
    );
    adlc_packs::test_record::accept_planner_ticket(
        &repo.top,
        &adlc_evidence::run_folder::name(run, None),
        &dir,
    )
    .unwrap();
    let spec = "# Change\n\n## Intent\nChange fixture.\n\n## Done when\nFixture is ready.\n\n## Out of scope\n- Other work.\n\n## Changed tests\n- `__tests__/cases.txt`: Add a case.\n\n---\n\n## Appendix\n### Checks\nCheck 1: `git --version`\n";
    repo.write(&format!(".adlc/changes/{run_folder}/spec.md"), spec);
    commit(&repo);
    let covered = adlc::planning::covered_plan(&repo.top, run).unwrap();
    let statement = adlc::planning::approval_statement(&repo.top, run, &covered).unwrap();
    adlc_evidence::append_person(&repo.top, run, statement, &adlc_evidence::Signer::Unsigned)
        .unwrap();
    repo.write("__tests__/cases.txt", "before\nafter\n");
    commit(&repo);
    let head = support::git(&repo.top, &["rev-parse", "HEAD"]);
    let diff = adlc_signals::diff_between(&repo.top, &repo.base, &head).unwrap();
    let result = adlc_signals::diff_rules(&diff, &adlc_signals::RepoRules::default());
    assert!(
        !result
            .raised
            .iter()
            .any(|signal| signal.id == adlc_signals::SignalId::BehaviorChange)
    );
    assert!(
        !result
            .undecided
            .iter()
            .any(|signal| signal.id == adlc_signals::SignalId::BehaviorChange)
    );
    let why =
        || engine.handle(&json!({"session":"review-fixture","op":"why","step":"reviewer.tests"}));
    let before = why();
    assert_eq!(before["state"], "would-run", "{before}");
    assert_eq!(before["reasons"], json!([{"by":"approved-test"}]));
    let reply = ask(&engine, "done");
    assert_eq!(reply["ok"], true, "{reply}");
    let after = why();
    assert_eq!(after["state"], "chosen", "{after}");
    assert_eq!(after["reasons"], before["reasons"]);
    let packet = std::fs::read_to_string(dir.join("review-packet-tests.txt")).unwrap();
    assert!(packet.contains("Add a case."));
}

#[test]
fn keyless_reviewer_dispatch_uses_family_rule_model() {
    let repo = Repo::default();
    let policy = json!({"signing":{"mode":"unsigned"},"models":{"strengths":{"mid":["acme/mid","other/mid"]}}});
    repo.write(".adlc/config.json", &policy.to_string());
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check: |ctx| adlc::review_step::check_with_provider(ctx, None),
            ..adlc::review_step::step()
        }])
        .unwrap(),
    );
    let report = engine.handle(&json!({"session":"review-fixture","op":"start","request":"Synthetic change","capabilities":{"modelPerDispatch":true},"harness":{"modelNaming":"gateway","agents":["general"],"defaultAgent":"general"}}));
    assert_eq!(report["ok"], true, "{report}");
    let run = report["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    repo.write(
        &format!(".adlc/changes/{run_folder}/spec.md"),
        "Synthetic spec\n",
    );
    repo.write(&format!(".adlc/changes/{run_folder}/ticket.json"), "{}\n");
    adlc_packs::test_record::accept_planner_ticket(
        &repo.top,
        &adlc_evidence::run_folder::name(run, None),
        &repo.top.join(format!(".git/adlc-next/runs/{run}")),
    )
    .unwrap();
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let ctx_folder = adlc_evidence::run_folder::name(run, None);
    let ctx = CheckCtx {
        eval: None,
        top: &repo.top,
        run,
        folder: &ctx_folder,
        state_dir: &dir,
        answers: &[],
        on_done: true,
    };
    let _ = &ctx;
    let reply = ask(&engine, "done");
    // The child below sets the old gateway settings. ADLC reads none of them.
    assert_eq!(reply["dispatch"]["role"], "reviewer.correctness", "{reply}");
    if std::env::var_os("ADLC_TEST_REVIEW_PRIVACY_CHILD").is_some() {
        // Exercise the production review step, not only the injected provider path above.
        let repo = Repo::default();
        let engine = Engine::new(
            repo.top.clone(),
            StepTable::new(vec![adlc::review_step::step()]).unwrap(),
        );
        start(&repo, &engine);
        repo.write("src/a.rs", "changed\n");
        commit(&repo);
        let reply = ask(&engine, "done");
        assert_eq!(reply["dispatch"]["role"], "reviewer.correctness", "{reply}");
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "review::keyless_reviewer_dispatch_uses_family_rule_model",
            "--nocapture",
        ])
        .env("ADLC_TEST_REVIEW_PRIVACY_CHILD", "1")
        .env("ADLC_AI_GATEWAY_PRIVACY", "1")
        .env_remove("AI_GATEWAY_API_KEY")
        .env_remove("ADLC_JUDGE_URL")
        .env_remove("ADLC_JUDGE_API_KEY")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    adlc_conformance::test_env::assert_ran_one_test(&output);
    let config = adlc_models::ModelsConfig::from_config_json(Some(&policy.to_string())).unwrap();
    let role = adlc_models::Role::Reviewer("correctness".into());
    let expected = adlc_models::resolve_reviewer(
        &config,
        &role,
        &adlc_models::resolve(&config, &adlc_models::Role::Builder),
    );
    assert_eq!(reply["dispatch"]["gatewayModel"], expected.model.as_str());
    assert_ne!(expected.model, adlc_models::resolve(&config, &role).model);
    assert_eq!(reply["dispatch"]["model"], expected.model.as_str());
    assert_eq!(
        reply["mayWrite"],
        json!(
            ["correctness", "security", "spec-diff", "tests"]
                .map(|id| format!(".adlc/changes/{run_folder}/review-r1-{id}.json"))
        )
    );
}

#[test]
fn pinned_same_family_reviewer_dispatch_shows_advisory_note() {
    let repo = Repo::default();
    repo.write(".adlc/config.json", &json!({"signing":{"mode":"unsigned"},"models":{"strengths":{"mid":["acme/mid","globex/mid"]},"roles":{"reviewer.correctness":{"model":"acme/pinned","effort":"high"}}}}).to_string());
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check: |ctx| adlc::review_step::check_with_provider(ctx, None),
            ..adlc::review_step::step()
        }])
        .unwrap(),
    );
    let report = engine.handle(&json!({"session":"review-fixture","op":"start","request":"Synthetic change","capabilities":{"modelPerDispatch":true},"harness":{"modelNaming":"gateway","agents":["general"],"defaultAgent":"general"}}));
    assert_eq!(report["ok"], true, "{report}");
    let run = report["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    repo.write(
        &format!(".adlc/changes/{run_folder}/spec.md"),
        "Synthetic spec\n",
    );
    repo.write(&format!(".adlc/changes/{run_folder}/ticket.json"), "{}\n");
    adlc_packs::test_record::accept_planner_ticket(
        &repo.top,
        &adlc_evidence::run_folder::name(run, None),
        &repo.top.join(format!(".git/adlc-next/runs/{run}")),
    )
    .unwrap();
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    let reply = ask(&engine, "done");
    assert_eq!(reply["dispatch"]["role"], "reviewer.correctness", "{reply}");
    assert_eq!(reply["dispatch"]["model"], "acme/pinned");
    assert_eq!(reply["dispatch"]["gatewayModel"], "acme/pinned");
    assert_eq!(reply["dispatch"]["effort"], "high");
    let note = reply["dispatch"]["note"].as_str().unwrap();
    for expected in ["Kept pinned acme/pinned", "family (acme)", "use a strength"] {
        assert!(note.contains(expected), "{note}");
    }
}

fn assert_harness_model_evidence(model_per_dispatch: bool, harness: Value, expected: &str) {
    let repo = Repo::default();
    repo.write(".adlc/config.json", &json!({"signing":{"mode":"unsigned"},"models":{"strengths":{"mid":["acme/mid","other/mid"]}}}).to_string());
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check: |ctx| adlc::review_step::check_with_provider(ctx, None),
            ..adlc::review_step::step()
        }])
        .unwrap(),
    );
    let started = engine.handle(&json!({"session":"review-fixture","op":"start","request":"Synthetic change","capabilities":{"modelPerDispatch":model_per_dispatch},"harness":harness}));
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    repo.write(
        &format!(".adlc/changes/{run_folder}/spec.md"),
        "Synthetic spec\n",
    );
    repo.write(&format!(".adlc/changes/{run_folder}/ticket.json"), "{}\n");
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    adlc_packs::test_record::accept_planner_ticket(
        &repo.top,
        &adlc_evidence::run_folder::name(run, None),
        &dir,
    )
    .unwrap();
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    let reply = ask(&engine, "done");
    // One packet names every reviewer, each with its own title and model.
    let dispatches = reply["dispatches"].as_array().unwrap();
    assert_eq!(dispatches.len(), 4, "{reply}");
    assert_eq!(reply["dispatch"], dispatches[0], "{reply}");
    for ((id, words), dispatch) in [
        ("correctness", "Correctness"),
        ("security", "Security"),
        ("spec-diff", "Spec diff"),
        ("tests", "Tests"),
    ]
    .into_iter()
    .zip(dispatches)
    {
        assert_eq!(dispatch["role"], format!("reviewer.{id}"), "{reply}");
        assert_eq!(dispatch["title"], format!("P5 Review · {words}"), "{reply}");
        assert_eq!(
            dispatch["model"].is_null(),
            expected == "unknown",
            "{reply}"
        );
    }
    for path in reply["mayWrite"].as_array().unwrap() {
        repo.write(path.as_str().unwrap(), r#"{"findings":[],"complete":true}"#);
    }
    commit(&repo);
    let reply = ask(&engine, "done");
    assert!(reply["step"].is_null(), "{reply}");
    let chain = adlc_evidence::read_chain(&repo.top, run).unwrap();
    let review = chain
        .iter()
        .map(|(_, bytes)| serde_json::from_slice::<adlc_evidence::Statement>(bytes).unwrap())
        .find(|s| s.predicate.step == "review")
        .unwrap();
    assert_eq!(
        review
            .predicate
            .reviewers
            .iter()
            .map(|reviewer| reviewer.id.as_str())
            .collect::<Vec<_>>(),
        ["correctness", "security", "spec-diff", "tests"]
    );
    assert!(
        review
            .predicate
            .reviewers
            .iter()
            .all(|r| r.model == expected),
        "{:?}",
        review.predicate.reviewers
    );
    assert_eq!(
        review.predicate.missing_capabilities,
        // Every harness-route statement lacks proof of the model, mapped or not.
        if expected == "unknown" {
            vec!["reviewer-other-family", "reviewer-model-proof"]
        } else {
            vec!["reviewer-model-proof"]
        }
    );
}

#[test]
fn keyless_reviewer_without_model_per_dispatch_records_unknown_model() {
    assert_harness_model_evidence(
        false,
        json!({"modelNaming":"gateway","agents":["general"],"defaultAgent":"general"}),
        "unknown",
    );
}

#[test]
fn reviewer_variant_keeps_the_gateway_model_in_evidence() {
    let repo = Repo::default();
    repo.write(
        ".adlc/config.json",
        &json!({"signing":{"mode":"unsigned"},"models":{"roles":{"reviewer":{"model":"acme/reviewer","effort":"high"}}}}).to_string(),
    );
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check: |ctx| adlc::review_step::check_with_provider(ctx, None),
            ..adlc::review_step::step()
        }])
        .unwrap(),
    );
    let started = engine.handle(&json!({
        "session":"review-fixture","op":"start","request":"Synthetic change",
        "capabilities":{"modelPerDispatch":true},
        "harness":{"modelProvider":"bridge","modelNaming":"provider-prefix","agents":["general"],"defaultAgent":"general"}
    }));
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    repo.write(
        &format!(".adlc/changes/{run_folder}/spec.md"),
        "Synthetic spec\n",
    );
    repo.write(&format!(".adlc/changes/{run_folder}/ticket.json"), "{}\n");
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    adlc_packs::test_record::accept_planner_ticket(
        &repo.top,
        &adlc_evidence::run_folder::name(run, None),
        &dir,
    )
    .unwrap();
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    let reply = ask(&engine, "done");
    assert_eq!(reply["dispatch"]["role"], "reviewer.correctness", "{reply}");
    assert_eq!(reply["dispatch"]["model"], "bridge/acme/reviewer#high");
    let recorded: Value = serde_json::from_slice(
        &std::fs::read(dir.join("review-model-r1-correctness.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(recorded, "acme/reviewer");
}

/// On a harness that reports tool calls and subagents, `done` takes a reviewer answer only
/// after the holder's subagent call for that reviewer (contract §6, "Review: proof of
/// reviewer answers and verdicts").
#[test]
fn keyless_answer_needs_the_holders_subagent_call_where_the_harness_reports_it() {
    let repo = Repo::default();
    repo.write(
        ".adlc/config.json",
        &json!({"signing":{"mode":"unsigned"}}).to_string(),
    );
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check: |ctx| adlc::review_step::check_with_provider(ctx, None),
            ..adlc::review_step::step()
        }])
        .unwrap(),
    );
    let started = engine.handle(&json!({"session":"review-fixture","op":"start","request":"Synthetic change","capabilities":{"toolHook":true,"subagents":true}}));
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    repo.write(
        &format!(".adlc/changes/{run_folder}/spec.md"),
        "Synthetic spec\n",
    );
    repo.write(&format!(".adlc/changes/{run_folder}/ticket.json"), "{}\n");
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    adlc_packs::test_record::accept_planner_ticket(
        &repo.top,
        &adlc_evidence::run_folder::name(run, None),
        &dir,
    )
    .unwrap();
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    let reply = ask(&engine, "done");
    let dispatches = reply["dispatches"].as_array().unwrap().clone();
    assert_eq!(dispatches.len(), 4, "{reply}");
    // The main agent writes every answer itself.
    for path in reply["mayWrite"].as_array().unwrap() {
        repo.write(path.as_str().unwrap(), r#"{"findings":[],"complete":true}"#);
    }
    commit(&repo);
    let refused = ask(&engine, "done");
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    for id in ["correctness", "security", "spec-diff", "tests"] {
        assert!(
            refused["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains(&format!("ADLC saw no subagent call for reviewer.{id}")),
            "{refused}"
        );
    }
    assert_eq!(
        refused["refusal"]["next"],
        "Dispatch only reviewer.correctness, reviewer.security, reviewer.spec-diff, reviewer.tests as given, then call done.",
        "{refused}"
    );
    // Parallel calls count as serial calls do: each names its own reviewer's packet, in any
    // order. Three calls leave the security reviewer unproven.
    let call = |dispatch: &Value| {
        let brief = dispatch["brief"].as_str().unwrap();
        let call = engine.handle(&json!({"session":"review-fixture","op":"tool-before","parentSession":null,"tool":"task","args":{"description":"The agent's own name","prompt":brief}}));
        assert_eq!(call["decision"], "allow", "{call}");
        assert_eq!(call["title"], dispatch["title"], "{call}");
    };
    for dispatch in [&dispatches[3], &dispatches[2], &dispatches[0]] {
        call(dispatch);
    }
    let refused = ask(&engine, "done");
    let message = refused["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("ADLC saw no subagent call for reviewer.security")
            && !message.contains("reviewer.correctness")
            && !message.contains("reviewer.spec-diff")
            && !message.contains("reviewer.tests"),
        "{refused}"
    );
    assert!(
        refused["refusal"]["next"]
            .as_str()
            .unwrap()
            .starts_with("Dispatch reviewer.security as given"),
        "{refused}"
    );
    call(&dispatches[1]);
    let reply = ask(&engine, "done");
    assert!(reply["step"].is_null(), "{reply}");
}

#[test]
fn keyless_mapped_reviewer_records_the_dispatched_model() {
    assert_harness_model_evidence(
        true,
        json!({"modelNaming":"gateway","agents":["general"],"defaultAgent":"general"}),
        "other/mid",
    );
}

#[test]
fn verifier_and_fixer_may_write_and_commit_round_answers_through_the_guard() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    let root = adlc::git::discover(&repo.top).unwrap().top;
    let verdicts = format!(".adlc/changes/{run_folder}/review-verdicts.json");
    // The verifier may write and commit only its own answer file.
    assert_eq!(
        write_decision(&engine, &repo, &verdicts)["decision"],
        "allow"
    );
    let decision = engine.handle(&json!({"session":"review-fixture","op":"tool-before","tool":"bash","args":{"command":format!("git commit -m Review -- {verdicts}"),"workdir":root}}));
    assert_eq!(
        decision["decision"], "allow",
        "verifier verdicts: {decision}"
    );
    for other in [
        format!(".adlc/changes/{run_folder}/review-r1-correctness.json"),
        "src/a.rs".into(),
    ] {
        let decision = write_decision(&engine, &repo, &other);
        assert_eq!(decision["decision"], "deny", "verifier {other}: {decision}");
        let decision = engine.handle(&json!({"session":"review-fixture","op":"tool-before","tool":"bash","args":{"command":format!("git commit -m Review -- {other}"),"workdir":root}}));
        assert_eq!(
            decision["decision"], "deny",
            "verifier commit {other}: {decision}"
        );
    }
    // The fixer keeps its allowed write scope.
    verdict(&repo, &run, "confirmed");
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");
    for round in [1, 2] {
        let path = format!(".adlc/changes/{run_folder}/review-r{round}-correctness.json");
        let decision = write_decision(&engine, &repo, &path);
        assert_eq!(decision["decision"], "allow", "fixer: {decision}");
        let decision = engine.handle(&json!({"session":"review-fixture","op":"tool-before","tool":"bash","args":{"command":format!("git commit -m Review -- {path}"),"workdir":root}}));
        assert_eq!(decision["decision"], "allow", "fixer: {decision}");
    }
}

#[test]
fn fixer_adds_a_new_test_file_without_owner() {
    fn check_test_finding(ctx: &CheckCtx) -> Outcome {
        let answer = if ctx.top.join("tests/regression.rs").exists() {
            json!({"findings":[]})
        } else {
            json!({"findings":[{"severity":"high","path":"src/a.rs","line":1,"text":"Add a regression test for the changed behavior."}]})
        };
        adlc::review_step::check_with_provider(ctx, Some(&support::FixedReply(answer)))
    }
    let repo = Repo::default();
    repo.write(
        ".adlc/config.json",
        r#"{"review":{"rounds":2},"signing":{"mode":"unsigned"}}"#,
    );
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![
            Step {
                check: check_test_finding,
                ..adlc::review_step::step()
            },
            Step {
                id: "build",
                instruction: "Continue after review.",
                may_write: &["**"],
                why: "Synthetic next step",
                check: |_| Outcome::Continue,
                dispatch: None,
            },
        ])
        .unwrap(),
    );
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    verdict(&repo, &run, "confirmed");
    let fixing = ask(&engine, "done");
    assert_eq!(fixing["dispatch"]["role"], "fixer", "{fixing}");
    assert_eq!(fixing["mayWrite"], json!(["**"]));
    assert_eq!(
        write_decision(&engine, &repo, "tests/regression.rs")["decision"],
        "allow"
    );
    repo.write(
        "tests/regression.rs",
        "#[test]\nfn regression() { assert_eq!(2 + 2, 4); }\n",
    );
    commit(&repo);
    let reply = ask(&engine, "done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["step"], "build", "{reply}");
    assert_ne!(reply["waitingFor"], "owner", "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let state = adlc_review::state::load(&dir).unwrap().unwrap();
    assert_eq!(state.round, 1);
    assert_eq!(state.phase, adlc_review::state::Phase::Passed);
}

#[test]
fn confirmed_finding_leads_to_fixer_dispatch() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    let reply = ask(&engine, "done");
    assert_eq!(reply["dispatch"]["role"], "verifier", "{reply}");
    verdict(&repo, &run, "confirmed");
    let reply = ask(&engine, "done");
    assert_eq!(reply["dispatch"]["role"], "fixer", "{reply}");
    assert_eq!(reply["waitingFor"], "agent");
    assert!(
        reply["dispatch"]["brief"]
            .as_str()
            .unwrap()
            .contains("fresh context")
    );
}

const FULL_TESTS: &str = "git config --local --add fixture.review-tests full";
const SRC_TESTS: &str = "git config --local --add fixture.review-tests src";
const TEST_FILE_TESTS: &str = "git config --local --add fixture.review-tests tests";
const FAILING_TESTS: &str = "git config --local --get fixture.missing";

fn scoped_fix(scopes: Value, paths: &[&str]) -> (Repo, Engine, String) {
    let repo = Repo::default();
    repo.write(
        ".adlc/config.json",
        &json!({
            "signing":{"mode":"unsigned"},
            "test":{"command":FULL_TESTS,"scopes":scopes}
        })
        .to_string(),
    );
    commit(&repo);
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    verdict(&repo, &run, "confirmed");
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");
    for path in paths {
        repo.write(path, "fixed\n");
    }
    commit(&repo);
    (repo, engine, run)
}

fn rerun_commands(repo: &Repo) -> Vec<String> {
    let output = adlc_conformance::test_env::git()
        .current_dir(&repo.top)
        .args(["config", "--local", "--get-all", "fixture.review-tests"])
        .output()
        .unwrap();
    assert!(matches!(output.status.code(), Some(0 | 1)), "{output:?}");
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn review_rerun_uses_only_the_covering_scope() {
    let (repo, engine, _) = scoped_fix(
        json!([
            {"paths":["src/**"],"command":SRC_TESTS},
            {"paths":["tests/**"],"command":TEST_FILE_TESTS}
        ]),
        &["src/a.rs"],
    );
    assert_eq!(ask(&engine, "done")["ok"], true);
    assert_eq!(rerun_commands(&repo), ["src"]);
}

#[test]
fn review_rerun_uses_full_command_when_one_file_is_uncovered() {
    let (repo, engine, _) = scoped_fix(
        json!([{"paths":["src/**"],"command":SRC_TESTS}]),
        &["src/a.rs", "guide.md"],
    );
    assert_eq!(ask(&engine, "done")["ok"], true);
    assert_eq!(rerun_commands(&repo), ["full"]);
}

#[test]
fn review_rerun_refuses_a_fix_that_edits_frozen_config() {
    let (repo, engine, run) = scoped_fix(
        json!([{"paths":["src/**",".adlc/config.json"],"command":SRC_TESTS}]),
        &["src/a.rs"],
    );
    repo.write(
        ".adlc/config.json",
        &json!({"signing":{"mode":"unsigned"}, "test":{"command":FULL_TESTS}}).to_string(),
    );
    commit(&repo);
    let reply = ask(&engine, "done");
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("protected") && message.contains(".adlc/config.json"),
        "{reply}"
    );
    assert!(rerun_commands(&repo).is_empty());
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    assert_eq!(
        adlc_review::state::load(&dir).unwrap().unwrap().phase,
        adlc_review::state::Phase::Fixing
    );
}

#[test]
fn review_rerun_failure_counts_and_keeps_the_fixer() {
    let (repo, engine, run) = scoped_fix(
        json!([{"paths":["src/**"],"command":FAILING_TESTS}]),
        &["src/a.rs"],
    );
    let reply = ask(&engine, "done");
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(message.contains(FAILING_TESTS), "{reply}");
    assert!(message.contains("call done"), "{reply}");
    let status = ask(&engine, "status");
    assert_eq!(status["flail"]["count"], 1, "{status}");
    assert_eq!(status["waitingFor"], "agent", "{status}");
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let state = adlc_review::state::load(&dir).unwrap().unwrap();
    assert_eq!(state.phase, adlc_review::state::Phase::Fixing);
    assert_eq!(state.round, 1);
    #[cfg(unix)]
    review_rerun_timeout_rows();
}

/// Rows for a timed-out review rerun: a second `done` on the same tree does not start the
/// command again and asks the owner at once under `test.onFailure: "ask"`, without a try
/// (contract §6, "A test command that timed out on this tree").
#[cfg(unix)]
fn review_rerun_timeout_rows() {
    const COMMAND: &str = "./slow-review";
    let name = "review-rerun-timeout-ask";
    let repo = Repo::default();
    let config = json!({
        "signing":{"mode":"unsigned"},
        "test":{
            "command":COMMAND,
            "selection":"configured",
            "onFailure":"ask",
            "scopes":[{"paths":["src/**"],"command":COMMAND}]
        }
    });
    repo.write(".adlc/config.json", &config.to_string());
    repo.write(
        "slow-review",
        "#!/bin/sh\nprintf 'x\\n' >> .git/slow-calls\n[ -f .git/slow-now ] && exit 0\ntouch .git/slow-started\nwhile [ ! -f .git/slow-release ]; do :; done\nexit 0\n",
    );
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(
        repo.top.join("slow-review"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    commit(&repo);
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(
        ask(&engine, "done")["dispatch"]["role"],
        "verifier",
        "{name}"
    );
    verdict(&repo, &run, "confirmed");
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer", "{name}");
    repo.write("src/a.rs", "fixed\n");
    commit(&repo);
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let marker = repo.top.join(".git/slow-started");
    let advance_clock = clock.clone();
    let budget = adlc_packs::steps::STEP_BUDGET;
    let waiter = std::thread::spawn(move || {
        let limit = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !marker.exists() {
            if std::time::Instant::now() >= limit {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        advance_clock.advance(budget);
    });
    let first = ask(&engine, "done");
    waiter.join().unwrap();
    assert_eq!(first["ok"], false, "{name}: {first}");
    std::fs::write(repo.top.join(".git/slow-now"), "now\n").unwrap();
    let calls = |repo: &Repo| -> usize {
        std::fs::read_to_string(repo.top.join(".git/slow-calls"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    assert_eq!(calls(&repo), 1, "{name}");
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let before = ask(&engine, "status");
    let tries = before["flail"]["count"].as_u64().unwrap_or(0);
    let second = ask(&engine, "done");
    assert_eq!(
        calls(&repo),
        1,
        "{name}: the timed-out command ran again: {second}"
    );
    assert_eq!(second["ok"], false, "{name}: {second}");
    let next = second["refusal"]["next"].as_str().unwrap_or_default();
    assert!(next.contains("handover-review"), "{name}: {second}");
    let status = ask(&engine, "status");
    assert_eq!(status["waitingFor"], "owner", "{name}: {status}");
    let state = adlc_review::state::load(&dir).unwrap().unwrap();
    assert_eq!(state.phase, adlc_review::state::Phase::Fixing, "{name}");
    let third = ask(&engine, "done");
    assert_eq!(
        third["refusal"]["code"], "waiting-for-owner",
        "{name}: {third}"
    );
    let after = ask(&engine, "status");
    assert_eq!(
        after["flail"]["count"].as_u64().unwrap_or(0),
        tries,
        "{name}: {after}"
    );
    let ledger: Value =
        serde_json::from_slice(&std::fs::read(dir.join("test-overlap.json")).unwrap()).unwrap();
    let entry = ledger["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["result"] == "timeout")
        .expect("a timeout entry in the test ledger");
    assert_eq!(entry["step"], "review", "{name}");
    assert_eq!(entry["result"], "timeout", "{name}");
}

#[test]
fn fixer_sees_the_failing_rerun_and_is_not_told_to_run_it_first() {
    let (_repo, engine, _) = scoped_fix(
        json!([{"paths":["src/**"],"command":FAILING_TESTS}]),
        &["src/a.rs"],
    );
    let reply = ask(&engine, "done");
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    let next = ask(&engine, "next");
    assert_eq!(next["dispatch"]["role"], "fixer", "{next}");
    let brief = next["dispatch"]["brief"].as_str().unwrap();
    assert!(brief.contains(FAILING_TESTS), "{brief}");
}

/// A synthetic check after review that fails while the fix is in the tree. It notes the cause
/// that `.git/fixture-cause` names, as the real build, static checks or mutation would.
fn failing_proof(ctx: &CheckCtx) -> Outcome {
    if std::fs::read_to_string(ctx.top.join("src/a.rs")).is_ok_and(|text| text != "fixed\n") {
        return Outcome::Pass;
    }
    let cause = std::fs::read_to_string(ctx.top.join(".git/fixture-cause")).unwrap_or_default();
    adlc_packs::trace::cause(match cause.trim() {
        "static-check-failed" => "static-check-failed",
        "mutants-survived" => "mutants-survived",
        _ => "test-failed",
    });
    Outcome::NotReady {
        message: "The synthetic check failed on the fix.".into(),
        next: "Fix the code, then call done.".into(),
    }
}

/// A fix that still fails its check after the last try is reverted: the reviewed tree comes
/// back byte for byte, its finding is not fixed with the failing check as its reason, and the
/// run goes on with no owner question. A restore that cannot happen hands over to the owner
/// with the exact restore action.
#[test]
fn a_fix_that_fails_its_checks_is_reverted() {
    const MESSAGE: &str = "chore(adlc): revert the review fix that failed its checks";
    // (name, the step that fails, its cause, the check's name, the fix touches a protected path)
    for (name, step, cause, check, protected) in [
        ("quick test rerun", "review", "", "the test command", false),
        (
            "build test command",
            "build",
            "test-failed",
            "the test command",
            false,
        ),
        (
            "static checks",
            "static-checks",
            "static-check-failed",
            "the static checks",
            false,
        ),
        (
            "mutation",
            "mutation",
            "mutants-survived",
            "mutation",
            false,
        ),
        (
            "protected path",
            "build",
            "test-failed",
            "the test command",
            true,
        ),
    ] {
        let rerun = step == "review";
        let (repo, engine, run) = if rerun {
            scoped_fix(
                json!([{"paths":["src/**"],"command":FAILING_TESTS}]),
                &["src/a.rs"],
            )
        } else {
            let repo = Repo::default();
            let id: &'static str = match step {
                "build" => "build",
                "static-checks" => "static-checks",
                _ => "mutation",
            };
            let engine = Engine::new(
                repo.top.clone(),
                StepTable::new(vec![
                    engine_step(),
                    Step {
                        id,
                        instruction: "Call done.",
                        may_write: &["**"],
                        why: "Synthetic check of the fix",
                        check: failing_proof,
                        dispatch: None,
                    },
                ])
                .unwrap(),
            );
            let run = start(&repo, &engine);
            std::fs::write(repo.top.join(".git/fixture-cause"), cause).unwrap();
            repo.write("src/a.rs", "changed\n");
            commit(&repo);
            assert_eq!(
                ask(&engine, "done")["dispatch"]["role"],
                "verifier",
                "{name}"
            );
            verdict(&repo, &run, "confirmed");
            assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer", "{name}");
            repo.write("src/a.rs", "fixed\n");
            commit(&repo);
            let reply = ask(&engine, "done");
            assert_eq!(reply["step"], step, "{name}: {reply}");
            (repo, engine, run)
        };
        let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
        let state = adlc_review::state::load(&dir).unwrap().unwrap();
        let (reviewed, snapshot) = match &state.pending_fix {
            Some(pending) => (pending.reviewed.clone(), pending.snapshot.clone()),
            None => (state.to.clone(), state.snapshot_commit.clone().unwrap()),
        };
        let run_folder = adlc_evidence::run_folder::name(&run, None);
        if protected {
            repo.write(
                &format!(".adlc/changes/{run_folder}/spec.md"),
                "Changed spec\n",
            );
            commit(&repo);
        }
        let mut reply = Value::Null;
        for _ in 0..3 {
            reply = ask(&engine, "done");
            assert_eq!(reply["refusal"]["code"], "not-ready", "{name}: {reply}");
        }
        let status = ask(&engine, "status");
        if protected {
            // ADLC restores nothing and asks the owner, with the exact restore action.
            assert_eq!(status["waitingFor"], "owner", "{name}: {status}");
            assert!(
                reply["refusal"]["next"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("handover-{step}")),
                "{name}: {reply}"
            );
            let text = status["handover"].as_str().unwrap();
            let run_folder = adlc_evidence::run_folder::name(&run, None);
            assert!(
                text.contains(&format!(
                    "git restore --source={} --staged --worktree -- .adlc/changes/{run_folder}/spec.md src/a.rs",
                    snapshot
                )) && text.contains(MESSAGE),
                "{name}: {text}"
            );
            assert_eq!(
                std::fs::read_to_string(repo.top.join("src/a.rs")).unwrap(),
                "fixed\n",
                "{name}"
            );
            continue;
        }
        assert_eq!(status["waitingFor"], "agent", "{name}: {status}");
        assert!(
            status["questions"].as_array().is_none_or(Vec::is_empty),
            "{name}: {status}"
        );
        assert_eq!(
            reply["refusal"]["next"],
            format!("Run `git commit -m \"{MESSAGE}\" -- src/a.rs`, then call done."),
            "{name}: {reply}"
        );
        support::git(
            &repo.top,
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                MESSAGE,
                "--",
                "src/a.rs",
            ],
        );
        // The restore covers each path outside run data; ADLC folds the run files into the
        // run record when a step accepts them (contract §7.2, "Folded run files").
        assert_eq!(
            support::git(
                &repo.top,
                &[
                    "diff",
                    "--name-only",
                    &reviewed,
                    "HEAD",
                    "--",
                    ".",
                    &format!(":(exclude).adlc/changes/{run_folder}"),
                ],
            ),
            "",
            "{name}: the restored tree is the reviewed tree outside run data"
        );
        let reply = ask(&engine, "done");
        assert_eq!(reply["ok"], true, "{name}: {reply}");
        assert!(reply["questions"].is_null(), "{name}: {reply}");
        let state = adlc_review::state::load(&dir).unwrap().unwrap();
        assert_eq!(state.unfixed.len(), 1, "{name}");
        let entry = &state.unfixed[0];
        assert_eq!(entry.group, adlc_review::state::Group::NotFixed, "{name}");
        assert_eq!(entry.id, "R1", "{name}");
        assert!(
            entry
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains(check)),
            "{name}: {:?}",
            entry.reason
        );
        assert_eq!(state.reverted.len(), 1, "{name}");
        assert_eq!(state.reverted[0].ids, ["R1"], "{name}");
        assert_eq!(state.reverted[0].paths, ["src/a.rs"], "{name}");
        assert!(!state.unreviewed_fix, "{name}");
        let terminal = adlc_review::step::terminal(&dir).unwrap().unwrap();
        assert!(
            terminal
                .missing_capabilities
                .contains(&adlc_review::step::FIX_REVERTED.to_string()),
            "{name}"
        );
        assert!(
            terminal
                .evidence
                .iter()
                .any(|e| e.name == adlc_review::revert::EVIDENCE),
            "{name}"
        );
    }
}

/// The files of the run folder whose names say that they hold a rerun for build to reuse.
fn rerun_records(repo: &Repo, run: &str) -> Vec<String> {
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains("full-rerun") || name.contains("reused-rerun"))
        .collect()
}

#[test]
fn a_review_rerun_keeps_no_record_for_build() {
    // A passing full rerun, a passing scoped rerun and a failing rerun: none leaves a
    // record that build could reuse. Build runs the test command itself.
    let (repo, engine, run) = scoped_fix(
        json!([{"paths":["src/**"],"command":SRC_TESTS}]),
        &["src/a.rs", "guide.md"],
    );
    assert_eq!(ask(&engine, "done")["ok"], true);
    assert_eq!(rerun_commands(&repo), ["full"]);
    assert_eq!(rerun_records(&repo, &run), Vec::<String>::new());

    let (repo, engine, run) = scoped_fix(
        json!([{"paths":["src/**"],"command":SRC_TESTS}]),
        &["src/a.rs"],
    );
    assert_eq!(ask(&engine, "done")["ok"], true);
    assert_eq!(rerun_commands(&repo), ["src"]);
    assert_eq!(rerun_records(&repo, &run), Vec::<String>::new());

    let (repo, engine, run) = scoped_fix(
        json!([{"paths":["src/**"],"command":FAILING_TESTS}]),
        &["src/a.rs"],
    );
    assert_eq!(ask(&engine, "done")["refusal"]["code"], "not-ready");
    assert_eq!(rerun_records(&repo, &run), Vec::<String>::new());
}

#[test]
fn status_shows_latest_review_test_scope() {
    let (repo, engine, run) = scoped_fix(
        json!([{"paths":["src/**"],"command":SRC_TESTS}]),
        &["src/a.rs"],
    );
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    adlc::state::append_log(
        &dir,
        &json!({"event":"review-test-scope","step":"review","round":1,
                "commands":[FULL_TESTS],"full":true}),
    )
    .unwrap();
    assert_eq!(ask(&engine, "done")["ok"], true);
    let status = ask(&engine, "status");
    assert_eq!(
        status["reviewRerun"],
        json!({"step":"review","round":1,"commands":[SRC_TESTS],"full":false}),
        "{status}"
    );
}

#[test]
fn a_running_verifier_does_not_spend_tries() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");

    for _ in 0..5 {
        let reply = ask(&engine, "done");
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["dispatch"]["role"], "verifier", "{reply}");
        assert_eq!(reply["waitingFor"], "agent", "{reply}");
        assert!(reply["questions"].is_null(), "{reply}");
        assert!(
            reply["instruction"].as_str().unwrap().starts_with(
                "The verifier was already dispatched and has not written review-verdicts.json yet."
            ),
            "{reply}"
        );
    }

    verdict(&repo, &run, "confirmed");
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");
}

#[test]
fn a_waiting_verifier_keeps_an_earlier_count() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");

    let path = format!(".adlc/changes/{run_folder}/review-verdicts.json");
    let invalid = || {
        repo.write(&path, "{");
        commit(&repo);
    };
    let refuse_invalid = || {
        let reply = ask(&engine, "done");
        assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
        assert!(
            reply["refusal"]["message"]
                .as_str()
                .unwrap()
                .starts_with("Invalid verifier JSON"),
            "{reply}"
        );
    };
    invalid();
    refuse_invalid();
    std::fs::remove_file(repo.top.join(&path)).unwrap();
    commit(&repo);

    for _ in 0..2 {
        let reply = ask(&engine, "done");
        assert_eq!(reply["ok"], true, "{reply}");
    }

    invalid();
    refuse_invalid();
    assert_eq!(ask(&engine, "next")["waitingFor"], "agent");
    refuse_invalid();
    // The earlier count ends the first set of tries: ADLC gives the agent a round.
    assert_eq!(crate::support::auto_retries(&repo.top, &run, "review"), 1);
    assert_eq!(ask(&engine, "next")["waitingFor"], "agent");
    // The other rounds run their own sets of tries.
    let rounds = adlc_paths::config::ROUNDS_PER_CAUSE_DEFAULT as usize;
    for round in 2..=rounds {
        for _ in 0..adlc::engine::FLAIL_LIMIT {
            refuse_invalid();
        }
        assert_eq!(
            crate::support::auto_retries(&repo.top, &run, "review"),
            round
        );
        assert_eq!(ask(&engine, "next")["waitingFor"], "agent");
    }
    for _ in 0..adlc::engine::FLAIL_LIMIT {
        refuse_invalid();
    }
    // The next set ends the run with no question.
    let status = ask(&engine, "status");
    assert_eq!(status["status"], "stopped", "{status}");
    assert_eq!(status["stopped"]["by"], "core", "{status}");
}

#[test]
fn a_builder_done_while_the_verifier_runs_hands_back_without_a_try() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");

    let common = repo.top.join(".git");
    let mut state = adlc::state::load(&common, &run).unwrap();
    state.builder = Some(state.session.clone());
    adlc::state::save_atomic(&adlc::state::run_dir(&common, &run), &state).unwrap();

    let reply = ask(&engine, "done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["dispatch"].is_null(), "{reply}");
    assert!(
        reply["instruction"]
            .as_str()
            .unwrap()
            .starts_with("Return to the main agent now"),
        "{reply}"
    );
    let after = adlc::state::load(&common, &run).unwrap();
    assert_eq!(after.flail, state.flail);
}

/// Commit a verdict file from an earlier round before the review starts.
fn stale_verdicts(repo: &Repo, run: &str) {
    let run_folder = adlc_evidence::run_folder::name(run, None);
    repo.write(
        &format!(".adlc/changes/{run_folder}/review-verdicts.json"),
        "{\"verdicts\":[]}",
    );
    commit(repo);
}

#[test]
fn a_stale_verdict_refuses_without_a_try() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    stale_verdicts(&repo, &run);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");

    let refused =
        engine.handle(&json!({"session":"review-fixture","op":"done","step":"not-a-step"}));
    assert_eq!(refused["refusal"]["code"], "unknown-step", "{refused}");
    let common = repo.top.join(".git");
    let before = adlc::state::load(&common, &run).unwrap();
    assert_eq!(before.flail.get("review"), Some(&1));

    for _ in 0..adlc::engine::FLAIL_LIMIT + 2 {
        let reply = ask(&engine, "done");
        assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
        let next = ask(&engine, "next");
        assert_eq!(next["waitingFor"], "agent", "{next}");
        assert!(next["questions"].is_null(), "{next}");
        assert_eq!(next["dispatch"]["role"], "verifier", "{next}");
    }
    let after = adlc::state::load(&common, &run).unwrap();
    assert_eq!(after.flail, before.flail);

    verdict(&repo, &run, "confirmed");
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");
}

#[test]
fn waits_past_the_limit_count_as_tries() {
    for stale in [false, true] {
        let repo = Repo::default();
        let engine = engine(&repo);
        let run = start(&repo, &engine);
        repo.write("src/a.rs", "changed\n");
        if stale {
            stale_verdicts(&repo, &run);
        } else {
            commit(&repo);
        }
        assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");

        let wait_without_a_try = || {
            let reply = ask(&engine, "done");
            if stale {
                assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
                assert!(
                    reply["refusal"]["message"]
                        .as_str()
                        .unwrap()
                        .contains("earlier round")
                );
            } else {
                assert_eq!(reply["dispatch"]["role"], "verifier", "{reply}");
            }
            let next = ask(&engine, "next");
            assert_eq!(next["dispatch"]["role"], "verifier", "{next}");
            assert_eq!(next["waitingFor"], "agent", "{next}");
            assert!(next["questions"].is_null(), "{next}");
            assert_eq!(ask(&engine, "status")["flail"]["count"], 0);
        };
        // The first sets of tries end in the automatic rounds, which also clear the waits.
        // The set after them ends the run with no question.
        let rounds = adlc_paths::config::ROUNDS_PER_CAUSE_DEFAULT as usize;
        for set in 0..=rounds {
            for _ in 0..10 {
                wait_without_a_try();
            }
            for count in 1..=adlc::engine::FLAIL_LIMIT {
                let reply = ask(&engine, "done");
                assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
                assert!(
                    reply["refusal"]["message"]
                        .as_str()
                        .unwrap()
                        .contains("after many checks"),
                    "{reply}"
                );
                let retried = set < rounds && count == adlc::engine::FLAIL_LIMIT;
                if set == rounds && count == adlc::engine::FLAIL_LIMIT {
                    break;
                }
                assert_eq!(
                    ask(&engine, "status")["flail"]["count"],
                    if retried { 0 } else { count }
                );
                let next = ask(&engine, "next");
                assert_eq!(next["waitingFor"], "agent", "{next}");
                assert!(next["questions"].is_null(), "{next}");
            }
            assert_eq!(
                crate::support::auto_retries(&repo.top, &run, "review"),
                (set + 1).min(rounds)
            );
        }

        // The run ended with no question (contract §7.2, "Rules for `done`: an unresolved end").
        let status = ask(&engine, "status");
        assert_eq!(status["status"], "stopped", "{status}");
        assert_eq!(status["stopped"]["by"], "core", "{status}");
    }
}

#[test]
fn an_early_refused_done_keeps_the_wait_count() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let _run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    for _ in 0..9 {
        let reply = ask(&engine, "done");
        assert_eq!(reply["dispatch"]["role"], "verifier", "{reply}");
        assert_eq!(ask(&engine, "status")["flail"]["count"], 0);
    }
    // A dirty tree refuses before the check runs. It must not reset the count.
    repo.write("src/a.rs", "dirty\n");
    let reply = ask(&engine, "done");
    assert!(reply["refusal"]["code"].is_string(), "{reply}");
    repo.write("src/a.rs", "changed\n");
    let reply = ask(&engine, "done");
    assert_eq!(reply["dispatch"]["role"], "verifier", "{reply}");
    assert_eq!(ask(&engine, "status")["flail"]["count"], 0);
    let reply = ask(&engine, "done");
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("after many checks"),
        "{reply}"
    );
    assert_eq!(ask(&engine, "status")["flail"]["count"], 1);
}

#[test]
fn a_dismissed_high_finding_passes_with_no_owner_question_and_stays_disputed() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    ask(&engine, "done");
    verdict(&repo, &run, "dismissed");
    let reply = ask(&engine, "done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    assert!(
        reply["step"].is_null(),
        "the run moves past review: {reply}"
    );
    let statement = adlc_evidence::read_chain(&repo.top, &run)
        .unwrap()
        .into_iter()
        .map(|(_, bytes)| serde_json::from_slice::<adlc_evidence::Statement>(&bytes).unwrap())
        .rfind(|statement| statement.predicate.step == "review")
        .unwrap();
    assert_eq!(statement.predicate.result, adlc_evidence::StepResult::Pass);
    let reviewer = statement
        .predicate
        .reviewers
        .iter()
        .find(|r| r.id == "correctness")
        .unwrap();
    assert_eq!(reviewer.dismissed, 1);
    assert_eq!(reviewer.needs_person, 0);
    let disputed = ask(&engine, "status")["reviewFindings"]["disputed"].clone();
    assert_eq!(disputed[0]["id"], "R1", "{disputed}");
    assert_eq!(disputed[0]["severity"], "high", "{disputed}");
    assert_eq!(
        disputed[0]["reason"], "Checked synthetic behavior",
        "{disputed}"
    );
    assert_eq!(
        ask(&engine, "status")["reviewFindings"]["disputed"],
        disputed
    );
}

/// Turn the saved review state into an owner handover on the current tree, as a failed
/// review eval does. A dismissed finding no longer hands over.
fn hand_over(repo: &Repo, run: &str) {
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let mut state = adlc_review::state::load(&dir).unwrap().unwrap();
    state.phase = adlc_review::state::Phase::Owner;
    state.owner_reason = Some("Synthetic handover. Ask the owner to inspect it.".into());
    state.to = adlc_review::snapshot::tree(&repo.top).unwrap();
    adlc_review::state::save(&dir, &state).unwrap();
}

/// Finds a high bug in `src/a.rs` until the file holds a good fix.
fn until_good(ctx: &CheckCtx) -> Outcome {
    let text = std::fs::read_to_string(ctx.top.join("src/a.rs")).unwrap_or_default();
    let answer = if text.contains("good") {
        json!({"findings":[]})
    } else {
        json!({"findings":[{"severity":"high","path":"src/a.rs","line":1,"text":"Synthetic bug"}]})
    };
    adlc::review_step::check_with_provider(ctx, Some(&support::FixedReply(answer)))
}
/// Finds a medium bug in `src/a.rs` until the file holds a good fix.
fn medium_until_good(ctx: &CheckCtx) -> Outcome {
    let text = std::fs::read_to_string(ctx.top.join("src/a.rs")).unwrap_or_default();
    let answer = if text.contains("good") {
        json!({"findings":[]})
    } else {
        json!({"findings":[{"severity":"medium","path":"src/a.rs","line":1,"text":"Synthetic bug"}]})
    };
    adlc::review_step::check_with_provider(ctx, Some(&support::FixedReply(answer)))
}
/// One review round with `check`, a confirmed finding, then a committed fix and its `done`.
/// The config sets `review.rounds` to 1, which no longer changes a run.
fn review_with_a_fix(check: fn(&CheckCtx) -> Outcome, fix: &str) -> (Repo, Engine, String, Value) {
    let repo = Repo::default();
    repo.write(
        ".adlc/config.json",
        r#"{"review":{"rounds":1},"signing":{"mode":"unsigned"}}"#,
    );
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check,
            ..adlc::review_step::step()
        }])
        .unwrap(),
    );
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    verdict(&repo, &run, "confirmed");
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");
    repo.write("src/a.rs", fix);
    commit(&repo);
    let reply = ask(&engine, "done");
    (repo, engine, run, reply)
}
/// The wait count lasts for the whole step. A review where the agent mostly waits for
/// each subagent stays under the cap.
#[test]
fn a_review_with_honest_waits_passes_without_the_owner() {
    let repo = Repo::default();
    repo.write(
        ".adlc/config.json",
        r#"{"review":{"rounds":5},"signing":{"mode":"unsigned"}}"#,
    );
    // `review.rounds` stays valid, and it does not add a reviewer round.
    commit(&repo);
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check: until_good,
            ..adlc::review_step::step()
        }])
        .unwrap(),
    );
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    {
        let round = 1;
        let reply = ask(&engine, "done");
        assert_eq!(
            reply["dispatch"]["role"], "verifier",
            "round {round}: {reply}"
        );
        // Two early checks while the verifier still runs: each is a wait.
        for _ in 0..2 {
            // The first round answers with the dispatch again; later rounds
            // refuse `not-ready` for the earlier round's verdicts.
            let reply = ask(&engine, "done");
            if reply["refusal"].is_null() {
                assert_eq!(
                    reply["dispatch"]["role"], "verifier",
                    "round {round}: {reply}"
                );
            } else {
                assert_eq!(
                    reply["refusal"]["code"], "not-ready",
                    "round {round}: {reply}"
                );
            }
            assert!(reply["questions"].is_null(), "round {round}: {reply}");
            assert_eq!(ask(&engine, "status")["flail"]["count"], 0);
        }
        verdict(&repo, &run, "confirmed");
        assert_eq!(
            ask(&engine, "done")["dispatch"]["role"],
            "fixer",
            "round {round}"
        );
    }
    // A non-minimal fix passes after the fix review reads only its diff and finds it good.
    repo.write("src/a.rs", "good\n");
    commit(&repo);
    let reply = ask(&engine, "done");
    // The step passed: the one-step run finished with no owner question.
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    assert_eq!(ask(&engine, "status")["flail"]["count"], 0);
}

/// A two-step engine with a premortem risk check before the review.
fn premortem_then_review(repo: &Repo, check: fn(&CheckCtx) -> Outcome) -> Engine {
    Engine::new(
        repo.top.clone(),
        StepTable::new(vec![
            adlc::premortem_step::step(),
            Step {
                id: "review",
                instruction: "Call done to review.",
                may_write: &["**"],
                why: "Synthetic review",
                check,
                dispatch: Some(adlc::review_step::dispatch),
            },
        ])
        .unwrap(),
    )
}

fn start_two_step(repo: &Repo, engine: &Engine) -> String {
    let started = engine.handle(&json!({
        "session":"review-fixture","op":"start","request":"Synthetic change",
        "capabilities":{"subagents":true}
    }));
    assert_eq!(started["step"], "premortem", "{started}");
    let run = started["run"].as_str().unwrap().to_owned();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let spec = format!(".adlc/changes/{run_folder}/spec.md");
    repo.write(&spec, "Synthetic spec\n");
    let ticket_path = format!(".adlc/changes/{run_folder}/ticket.json");
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    repo.write(&ticket_path, &ticket.to_string());
    adlc_packs::test_record::accept_planner_ticket(
        &repo.top,
        &adlc_evidence::run_folder::name(&run, None),
        &repo.top.join(format!(".git/adlc-next/runs/{run}")),
    )
    .unwrap();
    commit_paths(repo, &[&spec, &ticket_path]);
    run
}

fn commit_paths(repo: &Repo, paths: &[&str]) {
    let mut add = vec!["add", "--"];
    add.extend(paths);
    support::git(&repo.top, &add);
    let mut args = vec![
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-qm",
        "Synthetic work",
        "--",
    ];
    args.extend(paths);
    support::git(&repo.top, &args);
}

fn run_folder_entries(repo: &Repo, run: &str) -> Vec<String> {
    let folder = adlc_evidence::run_folder::name(run, None);
    let dir = repo.top.join(".adlc/changes").join(&folder);
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .filter_map(|entry| entry.file_name().into_string().ok())
                .filter(|name| {
                    adlc_evidence::run_data::listed(name)
                        || name == "run-record.json"
                        || name == "run-files"
                })
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// `done` takes a reviewer answer, a review verdict and a risk-check answer from the working
/// tree, and leaves the working tree clean.
#[test]
fn done_takes_step_files_from_the_working_tree() {
    fn finding_check(ctx: &CheckCtx) -> Outcome {
        adlc::review_step::check_with_provider(ctx, None)
    }
    let repo = Repo::default();
    let engine = premortem_then_review(&repo, finding_check);
    let run = start_two_step(&repo, &engine);
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let folder = adlc_evidence::run_folder::name(&run, None);

    // The premortem subagent writes its answer without committing.
    let waiting = ask(&engine, "done");
    assert_eq!(waiting["dispatch"]["role"], "premortem", "{waiting}");
    repo.write(
        &format!(".adlc/changes/{folder}/premortem.json"),
        &json!({"items":[{"kind":"ambiguity","text":"A synthetic risk."}]}).to_string(),
    );
    let packet = ask(&engine, "done");
    assert_eq!(packet["step"], "review", "{packet}");
    assert!(
        !repo
            .top
            .join(format!(".adlc/changes/{folder}/premortem.json"))
            .exists()
    );
    assert_eq!(
        run_folder_entries(&repo, &run),
        ["spec.md", "ticket.json"],
        "{packet}"
    );

    // Reviewers write their answers in the working tree.
    repo.write("src/a.rs", "changed\n");
    commit_paths(&repo, &["src/a.rs"]);
    let dispatched = ask(&engine, "done");
    let paths: Vec<String> = dispatched["mayWrite"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    assert!(!paths.is_empty(), "{dispatched}");
    for path in &paths {
        let answer = if path.ends_with("correctness.json") {
            json!({"findings":[{"severity":"high","path":"src/a.rs","line":1,"text":"Synthetic bug"}],"complete":true})
        } else {
            json!({"findings":[],"complete":true})
        };
        repo.write(path, &answer.to_string());
    }
    let dispatched = ask(&engine, "done");
    assert_eq!(dispatched["dispatch"]["role"], "verifier", "{dispatched}");
    let verdict = format!(".adlc/changes/{folder}/review-verdicts.json");
    let state = adlc_review::state::load(&dir).unwrap().unwrap();
    let verdicts: Vec<Value> = state
        .verifier_findings()
        .iter()
        .map(|f| {
            json!({"id":f.id,"verdict":"confirmed","reason":"Checked.","checked":{"paths":[f.path],"commands":[]}})
        })
        .collect();
    repo.write(&verdict, &json!({"verdicts":verdicts}).to_string());
    let dispatched = ask(&engine, "done");
    assert_eq!(dispatched["dispatch"]["role"], "fixer", "{dispatched}");
    repo.write(
        "src/a.rs",
        "const ANSWER: u32 = 42;\npub fn answer() -> u32 { ANSWER }\n",
    );
    commit_paths(&repo, &["src/a.rs"]);
    // The fixer leaves no finding unfixed and writes an empty fixes file.
    let fixes = format!(".adlc/changes/{folder}/review-fixes.json");
    repo.write(&fixes, r#"{"notFixed":[]}"#);
    let reply = ask(&engine, "done");
    // A fix review reads only the fix diff; answer it cleanly if it is dispatched.
    let reply = if reply["dispatch"]["role"] == "reviewer.fix" {
        let fix_answer = format!(".adlc/changes/{folder}/review-r1-review-fix1.json");
        repo.write(&fix_answer, r#"{"findings":[],"complete":true}"#);
        ask(&engine, "done")
    } else {
        reply
    };
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");

    // The working tree is clean, and the files were taken into run state.
    assert_eq!(
        support::git(&repo.top, &["status", "--porcelain"]),
        "",
        "the tree is clean"
    );
    assert_eq!(run_folder_entries(&repo, &run), ["spec.md", "ticket.json"]);
    let state_text = std::fs::read_to_string(dir.join("state.json")).unwrap();
    let state: Value = serde_json::from_str(&state_text).unwrap();
    let files = state["runFiles"].as_object().unwrap();
    assert!(files.contains_key("premortem.json"), "{state}");
    assert!(files.contains_key("review-verdicts.json"), "{state}");
    assert!(!files.contains_key("review-fixes.json"), "{state}");
    for path in &paths {
        let name = path.rsplit('/').next().unwrap();
        assert!(
            !files.contains_key(name) || name.ends_with("correctness.json"),
            "clean reviewer answer stayed in the record: {name}: {state}"
        );
    }
    // The clean reviewer answer stays on the evidence ref only.
    let digests = state["runFileDigests"].as_object().unwrap();
    assert!(
        digests
            .keys()
            .any(|name| name.ends_with("correctness.json")),
        "{state}"
    );
    for path in paths
        .iter()
        .filter(|path| !path.ends_with("correctness.json"))
    {
        let name = path.rsplit('/').next().unwrap();
        assert!(digests.contains_key(name), "{name}: {state}");
    }
    let statement = adlc_evidence::read_chain(&repo.top, &run)
        .unwrap()
        .into_iter()
        .filter_map(|(_, bytes)| serde_json::from_slice::<Value>(&bytes).ok())
        .find(|statement| {
            statement["predicate"]["step"] == "review" && statement["predicate"]["result"] == "pass"
        })
        .expect("the review pass statement");
    let evidence: Vec<&str> = statement["predicate"]["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["name"].as_str())
        .collect();
    for name in digests.keys() {
        let expected = adlc_evidence::run_data::evidence_name(name);
        assert!(
            evidence.contains(&expected.as_str()),
            "the review statement does not link {name}: {statement}"
        );
    }
}

/// `done` takes a test-removals file, and the tests reviewer packet carries its content from
/// the saved copy after the working file is gone.
#[test]
fn done_takes_test_removals_and_the_tests_reviewer_gets_them() {
    let repo = Repo::default();
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![
            Step {
                id: "build",
                instruction: "Build.",
                may_write: &["**"],
                why: "Synthetic build.",
                check: |_| Outcome::Pass,
                dispatch: None,
            },
            Step {
                check: |ctx| adlc::review_step::check_with_provider(ctx, None),
                ..adlc::review_step::step()
            },
        ])
        .unwrap(),
    );
    let started = ask(&engine, "start");
    assert_eq!(started["step"], "build", "{started}");
    let run = started["run"].as_str().unwrap();
    let folder = adlc_evidence::run_folder::name(run, None);
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    review_signals(&repo, run, &["build", "review"]);
    repo.write(
        "tests/behavior.rs",
        "#[test]\nfn answer() {}\n#[test]\nfn stays() {}\n",
    );
    commit(&repo);
    let recorded = support::git(&repo.top, &["rev-parse", "HEAD"]);
    let blob = support::git(
        &repo.top,
        &["rev-parse", &format!("{recorded}:tests/behavior.rs")],
    );
    repo.write("tests/behavior.rs", "#[test]\nfn stays() {}\n");
    commit(&repo);
    let removing = support::git(&repo.top, &["rev-parse", "HEAD"]);
    repo.write(
        &format!(".adlc/changes/{folder}/ticket.json"),
        &json!({"id":run,"retroactive":{"head":recorded}}).to_string(),
    );
    commit(&repo);
    let records = json!({
        "schema": "adlc.test-removals/1",
        "removals": [{
            "path": "tests/behavior.rs",
            "test": "answer",
            "blob": blob,
            "commit": removing,
            "base": {"result": "passed", "log": "test answer ... ok"},
            "head": {"result": "absent", "log": "no test named answer"},
            "reason": {"kind": "duplicate", "detail": "It duplicates stays."},
            "replacement": {"path": "tests/behavior.rs", "test": "stays"}
        }]
    });
    let removals = format!(".adlc/changes/{folder}/test-removals.json");
    repo.write(&removals, &records.to_string());
    let packet = ask(&engine, "done");
    assert_eq!(packet["step"], "review", "{packet}");
    assert!(!repo.top.join(&removals).exists());
    assert_eq!(
        std::fs::read_to_string(dir.join("run-files/test-removals.json")).unwrap(),
        records.to_string()
    );
    let packet = ask(&engine, "done");
    assert_eq!(packet["step"], "review", "{packet}");
    let packet = std::fs::read_to_string(dir.join("review-packet-tests.txt")).unwrap();
    let (_, data) = packet.split_once(adlc_review::packet::DATA_HEADER).unwrap();
    let data: Value = serde_json::from_str(data).unwrap();
    assert_eq!(data["branchTestRemovals"], records["removals"], "{data}");
}

/// An answer that an older run committed stays on the branch. When a later round writes new
/// bytes at the same path, `done` takes those bytes and restores the committed copy.
#[test]
fn done_keeps_a_committed_answer_and_takes_new_bytes() {
    fn finding_check(ctx: &CheckCtx) -> Outcome {
        adlc::review_step::check_with_provider(ctx, None)
    }
    for changed in [false, true] {
        let repo = Repo::default();
        let engine = premortem_then_review(&repo, finding_check);
        let run = start_two_step(&repo, &engine);
        let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
        let folder = adlc_evidence::run_folder::name(&run, None);
        let waiting = ask(&engine, "done");
        assert_eq!(waiting["dispatch"]["role"], "premortem", "{waiting}");
        let path = format!(".adlc/changes/{folder}/premortem.json");
        let old = json!({"items":[{"kind":"ambiguity","text":"An old risk."}]});
        repo.write(&path, &old.to_string());
        commit_paths(&repo, &[&path]);
        let new = json!({"items":[{"kind":"ambiguity","text":"A new risk."}]});
        if changed {
            repo.write(&path, &new.to_string());
        }
        let packet = ask(&engine, "done");
        assert_eq!(packet["step"], "review", "{changed}: {packet}");
        assert_eq!(
            std::fs::read_to_string(repo.top.join(&path)).unwrap(),
            old.to_string(),
            "{changed}: the committed copy stays in the branch and working tree"
        );
        assert_eq!(
            support::git(&repo.top, &["show", &format!("HEAD:{path}")]),
            old.to_string(),
            "{changed}: the commit keeps the old copy"
        );
        let state: Value =
            serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
        let files = state["runFiles"].as_object().unwrap();
        let digests = state["runFileDigests"].as_object().unwrap();
        if changed {
            assert_eq!(files["premortem.json"], new, "{state}");
            assert!(digests.contains_key("premortem.json"), "{state}");
        } else {
            assert!(!files.contains_key("premortem.json"), "{state}");
            assert!(!digests.contains_key("premortem.json"), "{state}");
        }
    }
}

/// An empty premortem answer or empty fixes file is stored nowhere, and the run still shows
/// that its step ran.
#[test]
fn empty_step_files_leave_no_copy() {
    fn finding_check(ctx: &CheckCtx) -> Outcome {
        adlc::review_step::check_with_provider(ctx, None)
    }
    let repo = Repo::default();
    let engine = premortem_then_review(&repo, finding_check);
    let run = start_two_step(&repo, &engine);
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let folder = adlc_evidence::run_folder::name(&run, None);

    let waiting = ask(&engine, "done");
    assert_eq!(waiting["dispatch"]["role"], "premortem", "{waiting}");
    // An earlier nonempty copy is cleared when an empty replacement is taken.
    let state_path = dir.join("state.json");
    let mut seeded: Value = serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    seeded["runFiles"] =
        json!({"premortem.json":{"items":[{"kind":"ambiguity","text":"An old risk."}]}});
    seeded["runFileDigests"] = json!({"premortem.json": adlc_evidence::sha256(b"old premortem")});
    std::fs::write(&state_path, seeded.to_string()).unwrap();
    let old_copy = dir.join("run-files/premortem.json");
    std::fs::create_dir_all(old_copy.parent().unwrap()).unwrap();
    std::fs::write(&old_copy, b"old premortem").unwrap();
    let premortem_path = format!(".adlc/changes/{folder}/premortem.json");
    repo.write(&premortem_path, r#"{"items":[]}"#);
    let packet = ask(&engine, "done");
    assert_eq!(packet["step"], "review", "{packet}");
    assert!(!repo.top.join(&premortem_path).exists());
    // The step result and the spend line keep that the risk check ran.
    let saved: Value =
        serde_json::from_slice(&std::fs::read(dir.join("premortem.json")).unwrap()).unwrap();
    assert_eq!(saved["items"], json!([]), "{saved}");
    let spend = std::fs::read_to_string(dir.join("spend.jsonl")).unwrap();
    assert!(spend.contains("\"premortem\""), "{spend}");

    repo.write("src/a.rs", "changed\n");
    commit_paths(&repo, &["src/a.rs"]);
    let dispatched = ask(&engine, "done");
    for path in dispatched["mayWrite"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
    {
        let answer = if path.ends_with("correctness.json") {
            json!({"findings":[{"severity":"high","path":"src/a.rs","line":1,"text":"Synthetic bug"}],"complete":true})
        } else {
            json!({"findings":[],"complete":true})
        };
        repo.write(path, &answer.to_string());
    }
    let dispatched = ask(&engine, "done");
    assert_eq!(dispatched["dispatch"]["role"], "verifier", "{dispatched}");
    let state = adlc_review::state::load(&dir).unwrap().unwrap();
    let verdicts: Vec<Value> = state
        .verifier_findings()
        .iter()
        .map(|f| {
            json!({"id":f.id,"verdict":"confirmed","reason":"Checked.","checked":{"paths":[f.path],"commands":[]}})
        })
        .collect();
    let verdict = format!(".adlc/changes/{folder}/review-verdicts.json");
    repo.write(&verdict, &json!({"verdicts":verdicts}).to_string());
    let dispatched = ask(&engine, "done");
    assert_eq!(dispatched["dispatch"]["role"], "fixer", "{dispatched}");
    repo.write(
        "src/a.rs",
        "const ANSWER: u32 = 42;\npub fn answer() -> u32 { ANSWER }\n",
    );
    commit_paths(&repo, &["src/a.rs"]);
    let fixes = format!(".adlc/changes/{folder}/review-fixes.json");
    repo.write(&fixes, r#"{"notFixed":[]}"#);
    let reply = ask(&engine, "done");
    let reply = if reply["dispatch"]["role"] == "reviewer.fix" {
        let fix_answer = format!(".adlc/changes/{folder}/review-r1-review-fix1.json");
        repo.write(&fix_answer, r#"{"findings":[],"complete":true}"#);
        ask(&engine, "done")
    } else {
        reply
    };
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(
        support::git(&repo.top, &["status", "--porcelain"]),
        "",
        "the tree is clean"
    );
    assert!(!repo.top.join(&premortem_path).exists());
    assert!(!repo.top.join(&fixes).exists());
    let state: Value =
        serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
    let files = state["runFiles"].as_object().unwrap();
    assert!(!files.contains_key("premortem.json"), "{state}");
    assert!(!files.contains_key("review-fixes.json"), "{state}");
    let digests = state["runFileDigests"].as_object().unwrap();
    assert!(!digests.contains_key("premortem.json"), "{state}");
    assert!(!digests.contains_key("review-fixes.json"), "{state}");
    assert!(!old_copy.exists(), "the old copy is cleared");
    // The record on its ref holds no empty file.
    let record_ref = format!("refs/adlc/record/{run}");
    let record_path = format!(".adlc/changes/{folder}/run-record.json");
    let record_text = support::git(&repo.top, &["show", &format!("{record_ref}:{record_path}")]);
    let record: Value = serde_json::from_str(&record_text).unwrap();
    let files = record["runFiles"].as_object().cloned().unwrap_or_default();
    assert!(!files.contains_key("premortem.json"), "{record}");
    assert!(!files.contains_key("review-fixes.json"), "{record}");
    // The review step recorded its pass.
    assert!(
        adlc_evidence::read_chain(&repo.top, &run)
            .unwrap()
            .iter()
            .any(|(_, bytes)| {
                serde_json::from_slice::<Value>(bytes)
                    .ok()
                    .is_some_and(|st| {
                        st["predicate"]["step"] == "review" && st["predicate"]["result"] == "pass"
                    })
            }),
        "the review step shows that it ran"
    );
}

fn review_handover(reply: &Value) -> &Value {
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    let question = &reply["questions"][0];
    assert_eq!(question["id"], "handover-review", "{reply}");
    question
}
fn answer_review(engine: &Engine, text: &str) -> Value {
    engine.handle(
        &json!({"session":"review-fixture","op":"answer","question":"handover-review","text":text}),
    )
}
fn review_results(repo: &Repo, run: &str) -> Vec<adlc_evidence::StepResult> {
    adlc_evidence::read_chain(&repo.top, run)
        .unwrap()
        .iter()
        .map(|(_, bytes)| serde_json::from_slice::<adlc_evidence::Statement>(bytes).unwrap())
        .filter(|s| s.predicate.step == "review")
        .map(|s| s.predicate.result)
        .collect()
}

#[test]
fn a_confirmed_medium_finding_gets_one_fix_and_passes_without_an_owner_question() {
    if adlc_conformance::test_env::in_git_isolated_child() {
        return;
    }
    let (repo, _engine, run, reply) = review_with_a_fix(medium_until_good, "good\n");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    assert_eq!(
        review_results(&repo, &run),
        [adlc_evidence::StepResult::Pass]
    );
    let statement = adlc_evidence::read_chain(&repo.top, &run)
        .unwrap()
        .iter()
        .map(|(_, bytes)| serde_json::from_slice::<adlc_evidence::Statement>(bytes).unwrap())
        .find(|s| s.predicate.step == "review")
        .unwrap();
    assert!(
        !statement
            .predicate
            .missing_capabilities
            .iter()
            .any(|value| value == adlc_review::step::FIX_REVIEW)
    );
    assert!(
        statement
            .predicate
            .reviewers
            .iter()
            .any(|reviewer| reviewer.id == adlc_review::fix_review::ROLE)
    );
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let state = adlc_review::state::load(&dir).unwrap().unwrap();
    assert_eq!(state.phase, adlc_review::state::Phase::Passed);
    assert_eq!(state.round, 1);
}

#[test]
fn another_round_refuses_at_a_review_handover_with_its_next_action() {
    let repo = Repo::default();
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check: until_good,
            ..adlc::review_step::step()
        }])
        .unwrap(),
    );
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    hand_over(&repo, &run);
    let reply = ask(&engine, "done");
    assert_eq!(review_handover(&reply)["options"], json!(["stop"]));
    let refused = answer_review(&engine, "another round");
    assert_eq!(refused["refusal"]["code"], "not-an-answer", "{refused}");
    assert!(
        !refused["refusal"]["next"].as_str().unwrap().is_empty(),
        "{refused}"
    );
    // The handover still waits for the owner.
    review_handover(&ask(&engine, "next"));
}

fn write_decision(engine: &Engine, repo: &Repo, path: &str) -> Value {
    // Windows temp_dir may use an 8.3 alias. Like tool_before.rs, build absolute
    // requests from Git's root, which is the spelling ADLC compares against.
    let root = adlc::git::discover(&repo.top).unwrap().top;
    engine.handle(&json!({"session":"review-fixture","op":"tool-before","tool":"write","args":{"filePath":root.join(path),"content":"synthetic write"}}))
}

#[test]
fn an_empty_fix_ends_the_run_after_the_automatic_retry() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    verdict(&repo, &run, "confirmed");
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");
    let empty_fix = |tries: usize| {
        for _ in 0..tries {
            let refused = ask(&engine, "done");
            assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
            assert!(
                refused["refusal"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("made no change"),
                "{refused}"
            );
            let next = ask(&engine, "next");
            assert_eq!(next["waitingFor"], "agent", "{next}");
            assert!(next["questions"].is_null(), "{next}");
        }
    };
    // The first sets of tries end in the automatic rounds, with no owner question.
    let rounds = adlc_paths::config::ROUNDS_PER_CAUSE_DEFAULT as usize;
    empty_fix(3 * rounds);
    assert_eq!(
        crate::support::auto_retries(&repo.top, &run, "review"),
        rounds
    );
    empty_fix(2);
    let third = ask(&engine, "done");
    assert_eq!(third["refusal"]["code"], "not-ready", "{third}");
    let next_action = third["refusal"]["next"].as_str().unwrap();
    assert!(!next_action.contains("handover-review"), "{third}");
    assert!(next_action.contains("made no change"), "{third}");
    let next = ask(&engine, "next");
    assert!(next["questions"].is_null(), "{next}");
    let status = ask(&engine, "status");
    assert_eq!(status["status"], "stopped", "{status}");
    assert_eq!(status["stopped"]["by"], "core", "{status}");
}

fn failing_origin(repo: &Repo, run: &str) -> (String, String) {
    let remote = repo.top.join(".git/remote.git");
    support::git(
        &repo.top,
        &["init", "--bare", "-q", remote.to_str().unwrap()],
    );
    support::git(
        &repo.top,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    support::git(
        &repo.top,
        &["push", "-q", "origin", "HEAD:refs/heads/master"],
    );
    support::git(
        &repo.top,
        &["update-ref", "refs/remotes/origin/master", &repo.base],
    );
    support::git(
        &repo.top,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/master",
        ],
    );
    adlc_evidence::put_evidence(
        &repo.top,
        run,
        adlc_evidence::EvidenceKind::Lesson,
        b"Synthetic lesson\n",
    )
    .unwrap();
    let reference = format!("refs/adlc/evidence/{}/{run}", adlc_evidence::shard(run));
    support::git(&remote, &["update-ref", &reference, &repo.base]);
    let publication = adlc_evidence::publish(&repo.top, run).unwrap_err();
    assert!(publication.message.contains("push"), "{publication:?}");
    assert!(!publication.next.is_empty());
    (publication.message, publication.next)
}

fn assert_publication_handover(
    repo: &Repo,
    engine: &Engine,
    run: &str,
    publication: &(String, String),
) {
    for count in 1..=adlc::engine::FLAIL_LIMIT {
        let refused = ask(engine, "done");
        assert_eq!(refused["refusal"]["code"], "evidence", "{refused}");
        assert!(
            refused["refusal"]["message"]
                .as_str()
                .unwrap()
                .starts_with("git push failed:"),
            "{refused}"
        );
        assert!(
            refused["refusal"]["next"]
                .as_str()
                .unwrap()
                .contains(&publication.1),
            "{refused}"
        );
        let state = adlc::state::load(&repo.top.join(".git"), run).unwrap();
        assert_eq!(state.flail.get("review"), Some(&count), "{refused}");
        if count < adlc::engine::FLAIL_LIMIT {
            let actual = adlc_evidence::publish(&repo.top, run).unwrap_err();
            assert_eq!(refused["refusal"]["code"], "evidence", "{refused}");
            assert_eq!(refused["refusal"]["message"], actual.message, "{refused}");
            assert_eq!(refused["refusal"]["next"], actual.next, "{refused}");
        }
    }
    let next = ask(engine, "next");
    let question = review_handover(&next);
    assert_eq!(question["options"], json!(["retry", "stop"]));
    assert!(question["text"].as_str().unwrap().contains(&publication.1));
}

#[test]
fn terminal_review_ask_with_failing_push_hands_over() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    hand_over(&repo, &run);
    let publication = failing_origin(&repo, &run);
    assert_publication_handover(&repo, &engine, &run, &publication);
}

#[test]
fn continue_with_failing_push_adds_no_try() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    let publication = failing_origin(&repo, &run);
    // The push failure must not hide the verifier dispatch.
    let moved = ask(&engine, "done");
    assert_eq!(moved["dispatch"]["role"], "verifier", "{moved}");
    let notice = moved["notice"].as_str().unwrap();
    assert!(notice.starts_with("Publication failed:"), "{moved}");
    assert!(notice.contains(&publication.0), "{moved}");
    assert!(notice.contains(&publication.1), "{moved}");
    let state = adlc::state::load(&repo.top.join(".git"), &run).unwrap();
    assert_eq!(state.flail.get("review"), None);
    let review = adlc_review::state::load(&repo.top.join(format!(".git/adlc-next/runs/{run}")))
        .unwrap()
        .unwrap();
    assert_eq!(review.phase, adlc_review::state::Phase::Verifying);
    hand_over(&repo, &run);
    assert_publication_handover(&repo, &engine, &run, &publication);
}

#[test]
fn failed_review_publication_counts_tries_and_hands_over() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    verdict(&repo, &run, "confirmed");
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");

    let remote = repo.top.join(".git/remote.git");
    support::git(
        &repo.top,
        &["init", "--bare", "-q", remote.to_str().unwrap()],
    );
    support::git(
        &repo.top,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    support::git(
        &repo.top,
        &["push", "-q", "origin", "HEAD:refs/heads/master"],
    );
    adlc_evidence::put_evidence(
        &repo.top,
        &run,
        adlc_evidence::EvidenceKind::Lesson,
        b"Synthetic lesson\n",
    )
    .unwrap();
    let reference = format!("refs/adlc/evidence/{}/{run}", adlc_evidence::shard(&run));
    support::git(&remote, &["update-ref", &reference, &repo.base]);
    let publication = adlc_evidence::publish(&repo.top, &run).unwrap_err();
    assert!(publication.message.contains("push"), "{publication:?}");
    assert!(!publication.next.is_empty());

    for count in 1..=3 {
        let refused = ask(&engine, "done");
        assert_eq!(refused["refusal"]["code"], "evidence", "{refused}");
        // The refusal keeps the review's own message after the push failure.
        let message = refused["refusal"]["message"].as_str().unwrap();
        let review = message
            .strip_prefix(&format!("{} ", publication.message))
            .unwrap_or_else(|| panic!("{refused}"));
        assert!(!review.trim().is_empty(), "{refused}");
        assert!(
            refused["refusal"]["next"]
                .as_str()
                .unwrap()
                .contains(&publication.next),
            "{refused}"
        );
        if count < 3 {
            assert_eq!(refused["refusal"]["next"], publication.next, "{refused}");
        } else {
            assert!(
                refused["refusal"]["next"]
                    .as_str()
                    .unwrap()
                    .contains("handover-review"),
                "{refused}"
            );
        }
        let state = adlc::state::load(&repo.top.join(".git"), &run).unwrap();
        assert_eq!(state.flail.get("review"), Some(&count), "{refused}");
    }
    let next = ask(&engine, "next");
    let question = review_handover(&next);
    assert_eq!(question["options"], json!(["retry", "stop"]));
    assert!(
        question["text"]
            .as_str()
            .unwrap()
            .contains(&publication.message)
    );
    assert!(
        question["text"]
            .as_str()
            .unwrap()
            .contains(&publication.next)
    );
}

#[test]
fn fixer_change_to_config_is_refused_at_done_without_a_test_first_freeze() {
    for config_exists in [true, false] {
        let repo = Repo::default();
        if !config_exists {
            std::fs::remove_file(repo.top.join(".adlc/config.json")).unwrap();
        }
        let engine = engine(&repo);
        let run = start(&repo, &engine);
        let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
        assert!(!dir.join("frozen.json").exists());
        repo.write("src/a.rs", "changed\n");
        commit(&repo);
        assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
        verdict(&repo, &run, "confirmed");
        assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");
        let state = adlc_review::state::load(&dir).unwrap().unwrap();
        assert!(state.frozen.contains(&".adlc/config.json".into()));
        // Runs saved by an older binary must acquire the mandatory freeze too.
        let mut legacy = adlc_review::state::load(&dir).unwrap().unwrap();
        legacy.frozen.retain(|path| path != ".adlc/config.json");
        adlc_review::state::save(&dir, &legacy).unwrap();
        // The guard lets the fixer write the file; `done` refuses the change.
        assert_eq!(
            write_decision(&engine, &repo, ".adlc/config.json")["decision"],
            "allow"
        );
        repo.write(
            ".adlc/config.json",
            r#"{"review":{"rounds":1},"signing":{"mode":"unsigned"}}"#,
        );
        let error =
            adlc_review::fix::check_fix(&repo.top, &state.to, &state.may_write, &state.frozen)
                .unwrap_err();
        assert!(
            error.contains("protected") && error.contains(".adlc/config.json"),
            "{error}"
        );
        commit(&repo);
        let refused = ask(&engine, "done");
        assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
        assert!(
            refused["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains("protected"),
            "{refused}"
        );
    }
}

#[test]
fn review_guard_restricts_answer_only_phases_to_their_answer_files_and_lets_fixer_write() {
    use adlc_review::{
        state::{FixCheck, Phase, load, save},
        step::Kind,
    };
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    let verifying = ask(&engine, "done");
    let discovered = adlc::git::discover(&repo.top).unwrap();
    let table = StepTable::new(vec![adlc::review_step::step()]).unwrap();
    let lookup = adlc::lookup::StoreLookup::new(&discovered, &table, "review-fixture", None);
    let response = format!(".adlc/changes/{run_folder}/review-verdicts.json");
    assert_eq!(verifying["mayWrite"], json!([response]));
    assert_eq!(
        lookup.step_of("review-fixture").unwrap().may_write,
        vec![response.clone()]
    );
    // Every answer-only phase (reviewer, verifier, dismissal, fix-review) allows only its own
    // answer file and denies writes to source, config, or other answer files.
    let reviewer_answer = format!(".adlc/changes/{run_folder}/review-r1-correctness.json");
    let dismissal_answer = format!(".adlc/changes/{run_folder}/review-r1-dismissal.json");
    let fix_review_answer = format!(".adlc/changes/{run_folder}/review-r1-review-fix1.json");
    let original = load(&dir).unwrap().unwrap();
    for (name, phase, allowed, denied) in [
        (
            "verifier",
            Phase::Verifying,
            response.as_str(),
            &[
                "src/a.rs",
                ".adlc/config.json",
                reviewer_answer.as_str(),
                dismissal_answer.as_str(),
            ][..],
        ),
        (
            "reviewer",
            Phase::Answering,
            reviewer_answer.as_str(),
            &["src/a.rs", ".adlc/config.json", response.as_str()][..],
        ),
        (
            "dismissal",
            Phase::Dismissing,
            dismissal_answer.as_str(),
            &["src/a.rs", ".adlc/config.json", response.as_str()][..],
        ),
        (
            "fix-review",
            Phase::FixReviewing,
            fix_review_answer.as_str(),
            &["src/a.rs", ".adlc/config.json", response.as_str()][..],
        ),
    ] {
        let mut st = load(&dir).unwrap().unwrap();
        st.phase = phase;
        if phase == Phase::Answering {
            st.reviewers = vec!["correctness".into()];
            st.results.clear();
        } else if phase == Phase::FixReviewing {
            st.fix_check = Some(FixCheck {
                from: st.to.clone(),
                fixed: vec![],
                pass: 1,
                model: None,
                effort: None,
            });
        }
        save(&dir, &st).unwrap();
        assert_eq!(
            write_decision(&engine, &repo, allowed)["decision"],
            "allow",
            "{name}: allow {allowed}"
        );
        for path in denied {
            assert_eq!(
                write_decision(&engine, &repo, path)["decision"],
                "deny",
                "{name}: deny {path}"
            );
        }
    }
    let _ = Kind::Review;
    save(&dir, &original).unwrap();
    verdict(&repo, &run, "confirmed");
    let fixing = ask(&engine, "done");
    assert_eq!(fixing["mayWrite"], json!(["**"]));
    let spec = format!(".adlc/changes/{run_folder}/spec.md");
    for path in ["src/a.rs", spec.as_str(), ".adlc/config.json"] {
        assert_eq!(
            write_decision(&engine, &repo, path)["decision"],
            "allow",
            "fixer {path}"
        );
    }
    // The git folder stays closed.
    assert_eq!(
        write_decision(&engine, &repo, ".git/adlc-next/other")["decision"],
        "deny"
    );
}

#[test]
fn review_write_decisions_read_windows_separators_and_keep_the_git_folder_closed() {
    use adlc_paths::decide::decide;
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    let discovered = adlc::git::discover(&repo.top).unwrap();
    let table = StepTable::new(vec![adlc::review_step::step()]).unwrap();
    let lookup = adlc::lookup::StoreLookup::new(&discovered, &table, "review-fixture", None);
    let mut context = lookup.step_of("review-fixture").unwrap();
    // Synthetic Windows roots use the same text-only resolver on every host.
    context.root = r"C:\Users\Fixture User\repo".into();
    let response = format!(".adlc/changes/{run_folder}/review-verdicts.json");
    let decision = |path: &str| {
        decide(
            &context,
            "write",
            &json!({"filePath":path,"content":"synthetic write"}),
        )
        .to_json()
    };
    for root in [r"C:\Users\Fixture User\repo", "c:/Users/Fixture User/repo"] {
        for path in [response.clone(), response.replace('/', "\\")] {
            let reply = decision(&format!("{root}/{path}"));
            assert_eq!(reply["decision"], "allow", "{reply}");
        }
        // Other worktree files and the git folder stay closed in answer-only review phases.
        for path in [
            "src\\a.rs".into(),
            format!(".adlc\\changes\\{run}\\spec.md"),
            ".adlc\\config.json".into(),
            ".git\\adlc-next\\state.json".into(),
            ".git/config".into(),
            ".GIT\\config".into(),
        ] {
            let reply = decision(&format!("{root}/{path}"));
            assert_eq!(reply["decision"], "deny", "{path}: {reply}");
        }
    }
    // A short 8.3 name may be the repository itself, so the resolver cannot prove that a
    // path through it stays out of the git folder.
    let call = || {
        decision(&format!(
            r"C:\Users\FIXTUR~1\repo/{}",
            response.replace('/', "\\")
        ))
    };
    let reply = if cfg!(windows) {
        // The synthetic path does not exist on Windows; a failed disk model gives the same
        // fail-closed answer as the other hosts.
        adlc_paths::normalise::short_names::with_model_disk(
            |_| adlc_paths::normalise::short_names::Lookup::Failed,
            call,
        )
    } else {
        call()
    };
    assert_eq!(reply["decision"], "deny", "{reply}");
}

#[test]
fn reviewer_failure_exposes_scrubbed_reason_and_oversize_names_split_action() {
    let repo = Repo::default();
    let provider =
        adlc_models::ScriptedProvider::new(vec![
            Err(adlc_models::ProviderError::Transport {
                message: format!(
                    "Synthetic failure {}",
                    ["gh", "p_", &"a".repeat(36)].concat()
                ),
                next: "Check the provider configuration."
            });
            4
        ]);
    let ctx = CheckCtx {
        eval: None,
        top: &repo.top,
        run: support::RUN,
        folder: support::RUN,
        state_dir: &repo.dir,
        answers: &[],
        on_done: true,
    };
    repo.write("src/a.rs", "changed\n");
    let Outcome::NotReady { message, .. } =
        adlc::review_step::check_with_provider(&ctx, Some(&provider))
    else {
        panic!("provider failure must refuse");
    };
    assert!(
        message.contains("Synthetic failure <redacted:token>"),
        "{message}"
    );
    assert!(
        message.contains("Check the provider configuration"),
        "{message}"
    );
    let repo = Repo::default();
    repo.write("src/a.rs", &"x".repeat(512 * 1024));
    let provider = StandIn::default();
    let ctx = CheckCtx {
        eval: None,
        top: &repo.top,
        run: support::RUN,
        folder: support::RUN,
        state_dir: &repo.dir,
        answers: &[],
        on_done: true,
    };
    let Outcome::NotReady { message, .. } =
        adlc::review_step::check_with_provider(&ctx, Some(&provider))
    else {
        panic!("oversized packet must refuse");
    };
    assert!(
        message.contains("512 KiB") && message.contains("Split the change"),
        "{message}"
    );
    assert!(provider.requests.lock().unwrap().is_empty());
}

fn review_signals(repo: &Repo, run: &str, steps: &[&str]) {
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    std::fs::write(dir.join("signals.json"), json!({
        "base":repo.base,
        "signals":[{"id":"behavior-change","from":"request","reason":"Synthetic review signal"}],
        "steps":steps, "notRun":[], "reviewers":["correctness","security","tests"], "size":"full"
    }).to_string()).unwrap();
}

#[test]
fn why_reviewer_is_not_chosen_when_review_is_not_scheduled() {
    let repo = Repo::default();
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![
            Step {
                id: "build",
                instruction: "Synthetic build",
                may_write: &["**"],
                why: "Synthetic build",
                check,
                dispatch: None,
            },
            adlc::review_step::step(),
        ])
        .unwrap(),
    );
    let run = start(&repo, &engine);
    repo.write("db/migrations/001.sql", "new migration\n");
    let why = || {
        engine.handle(&json!({"session":"review-fixture","op":"why","step":"reviewer.contract"}))
    };
    let expected = json!({"ok":true,"reviewer":"contract","state":"not-chosen","reasons":[]});
    review_signals(&repo, &run, &["build"]);
    assert_eq!(why(), expected, "path rules cannot schedule review");
}

#[test]
fn why_reviewer_errors_name_why_as_the_retry_action() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    review_signals(&repo, &run, &["review"]);
    repo.write(".adlc/config.json", "{");
    let reply =
        engine.handle(&json!({"session":"review-fixture","op":"why","step":"reviewer.contract"}));
    assert_eq!(reply["refusal"]["code"], "review-state", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("working tree"),
        "{reply}"
    );
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("retry why"),
        "{reply}"
    );
    assert!(!reply.to_string().contains("done"), "{reply}");
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let mut signals: Value =
        serde_json::from_slice(&std::fs::read(dir.join("signals.json")).unwrap()).unwrap();
    signals["base"] = json!("0".repeat(40));
    std::fs::write(dir.join("signals.json"), signals.to_string()).unwrap();
    let reply =
        engine.handle(&json!({"session":"review-fixture","op":"why","step":"reviewer.contract"}));
    assert_eq!(reply["refusal"]["code"], "review-state", "{reply}");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("retry why"),
        "{reply}"
    );
    assert!(!reply.to_string().contains("done"), "{reply}");
}

#[test]
fn review_rerun_also_runs_the_dependents_of_a_covering_scope() {
    let (repo, engine, _) = scoped_fix(
        json!([
            {"paths":["tests/**"],"command":TEST_FILE_TESTS,"name":"tests"},
            {"paths":["src/**"],"command":SRC_TESTS,"name":"src","dependents":["tests"]}
        ]),
        &["src/a.rs"],
    );
    assert_eq!(ask(&engine, "done")["ok"], true);
    assert_eq!(rerun_commands(&repo), ["tests", "src"]);
}

/// Hands review to the owner while the verifier is due.
fn owner_wait() -> (Repo, Engine, String) {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    ask(&engine, "done");
    hand_over(&repo, &run);
    review_handover(&ask(&engine, "done"));
    (repo, engine, run)
}
fn serve(engine: &Engine, request: Value) -> Value {
    let mut out = Vec::new();
    adlc::serve::serve(
        engine,
        std::io::Cursor::new(format!("{request}\n")),
        &mut out,
    )
    .unwrap();
    serde_json::from_slice(&out).unwrap()
}
/// The owner confirms a review decision on ADLC's confirmation page.
fn owner_decides(repo: &Repo, engine: &Engine, answer: &str, button: &str) -> Value {
    let prompt = serve(
        engine,
        json!({"op":"confirm","session":"review-fixture","kind":"review-handover","params":{"answer":answer},"reason":"Synthetic owner decision"}),
    );
    assert_eq!(prompt["ok"], true, "{prompt}");
    let shown = prompt["confirmPrompt"]["args"]["questions"][0]["question"]
        .as_str()
        .unwrap();
    assert!(
        shown.contains("Accept the review outcome")
            || shown.contains("Restart review from round 1"),
        "{shown}"
    );
    assert!(!shown.contains("Step: "), "{shown}");
    let git = adlc::git::discover(&repo.top).unwrap();
    adlc::approve::chat(
        &git,
        &json!({"session":"review-fixture","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":button},"nonces":[prompt["forward"]]}),
    )
}

fn leader_accepts_review_handover() {
    let (repo, engine, run) = owner_wait();
    for request in [
        json!({"session":"leader","parentSession":null,"tool":"read","args":{}}),
        json!({"session":"dispatcher","parentSession":null,"tool":"read","args":{}}),
        json!({"session":"review-fixture","parentSession":"dispatcher","leaderSession":"leader","tool":"read","args":{}}),
    ] {
        let mut request = request;
        request["op"] = json!("tool-before");
        let linked = engine.handle(&request);
        assert_eq!(linked["ok"], true, "{linked}");
    }
    let vector = adlc_conformance::vectors::load("planning/owner-ask.jsonl")
        .unwrap()
        .into_iter()
        .find(|case| case.id() == "owner-ask.confirm-review-handover")
        .unwrap();
    let kind = &vector.get("confirmation")["kind"];
    let params = &vector.get("confirmation")["params"];
    let mut expected = vector.get("expect")["options"][0]["leaderCall"].clone();
    assert_eq!(expected["params"]["run"], "$run");
    assert_eq!(expected["params"]["kind"], "$kind");
    assert_eq!(expected["params"]["params"], "$params");
    expected["params"]["run"] = json!(run);
    expected["params"]["kind"] = kind.clone();
    expected["params"]["params"] = params.clone();
    let child = serve(
        &engine,
        json!({"op":"confirm","session":"review-fixture","run":run,"kind":kind,"params":params,"reason":expected["reason"],"capabilities":{"questions":false}}),
    );
    assert_eq!(child["ok"], true, "{child}");
    assert!(child.get("confirmPage").is_none(), "{child}");
    let mut request = child["ask"]["options"][0]["leaderCall"].clone();
    assert_eq!(request, expected, "{child}");
    let action = request.as_object_mut().unwrap().remove("action").unwrap();
    request["op"] = action;
    request["session"] = json!("leader");
    let prompt = serve(&engine, request);
    assert_eq!(prompt["ok"], true, "{prompt}");
    assert!(prompt["confirmPage"].is_object(), "{prompt}");
    assert!(prompt["forward"].is_string(), "{prompt}");
    let git = adlc::git::discover(&repo.top).unwrap();
    let before = adlc::state::load(&git.common_dir, &run).unwrap();
    assert_eq!(before.session, "review-fixture");
    assert!(
        !before
            .answers
            .iter()
            .any(|a| a.question == "handover-review")
    );
    let forged = adlc::approve::chat(
        &git,
        &json!({"session":"leader","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":"Yes, accept this outcome"}}),
    );
    assert!(
        forged["text"]
            .as_str()
            .is_some_and(|text| text.contains("Nothing was signed or confirmed")),
        "{forged}"
    );
    let pending = adlc::state::load(&git.common_dir, &run).unwrap();
    assert_eq!(pending.session, before.session);
    assert!(
        !pending
            .answers
            .iter()
            .any(|a| a.question == "handover-review")
    );
    let reply = adlc::approve::chat(
        &git,
        &json!({"session":"leader","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":"Yes, accept this outcome"},"nonces":[prompt["forward"]]}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    let saved = adlc::state::load(&git.common_dir, &run).unwrap();
    assert_eq!(saved.session, before.session);
    assert!(
        saved
            .answers
            .iter()
            .any(|answer| answer.question == "handover-review"
                && answer.text == "accept"
                && answer.by == adlc::state::AnswerBy::Owner)
    );
    assert!(!saved.questions.iter().any(|q| q.id == "handover-review"));
    assert_eq!(ask(&engine, "next")["waitingFor"], "agent");
    let done = ask(&engine, "done");
    assert_eq!(done["ok"], true, "{done}");
    assert!(done["step"].is_null(), "{done}");
    assert_eq!(
        review_results(&repo, &run).last(),
        Some(&adlc_evidence::StepResult::NeedsAttention)
    );
}

/// Contract §12, "Leader answers": an opted-in leader chat accepts the review handover in the
/// owner's place. The answer is the leader's, with its session and reason, never the owner's.
fn leader_answers_review_handover() {
    let repo = Repo::default();
    repo.write(
        ".adlc/config.json",
        &json!({"signing":{"mode":"unsigned"},"humanGates":{"leaderAnswers":"allowed"}})
            .to_string(),
    );
    commit(&repo);
    // A leader answer is an op only for the harness tools, such as serve.
    let served = engine(&repo).with_serve();
    let engine = engine(&repo);
    for request in [
        json!({"session":"leader","parentSession":null,"tool":"read","args":{}}),
        json!({"session":"review-fixture","parentSession":null,"leaderSession":"leader","tool":"read","args":{}}),
    ] {
        let mut request = request;
        request["op"] = json!("tool-before");
        let linked = engine.handle(&request);
        assert_eq!(linked["ok"], true, "{linked}");
    }
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    ask(&engine, "done");
    hand_over(&repo, &run);
    review_handover(&ask(&engine, "done"));
    let answer = |engine: &Engine| {
        serve(
            engine,
            json!({"op":"leader-answer","session":"leader","params":{"run":run,"action":"confirm","kind":"review-handover","params":{"answer":"accept"}},"reason":"The verifier notes are known and tracked."}),
        )
    };
    let refused = answer(&served);
    assert_eq!(
        refused["refusal"]["code"], "leader-answer-not-opted-in",
        "{refused}"
    );
    let page = serve(
        &engine,
        json!({"op":"confirm","session":"leader","kind":"leader-answers","params":{"run":run,"value":"all"},"reason":"Let me answer the child run's waits"}),
    );
    assert_eq!(page["ok"], true, "{page}");
    let git = adlc::git::discover(&repo.top).unwrap();
    let on = adlc::approve::chat(
        &git,
        &json!({"session":"leader","tool":"openchamber_render","input":page["confirmPage"],"data":{"button":"Yes, let the leader chat answer"},"nonces":[page["forward"]]}),
    );
    assert_eq!(on["ok"], true, "{on}");
    let reply = answer(&served);
    assert_eq!(reply["ok"], true, "{reply}");
    let saved = adlc::state::load(&git.common_dir, &run).unwrap();
    assert!(
        saved.answers.iter().any(|a| a.question == "handover-review"
            && a.text == "accept"
            && a.by == adlc::state::AnswerBy::Leader),
        "{:?}",
        saved.answers
    );
    assert_eq!(
        saved.leader_decisions.len(),
        1,
        "{:?}",
        saved.leader_decisions
    );
    assert_eq!(saved.leader_decisions[0].session, "leader");
    assert!(!saved.questions.iter().any(|q| q.id == "handover-review"));
}

#[test]
fn owner_accept_of_a_handover_passes_review_with_needs_attention() {
    if adlc_conformance::test_env::in_git_isolated_child() {
        return;
    }
    let (repo, engine, run) = owner_wait();
    let handover = review_handover(&ask(&engine, "next")).clone();
    assert_eq!(handover["options"], json!(["stop"]));
    assert!(
        handover["text"]
            .as_str()
            .unwrap()
            .contains("confirm the `review-handover` page"),
        "{handover}"
    );
    let reply = owner_decides(&repo, &engine, "accept", "Yes, accept this outcome");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply.get("refusal").is_none(), "{reply}");
    let reply = ask(&engine, "next");
    assert_eq!(reply["waitingFor"], "agent", "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    let reply = ask(&engine, "done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(
        reply["step"].is_null(),
        "the run moves past review: {reply}"
    );
    let results = review_results(&repo, &run);
    assert_eq!(
        results.last(),
        Some(&adlc_evidence::StepResult::NeedsAttention),
        "{results:?}"
    );
    assert!(!results.contains(&adlc_evidence::StepResult::Pass));
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let saved = adlc::state::load(&repo.top.join(".git"), &run).unwrap();
    assert!(
        saved.answers.iter().any(|a| a.question == "handover-review"
            && a.text == "accept"
            && a.by == adlc::state::AnswerBy::Owner),
        "{:?}",
        saved.answers
    );
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    assert!(
        log.contains(r#""kind":"review-handover""#) && log.contains(r#""answer":"accept""#),
        "{log}"
    );
    leader_accepts_review_handover();
    leader_answers_review_handover();
}

#[test]
fn owner_restart_runs_round_one_again_on_the_current_tree() {
    let (repo, engine, run) = owner_wait();
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let before = adlc_review::state::load(&dir).unwrap().unwrap();
    assert_eq!(before.round, 1);
    let reply = owner_decides(&repo, &engine, "restart", "Yes, restart at round 1");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply.get("refusal").is_none(), "{reply}");
    // The owner changed the tree while review waited.
    repo.write("src/b.rs", "owner change\n");
    commit(&repo);
    let reply = ask(&engine, "done");
    assert_eq!(reply["dispatch"]["role"], "verifier", "{reply}");
    let after = adlc_review::state::load(&dir).unwrap().unwrap();
    assert_eq!(after.round, 1);
    assert!(!after.restart && !after.accepted);
    assert!(after.history.is_empty(), "{:?}", after.history);
    assert_eq!(after.phase, adlc_review::state::Phase::Verifying);
    let head = String::from_utf8(
        adlc_conformance::test_env::git()
            .current_dir(&repo.top)
            .args(["rev-parse", "HEAD^{tree}"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(after.to, head.trim());
    assert_ne!(after.to, before.to);
}

#[test]
fn an_agent_answer_cannot_accept_or_restart_a_review_wait() {
    let (repo, engine, run) = owner_wait();
    for text in ["accept", "restart", " Accept "] {
        let refused = answer_review(&engine, text);
        assert_eq!(
            refused["refusal"]["code"], "person-answer-required",
            "{refused}"
        );
        let next = refused["refusal"]["next"].as_str().unwrap();
        assert!(
            next.contains("Call confirm with kind `review-handover`")
                && next.contains("follow the reply's instruction to ask the owner"),
            "{next}"
        );
    }
    review_handover(&ask(&engine, "next"));
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let state = adlc_review::state::load(&dir).unwrap().unwrap();
    assert!(state.waiting_owner());
    let saved = adlc::state::load(&repo.top.join(".git"), &run).unwrap();
    assert!(saved.answers.is_empty(), "{:?}", saved.answers);
}

#[test]
fn a_review_decision_needs_a_waiting_review() {
    let repo = Repo::default();
    let engine = engine(&repo);
    start(&repo, &engine);
    let reply = serve(
        &engine,
        json!({"op":"confirm","session":"review-fixture","kind":"review-handover","params":{"answer":"accept"},"reason":"Synthetic owner decision"}),
    );
    assert_eq!(reply["refusal"]["code"], "confirmation-step", "{reply}");
    let reply = serve(
        &engine,
        json!({"op":"confirm","session":"review-fixture","kind":"review-handover","params":{"answer":"skip"},"reason":"Synthetic owner decision"}),
    );
    assert_eq!(reply["refusal"]["code"], "bad-request", "{reply}");
}

#[test]
fn review_rounds_does_not_skip_the_quick_rerun_of_a_fix() {
    let repo = Repo::default();
    repo.write(
        ".adlc/config.json",
        &json!({
            "signing":{"mode":"unsigned"},
            "review":{"rounds":1},
            "test":{"command":FULL_TESTS,"scopes":[{"paths":["src/**"],"command":FAILING_TESTS}]}
        })
        .to_string(),
    );
    commit(&repo);
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    verdict(&repo, &run, "confirmed");
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");
    repo.write("src/a.rs", "fixed\n");
    commit(&repo);
    // `review.rounds: 1` changes nothing: the failing scope refuses the fix.
    let reply = ask(&engine, "done");
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    assert_eq!(
        adlc_review::state::load(&dir).unwrap().unwrap().phase,
        adlc_review::state::Phase::Fixing
    );
    assert_eq!(ask(&engine, "next")["dispatch"]["role"], "fixer");
}

/// Each reviewer raises a confirmed medium finding on line 1 and a high finding on line 2.
/// The fix review answers with no findings.
fn mixed_check(ctx: &CheckCtx) -> Outcome {
    let text = std::fs::read_to_string(ctx.top.join("src/a.rs")).unwrap_or_default();
    let answer = if text.contains("fixed change") {
        json!({"findings":[]})
    } else {
        json!({"findings":[
            {"severity":"medium","path":"src/a.rs","line":1,"text":"Synthetic confirmed bug"},
            {"severity":"high","path":"src/a.rs","line":2,"text":"Synthetic dismissed bug"}
        ]})
    };
    adlc::review_step::check_with_provider(ctx, Some(&support::FixedReply(answer)))
}

#[test]
fn a_mixed_round_fixes_the_confirmed_finding_and_keeps_the_disputed_id_after_the_fix() {
    let repo = Repo::default();
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check: mixed_check,
            ..engine_step()
        }])
        .unwrap(),
    );
    let run = start(&repo, &engine);
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    repo.write("src/a.rs", "first change\nsecond change\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    // The verifier confirms the finding on line 1 and dismisses the high finding on line 2.
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let state = adlc_review::state::load(&dir).unwrap().unwrap();
    let verdicts = state
        .verifier_findings()
        .iter()
        .map(|f| {
            let verdict = if f.line == 1 { "confirmed" } else { "dismissed" };
            json!({"id":f.id,"verdict":verdict,"reason":"Checked synthetic behavior","checked":{"paths":[f.path],"commands":[{"command":"cargo test","exit":0}]}})
        })
        .collect::<Vec<_>>();
    repo.write(
        &format!(".adlc/changes/{run_folder}/review-verdicts.json"),
        &json!({"verdicts":verdicts}).to_string(),
    );
    commit(&repo);
    // No owner question: the confirmed finding goes to the fixer.
    let reply = ask(&engine, "done");
    assert_eq!(reply["dispatch"]["role"], "fixer", "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    let disputed = || ask(&engine, "status")["reviewFindings"].clone();
    let before = disputed();
    assert_eq!(before["disputed"][0]["id"], "R1", "{before}");
    assert_eq!(before["disputed"][0]["line"], 2, "{before}");
    assert!(before.get("notFixed").is_none(), "{before}");
    repo.write("src/a.rs", "fixed change\nsecond change\n");
    commit(&repo);
    let reply = ask(&engine, "done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(
        review_results(&repo, &run).last(),
        Some(&adlc_evidence::StepResult::Pass)
    );
    assert_eq!(disputed(), before);
}

#[test]
fn why_reviewer_contract_names_the_path_rule() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    review_signals(&repo, &run, &["review"]);
    repo.write(
        "db/migrations/001.sql",
        "create table sample (id integer);\n",
    );
    let why = || {
        engine.handle(&json!({"session":"review-fixture","op":"why","step":"reviewer.contract"}))
    };
    let before = why();
    assert_eq!(before["state"], "would-run", "{before}");
    assert_eq!(before["reasons"][0]["rule"], "**/migrations/**");
    assert_eq!(before["reasons"][0]["path"], "db/migrations/001.sql");
    commit(&repo);
    ask(&engine, "done");
    let after = why();
    assert_eq!(after["state"], "chosen", "{after}");
    assert_eq!(after["reasons"], before["reasons"]);
    repo.write("db/migrations/002.sql", "another change\n");
    assert_eq!(
        why()["reasons"],
        before["reasons"],
        "saved reasons must not move"
    );
    let unknown =
        engine.handle(&json!({"session":"review-fixture","op":"why","step":"reviewer.unknown"}));
    assert_eq!(unknown["refusal"]["code"], "unknown-reviewer");
}

/// A reviewer answer that does not state that its review finished is never a clean review
/// (contract §6, "Review: proof of reviewer answers and verdicts"). Each `done` refuses it and
/// spends a try. After the last try the run hands over, and no statement records a pass.
#[test]
fn a_reviewer_cut_off_at_its_step_limit_ends_the_run_and_is_never_clean() {
    let repo = Repo::default();
    let (engine, packet) = keyless_round(&repo);
    let run = ask(&engine, "status")["run"].as_str().unwrap().to_string();
    for path in packet["mayWrite"].as_array().unwrap() {
        let path = path.as_str().unwrap();
        let text = if path.ends_with("-correctness.json") {
            r#"{"findings":[]}"#
        } else {
            r#"{"findings":[],"complete":true}"#
        };
        repo.write(path, text);
    }
    commit(&repo);
    // The first sets of tries end in the automatic rounds, the set after them ends the run
    // with no question.
    let rounds = adlc_paths::config::ROUNDS_PER_CAUSE_DEFAULT as usize;
    for set in 0..=rounds {
        for _ in 0..3 {
            let refused = ask(&engine, "done");
            assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
            assert!(
                refused["refusal"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("reviewer.correctness did not state that its review finished"),
                "{refused}"
            );
        }
        assert_eq!(
            crate::support::auto_retries(&repo.top, &run, "review"),
            (set + 1).min(rounds)
        );
        if set < rounds {
            assert_eq!(ask(&engine, "next")["waitingFor"], "agent");
        }
    }
    let status = ask(&engine, "status");
    assert_eq!(status["status"], "stopped", "{status}");
    let report = status["stopped"]["report"].as_str().unwrap();
    assert!(report.contains("reviewer.correctness"), "{report}");
    assert!(
        !review_results(&repo, &run).contains(&adlc_evidence::StepResult::Pass),
        "a cut-off reviewer must never pass the review"
    );
    let state: Value = serde_json::from_slice(
        &std::fs::read(
            repo.top
                .join(format!(".git/adlc-next/runs/{run}/review.json")),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(
        !state["results"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|r| r["id"] == "correctness" && r["status"] == "passed"),
        "{state}"
    );
}

/// A keyless review without saved signals waits for every conservative fallback reviewer.
fn keyless_round(repo: &Repo) -> (Engine, Value) {
    repo.write(
        ".adlc/config.json",
        &json!({"signing":{"mode":"unsigned"}}).to_string(),
    );
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check: |ctx| adlc::review_step::check_with_provider(ctx, None),
            ..adlc::review_step::step()
        }])
        .unwrap(),
    );
    start(repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(repo);
    let reply = ask(&engine, "done");
    assert_eq!(reply["dispatches"].as_array().unwrap().len(), 4, "{reply}");
    (engine, reply)
}

/// While reviewers answer in parallel, a `done` on a partial set is a wait, not an error
/// (contract §6, "Review: routes for reviewers"). It adds no try until the wait limit. A set
/// with an invalid answer is an error and adds a try.
#[test]
fn a_partial_set_of_reviewer_answers_waits_without_a_try() {
    // `answers` maps a reviewer to its answer; the others have not answered. `tries` is the
    // try count after `dones` calls of `done`.
    let empty = r#"{"findings":[],"complete":true}"#;
    // The last text of a subagent that the harness stopped at its step limit.
    let cut_off = r#"{"findings":[]}"#;
    for (case, answers, dones, tries, names) in [
        (
            "none",
            &[][..],
            1,
            0,
            "reviewer.correctness, reviewer.security, reviewer.spec-diff, reviewer.tests",
        ),
        (
            "three of four",
            &[
                ("tests", empty),
                ("spec-diff", empty),
                ("correctness", empty),
            ][..],
            1,
            0,
            "reviewer.security has not answered",
        ),
        (
            "three of four, at the wait limit",
            &[
                ("tests", empty),
                ("spec-diff", empty),
                ("correctness", empty),
            ][..],
            10,
            0,
            "reviewer.security has not answered",
        ),
        (
            "three of four, past the wait limit",
            &[
                ("tests", empty),
                ("spec-diff", empty),
                ("correctness", empty),
            ][..],
            11,
            1,
            "The reviewers have not written all their answers after many checks.",
        ),
        (
            "an invalid answer",
            &[
                ("tests", empty),
                ("spec-diff", empty),
                ("correctness", "not JSON"),
            ][..],
            1,
            1,
            "reviewer.correctness wrote invalid JSON",
        ),
        (
            "an answer cut off at the harness step limit",
            &[
                ("tests", empty),
                ("correctness", cut_off),
                ("security", empty),
                ("spec-diff", empty),
            ][..],
            1,
            1,
            "reviewer.correctness did not state that its review finished",
        ),
    ] {
        let repo = Repo::default();
        let (engine, packet) = keyless_round(&repo);
        for (id, text) in answers {
            let path = packet["mayWrite"]
                .as_array()
                .unwrap()
                .iter()
                .map(|path| path.as_str().unwrap())
                .find(|path| path.ends_with(&format!("-{id}.json")))
                .unwrap();
            repo.write(path, text);
        }
        if !answers.is_empty() {
            commit(&repo);
        }
        let mut reply = Value::Null;
        for _ in 0..dones {
            reply = ask(&engine, "done");
            assert_eq!(reply["refusal"]["code"], "not-ready", "{case}: {reply}");
        }
        assert!(
            reply["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains(names),
            "{case}: {reply}"
        );
        let status = ask(&engine, "status");
        assert_eq!(status["flail"]["count"], tries, "{case}");
        let causes = &status["timing"]["review"]["causes"];
        if matches!(
            case,
            "none"
                | "three of four"
                | "three of four, at the wait limit"
                | "three of four, past the wait limit"
        ) {
            assert_eq!(causes["reviewer-not-answered"], dones, "{case}: {causes}");
        } else {
            assert!(
                causes.get("reviewer-not-answered").is_none(),
                "{case}: {causes}"
            );
        }
        // No answer was taken: the round still waits for every reviewer.
        let next = ask(&engine, "next");
        assert_eq!(next["waitingFor"], "agent", "{case}: {next}");
        assert_eq!(next["dispatches"].as_array().unwrap().len(), 4, "{case}");
    }
}
