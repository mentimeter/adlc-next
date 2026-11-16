use super::{rule_cases::Text, support::*};
use adlc_lint::{COMMON_RULES, Doc, Grammar, Input, Limits, Linter, SelectionPlanner};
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
        unchanged_rename: false,
        renamed_from: None,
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
    let inputs = [ts_input()];
    let mut linter = Linter::load_for(vec![d.clone()], &inputs).unwrap();
    assert_eq!(linter.compiled_query_count(), 0);
    assert!(linter.loaded_grammar_names().is_empty());
    assert!(linter.ids().contains("sample"));
    let mut eager = Linter::load(vec![d]).unwrap();
    assert_eq!(
        linter
            .lint(&inputs, &BTreeSet::new(), &Limits::default())
            .to_json(),
        eager
            .lint(&inputs, &BTreeSet::new(), &Limits::default())
            .to_json(),
    );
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
            unchanged_rename: false,
            renamed_from: None,
            test: true,
            ..ts_input()
        }],
    )
    .unwrap();
    assert_eq!(linter.compiled_query_count(), 2);
}

#[test]
#[should_panic(
    expected = "Lint input selection was not prepared. Call Linter::load_for with every path and test flag before linting."
)]
fn selective_load_refuses_unprepared_test_flags() {
    let d = typescript(vec![rule(json!({"query":"(identifier) @finding"}))]);
    let mut linter = Linter::load_for(vec![d], &[ts_input()]).unwrap();
    let test = Input {
        unchanged_rename: false,
        renamed_from: None,
        test: true,
        ..ts_input()
    };
    linter.lint(&[test], &BTreeSet::new(), &Limits::default());
}

#[test]
#[should_panic(
    expected = "Lint input selection was not prepared. Call Linter::load_for with every path and test flag before linting."
)]
fn selective_load_refuses_unprepared_paths() {
    let d = typescript(vec![rule(json!({"query":"(identifier) @finding"}))]);
    let prepared = Input {
        unchanged_rename: false,
        renamed_from: None,
        path: "src/a.ts".into(),
        ..ts_input()
    };
    let mut linter = Linter::load_for(vec![d], &[prepared]).unwrap();
    let other = Input {
        unchanged_rename: false,
        renamed_from: None,
        path: "src/b.ts".into(),
        ..ts_input()
    };
    linter.lint(&[other], &BTreeSet::new(), &Limits::default());
}

#[test]
fn selective_load_checks_grammar_independent_data_and_all_globs() {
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
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut vectors: Vec<_> = std::fs::read_dir(root.join("conformance/vectors/lint"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "jsonl")
        })
        .collect();
    vectors.sort();
    assert!(!vectors.is_empty(), "lint conformance vectors must exist");
    for vector in vectors {
        let name = vector.file_stem().unwrap().to_str().unwrap();
        let mut d = match name {
            "typescript" => typescript(vec![]),
            "rust" => doc(vec![], true),
            "ignores" => doc(
                vec![rule(json!({"id":"sample-call", "pattern":"BAD"}))],
                false,
            ),
            "common" => doc(vec![], false),
            _ => panic!("Add the rule document for lint vectors `{name}` to this test."),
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
        let source = std::fs::read_to_string(&vector).unwrap();
        let mut eager = Linter::load(vec![d.clone()]).unwrap();
        let planner = SelectionPlanner::new(std::slice::from_ref(&d)).unwrap();
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        for line in source.lines() {
            let case: Case = serde_json::from_str(line).unwrap();
            let mut paths = vec![case.file.clone()];
            if name == "typescript" && case.file.ends_with(".ts") {
                paths.push(format!("{}x", case.file));
            }
            for path in paths {
                let input = Input {
                    unchanged_rename: false,
                    renamed_from: None,
                    test: path.contains(".test.")
                        || path.contains(".spec.")
                        || path.starts_with("tests/")
                        || path.contains("/__tests__/"),
                    path,
                    bytes: case.text.joined(&case.id).into_bytes(),
                    changed: case.changed.clone(),
                };
                let plan = planner.plan(std::slice::from_ref(&input));
                groups
                    .entry(plan)
                    .or_default()
                    .push((case.id.clone(), input));
            }
        }
        println!("{name}: {} distinct selection plans", groups.len());
        for (plan, cases) in groups {
            let inputs: Vec<_> = cases.iter().map(|(_, input)| input.clone()).collect();
            let combined = planner.plan(&inputs);
            assert_eq!(
                combined, plan,
                "{name}: a group's union must preserve its plan"
            );
            let mut selective = Linter::load_for(vec![d.clone()], &inputs).unwrap();
            for (id, input) in cases {
                let inputs = std::slice::from_ref(&input);
                // Each case alone must prepare exactly the group's artifacts,
                // not merely a subset of an over-prepared linter.
                assert_eq!(planner.plan(inputs), combined, "{name}: {id}");
                let known = BTreeSet::from(["inactive".into()]);
                assert_eq!(
                    serde_json::to_vec(
                        &selective.lint(inputs, &known, &Limits::default()).to_json()
                    )
                    .unwrap(),
                    serde_json::to_vec(&eager.lint(inputs, &known, &Limits::default()).to_json())
                        .unwrap(),
                    "{}: {}",
                    name,
                    id
                );
            }
        }
    }
}

