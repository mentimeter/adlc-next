//! One file with many mutants, each behind a switch (contract, "Mutation: switched build").
use crate::support;
use adlc_mutator::{Grammar, Input, Mutator, SwitchVars};
use serde_json::json;

const VARS: SwitchVars = SwitchVars {
    name: "NAME",
    dir: "/state",
};

/// Rules with short templates, so the switched text can be read.
fn engine() -> Mutator {
    let rules = json!({
        "schema": "adlc.rules/1",
        "code": "[ (block (let_declaration) @code) (block (expression_statement) @code) (block (_expression) @code .) ] (let_declaration alternative: (block) @noswitch)",
        "switch": {
            "value": "pick({name}, {id}, { {mutated} }, { {original} })",
            "step": "if on(\"{dir}\", {id}) { {mutated} } else { {original} }"
        },
        "rules": [
            {"name":"lt-to-lte","query":"(binary_expression operator: \"<\" @target) @wrap","replacement":"<=","switch":"value"},
            {"name":"lt-to-gt","query":"(binary_expression operator: \"<\" @target) @wrap","replacement":">","switch":"value"},
            {"name":"add-to-subtract","query":"(binary_expression operator: \"+\" @target) @wrap","replacement":"-","switch":"value"},
            {"name":"number-to-zero","query":"(integer_literal) @target @wrap","replacement":"0","switch":"value"},
            {"name":"remove-statement","query":"(expression_statement (call_expression) \";\") @target @wrap","replacement":"","switch":"step"},
            {"name":"no-template","query":"(binary_expression operator: \"-\" @target)","replacement":"+"}
        ]
    });
    Mutator::load(
        vec![Grammar {
            name: "grammar.wasm".into(),
            files: vec!["**/*.rs".into()],
            bytes: std::fs::read(support::root().join("packs/rust/rust.wasm")).unwrap(),
        }],
        &rules.to_string(),
    )
    .unwrap()
}

