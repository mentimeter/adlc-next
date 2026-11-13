use adlc_signals::{SignalSet, steps};
#[test]
fn derive_appends_pull_request_last() {
    let run = steps::derive(
        &SignalSet::default(),
        &["minimal", "static-checks", "pull-request"],
    );
    assert_eq!(run.steps, ["minimal", "static-checks", "pull-request"]);
}
#[test]
fn derive_without_tail_reports_no_not_run() {
    let run = steps::derive(&SignalSet::default(), &["minimal"]);
    assert_eq!(run.steps, ["minimal"]);
    assert!(run.not_run.is_empty());
}
