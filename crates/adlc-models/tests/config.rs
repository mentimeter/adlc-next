mod support;
use adlc_models::*;

#[test]
fn no_config_uses_builtins_and_two_mid_families() {
    let cfg = ModelsConfig::from_config_json(None).unwrap();
    let builder = resolve(&cfg, &Role::Builder);
    let reviewer = resolve_reviewer(&cfg, &Role::Reviewer("tests".into()), &builder);
    assert_ne!(builder.family, reviewer.family);
    assert!(!reviewer.same_family);
    assert!(cfg.families().len() >= 2);
    assert_eq!(
        builder.model,
        resolve(&ModelsConfig::builtin(), &Role::Builder).model
    );
}

#[test]
fn strength_role_and_effort_overrides_apply() {
    let cfg = ModelsConfig::from_config_json(Some(r#"{"otherSetting":true,"models":{"strengths":{"mid":["acme/m","globex/m"],"frontier":"acme/f"},"roles":{"planner":"mid","reviewer":"frontier","reviewer.security":{"model":"globex/f","effort":"low"},"judge":{"strength":"frontier"}},"effort":{"mid":"medium","frontier":"high"}}}"#)).unwrap();
    assert_eq!(resolve(&cfg, &Role::Planner).model.as_str(), "acme/m");
    assert_eq!(
        resolve(&cfg, &Role::Planner).effort.as_deref(),
        Some("medium")
    );
    assert_eq!(resolve(&cfg, &Role::Judge).effort.as_deref(), Some("high"));
    assert_eq!(
        resolve(&cfg, &Role::Reviewer("tests".into()))
            .model
            .as_str(),
        "acme/f"
    );
    let pinned = resolve(&cfg, &Role::Reviewer("security".into()));
    assert_eq!(pinned.model.as_str(), "globex/f");
    assert_eq!(pinned.effort.as_deref(), Some("low"));
    assert_eq!(pinned.strength, None);
}

#[test]
fn invalid_models_name_the_file_and_fix() {
    for (text, fix) in [
        ("[", "use valid JSON"),
        ("[]", "use JSON objects"),
        (r#"{"models":null}"#, "use JSON objects"),
        (
            r#"{"models":{"rolez":{}}}"#,
            "remove unknown key models.rolez",
        ),
        (
            r#"{"models":{"baseUrl":"http://example.test"}}"#,
            "remove unknown key models.baseUrl",
        ),
        (
            r#"{"models":{"strengths":{"huge":"acme/a"}}}"#,
            "strengths must be cheap, mid or frontier",
        ),
        (
            r#"{"models":{"strengths":{"mid":[]}}}"#,
            "nonempty list of model ids",
        ),
        (
            r#"{"models":{"strengths":{"mid":"missing-family"}}}"#,
            "use family/name model ids",
        ),
        (
            r#"{"models":{"roles":{"advisor":"mid"}}}"#,
            "Remove advisor",
        ),
        (
            r#"{"models":{"roles":{"reviewer.":"mid"}}}"#,
            "reviewers need reviewer.<id>",
        ),
        (
            r#"{"models":{"roles":{"judge":{"model":"acme/a","strength":"mid"}}}}"#,
            "exactly one of strength or model",
        ),
        (
            r#"{"models":{"roles":{"judge":{"strength":"mid","extra":true}}}}"#,
            "remove unknown key models.roles.judge.extra",
        ),
        (
            r#"{"models":{"effort":{"mid":3}}}"#,
            "use a nonempty string",
        ),
        (
            r#"{"models":{"roles":{"judge":"unknown"}}}"#,
            "choose cheap, mid, frontier or a family/name model id",
        ),
        (r#"{"models":{"roles":[]}}"#, "use JSON objects"),
    ] {
        let error = ModelsConfig::from_config_json(Some(text))
            .unwrap_err()
            .to_string();
        assert!(error.contains(".adlc/config.json"), "{error}");
        assert!(error.contains(fix), "expected {fix:?} in {error:?}");
    }
}
