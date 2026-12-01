mod support;
use adlc_conformance::fixture::Scratch;
use adlc_mutator::{Grammar, Input, Mutator};
use adlc_packs::mutation;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
fn input() -> Input {
    Input {
        file: "src/shipping.ts".into(),
        bytes: std::fs::read(support::typescript_repo().join("src/shipping.ts")).unwrap(),
        lines: None,
    }
}
fn grammars() -> Vec<Grammar> {
    [("tsx.wasm", "**/*.tsx"), ("typescript.wasm", "**/*.ts")]
        .into_iter()
        .map(|(name, pattern)| Grammar {
            name: name.into(),
            files: vec![pattern.into()],
            bytes: std::fs::read(root().join("packs/typescript").join(name)).unwrap(),
        })
        .collect()
}

#[test]
fn pack_loads_from_data_files_only_and_equals_builtin() {
    let scratch = Scratch::new(Path::new(env!("CARGO_TARGET_TMPDIR")), "typescript-data").unwrap();
    let dir = scratch.path.join("typescript");
    std::fs::create_dir_all(&dir).unwrap();
    for file in ["pack.json", "rules.json", "typescript.wasm", "tsx.wasm"] {
        let source = std::fs::read(root().join("packs/typescript").join(file)).unwrap();
        assert_eq!(
            adlc_packs::manifest::builtin_file("typescript", file).unwrap(),
            source
        );
        std::fs::write(dir.join(file), source).unwrap();
    }
    let (_, mut engine) = mutation::load_dir(&dir).unwrap();
    let out = engine.generate(vec![input()]).unwrap();
    assert!(out.mutants.len() >= 10);
    let builtin = mutation::builtin("typescript")
        .unwrap()
        .generate(vec![input()])
        .unwrap();
    assert_eq!(out.mutants, builtin.mutants);
    assert!(out.skipped.is_empty() && out.unmatched.is_empty());
}

#[test]
fn fixture_ids_are_pinned_and_identical_with_lf_and_crlf() {
    let sites: &[(usize, usize, &[&str])] = &[
        (3, 16, &["gt-to-gte", "gt-to-lt", "gt-to-lte"]),
        (3, 18, &["integer-plus-one", "integer-minus-one"]),
        (4, 5, &["remove-early-return"]),
        (
            4,
            12,
            &[
                "integer-plus-one",
                "integer-minus-one",
                "return-zero",
                "return-undefined",
            ],
        ),
        (6, 25, &["gt-to-gte", "gt-to-lt", "gt-to-lte"]),
        (6, 27, &["integer-plus-one", "integer-minus-one"]),
        (6, 31, &["integer-plus-one", "integer-minus-one"]),
        (6, 37, &["integer-plus-one", "integer-minus-one"]),
        (7, 10, &["return-zero", "return-undefined"]),
        (7, 25, &["multiply-to-add", "multiply-to-divide"]),
        (7, 27, &["integer-plus-one", "integer-minus-one"]),
        (11, 10, &["return-zero", "return-undefined", "remove-not"]),
        (11, 19, &["and-to-or"]),
        (11, 33, &["gte-to-gt", "gte-to-lt", "gte-to-lte"]),
        (11, 36, &["integer-plus-one", "integer-minus-one"]),
    ];
    let mut expected: Vec<String> = sites
        .iter()
        .flat_map(|(line, col, rules)| {
            rules
                .iter()
                .map(move |rule| format!("src/shipping.ts:{line}:{col}:{rule}"))
        })
        .collect();
    expected.sort();
    let text = String::from_utf8(input().bytes)
        .unwrap()
        .replace("\r\n", "\n");
    let mut engine = mutation::builtin("typescript").unwrap();
    for source in [text.clone(), text.replace('\n', "\r\n")] {
        let out = engine
            .generate(vec![Input {
                bytes: source.into_bytes(),
                ..input()
            }])
            .unwrap();
        let total = out.mutants.len();
        let invalid = out
            .mutants
            .iter()
            .filter(|m| m.outcome == "invalid")
            .count();
        assert!(
            total >= 10 && invalid * 10 < total,
            "{invalid}/{total} invalid"
        );
        let mut ids: Vec<_> = out.mutants.into_iter().map(|m| m.id).collect();
        ids.sort();
        assert_eq!(ids, expected);
    }
}