fn switched(source: &str) -> (adlc_mutator::Switched, Vec<adlc_mutator::Mutant>) {
    let mut engine = engine();
    let mutants = engine
        .generate(vec![Input {
            file: "src/lib.rs".into(),
            bytes: source.into(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    let numbered = mutants
        .iter()
        .enumerate()
        .map(|(index, mutant)| (index + 1, mutant))
        .collect::<Vec<_>>();
    let out = engine
        .switched("src/lib.rs", source.as_bytes(), &numbered, &VARS)
        .unwrap();
    (out, mutants)
}

#[test]
fn each_mutant_stands_behind_its_own_switch_and_nested_nodes_nest() {
    let source =
        "fn f(a: u32, b: u32) -> bool {\n    log(a);\n    a + 1 < b\n}\nfn log(_: u32) {}\n";
    let (out, mutants) = switched(source);
    let text = String::from_utf8(out.bytes).unwrap();
    // A mutant's number is its place in the list. Two mutants of one node nest in that
    // order. The original text of the outer node holds the switches of the nodes inside it.
    // The replacement text holds none.
    assert_eq!(
        text,
        "fn f(a: u32, b: u32) -> bool {\n    if on(\"/state\", 1) {  } else { log(a); }\n    \
         pick(NAME, 4, { a + 1 <= b }, { pick(NAME, 5, { a + 1 > b }, { \
         pick(NAME, 2, { a - 1 }, { a + pick(NAME, 3, { 0 }, { 1 }) }) < b }) })\n}\nfn log(_: u32) {}\n"
    );
    assert!(out.left_out.is_empty(), "{:?}", out.left_out);
    // Each switch names its mutant, its number and its lines in the switched file.
    let sites = out
        .sites
        .iter()
        .map(|site| (site.number, site.id.as_str(), site.lines))
        .collect::<Vec<_>>();
    assert_eq!(
        sites,
        [
            (1, "src/lib.rs:2:5:remove-statement", (2, 2)),
            (4, "src/lib.rs:3:11:lt-to-lte", (3, 3)),
            (5, "src/lib.rs:3:11:lt-to-gt", (3, 3)),
            (2, "src/lib.rs:3:7:add-to-subtract", (3, 3)),
            (3, "src/lib.rs:3:9:number-to-zero", (3, 3)),
        ]
    );
    assert_eq!(mutants.len(), 5);
}

#[test]
fn a_switch_that_does_not_parse_is_left_out() {
    // A number in a pattern cannot be a call with blocks. A rule without a template has no
    // switch. A number outside executable code has none either.
    let source = "const LIMIT: u32 = 7;\nfn f(a: u32) -> u32 {\n    match a {\n        3 => a - 2,\n        _ => 9,\n    }\n}\n";
    let (out, mutants) = switched(source);
    let text = String::from_utf8(out.bytes).unwrap();
    assert_eq!(
        text,
        "const LIMIT: u32 = 7;\nfn f(a: u32) -> u32 {\n    match a {\n        3 => a - pick(NAME, 4, { 0 }, { 2 }),\n        _ => pick(NAME, 5, { 0 }, { 9 }),\n    }\n}\n"
    );
    assert_eq!(
        out.left_out,
        [
            "src/lib.rs:1:20:number-to-zero",
            "src/lib.rs:4:16:no-template",
            "src/lib.rs:4:9:number-to-zero",
        ]
    );
    let reasons: Vec<&str> = [
        "src/lib.rs:1:20:number-to-zero",
        "src/lib.rs:4:16:no-template",
        "src/lib.rs:4:9:number-to-zero",
    ]
    .map(|id| out.left_out_reasons[id].code())
    .to_vec();
    assert_eq!(reasons, ["outside-code", "no-template", "does-not-parse"]);
    assert_eq!(mutants.len(), 5);
    // A switch spans every line of its text in the switched file. The outer switch of a
    // two-line node holds the node twice, and the inner switch once more.
    let (out, _) = switched("fn f(a: u32, b: u32) -> bool {\n    a\n        < b\n}\n");
    let lines = out.sites.iter().map(|site| site.lines).collect::<Vec<_>>();
    assert_eq!(lines, [(2, 5), (3, 5)]);
    // Nothing inside a `@noswitch` node, such as the `else` block of a `let … else`, has a
    // switch: there a switch could make the block end without diverging. The code after it
    // keeps its switches.
    let source = "fn f(a: Option<u32>) -> u32 {\n    let Some(b) = a else {\n        log(1);\n        return 2;\n    };\n    b + 3\n}\nfn log(_: u32) {}\n";
    let (out, mutants) = switched(source);
    assert_eq!(
        out.left_out,
        [
            "src/lib.rs:3:13:number-to-zero",
            "src/lib.rs:3:9:remove-statement",
            "src/lib.rs:4:16:number-to-zero",
        ]
    );
    assert!(
        out.left_out
            .iter()
            .all(|id| out.left_out_reasons[id].code() == "noswitch"),
        "{:?}",
        out.left_out_reasons
    );
    let sites = out
        .sites
        .iter()
        .map(|site| (site.id.as_str(), site.lines))
        .collect::<Vec<_>>();
    assert_eq!(
        sites,
        [
            ("src/lib.rs:6:7:add-to-subtract", (6, 6)),
            ("src/lib.rs:6:9:number-to-zero", (6, 6)),
        ]
    );
    assert_eq!(mutants.len(), 5);
    // A file without a grammar, or with other bytes than the mutant names, stays as it is.
    let mut engine = engine();
    let (_, mutants) = switched("fn f(a: u32) -> u32 {\n    a + 1\n}\n");
    let numbered = mutants.iter().map(|m| (1, m)).collect::<Vec<_>>();
    let other = "fn f(a: u32) -> u32 {\n    a * 1\n}\n";
    let out = engine
        .switched("src/lib.rs", other.as_bytes(), &numbered[..1], &VARS)
        .unwrap();
    assert_eq!(out.bytes, other.as_bytes());
    assert_eq!(out.left_out.len(), 1);
    let out = engine
        .switched("src/lib.txt", other.as_bytes(), &numbered[..1], &VARS)
        .unwrap();
    assert!(out.sites.is_empty() && out.left_out.len() == 1);
}

#[test]
fn a_template_needs_its_placeholders_and_a_wrap_capture() {
    let load = |switch: serde_json::Value, rule: serde_json::Value| {
        Mutator::load(
            vec![support::grammar("grammar.wasm", &["**/*.rs"])],
            &json!({"schema":"adlc.rules/1","switch":switch,"rules":[rule]}).to_string(),
        )
        .map(|_| ())
        .map_err(|e| e.message)
    };
    let rule = json!({"name":"zero","query":"(integer_literal) @target @wrap","replacement":"0","switch":"value"});
    load(
        json!({"value":"p({id}, {mutated}, {original})"}),
        rule.clone(),
    )
    .unwrap();
    for template in [
        "p({mutated}, {original})",
        "p({id}, {mutated})",
        "p({id}, {mutated}, {mutated}, {original})",
        "p({id}, {mutated},\n{original})",
    ] {
        let error = load(json!({"value": template}), rule.clone()).unwrap_err();
        assert!(error.contains("Switch template `value`"), "{error}");
    }
    let error = load(json!({"other":"p({id}, {mutated}, {original})"}), rule).unwrap_err();
    assert!(error.contains("unknown switch template `value`"), "{error}");
    let error = load(
        json!({"value":"p({id}, {mutated}, {original})"}),
        json!({"name":"zero","query":"(integer_literal) @target","replacement":"0","switch":"value"}),
    )
    .unwrap_err();
    assert!(error.contains("needs @wrap"), "{error}");
    // Every rule of the shipped pack has a template, and its text is one line.
    let mut engine = support::load();
    let source = "fn f(a: u32) -> u32 {\n    a + 1\n}\n";
    let mutants = engine
        .generate(vec![Input {
            file: "src/lib.rs".into(),
            bytes: source.into(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    let numbered = mutants
        .iter()
        .enumerate()
        .map(|(i, m)| (i + 1, m))
        .collect::<Vec<_>>();
    let out = engine
        .switched("src/lib.rs", source.as_bytes(), &numbered, &VARS)
        .unwrap();
    assert_eq!(out.sites.len(), mutants.len());
    assert_eq!(out.bytes.iter().filter(|b| **b == b'\n').count(), 3);
}
