mod support;
use adlc_models::*;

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