#[test]
fn ts_and_tsx_use_their_own_grammar_and_first_match_wins() {
    let rules = r#"{"schema":"adlc.rules/1","rules":[{"name":"jsx","grammars":["tsx.wasm"],"query":"(jsx_element) @target","replacement":"null"},{"name":"assertion","grammars":["typescript.wasm"],"query":"(type_assertion) @target","replacement":"null"}]}"#;
    let mut data = grammars();
    // Both match .tsx: the first entry must win, not the last.
    data[1].files.push("**/*.tsx".into());
    let mut engine = Mutator::load(data, rules).unwrap();
    let out = engine
        .generate(vec![
            Input {
                file: "view.tsx".into(),
                bytes: b"const view = <div>{1}</div>;".to_vec(),
                lines: None,
            },
            Input {
                file: "value.ts".into(),
                bytes: b"const value = <T>x;".to_vec(),
                lines: None,
            },
        ])
        .unwrap();
    assert!(out.skipped.is_empty() && out.unmatched.is_empty());
    assert_eq!(out.mutants.len(), 2);
    assert!(
        out.mutants
            .iter()
            .any(|m| m.file == "view.tsx" && m.rule == "jsx")
    );
    assert!(
        out.mutants
            .iter()
            .any(|m| m.file == "value.ts" && m.rule == "assertion")
    );
    assert!(out.mutants.iter().all(|m| m.outcome == "pending"));
}

#[test]
fn grammar_specific_query_without_scope_is_a_load_error() {
    let rules = r#"{"schema":"adlc.rules/1","rules":[{"name":"assertion","query":"(type_assertion) @target","replacement":"null"}]}"#;
    let error = Mutator::load(grammars(), rules)
        .err()
        .expect("unscoped query must fail");
    assert!(
        error.message.contains("assertion") && error.message.contains("tsx.wasm"),
        "{error}"
    );
}

#[test]
fn decimal_integer_guard_skips_floats_hex_and_bigint() {
    let out = mutation::builtin("typescript")
        .unwrap()
        .generate(vec![Input {
            file: "numbers.ts".into(),
            bytes: b"const values = [12, 1.5, 0xff, 12n, 1e3, 0b10, 0o10];".to_vec(),
            lines: None,
        }])
        .unwrap();
    let ints: Vec<_> = out
        .mutants
        .iter()
        .filter(|m| m.rule.starts_with("integer-"))
        .collect();
    assert_eq!(ints.len(), 2);
    assert!(ints.iter().all(|m| m.original == "12"));
    assert!(ints.iter().any(|m| m.replacement == "13"));
    assert!(ints.iter().any(|m| m.replacement == "11"));
}

#[test]
fn literal_rules_skip_types_but_keep_value_expressions() {
    let mut engine = mutation::builtin("typescript").unwrap();
    for file in ["probe.ts", "probe.tsx", "probe.d.ts"] {
        let types = engine.generate(vec![Input {
            file: file.into(),
            bytes: b"type Port = 8080; interface Shape { a: 1 | 2; } type On = true; type Off = false;".to_vec(),
            lines: None,
        }]).unwrap();
        assert!(
            types.skipped.is_empty() && types.unmatched.is_empty(),
            "{file}"
        );
        assert!(types.mutants.is_empty(), "{file}: {:?}", types.mutants);
        let values = engine
            .generate(vec![Input {
                file: file.into(),
                bytes: b"const port = 8080; const a = [1, 2]; const on = true; const off = false;"
                    .to_vec(),
                lines: None,
            }])
            .unwrap();
        assert!(
            values.skipped.is_empty() && values.unmatched.is_empty(),
            "{file}"
        );
        assert_eq!(values.mutants.len(), 8, "{file}: {:?}", values.mutants);
        assert!(values.mutants.iter().all(|m| m.outcome == "pending"));
        for rule in [
            "integer-plus-one",
            "integer-minus-one",
            "true-to-false",
            "false-to-true",
        ] {
            assert!(
                values.mutants.iter().any(|m| m.rule == rule),
                "{file}: {rule}"
            );
        }
    }
}

#[test]
fn nullish_mutants_parenthesize_single_targets_and_run_in_node() {
    if !support::needs_node(
        "nullish_mutants_parenthesize_single_targets_and_run_in_node",
        false,
    ) {
        return;
    }
    let source = b"const a: string | undefined = undefined;\nconst b = ''; const c = 'fallback';\nconst chain = a ?? b ?? c;\nconst multiline = a ??\n b ??\n c;\nconst single = a ?? c;\nconsole.log(chain, multiline, single);\n";
    let out = mutation::builtin("typescript")
        .unwrap()
        .generate(vec![Input {
            file: "nullish.ts".into(),
            bytes: source.to_vec(),
            lines: None,
        }])
        .unwrap();
    assert!(out.skipped.is_empty() && out.unmatched.is_empty());
    assert_eq!(out.mutants.len(), 3, "{:?}", out.mutants);
    let scratch = Scratch::new(Path::new(env!("CARGO_TARGET_TMPDIR")), "nullish-runtime").unwrap();
    let file = scratch.path.join("probe.ts");
    for mutant in out.mutants {
        assert_eq!(mutant.rule, "nullish-to-or");
        assert_eq!(mutant.original.matches("??").count(), 1, "{mutant:?}");
        assert!(mutant.replacement.starts_with('(') && mutant.replacement.ends_with(')'));
        assert_eq!(mutant.outcome, "pending", "{mutant:?}");
        std::fs::write(&file, mutant.apply(source)).unwrap();
        let ran = std::process::Command::new("node")
            .arg(&file)
            .output()
            .unwrap();
        assert!(
            ran.status.success(),
            "{}: {}",
            mutant.id,
            String::from_utf8_lossy(&ran.stderr)
        );
    }
}

