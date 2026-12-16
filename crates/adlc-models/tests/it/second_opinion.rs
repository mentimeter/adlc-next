use adlc_models::{ModelsConfig, Role, resolve, resolve_second_opinion};

#[test]
fn second_opinion_uses_original_family_selection_with_a_pin() {
    for pin in ["globex/pinned", "acme/pinned"] {
        let cfg = ModelsConfig::from_config_json(Some(&serde_json::json!({"models":{"strengths":{"mid":"acme/builder","frontier":"third/model"},"roles":{"second-opinion":pin}}}).to_string())).unwrap();
        let builder = resolve(&cfg, &Role::Builder);
        let second = resolve_second_opinion(&cfg, &builder, &["globex".into()]).unwrap();
        assert_eq!(second.model.as_str(), "third/model");
    }
    for (model, fallback, expected) in [
        ("acme/primary", "other/backup", "other/backup"),
        ("other/primary", "acme/backup", "other/primary"),
    ] {
        let cfg = ModelsConfig::from_config_json(Some(&serde_json::json!({"models":{"strengths":{"cheap":"acme/c","mid":"acme/builder","frontier":"acme/f"},"roles":{"second-opinion":{"model":model,"fallback":fallback}}}}).to_string())).unwrap();
        let builder = resolve(&cfg, &Role::Builder);
        let second = resolve_second_opinion(&cfg, &builder, &[]).unwrap();
        assert_eq!(second.model.as_str(), expected);
    }
}

#[test]
fn second_opinion_chooses_third_family_then_falls_back_or_refuses() {
    for (cheap, mid, frontier, expected) in [
        ("third/small", "review/mid", "build/large", Some("third")),
        ("review/small", "review/mid", "build/large", Some("review")),
        ("build/small", "build/mid", "build/large", None),
    ] {
        let cfg = ModelsConfig::from_config_json(Some(
            &serde_json::json!({"models":{
                "strengths":{"cheap":cheap,"mid":mid,"frontier":frontier},
                "roles":{"builder":"frontier"}
            }})
            .to_string(),
        ))
        .unwrap();
        let result =
            resolve_second_opinion(&cfg, &resolve(&cfg, &Role::Builder), &["review".into()]);
        match expected {
            Some(family) => {
                let resolution = result.unwrap();
                assert_eq!(resolution.family, family);
                assert_eq!(resolution.role, Role::SecondOpinion);
                let note = resolution.note.as_deref().unwrap();
                assert!(note.contains("below frontier strength"), "{note}");
                if family == "review" {
                    assert!(note.contains("reviewers' family"));
                }
            }
            None => {
                let error = result.unwrap_err();
                assert!(error.contains("Add another family"), "{error}");
            }
        }
    }
}

#[test]
fn second_opinion_runs_on_another_virtual_alias() {
    let cfg = ModelsConfig::from_config_json(Some(
        r#"{"models":{"strengths":{"cheap":"virt/frontier","mid":"virt/mid","frontier":"virt/frontier"},"virtualFamilies":["virt"]}}"#,
    ))
    .unwrap();
    let builder = resolve(&cfg, &Role::Builder);
    let second = resolve_second_opinion(&cfg, &builder, &["virt/frontier".into()]).unwrap();
    assert_eq!(second.model.as_str(), "virt/frontier");
    assert_eq!(second.family, "virt/frontier");
    assert!(second.note.unwrap().contains("No third family"));
    let without = ModelsConfig::from_config_json(Some(
        r#"{"models":{"strengths":{"cheap":"virt/frontier","mid":"virt/mid","frontier":"virt/frontier"}}}"#,
    ))
    .unwrap();
    let error = resolve_second_opinion(
        &without,
        &resolve(&without, &Role::Builder),
        &["virt".into()],
    )
    .unwrap_err();
    assert!(error.contains("Add another family"), "{error}");
}
