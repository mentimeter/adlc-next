use crate::support;

// Only these literal build-protocol tokens are exempt, and only in build.rs.
const BUILD_PROTOCOL_TOKENS: &[&str] = &[
    "cargo:rerun-if-changed",
    "CARGO_MANIFEST_DIR",
    "OUT_DIR",
    "built_in.rs",
];
fn without_build_protocol(source: &str) -> String {
    BUILD_PROTOCOL_TOKENS
        .iter()
        .fold(source.to_owned(), |text, token| text.replace(token, ""))
}

#[test]
fn build_script_uses_plain_build_protocol_tokens() {
    let source =
        std::fs::read_to_string(support::root().join("crates/adlc-pack-model/build.rs")).unwrap();
    for token in BUILD_PROTOCOL_TOKENS {
        assert!(
            source.contains(token),
            "write {token} plainly rather than splitting it to bypass the scan"
        );
    }
}

#[test]
fn build_protocol_exceptions_leave_other_language_words_visible() {
    let protocol = BUILD_PROTOCOL_TOKENS.join(" ");
    assert!(without_build_protocol(&protocol).trim().is_empty());
    for word in [
        "rust",
        "cargo",
        ".rs",
        "typescript",
        "tsx",
        "integer_literal",
        "binary_expression",
    ] {
        let text = without_build_protocol(&format!("{protocol} {word}"));
        assert!(text.contains(word), "do not exempt {word}");
    }
}
#[test]
fn engine_and_pack_loader_have_no_language_specific_code() {
    let mut files = std::fs::read_dir(support::root().join("crates/adlc-mutator/src"))
        .unwrap()
        .map(|f| f.unwrap().path())
        .collect::<Vec<_>>();
    files.extend([
        support::root().join("crates/adlc-packs/src/mutation.rs"),
        support::root().join("crates/adlc-packs/src/mutation/related.rs"),
        support::root().join("crates/adlc-packs/src/mutation/carry.rs"),
        support::root().join("crates/adlc-packs/src/mutation/incremental.rs"),
        support::root().join("crates/adlc-packs/src/mutation/coverage.rs"),
        support::root().join("crates/adlc-packs/src/mutation/switched.rs"),
        support::root().join("crates/adlc-packs/src/mutation/kept_switch.rs"),
        support::root().join("crates/adlc-pack-model/build.rs"),
    ]);
    for file in files {
        let source = std::fs::read_to_string(&file).unwrap();
        let text = if file == support::root().join("crates/adlc-pack-model/build.rs") {
            without_build_protocol(&source)
        } else {
            source
        }
        .to_lowercase();
        for forbidden in [
            "rust",
            "cargo",
            ".rs",
            "typescript",
            "tsx",
            "integer_literal",
            "binary_expression",
            "vitest",
            "jest",
            "npx",
            "node_modules",
            "__mocks__",
        ] {
            assert!(
                !text.contains(forbidden),
                "{} contains {forbidden}",
                file.display()
            );
        }
    }
    let manifest =
        std::fs::read_to_string(support::root().join("crates/adlc-mutator/Cargo.toml")).unwrap();
    assert!(
        !manifest
            .lines()
            .any(|l| l.trim_start().starts_with("tree-sitter-"))
    );
    assert!(
        !std::fs::read_to_string(support::root().join("Cargo.lock"))
            .unwrap()
            .contains("name = \"tree-sitter-rust\"")
    );
}
#[test]
fn fixture_has_exactly_the_expected_38_ids() {
    let expected = [
        "13:8:negate-condition",
        "13:18:gt-to-gte",
        "13:18:gt-to-lt",
        "13:18:gt-to-lte",
        "13:20:integer-plus-one",
        "13:20:integer-minus-one",
        "13:20:integer-to-zero",
        "14:9:remove-early-return",
        "14:16:integer-plus-one",
        "14:16:integer-minus-one",
        "14:16:integer-to-zero",
        "16:19:negate-condition",
        "16:29:gt-to-gte",
        "16:29:gt-to-lt",
        "16:29:gt-to-lte",
        "16:31:integer-plus-one",
        "16:31:integer-minus-one",
        "16:31:integer-to-zero",
        "16:35:integer-plus-one",
        "16:35:integer-minus-one",
        "16:35:integer-to-zero",
        "16:48:integer-plus-one",
        "16:48:integer-minus-one",
        "16:48:integer-to-zero",
        "17:8:negate-identifier-condition",
        "17:23:multiply-to-add",
        "17:23:multiply-to-divide",
        "17:25:integer-plus-one",
        "17:25:integer-minus-one",
        "17:25:integer-to-zero",
        "23:5:remove-not",
        "23:14:and-to-or",
        "23:29:gte-to-gt",
        "23:29:gte-to-lt",
        "23:29:gte-to-lte",
        "23:32:integer-plus-one",
        "23:32:integer-minus-one",
        "23:32:integer-to-zero",
    ]
    .map(|s| format!("src/lib.rs:{s}"));
    let out = support::load().generate(vec![support::input()]).unwrap();
    assert_eq!(
        out.mutants.iter().map(|m| m.id.clone()).collect::<Vec<_>>(),
        expected
    );
}
