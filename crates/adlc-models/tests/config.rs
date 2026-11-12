mod support;
use adlc_models::*;

#[test]
fn invalid_config_errors_name_the_exact_path() {
    for (text, path) in [
        ("[", "$"),
        ("[]", "$"),
        (r#"{"models":null}"#, "models"),
        (r#"{"models":{"strengths":[]}}"#, "models.strengths"),
        (
            r#"{"models":{"strengths":{"huge":"acme/a"}}}"#,
            "models.strengths.huge",
        ),
        (
            r#"{"models":{"strengths":{"mid":[]}}}"#,
            "models.strengths.mid",
        ),
        (
            r#"{"models":{"strengths":{"mid":null}}}"#,
            "models.strengths.mid",
        ),
        (
            r#"{"models":{"strengths":{"mid":"missing-family"}}}"#,
            "models.strengths.mid",
        ),
        (
            r#"{"models":{"strengths":{"mid":["acme/a",3]}}}"#,
            "models.strengths.mid[1]",
        ),
        (r#"{"models":{"roles":[]}}"#, "models.roles"),
        (
            r#"{"models":{"roles":{"advisor":"mid"}}}"#,
            "models.roles.advisor",
        ),
        (
            r#"{"models":{"roles":{"reviewer.":"mid"}}}"#,
            "models.roles.reviewer.",
        ),
        (
            r#"{"models":{"roles":{"judge":"unknown"}}}"#,
            "models.roles.judge",
        ),
        (r#"{"models":{"roles":{"judge":3}}}"#, "models.roles.judge"),
        (
            r#"{"models":{"roles":{"judge":{"strength":"huge"}}}}"#,
            "models.roles.judge.strength",
        ),
        (
            r#"{"models":{"roles":{"judge":{"strength":3}}}}"#,
            "models.roles.judge.strength",
        ),
        (
            r#"{"models":{"roles":{"judge":{"model":"missing-family"}}}}"#,
            "models.roles.judge.model",
        ),
        (
            r#"{"models":{"roles":{"judge":{"model":"acme/a","strength":"mid"}}}}"#,
            "models.roles.judge",
        ),
        (
            r#"{"models":{"roles":{"judge":{"model":"acme/a","effort":false}}}}"#,
            "models.roles.judge.effort",
        ),
        (r#"{"models":{"effort":[]}}"#, "models.effort"),
        (
            r#"{"models":{"effort":{"huge":"high"}}}"#,
            "models.effort.huge",
        ),
        (r#"{"models":{"effort":{"mid":3}}}"#, "models.effort.mid"),
        (r#"{"models":{"effort":{"mid":" "}}}"#, "models.effort.mid"),
    ] {
        let error = ModelsConfig::from_config_json(Some(text))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(&format!(".adlc/config.json: {path}:")),
            "expected path {path:?} in {error:?}"
        );
    }
}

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
