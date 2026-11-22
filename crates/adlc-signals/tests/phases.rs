use adlc_signals::steps::{ORDER, TAIL, phase};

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
