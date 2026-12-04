#[path = "../../adlc-review/tests/support/mod.rs"]
mod support;
use adlc_core::{
    engine::Engine,
    steps::{self, CheckCtx, Outcome, Step, StepTable},
};
use serde_json::{Value, json};
use support::{Repo, StandIn};

fn check(ctx: &CheckCtx) -> Outcome {
    adlc_core::review_step::check_with_provider(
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
        dispatch: Some(adlc_core::review_step::dispatch),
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
    repo.write(&format!(".adlc/changes/{run}/spec.md"), "Synthetic spec\n");
    repo.write(&format!(".adlc/changes/{run}/ticket.json"), "{}\n");
    adlc_packs::freeze::accept_planner_ticket(
        &repo.top,
        &run,
        &repo.top.join(format!(".git/adlc-next/runs/{run}")),
    )
    .unwrap();
    run
}
fn verdict(repo: &Repo, run: &str, outcome: &str) {
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let state = adlc_review::state::load(&dir).unwrap().unwrap();
    let verdicts = state
        .verifier_findings()
        .iter()
        .map(|f| json!({"id":f.id,"verdict":outcome,"reason":"Checked synthetic behavior","checked":{"paths":[f.path],"commands":[{"command":"cargo test","exit":0}]}}))
        .collect::<Vec<_>>();
    let changes = repo.top.join(format!(".adlc/changes/{run}"));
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
            check: |ctx| adlc_core::review_step::check_with_provider(ctx, None),
            ..adlc_core::review_step::step()
        }])
        .unwrap(),
    );
    let started = ask(&engine, "start");
    assert_eq!(started["step"], "review", "{started}");
    let run = started["run"].as_str().unwrap();
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    review_signals(&repo, run, &["review"]);
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    repo.write(
        &format!(".adlc/changes/{run}/ticket.json"),
        &ticket.to_string(),
    );
    adlc_packs::freeze::accept_planner_ticket(&repo.top, run, &dir).unwrap();
    let spec_path = format!(".adlc/changes/{run}/spec.md");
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
    let covered = adlc_core::planning::covered_plan(&repo.top, run).unwrap();
    if case == "long-approved" {
        let parsed = adlc_ticket::spec::parse(&spec).unwrap();
        assert_eq!(
            covered.hash(),
            adlc_ticket::approval::covered_ticket(&parsed, &ticket).hash()
        );
    }
    let approval = adlc_core::planning::approval_statement(&repo.top, run, &covered).unwrap();
    adlc_evidence::append_person(&repo.top, run, approval, &adlc_evidence::Signer::Unsigned)
        .unwrap();
    assert!(adlc_core::planning::has_approval(&repo.top, run).unwrap());
    match case {
        "approved" | "long-approved" => {}
        "changed" => {
            repo.write(
                &spec_path,
                &spec.replace("Rename the check.", "Rename the test."),
            );
            assert!(!adlc_core::planning::has_approval(&repo.top, run).unwrap());
        }
        "broken-plan" => {
            repo.write(&spec_path, "The spec no longer parses.\n");
            assert!(adlc_core::planning::covered_plan(&repo.top, run).is_err());
        }
        "broken-approval" => {
            support::git(
                &repo.top,
                &["update-ref", &format!("refs/adlc/cert/{run}"), "HEAD"],
            );
            assert!(adlc_core::planning::has_approval(&repo.top, run).is_err());
        }
        _ => unreachable!(),
    }
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    if case == "broken-approval" {
        // Isolate the optional review lookup from the engine's mandatory chain checks.
        let outcome = adlc_core::review_step::check_with_provider(
            &CheckCtx {
                eval: None,
                top: &repo.top,
                run,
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
fn review_changed_tests_ignores_an_unreadable_plan() {
    assert!(
        changed_tests_review_packet("broken-plan")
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
            check: |ctx| adlc_core::review_step::check_with_provider(ctx, None),
            ..adlc_core::review_step::step()
        }])
        .unwrap(),
    );
    let started = ask(&engine, "start");
    let run = started["run"].as_str().unwrap();
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    review_signals(&repo, run, &["review"]);
    let mut signals: Value =
        serde_json::from_slice(&std::fs::read(dir.join("signals.json")).unwrap()).unwrap();
    signals["signals"] =
        json!([{"id":"sensitive-code","from":"request","reason":"Synthetic risk"}]);
    signals["reviewers"] = json!(["security"]);
    std::fs::write(dir.join("signals.json"), signals.to_string()).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    repo.write(
        &format!(".adlc/changes/{run}/ticket.json"),
        &ticket.to_string(),
    );
    adlc_packs::freeze::accept_planner_ticket(&repo.top, run, &dir).unwrap();
    let spec = "# Change\n\n## Intent\nChange fixture.\n\n## Done when\nFixture is ready.\n\n## Out of scope\n- Other work.\n\n## Changed tests\n- `__tests__/cases.txt`: Add a case.\n\n---\n\n## Appendix\n### Checks\nCheck 1: `git --version`\n";
    repo.write(&format!(".adlc/changes/{run}/spec.md"), spec);
    commit(&repo);
    let covered = adlc_core::planning::covered_plan(&repo.top, run).unwrap();
    let statement = adlc_core::planning::approval_statement(&repo.top, run, &covered).unwrap();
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
            check: |ctx| adlc_core::review_step::check_with_provider(ctx, None),
            ..adlc_core::review_step::step()
        }])
        .unwrap(),
    );
    let report = engine.handle(&json!({"session":"review-fixture","op":"start","request":"Synthetic change","capabilities":{"modelPerDispatch":true},"harness":{"modelNaming":"gateway","agents":["general"],"defaultAgent":"general"}}));
    assert_eq!(report["ok"], true, "{report}");
    let run = report["run"].as_str().unwrap();
    repo.write(&format!(".adlc/changes/{run}/spec.md"), "Synthetic spec\n");
    repo.write(&format!(".adlc/changes/{run}/ticket.json"), "{}\n");
    adlc_packs::freeze::accept_planner_ticket(
        &repo.top,
        run,
        &repo.top.join(format!(".git/adlc-next/runs/{run}")),
    )
    .unwrap();
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    let reply = adlc_models::stub::without_provider_env(|| ask(&engine, "done"));
    assert_eq!(reply["dispatch"]["role"], "reviewer.correctness", "{reply}");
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
        json!([format!(".adlc/changes/{run}/review-r1-correctness.json")])
    );
}

