//! Reviewer answers and verifier verdicts are files in the branch. These tests pin what the
//! core does about that (contract §6, "Review: proof of reviewer answers and verdicts"), and
//! the reviewer choice of a fix round ("Review: choosing reviewers").
use crate::support;
use adlc_models::{ModelReply, ModelRequest, ModelsConfig, Provider, ProviderError, Usage};
use adlc_review::{
    state::Phase,
    step::{self, Action, Context, Kind},
    verify::Verdict,
};
use serde_json::json;
use support::{RUN, Repo, StandIn};

fn context<'a>(
    repo: &'a Repo,
    config: &'a ModelsConfig,
    provider: Option<&'a dyn Provider>,
) -> Context<'a> {
    Context {
        top: &repo.top,
        run_dir: &repo.dir,
        run: RUN,
        base: &repo.base,
        reviewers: vec!["correctness".into(), "tests".into()],
        may_write: vec!["**".into()],
        frozen: vec![],
        signals: vec!["behavior-change".into()],
        config,
        provider,
    }
}

/// Advance on a harness that reports the holder's subagent calls.
fn advance_with_proof(ctx: &Context) -> adlc_review::Result<Action> {
    step::advance_with_dispatch_proof(ctx, Kind::Review, None, false, &|_, _| Ok(()), true)
}

fn answer(repo: &Repo, round: u32, id: &str, value: serde_json::Value) {
    repo.write(
        &format!(".adlc/changes/{RUN}/review-r{round}-{id}.json"),
        &value.to_string(),
    );
}

fn medium() -> serde_json::Value {
    json!({"findings":[{"severity":"medium","path":"src/a.rs","line":1,"text":"Synthetic bug"}]})
}

/// The `correctness` reviewer raises one medium finding. The check of a dismissal answers `upheld`.
struct Medium {
    upheld: bool,
}
impl Provider for Medium {
    fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
        let answer = support::dismissal_checks(request, self.upheld).unwrap_or_else(|| {
            if request.packet.contains("first change")
                && request.system.contains("reviewer.correctness")
            {
                medium()
            } else {
                json!({"findings":[]})
            }
        });
        Ok(ModelReply {
            answer,
            usage: Usage {
                tokens_in: 1,
                tokens_out: 1,
                cost_usd: Some(0.0),
            },
            model: request.model.as_str().into(),
            id: None,
        })
    }
}

#[test]
fn a_harness_route_statement_lacks_model_proof_and_a_provider_statement_does_not() {
    let config = ModelsConfig::builtin();
    let repo = Repo::default();
    repo.write("src/a.rs", "first change\n");
    let ctx = context(&repo, &config, None);
    assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
    // Empty answers pass the step. The statement says that the core could not prove them.
    answer(&repo, 1, "correctness", json!({"findings":[]}));
    assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
    answer(&repo, 1, "tests", json!({"findings":[]}));
    assert_eq!(step::advance(&ctx).unwrap(), Action::Pass);
    let terminal = step::terminal(&repo.dir).unwrap().unwrap();
    assert!(
        terminal
            .missing_capabilities
            .contains(&"reviewer-model-proof".to_string()),
        "{:?}",
        terminal.missing_capabilities
    );

    let repo = Repo::default();
    repo.write("src/a.rs", "first change\n");
    let provider = StandIn::default();
    assert_eq!(
        step::advance(&context(&repo, &config, Some(&provider))).unwrap(),
        Action::Pass
    );
    let terminal = step::terminal(&repo.dir).unwrap().unwrap();
    assert!(
        !terminal
            .missing_capabilities
            .contains(&"reviewer-model-proof".to_string()),
        "{:?}",
        terminal.missing_capabilities
    );
}

