//! Reviewer answers and verifier verdicts are files in the branch. These tests pin what
//! ADLC does about that (contract §6, "Review: proof of reviewer answers and verdicts"), and
//! the reviewer choice of a reopened round ("Review: choosing reviewers").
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
        folder: RUN,
        base: &repo.base,
        reviewers: vec!["correctness".into(), "tests".into()],
        may_write: vec!["**".into()],
        frozen: vec![],
        changed_checks: vec![],
        plan_warnings: vec![],
        deferred_checks: vec![],
        fix_size: None,
        eval: false,
        signals: vec!["behavior-change".into()],
        config,
        provider,
        autofix: Default::default(),
        covered: None,
        production: None,
    }
}

/// Advance on a harness that reports the holder's subagent calls.
fn advance_with_proof(ctx: &Context) -> adlc_review::Result<Action> {
    step::advance_with_dispatch_proof(
        ctx,
        Kind::Review,
        None,
        false,
        &|_, _| Ok(()),
        step::Harness {
            dispatch_proof: true,
            subagents: true,
        },
    )
}

fn answer(repo: &Repo, round: u32, id: &str, value: serde_json::Value) {
    repo.write(
        &format!(".adlc/changes/{RUN}/review-r{round}-{id}.json"),
        &support::finished(value).to_string(),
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
    // Empty answers pass the step. The statement says that ADLC could not prove them.
    answer(&repo, 1, "correctness", json!({"findings":[]}));
    support::waits_for(step::advance(&ctx), "tests");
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

    // The main agent writes both answers itself: no subagent call was seen.
    answer(&repo, 1, "correctness", medium());
    answer(&repo, 1, "tests", json!({"findings":[]}));
    let error = advance_with_proof(&ctx).unwrap_err();
    assert!(
        error.contains("ADLC saw no subagent call for reviewer.correctness")
            && error.contains("ADLC saw no subagent call for reviewer.tests")
            && error.ends_with(
                "Dispatch only reviewer.correctness, reviewer.tests as given, then call done."
            ),
        "{error}"
    );
    // A call for a role that the step does not wait for does not count.
    step::record_dispatch_issued(&repo.dir, Kind::Review, "reviewer.security").unwrap();
    step::record_dispatch_issued(&repo.dir, Kind::Review, "verifier").unwrap();
    assert!(advance_with_proof(&ctx).is_err());
    // A call counts for one reviewer. The other still needs its own call.
    step::record_dispatch_issued(&repo.dir, Kind::Review, "reviewer.tests").unwrap();
    let error = advance_with_proof(&ctx).unwrap_err();
    assert!(
        error.contains("ADLC saw no subagent call for reviewer.correctness")
            && !error.contains("reviewer.tests")
            && error.ends_with("commit it, then call done."),
        "{error}"
    );
    // A record that ADLC did not write this way never counts as present.
    let record = repo.dir.join("review-issued-r1-reviewer.correctness.json");
    for bytes in ["", "false", "not json", "{}"] {
        std::fs::write(&record, bytes).unwrap();
        assert!(advance_with_proof(&ctx).is_err(), "{bytes:?}");
    }
    std::fs::remove_file(&record).unwrap();
    // A parallel call that names a reviewer's packet counts for that reviewer, in any order.
    let call = json!({"prompt": format!(
        "Read only `{}`.",
        repo.dir.join("review-packet-correctness.txt").display()
    )});
    step::record_reviewer_call(&repo.dir, Kind::Review, &call.to_string()).unwrap();
    assert_eq!(advance_with_proof(&ctx).unwrap(), Action::Continue);
    assert_eq!(step::dispatch(&repo.dir).unwrap().unwrap().role, "verifier");

    // The same holds for the verdict file.
    support::confirm(&repo, "confirmed");
    let error = advance_with_proof(&ctx).unwrap_err();
    assert!(
        error.contains("ADLC saw no subagent call for the verifier"),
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
    answer(&repo, 1, "tests", json!({"findings":[]}));
    assert_eq!(step::advance(&ctx).unwrap(), Action::Pass);
}

#[test]
fn a_medium_dismissal_stands_only_when_its_check_upholds_it() {
    let config = ModelsConfig::builtin();
    // A provider checks the dismissal, or without one a `reviewer.dismissal` subagent does.
    for (harness, upheld) in [(false, true), (false, false), (true, true), (true, false)] {
        let name = format!("harness {harness}, upheld {upheld}");
        let repo = Repo::default();
        repo.write("src/a.rs", "first change\n");
        let provider = Medium { upheld };
        let ctx = context(
            &repo,
            &config,
            (!harness).then_some(&provider as &dyn Provider),
        );
        assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
        if harness {
            answer(&repo, 1, "correctness", medium());
            answer(&repo, 1, "tests", json!({"findings":[]}));
            assert_eq!(step::advance(&ctx).unwrap(), Action::Continue);
        }
        assert_eq!(step::dispatch(&repo.dir).unwrap().unwrap().role, "verifier");
        support::confirm(&repo, "dismissed");
        if harness {
            assert_eq!(step::advance(&ctx).unwrap(), Action::Continue, "{name}");
            let handoff = step::dispatch(&repo.dir).unwrap().unwrap();
            assert_eq!(handoff.role, "reviewer.dismissal", "{name}");
            let path = format!(".adlc/changes/{RUN}/review-r1-dismissal.json");
            assert!(
                handoff
                    .brief
                    .contains(".adlc/changes/{folder}/review-r1-dismissal.json"),
                "{name}"
            );
            let packet = std::fs::read_to_string(&handoff.file).unwrap();
            assert!(packet.contains(adlc_review::dismissal::PROMPT), "{name}");
            assert!(packet.contains("Synthetic bug"), "{name}");
            assert_eq!(
                step::may_write(&repo.dir, RUN).unwrap(),
                std::slice::from_ref(&path)
            );
            // No answer yet is a wait. An answer without a check for the dismissal refuses.
            let Ok(Action::WaitingForReviewers { message, .. }) = step::advance(&ctx) else {
                panic!("{name}: expected a wait");
            };
            assert!(message.contains("reviewer.dismissal"), "{message}");
            repo.write(&path, r#"{"checks":[]}"#);
            let error = step::advance(&ctx).unwrap_err();
            assert!(error.contains("exactly one check"), "{error}");
            assert!(error.contains(&path), "{error}");
            step::record_harness_model(
                &repo.dir,
                Kind::Review,
                "dismissal",
                Some("synthetic/checker"),
            )
            .unwrap();
            support::check_dismissals(&repo, "review", upheld);
        }
        let action = step::advance(&ctx).unwrap();
        let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
        let decision = &state.verdicts[0];
        let check = decision.provider_check.as_ref().expect("a dismissal check");
        assert_eq!(check.upheld, upheld, "{name}");
        if harness {
            assert_eq!(check.model, "synthetic/checker", "{name}");
        } else {
            assert!(check.model.contains('/'), "{}", check.model);
        }
        if upheld {
            assert_eq!(action, Action::Pass, "{name}");
            assert_eq!(decision.verdict, Verdict::Dismissed);
            assert!(state.confirmed.is_empty());
            let terminal = step::terminal(&repo.dir).unwrap().unwrap();
            assert!(terminal.reviewers.iter().all(|r| r.needs_person == 0));
        } else {
            // The dismissal does not stand: the finding goes to the fixer.
            assert_eq!(action, Action::Continue, "{name}");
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
fn a_reopened_round_adds_the_reviewers_that_its_diff_chooses() {
    let config = ModelsConfig::builtin();
    let repo = Repo::default();
    repo.write("src/a.rs", "first change\n");
    let mut ctx = context(&repo, &config, None);
    // Round 1 has only the `tests` reviewer, and it passes.
    ctx.reviewers = vec!["tests".into()];
    ctx.signals.clear();
    let reopen =
        |ctx: &Context| step::advance_with_tests(ctx, Kind::Review, true, &|_, _| Ok(())).unwrap();
    assert_eq!(reopen(&ctx), Action::Continue);
    answer(&repo, 1, "tests", json!({"findings":[]}));
    assert_eq!(reopen(&ctx), Action::Pass);
    // A later change touches code and adds a view. No reviewer of round 1 fits these files alone.
    repo.write("src/a.rs", "later change\n");
    repo.write("src/view.tsx", "<button />\n");
    assert_eq!(reopen(&ctx), Action::Continue);
    let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
    assert_eq!(state.round, 2);
    assert_eq!(state.reviewers, ["accessibility", "correctness", "tests"]);

    // A change of only run data adds no reviewer.
    let docs = adlc_review::choose::for_fix(
        &repo.top,
        &repo.base,
        &state.to,
        &state.to,
        state.snapshot_commit.as_deref().unwrap(),
    )
    .unwrap();
    assert!(docs.is_empty(), "{docs:?}");

    // The reopened round and the initial signal choice use the same wide-change result.
    for (name, files, root_manifest, lower_limit, wide) in [
        ("file boundary", 20, false, false, false),
        ("file limit", 21, false, false, true),
        ("deep file limit", 41, false, false, true),
        ("lower limit", 2, false, true, true),
        ("docs excluded", 21, false, false, false),
        ("root manifest", 4, true, false, false),
        ("four modules", 4, false, false, true),
        ("changed lines", 1, false, false, true),
    ] {
        let repo = Repo::default();
        if root_manifest {
            repo.write("package.json", "{}\n");
        }
        if lower_limit {
            repo.write(
                ".adlc/config.json",
                r#"{"signals":{"wide-change":{"files":1}}}"#,
            );
        }
        support::git(&repo.top, &["add", "."]);
        if root_manifest || lower_limit {
            support::git(
                &repo.top,
                &[
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "-qm",
                    "Wide settings",
                ],
            );
        }
        let base = support::git(&repo.top, &["rev-parse", "HEAD"]);
        for n in 0..files {
            let path = if name == "docs excluded" {
                format!("docs/d{n}.md")
            } else if root_manifest || name == "four modules" {
                format!("module{n}/file.rs")
            } else {
                format!("src/file{n}.rs")
            };
            let content = if name == "changed lines" {
                "line\n".repeat(1001)
            } else {
                "line\n".into()
            };
            repo.write(&path, &content);
        }
        support::git(&repo.top, &["add", "."]);
        support::git(
            &repo.top,
            &["-c", "commit.gpgsign=false", "commit", "-qm", "Wide change"],
        );
        let head = support::git(&repo.top, &["rev-parse", "HEAD"]);
        let mut diff = adlc_signals::diff_between(&repo.top, &base, &head).unwrap();
        adlc_signals::mark_generated(&repo.top, &base, &mut diff);
        let manifests = adlc_signals::manifests(&repo.top, &base, &diff);
        let config = std::fs::read_to_string(repo.top.join(".adlc/config.json")).unwrap();
        let rules = adlc_signals::RepoRules::from_config_json(Some(&config)).unwrap();
        let packs = adlc_packs::manifest::builtin().unwrap();
        let signals = adlc_signals::wide_signals(
            &diff,
            &rules,
            &|path| packs.iter().any(|pack| pack.is_test(path)),
            manifests.as_ref(),
        );
        assert_eq!(
            signals
                .iter()
                .any(|signal| signal.id.as_str() == "wide-change"),
            wide,
            "{name}"
        );
        assert_eq!(
            signals
                .iter()
                .any(|signal| signal.id.as_str() == "wide-change-deep"),
            name == "deep file limit",
            "{name}"
        );
        let ids = adlc_review::choose::for_fix(&repo.top, &base, &base, &head, &head).unwrap();
        assert_eq!(
            ids.iter().any(|id| id == "spec-diff"),
            wide,
            "{name}: {ids:?}"
        );
        let reply = adlc_review::choose::reply(&json!({
            "id": name,
            "paths": diff.files.iter().map(|file| &file.path).collect::<Vec<_>>(),
            "signals": signals.iter().map(|signal| signal.id.as_str()).collect::<Vec<_>>(),
        }));
        assert_eq!(
            reply["reviewers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|id| id == "spec-diff"),
            wide,
            "{name}: {reply}"
        );
    }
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

/// One keyless round where `correctness` raises a finding on line 1 and, when `dismissed` is
/// set, one of that severity on line 2. The verifier confirms the finding on line 1 when
/// `confirm` is set, and dismisses every other finding.
fn mixed_round(repo: &Repo, ctx: &Context, confirm: bool, dismissed: &str) -> Action {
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
    support::waits_for(step::advance(ctx), "tests");
    answer(repo, 1, "tests", json!({"findings":[]}));
    assert_eq!(step::advance(ctx).unwrap(), Action::Continue);
    assert_eq!(step::dispatch(&repo.dir).unwrap().unwrap().role, "verifier");
    judge(repo, if confirm { 1 } else { 0 });
    let action = step::advance(ctx).unwrap();
    if ctx.provider.is_some() {
        return action;
    }
    // Without a provider, a `reviewer.dismissal` subagent checks the dismissal and upholds it.
    assert_eq!(action, Action::Continue);
    let handoff = step::dispatch(&repo.dir).unwrap().unwrap();
    assert_eq!(handoff.role, "reviewer.dismissal");
    support::check_dismissals(repo, "review", true);
    step::advance(ctx).unwrap()
}

#[test]
fn a_dismissal_never_waits_for_the_owner_and_stays_disputed_with_its_id() {
    use adlc_review::state::Group;
    let config = ModelsConfig::builtin();
    // Keyless, so a `reviewer.dismissal` subagent checks each dismissal and upholds it.
    for (name, confirm, dismissed) in [
        (
            "medium dismissal beside a confirmed finding",
            true,
            "medium",
        ),
        ("high dismissal beside a confirmed finding", true, "high"),
        ("critical dismissal alone", false, "critical"),
    ] {
        let repo = Repo::default();
        let ctx = context(&repo, &config, None);
        let action = mixed_round(&repo, &ctx, confirm, dismissed);
        let groups = || {
            adlc_review::state::unfixed(&repo.dir)
                .into_iter()
                .map(|(_, u)| (u.id, u.group, u.finding.line, u.reason))
                .collect::<Vec<_>>()
        };
        let mut want = vec![(
            "R1".to_string(),
            Group::Disputed,
            2,
            Some("Checked the synthetic behavior.".to_string()),
        )];
        if !confirm {
            // Both findings are dismissed, in the order of the reviewer's answer.
            want.insert(
                0,
                (
                    "R1".to_string(),
                    Group::Disputed,
                    1,
                    Some("Checked the synthetic behavior.".to_string()),
                ),
            );
            want[1].0 = "R2".into();
            assert_eq!(action, Action::Pass, "{name}");
            assert_eq!(groups(), want, "{name}");
            let terminal = step::terminal(&repo.dir).unwrap().unwrap();
            assert_eq!(terminal.result, adlc_evidence::StepResult::Pass, "{name}");
            assert!(
                terminal.reviewers.iter().all(|r| r.needs_person == 0),
                "{name}"
            );
            continue;
        }
        // The confirmed finding goes to the fixer, with no owner question.
        assert_eq!(action, Action::Continue, "{name}");
        let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
        assert_eq!(state.phase, Phase::Fixing, "{name}");
        let fixer = step::dispatch(&repo.dir).unwrap().unwrap();
        assert_eq!(fixer.role, "fixer", "{name}");
        let findings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(repo.dir.join("review-findings.json")).unwrap())
                .unwrap();
        let findings = findings.as_array().unwrap();
        assert_eq!(findings.len(), 1, "{name}: {findings:?}");
        assert_eq!(findings[0]["line"], 1, "{name}");
        assert_eq!(groups(), want, "{name}");

        // The fix review reads only the fix diff and answers clean. The disputed finding
        // keeps its id.
        repo.write("src/a.rs", "fixed change\nsecond change\n");
        assert_eq!(step::advance(&ctx).unwrap(), Action::Continue, "{name}");
        assert_eq!(
            step::dispatch(&repo.dir).unwrap().unwrap().role,
            "reviewer.fix",
            "{name}"
        );
        support::answer_fix(&repo, 1, 1, json!([]));
        assert_eq!(step::advance(&ctx).unwrap(), Action::Pass, "{name}");
        let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
        assert_eq!((state.round, state.phase), (1, Phase::Passed), "{name}");
        assert_eq!(groups(), want, "{name}");
    }
}

#[test]
fn an_accept_of_a_saved_handover_with_unfixed_findings_lists_them_as_not_fixed() {
    use adlc_review::state::Group;
    let config = ModelsConfig::builtin();
    let repo = Repo::default();
    let ctx = context(&repo, &config, None);
    assert_eq!(mixed_round(&repo, &ctx, true, "high"), Action::Continue);
    // A run file saved while a dismissal still handed over to the owner, before the fix.
    let path = repo.dir.join("review.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["phase"] = json!("owner");
    saved["owner_reason"] = json!("A verifier dismissed a high or critical finding.");
    saved["fix_after_accept"] = json!(true);
    std::fs::write(&path, saved.to_string()).unwrap();
    step::decide_kind(&repo.dir, Kind::Review, step::OwnerDecision::Accept).unwrap();
    assert_eq!(step::advance(&ctx).unwrap(), Action::Pass);
    let groups = adlc_review::state::unfixed(&repo.dir)
        .into_iter()
        .map(|(_, u)| (u.id, u.group, u.finding.line))
        .collect::<Vec<_>>();
    assert_eq!(
        groups,
        [
            ("R2".to_string(), Group::NotFixed, 1),
            ("R1".to_string(), Group::Disputed, 2),
        ]
    );
    // An accepted handover keeps its needs-attention statement.
    let terminal = step::terminal(&repo.dir).unwrap().unwrap();
    assert_eq!(terminal.result, adlc_evidence::StepResult::NeedsAttention);
}

#[test]
fn reviewer_calls_that_name_no_packet_count_once_each_in_reviewer_order() {
    // `calls` is the number of holder calls that name no packet. `missing` is the reviewer
    // that still has no call.
    for (calls, missing) in [(0, Some("correctness")), (1, Some("tests")), (2, None)] {
        let config = ModelsConfig::builtin();
        let repo = Repo::default();
        repo.write("src/a.rs", "first change\n");
        let ctx = context(&repo, &config, None);
        assert_eq!(advance_with_proof(&ctx).unwrap(), Action::Continue);
        for _ in 0..calls {
            step::record_reviewer_call(&repo.dir, Kind::Review, r#"{"prompt":"Review."}"#).unwrap();
        }
        answer(&repo, 1, "correctness", json!({"findings":[]}));
        answer(&repo, 1, "tests", json!({"findings":[]}));
        match missing {
            Some(id) => {
                let error = advance_with_proof(&ctx).unwrap_err();
                assert!(
                    error.contains(&format!("ADLC saw no subagent call for reviewer.{id}")),
                    "{calls}: {error}"
                );
            }
            None => assert_eq!(advance_with_proof(&ctx).unwrap(), Action::Pass),
        }
    }
}

/// Contract §6, "Review: choosing reviewers": a reopened round runs only the reviewers whose
/// area the new diff touches, plus `tests` for a test change, not every reviewer chosen at
/// start. Its packet holds no earlier diff of a file that the new diff does not change.
#[test]
fn a_reopened_round_chooses_only_the_reviewers_of_its_new_diff() {
    let config = ModelsConfig::builtin();
    let repo = Repo::default();
    repo.write("src/a.rs", "first change\n");
    repo.write("src/b.rs", "older file\n");
    repo.write("src/view.tsx", "<button>Save</button>\n");
    repo.write("api/openapi.yaml", "openapi: 3.0.0\n");
    let provider = StandIn::default();
    let mut ctx = context(&repo, &config, Some(&provider));
    ctx.reviewers = vec!["accessibility".into()];
    ctx.signals = vec!["behavior-change".into(), "sensitive-code".into()];
    let advance = || step::advance_with_tests(&ctx, Kind::Review, true, &|_, _| Ok(())).unwrap();
    assert_eq!(advance(), Action::Pass);
    let before = adlc_review::state::load(&repo.dir).unwrap().unwrap();
    for id in [
        "accessibility",
        "contract",
        "correctness",
        "security",
        "tests",
    ] {
        assert!(
            before.reviewers.iter().any(|value| value == id),
            "{id}: {:?}",
            before.reviewers
        );
    }
    let calls = provider.requests.lock().unwrap().len();
    // Round 2 changes only a test. The old security, contract and accessibility areas are
    // untouched, so only `tests` runs. `src/b.rs` was not changed in round 2 and keeps no
    // earlier diff.
    repo.write("tests/a.rs", "#[test]\nfn new_case() {}\n");
    assert_eq!(advance(), Action::Pass);
    let after = adlc_review::state::load(&repo.dir).unwrap().unwrap();
    assert_eq!(after.round, 2);
    assert_eq!(after.reviewers, ["tests"]);
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len() - calls, 1);
    let request = requests.last().unwrap();
    assert!(
        request.system.contains("reviewer.tests"),
        "{}",
        request.system
    );
    let packet: serde_json::Value =
        serde_json::from_str(request.packet.split_once('\n').unwrap().1).unwrap();
    let earlier = packet["earlier"].as_array().unwrap();
    let old = earlier
        .iter()
        .find(|entry| entry["path"] == "src/b.rs")
        .unwrap();
    assert!(old.get("diff").is_none(), "{old}");
    assert!(
        packet["files"]
            .as_array()
            .unwrap()
            .iter()
            .all(|file| file["path"] != "src/b.rs")
    );
}
