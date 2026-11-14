mod support;
use adlc_packs::config::test_command;

#[test]
fn test_scopes_reject_unknown_keys_and_bad_patterns() {
    use serde_json::json;
    let top = support::scratch("bad-test-scopes");
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    let entry = json!({"paths":["src/**"],"command":"git --version"});
    let mut cases = vec![
        (json!({"command":"git --version","scope":[]}), "test.scope"),
        (
            json!({"command":"git --version","scopes":{}}),
            "test.scopes",
        ),
        (
            json!({"command":null,"scopes":[entry.clone()]}),
            "test.command",
        ),
        (json!({"scopes":[entry.clone()]}), "test.command"),
        (json!({"command":5}), "test.command"),
        (json!({"command":"  "}), "test.command"),
    ];
    for bad in [
        json!({"path":["src/**"],"command":"git --version"}),
        json!({"paths":[],"command":"git --version"}),
        json!({"paths":"x","command":"git --version"}),
        json!({"paths":["src/**"],"command":"  "}),
        json!({"paths":["src/**"],"command":5}),
        json!({"paths":["src/**"]}),
        json!({"paths":["src/**"],"command":"git --version","extra":true}),
    ] {
        cases.push((
            json!({"command":"git --version","scopes":[bad]}),
            "test.scopes",
        ));
    }
    for pattern in ["", "/abs", "./x", "a/../b", "a//b", "a\\b", "a:b"] {
        cases.push((json!({"command":"git --version","scopes":[{"paths":[pattern],"command":"git --version"}]}), "test.scopes"));
    }
    for (test, key) in cases {
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({"test":test}).to_string(),
        )
        .unwrap();
        let error = test_command(&top).expect_err("invalid test config must refuse");
        assert!(error.message.contains(".adlc/config.json"), "{error}");
        assert!(error.message.contains(key), "{error}");
        assert!(!error.next.trim().is_empty());
        assert!(
            error.next.contains(key),
            "{}: {}",
            error.message,
            error.next
        );
        if key == "test.scope" {
            assert_eq!(
                error.next,
                "Remove test.scope; test accepts only command and scopes, then call done."
            );
        }
    }
}

#[test]
fn test_scope_selection_needs_one_entry_covering_every_file() {
    use adlc_packs::config::select_test_command;
    use serde_json::json;
    let top = support::scratch("select-test-scope");
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    let gate = json!({"paths":["crates/gate/**"],"command":"gate"});
    let other = json!({"paths":["crates/other/**"],"command":"other"});
    for (scopes, files, expected) in [
        (
            json!([gate, other]),
            vec!["crates/gate/src/lib.rs", "crates/gate/tests/new.rs"],
            "gate",
        ),
        (
            json!([gate, other]),
            vec!["crates/gate/src/lib.rs", "crates/other/src/lib.rs"],
            "full",
        ),
        (
            json!([gate, other]),
            vec!["crates/gate/src/lib.rs", "Cargo.lock"],
            "full",
        ),
        (
            json!([gate, other]),
            vec!["crates/gate/src/lib.rs", ".adlc/changes/T-000/ticket.json"],
            "gate",
        ),
        (
            json!([gate, other]),
            vec![".adlc/changes/T-000/ticket.json"],
            "full",
        ),
        (json!([gate, other]), vec![], "full"),
        (
            json!([gate, other]),
            vec!["crates/gate/src/lib.rs", ".adlc/changes/T/x/deep.json"],
            "full",
        ),
        (
            json!([gate,{"paths":["crates/**"],"command":"overlap"}]),
            vec!["crates/gate/src/lib.rs"],
            "full",
        ),
        (
            json!([gate, other]),
            vec!["crates/gate/src/lib.rs", ".adlc/config.json"],
            "full",
        ),
        (
            json!([{"paths":["**"],"command":"broad"}]),
            vec!["crates/gate/src/lib.rs", ".adlc/config.json"],
            "full",
        ),
        (
            json!([{"paths":[".adlc/**"],"command":"config"}]),
            vec![".adlc/config.json"],
            "full",
        ),
    ] {
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({"test":{"command":"full","scopes":scopes}}).to_string(),
        )
        .unwrap();
        let selected = select_test_command(
            &top,
            &files.into_iter().map(String::from).collect::<Vec<_>>(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(selected.command, expected);
        assert_eq!(
            selected.paths,
            (expected == "gate").then(|| vec!["crates/gate/**".into()])
        );
    }
}

#[test]
fn test_scopes_are_frozen_after_test_first() {
    use adlc_packs::steps;
    use serde_json::json;
    let s =
        support::TypeScriptScenario::new("frozen-test-scope", false, "git --version", json!({}));
    let config = |command| json!({"test":{"command":"git --version","scopes":[{"paths":["src/**"],"command":command}]}});
    std::fs::write(
        s.top.join(".adlc/config.json"),
        config("git --version").to_string(),
    )
    .unwrap();
    assert_eq!(steps::test_first(&s.ctx()), steps::Verdict::Pass);
    std::fs::write(
        s.top.join(".adlc/config.json"),
        config("git --help").to_string(),
    )
    .unwrap();
    support::refusal(steps::build(&s.ctx()), "Frozen test or config");
}

#[test]
fn skipped_test_first_refuses_invalid_scopes_before_freezing() {
    use adlc_packs::steps;
    use serde_json::json;
    for prepare in [false, true] {
        let s = support::TypeScriptScenario::new(
            "bad-skipped-test-scope",
            false,
            "git --version",
            json!({}),
        );
        std::fs::write(s.top.join(".adlc/config.json"), json!({"test":{"command":"git --version","scopes":[{"paths":[],"command":"git --version"}]}}).to_string()).unwrap();
        support::refusal(
            if prepare {
                steps::prepare_without_test_first(&s.ctx())
            } else {
                steps::test_first(&s.ctx())
            },
            "test.scopes",
        );
        assert!(!s.state.join("frozen.json").exists());
    }
}

#[test]
fn passing_static_checks_record_only_replacements_that_ran() {
    use adlc_packs::steps;
    use serde_json::json;
    let s = support::TypeScriptScenario::new(
        "record-replacements",
        false,
        "git --version",
        json!({
            "typescript/typecheck":"git --version",
            "typescript/security-lint":"git --version",
            "rust/format":"git --version"
        }),
    );
    s.spec("git --version", "git --version");
    // A no-op still passes even for code the security lint would reject.
    s.change_source("\nexport function risky() { return eval('1'); }\n");
    s.built();
    assert_eq!(steps::static_checks(&s.ctx()), steps::Verdict::Pass);
    let replaced = steps::replaced_checks(&s.state).unwrap();
    assert_eq!(
        serde_json::to_value(replaced).unwrap(),
        json!([
            {"check":"typescript/typecheck","command":"git --version"},
            {"check":"typescript/security-lint","command":"git --version"}
        ])
    );
    let mut ctx = s.ctx();
    ctx.deadline = std::time::Instant::now();
    support::refusal(steps::static_checks(&ctx), "time budget");
    assert!(!s.state.join("static-checks.json").exists());
    let error = steps::replaced_checks(&s.state).unwrap_err();
    assert_eq!(error.next, "Call done to rerun static checks.");
}

#[test]
fn passing_static_checks_without_overrides_record_an_empty_list() {
    use adlc_packs::steps;
    let s = support::TypeScriptScenario::new(
        "record-no-replacements",
        false,
        "git --version",
        serde_json::json!({}),
    );
    s.spec("git --version", "git --version");
    s.built();
    assert_eq!(steps::static_checks(&s.ctx()), steps::Verdict::Pass);
    assert!(steps::replaced_checks(&s.state).unwrap().is_empty());
    std::fs::write(s.state.join("static-checks.json"), "{").unwrap();
    let error = steps::replaced_checks(&s.state).unwrap_err();
    assert_eq!(error.next, "Call done to rerun static checks.");
}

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
        assert_eq!(
            error.next,
            "Set test.command to a nonempty command, such as cargo test --offline, then call done."
        );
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
            json!({}),
        );
        s.built();
        // Model a run whose invalid override was frozen by an older version.
        // Keep checking static-checks even after test-first validates new runs.
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({"test":{"command":"node --test test/passing.test.ts"},"staticChecks":value})
                .to_string(),
        )
        .unwrap();
        adlc_packs::freeze::freeze(&s.top, &[".adlc/config.json".into()])
            .unwrap()
            .save(&s.top, &s.state)
            .unwrap();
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

