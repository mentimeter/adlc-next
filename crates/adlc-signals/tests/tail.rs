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
}