#[test]
fn pinned_same_family_reviewer_dispatch_shows_advisory_note() {
    let repo = Repo::default();
    repo.write(".adlc/config.json", &json!({"signing":{"mode":"unsigned"},"models":{"strengths":{"mid":["acme/mid","globex/mid"]},"roles":{"reviewer.correctness":{"model":"acme/pinned","effort":"high"}}}}).to_string());
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check: |ctx| adlc_core::review_step::check_with_provider(ctx, None),
            ..adlc_core::review_step::step()
        }])
        .unwrap(),
    );
    let report = adlc_models::stub::without_provider_env(|| {
        engine.handle(&json!({"session":"review-fixture","op":"start","request":"Synthetic change","capabilities":{"modelPerDispatch":true},"harness":{"modelNaming":"gateway","agents":["general"],"defaultAgent":"general"}}))
    });
    assert_eq!(report["ok"], true, "{report}");
    let run = report["run"].as_str().unwrap();
    repo.write(&format!(".adlc/changes/{run}/spec.md"), "Synthetic spec\n");
    repo.write(&format!(".adlc/changes/{run}/ticket.json"), "{}\n");
    adlc_packs::freeze::accept_planner_ticket(
        &repo.top,
        run,
        &repo.top.join(format!(".git/adlc-next/runs/{run}")),
    )
    .unwrap();
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    let reply = adlc_models::stub::without_provider_env(|| ask(&engine, "done"));
    assert_eq!(reply["dispatch"]["role"], "reviewer.correctness", "{reply}");
    assert_eq!(reply["dispatch"]["model"], "acme/pinned");
    assert_eq!(reply["dispatch"]["gatewayModel"], "acme/pinned");
    assert_eq!(reply["dispatch"]["effort"], "high");
    let note = reply["dispatch"]["note"].as_str().unwrap();
    for expected in ["Kept pinned acme/pinned", "family (acme)", "use a strength"] {
        assert!(note.contains(expected), "{note}");
    }
}

#[test]
fn keyed_pinned_same_family_reviewers_show_one_advisory_note() {
    let repo = Repo::default();
    repo.write(".adlc/config.json", &json!({"signing":{"mode":"unsigned"},"models":{"strengths":{"mid":["acme/mid","other/mid"]},"roles":{"reviewer":{"model":"acme/pinned"}}}}).to_string());
    // Review reads its model settings from the run base.
    commit(&repo);
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check: |ctx| {
                adlc_core::review_step::check_with_provider(ctx, Some(&StandIn::default()))
            },
            ..adlc_core::review_step::step()
        }])
        .unwrap(),
    );
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    let reply = ask(&engine, "done");
    assert_eq!(reply["ok"], true, "{reply}");
    let note = reply["notice"].as_str().unwrap();
    for expected in ["Kept pinned acme/pinned", "family (acme)", "use a strength"] {
        assert!(note.contains(expected), "{note}");
    }
    assert_eq!(note.matches("Kept pinned").count(), 1, "{note}");
    let state = adlc_review::state::load(&repo.top.join(format!(".git/adlc-next/runs/{run}")))
        .unwrap()
        .unwrap();
    assert_eq!(state.notice().as_deref(), Some(note));
    assert_eq!(state.results.len(), 3);
    assert!(
        state
            .results
            .iter()
            .all(|r| r.model == "acme/pinned" && r.same_family)
    );
}

