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
        (
            json!({"command":"git --version","broadTests":"remote"}),
            "test.broadTests",
        ),
        (
            json!({"command":"git --version","broadTests":"ci"}),
            "test.ciChecks",
        ),
        (
            json!({"command":"git --version","ciChecks":["tests"]}),
            "test.ciChecks",
        ),
        (
            json!({"command":"git --version","gitConfig":"global"}),
            "test.gitConfig",
        ),
        (
            json!({"command":"git --version","gitConfig":true}),
            "test.gitConfig",
        ),
        (
            json!({"command":"git --version","broadCommand":"never"}),
            "test.broadCommand",
        ),
        (
            json!({"command":"git --version","broadCommand":true}),
            "test.broadCommand",
        ),
        (
            json!({"command":"git --version","knownBaseFailures":"never"}),
            "test.knownBaseFailures",
        ),
        (
            json!({"command":"git --version","knownBaseFailures":true}),
            "test.knownBaseFailures",
        ),
        (
            json!({"command":"git --version","knownBaseFailures":null}),
            "test.knownBaseFailures",
        ),
        (
            json!({"command":"git --version","onFailure":"never"}),
            "test.onFailure",
        ),
        (
            json!({"command":"git --version","onFailure":true}),
            "test.onFailure",
        ),
        (
            json!({"command":"git --version","onFailure":null}),
            "test.onFailure",
        ),
        (
            json!({"command":"git --version","onFailure":"flag","knownBaseFailures":"ask"}),
            "test.onFailure",
        ),
        (
            json!({"command":"git --version","onFailure":"ask","knownBaseFailures":"warn"}),
            "test.onFailure",
        ),
    ];
    for checks in [
        json!([]),
        json!([""]),
        json!(["tests", "tests"]),
        json!("tests"),
        json!(["line\nbreak"]),
    ] {
        cases.push((
            json!({"command":"git --version","broadTests":"ci","ciChecks":checks}),
            "test.ciChecks",
        ));
    }
    // test.ciOnlyPaths needs broadTests "ci" with ciChecks, and a list of 1 to 64 globs.
    cases.push((
        json!({"command":"git --version","ciOnlyPaths":[".github/**"]}),
        "test.ciOnlyPaths",
    ));
    for paths in [
        json!([]),
        json!(".github/**"),
        json!([5]),
        json!(["/abs"]),
        json!(["a//b"]),
    ] {
        cases.push((
            json!({"command":"git --version","broadTests":"ci","ciChecks":["tests"],"ciOnlyPaths":paths}),
            "test.ciOnlyPaths",
        ));
    }
    for bad in [
        // A templated entry: `{name}` once in each path, as a whole segment with no `**`
        // before it, in the command too, and no name or dependents.
        json!({"paths":["a/{name}/{name}/**"],"command":"x {name}"}),
        json!({"paths":["**/{name}/x"],"command":"x {name}"}),
        json!({"paths":["a/{name}x/**"],"command":"x {name}"}),
        json!({"paths":["a/{name}/**","b/**"],"command":"x {name}"}),
        json!({"paths":["a/{name}/**"],"command":"x"}),
        json!({"paths":["a/{name}/**"],"command":"x {name}","name":"a"}),
        json!({"paths":["a/{name}/**"],"command":"x {name}","dependents":[]}),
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
        let error = test_command(&top, adlc_packs::config::At::Worktree)
            .expect_err("invalid test config must refuse");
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
                "Remove test.scope; test accepts only command, scopes, results, dataFiles, files, budgetSeconds, ownerAfterSeconds, broadTests, ciChecks, ciOnlyPaths, selection, gitConfig, broadCommand, knownBaseFailures and onFailure, then call done."
            );
        }
    }
    use adlc_packs::config::{
        At, KnownBaseFailuresSetting, OnFailureSetting, test_known_base_failures, test_on_failure,
    };
    use serde_json::Value;
    for (value, expected) in [
        (None, KnownBaseFailuresSetting::Warn),
        (Some("warn"), KnownBaseFailuresSetting::Warn),
        (Some("ask"), KnownBaseFailuresSetting::Ask),
    ] {
        let mut test = json!({"command":"git --version"});
        if let Some(value) = value {
            test["knownBaseFailures"] = json!(value);
        }
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({"test":test}).to_string(),
        )
        .unwrap();
        assert_eq!(
            test_known_base_failures(&top, At::Worktree).unwrap(),
            expected,
            "{value:?}"
        );
    }
    // `test.onFailure` and `test.knownBaseFailures`: `"warn"` reads as `flag`, `"ask"` as
    // `ask`, and both keys set to different meanings refuse.
    type Row = (&'static str, Value, Result<OnFailureSetting, &'static str>);
    let rows: [Row; 7] = [
        ("absent", json!({}), Ok(OnFailureSetting::Flag)),
        (
            "onFailure flag",
            json!({"onFailure":"flag"}),
            Ok(OnFailureSetting::Flag),
        ),
        (
            "onFailure ask",
            json!({"onFailure":"ask"}),
            Ok(OnFailureSetting::Ask),
        ),
        (
            "knownBaseFailures warn",
            json!({"knownBaseFailures":"warn"}),
            Ok(OnFailureSetting::Flag),
        ),
        (
            "knownBaseFailures ask",
            json!({"knownBaseFailures":"ask"}),
            Ok(OnFailureSetting::Ask),
        ),
        (
            "both flag",
            json!({"onFailure":"flag","knownBaseFailures":"warn"}),
            Ok(OnFailureSetting::Flag),
        ),
        (
            "both ask",
            json!({"onFailure":"ask","knownBaseFailures":"ask"}),
            Ok(OnFailureSetting::Ask),
        ),
    ];
    for (name, mut fields, expected) in rows {
        fields["command"] = json!("git --version");
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({"test":fields}).to_string(),
        )
        .unwrap();
        assert_eq!(
            test_on_failure(&top, At::Worktree).unwrap(),
            expected.unwrap(),
            "{name}"
        );
    }
    for (name, fields) in [
        (
            "onFailure flag, knownBaseFailures ask",
            json!({"command":"git --version","onFailure":"flag","knownBaseFailures":"ask"}),
        ),
        (
            "onFailure ask, knownBaseFailures warn",
            json!({"command":"git --version","onFailure":"ask","knownBaseFailures":"warn"}),
        ),
    ] {
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({"test":fields}).to_string(),
        )
        .unwrap();
        let error = test_on_failure(&top, At::Worktree).unwrap_err();
        assert!(error.message.contains("disagree"), "{name}: {error}");
        assert!(
            error.next.contains("test.onFailure") && error.next.contains("test.knownBaseFailures"),
            "{name}: {error}"
        );
    }
}

