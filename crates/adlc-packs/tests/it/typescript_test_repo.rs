use crate::support;

#[test]
fn typescript_fixture_tests_have_their_declared_outcomes() {
    if !support::needs_node(
        "typescript_fixture_tests_have_their_declared_outcomes",
        false,
    ) {
        return;
    }
    for (test, passes) in [
        ("failing", false),
        ("passing", true),
        ("hollow", true),
        ("strong", true),
    ] {
        let output = std::process::Command::new("node")
            .args(["--test", &format!("test/{test}.test.ts")])
            .current_dir(support::typescript_repo())
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            passes,
            "{test}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn strong_test_catches_a_shipping_mutant_that_hollow_test_survives() {
    if !support::needs_node(
        "strong_test_catches_a_shipping_mutant_that_hollow_test_survives",
        false,
    ) {
        return;
    }
    let s = support::TypeScriptScenario::new(
        "mutant",
        false,
        "node --test test/passing.test.ts",
        serde_json::json!({}),
    );
    let file = s.top.join("src/shipping.ts");
    let source = std::fs::read_to_string(&file)
        .unwrap()
        .replace("weightKg > 2", "weightKg >= 2");
    std::fs::write(file, source).unwrap();
    for (test, passes) in [("hollow", true), ("strong", false)] {
        let output = std::process::Command::new("node")
            .args(["--test", &format!("test/{test}.test.ts")])
            .current_dir(&s.top)
            .output()
            .unwrap();
        assert_eq!(output.status.success(), passes, "{test}: {:?}", output);
    }
}