fn assert_harness_model_evidence(model_per_dispatch: bool, harness: Value, expected: &str) {
    let repo = Repo::default();
    repo.write(".adlc/config.json", &json!({"signing":{"mode":"unsigned"},"models":{"strengths":{"mid":["acme/mid","other/mid"]}}}).to_string());
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check: |ctx| adlc_core::review_step::check_with_provider(ctx, None),
            ..adlc_core::review_step::step()
        }])
        .unwrap(),
    );
    let started = engine.handle(&json!({"session":"review-fixture","op":"start","request":"Synthetic change","capabilities":{"modelPerDispatch":model_per_dispatch},"harness":harness}));
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap();
    repo.write(&format!(".adlc/changes/{run}/spec.md"), "Synthetic spec\n");
    repo.write(&format!(".adlc/changes/{run}/ticket.json"), "{}\n");
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    adlc_packs::freeze::accept_planner_ticket(&repo.top, run, &dir).unwrap();
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    let mut reply = adlc_models::stub::without_provider_env(|| ask(&engine, "done"));
    for id in ["correctness", "security", "tests"] {
        assert_eq!(
            reply["dispatch"]["role"],
            format!("reviewer.{id}"),
            "{reply}"
        );
        assert_eq!(
            reply["dispatch"]["title"],
            format!("review · {id}"),
            "{reply}"
        );
        assert_eq!(
            reply["dispatch"]["model"].is_null(),
            expected == "unknown",
            "{reply}"
        );
        repo.write(reply["mayWrite"][0].as_str().unwrap(), r#"{"findings":[]}"#);
        commit(&repo);
        reply = adlc_models::stub::without_provider_env(|| ask(&engine, "done"));
    }
    assert!(reply["step"].is_null(), "{reply}");
    let chain = adlc_evidence::read_chain(&repo.top, run).unwrap();
    let review = chain
        .iter()
        .map(|(_, bytes)| serde_json::from_slice::<adlc_evidence::Statement>(bytes).unwrap())
        .find(|s| s.predicate.step == "review")
        .unwrap();
    assert_eq!(review.predicate.reviewers.len(), 3);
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
fn keyless_reviewer_without_harness_provider_records_unknown_model() {
    assert_harness_model_evidence(
        true,
        json!({"modelNaming":"provider-prefix","agents":["general"],"defaultAgent":"general"}),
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
            check: |ctx| adlc_core::review_step::check_with_provider(ctx, None),
            ..adlc_core::review_step::step()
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
    repo.write(&format!(".adlc/changes/{run}/spec.md"), "Synthetic spec\n");
    repo.write(&format!(".adlc/changes/{run}/ticket.json"), "{}\n");
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    adlc_packs::freeze::accept_planner_ticket(&repo.top, run, &dir).unwrap();
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    let reply = adlc_models::stub::without_provider_env(|| ask(&engine, "done"));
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
            check: |ctx| adlc_core::review_step::check_with_provider(ctx, None),
            ..adlc_core::review_step::step()
        }])
        .unwrap(),
    );
    let started = engine.handle(&json!({"session":"review-fixture","op":"start","request":"Synthetic change","capabilities":{"toolHook":true,"subagents":true}}));
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap();
    repo.write(&format!(".adlc/changes/{run}/spec.md"), "Synthetic spec\n");
    repo.write(&format!(".adlc/changes/{run}/ticket.json"), "{}\n");
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    adlc_packs::freeze::accept_planner_ticket(&repo.top, run, &dir).unwrap();
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    let mut reply = adlc_models::stub::without_provider_env(|| ask(&engine, "done"));
    for id in ["correctness", "security", "tests"] {
        assert_eq!(
            reply["dispatch"]["role"],
            format!("reviewer.{id}"),
            "{reply}"
        );
        // The main agent writes the answer itself.
        repo.write(reply["mayWrite"][0].as_str().unwrap(), r#"{"findings":[]}"#);
        commit(&repo);
        let refused = adlc_models::stub::without_provider_env(|| ask(&engine, "done"));
        assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
        assert!(
            refused["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains(&format!("the core saw no subagent call for reviewer.{id}")),
            "{refused}"
        );
        assert!(
            refused["refusal"]["next"]
                .as_str()
                .unwrap()
                .starts_with(&format!("Dispatch reviewer.{id} as given")),
            "{refused}"
        );
        // The holder's subagent call for this reviewer lets the answer count.
        let call = engine.handle(&json!({"session":"review-fixture","op":"tool-before","parentSession":null,"tool":"task","args":{"prompt":"Review the packet."}}));
        assert_eq!(call["decision"], "allow", "{call}");
        reply = adlc_models::stub::without_provider_env(|| ask(&engine, "done"));
    }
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
fn verifier_and_fixer_cannot_write_or_commit_round_answers() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    let root = adlc_core::git::discover(&repo.top).unwrap().top;
    for phase in ["verifier", "fixer"] {
        for round in [1, 2] {
            let path = format!(".adlc/changes/{run}/review-r{round}-correctness.json");
            let decision = write_decision(&engine, &repo, &path);
            assert_eq!(decision["decision"], "deny", "{phase}: {decision}");
            assert!(
                decision["reason"].as_str().unwrap().contains("frozen"),
                "{phase}: {decision}"
            );
            let decision = engine.handle(&json!({"session":"review-fixture","op":"tool-before","tool":"bash","args":{"command":format!("git commit -m Review -- {path}"),"workdir":root}}));
            assert_eq!(decision["decision"], "deny", "{phase}: {decision}");
        }
        if phase == "verifier" {
            verdict(&repo, &run, "confirmed");
            assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");
        }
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
        adlc_core::review_step::check_with_provider(ctx, Some(&support::FixedReply(answer)))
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
                ..adlc_core::review_step::step()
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
    assert_eq!(state.round, 2);
    assert_eq!(state.phase, adlc_review::state::Phase::Passed);
}

#[test]
fn review_instruction_relays_only_core_questions() {
    for step in [
        adlc_core::review_step::step(),
        adlc_core::second_opinion_step::step(),
    ] {
        for required in [
            "Relay only the owner questions that done returns",
            "If a subagent asks for leave",
            "do not wait in chat",
            "call done again",
        ] {
            assert!(
                step.instruction.contains(required),
                "{} missing {required}: {}",
                step.id,
                step.instruction
            );
        }
        assert!(
            !step.instruction.contains("Relay any owner question"),
            "{}: {}",
            step.id,
            step.instruction
        );
    }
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
fn review_rerun_uses_distinct_covering_commands_in_config_order() {
    let (repo, engine, _) = scoped_fix(
        json!([
            {"paths":["tests/**"],"command":TEST_FILE_TESTS},
            {"paths":["src/**"],"command":SRC_TESTS},
            {"paths":["src/**"],"command":TEST_FILE_TESTS}
        ]),
        &["src/a.rs", "tests/regression.rs"],
    );
    assert_eq!(ask(&engine, "done")["ok"], true);
    assert_eq!(rerun_commands(&repo), ["tests", "src"]);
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
fn review_rerun_counts_a_deleted_path_in_its_scope() {
    let (repo, engine, _) = scoped_fix(
        json!([{"paths":["src/**"],"command":SRC_TESTS}]),
        &["src/a.rs"],
    );
    std::fs::remove_file(repo.top.join("src/a.rs")).unwrap();
    commit(&repo);
    ask(&engine, "done");
    assert_eq!(rerun_commands(&repo), ["src"]);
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
        message.contains("frozen") && message.contains(".adlc/config.json"),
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
    assert!(brief.contains("the core reruns the test scopes"), "{brief}");
    assert!(brief.contains("Do not run the test command"), "{brief}");
    assert!(
        brief.contains("test rerun after the last fix failed"),
        "{brief}"
    );
    assert!(brief.contains(FAILING_TESTS), "{brief}");
}

#[test]
fn fixer_brief_drops_a_rerun_result_after_the_rerun_passes() {
    let (repo, engine, run) = scoped_fix(
        json!([{"paths":["src/**"],"command":SRC_TESTS}]),
        &["src/a.rs"],
    );
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    std::fs::write(dir.join("review-test-rerun.json"), "\"stale failure\"").unwrap();
    assert_eq!(ask(&engine, "done")["ok"], true);
    assert!(!dir.join("review-test-rerun.json").exists());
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
    adlc_core::state::append_log(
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
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");

    let path = format!(".adlc/changes/{run}/review-verdicts.json");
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
    assert_eq!(
        review_handover(&ask(&engine, "next"))["options"],
        json!(["retry", "stop"])
    );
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
    let mut state = adlc_core::state::load(&common, &run).unwrap();
    state.builder = Some(state.session.clone());
    adlc_core::state::save_atomic(&adlc_core::state::run_dir(&common, &run), &state).unwrap();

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
    let after = adlc_core::state::load(&common, &run).unwrap();
    assert_eq!(after.flail, state.flail);
}

#[test]
fn a_stale_verdict_refuses_without_a_try() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    verdict(&repo, &run, "confirmed");
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");
    repo.write("src/a.rs", "still bad\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");

    let refused =
        engine.handle(&json!({"session":"review-fixture","op":"done","step":"not-a-step"}));
    assert_eq!(refused["refusal"]["code"], "unknown-step", "{refused}");
    let common = repo.top.join(".git");
    let before = adlc_core::state::load(&common, &run).unwrap();
    assert_eq!(before.flail.get("review"), Some(&1));

    for _ in 0..adlc_core::engine::FLAIL_LIMIT + 2 {
        let reply = ask(&engine, "done");
        assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
        let next = ask(&engine, "next");
        assert_eq!(next["waitingFor"], "agent", "{next}");
        assert!(next["questions"].is_null(), "{next}");
        assert_eq!(next["dispatch"]["role"], "verifier", "{next}");
    }
    let after = adlc_core::state::load(&common, &run).unwrap();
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
        commit(&repo);
        assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
        if stale {
            verdict(&repo, &run, "confirmed");
            assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");
            repo.write("src/a.rs", "still bad\n");
            commit(&repo);
            assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
        }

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
        for _ in 0..10 {
            wait_without_a_try();
        }
        for count in 1..=adlc_core::engine::FLAIL_LIMIT {
            let reply = ask(&engine, "done");
            assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
            assert!(
                reply["refusal"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("after many checks"),
                "{reply}"
            );
            assert_eq!(ask(&engine, "status")["flail"]["count"], count);
            let next = ask(&engine, "next");
            if count < adlc_core::engine::FLAIL_LIMIT {
                assert_eq!(next["waitingFor"], "agent", "{next}");
                assert!(next["questions"].is_null(), "{next}");
            } else {
                assert_eq!(review_handover(&next)["options"], json!(["retry", "stop"]));
            }
        }

        assert_eq!(answer_review(&engine, "retry")["waitingFor"], "agent");
        wait_without_a_try();
        verdict(&repo, &run, "confirmed");
        assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");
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
fn dismissed_high_finding_waits_for_owner() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    ask(&engine, "done");
    verdict(&repo, &run, "dismissed");
    let reply = ask(&engine, "done");
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    assert!(!reply["questions"].as_array().unwrap().is_empty());
    let chain = adlc_evidence::read_chain(&repo.top, &run).unwrap();
    let statement: adlc_evidence::Statement =
        serde_json::from_slice(&chain.last().unwrap().1).unwrap();
    assert_eq!(
        statement.predicate.result,
        adlc_evidence::StepResult::NeedsAttention
    );
    let reviewer = statement
        .predicate
        .reviewers
        .iter()
        .find(|r| r.id == "correctness")
        .unwrap();
    assert_eq!(reviewer.dismissed, 1);
    assert_eq!(reviewer.needs_person, 1);
}
#[test]
fn review_stops_after_configured_rounds() {
    let repo = Repo::default();
    repo.write(
        ".adlc/config.json",
        r#"{"review":{"rounds":1},"signing":{"mode":"unsigned"}}"#,
    );
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    ask(&engine, "done");
    verdict(&repo, &run, "confirmed");
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");
    repo.write("src/a.rs", "fixed\n");
    commit(&repo);
    let reply = ask(&engine, "done");
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let state: Value =
        serde_json::from_slice(&std::fs::read(dir.join("review.json")).unwrap()).unwrap();
    assert_eq!(state["round"], 1);
    assert_eq!(state["phase"], "owner");
    assert_eq!(
        steps::builtin()
            .ids()
            .iter()
            .filter(|s| **s == "review")
            .count(),
        1
    );
}

/// Finds a high bug in `src/a.rs` until the file holds a good fix.
fn until_good(ctx: &CheckCtx) -> Outcome {
    let text = std::fs::read_to_string(ctx.top.join("src/a.rs")).unwrap_or_default();
    let answer = if text.contains("good") {
        json!({"findings":[]})
    } else {
        json!({"findings":[{"severity":"high","path":"src/a.rs","line":1,"text":"Synthetic bug"}]})
    };
    adlc_core::review_step::check_with_provider(ctx, Some(&support::FixedReply(answer)))
}
/// One review round, then a fix that reaches the configured limit of one.
fn review_at_rounds_limit(last_fix: &str) -> (Repo, Engine, String, Value) {
    let repo = Repo::default();
    repo.write(
        ".adlc/config.json",
        r#"{"review":{"rounds":1},"signing":{"mode":"unsigned"}}"#,
    );
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check: until_good,
            ..adlc_core::review_step::step()
        }])
        .unwrap(),
    );
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    verdict(&repo, &run, "confirmed");
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");
    repo.write("src/a.rs", last_fix);
    commit(&repo);
    let reply = ask(&engine, "done");
    (repo, engine, run, reply)
}
/// The wait count lasts for the whole step. A long review with honest rounds,
/// where the agent mostly waits for each subagent, stays under the cap.
#[test]
fn a_long_review_with_honest_rounds_passes_without_the_owner() {
    let repo = Repo::default();
    repo.write(
        ".adlc/config.json",
        r#"{"review":{"rounds":5},"signing":{"mode":"unsigned"}}"#,
    );
    // The rounds limit is the smaller of the run base's and the working tree's.
    commit(&repo);
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check: until_good,
            ..adlc_core::review_step::step()
        }])
        .unwrap(),
    );
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    for round in 1..=4 {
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
        repo.write("src/a.rs", &format!("still bad {round}\n"));
        commit(&repo);
    }
    repo.write("src/a.rs", "good fix\n");
    commit(&repo);
    let reply = ask(&engine, "done");
    // The step passed: the one-step run finished with no owner question.
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    assert_eq!(ask(&engine, "status")["flail"]["count"], 0);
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
fn rounds_limit_handover_offers_another_round_and_a_clean_round_passes() {
    if adlc_conformance::test_env::in_git_isolated_child() {
        return;
    }
    let (repo, engine, run, reply) = review_at_rounds_limit("good fix\n");
    let question = review_handover(&reply);
    assert_eq!(question["options"], json!(["another round", "stop"]));
    let text = question["text"].as_str().unwrap();
    assert!(
        text.starts_with("Review reached the configured rounds limit"),
        "{text}"
    );
    assert!(
        text.contains(
            "`another round` to raise the rounds limit by one and re-review the last fix"
        ) && text.contains("`stop` to stop the run"),
        "{text}"
    );
    assert_eq!(
        review_results(&repo, &run),
        [adlc_evidence::StepResult::NeedsAttention]
    );
    let reply = answer_review(&engine, "another round");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["waitingFor"], "agent", "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    assert!(ask(&engine, "next")["questions"].is_null());
    let reply = ask(&engine, "done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    assert_eq!(
        review_results(&repo, &run),
        [
            adlc_evidence::StepResult::NeedsAttention,
            adlc_evidence::StepResult::Pass
        ]
    );
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let state = adlc_review::state::load(&dir).unwrap().unwrap();
    assert_eq!(state.phase, adlc_review::state::Phase::Passed);
    assert_eq!((state.round, state.limit, state.granted_rounds), (2, 2, 1));
}