#[test]
fn selective_report_matches_full_load_for_mixed_inputs() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut ts = typescript(vec![]);
    ts.files = vec!["src/**/*.ts".into(), "app/**/*.tsx".into()];
    ts.text = std::fs::read_to_string(root.join("packs/typescript/lint.json")).unwrap();
    let mut rust = doc(vec![], true);
    rust.files = vec!["**/*.rs".into()];
    rust.grammars[0].files = rust.files.clone();
    rust.text = std::fs::read_to_string(root.join("packs/rust/lint.json")).unwrap();
    let mut common = doc(vec![], false);
    common.text = COMMON_RULES.into();
    let docs = vec![ts, rust, common];
    let inputs = [
        Input {
            unchanged_rename: false,
            renamed_from: None,
            path: "src/sample.test.ts".into(),
            test: true,
            ..input("test('sample', () => { document.querySelector('#sample'); });")
        },
        Input {
            unchanged_rename: false,
            renamed_from: None,
            path: "app/page.tsx".into(),
            ..input(
                "export const Page = () => <div dangerouslySetInnerHTML={{__html: content}} />;",
            )
        },
        input("fn sample() { let _ = std::process::Command::new(command); }"),
        Input {
            unchanged_rename: false,
            renamed_from: None,
            path: "docs/sample.md".into(),
            ..input("# Sample\n\nA synthetic document.\n")
        },
    ];
    let mut selective = Linter::load_for(docs.clone(), &inputs).unwrap();
    let mut eager = Linter::load(docs).unwrap();
    let known = BTreeSet::new();
    let selected_report = selective.lint(&inputs, &known, &Limits::default());
    let full_report = eager.lint(&inputs, &known, &Limits::default());
    assert!(
        !full_report.findings.is_empty(),
        "mixed inputs must exercise lint rules"
    );
    assert_eq!(
        serde_json::to_vec(&selected_report.to_json()).unwrap(),
        serde_json::to_vec(&full_report.to_json()).unwrap(),
    );
}

#[test]
fn selective_load_refuses_unknown_needed_nesting_kinds() {
    let d = typescript(vec![rule(json!({
        "nesting": {"kinds": ["no_such_kind"], "limit": 2}
    }))]);
    let error = Linter::load_for(vec![d], &[ts_input()])
        .err()
        .expect("needed nesting kinds must be checked");
    assert_eq!(
        error.message,
        "synthetic: Rule `sample`: unknown node kind `no_such_kind` in typescript.wasm."
    );
}

#[test]
fn parallel_compile_names_the_first_failing_rule() {
    // Give the first worker a successful query before it picks up later failures.
    // Without sorting, its later error can hide the earlier error on another worker.
    // Repeated simple patterns add compile work without relying on sleeps or parsing.
    let query = "(identifier) @finding\n".repeat(256);
    let mut rules = vec![rule(json!({"id":"valid", "query":query}))];
    for index in 0..12 {
        rules.push(rule(json!({
            "id": format!("failure-{index}"),
            "query": query,
            "requires": [{"relation":"in-file", "query":"(missing_context) @context"}]
        })));
    }
    let d = doc(rules, true);
    for _ in 0..20 {
        let error = Linter::load_for(vec![d.clone()], &[input("fn sample() {}")])
            .err()
            .expect("bad queries fail");
        assert!(error.message.contains("Rule `failure-0`"), "{error}");
    }
}
