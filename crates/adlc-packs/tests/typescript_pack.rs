mod support;
use adlc_packs::{
    manifest,
    steps::{self, Verdict},
};
use serde_json::json;
use support::{TypeScriptScenario as Scenario, refusal};

#[test]
fn typescript_pack_loads_and_owns_source_and_test_globs() {
    let pack = manifest::builtin()
        .unwrap()
        .iter()
        .find(|p| p.id == "typescript")
        .expect("built-in TypeScript pack");
    for file in ["index.ts", "src/index.ts", "ui/view.tsx"] {
        assert!(pack.owns(file), "{file}");
    }
    for file in ["a.test.ts", "test/a.spec.ts", "src/__tests__/a.ts"] {
        assert!(pack.is_test(file), "{file}");
    }
    assert!(!pack.owns("src/lib.rs"));
    assert!(!pack.is_test("src/index.ts"));
    assert!(pack.test.command.is_none() && pack.test.results.is_none());
    assert_eq!(pack.grammars.len(), 2);
    assert_eq!(pack.grammars[0].files, ["**/*.tsx"]);
    assert_eq!(pack.grammars[0].wasm, "tsx.wasm");
    assert_eq!(pack.grammars[1].files, ["**/*.ts"]);
    assert_eq!(pack.grammars[1].wasm, "typescript.wasm");
    assert_eq!(pack.rules.as_deref(), Some("rules.json"));
    assert_eq!(
        pack.syntax_check.as_deref(),
        Some("node node_modules/typescript/bin/tsc --noEmit --noCheck")
    );
    assert!(steps::may_write_test_first().contains(&"**/*.test.ts"));
}

#[test]
fn typescript_test_first_requires_red_and_build_refuses_frozen_test_edits() {
    if !support::needs_node(
        "typescript_test_first_requires_red_and_build_refuses_frozen_test_edits",
        false,
    ) {
        return;
    }
    for (test, red) in [("passing", false), ("failing", true)] {
        let s = Scenario::new(
            "red-freeze",
            true,
            &format!("node --test test/{test}.test.ts"),
            json!({}),
        );
        let file = s.top.join(format!("test/{test}.test.ts"));
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text + "\n// Changed test.\n").unwrap();
        if red {
            assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
            std::fs::write(&file, "// Edited frozen test.\n").unwrap();
            refusal(steps::build(&s.ctx()), "Frozen test or config");
        } else {
            refusal(steps::test_first(&s.ctx()), "passed; it must fail first");
        }
    }
}

#[test]
fn typescript_build_requires_every_done_when_check_to_pass() {
    if !support::needs_node(
        "typescript_build_requires_every_done_when_check_to_pass",
        false,
    ) {
        return;
    }
    let s = Scenario::new(
        "appendix",
        false,
        "node --test test/passing.test.ts",
        json!({}),
    );
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    s.spec(
        "node --test test/passing.test.ts",
        "node --test test/failing.test.ts",
    );
    refusal(steps::build(&s.ctx()), "Check 2");
    assert!(!s.state.join("built.json").exists());
    s.spec(
        "node --test test/passing.test.ts",
        "node --test test/strong.test.ts",
    );
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
}

#[test]
fn typescript_static_checks_refuse_type_errors_and_accept_valid_code() {
    if !support::needs_node(
        "typescript_static_checks_refuse_type_errors_and_accept_valid_code",
        true,
    ) {
        return;
    }
    let s = Scenario::new(
        "typecheck",
        false,
        "node --test test/passing.test.ts",
        json!({}),
    );
    s.tools();
    s.change_source("\nexport const count: number = 'wrong';\n");
    s.built();
    refusal(steps::static_checks(&s.ctx()), "typescript/typecheck");
    s.change_source("\nexport const count: number = 1;\n");
    assert_eq!(steps::static_checks(&s.ctx()), Verdict::Pass);
}