#[test]
fn one_another_round_answer_grants_exactly_one_review_round() {
    let (repo, engine, run, reply) = review_at_rounds_limit("still bad\n");
    review_handover(&reply);
    assert_eq!(
        answer_review(&engine, "another round")["waitingFor"],
        "agent"
    );
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    verdict(&repo, &run, "confirmed");
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");
    repo.write("src/a.rs", "still bad again\n");
    commit(&repo);
    let reply = ask(&engine, "done");
    assert_eq!(
        review_handover(&reply)["options"],
        json!(["another round", "stop"])
    );
    // The first answer is spent: nothing starts a third round by itself.
    review_handover(&ask(&engine, "next"));
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let state = adlc_review::state::load(&dir).unwrap().unwrap();
    assert!(state.at_rounds_limit());
    assert_eq!((state.round, state.limit, state.granted_rounds), (2, 2, 1));
    assert_eq!(
        answer_review(&engine, "another round")["waitingFor"],
        "agent"
    );
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    let state = adlc_review::state::load(&dir).unwrap().unwrap();
    assert_eq!((state.round, state.limit, state.granted_rounds), (3, 3, 2));
}

#[test]
fn dismissed_high_handover_offers_only_stop() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    ask(&engine, "done");
    verdict(&repo, &run, "dismissed");
    let reply = ask(&engine, "done");
    assert_eq!(review_handover(&reply)["options"], json!(["stop"]));
    let refused = answer_review(&engine, "another round");
    assert_eq!(refused["refusal"]["code"], "not-an-answer", "{refused}");
    assert!(
        refused["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("one of: stop."),
        "{refused}"
    );
}

