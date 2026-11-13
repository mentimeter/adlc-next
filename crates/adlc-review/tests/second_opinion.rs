mod support;
use adlc_models::ModelsConfig;
use adlc_review::step::{self, Action, Context, Kind};
use serde_json::{Value, json};
use support::{FixedReply, RUN, Repo, StandIn};

fn advance(repo: &Repo, provider: &dyn adlc_models::Provider) -> Action {
    step::advance_kind(
        &Context {
            top: &repo.top,
            run_dir: &repo.dir,
            run: RUN,
            base: &repo.base,
            reviewers: vec!["correctness".into()],
            may_write: vec!["src/**".into()],
            frozen: vec![],
            signals: vec!["sensitive-code".into()],
            config: &ModelsConfig::builtin(),
            provider: Some(provider),
        },
        Kind::SecondOpinion,
    )
    .unwrap()
}
fn confirm(repo: &Repo, verdict: &str) {
    let state: Value =
        serde_json::from_slice(&std::fs::read(repo.dir.join("second-opinion.json")).unwrap())
            .unwrap();
    let verdicts = state["results"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r["findings"].as_array().unwrap())
        .map(|f| json!({"id":f["id"],"verdict":verdict,"reason":"Checked synthetic behavior"}))
        .collect::<Vec<_>>();
    repo.write(
        &format!(".adlc/changes/{RUN}/second-opinion-verdicts.json"),
        &json!({"verdicts":verdicts}).to_string(),
    );
}

#[test]
fn confirmed_second_opinion_dispatches_fixer_and_rereviews_only_fix_diff() {
    let repo = Repo::default();
    repo.write("src/a.rs", "first change\n");
    repo.write("src/b.rs", "unrelated initial change\n");
    let finding = FixedReply(
        json!({"findings":[{"severity":"high","path":"src/a.rs","line":1,"text":"Synthetic bug"}]}),
    );
    assert_eq!(advance(&repo, &finding), Action::Continue);
    let handoff = step::dispatch_kind(&repo.dir, Kind::SecondOpinion)
        .unwrap()
        .unwrap();
    assert!(handoff.brief.contains("second-opinion-findings.json"));
    assert!(handoff.brief.contains("second-opinion-verdicts.json"));
    assert!(!handoff.brief.contains(" review-verdicts.json"));
    assert_eq!(
        step::may_write_kind(&repo.dir, RUN, Kind::SecondOpinion).unwrap(),
        vec![format!(".adlc/changes/{RUN}/second-opinion-verdicts.json")]
    );
    assert_eq!(
        step::dispatch_kind(&repo.dir, Kind::SecondOpinion)
            .unwrap()
            .unwrap()
            .role,
        "verifier"
    );
    confirm(&repo, "confirmed");
    assert_eq!(advance(&repo, &finding), Action::Continue);
    assert_eq!(
        step::dispatch_kind(&repo.dir, Kind::SecondOpinion)
            .unwrap()
            .unwrap()
            .role,
        "fixer"
    );
    repo.write("src/a.rs", "fixed change\n");
    let clean = StandIn::default();
    assert_eq!(advance(&repo, &clean), Action::Pass);
    let requests = clean.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].system.contains("second-opinion"));
    let packet: Value =
        serde_json::from_str(requests[0].packet.split_once('\n').unwrap().1).unwrap();
    assert_eq!(packet["round"], 2);
    assert_eq!(packet["files"].as_array().unwrap().len(), 1);
    assert_eq!(packet["files"][0]["path"], "src/a.rs");
    assert!(!requests[0].packet.contains("unrelated initial change"));
}

#[test]
fn dismissed_high_and_critical_second_opinion_need_owner() {
    for severity in ["high", "critical"] {
        let repo = Repo::default();
        repo.write("src/a.rs", "change\n");
        let finding = FixedReply(
            json!({"findings":[{"severity":severity,"path":"src/a.rs","line":1,"text":"Synthetic bug"}]}),
        );
        assert_eq!(advance(&repo, &finding), Action::Continue);
        confirm(&repo, "dismissed");
        assert!(matches!(advance(&repo, &finding), Action::Owner(_)));
        let terminal = step::terminal_kind(&repo.dir, Kind::SecondOpinion)
            .unwrap()
            .unwrap();
        assert_eq!(terminal.reviewers[0].needs_person, 1);
    }
}

#[test]
fn round_one_includes_reviews_confirmed_findings_and_fallback_is_reported() {
    let repo = Repo::default();
    repo.write("src/a.rs", "change\n");
    let finding = StandIn {
        finding: true,
        ..Default::default()
    };
    let config = ModelsConfig::builtin();
    let context = Context {
        top: &repo.top,
        run_dir: &repo.dir,
        run: RUN,
        base: &repo.base,
        reviewers: vec!["correctness".into()],
        may_write: vec!["src/**".into()],
        frozen: vec![],
        signals: vec![],
        config: &config,
        provider: Some(&finding),
    };
    assert_eq!(step::advance(&context).unwrap(), Action::Continue);
    support::confirm(&repo, "confirmed");
    assert_eq!(step::advance(&context).unwrap(), Action::Continue);
    let review = adlc_review::state::load(&repo.dir).unwrap().unwrap();
    let review_ref = format!("refs/adlc/review-snapshots/{RUN}");
    let retained = support::git(&repo.top, &["rev-parse", &review_ref]);
    let clean = StandIn::default();
    assert_eq!(advance(&repo, &clean), Action::Pass);
    assert_eq!(
        support::git(&repo.top, &["rev-parse", &review_ref]),
        retained
    );
    let requests = clean.requests.lock().unwrap();
    let packet: Value =
        serde_json::from_str(requests[0].packet.split_once('\n').unwrap().1).unwrap();
    assert_eq!(
        packet["review_findings"],
        serde_json::to_value(&review.confirmed).unwrap()
    );
    let terminal = step::terminal_kind(&repo.dir, Kind::SecondOpinion)
        .unwrap()
        .unwrap();
    assert_eq!(terminal.reviewers.len(), 1);
    assert_eq!(terminal.reviewers[0].id, "second-opinion");
    assert!(
        terminal
            .missing_capabilities
            .contains(&"second-opinion-third-family".into())
    );
}

#[test]
fn single_family_is_not_run_with_saved_reason_and_no_provider_call() {
    let repo = Repo::default();
    repo.write("src/a.rs", "change\n");
    let config = ModelsConfig::from_config_json(Some(r#"{"models":{"strengths":{"cheap":"acme/small","mid":"acme/mid","frontier":"acme/large"}}}"#)).unwrap();
    let provider = StandIn::default();
    let context = Context {
        top: &repo.top,
        run_dir: &repo.dir,
        run: RUN,
        base: &repo.base,
        reviewers: vec!["correctness".into()],
        may_write: vec!["src/**".into()],
        frozen: vec![],
        signals: vec![],
        config: &config,
        provider: Some(&provider),
    };
    assert_eq!(
        step::advance_kind(&context, Kind::SecondOpinion).unwrap(),
        Action::NotRun
    );
    let terminal = step::terminal_kind(&repo.dir, Kind::SecondOpinion)
        .unwrap()
        .unwrap();
    let adlc_evidence::StepResult::NotRun { reason } = terminal.result else {
        panic!("expected not-run")
    };
    assert!(reason.contains("Add another family"), "{reason}");
    assert!(provider.requests.lock().unwrap().is_empty());
    assert!(adlc_review::state::load(&repo.dir).unwrap().is_none());
}