#[test]
fn an_answer_or_a_verdict_without_a_subagent_call_is_refused_where_the_harness_reports_calls() {
    let config = ModelsConfig::builtin();
    let repo = Repo::default();
    repo.write("src/a.rs", "first change\n");
    let ctx = context(&repo, &config, None);
    assert_eq!(advance_with_proof(&ctx).unwrap(), Action::Continue);
    assert_eq!(
        step::dispatch(&repo.dir).unwrap().unwrap().role,
        "reviewer.correctness"
    );

    // The main agent writes the answer itself: no subagent call was seen.
    answer(&repo, 1, "correctness", medium());
    let error = advance_with_proof(&ctx).unwrap_err();
    assert!(
        error.contains("the core saw no subagent call for reviewer.correctness")
            && error.ends_with("commit it, then call done."),
        "{error}"
    );
    // A call for another role does not count.
    step::record_dispatch_issued(&repo.dir, Kind::Review, "reviewer.tests").unwrap();
    step::record_dispatch_issued(&repo.dir, Kind::Review, "verifier").unwrap();
    assert!(advance_with_proof(&ctx).is_err());
    // A record that the core did not write this way never counts as present.
    let record = repo.dir.join("review-issued-r1-reviewer.correctness.json");
    for bytes in ["", "false", "not json", "{}"] {
        std::fs::write(&record, bytes).unwrap();
        assert!(advance_with_proof(&ctx).is_err(), "{bytes:?}");
    }
    std::fs::remove_file(&record).unwrap();
    step::record_dispatch_issued(&repo.dir, Kind::Review, "reviewer.correctness").unwrap();
    assert_eq!(advance_with_proof(&ctx).unwrap(), Action::Continue);

    // The next reviewer needs its own call.
    answer(&repo, 1, "tests", json!({"findings":[]}));
    assert!(advance_with_proof(&ctx).is_err());
    step::record_dispatch_issued(&repo.dir, Kind::Review, "reviewer.tests").unwrap();
    assert_eq!(advance_with_proof(&ctx).unwrap(), Action::Continue);
    assert_eq!(step::dispatch(&repo.dir).unwrap().unwrap().role, "verifier");

    // The same holds for the verdict file.
    support::confirm(&repo, "confirmed");
    let error = advance_with_proof(&ctx).unwrap_err();
    assert!(
        error.contains("the core saw no subagent call for the verifier"),
        "{error}"
    );
    step::record_dispatch_issued(&repo.dir, Kind::Review, "verifier").unwrap();
    assert_eq!(advance_with_proof(&ctx).unwrap(), Action::Continue);
    assert_eq!(step::dispatch(&repo.dir).unwrap().unwrap().role, "fixer");

    // A harness that does not report subagent calls is not refused.
    let repo = Repo::default();
    repo.write("src/a.rs", "first change\n");
    let ctx = context(&repo, &config, None);
    assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
    answer(&repo, 1, "correctness", json!({"findings":[]}));
    assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
}

#[test]
fn a_medium_dismissal_without_a_provider_goes_to_the_owner() {
    let config = ModelsConfig::builtin();
    let repo = Repo::default();
    repo.write("src/a.rs", "first change\n");
    let ctx = context(&repo, &config, None);
    assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
    answer(&repo, 1, "correctness", medium());
    assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
    answer(&repo, 1, "tests", json!({"findings":[]}));
    assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
    support::confirm(&repo, "dismissed");
    let Action::Owner(reason) = step::advance(&ctx).unwrap() else {
        panic!("a dismissal that no provider checked needs the owner");
    };
    assert!(
        reason.contains("no provider checked the dismissal"),
        "{reason}"
    );
    let terminal = step::terminal(&repo.dir).unwrap().unwrap();
    assert_eq!(terminal.result, adlc_evidence::StepResult::NeedsAttention);
    let correctness = terminal
        .reviewers
        .iter()
        .find(|r| r.id == "correctness")
        .unwrap();
    assert_eq!((correctness.dismissed, correctness.needs_person), (1, 1));
}

#[test]
fn with_a_provider_a_medium_dismissal_stands_only_when_the_provider_upholds_it() {
    let config = ModelsConfig::builtin();
    for upheld in [true, false] {
        let repo = Repo::default();
        repo.write("src/a.rs", "first change\n");
        let provider = Medium { upheld };
        let ctx = context(&repo, &config, Some(&provider));
        assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
        assert_eq!(step::dispatch(&repo.dir).unwrap().unwrap().role, "verifier");
        support::confirm(&repo, "dismissed");
        let action = step::advance(&ctx).unwrap();
        let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
        let decision = &state.verdicts[0];
        let check = decision.provider_check.as_ref().expect("a provider check");
        assert_eq!(check.upheld, upheld);
        assert!(check.model.contains('/'), "{}", check.model);
        if upheld {
            assert_eq!(action, Action::Pass);
            assert_eq!(decision.verdict, Verdict::Dismissed);
            assert!(state.confirmed.is_empty());
            let terminal = step::terminal(&repo.dir).unwrap().unwrap();
            assert!(terminal.reviewers.iter().all(|r| r.needs_person == 0));
        } else {
            // The dismissal does not stand: the finding goes to the fixer.
            assert_eq!(action, Action::Continue);
            assert_eq!(state.phase, Phase::Fixing);
            assert_eq!(decision.verdict, Verdict::Confirmed);
            assert_eq!(state.confirmed.len(), 1);
            assert_eq!(step::dispatch(&repo.dir).unwrap().unwrap().role, "fixer");
        }
    }
}

