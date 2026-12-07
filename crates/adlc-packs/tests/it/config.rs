use crate::support;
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
                "Remove test.scope; test accepts only command, scopes, results and dataFiles, then call done."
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
        assert!(selected.more.is_empty());
    }
}

#[test]
fn test_scope_selection_covers_a_change_with_several_entries() {
    use adlc_packs::config::select_test_command;
    use serde_json::json;
    let top = support::scratch("select-several-test-scopes");
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    let gate = json!({"paths":["crates/gate/**"],"command":"gate"});
    let other = json!({"paths":["crates/other/**"],"command":"other"});
    let a = json!({"paths":["a/**","shared/**"],"command":"A"});
    let b = json!({"paths":["b/**","shared/**"],"command":"B"});
    let c = json!({"paths":["shared/**"],"command":"C"});
    let a_tie = json!({"paths":["a/**","s/**"],"command":"A"});
    let b_tie = json!({"paths":["b/**","s/**"],"command":"B"});
    let select = |scopes: serde_json::Value, files: &[&str]| {
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({"test":{"command":"full","scopes":scopes}}).to_string(),
        )
        .unwrap();
        select_test_command(
            &top,
            &files.iter().map(|f| f.to_string()).collect::<Vec<_>>(),
        )
        .unwrap()
        .unwrap()
    };
    let gate_and_other = ["crates/gate/src/lib.rs", "crates/other/src/lib.rs"];
    for (case, scopes, files, expected) in [
        // (a) Two entries, each for part of the change.
        (
            "a",
            json!([gate, other]),
            gate_and_other.to_vec(),
            vec!["gate", "other"],
        ),
        // (b) A file without a covering entry selects test.command.
        (
            "b",
            json!([gate, other]),
            [gate_and_other.as_slice(), &["Cargo.lock"]].concat(),
            vec!["full"],
        ),
        // (c) A changed config selects test.command.
        (
            "c",
            json!([gate, other]),
            [gate_and_other.as_slice(), &[".adlc/config.json"]].concat(),
            vec!["full"],
        ),
        // (d) The entry that covers the most uncovered files wins; C is not needed.
        (
            "d",
            json!([a, b, c]),
            vec!["a/x", "b/y", "shared/z"],
            vec!["A", "B"],
        ),
        // (e) On a tie the earlier entry is picked first.
        (
            "e",
            json!([a_tie, b_tie]),
            vec!["s/z", "a/x", "b/y"],
            vec!["A", "B"],
        ),
        // (f) Picks in reverse config order still run in config order.
        (
            "f",
            json!([
                {"paths":["x/**"],"command":"X"},
                {"paths":["y/**","z/**"],"command":"YZ"}
            ]),
            vec!["y/1", "z/1", "x/1"],
            vec!["X", "YZ"],
        ),
        // (h) Run data paths are ignored.
        (
            "h",
            json!([gate, other]),
            [
                gate_and_other.as_slice(),
                &[".adlc/changes/T-000/ticket.json"],
            ]
            .concat(),
            vec!["gate", "other"],
        ),
    ] {
        let selected = select(scopes, &files);
        assert_eq!(selected.commands(), expected, "case ({case})");
        assert_eq!(selected.label(), expected.join(" && "), "case ({case})");
        if expected == ["full"] {
            assert!(selected.paths.is_none(), "case ({case})");
            assert!(selected.more.is_empty(), "case ({case})");
            assert_eq!(selected.scope_evidence(), None, "case ({case})");
        }
    }
    let selected = select(json!([gate, other]), &gate_and_other);
    assert_eq!(selected.command, "gate");
    assert_eq!(selected.paths, Some(vec!["crates/gate/**".to_string()]));
    assert_eq!(selected.more.len(), 1);
    assert_eq!(selected.more[0].command, "other");
    assert_eq!(
        selected.scope_evidence(),
        Some(json!({"scopes":[
            {"command":"gate","paths":["crates/gate/**"]},
            {"command":"other","paths":["crates/other/**"]}
        ]}))
    );
    // (e) A tie whose winner changes the result: the earlier entry A covers 1 and 2,
    // so B finishes the change and C is never needed. A later winner would add C.
    let selected = select(
        json!([
            {"paths":["1","2"],"command":"A"},
            {"paths":["3","4"],"command":"B"},
            {"paths":["2","3"],"command":"C"}
        ]),
        &["1", "2", "3", "4"],
    );
    assert_eq!(selected.commands(), ["A", "B"]);
    // (g) Two selected entries with one command string run it once and keep both entries.
    let selected = select(
        json!([
            {"paths":["crates/gate/**"],"command":"same"},
            {"paths":["crates/other/**"],"command":"same"}
        ]),
        &gate_and_other,
    );
    assert_eq!(selected.commands(), ["same"]);
    assert_eq!(selected.label(), "same");
    assert_eq!(
        selected.scope_evidence(),
        Some(json!({"scopes":[
            {"command":"same","paths":["crates/gate/**"]},
            {"command":"same","paths":["crates/other/**"]}
        ]}))
    );
    // One entry keeps today's evidence shape.
    let selected = select(json!([gate, other]), &["crates/gate/src/lib.rs"]);
    assert_eq!(
        selected.scope_evidence(),
        Some(json!({"command":"gate","paths":["crates/gate/**"]}))
    );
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

