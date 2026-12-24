use adlc_packs::config::{
    TestSelection, check_test_settings, static_checks_from, test_commands_from,
};
use serde_json::{Value, json};

fn refuses(row: &str, test: Value, field: &str, reason: &str) {
    let text = json!({"test": test}).to_string();
    let error = check_test_settings(&text)
        .err()
        .unwrap_or_else(|| panic!("{row}: invalid command must be refused"));
    assert!(
        error.message.contains(".adlc/config.json"),
        "{row}: {error}"
    );
    assert!(error.message.contains(field), "{row}: {error}");
    assert!(error.message.contains(reason), "{row}: {error}");
    assert!(error.next.contains(".adlc/config.json"), "{row}: {error}");
    assert!(error.next.contains(field), "{row}: {error}");
    assert!(error.next.contains("script"), "{row}: {error}");
    assert!(error.next.contains("done"), "{row}: {error}");
    assert!(
        test_commands_from(&text).is_ok(),
        "{row}: runtime reads remain lenient"
    );
}

#[test]
fn check_refuses_invalid_test_commands() {
    for character in ['*', '|', '>', '$', '\n'] {
        refuses(
            &format!("shell character {character:?} in the main command"),
            json!({"command": format!("node test {character}")}),
            "test.command",
            &format!("{character:?}"),
        );
    }
    let rows = [
        (
            "glob in a scoped command",
            json!({"command":"node test", "scopes":[
                {"paths":["a/**"],"command":"node a"},
                {"paths":["b/**"],"command":"node b"},
                {"paths":["x/**"],"command":"node --test x/*.test.ts"}
            ]}),
            "test.scopes[2].command",
            "'*'",
        ),
        (
            "unclosed quote",
            json!({"command":"node 'unfinished"}),
            "test.command",
            "unclosed",
        ),
        (
            "assignments only",
            json!({"command":"MODE=fast OTHER=yes"}),
            "test.command",
            "no program",
        ),
        (
            "empty quoted program",
            json!({"command":"'' argument"}),
            "test.command",
            "no program",
        ),
    ];
    for (row, test, field, reason) in rows {
        refuses(row, test, field, reason);
    }
}

#[test]
fn check_accepts_literal_quoted_characters() {
    let text = json!({"test":{
        "command":"MODE=fast node 'x/*.test.ts' \"literal | value\"",
        "scopes":[{"paths":["x/**"],"command":"node '$HOME'"}]
    }})
    .to_string();
    check_test_settings(&text).unwrap();
    let root = adlc_conformance::fixture::Scratch::temp("selection-config");
    std::fs::create_dir_all(root.join(".adlc")).unwrap();
    for (label, setting, expected) in [
        ("default", None, Some(TestSelection::Auto)),
        ("auto", Some(json!("auto")), Some(TestSelection::Auto)),
        (
            "configured",
            Some(json!("configured")),
            Some(TestSelection::Configured),
        ),
        (
            "related",
            Some(json!("related")),
            Some(TestSelection::Related),
        ),
        ("unknown", Some(json!("other")), None),
        ("null", Some(Value::Null), None),
        ("boolean", Some(json!(true)), None),
    ] {
        let mut test = json!({"command":"cargo test"});
        if let Some(setting) = setting {
            test["selection"] = setting;
        }
        let text = json!({"test":test}).to_string();
        std::fs::write(root.join(".adlc/config.json"), &text).unwrap();
        let result = adlc_packs::config::test_selection(&root, adlc_packs::config::At::Worktree);
        match expected {
            Some(expected) => {
                assert_eq!(result.unwrap(), expected, "{label}");
                check_test_settings(&text).unwrap();
            }
            None => {
                let error = result.unwrap_err();
                assert!(error.message.contains("test.selection"), "{label}: {error}");
                assert!(
                    error.next.contains("auto")
                        && error.next.contains("configured")
                        && error.next.contains("related"),
                    "{label}: {error}"
                );
                assert!(check_test_settings(&text).is_err(), "{label}");
            }
        }
    }
}

#[test]
fn repository_check_reads_the_config_file_and_skips_a_missing_one() {
    let root = adlc_conformance::fixture::Scratch::temp("config-commands");
    std::fs::create_dir_all(root.join(".adlc")).unwrap();
    assert!(adlc_packs::config::check_repo_test_settings(&root).is_ok());
    let config = root.join(".adlc/config.json");
    std::fs::write(
        &config,
        json!({"test":{"command":"node test","scopes":[{"paths":["x/**"],"command":"node --test x/*.test.ts"}]}}).to_string(),
    )
    .unwrap();
    let error = adlc_packs::config::check_repo_test_settings(&root)
        .expect_err("an invalid scoped command in the file must be refused");
    assert!(error.message.contains("test.scopes[0].command"), "{error}");
    std::fs::write(
        &config,
        json!({"test":{"command":"node \"a*b\""}}).to_string(),
    )
    .unwrap();
    assert!(adlc_packs::config::check_repo_test_settings(&root).is_ok());
    // A file that is not JSON is left to the step that runs the test command.
    std::fs::write(&config, "{").unwrap();
    assert!(adlc_packs::config::check_repo_test_settings(&root).is_ok());
}