#[test]
fn typescript_security_lint_refuses_eval_and_function_constructor() {
    if !support::needs_node(
        "typescript_security_lint_refuses_eval_and_function_constructor",
        true,
    ) {
        return;
    }
    let s = Scenario::new(
        "security",
        false,
        "node --test test/passing.test.ts",
        json!({}),
    );
    s.tools();
    for code in [
        "export function risky() { return eval('1'); }",
        "export function risky() { return new Function('return 1'); }",
    ] {
        s.change_source(&format!("\n{code}\n"));
        s.built();
        refusal(steps::static_checks(&s.ctx()), "typescript/security-lint");
    }
}

#[test]
fn typescript_missing_installed_tools_names_install_or_override_action() {
    if !support::needs_node(
        "typescript_missing_installed_tools_names_install_or_override_action",
        false,
    ) {
        return;
    }
    let s = Scenario::new(
        "missing-tools",
        false,
        "node --test test/passing.test.ts",
        json!({}),
    );
    s.change_source("\n// Changed source.\n");
    s.built();
    let next = refusal(steps::static_checks(&s.ctx()), "typescript/typecheck");
    assert!(
        next.contains("install") && next.contains("README") && next.contains("staticChecks"),
        "{next}"
    );
}

#[test]
fn core_has_no_typescript_specific_code() {
    fn walk(path: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for entry in std::fs::read_dir(root.join("crates")).unwrap() {
        let crate_dir = entry.unwrap().path();
        let mut files = Vec::new();
        if crate_dir.join("src").is_dir() {
            walk(&crate_dir.join("src"), &mut files);
        }
        if crate_dir.join("build.rs").is_file() {
            files.push(crate_dir.join("build.rs"));
        }
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap().to_lowercase();
            for name in ["typescript", "tsc", "node_modules", "oxlint"] {
                assert!(!text.contains(name), "{} contains {name}", file.display());
            }
        }
    }
    assert!(
        root.join("packs/typescript").is_dir(),
        "data-only TypeScript pack must exist"
    );
    let mut names: Vec<_> = std::fs::read_dir(root.join("packs/typescript"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "LICENSE",
            "README.md",
            "grammars.sha256",
            "lint.json",
            "pack.json",
            "rules.json",
            "tsx.wasm",
            "typescript.wasm"
        ]
    );
}

#[test]
fn real_security_lint_checks_changed_files_not_unchanged_eval() {
    if !support::needs_node(
        "real_security_lint_checks_changed_files_not_unchanged_eval",
        true,
    ) {
        return;
    }
    let s = Scenario::new(
        "real-lint-scope",
        false,
        "node --test test/passing.test.ts",
        json!({}),
    );
    let eval = "export function risky() { return eval('1'); }\n";
    std::fs::write(s.top.join("src/unchanged.ts"), eval).unwrap();
    support::commit(&s.top);
    adlc_packs::changes::record_base(&s.top, &s.state).unwrap();
    s.tools();
    s.change_source("\n// Clean changed file.\n");
    s.built();
    assert_eq!(steps::static_checks(&s.ctx()), Verdict::Pass);
    std::fs::write(s.top.join("src/changed.ts"), eval).unwrap();
    refusal(steps::static_checks(&s.ctx()), "typescript/security-lint");
}

#[test]
fn missing_tools_next_action_locates_the_pack_readme() {
    if !support::needs_node("missing_tools_next_action_locates_the_pack_readme", false) {
        return;
    }
    let s = Scenario::new(
        "readme-action",
        false,
        "node --test test/passing.test.ts",
        json!({}),
    );
    s.change_source("\n// Changed source.\n");
    s.built();
    let next = refusal(steps::static_checks(&s.ctx()), "typescript/typecheck");
    for text in [
        "install",
        "README",
        "staticChecks",
        "packs/<id>/README.md",
        "adlc repository",
    ] {
        assert!(next.contains(text), "missing {text}: {next}");
    }
}

#[test]
fn typescript_readme_warns_reviewers_about_inline_lint_disables() {
    let readme = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/typescript/README.md"),
    )
    .unwrap();
    for text in [
        "oxlint-disable",
        "eslint-disable",
        "reviewers",
        "lines or file",
    ] {
        assert!(readme.contains(text), "README must mention {text}");
    }
}