fn review_commands(top: &std::path::Path, test: serde_json::Value, files: &[&str]) -> Vec<String> {
    std::fs::write(
        top.join(".adlc/config.json"),
        serde_json::json!({"test":test}).to_string(),
    )
    .unwrap();
    let files: Vec<String> = files.iter().map(|file| (*file).to_owned()).collect();
    let tests = adlc_packs::config::select_review_tests(top, None, &files)
        .unwrap()
        .unwrap();
    assert!(!tests.full);
    tests.commands
}

#[test]
fn review_tests_add_dependents_of_each_covering_scope_transitively() {
    use serde_json::json;
    let top = support::scratch("review-dependents");
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    let scopes = json!([
        {"paths":["app/**"],"command":"app","name":"app"},
        {"paths":["core/**"],"command":"core","name":"core","dependents":["api"]},
        {"paths":["api/**"],"command":"api","name":"api","dependents":["app"]},
        {"paths":["docs/**"],"command":"docs"}
    ]);
    let test = json!({"command":"full","scopes":scopes});
    assert_eq!(
        review_commands(&top, test.clone(), &["core/lib.rs"]),
        ["app", "core", "api"]
    );
    assert_eq!(
        review_commands(&top, test.clone(), &["api/lib.rs"]),
        ["app", "api"]
    );
    assert_eq!(
        review_commands(&top, test.clone(), &["app/lib.rs"]),
        ["app"]
    );
    assert_eq!(review_commands(&top, test, &["docs/a.md"]), ["docs"]);
}

#[test]
fn review_tests_without_dependents_run_only_covering_scopes() {
    use serde_json::json;
    let top = support::scratch("review-no-dependents");
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    let test = json!({"command":"full","scopes":[
        {"paths":["app/**"],"command":"app","name":"app"},
        {"paths":["core/**"],"command":"core","name":"core"}
    ]});
    assert_eq!(review_commands(&top, test, &["core/lib.rs"]), ["core"]);
}

