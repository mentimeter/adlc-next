mod support;
use adlc_packs::config::test_command;

#[test]
fn config_reads_only_test_command_and_rejects_wrong_shapes() {
    let top = support::scratch("config");
    assert_eq!(test_command(&top).unwrap(), None);
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    let file = top.join(".adlc/config.json");
    for text in ["{}", r#"{"test":{"command":null}}"#] {
        std::fs::write(&file, text).unwrap();
        assert_eq!(test_command(&top).unwrap(), None);
    }
    std::fs::write(
        &file,
        r#"{"test":{"command":"cargo test --offline"},"other":true}"#,
    )
    .unwrap();
    assert_eq!(
        test_command(&top).unwrap().as_deref(),
        Some("cargo test --offline")
    );
    for text in [
        "[]",
        "{",
        r#"{"test":1}"#,
        r#"{"test":{"command":5}}"#,
        r#"{"test":{"command":"  "}}"#,
    ] {
        std::fs::write(&file, text).unwrap();
        let error = test_command(&top).unwrap_err();
        assert!(error.message.contains(".adlc/config.json"));
        assert!(!error.next.is_empty());
    }
}

#[test]
fn static_check_overrides_reject_unknown_keys_and_invalid_shapes() {
    use adlc_packs::steps;
    use serde_json::json;
    if !support::needs_node(
        "static_check_overrides_reject_unknown_keys_and_invalid_shapes",
        false,
    ) {
        return;
    }
    for (value, expected) in [
        (
            json!({"typescript/unknown":"node --version"}),
            "typescript/unknown",
        ),
        (
            json!({"unknown/typecheck":"node --version"}),
            "unknown/typecheck",
        ),
        (json!([]), "staticChecks"),
        (json!({"rust/format":null}), "rust/format"),
        (json!({"rust/format":"  "}), "rust/format"),
        (json!({"rust/format":42}), "rust/format"),
    ] {
        let s = support::TypeScriptScenario::new(
            "bad-override",
            false,
            "node --test test/passing.test.ts",
            value,
        );
        s.built();
        support::refusal(steps::static_checks(&s.ctx()), expected);
    }
}

#[test]
fn static_check_overrides_are_frozen_after_test_first() {
    use adlc_packs::steps;
    use serde_json::json;
    if !support::needs_node("static_check_overrides_are_frozen_after_test_first", false) {
        return;
    }
    let s = support::TypeScriptScenario::new(
        "frozen-override",
        false,
        "node --test test/passing.test.ts",
        json!({"rust/format":"node --version"}),
    );
    assert_eq!(steps::test_first(&s.ctx()), steps::Verdict::Pass);
    std::fs::write(s.top.join(".adlc/config.json"), json!({"test":{"command":"node --test test/passing.test.ts"},"staticChecks":{"rust/format":"node --help"}}).to_string()).unwrap();
    support::refusal(steps::build(&s.ctx()), "Frozen test or config");
}
