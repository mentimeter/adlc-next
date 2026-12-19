use crate::support;
use adlc_models::*;

#[test]
fn reviewer_replacement_uses_source_strength_and_effort() {
    for (source, pinned, expected_model, expected_strength, expected_effort) in [
        (
            "frontier",
            None,
            "globex/f",
            Some(Strength::Frontier),
            Some("high"),
        ),
        (
            "cheap",
            None,
            "globex/c",
            Some(Strength::Cheap),
            Some("low"),
        ),
        ("pinned", Some("high"), "globex/p", None, Some("high")),
        ("pinned", None, "globex/p", None, None),
    ] {
        let mut root = serde_json::json!({"models":{"strengths":{"mid":"acme/m","frontier":"acme/f","cheap":"acme/c"},"roles":{"reviewer":{"strength":"mid","effort":"stale"}},"effort":{"mid":"medium","frontier":"high","cheap":"low"}}});
        if source == "pinned" {
            root["models"]["roles"]["judge"] = serde_json::json!({"model":expected_model});
            if let Some(effort) = pinned {
                root["models"]["roles"]["judge"]["effort"] = serde_json::json!(effort);
            }
        } else {
            root["models"]["strengths"][source] = serde_json::json!(expected_model);
        }
        let cfg = ModelsConfig::from_config_json(Some(&root.to_string())).unwrap();
        let reviewer = resolve_reviewer(
            &cfg,
            &Role::Reviewer("tests".into()),
            &resolve(&cfg, &Role::Builder),
        );
        assert_eq!(reviewer.model.as_str(), expected_model);
        assert_eq!(reviewer.strength, expected_strength);
        assert_eq!(reviewer.effort.as_deref(), expected_effort);
    }
}