#[test]
fn test_scope_dependents_refuse_unknown_names_repeats_and_cycles() {
    use serde_json::json;
    let top = support::scratch("bad-scope-dependents");
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    let scope = |name: &str, dependents: serde_json::Value| json!({"paths":[format!("{name}/**")],"command":name,"name":name,"dependents":dependents});
    for (scopes, expected) in [
        (json!([scope("a", json!(["missing"]))]), "`missing`"),
        (
            json!([scope("a", json!([])), scope("a", json!([]))]),
            "repeats",
        ),
        (
            json!([{"paths":["a/**"],"command":"a","name":""}]),
            "test.scopes[0].name",
        ),
        (
            json!([{"paths":["a/**"],"command":"a","dependents":"b"}]),
            "test.scopes[0].dependents",
        ),
        (
            json!([{"paths":["a/**"],"command":"a","dependents":[5]}]),
            "test.scopes[0].dependents",
        ),
        (json!([scope("a", json!(["a"]))]), "cycle: `a` -> `a`"),
        (
            json!([
                scope("a", json!(["b"])),
                scope("b", json!(["c"])),
                scope("c", json!(["a"]))
            ]),
            "cycle: `a` -> `b` -> `c` -> `a`",
        ),
    ] {
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({"test":{"command":"full","scopes":scopes}}).to_string(),
        )
        .unwrap();
        let error = test_command(&top).expect_err("invalid dependents must refuse");
        assert!(error.message.contains(".adlc/config.json"), "{error}");
        assert!(error.message.contains(expected), "{error}");
        assert!(error.next.contains("call done"), "{error}");
    }
}

#[test]
fn mutation_workers_default_to_one_and_refuse_values_outside_one_to_eight() {
    use adlc_packs::config::mutation_workers_from;
    use serde_json::json;
    for (config, workers) in [
        (json!({}), 1),
        (json!({"mutation":{}}), 1),
        (json!({"mutation":{"workers":1}}), 1),
        (json!({"mutation":{"workers":4}}), 4),
        (json!({"mutation":{"workers":8}}), 8),
    ] {
        assert_eq!(mutation_workers_from(&config.to_string()).unwrap(), workers);
    }
    for value in [
        json!(0),
        json!(9),
        json!(2.5),
        json!("4"),
        json!(-1),
        json!(null),
    ] {
        let error =
            mutation_workers_from(&json!({"mutation":{"workers":value}}).to_string()).unwrap_err();
        assert!(error.message.contains("mutation.workers"), "{error}");
        assert!(error.next.contains("from 1 to 8"), "{error}");
    }
}

#[test]
fn mutation_workers_can_follow_the_cores() {
    use adlc_packs::config::{auto_workers, cores, mutation_workers_from};
    use serde_json::json;
    // `auto` takes half of the cores that the process may use, from 1 to 8.
    assert_eq!(
        mutation_workers_from(&json!({"mutation":{"workers":"auto"}}).to_string()).unwrap(),
        auto_workers(cores())
    );
    for (cores, workers) in [(1, 1), (2, 1), (3, 1), (4, 2), (8, 4), (16, 8), (64, 8)] {
        assert_eq!(auto_workers(cores), workers, "{cores} cores");
    }
    let error =
        mutation_workers_from(&json!({"mutation":{"workers":"all"}}).to_string()).unwrap_err();
    assert!(error.next.contains("\"auto\""), "{error}");
}

#[test]
fn mutation_workers_come_from_the_config_at_the_run_base() {
    let top = support::scratch("mutation-workers-base");
    std::fs::write(top.join("README.md"), "base\n").unwrap();
    support::commit(&top);
    let first = support::git(&top, &["rev-parse", "HEAD"]);
    assert_eq!(
        adlc_packs::mutation::workers_at_base(&top, &first).unwrap(),
        1
    );
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    std::fs::write(
        top.join(".adlc/config.json"),
        r#"{"mutation":{"workers":3}}"#,
    )
    .unwrap();
    support::commit(&top);
    let base = support::git(&top, &["rev-parse", "HEAD"]);
    // A later change in the working tree cannot raise the run's setting.
    std::fs::write(
        top.join(".adlc/config.json"),
        r#"{"mutation":{"workers":8}}"#,
    )
    .unwrap();
    assert_eq!(
        adlc_packs::mutation::workers_at_base(&top, &base).unwrap(),
        3
    );
}
