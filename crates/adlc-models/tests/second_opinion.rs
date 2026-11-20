use adlc_models::{ModelsConfig, Role, resolve, resolve_second_opinion};

#[test]
fn pinned_second_opinion_does_not_switch_to_another_family() {
    let cfg = ModelsConfig::from_config_json(Some(r#"{"models":{"strengths":{"mid":"acme/builder","frontier":"third/model"},"roles":{"second-opinion":"globex/pinned"}}}"#)).unwrap();
    let builder = resolve(&cfg, &Role::Builder);
    let second = resolve_second_opinion(&cfg, &builder, &["globex".into()]).unwrap();
    assert_eq!(second.model.as_str(), "globex/pinned");
    assert!(second.strength.is_none());
    assert!(second.note.unwrap().contains("reviewers' family"));

    let cfg = ModelsConfig::from_config_json(Some(r#"{"models":{"strengths":{"mid":"acme/builder","frontier":"third/model"},"roles":{"second-opinion":"acme/pinned"}}}"#)).unwrap();
    let builder = resolve(&cfg, &Role::Builder);
    assert!(
        resolve_second_opinion(&cfg, &builder, &[])
            .unwrap_err()
            .contains("another family")
    );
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
