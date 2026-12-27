use crate::support;
use adlc_models::ModelsConfig;
use adlc_review::step::{self, Action, Context, Kind};
use serde_json::json;
use std::time::Duration;
use support::{RUN, Repo};

fn context<'a>(repo: &'a Repo, config: &'a ModelsConfig) -> Context<'a> {
    Context {
        top: &repo.top,
        run_dir: &repo.dir,
        run: RUN,
        folder: RUN,
        base: &repo.base,
        reviewers: vec!["correctness".into(), "security".into(), "tests".into()],
        may_write: vec!["**".into()],
        frozen: vec![],
        changed_checks: vec![],
        plan_warnings: vec![],
        deferred_checks: vec![],
        fix_size: None,
        eval: false,
        signals: vec!["behavior-change".into()],
        config,
        provider: None,
        autofix: Default::default(),
        covered: None,
        production: None,
    }
}

fn repo_with_limits(timeout: u64, with_fallback: bool) -> (Repo, ModelsConfig) {
    let mut repo = Repo::default();
    let correctness = if with_fallback {
        json!({"model": "acme/correctness", "fallback": "fallback/other"})
    } else {
        json!("acme/correctness")
    };
    let value = json!({
        "signing": {"mode": "unsigned"},
        "review": {"timeoutSeconds": timeout},
        "models": {
            "strengths": {"cheap": "acme/cheap", "mid": "acme/mid", "frontier": "acme/frontier"},
            "roles": {
                "builder": "acme/builder",
                "reviewer.correctness": correctness,
                "reviewer.security": "acme/security",
                "reviewer.tests": "acme/tests",
                "verifier": "acme/verifier",
                "fixer": "acme/fixer"
            },
            "virtualFamilies": ["acme", "fallback"]
        }
    });
    let config = ModelsConfig::from_config_json(Some(&value.to_string())).unwrap();
    repo.write(".adlc/config.json", &value.to_string());
    support::git(&repo.top, &["add", ".adlc/config.json"]);
    support::git(
        &repo.top,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Reviewer limits",
        ],
    );
    repo.base = support::git(&repo.top, &["rev-parse", "HEAD"]);
    (repo, config)
}

fn waits(action: Action) -> String {
    match action {
        Action::WaitingForReviewers { message, .. } => message,
        other => panic!("expected a reviewer wait: {other:?}"),
    }
}

