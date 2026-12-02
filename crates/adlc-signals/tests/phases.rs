use adlc_signals::steps::{ORDER, TAIL, phase, phase_label, phase_name};

#[test]
fn every_scheduled_step_has_a_phase() {
    for step in ORDER.iter().chain(TAIL).chain(&["minimal"]) {
        assert!(phase(step).is_some(), "{step} has no phase");
    }
}

#[test]
fn phases_follow_the_step_order() {
    let phases: Vec<u8> = ORDER.iter().chain(TAIL).filter_map(|s| phase(s)).collect();
    assert!(phases.windows(2).all(|w| w[0] <= w[1]), "{phases:?}");
}

#[test]
fn phase_numbers_are_stable() {
    for (step, expected) in [
        ("plan", 1),
        ("questions", 1),
        ("premortem", 3),
        ("plan-approval", 2),
        ("test-first", 3),
        ("base-proof", 3),
        ("minimal", 4),
        ("build", 4),
        ("static-checks", 5),
        ("removal-check", 5),
        ("advisory-check", 5),
        ("mutation", 5),
        ("review", 5),
        ("second-opinion", 5),
        ("pull-request", 7),
    ] {
        assert_eq!(phase(step), Some(expected), "{step}");
    }
    assert_eq!(phase("certificate"), None);
    assert_eq!(phase("unknown-step"), None);
}

#[test]
fn every_step_phase_has_a_short_name() {
    for step in ORDER.iter().chain(TAIL).chain(&["minimal"]) {
        assert!(phase(step).and_then(phase_name).is_some(), "{step}");
    }
    assert_eq!(phase_label("premortem").as_deref(), Some("P3 (Guardrails)"));
    assert_eq!(
        phase_label("plan-approval").as_deref(),
        Some("P2 (Approval)")
    );
    assert_eq!(phase_label("questions").as_deref(), Some("P1 (Plan)"));
    assert_eq!(phase_label("build").as_deref(), Some("P4 (Build)"));
    assert_eq!(
        phase_label("second-opinion").as_deref(),
        Some("P5 (Review)")
    );
    assert_eq!(phase_label("pull-request").as_deref(), Some("P7 (PR)"));
    assert_eq!(phase_name(0), None);
    assert_eq!(phase_name(6), None);
    assert_eq!(phase_label("unknown-step"), None);
}