#[test]
fn comments_inside_returns_are_not_mutation_targets() {
    let out = mutation::builtin("typescript")
        .unwrap()
        .generate(vec![Input {
            file: "comments.ts".into(),
            bytes: b"function value() { return /* note */ result; }".to_vec(),
            lines: None,
        }])
        .unwrap();
    assert!(!out.mutants.is_empty());
    assert!(out.mutants.iter().all(|m| m.original == "result"));
}

#[test]
fn recorded_grammar_checksums_and_sandbox_imports() {
    let dir = root().join("packs/typescript");
    let recorded = std::fs::read_to_string(dir.join("grammars.sha256")).unwrap();
    assert_eq!(recorded.lines().count(), 2);
    for line in recorded.lines() {
        let words: Vec<_> = line.split_whitespace().collect();
        assert_eq!(words.len(), 2);
        let bytes = std::fs::read(dir.join(words[1])).unwrap();
        assert_eq!(adlc_evidence::lower_hex(&Sha256::digest(&bytes)), words[0]);
        assert_eq!(
            adlc_mutator::wasm::inspect(&bytes).unwrap(),
            words[1].trim_end_matches(".wasm")
        );
    }
}

#[test]
fn fixture_hollow_and_strong_mutation_vectors() {
    if !support::needs_node("fixture_hollow_and_strong_mutation_vectors", true) {
        return;
    }
    // The binary conformance runner also checks these in adlc-core/tests.
    for (test, survivors) in [("hollow", true), ("strong", false)] {
        let scratch = Scratch::new(Path::new(env!("CARGO_TARGET_TMPDIR")), test).unwrap();
        support::typescript_tools(&scratch.path);
        for file in ["package.json", "tsconfig.json", "src/shipping.ts"] {
            let dest = scratch.path.join(file);
            std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
            std::fs::copy(support::typescript_repo().join(file), dest).unwrap();
        }
        let file = format!("test/{test}.test.ts");
        std::fs::create_dir_all(scratch.path.join("test")).unwrap();
        std::fs::copy(
            support::typescript_repo().join(&file),
            scratch.path.join(&file),
        )
        .unwrap();
        let reply = mutation::mutate_reply(
            &serde_json::json!({"id":test,"repo":scratch.path,"pack":"typescript","testCommand":format!("node --test {file}"),"changed":[{"file":"src/shipping.ts","lines":null}]}),
        );
        let mutants = reply["mutants"]
            .as_array()
            .unwrap_or_else(|| panic!("{reply}"));
        assert!(mutants.len() >= 10);
        assert!(mutants.iter().filter(|m| m["outcome"] == "invalid").count() * 10 < mutants.len());
        assert_eq!(
            mutants.iter().any(|m| m["outcome"] == "survived"),
            survivors,
            "{reply}"
        );
        assert!(
            mutants.iter().all(|m| ["survived", "killed", "invalid"]
                .iter()
                .any(|v| m["outcome"] == *v)),
            "{reply}"
        );
        eprintln!(
            "{test}: total={}, survived={}, killed={}, invalid={}",
            mutants.len(),
            mutants
                .iter()
                .filter(|m| m["outcome"] == "survived")
                .count(),
            mutants.iter().filter(|m| m["outcome"] == "killed").count(),
            mutants.iter().filter(|m| m["outcome"] == "invalid").count()
        );
    }
}

#[test]
fn type_only_failure_is_still_killed_with_no_check_syntax_check() {
    if !support::needs_node(
        "type_only_failure_is_still_killed_with_no_check_syntax_check",
        true,
    ) {
        return;
    }
    let scratch = Scratch::new(
        Path::new(env!("CARGO_TARGET_TMPDIR")),
        "typescript-type-only",
    )
    .unwrap();
    support::typescript_tools(&scratch.path);
    for file in ["package.json", "tsconfig.json"] {
        std::fs::copy(
            support::typescript_repo().join(file),
            scratch.path.join(file),
        )
        .unwrap();
    }
    std::fs::create_dir(scratch.path.join("src")).unwrap();
    std::fs::write(
        scratch.path.join("src/value.ts"),
        "export function value(): number { return 1; }\n",
    )
    .unwrap();
    let reply = mutation::mutate_reply(
        &serde_json::json!({"id":"type-only-limit","repo":scratch.path,"pack":"typescript","testCommand":"node node_modules/typescript/bin/tsc --noEmit","changed":[{"file":"src/value.ts","lines":null}]}),
    );
    let mutants = reply["mutants"]
        .as_array()
        .unwrap_or_else(|| panic!("{reply}"));
    let mutant = mutants
        .iter()
        .find(|m| m["rule"] == "return-undefined")
        .unwrap();
    assert_eq!(
        mutant["outcome"], "killed",
        "known limit: --noCheck cannot distinguish a type-only error"
    );
    assert!(mutants.iter().all(|m| m["outcome"] != "unviable"));
}