fn timeout_events(repo: &Repo) -> usize {
    std::fs::read_to_string(repo.dir.join("log.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|entry| entry["event"] == "reviewer-timeout")
        .count()
}

fn answer(repo: &Repo, id: &str) {
    repo.write(
        &format!(".adlc/changes/{RUN}/review-r1-{id}.json"),
        &support::finished(json!({"findings": []})).to_string(),
    );
}

fn handoff_model(repo: &Repo, id: &str) -> Option<String> {
    step::reviewer_dispatches_kind(&repo.dir, Kind::Review)
        .unwrap()
        .into_iter()
        .find(|handoff| handoff.role == format!("reviewer.{id}"))
        .unwrap()
        .model
}

#[test]
fn fallback_does_not_claim_retroactive_without_saved_signals() {
    let listed = adlc_review::reviewers::by_signal();
    assert_eq!(listed, ["correctness", "security", "spec-diff", "tests"]);
    let settings = adlc_review::config::parse(&serde_json::json!({})).unwrap();
    let choices =
        adlc_review::choose::by_rules(&[], &listed, &[], &[], &settings, &settings).unwrap();
    let spec = choices
        .iter()
        .find(|choice| choice.reviewer == "spec-diff")
        .unwrap();
    assert!(matches!(
        spec.reasons.as_slice(),
        [adlc_review::choose::Reason::Listed]
    ));
}

#[test]
fn a_reviewer_role_with_a_fallback_has_a_time_limit_and_the_fallback_does_not() {
    // (case, fallback configured, first advance, expect timeout, fallback answers)
    for (case, with_fallback, first_advance, expect_timeout, final_model) in [
        (
            "role with fallback times out and fallback answers",
            true,
            Duration::from_secs(61),
            true,
            Some("fallback/other"),
        ),
        (
            "role without fallback never times out",
            false,
            Duration::from_secs(24 * 3600),
            false,
            None,
        ),
        (
            "fallback never times out",
            true,
            Duration::from_secs(61),
            true,
            Some("fallback/other"),
        ),
    ] {
        let (repo, config) = repo_with_limits(60, with_fallback);
        repo.write("src/a.rs", "changed\n");
        let clock = adlc_base::clock::Manual::new();
        let _guard = clock.install();
        let ctx = context(&repo, &config);
        assert_eq!(
            step::advance_with_tests(&ctx, Kind::Review, true, &|_, _| Ok(())).unwrap(),
            Action::Continue,
            "{case}"
        );
        // Before the limit, no reviewer has timed out.
        let before =
            waits(step::advance_with_tests(&ctx, Kind::Review, true, &|_, _| Ok(())).unwrap());
        assert!(
            !before.contains("did not answer in time"),
            "{case}: {before}"
        );
        let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
        assert!(
            state.reviewer_deadlines.contains_key("correctness") == with_fallback,
            "{case}: {:?}",
            state.reviewer_deadlines
        );
        assert!(!state.reviewer_deadlines.contains_key("security"), "{case}");
        clock.advance(first_advance);
        let message =
            waits(step::advance_with_tests(&ctx, Kind::Review, true, &|_, _| Ok(())).unwrap());
        assert_eq!(
            message.contains("reviewer.correctness did not answer in time"),
            expect_timeout,
            "{case}: {message}"
        );
        assert!(
            !message.contains("reviewer.security did not answer in time"),
            "{case}: {message}"
        );
        let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
        assert_eq!(
            state.active_fallbacks.get("correctness").cloned(),
            expect_timeout.then(|| "fallback/other".to_string()),
            "{case}"
        );
        assert!(!state.active_fallbacks.contains_key("security"), "{case}");
        assert!(
            !state.reviewer_deadlines.contains_key("correctness"),
            "{case}"
        );
        assert!(!state.reviewer_deadlines.contains_key("security"), "{case}");
        assert_eq!(
            handoff_model(&repo, "correctness"),
            expect_timeout.then(|| "fallback/other".to_string()),
            "{case}"
        );
        assert_eq!(handoff_model(&repo, "security"), None, "{case}");
        if case == "fallback never times out" {
            let before = timeout_events(&repo);
            clock.advance(Duration::from_secs(365 * 24 * 3600));
            let message =
                waits(step::advance_with_tests(&ctx, Kind::Review, true, &|_, _| Ok(())).unwrap());
            assert!(
                !message.contains("did not answer in time"),
                "{case}: {message}"
            );
            let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
            assert!(
                !state.reviewer_deadlines.contains_key("correctness"),
                "{case}: {:?}",
                state.reviewer_deadlines
            );
            assert_eq!(
                state
                    .active_fallbacks
                    .get("correctness")
                    .map(String::as_str),
                Some("fallback/other"),
                "{case}"
            );
            assert_eq!(timeout_events(&repo), before, "{case}");
            assert_eq!(
                handoff_model(&repo, "correctness").as_deref(),
                Some("fallback/other"),
                "{case}"
            );
        }
        for id in ["correctness", "security", "tests"] {
            answer(&repo, id);
        }
        assert_eq!(
            step::advance_with_tests(&ctx, Kind::Review, true, &|_, _| Ok(())).unwrap(),
            Action::Pass,
            "{case}"
        );
        let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
        let result = state
            .results
            .iter()
            .find(|result| result.id == "correctness")
            .unwrap();
        if let Some(model) = final_model {
            assert_eq!(result.model, model, "{case}");
        } else {
            assert_eq!(result.model, "unknown", "{case}");
        }
        assert_eq!(timeout_events(&repo), usize::from(expect_timeout), "{case}");
    }
}
