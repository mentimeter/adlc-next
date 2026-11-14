use super::{rule_cases::Text, support::*};
use adlc_lint::{COMMON_RULES, Doc, Grammar, Input, Limits, Linter};
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

fn typescript(rules: Vec<serde_json::Value>) -> Doc {
    let mut d = doc(rules, false);
    d.files = vec!["**/*.ts".into(), "**/*.tsx".into()];
    d.grammars = [("tsx", "tsx"), ("typescript", "ts")]
        .into_iter()
        .map(|(name, extension)| Grammar {
            name: format!("{name}.wasm"),
            files: vec![format!("**/*.{extension}")],
            bytes: std::fs::read(format!(
                "{}/../../packs/typescript/{name}.wasm",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap(),
        })
        .collect();
    d
}

fn ts_input() -> Input {
    Input {
        path: "src/sample.ts".into(),
        ..input("const sample = 1;")
    }
}

#[test]
fn selective_load_loads_only_grammars_the_files_use() {
    let d = typescript(vec![rule(json!({"query":"(identifier) @finding"}))]);
    let linter = Linter::load_for(vec![d], &[ts_input()]).unwrap();
    assert_eq!(linter.loaded_grammar_names(), vec!["typescript.wasm"]);
    assert_eq!(linter.compiled_query_count(), 1);
}

#[test]
fn selective_load_never_reads_an_unused_grammar() {
    let mut d = typescript(vec![rule(json!({"query":"(identifier) @finding"}))]);
    d.grammars[0].bytes = b"not a wasm module".to_vec();
    assert!(Linter::load_for(vec![d.clone()], &[ts_input()]).is_ok());
    let error = Linter::load(vec![d])
        .err()
        .expect("eager load refuses invalid wasm");
    assert!(
        error.message.contains("Cannot load grammar `tsx.wasm`"),
        "{error}"
    );
    assert!(error.next.contains("Rebuild grammar `tsx.wasm`"));
}

#[test]
fn selective_load_skips_rules_no_file_needs() {
    let d = typescript(vec![rule(
        json!({"query":"(identifier) @finding", "tests":"only"}),
    )]);
    let linter = Linter::load_for(vec![d], &[ts_input()]).unwrap();
    assert_eq!(linter.compiled_query_count(), 0);
    assert!(linter.ids().contains("sample"));
}

#[test]
fn selective_load_uses_first_matching_grammar_and_document_ownership() {
    let mut d = typescript(vec![rule(json!({"query":"(identifier) @finding"}))]);
    d.grammars[0].files = vec!["**".into()];
    d.grammars[1].bytes = b"not a wasm module".to_vec();
    let linter = Linter::load_for(vec![d.clone()], &[ts_input()]).unwrap();
    assert_eq!(linter.loaded_grammar_names(), vec!["tsx.wasm"]);
    assert_eq!(linter.compiled_query_count(), 1);
    d.files = vec!["**/*.rs".into()];
    let linter = Linter::load_for(vec![d], &[ts_input()]).unwrap();
    assert!(linter.loaded_grammar_names().is_empty());
    assert_eq!(linter.compiled_query_count(), 0);
}

#[test]
fn selective_load_honors_all_rule_filters() {
    let rules = [
        json!({"id":"selected"}),
        json!({"id":"tests-only", "tests":"only"}),
        json!({"id":"skip-tests", "tests":"skip"}),
        json!({"id":"other-path", "files":["other/**"]}),
        json!({"id":"excluded", "exclude":["src/**"]}),
        json!({"id":"tsx-only", "grammars":["tsx.wasm"]}),
    ]
    .into_iter()
    .map(|extra| {
        let mut r = rule(json!({"query":"(identifier) @finding"}));
        r.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        r
    })
    .collect();
    let d = typescript(rules);
    let linter = Linter::load_for(vec![d.clone()], &[ts_input()]).unwrap();
    assert_eq!(linter.compiled_query_count(), 2);
    assert_eq!(linter.ids().len(), 6);
    let linter = Linter::load_for(
        vec![d],
        &[Input {
            test: true,
            ..ts_input()
        }],
    )
    .unwrap();
    assert_eq!(linter.compiled_query_count(), 2);
}

#[test]
#[should_panic(expected = "Call Linter::load_for with these inputs before linting.")]
fn selective_load_refuses_unprepared_inputs() {
    let d = typescript(vec![rule(
        json!({"query":"(identifier) @finding", "tests":"only"}),
    )]);
    let mut linter = Linter::load_for(vec![d], &[ts_input()]).unwrap();
    let test = Input {
        test: true,
        ..ts_input()
    };
    linter.lint(&[test], &BTreeSet::new(), &Limits::default());
}

#[test]
fn selective_load_validates_unused_rule_data_and_grammar_globs() {
    for extra in [
        json!({"query":"(identifier) @finding", "tests":"only", "grammars":["missing.wasm"]}),
        json!({"query":"(identifier) @finding", "tests":"only", "requires":[{"relation":"before","query":"(identifier) @context"}]}),
        json!({"query":"(identifier) @finding", "tests":"only", "files":["../outside"]}),
        json!({"nesting":{"kinds":[],"limit":0}, "tests":"only"}),
        json!({"pattern":"[", "tests":"only"}),
    ] {
        assert!(Linter::load_for(vec![typescript(vec![rule(extra)])], &[ts_input()]).is_err());
    }
    let mut d = typescript(vec![]);
    d.grammars[0].files = vec!["../outside".into()];
    assert!(Linter::load_for(vec![d], &[ts_input()]).is_err());
}

#[derive(Deserialize)]
struct Case {
    id: String,
    file: String,
    text: Text,
    changed: Option<BTreeSet<usize>>,
}

#[test]
fn selective_report_matches_full_load() {
    for name in ["common", "ignores", "rust", "typescript"] {
        let mut d = match name {
            "typescript" => typescript(vec![]),
            "rust" => doc(vec![], true),
            "ignores" => doc(
                vec![rule(json!({"id":"sample-call", "pattern":"BAD"}))],
                false,
            ),
            _ => doc(vec![], false),
        };
        if name == "common" {
            d.text = COMMON_RULES.into();
        } else if name != "ignores" {
            d.text = std::fs::read_to_string(format!(
                "{}/../../packs/{name}/lint.json",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap();
        }
        let source = std::fs::read_to_string(format!(
            "{}/../../conformance/vectors/lint/{name}.jsonl",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        let mut eager = Linter::load(vec![d.clone()]).unwrap();
        // Bytes and changed lines do not affect preparation. Reuse each exact
        // path/test selector while still comparing every vector's report.
        let mut prepared = BTreeMap::new();
        for line in source.lines() {
            let case: Case = serde_json::from_str(line).unwrap();
            let mut paths = vec![case.file.clone()];
            if name == "typescript" && case.file.ends_with(".ts") {
                paths.push(format!("{}x", case.file));
            }
            for path in paths {
                let inputs = [Input {
                    test: path.contains(".test.")
                        || path.contains(".spec.")
                        || path.starts_with("tests/")
                        || path.contains("/__tests__/"),
                    path,
                    bytes: case.text.joined(&case.id).into_bytes(),
                    changed: case.changed.clone(),
                }];
                let selective = prepared
                    .entry((inputs[0].path.clone(), inputs[0].test))
                    .or_insert_with(|| Linter::load_for(vec![d.clone()], &inputs).unwrap());
                let known = BTreeSet::from(["inactive".into()]);
                assert_eq!(
                    serde_json::to_vec(
                        &selective
                            .lint(&inputs, &known, &Limits::default())
                            .to_json()
                    )
                    .unwrap(),
                    serde_json::to_vec(&eager.lint(&inputs, &known, &Limits::default()).to_json())
                        .unwrap(),
                    "{}: {}",
                    name,
                    case.id
                );
            }
        }
    }
}

#[test]
fn parallel_compile_names_the_first_failing_rule() {
    let d = doc(
        vec![
            rule(json!({"id":"first", "query":"(missing_first) @finding"})),
            rule(json!({"id":"second", "query":"(missing_second) @finding"})),
        ],
        true,
    );
    for _ in 0..20 {
        let error = Linter::load_for(vec![d.clone()], &[input("fn sample() {}")])
            .err()
            .expect("bad queries fail");
        assert!(error.message.contains("Rule `first`"), "{error}");
    }
}