fn write_decision(engine: &Engine, repo: &Repo, path: &str) -> Value {
    // Windows temp_dir may use an 8.3 alias. Like tool_before.rs, build absolute
    // requests from Git's root, which is the spelling the core compares against.
    let root = adlc_core::git::discover(&repo.top).unwrap().top;
    engine.handle(&json!({"session":"review-fixture","op":"tool-before","tool":"write","args":{"filePath":root.join(path),"content":"synthetic write"}}))
}

#[test]
fn an_empty_fix_hands_over_after_three_tries() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    verdict(&repo, &run, "confirmed");
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");
    for _ in 0..2 {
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
    let third = ask(&engine, "done");
    assert_eq!(third["refusal"]["code"], "not-ready", "{third}");
    assert!(
        third["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("handover-review"),
        "{third}"
    );
    let next = ask(&engine, "next");
    assert_eq!(next["waitingFor"], "owner", "{next}");
    assert_eq!(next["questions"][0]["id"], "handover-review", "{next}");
    assert_eq!(
        next["questions"][0]["options"],
        json!(["retry", "stop"]),
        "{next}"
    );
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
    for count in 1..=adlc_core::engine::FLAIL_LIMIT {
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
        let state = adlc_core::state::load(&repo.top.join(".git"), run).unwrap();
        assert_eq!(state.flail.get("review"), Some(&count), "{refused}");
        if count < adlc_core::engine::FLAIL_LIMIT {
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

fn clean_review(ctx: &CheckCtx) -> Outcome {
    adlc_core::review_step::check_with_provider(ctx, Some(&StandIn::default()))
}

fn clean_review_engine(repo: &Repo) -> Engine {
    Engine::new(
        repo.top.clone(),
        StepTable::new(vec![
            Step {
                check: clean_review,
                ..adlc_core::review_step::step()
            },
            Step {
                id: "build",
                instruction: "Synthetic build",
                may_write: &["**"],
                why: "Synthetic build",
                check: |_| Outcome::Pass,
                dispatch: None,
            },
        ])
        .unwrap(),
    )
}

#[test]
fn terminal_review_ask_with_failing_push_hands_over() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    verdict(&repo, &run, "dismissed");
    let publication = failing_origin(&repo, &run);
    assert_publication_handover(&repo, &engine, &run, &publication);
}

#[test]
fn checked_pass_with_failing_push_hands_over() {
    let repo = Repo::default();
    let engine = clean_review_engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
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
    let state = adlc_core::state::load(&repo.top.join(".git"), &run).unwrap();
    assert_eq!(state.flail.get("review"), None);
    let review = adlc_review::state::load(&repo.top.join(format!(".git/adlc-next/runs/{run}")))
        .unwrap()
        .unwrap();
    assert_eq!(review.phase, adlc_review::state::Phase::Verifying);
    verdict(&repo, &run, "dismissed");
    assert_publication_handover(&repo, &engine, &run, &publication);
}

#[test]
fn pending_review_pass_with_failing_push_hands_over() {
    let repo = Repo::default();
    // Keep the saved passing review while a synthetic check returns Pass for the new tree.
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![
            Step {
                check: |_| Outcome::Pass,
                ..adlc_core::review_step::step()
            },
            Step {
                id: "build",
                instruction: "Synthetic build",
                may_write: &["**"],
                why: "Synthetic build",
                check: |_| Outcome::Pass,
                dispatch: None,
            },
        ])
        .unwrap(),
    );
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "reviewed change\n");
    commit(&repo);
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let ctx = CheckCtx {
        eval: None,
        top: &repo.top,
        run: &run,
        state_dir: &dir,
        answers: &[],
        on_done: true,
    };
    assert_eq!(clean_review(&ctx), Outcome::Pass);
    let review = adlc_review::state::load(&dir).unwrap().unwrap();
    assert_eq!(review.phase, adlc_review::state::Phase::Passed);
    repo.write("src/a.rs", "changed after review\n");
    commit(&repo);
    assert_ne!(
        review.to,
        support::git(&repo.top, &["rev-parse", "HEAD^{tree}"])
    );
    let publication = failing_origin(&repo, &run);
    assert_publication_handover(&repo, &engine, &run, &publication);
    assert_eq!(
        review_results(&repo, &run),
        [adlc_evidence::StepResult::NeedsAttention]
    );
}

