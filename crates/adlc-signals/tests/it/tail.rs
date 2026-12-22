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

#[test]
fn a_review_practice_adds_its_reviewer_and_leaves_the_minimal_path() {
    let all = steps::ORDER
        .iter()
        .copied()
        .chain(["pull-request"])
        .collect::<Vec<_>>();
    // (the practice has `review`, whether the run has the `review` step)
    for (review, reviews) in [(false, false), (true, true)] {
        let mut set = SignalSet::default();
        set.merge_practice([adlc_signals::PracticeSignal::new(
            "repository/sample/proof",
            Source::Diff,
            "a path",
        )
        .unwrap()
        .reviewed(review)]);
        let derived = steps::derive(&set, &all);
        assert_eq!(
            derived.reviewers.iter().any(|id| id == "sample.proof"),
            review,
            "review {review}"
        );
        assert_eq!(
            derived.steps.contains(&"review".into()),
            reviews,
            "review {review}"
        );
        assert_eq!(
            derived.steps.contains(&"minimal".into()),
            !reviews,
            "review {review}"
        );
    }
}

#[test]
fn a_practice_that_measures_only_at_static_checks_keeps_the_minimal_path() {
    let practice = |static_only: bool, review: bool| {
        let mut set = SignalSet::default();
        set.merge_practice([adlc_signals::PracticeSignal::new(
            "repository/sample/proof",
            Source::Diff,
            "a path",
        )
        .unwrap()
        .measured(true)
        .static_only(static_only)
        .reviewed(review)]);
        set
    };
    let all = steps::ORDER
        .iter()
        .copied()
        .chain(["pull-request"])
        .collect::<Vec<_>>();
    // A `fail` at `static-checks` refuses that step, so no `build` is needed to go back to.
    let steps = steps::derive(&practice(true, false), &all).steps;
    assert!(steps.contains(&"minimal".into()), "{steps:?}");
    assert!(
        !steps.contains(&"build".into()) && !steps.contains(&"plan".into()),
        "{steps:?}"
    );
    let at = |name: &str| steps.iter().position(|step| step == name).unwrap();
    assert!(at("static-checks") < at("measure"), "{steps:?}");
    assert_eq!(steps.last().map(String::as_str), Some("pull-request"));
    // A measurement after the review still takes the run off the `minimal` path.
    let steps = steps::derive(&practice(false, false), &all).steps;
    assert!(
        !steps.contains(&"minimal".into()) && steps.contains(&"build".into()),
        "{steps:?}"
    );
    // A review can change the tree after `static-checks`, so the run needs its `build` again.
    let steps = steps::derive(&practice(true, true), &all).steps;
    assert!(
        !steps.contains(&"minimal".into()) && steps.contains(&"build".into()),
        "{steps:?}"
    );
}

#[test]
fn a_measure_practice_adds_its_step_and_each_rebuild_runs_it_again() {
    let owned = |ids: &[&str]| ids.iter().map(|id| (*id).to_string()).collect::<Vec<_>>();
    let practice = |measure: bool| {
        let mut set = SignalSet::default();
        set.merge_practice([adlc_signals::PracticeSignal::new(
            "repository/sample/proof",
            Source::Diff,
            "a path",
        )
        .unwrap()
        .measured(measure)]);
        set
    };
    let all = steps::ORDER
        .iter()
        .copied()
        .chain(["pull-request"])
        .collect::<Vec<_>>();
    // A practice without `measure` adds no step. One with it adds `measure` before the tail.
    assert!(
        !steps::derive(&practice(false), &all)
            .steps
            .contains(&"measure".into())
    );
    let derived = steps::derive(&practice(true), &all).steps;
    assert_eq!(
        derived.iter().rev().take(2).collect::<Vec<_>>(),
        ["pull-request", "measure"]
    );
    // A measuring run is never on the `minimal` path: a failed measurement needs a `build`.
    assert!(derived.contains(&"build".into()) && !derived.contains(&"minimal".into()));
    // The signals fixture table has no `measure`: the step is a `not-run` entry, never a hole.
    let lacking = steps::derive(&practice(true), &["plan", "build", "pull-request"]);
    assert!(lacking.not_run.iter().any(|n| n.step == "measure"));
    assert!(!lacking.steps.contains(&"measure".into()));
    // (recorded, open step, derived, force build, expected schedule)
    let derived = owned(&[
        "plan",
        "build",
        "static-checks",
        "review",
        "measure",
        "pull-request",
    ]);
    let rows: &[(&[&str], usize, bool, &[&str])] = &[
        // The step is queued behind the checks, so it runs after them.
        (
            &["plan", "build", "static-checks", "review", "pull-request"],
            2,
            false,
            &[
                "plan",
                "build",
                "static-checks",
                "review",
                "measure",
                "pull-request",
            ],
        ),
        // A rebuild after the step passed queues every check again, the step included.
        (
            &[
                "plan",
                "build",
                "static-checks",
                "review",
                "measure",
                "pull-request",
            ],
            5,
            true,
            &[
                "plan",
                "build",
                "static-checks",
                "review",
                "measure",
                "pull-request",
                "build",
                "static-checks",
                "review",
                "measure",
            ],
        ),
    ];
    for (recorded, open, force, expect) in rows {
        let got = steps::reschedule_with_build(&owned(recorded), *open, &derived, *force);
        assert_eq!(got, owned(expect), "{recorded:?} at {open}");
    }
    assert!(steps::may_recur("measure"));
}
