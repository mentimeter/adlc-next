use adlc_models::{ModelsConfig, Role, resolve, resolve_second_opinion};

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
