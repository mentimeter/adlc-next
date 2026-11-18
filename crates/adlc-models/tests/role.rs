use adlc_models::{ModelId, Role, Strength};

#[test]
fn roles_round_trip_and_use_contract_strengths() {
    for (name, strength, reads) in [
        ("planner", Strength::Frontier, true),
        ("builder", Strength::Mid, true),
        ("reviewer.security", Strength::Mid, false),
        ("verifier", Strength::Mid, true),
        ("fixer", Strength::Mid, true),
        ("judge", Strength::Cheap, false),
        ("second-opinion", Strength::Frontier, false),
    ] {
        let role = Role::parse(name).unwrap();
        assert_eq!(role.as_str(), name);
        assert_eq!(role.default_strength(), strength);
        assert_eq!(role.reads_repo(), reads);
    }
    for bad in ["advisor", "reviewer.", "reviewer", "unknown", "reviewer. "] {
        assert!(Role::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn family_is_text_before_first_slash() {
    assert_eq!(ModelId::parse("acme/group/model").unwrap().family(), "acme");
    for bad in ["model", "/model", "acme/", "acme/a b"] {
        assert!(ModelId::parse(bad).is_err());
    }
}

#[test]
fn eval_owner_is_not_a_configurable_role() {
    use adlc_models::{ModelsConfig, Resolution, call::DebugCall};
    assert!(Role::parse("eval-owner").is_err());
    assert!(
        ModelsConfig::from_config_json(Some(r#"{"models":{"roles":{"eval-owner":"acme/other"}}}"#))
            .is_err()
    );
    assert!(
        DebugCall::parse(&[
            "provider".into(),
            "--role".into(),
            "eval-owner".into(),
            "{}".into()
        ])
        .is_err()
    );
    let resolved = Resolution::eval_owner(ModelId::parse("acme/medium").unwrap());
    assert_eq!(resolved.role.as_str(), "eval-owner");
    assert!(!resolved.role.reads_repo());
    assert!(resolved.effort.is_none());
    assert!(resolved.strength.is_none());
}
