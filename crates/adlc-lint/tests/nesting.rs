mod support;
use serde_json::json;
use support::*;

#[test]
fn reports_at_limit_but_not_below() {
    let r = rule(json!({"nesting":{"kinds":["if_expression"],"limit":5}}));
    assert!(
        run(
            vec![r.clone()],
            "fn f() { if a { if b { if c { if d {} } } } }",
            true
        )
        .findings
        .is_empty()
    );
    assert_eq!(
        run(
            vec![r],
            "fn f() { if a { if b { if c { if d { if e {} } } } } }",
            true
        )
        .findings
        .len(),
        1
    );
}

#[test]
fn not_under_flattens_else_if() {
    let r =
        rule(json!({"nesting":{"kinds":["if_expression"],"limit":2,"notUnder":["else_clause"]}}));
    assert!(
        run(
            vec![r],
            "fn f() { if a {} else if b {} else if c {} }",
            true
        )
        .findings
        .is_empty()
    );
}