#[test]
fn successful_pass_clears_publication_failure_tries() {
    let repo = Repo::default();
    let engine = clean_review_engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    let _publication = failing_origin(&repo, &run);
    for count in 1..adlc_core::engine::FLAIL_LIMIT {
        let refused = ask(&engine, "done");
        assert_eq!(refused["refusal"]["code"], "evidence", "{refused}");
        let state = adlc_core::state::load(&repo.top.join(".git"), &run).unwrap();
        assert_eq!(state.flail.get("review"), Some(&count), "{refused}");
    }
    let reference = format!("refs/adlc/evidence/{}/{run}", adlc_evidence::shard(&run));
    support::git(
        &repo.top,
        &[
            "push",
            "--force",
            "origin",
            &format!("{reference}:{reference}"),
        ],
    );
    let passed = ask(&engine, "done");
    assert_eq!(passed["ok"], true, "{passed}");
    assert_eq!(passed["step"], "build", "{passed}");
    let state = adlc_core::state::load(&repo.top.join(".git"), &run).unwrap();
    assert_eq!(state.flail.get("review"), None);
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
        let state = adlc_core::state::load(&repo.top.join(".git"), &run).unwrap();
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
fn fixer_cannot_change_a_frozen_test() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let path = "tests/regression.rs";
    let test = "#[test]\nfn regression() { assert_eq!(2 + 2, 4); }\n";
    repo.write(path, test);
    adlc_packs::freeze::freeze(&repo.top, &[path.into()])
        .unwrap()
        .save(&repo.top, &dir)
        .unwrap();
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    verdict(&repo, &run, "confirmed");
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");
    let state = adlc_review::state::load(&dir).unwrap().unwrap();
    assert_eq!(state.phase, adlc_review::state::Phase::Fixing);
    assert!(state.frozen.contains(&path.into()));
    let decision = write_decision(&engine, &repo, path);
    assert_eq!(decision["decision"], "deny", "{decision}");
    assert!(
        decision["reason"].as_str().unwrap().contains("frozen"),
        "{decision}"
    );
    repo.write(path, &format!("{test}\n// Changed after test-first.\n"));
    let error = adlc_review::fix::check_fix(&repo.top, &state.to, &state.may_write, &state.frozen)
        .unwrap_err();
    assert!(error.contains("frozen") && error.contains(path), "{error}");
    commit(&repo);
    let refused = ask(&engine, "done");
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    assert!(
        refused["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("frozen"),
        "{refused}"
    );
}

#[test]
fn fixer_cannot_edit_config_without_a_test_first_freeze() {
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
        assert_eq!(
            write_decision(&engine, &repo, ".adlc/config.json")["decision"],
            "deny"
        );
        repo.write(
            ".adlc/config.json",
            r#"{"review":{"rounds":1},"signing":{"mode":"unsigned"}}"#,
        );
        let error =
            adlc_review::fix::check_fix(&repo.top, &state.to, &state.may_write, &state.frozen)
                .unwrap_err();
        assert!(
            error.contains("frozen") && error.contains(".adlc/config.json"),
            "{error}"
        );
        commit(&repo);
        let refused = ask(&engine, "done");
        assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
        assert!(
            refused["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains("frozen"),
            "{refused}"
        );
    }
}

#[test]
fn review_tool_before_and_packets_follow_phase_permissions_and_fail_closed() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    let verifying = ask(&engine, "done");
    let discovered = adlc_core::git::discover(&repo.top).unwrap();
    let table = StepTable::new(vec![adlc_core::review_step::step()]).unwrap();
    let lookup = adlc_core::lookup::StoreLookup::new(&discovered, &table, "review-fixture", None);
    let response = format!(".adlc/changes/{run}/review-verdicts.json");
    assert_eq!(
        write_decision(&engine, &repo, "src/a.rs")["decision"],
        "deny"
    );
    let response_decision = write_decision(&engine, &repo, &response);
    assert_eq!(
        response_decision["decision"], "allow",
        "{response_decision}"
    );
    assert_eq!(verifying["mayWrite"], json!([response]));
    assert_eq!(
        verifying["mayWrite"],
        json!(lookup.step_of("review-fixture").unwrap().may_write)
    );
    verdict(&repo, &run, "confirmed");
    let fixing = ask(&engine, "done");
    assert_eq!(fixing["mayWrite"], json!(["**"]));
    assert_eq!(
        fixing["mayWrite"],
        json!(lookup.step_of("review-fixture").unwrap().may_write)
    );
    assert_eq!(
        write_decision(&engine, &repo, "src/a.rs")["decision"],
        "allow"
    );
    for path in [
        format!(".adlc/changes/{run}/spec.md"),
        ".adlc/config.json".into(),
    ] {
        assert_eq!(
            write_decision(&engine, &repo, &path)["decision"],
            "deny",
            "{path}"
        );
    }
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    std::fs::write(dir.join("review.json"), "corrupt JSON").unwrap();
    let context = lookup.step_of("review-fixture").unwrap();
    assert!(context.may_write.is_empty());
    assert!(
        ask(&engine, "next")["mayWrite"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    for path in [
        "src/a.rs",
        &response,
        ".adlc/config.json",
        "new-file",
        ".git/adlc-next/other",
    ] {
        assert_eq!(
            write_decision(&engine, &repo, path)["decision"],
            "deny",
            "{path}"
        );
    }
}

#[test]
fn review_write_decisions_accept_windows_separators_but_not_different_roots() {
    use adlc_paths::decide::decide;
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "verifier");
    let discovered = adlc_core::git::discover(&repo.top).unwrap();
    let table = StepTable::new(vec![adlc_core::review_step::step()]).unwrap();
    let lookup = adlc_core::lookup::StoreLookup::new(&discovered, &table, "review-fixture", None);
    let mut context = lookup.step_of("review-fixture").unwrap();
    // Synthetic Windows roots use the same text-only resolver on every host.
    context.root = r"C:\Users\Fixture User\repo".into();
    let response = format!(".adlc/changes/{run}/review-verdicts.json");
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
        for path in [
            "src/a.rs".to_string(),
            format!(".adlc/changes/{run}/spec.md"),
            ".adlc/config.json".into(),
            ".git/adlc-next/state.json".into(),
        ] {
            let reply = decision(&format!("{root}/{}", path.replace('/', "\\")));
            assert_eq!(reply["decision"], "deny", "{reply}");
        }
    }
    // A different spelling of the root is not a separator mismatch: this
    // resolver cannot establish that an 8.3 name denotes the same directory.
    for root in [
        r"C:\Users\FIXTUR~1\repo",
        r"C:\Users\Fixture User\elsewhere",
    ] {
        let reply = decision(&format!("{root}/{}", response.replace('/', "\\")));
        assert_eq!(reply["decision"], "deny", "{reply}");
        assert!(
            reply["reason"]
                .as_str()
                .unwrap()
                .contains("outside the repository"),
            "{reply}"
        );
    }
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
            3
        ]);
    let ctx = CheckCtx {
        eval: None,
        top: &repo.top,
        run: support::RUN,
        state_dir: &repo.dir,
        answers: &[],
        on_done: true,
    };
    repo.write("src/a.rs", "changed\n");
    let Outcome::NotReady { message, .. } =
        adlc_core::review_step::check_with_provider(&ctx, Some(&provider))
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
        state_dir: &repo.dir,
        answers: &[],
        on_done: true,
    };
    let Outcome::NotReady { message, .. } =
        adlc_core::review_step::check_with_provider(&ctx, Some(&provider))
    else {
        panic!("oversized packet must refuse");
    };
    assert!(
        message.contains("512 KiB") && message.contains("Split the change"),
        "{message}"
    );
    assert!(provider.requests.lock().unwrap().is_empty());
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