#[test]
fn test_git_config_accepts_isolated_and_user() {
    use adlc_packs::command::GitConfig;
    use adlc_packs::config::{At, test_command, test_git_config};
    use serde_json::json;
    let top = support::scratch("test-git-config");
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    for (value, expected) in [
        (Some("isolated"), GitConfig::Isolated),
        (Some("user"), GitConfig::User),
        (None, GitConfig::Isolated),
    ] {
        let mut test = json!({"command":"git --version"});
        if let Some(value) = value {
            test["gitConfig"] = json!(value);
        }
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({"test":test}).to_string(),
        )
        .unwrap();
        assert!(
            test_command(&top, At::Worktree).unwrap().is_some(),
            "{value:?}"
        );
        assert_eq!(
            test_git_config(&top, At::Worktree).unwrap(),
            expected,
            "{value:?}"
        );
    }
    std::fs::write(
        top.join(".adlc/config.json"),
        json!({"test":{"command":"git --version","gitConfig":"shared"}}).to_string(),
    )
    .unwrap();
    let error = test_git_config(&top, At::Worktree).unwrap_err();
    assert!(error.message.contains("test.gitConfig"), "{error}");
    assert!(
        error.next.contains("isolated") && error.next.contains("user"),
        "{error}"
    );
}

#[test]
fn ci_checks_name_the_checks_only_when_broad_tests_run_in_ci() {
    use adlc_packs::config::ci_checks_from;
    use serde_json::json;
    for (config, expected) in [
        (json!({}), None),
        (json!({"test":{"command":"git --version"}}), None),
        (
            json!({"test":{"command":"git --version","broadTests":"local"}}),
            None,
        ),
        (
            json!({"test":{"command":"git --version","broadTests":"ci","ciChecks":["tests (ubuntu-latest)","tests (windows-latest)"]}}),
            Some(vec!["tests (ubuntu-latest)", "tests (windows-latest)"]),
        ),
    ] {
        let expected = expected.map(|names| names.into_iter().map(String::from).collect());
        assert_eq!(
            ci_checks_from(&config.to_string()).unwrap(),
            expected,
            "{config}"
        );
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
            adlc_packs::config::At::Worktree,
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
    let component =
        json!({"paths":["components/{name}/**"],"command":"rspec components/{name}/spec"});
    let select = |scopes: serde_json::Value, files: &[&str]| {
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({"test":{"command":"full","scopes":scopes}}).to_string(),
        )
        .unwrap();
        select_test_command(
            &top,
            adlc_packs::config::At::Worktree,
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
        // (b) Two entries that each cover the whole change both run, in config order.
        (
            "b",
            json!([gate, {"paths":["crates/**"],"command":"overlap"}]),
            vec!["crates/gate/src/lib.rs"],
            vec!["gate", "overlap"],
        ),
        // (b) Covering entries with one command run it once.
        (
            "b, one command",
            json!([
                {"paths":["crates/**"],"command":"same"},
                other,
                {"paths":["crates/gate/**"],"command":"same"}
            ]),
            vec!["crates/gate/src/lib.rs"],
            vec!["same"],
        ),
        // (t) A templated entry runs once for each value that it captures, in value order.
        (
            "t",
            json!([component]),
            vec![
                "components/user/a.rb",
                "components/cart/b.rb",
                "components/cart/c.rb",
            ],
            vec!["rspec components/cart/spec", "rspec components/user/spec"],
        ),
        // (t) Instances of a templated entry keep its place in config order.
        (
            "t, config order",
            json!([{"paths":["lib/**"],"command":"lib"}, component]),
            vec!["components/cart/b.rb", "lib/x.rb"],
            vec!["lib", "rspec components/cart/spec"],
        ),
        // (t) A value that fails the safe-name check is not captured, so test.command runs.
        (
            "t, unsafe value",
            json!([component]),
            vec!["components/-rf/b.rb"],
            vec!["full"],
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
    ] {
        let selected = select(scopes, &files);
        assert_eq!(selected.commands(), expected, "case ({case})");
        assert_eq!(selected.label(), expected.join(" && "), "case ({case})");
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
fn skipped_test_first_refuses_invalid_scopes() {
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
        support::commit_config(&s.top);
        support::refusal(
            if prepare {
                steps::prepare_without_test_first(&s.ctx())
            } else {
                steps::test_first(&s.ctx())
            },
            "test.scopes",
        );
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
            "rust/check":"git --version"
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
fn config_reads_only_test_command_and_rejects_wrong_shapes() {
    let top = support::scratch("config");
    assert_eq!(
        test_command(&top, adlc_packs::config::At::Worktree).unwrap(),
        None
    );
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    let file = top.join(".adlc/config.json");
    for text in ["{}", r#"{"test":{"command":null}}"#] {
        std::fs::write(&file, text).unwrap();
        assert_eq!(
            test_command(&top, adlc_packs::config::At::Worktree).unwrap(),
            None
        );
    }
    std::fs::write(
        &file,
        r#"{"test":{"command":"cargo test --offline"},"other":true}"#,
    )
    .unwrap();
    assert_eq!(
        test_command(&top, adlc_packs::config::At::Worktree)
            .unwrap()
            .as_deref(),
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
        let error = test_command(&top, adlc_packs::config::At::Worktree).unwrap_err();
        assert!(error.message.contains(".adlc/config.json"));
        assert!(!error.next.is_empty());
        assert_eq!(
            error.next,
            "Set test.command to a nonempty command, such as cargo test --offline, then call done."
        );
    }
}

#[test]
fn test_first_refuses_unknown_static_override() {
    use adlc_packs::steps;
    use serde_json::json;
    if !support::needs_node("test_first_refuses_unknown_static_override", false) {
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
    }
}

fn review_commands(top: &std::path::Path, test: serde_json::Value, files: &[&str]) -> Vec<String> {
    std::fs::write(
        top.join(".adlc/config.json"),
        serde_json::json!({"test":test}).to_string(),
    )
    .unwrap();
    let files: Vec<String> = files.iter().map(|file| (*file).to_owned()).collect();
    let tests =
        adlc_packs::config::select_review_tests(top, adlc_packs::config::At::Worktree, &files)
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
        let error = test_command(&top, adlc_packs::config::At::Worktree)
            .expect_err("invalid dependents must refuse");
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
fn step_budget_defaults_to_1500_s_and_refuses_values_outside_300_to_3600() {
    use adlc_packs::config::{At, step_budget_from};
    use serde_json::json;
    use std::time::Duration;
    for (config, seconds) in [
        (json!({}), 1500),
        (json!({"test":{"command":"git --version"}}), 1500),
        (json!({"test":{"budgetSeconds":300}}), 300),
        (
            json!({"test":{"command":"git --version","budgetSeconds":3600}}),
            3600,
        ),
    ] {
        assert_eq!(
            step_budget_from(&config.to_string()).unwrap(),
            Duration::from_secs(seconds)
        );
    }
    let top = support::scratch("bad-step-budget");
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    for value in [
        json!(299),
        json!(3601),
        json!(0),
        json!(-1),
        json!(600.5),
        json!("600"),
        json!(null),
    ] {
        let config = json!({"test":{"command":"git --version","budgetSeconds":value}});
        let error = step_budget_from(&config.to_string()).unwrap_err();
        assert!(error.message.contains("test.budgetSeconds"), "{error}");
        assert!(error.next.contains("from 300 to 3600"), "{error}");
        // The reader of the test settings refuses the same value.
        std::fs::write(top.join(".adlc/config.json"), config.to_string()).unwrap();
        let error = test_command(&top, At::Worktree).unwrap_err();
        assert!(error.next.contains("from 300 to 3600"), "{error}");
    }
    // test.ownerAfterSeconds: a whole number from 0 to 7200. Absent means the step budget.
    use adlc_packs::config::owner_after_seconds_from;
    for (config, seconds) in [
        (json!({}), 1500),
        (json!({"test":{"command":"git --version"}}), 1500),
        (
            json!({"test":{"command":"git --version","budgetSeconds":600}}),
            600,
        ),
        (
            json!({"test":{"command":"git --version","ownerAfterSeconds":0}}),
            0,
        ),
        (
            json!({"test":{"command":"git --version","ownerAfterSeconds":7200}}),
            7200,
        ),
        (
            json!({"test":{"budgetSeconds":600,"ownerAfterSeconds":30}}),
            30,
        ),
    ] {
        assert_eq!(
            owner_after_seconds_from(&config.to_string()).unwrap(),
            Duration::from_secs(seconds),
            "{config}"
        );
    }
    let top = support::scratch("bad-owner-after");
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    for value in [json!(-1), json!(7201), json!(1.5), json!("10"), json!(null)] {
        let config = json!({"test":{"command":"git --version","ownerAfterSeconds":value}});
        let error = owner_after_seconds_from(&config.to_string()).unwrap_err();
        assert!(error.message.contains("test.ownerAfterSeconds"), "{error}");
        assert!(error.next.contains("from 0 to 7200"), "{error}");
        // The reader of the test settings refuses the same value.
        std::fs::write(top.join(".adlc/config.json"), config.to_string()).unwrap();
        let error = test_command(&top, At::Worktree).unwrap_err();
        assert!(error.message.contains("test.ownerAfterSeconds"), "{error}");
        assert!(error.next.contains("from 0 to 7200"), "{error}");
    }
    // The reader takes the value from the run base only, never from the working tree.
    let top = support::scratch("owner-after-run-base");
    std::fs::write(top.join("README.md"), "base\n").unwrap();
    support::commit(&top);
    let first = support::git(&top, &["rev-parse", "HEAD"]);
    assert_eq!(
        adlc_packs::config::owner_after_seconds(&top, Some(&first)).unwrap(),
        Duration::from_secs(1500)
    );
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    std::fs::write(
        top.join(".adlc/config.json"),
        r#"{"test":{"ownerAfterSeconds":30}}"#,
    )
    .unwrap();
    support::commit(&top);
    let base = support::git(&top, &["rev-parse", "HEAD"]);
    std::fs::write(
        top.join(".adlc/config.json"),
        r#"{"test":{"ownerAfterSeconds":7200}}"#,
    )
    .unwrap();
    assert_eq!(
        adlc_packs::config::owner_after_seconds(&top, Some(&base)).unwrap(),
        Duration::from_secs(30)
    );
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

#[test]
fn mutation_runaway_minutes_come_from_the_config_at_the_run_base() {
    use adlc_packs::{changes, config::mutation_runaway_minutes};
    use serde_json::json;

    let top = support::scratch("mutation-runaway-base");
    let path = top.join(".adlc/config.json");
    let state = top.join(".git/run");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    for (setting, expected) in [
        (None, Ok(None)),
        (Some(json!(0)), Ok(Some(0))),
        (Some(json!(30)), Ok(Some(30))),
        (Some(json!(1440)), Ok(Some(1440))),
        (Some(json!(1441)), Err(())),
        (Some(json!(-1)), Err(())),
        (Some(json!(0.5)), Err(())),
        (Some(json!("30")), Err(())),
    ] {
        let base = match &setting {
            Some(value) => json!({"mutation":{"runawayMinutes":value}}),
            None => json!({}),
        };
        std::fs::write(&path, base.to_string()).unwrap();
        support::commit(&top);
        changes::record_base(&top, &state).unwrap();

        // A later commit and an uncommitted edit must not change the limit.
        std::fs::write(&path, r#"{"mutation":{"runawayMinutes":60}}"#).unwrap();
        support::commit(&top);
        std::fs::write(&path, r#"{"mutation":{"runawayMinutes":120}}"#).unwrap();
        let actual = mutation_runaway_minutes(&top, &state);
        match expected {
            Ok(expected) => assert_eq!(actual.unwrap(), expected, "{base}"),
            Err(()) => {
                let error = actual.unwrap_err();
                let text = format!("{} {}", error.message, error.next);
                for part in ["mutation.runawayMinutes", "default"] {
                    assert!(text.contains(part), "missing {part}: {text}");
                }
                let numbers: Vec<_> = error.next.split(|c: char| !c.is_ascii_digit()).collect();
                assert!(
                    numbers.contains(&"0") && numbers.contains(&"1440"),
                    "{text}"
                );
            }
        }
    }
}

#[test]
fn the_run_reads_its_config_at_the_base_and_a_repaired_command_at_head() {
    use adlc_packs::config::{At, test_command};
    let top = support::scratch("run-config-base");
    let git = |args: &[&str]| {
        let output = adlc_conformance::test_env::git()
            .args(args)
            .current_dir(&top)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    let commit = |config: &str| {
        std::fs::write(top.join(".adlc/config.json"), config).unwrap();
        git(&["add", ".adlc/config.json"]);
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "Config",
        ]);
    };
    git(&["init", "--quiet", "--initial-branch=master"]);
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    let state = top.join(".git/run");
    std::fs::create_dir_all(&state).unwrap();
    for (base, head, worktree, expected) in [
        // The base command counts; a later commit or a worktree edit changes nothing.
        (
            r#"{"test":{"command":"base"}}"#,
            r#"{"test":{"command":"later"}}"#,
            r#"{"test":{"command":"edit"}}"#,
            Some("base"),
        ),
        // Without a command at the base, the command that an older run committed counts.
        (
            "{}",
            r#"{"test":{"command":"repaired"}}"#,
            r#"{"test":{"command":"edit"}}"#,
            Some("repaired"),
        ),
        ("{}", "{}", r#"{"test":{"command":"edit"}}"#, None),
    ] {
        commit(base);
        adlc_packs::changes::record_base(&top, &state).unwrap();
        commit(head);
        std::fs::write(top.join(".adlc/config.json"), worktree).unwrap();
        assert_eq!(
            test_command(&top, At::Run(&state)).unwrap().as_deref(),
            expected,
            "{base} / {head}"
        );
        assert_eq!(
            test_command(&top, At::Worktree).unwrap().as_deref(),
            Some("edit")
        );
    }
}

/// The rules that read the run base (contract §11.1, "Scoped test commands", rule 3, and
/// "Broad tests in CI"): a config change runs `test.command` only when it changes how the
/// tests run, and a CI-only file selects no test command unless a more specific scope path
/// covers it or it is a test or test data. Each row: name, the working-tree `test` change, the changed files, the
/// frozen test files, the commands, the CI-only files, and whether the selection selects
/// nothing.
#[test]
fn run_selection_drops_config_changes_that_keep_tests_and_ci_only_files() {
    use adlc_packs::config::{At, TestSelectionInput, select_review_tests, select_shared};
    use serde_json::{Value, json};
    let top = support::scratch("run-selection-config-ci-only");
    let state = top.join(".git/run");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    let base = json!({"test":{
        "command":"full",
        "broadTests":"ci",
        "ciChecks":["tests"],
        "ciOnlyPaths":[
            ".github/**", "tests/**", "data/**", "Gemfile.lock", "docs/**", "skills/**",
            "src/generated/**", "pkgs/legacy/**"
        ],
        "dataFiles":["data/**/*.jsonl"],
        "scopes":[
            {"paths":["src/**"],"command":"src"},
            {"paths":["docs/**"],"command":"docs"},
            {"paths":[".github/workflows/release.yml"],"command":"release"},
            {"paths":["skills/{name}/**"],"command":"skill-{name}"},
            {"paths":["pkgs/{name}/**"],"command":"pkg-{name}"}
        ]
    }});
    std::fs::write(top.join(".adlc/config.json"), base.to_string()).unwrap();
    support::commit(&top);
    adlc_packs::changes::record_base(&top, &state).unwrap();
    type Row<'a> = (
        &'a str,
        Option<(&'a str, Value)>,
        &'a [&'a str],
        &'a [&'a str],
        &'a [&'a str],
        &'a [&'a str],
        bool,
    );
    let rows: [Row; 15] = [
        (
            "a new scope keeps the tests",
            Some((
                "scopes",
                json!([{"paths":["src/**"],"command":"src"},{"paths":["lib/**"],"command":"lib"}]),
            )),
            &[".adlc/config.json", "src/lib.rs"],
            &[],
            &["src"],
            &[],
            false,
        ),
        (
            "a config change alone that keeps the tests",
            Some(("budgetSeconds", json!(600))),
            &[".adlc/config.json"],
            &[],
            &["full"],
            &[],
            true,
        ),
        (
            "a new test command",
            Some(("command", json!("full --all"))),
            &[".adlc/config.json", "src/lib.rs"],
            &[],
            &["full"],
            &[],
            false,
        ),
        (
            "new result formats",
            Some(("results", json!({"rust":"libtest-json"}))),
            &[".adlc/config.json", "src/lib.rs"],
            &[],
            &["full"],
            &[],
            false,
        ),
        (
            "new test data",
            Some(("dataFiles", json!(["data/**/*.json"]))),
            &[".adlc/config.json", "src/lib.rs"],
            &[],
            &["full"],
            &[],
            false,
        ),
        (
            "another git config",
            Some(("gitConfig", json!("user"))),
            &[".adlc/config.json", "src/lib.rs"],
            &[],
            &["full"],
            &[],
            false,
        ),
        (
            "CI-only files alone",
            None,
            &[".github/workflows/ci.yml", "Gemfile.lock"],
            &[],
            &["full"],
            &[".github/workflows/ci.yml", "Gemfile.lock"],
            true,
        ),
        (
            "a CI-only file beside a scoped file",
            None,
            &[".github/workflows/ci.yml", "src/lib.rs"],
            &[],
            &["src"],
            &[".github/workflows/ci.yml"],
            false,
        ),
        (
            "a changed test and test data stay",
            None,
            &["tests/it.rs", "data/cases.jsonl"],
            &[],
            &["full"],
            &[],
            false,
        ),
        (
            "an equally specific CI-only glob wins over a scope",
            None,
            &["docs/guide.md"],
            &[],
            &["full"],
            &["docs/guide.md"],
            true,
        ),
        (
            "a more specific scope wins inside a broad CI-only glob",
            None,
            &[".github/workflows/release.yml"],
            &[],
            &["release"],
            &[],
            false,
        ),
        (
            "a more specific templated scope wins inside a broad CI-only glob",
            None,
            &["skills/demo/file.ts"],
            &[],
            &["skill-demo"],
            &[],
            false,
        ),
        (
            "a more specific CI-only glob carves a file out of a broad scope",
            None,
            &["src/generated/api.rs"],
            &[],
            &["full"],
            &["src/generated/api.rs"],
            true,
        ),
        (
            "a CI-only glob equal to a templated scope's capture carves the package out",
            None,
            &["pkgs/legacy/lib.rs"],
            &[],
            &["full"],
            &["pkgs/legacy/lib.rs"],
            true,
        ),
        (
            "a frozen test stays",
            None,
            &[".github/workflows/ci.yml"],
            &["tests/it.rs"],
            &["full"],
            &[".github/workflows/ci.yml"],
            false,
        ),
    ];
    for (name, change, changed, frozen, commands, ci_only, nothing) in rows {
        let mut config = base.clone();
        if let Some((key, value)) = change {
            config["test"][key] = value;
        }
        std::fs::write(top.join(".adlc/config.json"), config.to_string()).unwrap();
        let changed: Vec<String> = changed.iter().map(|path| (*path).to_owned()).collect();
        let frozen: Vec<String> = frozen.iter().map(|path| (*path).to_owned()).collect();
        let selected = select_shared(
            &top,
            At::Run(&state),
            &TestSelectionInput {
                changed: &changed,
                frozen: &frozen,
                affected: &[],
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(selected.commands(), commands, "{name}");
        assert_eq!(selected.ci_only, ci_only, "{name}");
        assert_eq!(selected.selects_nothing(), nothing, "{name}");
        let evidence = selected
            .scope_evidence()
            .and_then(|evidence| evidence.get("ciOnly").cloned());
        assert_eq!(
            evidence,
            (!ci_only.is_empty()).then(|| json!(ci_only)),
            "{name}"
        );
        // The review quick rerun follows the same rules.
        if frozen.is_empty() {
            let review = select_review_tests(&top, At::Run(&state), &changed).unwrap();
            match review {
                None => assert!(nothing, "{name}"),
                Some(review) => assert_eq!(review.commands, commands, "{name}"),
            }
        }
    }
}

#[test]
fn core_derived_scopes_cover_pnpm_monorepo_vitest_jest_and_root_affected() {
    use adlc_packs::{
        changes,
        config::{At, select_review_tests, select_test_command},
    };
    use serde_json::json;

    // 1. Synthetic pnpm monorepo (apps/web, apps/admin) with no test.scopes:
    // changing apps/web/src/page.ts selects ONLY apps/web's test command and never apps/admin.
    let mono = support::scratch("derived-pnpm-monorepo");
    std::fs::create_dir_all(mono.join(".adlc")).unwrap();
    std::fs::create_dir_all(mono.join("apps/web/src")).unwrap();
    std::fs::create_dir_all(mono.join("apps/admin/src")).unwrap();
    std::fs::write(
        mono.join("pnpm-workspace.yaml"),
        "packages:\n  - 'apps/*'\n",
    )
    .unwrap();
    std::fs::write(
        mono.join("package.json"),
        json!({"name":"root","private":true,"scripts":{"test":"pnpm -r test","test:affected":"turbo run test --affected"}}).to_string(),
    )
    .unwrap();
    std::fs::write(
        mono.join("apps/web/package.json"),
        json!({"name":"@repo/web","scripts":{"test":"vitest run"}}).to_string(),
    )
    .unwrap();
    std::fs::write(
        mono.join("apps/admin/package.json"),
        json!({"name":"@repo/admin","scripts":{"test":"vitest run"}}).to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(mono.join("apps/notest/src")).unwrap();
    std::fs::write(
        mono.join("apps/notest/package.json"),
        json!({"name":"@repo/notest","scripts":{"build":"tsc"}}).to_string(),
    )
    .unwrap();
    std::fs::write(
        mono.join(".adlc/config.json"),
        json!({"test":{"command":"pnpm -r test"}}).to_string(),
    )
    .unwrap();
    support::commit(&mono);
    let mono_state = mono.join(".git/run");
    std::fs::create_dir_all(&mono_state).unwrap();
    changes::record_base(&mono, &mono_state).unwrap();

    for at in [At::Worktree, At::Run(&mono_state)] {
        let selected = select_test_command(&mono, at, &["apps/web/src/page.ts".into()])
            .unwrap()
            .unwrap();
        assert_eq!(
            selected.commands(),
            ["pnpm --silent --filter @repo/web test"]
        );
        assert!(selected.derived);
        assert!(!selected.label().contains("admin"), "{}", selected.label());
        assert_eq!(
            selected.scope_evidence(),
            Some(json!({
                "command": "pnpm --silent --filter @repo/web test",
                "paths": ["apps/web/**"],
                "derived": true
            }))
        );
        let review = select_review_tests(&mono, at, &["apps/web/src/page.ts".into()])
            .unwrap()
            .unwrap();
        assert!(!review.full);
        assert_eq!(review.commands, ["pnpm --silent --filter @repo/web test"]);

        // Root lockfile change derives `<pm> run test:affected`.
        let lock = select_test_command(&mono, at, &["pnpm-lock.yaml".into()])
            .unwrap()
            .unwrap();
        assert_eq!(lock.commands(), ["pnpm run test:affected"]);
        assert!(lock.derived);

        // Unrelated root files still fall back to test.command.
        for file in ["Cargo.toml", ".github/workflows/ci.yml", "guide.md"] {
            let fallback = select_test_command(&mono, at, &[file.into()])
                .unwrap()
                .unwrap();
            assert_eq!(fallback.commands(), ["pnpm -r test"], "{file}");
            assert!(fallback.paths.is_none(), "{file}");
            assert!(!fallback.derived, "{file}");
            assert_eq!(fallback.uncovered, [file], "{file}");
        }

        // Package files with an uncovered file run test.command, and keep the package entries.
        let web = "pnpm --silent --filter @repo/web test";
        let admin = "pnpm --silent --filter @repo/admin test";
        let package = ["apps/web/src/page.ts", "apps/web/src/form.ts"];
        // Each row: name, extra file, commands, uncovered files, kept entries.
        type Row<'a> = (
            &'a str,
            &'a str,
            &'a [&'a str],
            &'a [&'a str],
            &'a [&'a str],
        );
        let rows: [Row; 6] = [
            (
                "a document",
                "guide.md",
                &["pnpm -r test"],
                &["guide.md"],
                &[web],
            ),
            (
                "an image",
                "assets/shot.png",
                &["pnpm -r test"],
                &["assets/shot.png"],
                &[web],
            ),
            ("run data", ".omo/evidence/run/shot.png", &[web], &[], &[]),
            (
                "a file of another package",
                "apps/admin/src/form.ts",
                &[admin, web],
                &[],
                &[],
            ),
            (
                "a root build file",
                "Cargo.toml",
                &["pnpm -r test"],
                &["Cargo.toml"],
                &[web],
            ),
            (
                "a file of a package without tests",
                "apps/notest/src/util.ts",
                &["pnpm -r test"],
                &["apps/notest/src/util.ts"],
                &[web],
            ),
        ];
        for (row, extra, commands, uncovered, partial) in rows {
            let mut files: Vec<String> = package.iter().map(|file| (*file).to_owned()).collect();
            files.push(extra.to_owned());
            let selected = select_test_command(&mono, at, &files).unwrap().unwrap();
            let mut ran = selected.commands();
            ran.sort_unstable();
            assert_eq!(ran, commands, "{row}");
            assert_eq!(selected.uncovered, uncovered, "{row}");
            let kept: Vec<&str> = selected
                .partial
                .iter()
                .map(|scope| scope.command.as_str())
                .collect();
            assert_eq!(kept, partial, "{row}");
        }
    }

    // 2. Single-package Vitest and Jest repos without test.scopes derive related tests
    // (direct and via plain package.json script, without --bail).
    let rows = [
        (
            "direct vitest",
            "npx vitest run",
            None,
            &["src/math.ts", "src/math.test.ts"][..],
            "npx vitest related src/math.ts src/math.test.ts --run",
        ),
        (
            "npm script vitest",
            "npm test",
            Some(json!({"scripts":{"test":"vitest run"}})),
            &["src/math.ts"][..],
            "npm exec --no -- vitest related src/math.ts --run",
        ),
        (
            "direct jest",
            "npx jest --ci",
            None,
            &["src/math.ts", "src/math.test.ts"][..],
            "npx jest --findRelatedTests src/math.ts src/math.test.ts --ci",
        ),
        (
            "npm script jest",
            "npm test",
            Some(json!({"scripts":{"test":"jest --ci"}})),
            &["src/math.ts"][..],
            "npm test -- --findRelatedTests src/math.ts",
        ),
        (
            "root check:affected fallback",
            "npm test",
            Some(
                json!({"scripts":{"test":"node test.js","check:affected":"turbo run test --affected"}}),
            ),
            &["package-lock.json"][..],
            "npm run check:affected",
        ),
    ];
    for (row, command, pkg, files, expected) in rows {
        let top = support::scratch(&format!("derived-{}", row.replace([' ', ':'], "-")));
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({"test":{"command":command}}).to_string(),
        )
        .unwrap();
        if let Some(pkg) = pkg {
            std::fs::write(top.join("package.json"), pkg.to_string()).unwrap();
        }
        support::commit(&top);
        let state = top.join(".git/run");
        std::fs::create_dir_all(&state).unwrap();
        changes::record_base(&top, &state).unwrap();
        let files: Vec<String> = files.iter().map(|f| (*f).to_owned()).collect();
        for at in [At::Worktree, At::Run(&state)] {
            let selected = select_test_command(&top, at, &files).unwrap().unwrap();
            assert_eq!(selected.commands(), [expected], "{row}");
            assert!(
                !selected.command.contains("--bail"),
                "{row}: {}",
                selected.command
            );
            assert!(selected.derived, "{row}");
        }
    }

    // 3. `test.command` is a root script that runs `turbo run test --affected --only`, so rule
    // 7 derives nothing for it. With `broadTests: "ci"`, when a scope covers part of the
    // change, the other packages run as explicit turbo targets instead of the whole affected
    // set. Any file that maps to no package runs `test.command` as before. ADLC reads no
    // workspace package on Windows.
    if cfg!(windows) {
        return;
    }
    let web = "pnpm --filter @repo/web exec vitest run";
    let admin = "pnpm exec turbo run test --filter=@repo/admin --only";
    let page = "apps/web/src/page.ts";
    let form = "apps/admin/src/form.ts";
    // Each row: name, broadTests, changed files, commands, uncovered files, kept entries.
    type Mixed<'a> = (
        &'a str,
        &'a str,
        &'a [&'a str],
        &'a [&'a str],
        &'a [&'a str],
        &'a [&'a str],
    );
    let rows: [Mixed; 10] = [
        (
            "a CI-only file needs no target",
            "ci",
            &[page, form, ".github/workflows/ci.yml"],
            &[web, admin],
            &[],
            &[],
        ),
        (
            "a file of another package",
            "ci",
            &[page, form],
            &[web, admin],
            &[],
            &[],
        ),
        (
            "files of two other packages",
            "ci",
            &[page, form, "apps/docs/src/intro.ts"],
            &[
                web,
                "pnpm exec turbo run test --filter=@repo/admin --filter=@repo/docs --only",
            ],
            &[],
            &[],
        ),
        (
            "a document needs no target",
            "ci",
            &[page, form, "guide.md"],
            &[web, admin],
            &[],
            &[],
        ),
        (
            "a root file maps to no package",
            "ci",
            &[page, form, "tsconfig.base.json"],
            &["pnpm test"],
            &[form, "tsconfig.base.json"],
            &[web],
        ),
        (
            "a package without the task",
            "ci",
            &[page, "apps/notest/src/util.ts"],
            &["pnpm test"],
            &["apps/notest/src/util.ts"],
            &[web],
        ),
        (
            "no scope covers a file",
            "ci",
            &[form],
            &["pnpm test"],
            &[form],
            &[],
        ),
        (
            "an affected command keeps test.command for a package with no covering scope",
            "local",
            &[form],
            &["pnpm test"],
            &[form],
            &[],
        ),
        (
            "broad tests run locally",
            "local",
            &[page, form],
            &["pnpm test"],
            &[form],
            &[web],
        ),
        (
            "the scope covers every file",
            "ci",
            &[page],
            &[web],
            &[],
            &[],
        ),
    ];
    for (row, broad, files, commands, uncovered, partial) in rows {
        let top = support::scratch(&format!("mixed-{}", row.replace(' ', "-")));
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(top.join("pnpm-workspace.yaml"), "packages:\n  - 'apps/*'\n").unwrap();
        std::fs::write(
            top.join("package.json"),
            json!({"name":"root","private":true,"scripts":{"test":"TURBO_SCM_BASE=origin/main turbo run test --affected --only"}}).to_string(),
        )
        .unwrap();
        for (dir, manifest) in [
            (
                "apps/web",
                json!({"name":"@repo/web","scripts":{"test":"vitest run"}}),
            ),
            (
                "apps/admin",
                json!({"name":"@repo/admin","scripts":{"test":"vitest run"}}),
            ),
            (
                "apps/docs",
                json!({"name":"@repo/docs","scripts":{"test":"jest"}}),
            ),
            (
                "apps/notest",
                json!({"name":"@repo/notest","scripts":{"build":"tsc"}}),
            ),
        ] {
            std::fs::create_dir_all(top.join(dir)).unwrap();
            std::fs::write(top.join(dir).join("package.json"), manifest.to_string()).unwrap();
        }
        let mut test = json!({
            "command": "pnpm test",
            "broadTests": broad,
            "scopes": [{"paths": ["apps/web/**"], "command": web}],
        });
        if broad == "ci" {
            test["ciChecks"] = json!(["tests"]);
            test["ciOnlyPaths"] = json!([".github/**"]);
        }
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({ "test": test }).to_string(),
        )
        .unwrap();
        support::commit(&top);
        let state = top.join(".git/run");
        std::fs::create_dir_all(&state).unwrap();
        changes::record_base(&top, &state).unwrap();
        let files: Vec<String> = files.iter().map(|file| (*file).to_owned()).collect();
        for at in [At::Worktree, At::Run(&state)] {
            let selected = select_test_command(&top, at, &files).unwrap().unwrap();
            let mut ran = selected.commands();
            ran.sort_unstable();
            assert_eq!(ran, commands, "{row}");
            assert_eq!(selected.uncovered, uncovered, "{row}");
            let kept: Vec<&str> = selected
                .partial
                .iter()
                .map(|scope| scope.command.as_str())
                .collect();
            assert_eq!(kept, partial, "{row}");
        }
    }

    // 4. A mixed change with `broadTests: "ci"` and a changed-test runner. When scopes cover
    // part of the change, the uncovered TypeScript/JavaScript files run as a related command
    // instead of the changed runner. A file of another pack or a runner form that ADLC cannot
    // read keeps `test.command`.
    let covered = "src/covered/a.ts";
    let math = "src/other/math.ts";
    let math_test = "src/other/math.test.ts";
    let scope = "npx vitest run src/covered";
    // Each row: name, command, root test script, changed files, commands, uncovered files,
    // kept entries.
    type Changed<'a> = (
        &'a str,
        &'a str,
        Option<&'a str>,
        &'a [&'a str],
        &'a [&'a str],
        &'a [&'a str],
        &'a [&'a str],
    );
    let rows: [Changed; 7] = [
        (
            "direct vitest --changed",
            "npx vitest run --changed",
            None,
            &[covered, math, math_test],
            &[
                scope,
                "npx vitest related src/other/math.ts src/other/math.test.ts --run",
            ],
            &[],
            &[],
        ),
        (
            "direct jest -o",
            "npx jest -o",
            None,
            &[covered, math, math_test],
            &[
                scope,
                "npx jest --findRelatedTests src/other/math.ts src/other/math.test.ts",
            ],
            &[],
            &[],
        ),
        (
            "direct jest --changedSince keeps other options",
            "npx jest --changedSince origin/main --ci",
            None,
            &[covered, math, math_test],
            &[
                scope,
                "npx jest --findRelatedTests src/other/math.ts src/other/math.test.ts --ci",
            ],
            &[],
            &[],
        ),
        (
            "script-wrapped vitest --changed",
            "pnpm test",
            Some("vitest run --changed"),
            &[covered, math, math_test],
            &[
                scope,
                "pnpm exec vitest related src/other/math.ts src/other/math.test.ts --run",
            ],
            &[],
            &[],
        ),
        (
            "an uncovered file of another pack",
            "npx vitest run --changed",
            None,
            &[covered, math, "src/other/main.rs"],
            &["npx vitest run --changed"],
            &[math, "src/other/main.rs"],
            &[scope],
        ),
        (
            "an unreadable runner form",
            "pnpm test",
            Some("vitest run --changed && echo done"),
            &[covered, math, math_test],
            &["pnpm test"],
            &[math, math_test],
            &[scope],
        ),
        (
            "no scope covers a file",
            "npx vitest run --changed",
            None,
            &[math],
            &["npx vitest run --changed"],
            &[math],
            &[],
        ),
    ];
    for (row, command, script, files, commands, uncovered, partial) in rows {
        let top = support::scratch(&format!("changed-mixed-{}", row.replace([' ', '-'], "-")));
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        if let Some(script) = script {
            std::fs::write(
                top.join("package.json"),
                json!({"name":"root","private":true,"scripts":{"test":script}}).to_string(),
            )
            .unwrap();
        }
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({
                "test": {
                    "command": command,
                    "broadTests": "ci",
                    "ciChecks": ["tests"],
                    "scopes": [{"paths": ["src/covered/**"], "command": scope}],
                }
            })
            .to_string(),
        )
        .unwrap();
        support::commit(&top);
        let state = top.join(".git/run");
        std::fs::create_dir_all(&state).unwrap();
        changes::record_base(&top, &state).unwrap();
        let files: Vec<String> = files.iter().map(|file| (*file).to_owned()).collect();
        for at in [At::Worktree, At::Run(&state)] {
            let selected = select_test_command(&top, at, &files).unwrap().unwrap();
            let mut ran = selected.commands();
            ran.sort_unstable();
            let mut expected: Vec<&str> = commands.to_vec();
            expected.sort_unstable();
            assert_eq!(ran, expected, "{row}");
            assert_eq!(selected.uncovered, uncovered, "{row}");
            let kept: Vec<&str> = selected
                .partial
                .iter()
                .map(|scope| scope.command.as_str())
                .collect();
            assert_eq!(kept, partial, "{row}");
        }
    }
}
