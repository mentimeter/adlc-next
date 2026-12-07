use crate::support;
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
        .map(|f| json!({"id":f["id"],"verdict":verdict,"reason":"Checked synthetic behavior","checked":{"paths":[f["path"]],"commands":[{"command":"cargo test","exit":0}]}}))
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
    let fixer = step::dispatch_kind(&repo.dir, Kind::SecondOpinion)
        .unwrap()
        .unwrap();
    assert!(fixer.brief.contains(&format!(
        "Read findings from `{}`.",
        repo.dir.join("second-opinion-findings.json").display()
    )));
    assert!(!fixer.brief.contains("second-opinion-verdicts.json"));
    assert!(!fixer.brief.contains("Write verifier output"));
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
    let saved: Value =
        serde_json::from_slice(&std::fs::read(repo.dir.join("second-opinion.json")).unwrap())
            .unwrap();
    let note = saved["resolution_note"].as_str().unwrap();
    assert!(note.contains("reviewers' family"), "{note}");
    assert_eq!(terminal.notice.as_deref(), Some(note));
    let mut old = saved;
    old.as_object_mut().unwrap().remove("resolution_note");
    assert!(serde_json::from_value::<adlc_review::state::State>(old).is_ok());
}

#[test]
fn second_opinion_names_the_step_after_pass_and_during_review() {
    let repo = Repo::default();
    repo.write("src/a.rs", "change\n");
    let provider = StandIn::default();
    assert_eq!(advance(&repo, &provider), Action::Pass);
    repo.write("src/a.rs", "later change\n");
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
        provider: Some(&provider),
    };
    let error = step::advance_kind(&context, Kind::SecondOpinion).unwrap_err();
    assert!(error.contains("after second-opinion passed"), "{error}");
    assert!(error.contains("`confirm` action, kind `stop`"), "{error}");
    let mut state = adlc_review::state::load_kind(&repo.dir, Kind::SecondOpinion)
        .unwrap()
        .unwrap();
    state.phase = adlc_review::state::Phase::Reviewing;
    adlc_review::state::save_kind(&repo.dir, &state, Kind::SecondOpinion).unwrap();
    let error = step::advance_kind(&context, Kind::SecondOpinion).unwrap_err();
    assert!(error.contains("during second-opinion"), "{error}");
    assert!(error.contains("`confirm` action, kind `stop`"), "{error}");
}

#[test]
fn second_opinion_round_limit_owner_message_includes_the_saved_note() {
    let repo = Repo::default();
    repo.write("src/a.rs", "change\n");
    let finding = FixedReply(
        json!({"findings":[{"severity":"high","path":"src/a.rs","line":1,"text":"Synthetic bug"}]}),
    );
    assert_eq!(advance(&repo, &finding), Action::Continue);
    confirm(&repo, "confirmed");
    assert_eq!(advance(&repo, &finding), Action::Continue);
    let mut state = adlc_review::state::load_kind(&repo.dir, Kind::SecondOpinion)
        .unwrap()
        .unwrap();
    state.limit = state.round;
    adlc_review::state::save_kind(&repo.dir, &state, Kind::SecondOpinion).unwrap();
    repo.write("src/a.rs", "fixed change\n");
    let Action::Owner(message) = advance(&repo, &finding) else {
        panic!("expected owner")
    };
    assert!(message.starts_with("Second-opinion reached"), "{message}");
    assert!(message.contains("reviewers' family"), "{message}");
    assert_eq!(advance(&repo, &finding), Action::Owner(message.clone()));
    let terminal = step::terminal_kind(&repo.dir, Kind::SecondOpinion)
        .unwrap()
        .unwrap();
    assert_eq!(terminal.notice.as_deref(), Some(message.as_str()));
}

