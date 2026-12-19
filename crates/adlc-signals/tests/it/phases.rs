use adlc_signals::steps::{ORDER, PHASES, TAIL, phase, phase_label, phase_name};

#[test]
fn phases_follow_the_step_order() {
    let phases: Vec<u8> = ORDER.iter().chain(TAIL).filter_map(|s| phase(s)).collect();
    assert!(phases.windows(2).all(|w| w[0] <= w[1]), "{phases:?}");
}

/// Every step maps to exactly one phase in the one table that titles, the dashboard, pull
/// request stats and packets read, and the table names no other step.
#[test]
fn every_step_has_one_phase() {
    let steps: Vec<&str> = ORDER
        .iter()
        .chain(TAIL)
        .chain(&["minimal"])
        .copied()
        .collect();
    for step in &steps {
        let rows = PHASES.iter().filter(|(id, ..)| id == step).count();
        assert_eq!(rows, 1, "{step}");
    }
    for (id, number, name) in PHASES {
        assert!(steps.contains(id), "{id}");
        assert_eq!(phase_name(*number), Some(*name), "{id}");
    }
}

#[test]
fn phase_numbers_are_stable() {
    for (step, expected) in [
        ("plan", 1),
        ("questions", 1),
        ("plan-approval", 1),
        ("premortem", 1),
        ("test-first", 3),
        ("base-proof", 3),
        ("minimal", 4),
        ("build", 4),
        ("static-checks", 4),
        ("removal-check", 4),
        ("advisory-check", 4),
        ("mutation", 4),
        ("review", 5),
        ("second-opinion", 5),
        ("pull-request", 5),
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
    for (step, label) in [
        ("premortem", "P1 Plan"),
        ("plan-approval", "P1 Plan"),
        ("questions", "P1 Plan"),
        ("test-first", "P3 Test"),
        ("build", "P4 Build"),
        ("mutation", "P4 Build"),
        ("second-opinion", "P5 Review"),
        ("pull-request", "P5 Review"),
    ] {
        assert_eq!(phase_label(step).as_deref(), Some(label), "{step}");
    }
    assert_eq!(phase_name(0), None);
    assert_eq!(phase_name(2), None);
    assert_eq!(phase_name(6), None);
    assert_eq!(phase_label("unknown-step"), None);
}
