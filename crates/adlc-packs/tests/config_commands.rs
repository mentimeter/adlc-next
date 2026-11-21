use adlc_packs::config::{check_test_settings, test_commands_from};
use serde_json::{Value, json};

fn refuses(test: Value, field: &str, reason: &str) {
    let text = json!({"test": test}).to_string();
    let error = check_test_settings(&text).expect_err("invalid command must be refused");
    assert!(error.message.contains(".adlc/config.json"), "{error}");
    assert!(error.message.contains(field), "{error}");
    assert!(error.message.contains(reason), "{error}");
    assert!(error.next.contains(".adlc/config.json"), "{error}");
    assert!(error.next.contains(field), "{error}");
    assert!(error.next.contains("script"), "{error}");
    assert!(error.next.contains("done"), "{error}");
    assert!(
        test_commands_from(&text).is_ok(),
        "runtime reads remain lenient"
    );
}

#[test]
fn check_refuses_shell_characters_in_main_command() {
    for character in ['*', '|', '>', '$', '\n'] {
        refuses(
            json!({"command": format!("node test {character}")}),
            "test.command",
            &format!("{character:?}"),
        );
    }
}

#[test]
fn check_refuses_glob_in_any_scoped_command() {
    refuses(
        json!({"command":"node test", "scopes":[
            {"paths":["a/**"],"command":"node a"},
            {"paths":["b/**"],"command":"node b"},
            {"paths":["x/**"],"command":"node --test x/*.test.ts"}
        ]}),
        "test.scopes[2].command",
        "'*'",
    );
}

#[test]
fn check_refuses_unclosed_quote() {
    refuses(
        json!({"command":"node 'unfinished"}),
        "test.command",
        "unclosed",
    );
}

#[test]
fn check_refuses_assignment_only() {
    refuses(
        json!({"command":"MODE=fast OTHER=yes"}),
        "test.command",
        "no program",
    );
}

#[test]
fn check_refuses_empty_quoted_program() {
    refuses(
        json!({"command":"'' argument"}),
        "test.command",
        "no program",
    );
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
