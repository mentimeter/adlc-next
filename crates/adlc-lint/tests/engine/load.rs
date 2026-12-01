use super::support::*;
use adlc_lint::Linter;
use serde_json::json;

#[test]
fn refuses_invalid_rule_data_with_rule_and_next_action() {
    for extra in [
        json!({"pattern":"x", "unknown":true}),
        json!({"query":"(identifier) @name"}),
        json!({"query":"((identifier) @finding (#set! x y))"}),
        json!({"query":"((identifier) @finding (#is? local))"}),
        json!({"query":"((identifier) @finding (#custom? @finding))"}),
        json!({"query":"(identifier) @finding", "grammars":["absent.wasm"]}),
        json!({"id":"ignore-unused", "pattern":"x"}),
        json!({"id":"Bad_Id", "pattern":"x"}),
        json!({"query":"(identifier) @finding", "requires":[{"relation":"in-file","query":"(identifier) @other"}]}),
        json!({"query":"(identifier) @finding", "requires":[{"relation":"in-file","query":"(identifier) @context", "same":{"absent":"context"}}]}),
        json!({"query":"(identifier) @finding", "requires":[{"relation":"in-file","query":"(identifier) @context", "same":{"finding":"absent"}}]}),
        json!({"query":"(identifier) @finding", "scope":["absent_kind"]}),
        json!({"query":"(identifier) @finding", "requires":[{"relation":"before","query":"(identifier) @context"}]}),
        json!({"nesting":{"kinds":["absent_kind"],"limit":5}}),
        json!({"nesting":{"kinds":["if_expression"],"limit":5,"notUnder":["absent_kind"]}}),
        json!({"pattern":"["}),
        json!({"pattern":"x", "value":{"capture":"absent"}}),
        json!({"pattern":["(?P<value>x)","y"]}),
        json!({"pattern":"x", "fileName":true}),
        json!({}),
        json!({"pattern":"x", "files":["../outside"]}),
        json!({"pattern":"x", "unlessLine":"["}),
        json!({"pattern":"x", "value":{"capture":"value","unknown":1}}),
        json!({"pattern":"x", "message":""}),
        json!({"pattern":"x", "fix":""}),
        json!({"query":"(identifier) @finding", "multiline":true}),
        json!({"fileName":true, "multiline":false}),
        json!({"nesting":{"kinds":["if_expression"],"limit":5}, "block":"header"}),
        json!({"fileName":true, "unlessLine":"allowed"}),
        json!({"query":"(identifier) @finding", "unlessFile":"allowed"}),
        json!({"pattern":"x", "grammars":["rust.wasm"]}),
        json!({"query":"(identifier) @finding", "scope":["source_file"]}),
        json!({"query":"(identifier) @finding", "scope":[]}),
    ] {
        let r = rule(extra);
        let id = r["id"].as_str().unwrap().to_string();
        let error = Linter::load(vec![doc(vec![r.clone()], true)])
            .err()
            .expect("must refuse");
        assert!(error.message.contains(&id), "{}: {r}", error.message);
        assert!(error.next.contains("Fix the rule data against adlc.lint/1"));
    }
}

#[test]
fn refuses_duplicate_ids_missing_grammars_and_partial_compilation() {
    let r = rule(json!({"pattern":"x"}));
    assert!(Linter::load(vec![doc(vec![r.clone(), r], false)]).is_err());
    assert!(
        Linter::load(vec![doc(
            vec![rule(json!({"query":"(identifier) @finding"}))],
            false
        )])
        .is_err()
    );
    let mut d = doc(
        vec![rule(json!({"query":"(function_item) @finding"}))],
        true,
    );
    d.grammars.push(grammar("typescript"));
    assert!(Linter::load(vec![d]).is_err());
}

#[test]
fn accepts_valid_data_and_sample_schema() {
    let d = doc(
        vec![rule(
            json!({"pattern":"(?P<value>x)", "value":{"capture":"value","minLength":1}}),
        )],
        false,
    );
    let schema =
        adlc_ticket::schema::Schema::parse(include_str!("../../schema/adlc.lint-1.schema.json"))
            .unwrap();
    assert!(
        schema
            .validate(&serde_json::from_str(&d.text).unwrap())
            .is_empty()
    );
    assert!(Linter::load(vec![d]).unwrap().ids().contains("sample"));
    assert!(Linter::load(vec![doc(vec![], false)]).is_ok());
}

#[test]
fn invalid_grammar_names_its_own_recovery_action() {
    let mut d = doc(vec![rule(json!({"query":"(identifier) @finding"}))], true);
    d.grammars[0].bytes = vec![1, 2, 3];
    let error = Linter::load(vec![d])
        .err()
        .expect("must refuse invalid grammar bytes");
    assert!(error.message.contains("rust.wasm"), "{}", error.message);
    assert!(error.message.contains("synthetic"));
    assert!(
        error.next.contains("Rebuild grammar `rust.wasm`"),
        "{}",
        error.next
    );
    assert!(!error.next.contains("rule data"));
}

#[test]
fn schema_refuses_an_empty_main_query() {
    let schema =
        adlc_ticket::schema::Schema::parse(include_str!("../../schema/adlc.lint-1.schema.json"))
            .unwrap();
    let d = doc(vec![rule(json!({"query":""}))], true);
    assert!(
        !schema
            .validate(&serde_json::from_str(&d.text).unwrap())
            .is_empty()
    );
}

#[test]
fn refuses_invalid_nested_unless() {
    let context = |extra: serde_json::Value| {
        let mut relation = json!({"relation":"in-file", "query":"(identifier) @context"});
        relation
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        relation
    };
    for nested in [
        context(json!({"unless":[context(json!({}))]})),
        context(json!({"same":{"absent":"context"}})),
        context(json!({"same":{"context":"absent"}})),
        json!({"relation":"in-file", "query":"(identifier) @other"}),
        json!({"relation":"before", "query":"(identifier) @context"}),
    ] {
        let r = rule(json!({
            "query":"(identifier) @finding",
            "unless":[context(json!({"unless":[nested]}))]
        }));
        let id = r["id"].as_str().unwrap().to_string();
        let error = Linter::load(vec![doc(vec![r.clone()], true)])
            .err()
            .expect("must refuse");
        assert!(error.message.contains(&id), "{}: {r}", error.message);
        assert!(error.next.contains("Fix the rule data against adlc.lint/1"));
    }
}
