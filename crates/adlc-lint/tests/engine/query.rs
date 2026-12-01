use super::support::*;
use serde_json::json;

#[test]
fn finding_location_and_text_predicates() {
    for predicate in [
        "#eq? @finding \"hit\"",
        "#match? @finding \"^hit$\"",
        "#any-of? @finding \"hit\" \"other\"",
        "#not-any-of? @finding \"miss\" \"f\"",
    ] {
        let r = run(
            vec![rule(
                json!({"query":format!("((identifier) @finding ({predicate}))")}),
            )],
            "fn f() {\n  hit; miss;\n}",
            true,
        );
        assert_eq!(lines(&r), vec![2], "{predicate}");
        assert_eq!(r.findings[0].column, 3);
    }
}

#[test]
fn all_ten_predicates_are_supported() {
    for predicate in [
        "eq?",
        "not-eq?",
        "any-eq?",
        "any-not-eq?",
        "match?",
        "not-match?",
        "any-match?",
        "any-not-match?",
        "any-of?",
        "not-any-of?",
    ] {
        let q = format!("((identifier) @finding (#{predicate} @finding \"hit\"))");
        assert!(
            adlc_lint::Linter::load(vec![doc(vec![rule(json!({"query":q}))], true)]).is_ok(),
            "{predicate}"
        );
    }
}

#[test]
fn in_file_alias_and_same_text() {
    let r = rule(
        json!({"query":"(call_expression function: (identifier) @callee) @finding", "requires":[{"relation":"in-file", "query":"(use_as_clause alias: (identifier) @bound) @context", "same":{"callee":"bound"}}]}),
    );
    let report = run(
        vec![r],
        "use module::work as run;\nfn f() { run(); other(); }",
        true,
    );
    assert_eq!(lines(&report), vec![2]);
}

#[test]
fn inside_contains_and_unless() {
    let source = "fn f() { hit(); }\nfn g() { miss(); }";
    let inside = rule(
        json!({"query":"(call_expression) @finding", "requires":[{"relation":"inside","query":"(function_item name: (identifier) @name (#eq? @name \"f\")) @context"}]}),
    );
    assert_eq!(lines(&run(vec![inside], source, true)), vec![1]);
    let contains = rule(
        json!({"query":"(function_item) @finding", "requires":[{"relation":"contains","query":"(call_expression function: (identifier) @name (#eq? @name \"hit\")) @context"}]}),
    );
    assert_eq!(lines(&run(vec![contains], source, true)), vec![1]);
    let unless = rule(
        json!({"query":"(call_expression) @finding", "unless":[{"relation":"inside","query":"(function_item name: (identifier) @name (#eq? @name \"f\")) @context"}]}),
    );
    assert_eq!(lines(&run(vec![unless], source, true)), vec![2]);
}

#[test]
fn before_requires_the_same_nearest_scope_and_order() {
    let r = rule(
        json!({"query":"(call_expression function: (identifier) @name (#eq? @name \"hit\")) @finding", "scope":["function_item"], "requires":[{"relation":"before","query":"(let_declaration) @context"}]}),
    );
    assert_eq!(
        lines(&run(
            vec![r],
            "fn f() { let x = 1; hit(); }\nfn g() { hit(); }\nfn h() { hit(); let x = 1; }",
            true
        )),
        vec![1]
    );
}

#[test]
fn before_holds_at_top_level_with_the_root_in_scope() {
    let r = rule(
        json!({"query":"(function_item) @finding", "scope":["source_file"], "requires":[{"relation":"before", "query":"(use_declaration) @context"}]}),
    );
    assert_eq!(
        lines(&run(vec![r], "use module::work;\nfn sample() {}", true)),
        vec![2]
    );
}

#[test]
fn recovered_parse_errors_and_character_columns() {
    let r = rule(json!({"query":"((identifier) @finding (#eq? @finding \"hit\"))"}));
    let report = run(vec![r], "fn f() { é; hit; let = ; }", true);
    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].column, 13);
}

#[test]
fn nested_unless_drops_a_context_node_and_keeps_the_others() {
    let fresh = "((let_declaration pattern: (identifier) @local) @context)";
    let r = rule(json!({
        "query":"(call_expression function: (identifier) @name (#eq? @name \"hit\")) @finding",
        "scope":["function_item"],
        "unless":[{
            "relation":"before",
            "query":"((identifier) @context @seen (#eq? @seen \"seen\"))",
            "unless":[
                {"relation":"inside", "query":fresh, "same":{"seen":"local"}},
                {"relation":"before", "query":fresh, "same":{"seen":"local"}}
            ]
        }]
    }));
    let source = "fn f() { seen.check(); hit(); }\n\
                  fn g() { let seen = 1; seen.check(); hit(); }\n\
                  fn h() { let other = 1; seen.check(); hit(); }";
    assert_eq!(lines(&run(vec![r], source, true)), vec![2]);
}
