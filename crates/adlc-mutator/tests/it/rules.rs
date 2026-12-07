use crate::support;
use adlc_mutator::{Input, Mutator};
use serde_json::json;
#[test]
fn load_errors_name_the_rule_and_next_action() {
    let cases = [
        json!({"name":"missing-target","query":"(integer_literal) @other","replacement":"0"}),
        json!({"name":"general","query":"((integer_literal) @target (#set! mode \"x\"))","replacement":"0"}),
        json!({"name":"general-is","query":"((integer_literal) @target (#is? local))","replacement":"0"}),
        json!({"name":"unlisted-text","query":"((integer_literal) @target (#any-eq? @target \"1\"))","replacement":"0"}),
        json!({"name":"regex","query":"(integer_literal) @target","substitute":{"pattern":"[","replacement":"0"}}),
        json!({"name":"group","query":"(integer_literal) @target","substitute":{"pattern":"[0-9]+","replacement":"$1"}}),
        json!({"name":"query","query":"(no_such_node) @target","replacement":"0"}),
        json!({"name":"grammar","query":"(integer_literal) @target","replacement":"0","grammars":["missing.wasm"]}),
        json!({"name":"unknown","query":"(integer_literal) @target","replacement":"0","extra":true}),
    ];
    for case in cases {
        let error = Mutator::load(
            vec![support::grammar("a.wasm", &["**/*.rs"])],
            &support::rules(json!([case])),
        )
        .err()
        .expect("must refuse invalid rule");
        assert!(
            error.message.contains(case["name"].as_str().unwrap()),
            "{error}"
        );
        assert!(!error.next.trim().is_empty());
    }
    let rule = json!({"name":"duplicate","query":"(integer_literal) @target","replacement":"0"});
    let error = Mutator::load(
        vec![support::grammar("a.wasm", &["**/*.rs"])],
        &support::rules(json!([rule, rule])),
    )
    .err()
    .unwrap();
    assert!(error.message.contains("duplicate"));
}
#[test]
fn grammar_scope_first_match_and_unmatched() {
    let mut engine = Mutator::load(vec![support::grammar("first.wasm", &["gen/**/*.rs"]), support::grammar("second.wasm", &["**/*.rs"])], &support::rules(json!([
        {"name":"first","query":"(integer_literal) @target","replacement":"2","grammars":["first.wasm"]},
        {"name":"second","query":"(integer_literal) @target","replacement":"3","grammars":["second.wasm"]}
    ]))).unwrap();
    let inputs = ["gen/a.rs", "src/a.rs", "a.txt"].map(|file| Input {
        file: file.into(),
        bytes: b"fn a() -> u32 { 1 }".to_vec(),
        lines: None,
    });
    let out = engine.generate(inputs.into()).unwrap();
    assert_eq!(out.unmatched, ["a.txt"]);
    assert_eq!(
        out.mutants
            .iter()
            .map(|m| (m.file.as_str(), m.rule.as_str()))
            .collect::<Vec<_>>(),
        [("gen/a.rs", "first"), ("src/a.rs", "second")]
    );
}
#[test]
fn skips_non_utf8_and_broken_sources_and_deduplicates_edits() {
    let mut engine = Mutator::load(
        vec![support::grammar("a.wasm", &["**/*.rs"])],
        &support::rules(json!([
            {"name":"one","query":"(integer_literal) @target","replacement":"2"},
            {"name":"two","query":"(integer_literal) @target","replacement":"2"}
        ])),
    )
    .unwrap();
    let out = engine
        .generate(vec![
            Input {
                file: "a.rs".into(),
                bytes: vec![255],
                lines: None,
            },
            Input {
                file: "b.rs".into(),
                bytes: b"fn (".to_vec(),
                lines: None,
            },
            Input {
                file: "c.rs".into(),
                bytes: b"fn a() -> u32 { 1 }".to_vec(),
                lines: None,
            },
        ])
        .unwrap();
    assert_eq!(out.skipped.len(), 2);
    assert_eq!(out.mutants.len(), 1);
}