#[test]
fn check_refuses_static_check_overrides_the_runner_refuses() {
    for (command, reason) in [("cargo clippy *", "'*'"), ("A=1", "no program")] {
        let text = json!({"staticChecks":{"rust/check": command}}).to_string();
        let error = check_test_settings(&text).expect_err("invalid override must be refused");
        assert!(error.message.contains(".adlc/config.json"), "{error}");
        assert!(error.message.contains("staticChecks.rust/check"), "{error}");
        assert!(error.message.to_lowercase().contains(reason), "{error}");
        assert!(error.next.contains("staticChecks.rust/check"), "{error}");
        assert!(error.next.contains("script"), "{error}");
    }
    // Repository checks (contract §11.1, "Repository checks"). Each row: the name, the
    // `repositoryChecks` value, the field and the reason that the message names.
    let owners = |extra: Value| {
        let mut entry = json!({"name":"owners","command":"./check-owners"});
        entry
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        entry
    };
    let rows = [
        ("not a list", json!({}), "repositoryChecks", "list"),
        (
            "an entry that is no object",
            json!(["./check-owners"]),
            "repositoryChecks[0]",
            "object",
        ),
        (
            "no name",
            json!([{"command":"./check-owners"}]),
            "repositoryChecks[0].name",
            "letters",
        ),
        (
            "a name with a space",
            json!([owners(json!({"name":"code owners"}))]),
            "repositoryChecks[0].name",
            "letters",
        ),
        (
            "a repeated name",
            json!([owners(json!({})), owners(json!({}))]),
            "repositoryChecks[1].name",
            "repeats",
        ),
        (
            "an unknown key",
            json!([owners(json!({"path":["docs/**"]}))]),
            "repositoryChecks[0].path",
            "unknown",
        ),
        (
            "no command",
            json!([{"name":"owners"}]),
            "repositoryChecks[0].command",
            "nonempty",
        ),
        (
            "empty paths",
            json!([owners(json!({"paths":[]}))]),
            "repositoryChecks[0].paths",
            "nonempty",
        ),
        (
            "an absolute glob",
            json!([owners(json!({"paths":["/docs/**"]}))]),
            "repositoryChecks[0].paths",
            "",
        ),
        (
            "a shell character in the command",
            json!([owners(json!({"command":"./check-owners *"}))]),
            "repositoryChecks[0].command",
            "'*'",
        ),
        (
            "a kind other than format or lint",
            json!([owners(json!({"kind":"test"}))]),
            "repositoryChecks[0].kind",
            "\"format\" or \"lint\"",
        ),
        (
            "a kind that is no string",
            json!([owners(json!({"kind":1}))]),
            "repositoryChecks[0].kind",
            "\"format\"",
        ),
        (
            "empty covers",
            json!([owners(json!({"covers":[]}))]),
            "repositoryChecks[0].covers",
            "nonempty",
        ),
        (
            "covers that are no list",
            json!([owners(json!({"covers":"rust/check"}))]),
            "repositoryChecks[0].covers",
            "nonempty",
        ),
        (
            "a repeated cover",
            json!([owners(json!({"covers":["rust/check","rust/check"]}))]),
            "repositoryChecks[0].covers",
            "repeats",
        ),
        (
            "a cover of the check itself",
            json!([owners(json!({"covers":["repository/owners"]}))]),
            "repositoryChecks[0].covers",
            "itself",
        ),
        (
            "a malformed cover key",
            json!([owners(json!({"covers":["rust/check/extra"]}))]),
            "repositoryChecks[0].covers",
            "plain",
        ),
        (
            "an unknown pack in a cover",
            json!([owners(json!({"covers":["swift/check"]}))]),
            "repositoryChecks[0].covers",
            "unknown pack",
        ),
        (
            "an unknown repository check in covers",
            json!([owners(json!({"covers":["repository/missing"]}))]),
            "repositoryChecks[0].covers",
            "unknown repository check",
        ),
        (
            "a format check covering a non-format repository check",
            json!([
                owners(json!({"name":"format","kind":"format","covers":["repository/owners"]})),
                {"name":"owners","command":"./check-owners"}
            ]),
            "repositoryChecks[0].covers",
            "format check",
        ),
        (
            "a non-format check covering a format repository check",
            json!([
                {"name":"format","kind":"format","command":"npx prettier --check {files}"},
                owners(json!({"covers":["repository/format"]}))
            ]),
            "repositoryChecks[1].covers",
            "non-format check",
        ),
        (
            "a cover cycle",
            json!([
                {"name":"a","command":"./a","covers":["repository/b"]},
                {"name":"b","command":"./b","covers":["repository/a"]}
            ]),
            "repositoryChecks[1].covers",
            "cycle",
        ),
        (
            "an unknown pack check in covers",
            json!([owners(json!({"covers":["rust/missing"]}))]),
            "repositoryChecks[0].covers",
            "names no check",
        ),
        (
            "a cover of an in-process adlc-lint check",
            json!([owners(json!({"covers":["rust/security-lint"]}))]),
            "repositoryChecks[0].covers",
            "adlc-lint",
        ),
        (
            "a format check covering a non-format pack check",
            json!([owners(
                json!({"name":"format","kind":"format","covers":["rust/check"]})
            )]),
            "repositoryChecks[0].covers",
            "format check",
        ),
    ];
    for (row, checks, field, reason) in rows {
        let text = json!({"repositoryChecks": checks}).to_string();
        let error = check_test_settings(&text)
            .err()
            .unwrap_or_else(|| panic!("{row}: an invalid entry must be refused"));
        assert!(
            error.message.contains(".adlc/config.json"),
            "{row}: {error}"
        );
        assert!(error.message.contains(field), "{row}: {error}");
        assert!(
            error.message.to_lowercase().contains(reason),
            "{row}: {error}"
        );
        assert!(error.next.contains("repositoryChecks"), "{row}: {error}");
        assert!(error.next.contains("done"), "{row}: {error}");
    }
    // A non-format check cannot cover a format pack check, while a format check can cover a
    // format pack check. No built-in pack has a format check, so mark one as format.
    let mut packed = adlc_packs::manifest::builtin().unwrap().to_vec();
    packed
        .iter_mut()
        .find(|pack| pack.id == "rust")
        .unwrap()
        .static_checks
        .iter_mut()
        .find(|check| check.id == "check")
        .unwrap()
        .format = true;
    let lint = adlc_packs::config::repository_checks_from(
        &json!({"repositoryChecks":[owners(json!({"covers":["rust/check"]}))]}).to_string(),
    )
    .unwrap();
    let error = adlc_packs::config::validate_repository_covers(&lint, &packed)
        .expect_err("a non-format check covering a format pack check must be refused");
    assert!(
        error.message.contains("repositoryChecks[0].covers")
            && error.message.contains("non-format check")
            && error.message.contains("is a format check"),
        "{error}"
    );
    let format = adlc_packs::config::repository_checks_from(
        &json!({"repositoryChecks":[owners(json!({"kind":"format","covers":["rust/check"]}))]})
            .to_string(),
    )
    .unwrap();
    assert!(adlc_packs::config::validate_repository_covers(&format, &packed).is_ok());
    let text = json!({"staticChecks":{"rust/check": 5}}).to_string();
    let error = check_test_settings(&text).expect_err("a non-string override must be refused");
    assert!(error.message.contains("staticChecks.rust/check"), "{error}");
}

