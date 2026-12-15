use adlc_packs::config::{check_test_settings, test_commands_from};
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
        let text = json!({"staticChecks":{"rust/clippy": command}}).to_string();
        let error = check_test_settings(&text).expect_err("invalid override must be refused");
        assert!(error.message.contains(".adlc/config.json"), "{error}");
        assert!(
            error.message.contains("staticChecks.rust/clippy"),
            "{error}"
        );
        assert!(error.message.to_lowercase().contains(reason), "{error}");
        assert!(error.next.contains("staticChecks.rust/clippy"), "{error}");
        assert!(error.next.contains("script"), "{error}");
    }
    let text = json!({"staticChecks":{"rust/clippy": 5}}).to_string();
    let error = check_test_settings(&text).expect_err("a non-string override must be refused");
    assert!(
        error.message.contains("staticChecks.rust/clippy"),
        "{error}"
    );
}

#[test]
fn check_accepts_static_check_overrides_the_runner_accepts() {
    let text = json!({"staticChecks":{
        "typescript/typecheck":"node lint.js {files}",
        "rust/clippy":"cargo clippy -- \"-D warnings\""
    }})
    .to_string();
    assert!(check_test_settings(&text).is_ok());
}