#[test]
fn pinned_reviewer_default_keeps_its_model_and_effort() {
    let cfg = ModelsConfig::from_config_json(Some(r#"{"models":{"strengths":{"mid":["acme/m","globex/m"]},"roles":{"builder":"acme/b","reviewer":{"model":"acme/r","effort":"stale"}},"effort":{"mid":"medium"}}}"#)).unwrap();
    let reviewer = resolve_reviewer(
        &cfg,
        &Role::Reviewer("tests".into()),
        &resolve(&cfg, &Role::Builder),
    );
    assert_eq!(reviewer.model.as_str(), "acme/r");
    assert_eq!(reviewer.strength, None);
    assert_eq!(reviewer.effort.as_deref(), Some("stale"));
    assert_eq!(reviewer.timeout, Strength::Mid.timeout());
    assert!(reviewer.same_family);
    let note = reviewer.note.unwrap();
    for expected in [
        "Kept pinned acme/r",
        "family (acme)",
        "pin a model from another family",
        "use a strength",
    ] {
        assert!(note.contains(expected), "{note}");
    }
}

#[test]
fn same_strength_replacement_keeps_role_effort_override() {
    let cfg = ModelsConfig::from_config_json(Some(r#"{"models":{"strengths":{"mid":["acme/m","globex/m"]},"roles":{"reviewer":{"strength":"mid","effort":"high"}},"effort":{"mid":"medium"}}}"#)).unwrap();
    let reviewer = resolve_reviewer(
        &cfg,
        &Role::Reviewer("tests".into()),
        &resolve(&cfg, &Role::Builder),
    );
    assert_eq!(reviewer.strength, Some(Strength::Mid));
    assert_eq!(reviewer.effort.as_deref(), Some("high"));
}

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
        ModelsConfig::from_config_json(Some(r#"{"models":{"strengths":{"mid":["acme/a","globex/b"],"frontier":"acme/f"},"roles":{"reviewer":"frontier"}}}"#))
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
fn pinned_reviewer_keeps_pin_with_a_family_advisory() {
    let cfg = ModelsConfig::from_config_json(Some(r#"{"models":{"strengths":{"mid":["acme/m","globex/m"]},"roles":{"builder":"acme/pinned","reviewer.tests":"acme/other"}}}"#)).unwrap();
    let r = resolve_reviewer(
        &cfg,
        &Role::Reviewer("tests".into()),
        &resolve(&cfg, &Role::Builder),
    );
    assert_eq!(r.model.as_str(), "acme/other");
    assert_eq!(r.strength, None);
    assert_eq!(r.effort, None);
    assert_eq!(r.family, "acme");
    assert!(r.same_family);
    let note = r.note.unwrap();
    for expected in [
        "Kept pinned acme/other",
        "family (acme)",
        "pin a model from another family",
        "use a strength",
    ] {
        assert!(note.contains(expected), "{note}");
    }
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
    for (primary, fallback, expected) in [
        ("acme/primary", "globex/backup", "globex/backup"),
        ("globex/primary", "acme/backup", "globex/primary"),
        ("globex/primary", "initech/backup", "globex/primary"),
    ] {
        let cfg = ModelsConfig::from_config_json(Some(&serde_json::json!({"models":{"roles":{"builder":"acme/builder","reviewer.tests":{"model":primary,"fallback":fallback}}}}).to_string())).unwrap();
        let builder = resolve(&cfg, &Role::Builder);
        let review = resolve_reviewer(&cfg, &Role::Reviewer("tests".into()), &builder);
        assert_eq!(review.model.as_str(), expected);
        let candidates = call::fallback_candidates(&cfg, &review, Some(&builder.family), &[]);
        assert!(
            candidates
                .iter()
                .all(|candidate| candidate.family != builder.family)
        );
    }
}

#[test]
fn single_family_pinned_reviewer_keeps_the_existing_note() {
    let cfg = ModelsConfig::from_config_json(Some(r#"{"models":{"strengths":{"cheap":"acme/s","mid":"acme/m","frontier":"acme/f"},"roles":{"reviewer.tests":{"model":"acme/pinned","effort":"high"}}}}"#)).unwrap();
    let reviewer = resolve_reviewer(
        &cfg,
        &Role::Reviewer("tests".into()),
        &resolve(&cfg, &Role::Builder),
    );
    assert_eq!(reviewer.model.as_str(), "acme/pinned");
    assert_eq!(reviewer.strength, None);
    assert_eq!(reviewer.effort.as_deref(), Some("high"));
    assert!(reviewer.same_family);
    let note = reviewer.note.unwrap();
    assert!(note.contains("Only one family"), "{note}");
    assert!(!note.contains("Kept pinned"), "{note}");
}

fn virtual_config(extra: serde_json::Value) -> ModelsConfig {
    let mut root = serde_json::json!({"models":{
        "strengths":{"cheap":"virt/frontier","mid":"virt/mid","frontier":"virt/frontier"},
        "virtualFamilies":["virt"]
    }});
    if let serde_json::Value::Object(extra) = extra {
        for (key, value) in extra {
            root["models"][key] = value;
        }
    }
    ModelsConfig::from_config_json(Some(&root.to_string())).unwrap()
}

#[test]
fn each_virtual_alias_is_its_own_family() {
    let cfg = virtual_config(serde_json::json!({}));
    let mid = ModelId::parse("virt/mid").unwrap();
    assert_eq!(cfg.family(&mid), "virt/mid");
    assert_eq!(cfg.family_of("virt/frontier"), "virt/frontier");
    assert_eq!(cfg.family_of("acme/m"), "acme");
    assert!(cfg.is_virtual("virt/mid"));
    assert!(!cfg.is_virtual("acme/m"));
    assert!(!cfg.is_virtual("virt"));
    assert_eq!(cfg.families().len(), 2);
    // The prefix rule itself does not change.
    assert_eq!(mid.family(), "virt");
}

#[test]
fn unpinned_reviewer_moves_to_another_virtual_alias() {
    let cfg = virtual_config(serde_json::json!({}));
    let builder = resolve(&cfg, &Role::Builder);
    assert_eq!(builder.family, "virt/mid");
    let reviewer = resolve_reviewer(&cfg, &Role::Reviewer("tests".into()), &builder);
    assert_eq!(reviewer.model.as_str(), "virt/frontier");
    assert_eq!(reviewer.family, "virt/frontier");
    assert!(!reviewer.same_family);
    assert!(reviewer.note.unwrap().contains("another model family"));
}

#[test]
fn the_same_virtual_alias_stays_the_same_family() {
    let cfg = virtual_config(serde_json::json!({"roles":{"reviewer.tests":"virt/mid"}}));
    let reviewer = resolve_reviewer(
        &cfg,
        &Role::Reviewer("tests".into()),
        &resolve(&cfg, &Role::Builder),
    );
    assert_eq!(reviewer.model.as_str(), "virt/mid");
    assert!(reviewer.same_family);
    assert!(reviewer.note.unwrap().contains("Kept pinned virt/mid"));
}

#[test]
fn without_virtual_families_aliases_share_one_family() {
    let cfg = ModelsConfig::from_config_json(Some(
        r#"{"models":{"strengths":{"cheap":"virt/frontier","mid":"virt/mid","frontier":"virt/frontier"}}}"#,
    ))
    .unwrap();
    let reviewer = resolve_reviewer(
        &cfg,
        &Role::Reviewer("tests".into()),
        &resolve(&cfg, &Role::Builder),
    );
    assert_eq!(reviewer.model.as_str(), "virt/mid");
    assert!(reviewer.same_family);
    assert!(reviewer.note.unwrap().contains("Only one family"));
}

#[test]
fn unused_virtual_prefixes_are_listed() {
    let cfg = virtual_config(serde_json::json!({"virtualFamilies":["virt","spare"]}));
    assert_eq!(cfg.unused_virtual_families(), ["spare"]);
    let fallback = ModelsConfig::from_config_json(Some(r#"{"models":{"virtualFamilies":["spare"],"roles":{"reviewer.tests":{"model":"acme/a","fallback":"spare/b"}}}}"#)).unwrap();
    assert!(fallback.unused_virtual_families().is_empty());
    assert!(fallback.families().contains("spare/b"));
    assert!(
        virtual_config(serde_json::json!({}))
            .unused_virtual_families()
            .is_empty()
    );
}

#[test]
fn invalid_virtual_families_are_refused() {
    for value in [
        serde_json::json!("virt"),
        serde_json::json!(["virt/mid"]),
        serde_json::json!([""]),
        serde_json::json!(["a b"]),
        serde_json::json!([1]),
    ] {
        let text = serde_json::json!({"models":{"virtualFamilies":value}}).to_string();
        let error = ModelsConfig::from_config_json(Some(&text))
            .unwrap_err()
            .to_string();
        assert!(error.contains("models.virtualFamilies"), "{error}");
    }
    assert!(
        ModelsConfig::from_config_json(Some(r#"{"models":{"virtualFamilies":[]}}"#))
            .unwrap()
            .unused_virtual_families()
            .is_empty()
    );
}

#[test]
fn run_models_set_work_roles_and_reviewers_follow_the_run_builder() {
    // The reviewer's first mid model shares the family of the configured builder, so it moves
    // to globex. A run builder from globex keeps the reviewer on acme.
    let cfg = ModelsConfig::from_config_json(Some(r#"{"models":{"strengths":{"cheap":"acme/c","mid":["acme/m","globex/m"],"frontier":"acme/f"},"roles":{"builder":"acme/b","reviewer":{"strength":"mid"}}}}"#)).unwrap();
    for (run, role, expected) in [
        (vec![], Role::Builder, "acme/b"),
        (vec![("builder", "globex/x")], Role::Builder, "globex/x"),
        (vec![("builder", "globex/x")], Role::Planner, "acme/f"),
        (vec![("planner", "globex/x")], Role::Planner, "globex/x"),
        (vec![("fixer", "globex/x")], Role::Fixer, "globex/x"),
        (vec![("builder", "globex/x")], Role::Fixer, "acme/m"),
        // Only work roles take a run model.
        (vec![("judge", "globex/x")], Role::Judge, "acme/c"),
        (vec![], Role::Reviewer("tests".into()), "globex/m"),
        (
            vec![("builder", "globex/x")],
            Role::Reviewer("tests".into()),
            "acme/m",
        ),
    ] {
        let run: std::collections::BTreeMap<String, String> = run
            .into_iter()
            .map(|(role, id)| (role.to_string(), id.to_string()))
            .collect();
        let builder = resolve_for_run(&cfg, &Role::Builder, &run);
        let got = if matches!(role, Role::Reviewer(_)) {
            resolve_reviewer(&cfg, &role, &builder)
        } else {
            resolve_for_run(&cfg, &role, &run)
        };
        assert_eq!(got.model.as_str(), expected, "{run:?} {role:?}");
    }
}