#[test]
fn a_provider_that_cannot_check_a_dismissal_refuses_with_a_retry() {
    struct NoCheck;
    impl Provider for NoCheck {
        fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
            Medium { upheld: true }.send(request).map(|mut reply| {
                if request.system.contains("reviewer.dismissal") {
                    reply.answer = json!({"checks":[]});
                }
                reply
            })
        }
    }
    let config = ModelsConfig::builtin();
    let repo = Repo::default();
    repo.write("src/a.rs", "first change\n");
    let ctx = context(&repo, &config, Some(&NoCheck));
    assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
    support::confirm(&repo, "dismissed");
    let error = step::advance(&ctx).unwrap_err();
    assert!(error.ends_with("Call done to retry the check."), "{error}");
    // Nothing was decided: the step still waits on the same verdicts.
    let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
    assert_eq!(state.phase, Phase::Verifying);
    assert!(state.verdicts.is_empty());
}

#[test]
fn a_fix_round_adds_the_reviewers_that_the_diff_of_the_fix_chooses() {
    let config = ModelsConfig::builtin();
    let repo = Repo::default();
    repo.write("src/a.rs", "first change\n");
    let mut ctx = context(&repo, &config, None);
    // Round 1 has only the `tests` reviewer, and it raises the confirmed finding.
    ctx.reviewers = vec!["tests".into()];
    assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
    answer(&repo, 1, "tests", medium());
    assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
    support::confirm(&repo, "confirmed");
    assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
    // The fix changes code and adds a view. No reviewer of round 1 fits these files alone.
    repo.write("src/a.rs", "fixed change\n");
    repo.write("src/view.tsx", "<button />\n");
    assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
    let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
    assert_eq!(state.round, 2);
    assert_eq!(state.reviewers, ["accessibility", "correctness", "tests"]);

    // A fix that changes only run data adds no reviewer.
    let docs = adlc_review::choose::for_fix(
        &repo.top,
        &repo.base,
        &state.to,
        &state.to,
        state.snapshot_commit.as_deref().unwrap(),
    )
    .unwrap();
    assert!(docs.is_empty(), "{docs:?}");
}

/// Write one verdict for each finding of the round: `confirmed` for the finding on `line`
/// `confirmed_line`, `dismissed` for every other finding.
fn judge(repo: &Repo, confirmed_line: u64) {
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(repo.dir.join("review.json")).unwrap()).unwrap();
    let verdicts = state["results"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r["findings"].as_array().unwrap())
        .map(|f| {
            let verdict = if f["line"] == confirmed_line {
                "confirmed"
            } else {
                "dismissed"
            };
            json!({"id":f["id"],"verdict":verdict,"reason":"Checked the synthetic behavior.","checked":{"paths":[f["path"]],"commands":[]}})
        })
        .collect::<Vec<_>>();
    repo.write(
        &format!(".adlc/changes/{RUN}/review-verdicts.json"),
        &json!({"verdicts":verdicts}).to_string(),
    );
}

/// One keyless round where `correctness` raises a finding on line 1 and one on line 2. The
/// verifier confirms the finding on line 1 and dismisses the other. Returns the owner reason.
fn mixed_round(repo: &Repo, ctx: &Context, dismissed: &str) -> String {
    repo.write("src/a.rs", "first change\nsecond change\n");
    assert_eq!(step::advance(ctx).unwrap(), Action::Continue);
    answer(
        repo,
        1,
        "correctness",
        json!({"findings":[
            {"severity":"medium","path":"src/a.rs","line":1,"text":"Synthetic confirmed bug"},
            {"severity":dismissed,"path":"src/a.rs","line":2,"text":"Synthetic dismissed bug"}
        ]}),
    );
    assert_eq!(step::advance(ctx).unwrap(), Action::Continue);
    answer(repo, 1, "tests", json!({"findings":[]}));
    assert_eq!(step::advance(ctx).unwrap(), Action::Continue);
    assert_eq!(step::dispatch(&repo.dir).unwrap().unwrap().role, "verifier");
    judge(repo, 1);
    let Action::Owner(reason) = step::advance(ctx).unwrap() else {
        panic!("a dismissal that needs a person hands over to the owner");
    };
    reason
}

