use adlc_signals::{Signal, SignalId, SignalSet, Source, steps};
#[test]
fn derive_appends_pull_request_last() {
    let run = steps::derive(
        &SignalSet::default(),
        &["minimal", "static-checks", "pull-request"],
    );
    assert_eq!(run.steps, ["minimal", "static-checks", "pull-request"]);
    let mut signals = SignalSet::default();
    signals.merge([Signal {
        id: SignalId::BehaviorChange,
        from: Source::Request,
        reason: "Synthetic behavior change".into(),
    }]);
    let run = steps::derive(
        &signals,
        &[
            "pull-request",
            "plan",
            "test-first",
            "build",
            "mutation",
            "review",
        ],
    );
    assert_eq!(
        run.steps,
        [
            "plan",
            "test-first",
            "build",
            "mutation",
            "review",
            "pull-request"
        ]
    );
}
#[test]
fn derive_without_tail_reports_no_not_run() {
    let run = steps::derive(&SignalSet::default(), &["minimal"]);
    assert_eq!(run.steps, ["minimal"]);
    assert!(run.not_run.is_empty());
    for (size, rank) in [
        ("quick", Some(0)),
        ("small", Some(0)),
        ("minimal", Some(0)),
        ("light", Some(1)),
        ("bounded", Some(1)),
        ("full", Some(2)),
        ("standard", Some(2)),
        ("deep", Some(3)),
        ("unknown", None),
    ] {
        assert_eq!(steps::size_rank(size), rank, "{size}");
    }
    for (recorded, canonical) in [
        ("quick", "quick"),
        ("small", "quick"),
        ("minimal", "quick"),
        ("light", "light"),
        ("bounded", "light"),
        ("full", "full"),
        ("standard", "full"),
        ("deep", "deep"),
    ] {
        let value = serde_json::json!({"steps":[], "notRun":[], "reviewers":[], "size":recorded});
        let saved: steps::RunSteps = serde_json::from_value(value).unwrap();
        assert_eq!(saved.size, canonical, "{recorded}");
        assert_eq!(serde_json::to_value(saved).unwrap()["size"], canonical);
    }
    for (previous, canonical) in [
        ("light", "light"),
        ("bounded", "light"),
        ("full", "full"),
        ("standard", "full"),
        ("deep", "deep"),
    ] {
        let run = steps::derive_at_least(
            &SignalSet::default(),
            &["plan", "plan-approval", "build", "review"],
            false,
            previous,
        );
        assert_eq!(run.size, canonical);
        assert!(run.steps.iter().any(|step| step == "review"));
        assert!(run.reviewers.iter().any(|reviewer| reviewer == "security"));
        if canonical != "light" {
            assert!(run.steps.iter().any(|step| step == "plan-approval"));
        }
    }
}
#[test]
fn a_feedback_round_keeps_its_queued_pull_request_tail() {
    let owned = |ids: &[&str]| ids.iter().map(|id| (*id).to_string()).collect::<Vec<_>>();
    let derived = owned(&["plan", "build", "static-checks", "review", "pull-request"]);
    let recorded = owned(&[
        "plan",
        "build",
        "static-checks",
        "review",
        "pull-request",
        "build",
        "static-checks",
        "review",
        "pull-request",
    ]);
    // The round's build is open; its checks and the tail stay queued.
    assert_eq!(steps::reschedule(&recorded, 5, &derived), recorded);
    assert!(steps::may_recur("pull-request"));
    assert!(!steps::may_recur("plan"));
}
