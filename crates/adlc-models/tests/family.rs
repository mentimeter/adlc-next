mod support;
use adlc_models::*;

#[test]
fn reviewer_searches_its_own_strength_before_mid() {
    let cfg = ModelsConfig::from_config_json(Some(r#"{"models":{"strengths":{"cheap":["acme/c","initech/c"],"mid":["acme/m","globex/m"]},"roles":{"reviewer":"cheap"}}}"#)).unwrap();
    let reviewer = resolve_reviewer(
        &cfg,
        &Role::Reviewer("tests".into()),
        &resolve(&cfg, &Role::Builder),
    );
    assert_eq!(reviewer.model.as_str(), "initech/c");
    assert!(!reviewer.same_family);
}

#[test]
fn frontier_reviewer_crosses_strengths_for_another_family() {
    let cfg =
        ModelsConfig::from_config_json(Some(r#"{"models":{"roles":{"reviewer":"frontier"}}}"#))
            .unwrap();
    let builder = resolve(&cfg, &Role::Builder);
    let original = resolve(&cfg, &Role::Reviewer("tests".into()));
    let reviewer = resolve_reviewer(&cfg, &original.role, &builder);
    assert_ne!(reviewer.family, builder.family);
    assert!(!reviewer.same_family);
    let note = reviewer.note.unwrap();
    assert!(note.contains(original.model.as_str()), "{note}");
    assert!(note.contains(reviewer.model.as_str()), "{note}");
}

#[test]
fn reviewer_searches_other_strengths_in_order_then_pinned_roles() {
    for (strengths, roles, expected) in [
        (
            json_strengths("globex/frontier", "initech/cheap"),
            "{}",
            "globex/frontier",
        ),
        (
            json_strengths("acme/frontier", "initech/cheap"),
            "{}",
            "initech/cheap",
        ),
        (
            json_strengths("acme/frontier", "acme/cheap"),
            r#"{"judge":"globex/pinned"}"#,
            "globex/pinned",
        ),
    ] {
        let text = format!(r#"{{"models":{{"strengths":{strengths},"roles":{roles}}}}}"#);
        let cfg = ModelsConfig::from_config_json(Some(&text)).unwrap();
        let reviewer = resolve_reviewer(
            &cfg,
            &Role::Reviewer("tests".into()),
            &resolve(&cfg, &Role::Builder),
        );
        assert_eq!(reviewer.model.as_str(), expected);
        assert!(!reviewer.same_family);
    }
}

fn json_strengths(frontier: &str, cheap: &str) -> String {
    serde_json::json!({"mid":"acme/mid","frontier":frontier,"cheap":cheap}).to_string()
}

#[test]
fn role_resolves_to_a_model() {
    let r = resolve(&support::config(), &Role::Judge);
    assert_eq!(r.model.as_str(), "acme/small");
    assert_eq!(r.strength, Some(Strength::Cheap));
    assert_eq!(r.family, "acme");
}

#[test]
fn reviewer_of_builders_family_is_replaced() {
    let cfg = support::config();
    let reviewer = resolve_reviewer(
        &cfg,
        &Role::Reviewer("tests".into()),
        &resolve(&cfg, &Role::Builder),
    );
    assert_eq!(reviewer.model.as_str(), "globex/medium");
    assert!(!reviewer.same_family);
    assert!(reviewer.note.is_some());
    let other = ModelsConfig::from_config_json(Some(
        r#"{"models":{"roles":{"reviewer":"globex/pinned"}}}"#,
    ))
    .unwrap();
    assert_eq!(
        resolve_reviewer(
            &other,
            &Role::Reviewer("tests".into()),
            &resolve(&cfg, &Role::Builder)
        )
        .model
        .as_str(),
        "globex/pinned"
    );
}

#[test]
fn pinned_reviewer_is_replaced_too() {
    let cfg = ModelsConfig::from_config_json(Some(r#"{"models":{"strengths":{"mid":["acme/m","globex/m"]},"roles":{"builder":"acme/pinned","reviewer.tests":"acme/other"}}}"#)).unwrap();
    let r = resolve_reviewer(
        &cfg,
        &Role::Reviewer("tests".into()),
        &resolve(&cfg, &Role::Builder),
    );
    assert_eq!(r.model.as_str(), "globex/m");
    assert!(r.note.is_some());
}

#[test]
fn single_family_keeps_model_and_says_so() {
    let cfg = ModelsConfig::from_config_json(Some(
        r#"{"models":{"strengths":{"cheap":"acme/s","mid":"acme/m","frontier":"acme/f"}}}"#,
    ))
    .unwrap();
    let r = resolve_reviewer(
        &cfg,
        &Role::Reviewer("tests".into()),
        &resolve(&cfg, &Role::Builder),
    );
    assert_eq!(r.model.as_str(), "acme/m");
    assert!(r.same_family);
    assert!(r.note.unwrap().contains("one family"));
}