#[test]
fn an_owner_accept_of_a_dismissal_sends_the_confirmed_findings_to_the_fixer() {
    let config = ModelsConfig::builtin();
    for (dismissed, why) in [
        ("medium", "no provider checked the dismissal"),
        ("high", "dismissed a high or critical finding"),
    ] {
        let repo = Repo::default();
        let ctx = context(&repo, &config, None);
        let reason = mixed_round(&repo, &ctx, dismissed);
        let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
        assert_eq!(state.phase, Phase::Owner);
        assert_eq!(state.confirmed.len(), 1);
        let confirmed = &state.confirmed[0];
        assert_eq!(confirmed.line, 1);
        // The reason names the dismissal and each confirmed finding that is not fixed yet.
        assert!(reason.contains(why), "{reason}");
        assert!(
            reason.contains("confirmed findings that are not fixed yet")
                && reason.contains(&format!("{} (medium, src/a.rs:1)", confirmed.id))
                && reason.contains("If the owner accepts, the fixer fixes them next"),
            "{reason}"
        );
        // It names the finding by its place, not by the reviewer's text.
        assert!(!reason.contains("Synthetic confirmed bug"), "{reason}");
        let terminal = step::terminal(&repo.dir).unwrap().unwrap();
        assert_eq!(terminal.result, adlc_evidence::StepResult::NeedsAttention);

        // The owner accepts: the step does not pass; the confirmed finding goes to the fixer.
        step::decide_kind(&repo.dir, Kind::Review, step::OwnerDecision::Accept).unwrap();
        assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
        let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
        assert_eq!(state.phase, Phase::Fixing);
        assert!(!state.accepted && state.owner_reason.is_none());
        let fixer = step::dispatch(&repo.dir).unwrap().unwrap();
        assert_eq!(fixer.role, "fixer");
        let findings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(repo.dir.join("review-findings.json")).unwrap())
                .unwrap();
        let findings = findings.as_array().unwrap();
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0]["id"], confirmed.id.as_str());

        // The fix gets its own review round.
        repo.write("src/a.rs", "fixed change\nsecond change\n");
        assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
        let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
        assert_eq!(state.round, 2);
        assert_eq!(state.phase, Phase::Answering);
    }
}

#[test]
fn an_owner_restart_of_a_mixed_dismissal_starts_review_again() {
    let config = ModelsConfig::builtin();
    let repo = Repo::default();
    let ctx = context(&repo, &config, None);
    mixed_round(&repo, &ctx, "medium");
    step::decide_kind(&repo.dir, Kind::Review, step::OwnerDecision::Restart).unwrap();
    assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
    let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
    assert_eq!((state.round, state.phase), (1, Phase::Answering));
    assert!(!state.fix_after_accept && state.confirmed.is_empty());
}

#[test]
fn a_change_after_the_handover_refuses_the_accepted_fix() {
    let config = ModelsConfig::builtin();
    let repo = Repo::default();
    let ctx = context(&repo, &config, None);
    mixed_round(&repo, &ctx, "medium");
    step::decide_kind(&repo.dir, Kind::Review, step::OwnerDecision::Accept).unwrap();
    repo.write("src/a.rs", "moved after the handover\n");
    let error = step::advance(&ctx).unwrap_err();
    assert!(
        error.contains("Restore the reviewed tree, then call done"),
        "{error}"
    );
    let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
    assert_eq!(state.phase, Phase::Owner);
    assert!(state.accepted && state.fix_after_accept);
    // Restoring the reviewed tree lets the accepted fix go on.
    repo.write("src/a.rs", "first change\nsecond change\n");
    assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
    assert_eq!(step::dispatch(&repo.dir).unwrap().unwrap().role, "fixer");
}

#[test]
fn a_dismissal_without_confirmed_findings_still_passes_on_accept() {
    let config = ModelsConfig::builtin();
    let repo = Repo::default();
    repo.write("src/a.rs", "first change\n");
    let ctx = context(&repo, &config, None);
    assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
    answer(&repo, 1, "correctness", medium());
    assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
    answer(&repo, 1, "tests", json!({"findings":[]}));
    assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
    support::confirm(&repo, "dismissed");
    let Action::Owner(reason) = step::advance(&ctx).unwrap() else {
        panic!("a dismissal that no provider checked needs the owner");
    };
    assert!(!reason.contains("not fixed yet"), "{reason}");
    step::decide_kind(&repo.dir, Kind::Review, step::OwnerDecision::Accept).unwrap();
    assert_eq!(step::advance(&ctx).unwrap(), Action::Pass);
    let terminal = step::terminal(&repo.dir).unwrap().unwrap();
    assert_eq!(terminal.result, adlc_evidence::StepResult::NeedsAttention);
}