#[test]
fn test_first_refuses_unknown_static_override_before_freezing() {
    use adlc_packs::steps;
    use serde_json::json;
    if !support::needs_node(
        "test_first_refuses_unknown_static_override_before_freezing",
        false,
    ) {
        return;
    }
    for required in [false, true] {
        let s = support::TypeScriptScenario::new(
            "unknown-before-freeze",
            required,
            "node --test test/failing.test.ts",
            json!({"typescript/security-lnit":"node --version"}),
        );
        let next = support::refusal(steps::test_first(&s.ctx()), "typescript/security-lnit");
        assert!(next.contains("staticChecks"), "{next}");
        assert!(!s.state.join("frozen.json").exists());
    }
}

fn late_override_scenario() -> support::TypeScriptScenario {
    use adlc_packs::steps;
    use serde_json::json;
    let s = support::TypeScriptScenario::new(
        "late-config",
        false,
        "node --test test/passing.test.ts",
        json!({}),
    );
    std::fs::remove_file(s.top.join(".adlc/config.json")).unwrap();
    assert_eq!(steps::test_first(&s.ctx()), steps::Verdict::Pass);
    let frozen = adlc_packs::freeze::Frozen::load(&s.state).unwrap().unwrap();
    // No config was present, but the accepted ticket must still be frozen.
    assert_eq!(frozen.files.len(), 1);
    assert_eq!(
        frozen.files[0].path,
        format!(".adlc/changes/{}/ticket.json", s.ctx().run)
    );
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":"node --test test/passing.test.ts"},
            "staticChecks":{"typescript/security-lint":"node --version"}})
        .to_string(),
    )
    .unwrap();
    s.change_source("\nexport function risky() { return eval('1'); }\n");
    s
}

#[test]
fn build_refuses_config_created_after_skipped_test_first() {
    if !support::needs_node(
        "build_refuses_config_created_after_skipped_test_first",
        false,
    ) {
        return;
    }
    let s = late_override_scenario();
    let next = support::refusal(adlc_packs::steps::build(&s.ctx()), ".adlc/config.json");
    assert!(next.contains("restart"), "{next}");
    assert!(!s.state.join("built.json").exists());
    assert!(
        !s.state.join("output/build").exists(),
        "refuse before running the new commands"
    );
}

#[test]
fn static_checks_refuse_config_created_after_skipped_test_first() {
    if !support::needs_node(
        "static_checks_refuse_config_created_after_skipped_test_first",
        false,
    ) {
        return;
    }
    let s = late_override_scenario();
    let next = support::refusal(
        adlc_packs::steps::static_checks(&s.ctx()),
        ".adlc/config.json",
    );
    assert!(next.contains("restart"), "{next}");
    assert!(!s.state.join("output/static-checks").exists());
}
