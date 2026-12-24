use adlc_models::*;

#[test]
fn effort_rejects_model_variant_delimiters_and_whitespace() {
    for effort in [
        "high low",
        " high",
        "high ",
        "high\tlow",
        "high\nlow",
        "high\u{a0}low",
        "high#other",
        "high/other",
    ] {
        for (models, path) in [
            (
                serde_json::json!({"roles":{"builder":{"model":"acme/builder","effort":effort}}}),
                "models.roles.builder.effort",
            ),
            (
                serde_json::json!({"effort":{"mid":effort}}),
                "models.effort.mid",
            ),
        ] {
            let text = serde_json::json!({"models":models}).to_string();
            let error = ModelsConfig::from_config_json(Some(&text))
                .unwrap_err()
                .to_string();
            assert!(error.contains(path), "{error}");
            assert!(
                error.contains("use a single word such as low, medium or high"),
                "{error}"
            );
        }
    }
}

#[test]
fn builtin_equals_default_models() {
    let defaults: serde_json::Value = serde_json::from_str(DEFAULT_MODELS).unwrap();
    let initialized =
        ModelsConfig::from_config_json(Some(&serde_json::json!({"models":defaults}).to_string()))
            .unwrap();
    let builtin = ModelsConfig::builtin();
    for role in [
        Role::Planner,
        Role::Builder,
        Role::Verifier,
        Role::Fixer,
        Role::Judge,
        Role::Premortem,
        Role::Approver,
        Role::Tour,
        Role::SecondOpinion,
        Role::Reviewer("correctness".into()),
        Role::Reviewer("contract".into()),
        Role::Reviewer("security".into()),
        Role::Reviewer("tests".into()),
        Role::Reviewer("dismissal".into()),
        Role::Reviewer("fix".into()),
    ] {
        let actual = resolve(&builtin, &role);
        let expected = resolve(&initialized, &role);
        assert_eq!(actual.model, expected.model);
        assert_eq!(actual.strength, expected.strength);
        assert_eq!(actual.effort, expected.effort);
        assert_eq!(actual.timeout, expected.timeout);
        assert_eq!(actual.fallback, expected.fallback);
    }
    let role = Role::Reviewer("tests".into());
    let actual = resolve_reviewer(&builtin, &role, &resolve(&builtin, &Role::Builder));
    let expected = resolve_reviewer(&initialized, &role, &resolve(&initialized, &Role::Builder));
    assert_eq!(actual.model, expected.model);
    assert_eq!(builtin.families(), initialized.families());
    for (tier, model, strength) in [
        (Strength::Cheap, "openai/gpt-6-luna", Some(Strength::Cheap)),
        (Strength::Mid, "openai/gpt-6.2-sol", Some(Strength::Mid)),
    ] {
        for cfg in [&builtin, &initialized] {
            let resolution = resolve_fix_reviewer(cfg, tier, &resolve(cfg, &Role::Builder));
            assert_eq!(resolution.model.as_str(), model, "{tier:?}");
            assert_eq!(resolution.strength, strength, "{tier:?}");
        }
    }
    for (role, expected) in [
        (Role::Planner, "anthropic/claude-opus-5.5"),
        (Role::Builder, "anthropic/claude-sonnet-5.5"),
        (
            Role::Reviewer("security".into()),
            "anthropic/claude-sonnet-5.5",
        ),
        (Role::Reviewer("tests".into()), "google/gemini-4-argon"),
        (Role::Reviewer("dismissal".into()), "openai/gpt-6.2-sol"),
        (
            Role::Reviewer("correctness".into()),
            "deepseek/deepseek-v4.1-flash-1214",
        ),
        (
            Role::Reviewer("contract".into()),
            "deepseek/deepseek-v4.1-flash-1214",
        ),
        (Role::Verifier, "deepseek/deepseek-v4.1-flash-1214"),
        (Role::Fixer, "anthropic/claude-sonnet-5.5"),
        (Role::SecondOpinion, "google/gemini-4-argon"),
        (Role::Premortem, "openai/gpt-6.1-terra"),
        (Role::Approver, "openai/gpt-6.2-sol"),
        (Role::Tour, "anthropic/claude-sonnet-5.5"),
    ] {
        assert_eq!(
            resolve(&builtin, &role).model.as_str(),
            expected,
            "{role:?}"
        );
    }
    for id in ["correctness", "contract"] {
        let role = Role::Reviewer(id.into());
        let primary = resolve(&builtin, &role);
        assert_eq!(primary.family, "deepseek", "{id}");
        assert_eq!(
            primary.fallback,
            config::RoleFallback::Model(ModelId::parse("openai/gpt-6.2-sol").unwrap()),
            "{id}"
        );
        for (builder_model, expected) in [
            ("deepseek/another-model", "openai/gpt-6.2-sol"),
            (
                "anthropic/another-model",
                "deepseek/deepseek-v4.1-flash-1214",
            ),
            ("openai/another-model", "deepseek/deepseek-v4.1-flash-1214"),
        ] {
            let mut builder = resolve(&builtin, &Role::Builder);
            builder.model = ModelId::parse(builder_model).unwrap();
            builder.family = builtin.family(&builder.model);
            let reviewer = resolve_reviewer(&builtin, &role, &builder);
            assert_eq!(reviewer.model.as_str(), expected, "{id}, {builder_model}");
            assert_ne!(reviewer.family, builder.family, "{id}, {builder_model}");
        }
    }
    let security = resolve_reviewer(
        &builtin,
        &Role::Reviewer("security".into()),
        &resolve(&builtin, &Role::Builder),
    );
    assert_eq!(security.model.as_str(), "openai/gpt-6.2-sol");
    let legacy = ModelsConfig::from_config_json(Some(
        r#"{"models":{"strengths":{"mid":"acme/team"},"roles":{"reviewer":"globex/team"}}}"#,
    ))
    .unwrap();
    for (role, expected) in [
        (Role::Builder, "acme/team"),
        (Role::Verifier, "acme/team"),
        (Role::Reviewer("tests".into()), "globex/team"),
        (Role::Reviewer("correctness".into()), "globex/team"),
        (Role::Reviewer("contract".into()), "globex/team"),
    ] {
        assert_eq!(resolve(&legacy, &role).model.as_str(), expected, "{role:?}");
    }
}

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
    let generic = ModelsConfig::from_config_json(Some(
        r#"{"models":{"strengths":{"frontier":"acme/f"},"roles":{"reviewer":"frontier"}}}"#,
    ))
    .unwrap();
    let pinned_fix = ModelsConfig::from_config_json(Some(
        r#"{"models":{"roles":{"reviewer.fix":"globex/fix"}}}"#,
    ))
    .unwrap();
    let fix_strength = ModelsConfig::from_config_json(Some(
        r#"{"models":{"strengths":{"frontier":"acme/f"},"roles":{"reviewer.fix":"frontier"}}}"#,
    ))
    .unwrap();
    for (cfg, expected_model, expected_strength) in [
        (&generic, "acme/f", Some(Strength::Frontier)),
        (&pinned_fix, "globex/fix", None),
        (&fix_strength, "acme/f", Some(Strength::Frontier)),
    ] {
        let builder = resolve(cfg, &Role::Builder);
        for tier in [Strength::Cheap, Strength::Mid] {
            let resolution = resolve_fix_reviewer(cfg, tier, &builder);
            assert_eq!(resolution.model.as_str(), expected_model, "{tier:?}");
            assert_eq!(resolution.strength, expected_strength, "{tier:?}");
        }
    }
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