#[test]
fn check_accepts_static_check_overrides_the_runner_accepts() {
    let text = json!({"staticChecks":{
        "typescript/typecheck":"node lint.js {files}",
        "rust/check":"cargo check --offline"
    },"repositoryChecks":[
        {"name":"owners","command":"./check-owners {files}","paths":["docs/**",".github/CODEOWNERS"],"covers":["rust/check","repository/lint"]},
        {"name":"links_2","command":"node scripts/links.js","covers":["typescript/typecheck"]},
        {"name":"format","kind":"format","command":"npx prettier --check {files}","paths":["**/*.ts"]},
        {"name":"lint","kind":"lint","command":"npx eslint {files}","paths":["**/*.ts"],"covers":["rust/check"]},
        {"name":"format-copy","kind":"format","command":"npx prettier --check {files}","paths":["**/*.ts"],"covers":["repository/format"]}
    ]})
    .to_string();
    assert!(check_test_settings(&text).is_ok());
    // Each entry keeps the kind that it names, and an entry without `kind` has none.
    let checks = adlc_packs::config::repository_checks_from(&text).unwrap();
    let kinds: Vec<Option<&str>> = checks
        .iter()
        .map(|check| {
            check
                .kind
                .map(adlc_packs::config::RepositoryCheckKind::as_str)
        })
        .collect();
    assert_eq!(
        kinds,
        [None, None, Some("format"), Some("lint"), Some("format")]
    );
    let covers: Vec<Vec<&str>> = checks
        .iter()
        .map(|check| check.covers.iter().map(String::as_str).collect())
        .collect();
    assert_eq!(
        covers,
        [
            vec!["rust/check", "repository/lint"],
            vec!["typescript/typecheck"],
            Vec::new(),
            vec!["rust/check"],
            vec!["repository/format"]
        ]
    );
}

#[test]
fn retired_static_check_keys_name_the_move_to_repository_checks() {
    let packs = adlc_packs::manifest::builtin().unwrap();
    for (key, entry) in [
        ("rust/format", "with \"kind\": \"format\""),
        ("rust/clippy", "without kind"),
        ("ruby/rubocop", "with \"kind\": \"lint\""),
        ("python/ruff-format", "with \"kind\": \"format\""),
        ("python/ruff-check", "with \"kind\": \"lint\""),
    ] {
        let text = json!({"staticChecks": {key: "git --version"}}).to_string();
        let error = static_checks_from(&text, packs).expect_err("a retired key must be refused");
        assert!(
            error
                .message
                .contains(&format!("`{key}` is no longer a pack check")),
            "{key}: {error}"
        );
        assert!(
            error.message.contains(&format!(
                "Add the command to repositoryChecks {entry}, then remove the staticChecks key."
            )),
            "{key}: {error}"
        );
    }
}
