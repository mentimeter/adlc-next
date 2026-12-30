use crate::support;
use adlc_models::ModelsConfig;
use adlc_review::step::{self, Action, Context, Kind};
use serde_json::{Value, json};
use support::{FixedReply, RUN, Repo, StandIn};

fn advance(repo: &Repo, provider: &dyn adlc_models::Provider) -> Action {
    let production = |p: &str| support::production(p);
    step::advance_kind(
        &Context {
            top: &repo.top,
            run_dir: &repo.dir,
            run: RUN,
            folder: RUN,
            base: &repo.base,
            reviewers: vec!["correctness".into()],
            may_write: vec!["src/**".into()],
            frozen: vec![],
            changed_checks: vec![],
            plan_warnings: vec![],
            deferred_checks: vec![],
            fix_size: None,
            eval: false,
            signals: vec!["sensitive-code".into()],
            config: &ModelsConfig::builtin(),
            provider: Some(provider),
            autofix: Default::default(),
            covered: None,
            production: Some(&production),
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
        .map(|f| {
            let mut entry = json!({"id":f["id"],"verdict":verdict,"reason":"Checked synthetic behavior","checked":{"paths":[f["path"]],"commands":[{"command":"cargo test","exit":0}]}});
            if f.get("tag").is_some_and(|tag| !tag.is_null()) {
                entry["tagVerdict"] = json!({"verdict":"confirmed","reason":"Confirmed the synthetic tag."});
            }
            entry
        })
        .collect::<Vec<_>>();
    repo.write(
        &format!(".adlc/changes/{RUN}/second-opinion-verdicts.json"),
        &json!({"verdicts":verdicts}).to_string(),
    );
}

#[test]
fn confirmed_second_opinion_fixes_once_and_a_reviewer_reads_the_fix() {
    for (path, tag, recorded) in [
        ("src/a.rs", None, None),
        ("src/a.rs", Some("sensitive"), Some("sensitive")),
        ("src/a.rs", Some("hard-to-undo"), Some("hard-to-undo")),
        ("src/a.rs", Some("contract"), None),
        ("src/tests/a.rs", Some("sensitive"), None),
        ("src/Button.stories.tsx", Some("hard-to-undo"), None),
    ] {
        let repo = Repo::default();
        repo.write(path, "first change\n");
        repo.write("src/b.rs", "unrelated initial change\n");
        let mut claim = json!({"severity":"high","path":path,"line":1,"text":"Synthetic bug"});
        if let Some(tag) = tag {
            claim["tag"] = json!(tag);
        }
        let finding = FixedReply(json!({"findings":[claim]}));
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
        assert!(
            fixer
                .brief
                .contains("second-opinion-fixes.json` only when you leave a finding")
        );
        assert!(
            fixer
                .brief
                .contains("When you fixed every finding, write no reply file.")
        );
        assert!(!fixer.brief.contains("review-fixes.json"));
        assert_eq!(
            step::dispatch_kind(&repo.dir, Kind::SecondOpinion)
                .unwrap()
                .unwrap()
                .role,
            "fixer"
        );
        repo.write(path, "fixed change\n");
        // A non-minimal fix passes after reviewer.fix reads only the fix diff, with no owner
        // question.
        let clean = StandIn::default();
        assert_eq!(advance(&repo, &clean), Action::Pass);
        assert_eq!(clean.requests.lock().unwrap().len(), 1);
        assert!(
            clean.requests.lock().unwrap()[0]
                .system
                .contains("reviewer.fix")
        );
        let state = adlc_review::state::load_kind(&repo.dir, Kind::SecondOpinion)
            .unwrap()
            .unwrap();
        assert_eq!(state.round, 1);
        // The review state is separate: the second opinion never writes it.
        assert!(adlc_review::state::load(&repo.dir).unwrap().is_none());
        let terminal = step::terminal_kind(&repo.dir, Kind::SecondOpinion)
            .unwrap()
            .unwrap();
        assert_eq!(terminal.result, adlc_evidence::StepResult::Pass);
        let evidence = terminal.evidence.iter().find(|e| e.name == "review-tags");
        match recorded {
            Some(tag) => {
                let reference = evidence.expect("the confirmed tag is recorded");
                let bytes = adlc_evidence::read_evidence(&repo.top, RUN, reference)
                    .unwrap()
                    .unwrap();
                let record: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(
                    record,
                    json!({"schema":"adlc.review-tags/1","findings":[{"id":"R1-second-opinion-1","tag":tag,"reason":"Synthetic bug"}]})
                );
            }
            None => assert!(evidence.is_none(), "{path}: {tag:?}"),
        }
        assert!(
            !terminal
                .missing_capabilities
                .iter()
                .any(|value| value == step::FIX_REVIEW)
        );
        assert!(terminal.reviewers.iter().any(|r| r.id == "fix"));
    }
}

#[test]
fn dismissed_high_and_critical_second_opinion_pass_as_disputed_s_ids() {
    for severity in ["high", "critical"] {
        let repo = Repo::default();
        repo.write("src/a.rs", "change\n");
        let finding = FixedReply(
            json!({"findings":[{"severity":severity,"path":"src/a.rs","line":1,"text":"Synthetic bug"}]}),
        );
        assert_eq!(advance(&repo, &finding), Action::Continue);
        confirm(&repo, "dismissed");
        assert_eq!(advance(&repo, &finding), Action::Pass, "{severity}");
        let terminal = step::terminal_kind(&repo.dir, Kind::SecondOpinion)
            .unwrap()
            .unwrap();
        assert_eq!(terminal.reviewers[0].needs_person, 0);
        let unfixed = adlc_review::state::unfixed(&repo.dir);
        assert_eq!(unfixed.len(), 1, "{severity}");
        assert_eq!(unfixed[0].0, "second-opinion");
        assert_eq!(unfixed[0].1.id, "S1");
        assert_eq!(unfixed[0].1.group, adlc_review::state::Group::Disputed);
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
    // This case exercises the two-family fallback, independent of the built-in defaults.
    let config = ModelsConfig::from_config_json(Some(
        r#"{"models":{"strengths":{"cheap":"acme/cheap","mid":["acme/builder","globex/reviewer"],"frontier":"globex/frontier"}}}"#,
    ))
    .unwrap();
    let context = Context {
        top: &repo.top,
        run_dir: &repo.dir,
        run: RUN,
        folder: RUN,
        base: &repo.base,
        reviewers: vec!["correctness".into()],
        may_write: vec!["src/**".into()],
        frozen: vec![],
        changed_checks: vec![],
        plan_warnings: vec![],
        deferred_checks: vec![],
        fix_size: None,
        eval: false,
        signals: vec![],
        config: &config,
        provider: Some(&finding),
        autofix: Default::default(),
        covered: None,
        production: None,
    };
    assert_eq!(step::advance(&context).unwrap(), Action::Continue);
    support::confirm(&repo, "confirmed");
    assert_eq!(step::advance(&context).unwrap(), Action::Continue);
    let review = adlc_review::state::load(&repo.dir).unwrap().unwrap();
    let review_ref = format!("refs/adlc/review-snapshots/{RUN}");
    let retained = support::git(&repo.top, &["rev-parse", &review_ref]);
    let clean = StandIn::default();
    assert_eq!(
        step::advance_kind(
            &Context {
                provider: Some(&clean),
                signals: vec!["sensitive-code".into()],
                ..context
            },
            Kind::SecondOpinion,
        )
        .unwrap(),
        Action::Pass
    );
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
        folder: RUN,
        base: &repo.base,
        reviewers: vec!["correctness".into()],
        may_write: vec!["src/**".into()],
        frozen: vec![],
        changed_checks: vec![],
        plan_warnings: vec![],
        deferred_checks: vec![],
        fix_size: None,
        eval: false,
        signals: vec![],
        config: &config,
        provider: Some(&provider),
        autofix: Default::default(),
        covered: None,
        production: None,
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
fn single_family_is_not_run_with_saved_reason_and_no_provider_call() {
    let repo = Repo::default();
    repo.write("src/a.rs", "change\n");
    let config = ModelsConfig::from_config_json(Some(r#"{"models":{"strengths":{"cheap":"acme/small","mid":"acme/mid","frontier":"acme/large"}}}"#)).unwrap();
    let provider = StandIn::default();
    let context = Context {
        top: &repo.top,
        run_dir: &repo.dir,
        run: RUN,
        folder: RUN,
        base: &repo.base,
        reviewers: vec!["correctness".into()],
        may_write: vec!["src/**".into()],
        frozen: vec![],
        changed_checks: vec![],
        plan_warnings: vec![],
        deferred_checks: vec![],
        fix_size: None,
        eval: false,
        signals: vec![],
        config: &config,
        provider: Some(&provider),
        autofix: Default::default(),
        covered: None,
        production: None,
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
        folder: RUN,
        base: &repo.base,
        reviewers: vec!["correctness".into()],
        may_write: vec!["src/**".into()],
        frozen: vec![],
        changed_checks: vec![],
        plan_warnings: vec![],
        deferred_checks: vec![],
        fix_size: None,
        eval: false,
        signals: vec!["sensitive-code".into()],
        config: &config,
        provider: Some(&provider),
        autofix: Default::default(),
        covered: None,
        production: None,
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

#[test]
fn without_a_provider_second_opinion_is_a_harness_reviewer_from_a_third_family() {
    let config = ModelsConfig::builtin();
    let builder = adlc_models::resolve(&config, &adlc_models::Role::Builder);
    let reviewer = adlc_models::resolve_reviewer(
        &config,
        &adlc_models::Role::Reviewer("correctness".into()),
        &builder,
    );
    let third = adlc_models::resolve_second_opinion(
        &config,
        &builder,
        std::slice::from_ref(&reviewer.family),
    )
    .unwrap();
    // The mapped model that the harness reported, and the mark that the statement gets.
    for (recorded, mark) in [
        (Some(third.model.as_str()), None),
        (
            Some(reviewer.model.as_str()),
            Some("second-opinion-third-family"),
        ),
        (None, Some("second-opinion-third-family")),
    ] {
        let repo = Repo::default();
        repo.write("src/a.rs", "change\n");
        let ctx = Context {
            top: &repo.top,
            run_dir: &repo.dir,
            run: RUN,
            folder: RUN,
            base: &repo.base,
            reviewers: vec!["correctness".into()],
            may_write: vec!["src/**".into()],
            frozen: vec![],
            changed_checks: vec![],
            plan_warnings: vec![],
            deferred_checks: vec![],
            fix_size: None,
            eval: false,
            signals: vec!["sensitive-code".into()],
            config: &config,
            provider: None,
            autofix: Default::default(),
            covered: None,
            production: None,
        };
        assert_eq!(
            step::advance_kind(&ctx, Kind::SecondOpinion).unwrap(),
            Action::Continue
        );
        let handoffs = step::reviewer_dispatches_kind(&repo.dir, Kind::SecondOpinion).unwrap();
        assert_eq!(handoffs.len(), 1);
        assert_eq!(handoffs[0].role, "reviewer.second-opinion");
        // The handoff names a model outside the reviewers' family.
        assert_eq!(handoffs[0].model.as_deref(), Some(third.model.as_str()));
        let path = format!(".adlc/changes/{RUN}/review-r1-second-opinion.json");
        assert_eq!(
            step::may_write_kind(&repo.dir, RUN, Kind::SecondOpinion).unwrap(),
            std::slice::from_ref(&path)
        );
        let packet = std::fs::read_to_string(&handoffs[0].file).unwrap();
        assert!(packet.contains("Review the whole change as second-opinion"));
        assert!(packet.contains(&path));
        step::record_harness_model(&repo.dir, Kind::SecondOpinion, "second-opinion", recorded)
            .unwrap();
        repo.write(
            &path,
            &support::finished(json!({"findings": []})).to_string(),
        );
        assert_eq!(
            step::advance_kind(&ctx, Kind::SecondOpinion).unwrap(),
            Action::Pass,
            "{recorded:?}"
        );
        let terminal = step::terminal_kind(&repo.dir, Kind::SecondOpinion)
            .unwrap()
            .unwrap();
        let expected: Vec<&str> = mark.into_iter().chain(["reviewer-model-proof"]).collect();
        assert_eq!(terminal.missing_capabilities, expected, "{recorded:?}");
    }
}
