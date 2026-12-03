//! Contract §8, "Arithmetic in expansions": the shell reader refuses the forms in which bash
//! reads a variable's value as arithmetic. Vectors pin each refused form, and the nearby forms
//! that stay readable.

use adlc_conformance::vectors;
use std::fs;

/// The text of a `####` section of the contract, with whitespace joined.
fn section(heading: &str) -> String {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let from = contract
        .find(&format!("#### {heading}\n"))
        .unwrap_or_else(|| panic!("contract has #### {heading}"));
    let body = &contract[from + 5..];
    let to = body.find("\n#### ").map_or(body.len(), |at| at);
    body[..to].split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn contract_states_the_refused_arithmetic_forms() {
    let rule = section("Arithmetic in expansions");
    for text in [
        "Bash reads the value of a variable as arithmetic in some expansions. A value such as `a[$(cmd)]` then runs `cmd`.",
        "also inside double quotes, in assignments and after a line continuation:",
        "`$[…]`, the legacy arithmetic form, such as `$[NAME]`, `$[ NAME ]` and `$[1+NAME]`;",
        "a `${…}` array subscript that is not `@`, `*` or a literal integer",
        "a `${…}` substring offset or length that is not a literal integer",
        "an indirect `${!NAME}`.",
        "a `${…}` that does not start with a parameter name, or that does not close;",
        "a quote, a backtick or a lone `{` inside `${…}`",
        "a `${NAME@P}` prompt expansion. It runs the `$(…)` and the arithmetic in the value.",
        "`printf` with a `-v` name that is not a literal name",
        "`printf` with an option word that has an expansion",
        "`test` or `[` with a `-v` operand that is not a literal name",
        "`test` or `[` with a word that uses a variable that the line sets",
        "`$((…))` and `((…))` stay refused, as a substitution and as parentheses.",
        "A refused line keeps the rule for unknown commands. So a step with frozen files or a narrow `mayWrite` denies it, and the reason names the form.",
        "The proof of \"Read-only substitutions and loops\" refuses the same forms.",
    ] {
        assert!(
            rule.contains(text),
            "§8 Arithmetic in expansions must say {text}"
        );
    }
}

#[test]
fn vectors_pin_each_refused_form_and_the_readable_forms() {
    let cases = vectors::load("path-rules/tool-before.jsonl").unwrap();
    let expect = |id: &str| {
        let case = cases
            .iter()
            .find(|case| case.value["id"] == format!("tool-before.arithmetic-{id}"))
            .unwrap_or_else(|| panic!("missing vector tool-before.arithmetic-{id}"));
        case.value["expect"].clone()
    };
    for (id, form) in [
        ("legacy-name-denied", "`$[…]`"),
        ("legacy-spaced-name-denied", "`$[…]`"),
        ("legacy-sum-denied", "`$[…]`"),
        ("legacy-double-quoted-denied", "`$[…]`"),
        ("legacy-double-quoted-sum-denied", "`$[…]`"),
        ("legacy-assignment-denied", "`$[…]`"),
        ("legacy-quoted-assignment-denied", "`$[…]`"),
        ("legacy-continuation-denied", "`$[…]`"),
        ("legacy-literal-denied", "`$[…]`"),
        ("legacy-plan-denied", "`$[…]`"),
        ("legacy-build-denied", "`$[…]`"),
        ("legacy-build-frozen-denied", "`$[…]`"),
        ("subscript-denied", "array subscript"),
        ("subscript-double-quoted-denied", "array subscript"),
        ("subscript-length-denied", "array subscript"),
        ("subscript-assignment-denied", "array subscript"),
        ("subscript-default-denied", "array subscript"),
        ("subscript-continuation-denied", "array subscript"),
        ("substring-offset-denied", "substring offset"),
        ("substring-length-denied", "substring offset"),
        ("substring-positional-denied", "substring offset"),
        ("indirect-denied", "indirect"),
        ("printf-name-denied", "`printf -v`"),
        ("printf-glued-name-denied", "`printf -v`"),
        ("printf-variable-name-denied", "`printf -v`"),
        ("printf-option-variable-denied", "`printf` option word"),
        ("test-name-denied", "`test -v`"),
        ("test-variable-name-denied", "`test -v`"),
        ("test-assigned-operator-denied", "`test` argument"),
        ("nested-quote-denied", "a quote"),
        ("single-quote-default-denied", "a quote"),
        ("prompt-denied", "`${…@P}`"),
        ("prompt-nested-denied", "`${…@P}`"),
    ] {
        let expect = expect(id);
        assert_eq!(expect["decision"], "deny", "tool-before.arithmetic-{id}");
        assert!(
            expect["reasonContains"]
                .as_str()
                .is_some_and(|reason| reason.contains(form)),
            "tool-before.arithmetic-{id} must name {form}"
        );
    }
    for id in [
        "parameter-forms-allowed",
        "name-lists-allowed",
        "printf-plain-name-allowed",
        "test-plain-name-allowed",
        "test-inherited-variable-allowed",
        "quoting-operators-allowed",
    ] {
        assert_eq!(
            expect(id)["decision"],
            "allow",
            "tool-before.arithmetic-{id}"
        );
    }
}
