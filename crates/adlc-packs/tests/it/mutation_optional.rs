use crate::support;
use adlc_mutator::Input;
use adlc_packs::{
    changes, manifest, mutation,
    steps::{self, Ctx, Verdict},
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Instant,
};

const RUN: &str = "T-00000000000000000000000000";

#[test]
fn packs_without_mutation_data_or_matching_grammars_report_owned_files_as_unmatched() {
    for (has_rules, has_grammar) in [(false, false), (true, false), (false, true), (true, true)] {
        let top = support::scratch("optional-mutation-data");
        let dir = top.join("plain");
        std::fs::create_dir(&dir).unwrap();
        let mut value = json!({"schema":"adlc.pack/1","id":"plain","files":["**/*.unit"],"testFiles":["tests/**"],"test":{"command":null,"results":null},"staticChecks":[]});
        if has_rules {
            value["rules"] = json!("rules.json");
            std::fs::write(
                dir.join("rules.json"),
                r#"{"schema":"adlc.rules/1","rules":[]}"#,
            )
            .unwrap();
        }
        if has_grammar {
            // The fourth case has complete data but no grammar for its owned source.
            // Keep the original missing-rules case's matching grammar unchanged.
            let files = if has_rules { "**/*.other" } else { "**/*.unit" };
            value["grammars"] = json!([{"files":[files],"wasm":"syntax.wasm"}]);
            std::fs::copy(root().join("packs/rust/rust.wasm"), dir.join("syntax.wasm")).unwrap();
        }
        std::fs::write(dir.join("pack.json"), value.to_string()).unwrap();
        let (pack, mut engine) = mutation::load_dir(&dir).unwrap();
        assert!(pack.owns("src/value.unit"));
        let result = engine
            .generate(vec![Input {
                file: "src/value.unit".into(),
                bytes: b"unparsed source".to_vec(),
                lines: None,
            }])
            .unwrap();
        assert!(result.mutants.is_empty());
        assert!(result.skipped.is_empty());
        assert_eq!(result.unmatched, ["src/value.unit"]);
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn all_builtin_manifests_and_named_assets_are_embedded_in_folder_order() {
    let mut folders = std::fs::read_dir(root().join("packs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|dir| dir.join("pack.json").is_file())
        .collect::<Vec<_>>();
    folders.sort();
    let packs = manifest::builtin().unwrap();
    assert_eq!(
        packs.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
        folders
            .iter()
            .map(|dir| dir.file_name().unwrap().to_str().unwrap())
            .collect::<Vec<_>>()
    );
    for pack in packs {
        for file in std::iter::once("pack.json")
            .chain(pack.rules.iter().map(String::as_str))
            .chain(pack.grammars.iter().map(|g| g.wasm.as_str()))
        {
            assert_eq!(
                manifest::builtin_file(&pack.id, file).unwrap(),
                std::fs::read(root().join("packs").join(&pack.id).join(file)).unwrap(),
                "{}/{file}",
                pack.id
            );
        }
    }
}

fn built_change(mixed: bool) -> (adlc_conformance::fixture::Scratch, PathBuf) {
    let top = support::scratch("optional-mutation-step");
    support::fixture(&top);
    support::typescript_tools(&top);
    std::fs::copy(
        support::typescript_repo().join("tsconfig.json"),
        top.join("tsconfig.json"),
    )
    .unwrap();
    std::fs::write(top.join(".gitignore"), "/target\n/node_modules\n").unwrap();
    support::commit(&top);
    let state = top.join(".git/adlc-next/runs").join(RUN);
    std::fs::create_dir_all(&state).unwrap();
    changes::record_base(&top, &state).unwrap();
    let dir = top.join(".adlc/changes").join(RUN);
    std::fs::create_dir_all(&dir).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(RUN);
    ticket["tests"] = json!({"required":true,"skipReason":""});
    std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(
        top.join(".adlc/config.json"),
        json!({"test":{"command":support::file_check(".git/green")}}).to_string(),
    )
    .unwrap();
    std::fs::write(dir.join("spec.md"), "# Change\n\n## Intent\nReport unsupported mutation coverage.\n\n## Done when\nFirst outcome.\nSecond outcome.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `git --version`\nCheck 2: `git --version`\n").unwrap();
    std::fs::write(
        top.join("tests/new.test.ts"),
        "// Synthetic failing-test marker.\n",
    )
    .unwrap();
    adlc_packs::freeze::accept_planner_ticket(&top, RUN, &state).unwrap();
    assert_eq!(steps::test_first(&ctx(&top, &state)), Verdict::Pass);
    std::fs::write(top.join(".git/green"), "pass").unwrap();
    std::fs::write(top.join("src/value.ts"), "export const value = 1;\n").unwrap();
    if mixed {
        let path = top.join("src/lib.rs");
        let original = std::fs::read_to_string(&path).unwrap();
        std::fs::write(path, original.replace("return 9900;", "return 9901;")).unwrap();
    }
    assert_eq!(steps::build(&ctx(&top, &state)), Verdict::Pass);
    (top, state)
}

fn ctx<'a>(top: &'a Path, state: &'a Path) -> Ctx<'a> {
    Ctx {
        top,
        run: RUN,
        run_dir: state,
        deadline: Instant::now() + steps::STEP_BUDGET,
        tests_required: true,
        config_only_no_test: false,
        frozen_at: None,
        frozen_base: None,
        built_tree: None,
        existing_work: None,
    }
}
fn result(state: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(state.join("mutation/result.json")).unwrap()).unwrap()
}

#[test]
fn mutation_step_requires_typescript_survivor_explanations_and_reuses_outcomes() {
    if !support::needs_node(
        "mutation_step_requires_typescript_survivor_explanations_and_reuses_outcomes",
        true,
    ) {
        return;
    }
    let (top, state) = built_change(false);
    let Verdict::NotReady { message, .. } = steps::mutation(&ctx(&top, &state)) else {
        panic!("TypeScript mutants must require tests or explanations")
    };
    assert!(message.contains("Surviving mutants"), "{message}");
    let report = result(&state);
    assert_eq!(report["unmatched"], json!([]));
    let mutants = report["mutants"].as_array().unwrap();
    assert_eq!(mutants.len(), 2);
    assert!(
        mutants
            .iter()
            .all(|m| m["file"] == "src/value.ts" && m["outcome"] == "survived")
    );
    for rule in ["integer-plus-one", "integer-minus-one"] {
        assert!(mutants.iter().any(|m| m["rule"] == rule));
    }
    explain_and_reuse(&top, &state, &report);
    let summary: Value =
        serde_json::from_slice(&std::fs::read(state.join("mutation/summary.json")).unwrap())
            .unwrap();
    assert!(
        summary["message"]
            .as_str()
            .unwrap()
            .contains("2 survived (explained)")
    );
}

#[test]
fn mixed_mutation_requires_rust_and_typescript_survivor_explanations() {
    if !support::needs_node(
        "mixed_mutation_requires_rust_and_typescript_survivor_explanations",
        true,
    ) {
        return;
    }
    let (top, state) = built_change(true);
    let Verdict::NotReady { message, .. } = steps::mutation(&ctx(&top, &state)) else {
        panic!("supported mutants must still require tests or explanations")
    };
    assert!(message.contains("Surviving mutants"), "{message}");
    let report = result(&state);
    assert_eq!(report["unmatched"], json!([]));
    let mutants = report["mutants"].as_array().unwrap();
    assert!(!mutants.is_empty());
    assert!(mutants.iter().all(
        |m| (m["file"] == "src/lib.rs" || m["file"] == "src/value.ts")
            && m["outcome"] == "survived"
    ));
    for file in ["src/lib.rs", "src/value.ts"] {
        assert!(
            mutants.iter().any(|m| m["file"] == file),
            "missing mutants for {file}"
        );
    }
    assert_eq!(
        mutants
            .iter()
            .filter(|m| m["file"] == "src/value.ts")
            .count(),
        2
    );
    explain_and_reuse(&top, &state, &report);
}

fn explain_and_reuse(top: &Path, state: &Path, report: &Value) {
    let mutants = report["mutants"].as_array().unwrap();
    let notes = json!({"schema":"adlc.mutation-notes/1","explanations":mutants.iter().map(|m|json!({"mutant":m["id"],"reason":"Synthetic baseline accepts each supported mutant."})).collect::<Vec<_>>()});
    std::fs::write(
        top.join(".adlc/changes").join(RUN).join("mutation.json"),
        notes.to_string(),
    )
    .unwrap();
    assert_eq!(steps::mutation(&ctx(top, state)), Verdict::Pass);
    let mut after = result(state);
    assert!(after["ms"].as_u64().unwrap() >= report["ms"].as_u64().unwrap());
    after["ms"] = report["ms"].clone();
    assert_eq!(after, *report, "explanations reuse the supported outcomes");
}
