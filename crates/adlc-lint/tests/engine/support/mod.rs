// Each integration test compiles its own subset of these shared helpers.
#![allow(dead_code)]

use adlc_lint::{Doc, Grammar, Input, Limits, Linter, Report};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub fn rule(extra: Value) -> Value {
    let mut rule = json!({"id":"sample", "severity":"error", "message":"Found a sample.", "fix":"Remove the sample."});
    rule.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    rule
}

pub fn doc(rules: Vec<Value>, grammars: bool) -> Doc {
    Doc {
        source: "synthetic".into(),
        text: json!({"schema":"adlc.lint/1", "rules":rules}).to_string(),
        files: vec!["**".into()],
        grammars: if grammars {
            vec![grammar("rust")]
        } else {
            vec![]
        },
    }
}

pub fn grammar(name: &str) -> Grammar {
    Grammar {
        name: format!("{name}.wasm"),
        files: vec!["**".into()],
        bytes: std::fs::read(format!(
            "{}/../../packs/{name}/{name}.wasm",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap(),
    }
}

pub fn input(text: &str) -> Input {
    Input {
        renamed_from: None,
        path: "src/sample.rs".into(),
        bytes: text.as_bytes().to_vec(),
        changed: None,
        test: false,
    }
}

pub fn run(rules: Vec<Value>, text: &str, grammar: bool) -> Report {
    lint(vec![doc(rules, grammar)], input(text), &Limits::default())
}

pub fn lint(docs: Vec<Doc>, input: Input, limits: &Limits) -> Report {
    let mut linter = Linter::load(docs).unwrap();
    let known = known(&linter);
    linter.lint(&[input], &known, limits)
}

/// The rule IDs of `linter` and of the engine.
pub fn known(linter: &Linter) -> BTreeSet<String> {
    linter
        .ids()
        .into_iter()
        .chain(adlc_lint::ENGINE_IDS.iter().map(|s| s.to_string()))
        .collect()
}

pub fn lines(report: &Report) -> Vec<usize> {
    report.findings.iter().map(|f| f.line).collect()
}