fn review_signals(repo: &Repo, run: &str, steps: &[&str]) {
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    std::fs::write(dir.join("signals.json"), json!({
        "base":repo.base,
        "signals":[{"id":"behavior-change","from":"request","reason":"Synthetic review signal"}],
        "steps":steps, "notRun":[], "reviewers":["correctness","tests"], "size":"standard"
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
            adlc_core::review_step::step(),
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
fn why_reviewer_without_saved_signals_previews_non_signal_driven_review() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    assert!(
        !repo
            .top
            .join(format!(".git/adlc-next/runs/{run}/signals.json"))
            .exists()
    );
    repo.write("db/migrations/001.sql", "new migration\n");
    let reply =
        engine.handle(&json!({"session":"review-fixture","op":"why","step":"reviewer.contract"}));
    assert_eq!(
        reply,
        json!({"ok":true,"reviewer":"contract","state":"would-run","reasons":[{"by":"path","rule":"**/migrations/**","source":"built-in","path":"db/migrations/001.sql"}]})
    );
    let reply = engine
        .handle(&json!({"session":"review-fixture","op":"why","step":"reviewer.correctness"}));
    assert_eq!(
        reply,
        json!({"ok":true,"reviewer":"correctness","state":"would-run","reasons":[{"by":"listed"}]})
    );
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

/// Hands review to the owner with a dismissed high finding.
fn dismissed_high_wait() -> (Repo, Engine, String) {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    commit(&repo);
    ask(&engine, "done");
    verdict(&repo, &run, "dismissed");
    review_handover(&ask(&engine, "done"));
    (repo, engine, run)
}
fn serve(engine: &Engine, request: Value) -> Value {
    let mut out = Vec::new();
    adlc_core::serve::serve(
        engine,
        std::io::Cursor::new(format!("{request}\n")),
        &mut out,
    )
    .unwrap();
    serde_json::from_slice(&out).unwrap()
}
/// The owner confirms a review decision on the core's confirmation page.
fn owner_decides(repo: &Repo, engine: &Engine, answer: &str, button: &str) -> Value {
    let prompt = serve(
        engine,
        json!({"op":"confirm","session":"review-fixture","kind":"review-handover","params":{"answer":answer},"reason":"Synthetic owner decision"}),
    );
    assert_eq!(prompt["ok"], true, "{prompt}");
    let shown = prompt["confirmPrompt"]["args"]["questions"][0]["question"]
        .as_str()
        .unwrap();
    assert!(shown.contains("Step: review"), "{shown}");
    let git = adlc_core::git::discover(&repo.top).unwrap();
    adlc_core::approve::chat(
        &git,
        &json!({"session":"review-fixture","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":button},"nonces":[prompt["forward"]]}),
    )
}

#[test]
fn owner_accept_after_a_dismissed_high_passes_review_with_needs_attention() {
    if adlc_conformance::test_env::in_git_isolated_child() {
        return;
    }
    let (repo, engine, run) = dismissed_high_wait();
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
    let saved = adlc_core::state::load(&repo.top.join(".git"), &run).unwrap();
    assert!(
        saved.answers.iter().any(|a| a.question == "handover-review"
            && a.text == "accept"
            && a.by == adlc_core::state::AnswerBy::Owner),
        "{:?}",
        saved.answers
    );
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    assert!(
        log.contains(r#""kind":"review-handover""#) && log.contains(r#""answer":"accept""#),
        "{log}"
    );
}

#[test]
fn owner_restart_runs_round_one_again_on_the_current_tree() {
    let (repo, engine, run) = dismissed_high_wait();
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
    let (repo, engine, run) = dismissed_high_wait();
    for text in ["accept", "restart", " Accept "] {
        let refused = answer_review(&engine, text);
        assert_eq!(
            refused["refusal"]["code"], "person-answer-required",
            "{refused}"
        );
        let next = refused["refusal"]["next"].as_str().unwrap();
        assert!(
            next.contains("Call confirm with kind `review-handover`")
                && next.contains("show confirmPage unchanged"),
            "{next}"
        );
    }
    review_handover(&ask(&engine, "next"));
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let state = adlc_review::state::load(&dir).unwrap().unwrap();
    assert!(state.waiting_owner());
    let saved = adlc_core::state::load(&repo.top.join(".git"), &run).unwrap();
    assert!(saved.answers.is_empty(), "{:?}", saved.answers);
}

#[test]
fn keep_waiting_leaves_the_review_wait_open() {
    let (repo, engine, run) = dismissed_high_wait();
    let reply = owner_decides(&repo, &engine, "accept", "Keep waiting");
    assert_eq!(
        reply["refusal"]["code"], "confirmation-cancelled",
        "{reply}"
    );
    review_handover(&ask(&engine, "next"));
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    assert!(
        adlc_review::state::load(&dir)
            .unwrap()
            .unwrap()
            .waiting_owner()
    );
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
fn owner_accept_at_the_rounds_limit_passes_without_another_round() {
    if adlc_conformance::test_env::in_git_isolated_child() {
        return;
    }
    let (repo, engine, run, reply) = review_at_rounds_limit("still bad\n");
    assert_eq!(
        review_handover(&reply)["options"],
        json!(["another round", "stop"])
    );
    let reply = owner_decides(&repo, &engine, "accept", "Yes, accept this outcome");
    assert_eq!(reply["ok"], true, "{reply}");
    let reply = ask(&engine, "done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    assert_eq!(
        review_results(&repo, &run).last(),
        Some(&adlc_evidence::StepResult::NeedsAttention)
    );
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let state = adlc_review::state::load(&dir).unwrap().unwrap();
    assert_eq!((state.round, state.granted_rounds), (1, 0));
    assert!(state.accepted && !state.at_rounds_limit());
}

#[test]
fn fix_at_the_rounds_limit_skips_the_quick_rerun_also_after_another_round() {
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
    // The failing scope would refuse the fix if the core ran it.
    let reply = ask(&engine, "done");
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    assert_eq!(review_handover(&reply)["id"], "handover-review");
    let granted = answer_review(&engine, "another round");
    assert_eq!(granted["ok"], true, "{granted}");
    assert!(rerun_commands(&repo).is_empty(), "no rerun ran");
    let brief = ask(&engine, "next")["dispatch"]["brief"].to_string();
    assert!(
        !brief.contains("test rerun after the last fix failed"),
        "{brief}"
    );
}

/// Each reviewer raises a confirmed medium finding on line 1 and a high finding on line 2.
fn mixed_check(ctx: &CheckCtx) -> Outcome {
    adlc_core::review_step::check_with_provider(
        ctx,
        Some(&support::FixedReply(json!({"findings":[
            {"severity":"medium","path":"src/a.rs","line":1,"text":"Synthetic confirmed bug"},
            {"severity":"high","path":"src/a.rs","line":2,"text":"Synthetic dismissed bug"}
        ]}))),
    )
}

#[test]
fn owner_accept_of_a_mixed_dismissal_names_the_fix_and_sends_the_finding_to_the_fixer() {
    if adlc_conformance::test_env::in_git_isolated_child() {
        return;
    }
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
        &format!(".adlc/changes/{run}/review-verdicts.json"),
        &json!({"verdicts":verdicts}).to_string(),
    );
    commit(&repo);
    let reply = ask(&engine, "done");
    let handover = review_handover(&reply);
    let text = handover["text"].as_str().unwrap();
    assert!(text.contains("not fixed yet"), "{text}");
    assert!(
        text.contains(
            "accept the dismissal, which sends the confirmed findings to the fixer, and review then checks the fix"
        ),
        "{text}"
    );
    assert!(!text.contains("which passes review"), "{text}");

    // The confirmation page names the same effect of accept.
    let prompt = serve(
        &engine,
        json!({"op":"confirm","session":"review-fixture","kind":"review-handover","params":{"answer":"accept"},"reason":"Synthetic owner decision"}),
    );
    assert_eq!(prompt["ok"], true, "{prompt}");
    let shown = prompt["confirmPrompt"]["args"]["questions"][0]["question"]
        .as_str()
        .unwrap();
    assert!(
        shown.contains("Accept: the verifier's dismissal stands. The fixer fixes the confirmed findings that are not fixed yet, and review checks the fix before the run goes on."),
        "{shown}"
    );
    assert!(!shown.contains("passes on the reviewed tree"), "{shown}");

    // After the owner accepts, review dispatches the fixer instead of passing.
    let reply = owner_decides(&repo, &engine, "accept", "Yes, accept this outcome");
    assert_eq!(reply["ok"], true, "{reply}");
    let reply = ask(&engine, "done");
    assert_eq!(reply["dispatch"]["role"], "fixer", "{reply}");
    assert_eq!(
        review_results(&repo, &run).last(),
        Some(&adlc_evidence::StepResult::NeedsAttention)
    );
}
