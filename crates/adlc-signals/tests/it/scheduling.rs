use adlc_signals::steps::{repeatable, reschedule};

fn ids(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).into()).collect()
}

#[test]
fn sensitive_code_after_build_does_not_repeat_test_first() {
    let recorded = ids(&[
        "plan",
        "test-first",
        "build",
        "static-checks",
        "mutation",
        "review",
    ]);
    let derived = ids(&[
        "plan",
        "plan-approval",
        "premortem",
        "test-first",
        "build",
        "static-checks",
        "mutation",
        "review",
        "second-opinion",
    ]);
    assert_eq!(
        reschedule(&recorded, 2, &derived),
        ids(&[
            "plan",
            "test-first",
            "build",
            "plan-approval",
            "premortem",
            "build",
            "static-checks",
            "mutation",
            "review",
            "second-opinion",
        ])
    );
}

#[test]
fn older_pending_approval_and_premortem_do_not_repeat_prior_build_work() {
    let recorded: Vec<String> = serde_json::from_str(r#"["plan","test-first","build","plan-approval","premortem","static-checks","mutation","review","second-opinion"]"#).unwrap();
    let derived = ids(&[
        "plan",
        "plan-approval",
        "premortem",
        "test-first",
        "build",
        "static-checks",
        "mutation",
        "review",
        "second-opinion",
    ]);
    let resumed = reschedule(&recorded, 3, &derived);
    assert_eq!(resumed, recorded);
    assert_eq!(
        resumed.iter().filter(|step| *step == "test-first").count(),
        1
    );
    assert_eq!(resumed.iter().filter(|step| *step == "build").count(), 1);
}

#[test]
fn completed_post_build_checks_only_return_for_a_pending_build() {
    let recorded = ids(&[
        "plan",
        "test-first",
        "build",
        "static-checks",
        "mutation",
        "review",
    ]);
    let mut derived = recorded.clone();
    derived.push("second-opinion".into());
    assert_eq!(reschedule(&recorded, 5, &derived), derived);
    for step in [
        "plan",
        "questions",
        "plan-approval",
        "premortem",
        "test-first",
        "minimal",
    ] {
        assert!(!repeatable(step), "{step}");
    }
    for step in [
        "build",
        "static-checks",
        "mutation",
        "review",
        "second-opinion",
    ] {
        assert!(repeatable(step), "{step}");
    }
}