#[test]
fn second_opinion_owner_grant_rereviews_the_last_fix_once() {
    let repo = Repo::default();
    repo.write("src/a.rs", "change\n");
    repo.write("src/b.rs", "unrelated change\n");
    let finding = FixedReply(
        json!({"findings":[{"severity":"high","path":"src/a.rs","line":1,"text":"Synthetic bug"}]}),
    );
    assert_eq!(advance(&repo, &finding), Action::Continue);
    confirm(&repo, "confirmed");
    assert_eq!(advance(&repo, &finding), Action::Continue);
    let mut state = adlc_review::state::load_kind(&repo.dir, Kind::SecondOpinion)
        .unwrap()
        .unwrap();
    state.limit = state.round;
    adlc_review::state::save_kind(&repo.dir, &state, Kind::SecondOpinion).unwrap();
    repo.write("src/a.rs", "fixed change\n");
    assert!(matches!(advance(&repo, &finding), Action::Owner(_)));
    assert!(
        adlc_review::state::load_kind(&repo.dir, Kind::SecondOpinion)
            .unwrap()
            .unwrap()
            .at_rounds_limit()
    );
    // The review state is separate: a grant for one step never moves the other.
    assert!(!step::grant_round_kind(&repo.dir, Kind::Review, 1).unwrap());
    assert!(step::grant_round_kind(&repo.dir, Kind::SecondOpinion, 1).unwrap());
    assert!(!step::grant_round_kind(&repo.dir, Kind::SecondOpinion, 1).unwrap());
    let clean = StandIn::default();
    assert_eq!(advance(&repo, &clean), Action::Pass);
    let requests = clean.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let packet: Value =
        serde_json::from_str(requests[0].packet.split_once('\n').unwrap().1).unwrap();
    assert_eq!(packet["round"], 2);
    assert_eq!(packet["files"].as_array().unwrap().len(), 1, "{packet}");
    assert_eq!(packet["files"][0]["path"], "src/a.rs");
    let terminal = step::terminal_kind(&repo.dir, Kind::SecondOpinion)
        .unwrap()
        .unwrap();
    assert_eq!(terminal.result, adlc_evidence::StepResult::Pass);
}

#[test]
fn second_opinion_names_the_step_when_the_provider_changes_the_tree() {
    struct MovingProvider<'a>(&'a Repo);
    impl adlc_models::Provider for MovingProvider<'_> {
        fn send(
            &self,
            request: &adlc_models::ModelRequest,
        ) -> Result<adlc_models::ModelReply, adlc_models::ProviderError> {
            self.0.write("src/a.rs", "moved while running\n");
            adlc_models::Provider::send(&StandIn::default(), request)
        }
    }
    let repo = Repo::default();
    repo.write("src/a.rs", "change\n");
    let Action::Owner(message) = advance(&repo, &MovingProvider(&repo)) else {
        panic!("expected owner")
    };
    assert!(message.contains("while second-opinion ran"), "{message}");
    assert!(message.contains("reviewers' family"), "{message}");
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

#[test]
fn second_opinion_on_a_third_virtual_alias_records_assumed_family() {
    let repo = Repo::default();
    repo.write("src/a.rs", "change\n");
    let config = ModelsConfig::from_config_json(Some(r#"{"models":{"strengths":{"cheap":"virt/cheap","mid":"virt/mid","frontier":"virt/frontier"},"virtualFamilies":["virt"]}}"#)).unwrap();
    let provider = StandIn::default();
    let context = Context {
        top: &repo.top,
        run_dir: &repo.dir,
        run: RUN,
        base: &repo.base,
        reviewers: vec!["correctness".into()],
        may_write: vec!["src/**".into()],
        frozen: vec![],
        signals: vec!["sensitive-code".into()],
        config: &config,
        provider: Some(&provider),
    };
    assert_eq!(step::advance(&context).unwrap(), Action::Pass);
    let review = step::terminal(&repo.dir).unwrap().unwrap();
    assert_eq!(review.missing_capabilities, ["reviewer-family-proof"]);
    assert_eq!(
        step::advance_kind(&context, Kind::SecondOpinion).unwrap(),
        Action::Pass
    );
    let saved: Value =
        serde_json::from_slice(&std::fs::read(repo.dir.join("second-opinion.json")).unwrap())
            .unwrap();
    assert_eq!(saved["results"][0]["model"], "virt/cheap");
    assert_eq!(saved["results"][0]["same_family"], false);
    assert_eq!(saved["results"][0]["assumed_family"], true);
    let terminal = step::terminal_kind(&repo.dir, Kind::SecondOpinion)
        .unwrap()
        .unwrap();
    assert_eq!(
        terminal.missing_capabilities,
        ["second-opinion-family-proof"]
    );
}
