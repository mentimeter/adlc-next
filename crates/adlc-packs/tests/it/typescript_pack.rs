use crate::support;
use adlc_packs::{
    manifest,
    steps::{self, Verdict},
};
use serde_json::json;
use support::{TypeScriptScenario as Scenario, refusal, setup_refusal};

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
        true,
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
        s.tools();
        let file = s.top.join(format!("test/{test}.test.ts"));
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text + "\n// Changed test.\n").unwrap();
        if red {
            assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
            assert!(
                s.state
                    .join("output/test-first/typescript-typecheck.log")
                    .is_file()
            );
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
fn missing_appendix_program_is_not_setup() {
    if !support::needs_node("missing_appendix_program_is_not_setup", false) {
        return;
    }
    let s = Scenario::new("appendix-program", false, "node --version", json!({}));
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    s.spec("node --version", "adlc-synthetic-absent-program");
    refusal(steps::build(&s.ctx()), "adlc-synthetic-absent-program");
    assert!(!s.state.join("built.json").exists());
}

#[test]
fn missing_test_program_is_setup_in_build() {
    let s = Scenario::new(
        "test-program",
        false,
        "adlc-synthetic-absent-program",
        json!({}),
    );
    s.spec("git --version", "git --version");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    setup_refusal(steps::build(&s.ctx()), "adlc-synthetic-absent-program");
    assert!(!s.state.join("built.json").exists());
}

#[test]
fn build_detects_missing_dependency_in_test_or_appendix_output() {
    if !support::needs_node(
        "build_detects_missing_dependency_in_test_or_appendix_output",
        false,
    ) {
        return;
    }
    for (test, appendix) in [
        ("node missing.cjs", "node --version"),
        ("node --version", "node missing.cjs"),
    ] {
        let s = Scenario::new("build-module", false, test, json!({}));
        s.spec("node --version", appendix);
        std::fs::write(
            s.top.join("missing.cjs"),
            r#"console.error("Cannot find module 'C:\\scratch\\node_modules\\typescript\\bin\\tsc'");
console.error("x".repeat(8192));
process.exit(1);"#,
        )
        .unwrap();
        assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
        setup_refusal(steps::build(&s.ctx()), "node_modules/typescript/bin/tsc");
        assert!(!s.state.join("built.json").exists());
    }
}

#[test]
fn build_only_reports_setup_for_a_missing_diagnostic_path() {
    if !support::needs_node(
        "build_only_reports_setup_for_a_missing_diagnostic_path",
        false,
    ) {
        return;
    }
    let s = Scenario::new("diagnostic-path", false, "node missing.cjs", json!({}));
    let tool = "node_modules/typescript/bin/tsc";
    let installed = s.top.join(tool);
    std::fs::create_dir_all(installed.parent().unwrap()).unwrap();
    std::fs::write(&installed, "").unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    for path in [
        format!("'{tool}'"),
        format!("\"{}\"", installed.display()),
        tool.into(),
    ] {
        std::fs::write(
            s.top.join("missing.cjs"),
            format!(
                "console.error({}); process.exit(1);",
                json!(format!("Cannot find module {path}"))
            ),
        )
        .unwrap();
        refusal(steps::build(&s.ctx()), "Cannot find module");
    }
    std::fs::write(
        s.top.join("missing.cjs"),
        format!("console.error(\"Cannot find module 'other/{tool}'\"); process.exit(1);"),
    )
    .unwrap();
    setup_refusal(steps::build(&s.ctx()), tool);
    std::fs::remove_file(installed).unwrap();
    std::fs::write(
        s.top.join("missing.cjs"),
        format!("console.error('Cannot find module {tool}'); process.exit(1);"),
    )
    .unwrap();
    setup_refusal(steps::build(&s.ctx()), tool);
}

#[test]
fn build_counts_an_ordinary_failure_alongside_setup() {
    if !support::needs_node("build_counts_an_ordinary_failure_alongside_setup", false) {
        return;
    }
    let s = Scenario::new("mixed-build-failures", false, "node missing.cjs", json!({}));
    std::fs::write(
        s.top.join("missing.cjs"),
        "console.error(\"Cannot find module 'node_modules/typescript/bin/tsc'\"); process.exit(1);",
    )
    .unwrap();
    s.spec("node --version", "node --test test/failing.test.ts");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let verdict = steps::build(&s.ctx());
    let Verdict::NotReady { message, next } = verdict else {
        panic!("expected counted failure, got {verdict:?}");
    };
    for text in [
        "Check 2",
        "reported a missing tool",
        "node_modules/typescript/bin/tsc",
    ] {
        assert!(message.contains(text), "{message}");
    }
    assert!(next.contains("npm ci"), "{next}");
}

#[test]
fn static_checks_count_a_lint_failure_alongside_setup() {
    if !support::needs_node("static_checks_count_a_lint_failure_alongside_setup", false) {
        return;
    }
    let s = Scenario::new("mixed-static-failures", false, "node --version", json!({}));
    s.change_source("\nexport function risky() { return eval('1'); }\n");
    s.built();
    let verdict = steps::static_checks(&s.ctx());
    let Verdict::NotReady { message, next } = verdict else {
        panic!("expected counted failure, got {verdict:?}");
    };
    for text in [
        "typescript/typecheck",
        "typescript/security-lint",
        "is missing",
    ] {
        assert!(message.contains(text), "{message}");
    }
    assert!(next.contains("npm ci"), "{next}");
}

#[test]
fn test_first_requires_the_marker_and_tool_on_one_line_and_does_not_freeze_setup() {
    if !support::needs_node(
        "test_first_requires_the_marker_and_tool_on_one_line_and_does_not_freeze_setup",
        false,
    ) {
        return;
    }
    let s = Scenario::new(
        "test-first-module",
        true,
        "node missing.cjs",
        json!({"typescript/typecheck":"adlc-synthetic-absent-program"}),
    );
    std::fs::write(s.top.join("test/new.test.ts"), "// Changed test.\n").unwrap();
    let script = s.top.join("missing.cjs");
    std::fs::write(
        &script,
        "console.error(\"Cannot find module '/scratch/node_modules/typescript/bin/tsc'\"); process.exit(1);",
    )
    .unwrap();
    let outcome = steps::test_first(&s.ctx());
    assert!(
        adlc_packs::freeze::Frozen::load(&s.state)
            .unwrap()
            .is_none()
    );
    setup_refusal(outcome, "node_modules/typescript/bin/tsc");
    std::fs::write(
        &script,
        "console.error('Cannot find module\\n/scratch/node_modules/typescript/bin/tsc'); process.exit(1);",
    )
    .unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert!(
        adlc_packs::freeze::Frozen::load(&s.state)
            .unwrap()
            .is_some()
    );
}

#[test]
fn mutation_preflights_the_baseline_syntax_tool() {
    if !support::needs_node("mutation_preflights_the_baseline_syntax_tool", false) {
        return;
    }
    let s = Scenario::new(
        "mutation-missing-tool",
        true,
        "node --test test/strong.test.ts",
        json!({"typescript/typecheck":"node --version"}),
    );
    let source = s.top.join("src/shipping.ts");
    let original = std::fs::read_to_string(&source).unwrap();
    std::fs::write(&source, original.replace(">=", "<")).unwrap();
    std::fs::write(s.top.join("test/new.test.ts"), "// Changed test.\n").unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    std::fs::write(
        &source,
        original.replace("valueCents >= 20000", "(valueCents >= 20000)"),
    )
    .unwrap();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let outcome = steps::mutation(&s.ctx());
    let Verdict::Setup { ref message, .. } = outcome else {
        panic!("expected setup, got {outcome:?}");
    };
    assert!(
        message.contains("`node_modules` directory is missing"),
        "{message}"
    );
    setup_refusal(outcome, "baseline syntaxCheck");
}

/// A scenario whose `src` folder is a nested package, as in a repository whose
/// root `package.json` has no dependencies. Mutation reaches the baseline.
fn nested_package_mutation(label: &str, tool: Option<&str>) -> (Scenario, Verdict) {
    let s = Scenario::with_files(
        label,
        true,
        "node --test test/strong.test.ts",
        json!({"typescript/typecheck":"node --version"}),
        &[
            (
                "src/package.json",
                "{\"name\":\"nested\",\"private\":true}\n",
            ),
            ("src/.gitignore", "node_modules/\n"),
        ],
    );
    if let Some(tool) = tool {
        let path = s.top.join("src/node_modules/typescript/bin/tsc");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, tool).unwrap();
    }
    let source = s.top.join("src/shipping.ts");
    let original = std::fs::read_to_string(&source).unwrap();
    std::fs::write(&source, original.replace(">=", "<")).unwrap();
    std::fs::write(s.top.join("test/new.test.ts"), "// Changed test.\n").unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    std::fs::write(
        &source,
        original.replace("valueCents >= 20000", "(valueCents >= 20000)"),
    )
    .unwrap();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let outcome = steps::mutation(&s.ctx());
    (s, outcome)
}

#[test]
fn mutation_refuses_a_missing_nested_syntax_tool_and_names_the_package() {
    if !support::needs_node(
        "mutation_refuses_a_missing_nested_syntax_tool_and_names_the_package",
        false,
    ) {
        return;
    }
    let (_s, outcome) = nested_package_mutation("mutation-nested-missing", None);
    let Verdict::Setup { message, next } = outcome else {
        panic!("expected setup, got {outcome:?}");
    };
    for text in [
        "baseline syntaxCheck",
        "nearest package of `src/shipping.ts` is `src`",
        "The `src/node_modules` directory is missing entirely.",
    ] {
        assert!(message.contains(text), "{message}");
    }
    assert!(next.contains("Install them in the `src` folder."), "{next}");
    assert!(next.contains("npm ci"), "{next}");
    assert!(!next.contains("repository root"), "{next}");
}

#[test]
fn mutation_runs_the_syntax_tool_of_the_nearest_package() {
    if !support::needs_node(
        "mutation_runs_the_syntax_tool_of_the_nearest_package",
        false,
    ) {
        return;
    }
    let (s, outcome) = nested_package_mutation(
        "mutation-nested-tool",
        Some(
            "require('fs').appendFileSync(require('path').join(__dirname, 'ran.txt'), process.cwd() + '\\n');\n",
        ),
    );
    assert!(
        !matches!(outcome, Verdict::Setup { .. }),
        "the nested tool must satisfy setup, got {outcome:?}"
    );
    let ran = std::fs::read_to_string(s.top.join("src/node_modules/typescript/bin/ran.txt"))
        .expect("the nested syntaxCheck tool ran");
    let first = std::path::Path::new(ran.lines().next().unwrap());
    assert_eq!(
        first.canonicalize().unwrap(),
        s.top.join("src").canonicalize().unwrap(),
        "syntaxCheck must start in the nested package"
    );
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
fn scoped_script_runs_at_test_first_and_static_checks_and_is_rebuilt_as_evidence() {
    if !support::needs_node("scoped_script_runs_at_test_first_and_static_checks", false) {
        return;
    }
    let s = Scenario::new(
        "scoped",
        true,
        "node --test test/failing.test.ts",
        json!({}),
    );
    write_scoped_script(&s, "node scoped.mjs");
    record_script_base(&s);
    let test = s.top.join("test/failing.test.ts");
    let text = std::fs::read_to_string(&test).unwrap();
    std::fs::write(&test, text.replace("shippingFee(1,", "shippingFee(29,")).unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert_scoped_marker(&s, "test-first");
    let source = std::fs::read_to_string(s.top.join("src/shipping.ts")).unwrap();
    std::fs::write(
        s.top.join("src/shipping.ts"),
        source.replace(
            "  const base",
            "  if (weightKg === 29) return 7;\n  const base",
        ),
    )
    .unwrap();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::static_checks(&s.ctx()), Verdict::Pass);
    assert_scoped_marker(&s, "static-checks");
    let expected = [json!({"check":"typescript/typecheck","command":"npm run typecheck:affected"})];
    assert_eq!(steps::replaced_checks(&s.state).unwrap(), expected);
    std::fs::write(s.state.join("static-checks.json"), "[]").unwrap();
    assert_eq!(
        steps::statement_replaced_checks(&s.top, &s.state).unwrap(),
        expected
    );
}

#[test]
fn scoped_script_falls_back_when_absent_added_or_edited() {
    if !support::needs_node("scoped_script_falls_back_when_absent_added_or_edited", true) {
        return;
    }
    for case in ["absent", "added", "edited"] {
        let s = Scenario::new(case, false, "node --version", json!({}));
        if case == "edited" {
            write_scoped_script(&s, "node scoped.mjs");
            record_script_base(&s);
        }
        if case != "absent" {
            write_scoped_script(&s, "node scoped.mjs changed");
        }
        s.tools();
        s.change_source("\nexport const count: number = 'wrong';\n");
        s.built();
        refusal(steps::static_checks(&s.ctx()), "typescript/typecheck");
        let log = static_typecheck_log(&s);
        assert!(log.contains("TS2322"), "{case}: {log}");
        s.change_source("\nexport const count: number = 1;\n");
        assert_eq!(steps::static_checks(&s.ctx()), Verdict::Pass, "{case}");
        assert!(
            steps::replaced_checks(&s.state).unwrap().is_empty(),
            "{case}"
        );
    }
}

#[test]
fn new_package_manager_config_uses_the_shipped_typecheck() {
    if !support::needs_node(
        "new_package_manager_config_uses_the_shipped_typecheck",
        true,
    ) {
        return;
    }
    let s = Scenario::new("manager-config", false, "node --version", json!({}));
    write_scoped_script(&s, "node scoped.mjs");
    record_script_base(&s);
    std::fs::write(s.top.join(".npmrc"), "fund=false\n").unwrap();
    s.tools();
    s.change_source("\nexport const count: number = 'wrong';\n");
    s.built();
    let outcome = steps::static_checks(&s.ctx());
    assert!(matches!(outcome, Verdict::NotReady { .. }), "{outcome:?}");
    let log = static_typecheck_log(&s);
    assert!(log.contains("TS2322"), "{log}");
    assert!(!log.contains("synthetic scoped check ran"), "{log}");
}

#[test]
fn scoped_script_pins_manager_fields_and_root_files() {
    use adlc_packs::static_commands::Resolver;
    let s = Scenario::new("manager-settings", false, "node --version", json!({}));
    write_scoped_script(&s, "node scoped.mjs");
    let files = [
        ".npmrc",
        ".yarnrc",
        ".yarnrc.yml",
        ".pnpmfile.cjs",
        "pnpm-workspace.yaml",
        "bunfig.toml",
        "pnpm-lock.yaml",
    ];
    for path in files {
        std::fs::write(s.top.join(path), "# Base settings\n").unwrap();
    }
    record_script_base(&s);
    let base = adlc_packs::changes::base(&s.state).unwrap();
    let check = manifest::builtin()
        .unwrap()
        .iter()
        .find(|p| p.id == "typescript")
        .unwrap()
        .static_checks
        .iter()
        .find(|check| check.id == "typecheck")
        .unwrap();
    let selected = || {
        Resolver::new(&s.top, &base, &Default::default())
            .resolve("typescript/typecheck", check)
            .command
            .into_owned()
    };
    assert_eq!(selected(), "pnpm run typecheck:affected");
    for path in files {
        let path = s.top.join(path);
        std::fs::write(&path, "# Changed settings\n").unwrap();
        assert_eq!(selected(), check.command, "{}", path.display());
        std::fs::write(&path, "# Base settings\n").unwrap();
    }
    let package = s.top.join("package.json");
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&package).unwrap()).unwrap();
    value["packageManager"] = json!("pnpm@10.0.0");
    std::fs::write(package, value.to_string()).unwrap();
    assert_eq!(selected(), check.command);
}

#[test]
fn scoped_script_loses_to_config_override() {
    if !support::needs_node("scoped_script_loses_to_config_override", false) {
        return;
    }
    let s = Scenario::new(
        "scoped-override",
        false,
        "node --version",
        json!({"typescript/typecheck":"node --version"}),
    );
    write_scoped_script(&s, "node scoped.mjs failing");
    record_script_base(&s);
    s.change_source("\n// Changed source.\n");
    s.built();
    assert_eq!(steps::static_checks(&s.ctx()), Verdict::Pass);
    assert_eq!(
        steps::replaced_checks(&s.state).unwrap(),
        [json!({"check":"typescript/typecheck","command":"node --version"})]
    );
}

#[test]
fn scoped_script_keeps_setup_output_scan() {
    if !support::needs_node("scoped_script_keeps_setup_output_scan", false) {
        return;
    }
    let s = Scenario::new("scoped-setup", false, "node --version", json!({}));
    write_scoped_script(&s, "node scoped.mjs");
    std::fs::write(
        s.top.join("scoped.mjs"),
        "console.error(\"Cannot find module '/scratch/node_modules/typescript/bin/tsc'\"); process.exit(1);",
    )
    .unwrap();
    record_script_base(&s);
    s.change_source("\n// Changed source.\n");
    s.built();
    setup_refusal(steps::static_checks(&s.ctx()), "reported a missing tool");
    let log = static_typecheck_log(&s);
    assert!(log.contains("Cannot find module"), "{log}");
}

fn static_typecheck_log(s: &Scenario) -> String {
    std::fs::read_to_string(
        s.state
            .join("output/static-checks/typescript-typecheck.log"),
    )
    .unwrap()
}

fn write_scoped_script(s: &Scenario, command: &str) {
    let file = s.top.join("package.json");
    let mut package: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    package["scripts"] = json!({"typecheck:affected":command});
    std::fs::write(file, package.to_string()).unwrap();
    std::fs::write(
        s.top.join("scoped.mjs"),
        "console.log('synthetic scoped check ran'); if (process.argv[2]) process.exit(1);",
    )
    .unwrap();
}

fn record_script_base(s: &Scenario) {
    support::commit(&s.top);
    adlc_packs::changes::record_base(&s.top, &s.state).unwrap();
}

fn assert_scoped_marker(s: &Scenario, step: &str) {
    let path = s
        .state
        .join(format!("output/{step}/typescript-typecheck.log"));
    let log = std::fs::read_to_string(path).unwrap();
    assert!(log.contains("synthetic scoped check ran"), "{log}");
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
    let next = setup_refusal(steps::static_checks(&s.ctx()), "typescript/typecheck");
    assert!(
        next.contains("install") && next.contains("README") && next.contains("staticChecks"),
        "{next}"
    );
    assert!(next.contains("npm ci") && next.contains("owner"), "{next}");
    assert!(
        !s.state
            .join("output/static-checks/typescript-typecheck.log")
            .exists()
    );
}

/// A scenario whose `src` folder is a nested package, with the shipped type check, at `static-checks`.
fn nested_static_checks(label: &str, tool: Option<&str>) -> (Scenario, Verdict) {
    let s = Scenario::with_files(
        label,
        false,
        "node --version",
        json!({}),
        &[
            (
                "src/package.json",
                "{\"name\":\"nested\",\"private\":true}\n",
            ),
            ("src/.gitignore", "node_modules/\n"),
        ],
    );
    if let Some(tool) = tool {
        let path = s.top.join("src/node_modules/typescript/bin/tsc");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, tool).unwrap();
    }
    s.change_source("\n// Changed source.\n");
    s.built();
    let outcome = steps::static_checks(&s.ctx());
    (s, outcome)
}

#[test]
fn static_checks_refuse_a_missing_nested_tool_and_name_the_package() {
    if !support::needs_node(
        "static_checks_refuse_a_missing_nested_tool_and_name_the_package",
        false,
    ) {
        return;
    }
    let (_s, outcome) = nested_static_checks("static-nested-missing", None);
    let Verdict::Setup { message, next } = outcome else {
        panic!("expected setup, got {outcome:?}");
    };
    for text in [
        "typescript/typecheck",
        "nearest package of `src/shipping.ts` is `src`",
    ] {
        assert!(message.contains(text), "{message}");
    }
    assert!(next.contains("Install them in the `src` folder."), "{next}");
    assert!(next.contains("staticChecks"), "{next}");
    assert!(!next.contains("repository root"), "{next}");
}

#[test]
fn static_checks_run_the_shipped_type_check_in_the_nearest_package() {
    if !support::needs_node(
        "static_checks_run_the_shipped_type_check_in_the_nearest_package",
        false,
    ) {
        return;
    }
    let (s, outcome) = nested_static_checks(
        "static-nested-tool",
        Some(
            "require('fs').appendFileSync(require('path').join(__dirname, 'ran.txt'), process.cwd() + '\\n');\n",
        ),
    );
    assert_eq!(outcome, Verdict::Pass);
    let ran = std::fs::read_to_string(s.top.join("src/node_modules/typescript/bin/ran.txt"))
        .expect("the nested type check ran");
    let first = std::path::Path::new(ran.lines().next().unwrap());
    assert_eq!(
        first.canonicalize().unwrap(),
        s.top.join("src").canonicalize().unwrap(),
        "the type check must start in the nested package"
    );
}

#[test]
fn static_override_skips_preflight_but_detects_a_missing_program_or_tool_output() {
    if !support::needs_node(
        "static_override_skips_preflight_but_detects_a_missing_program_or_tool_output",
        false,
    ) {
        return;
    }
    for (replacement, missing) in [
        ("node --version node_modules/typescript/bin/tsc", None),
        (
            "adlc-synthetic-absent-program",
            Some("adlc-synthetic-absent-program"),
        ),
        ("node missing.cjs", Some("node_modules/typescript/bin/tsc")),
    ] {
        let s = Scenario::new(
            "static-override-setup",
            false,
            "node --version",
            json!({"typescript/typecheck": replacement}),
        );
        std::fs::write(
            s.top.join("missing.cjs"),
            "console.error(\"Cannot find module '/scratch/node_modules/typescript/bin/tsc'\"); process.exit(1);",
        )
        .unwrap();
        s.change_source("\n// Changed source.\n");
        s.built();
        let outcome = steps::static_checks(&s.ctx());
        if let Some(missing) = missing {
            setup_refusal(outcome, missing);
        } else {
            assert_eq!(outcome, Verdict::Pass);
        }
    }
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
    let outcome = steps::static_checks(&s.ctx());
    let Verdict::Setup { ref message, .. } = outcome else {
        panic!("expected setup, got {outcome:?}");
    };
    assert!(
        message.contains("`node_modules` directory is missing"),
        "{message}"
    );
    let next = setup_refusal(outcome, "typescript/typecheck");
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

#[test]
fn test_first_refuses_a_static_check_that_prints_usage_with_no_located_error_contract() {
    if !support::needs_node(
        "test_first_refuses_a_static_check_that_prints_usage_with_no_located_error_contract",
        false,
    ) {
        return;
    }
    // Plain `git` prints its usage text and exits 1, like a `tsc` override without `--noEmit`.
    let s = Scenario::new(
        "unlocated-static",
        true,
        "node --test test/failing.test.ts",
        json!({"typescript/typecheck": "git"}),
    );
    let test = s.top.join("test/failing.test.ts");
    let text = std::fs::read_to_string(&test).unwrap();
    std::fs::write(&test, text.replace("shippingFee(1,", "shippingFee(29,")).unwrap();
    let next = refusal(steps::test_first(&s.ctx()), "typescript/typecheck");
    for text in [
        "Run `git`",
        "`.adlc/config.json` `staticChecks` entry `typescript/typecheck`",
    ] {
        assert!(next.contains(text), "{next}");
    }
    assert!(!s.state.join("frozen.json").exists());
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":"node --test test/failing.test.ts"},
            "staticChecks":{"typescript/typecheck":"git --version"}})
        .to_string(),
    )
    .unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
}

#[test]
fn located_diagnostics_are_file_and_location_errors_only() {
    use adlc_packs::steps::has_located_diagnostic;
    for located in [
        "src/a.ts(3,7): error TS2304: Cannot find name 'x'.",
        "src/a.ts:3:7 - error TS2304: Cannot find name 'x'.",
        "\x1b[96msrc/a.ts\x1b[0m:\x1b[93m3\x1b[0m:\x1b[93m7\x1b[0m - \x1b[91merror\x1b[0m TS2304: x",
        "error[E0425]: cannot find value `x`\n  --> src/lib.rs:3:7\n   |",
    ] {
        assert!(has_located_diagnostic(located), "{located}");
    }
    for unlocated in [
        "Version 5.9.2\ntsc: The TypeScript Compiler\n\nCOMMON COMMANDS\n  tsc --help",
        "usage: git [-v | --version] [-h | --help]",
        "error TS5083: Cannot read file 'tsconfig.json'.",
        "error: failed to parse manifest at `Cargo.toml`",
        "",
    ] {
        assert!(!has_located_diagnostic(unlocated), "{unlocated}");
    }
}

/// A stand-in test command. It fails when the core gave it no results file and
/// `ready.txt` is absent, so `test-first` sees red. Otherwise it writes the results that `mode` names.
const REPORT_SCRIPT: &str = r#"import { existsSync, writeFileSync } from "node:fs";
const out = process.env.ADLC_NEXT_TEST_RESULTS;
if (!out && !existsSync("ready.txt")) process.exit(1);
const body = {
  pass: '<testsuites><testsuite name="x"><testcase name="adds" classname="test/failing.test.ts"/></testsuite></testsuites>',
  skip: '<testsuites><testsuite name="x"><testcase name="adds" classname="test/failing.test.ts"><skipped/></testcase></testsuite></testsuites>',
  other: '<testsuites><testsuite name="x"><testcase name="adds" classname="test/other.test.ts"/></testsuite></testsuites>',
  empty: "",
}[process.argv[2]];
if (out && body !== undefined) writeFileSync(out, body);
"#;

/// Build with `test.results` set to `results` and a test command in `mode`.
fn build_with_results(label: &str, mode: &str, results: serde_json::Value, ready: bool) -> Verdict {
    let s = Scenario::with_files(
        label,
        true,
        &format!("node scripts/report.mjs {mode}"),
        json!({}),
        &[("scripts/report.mjs", REPORT_SCRIPT)],
    );
    let config =
        json!({"test": {"command": format!("node scripts/report.mjs {mode}"), "results": results}});
    std::fs::write(s.top.join(".adlc/config.json"), config.to_string()).unwrap();
    let file = s.top.join("test/failing.test.ts");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text + "\n// Changed test.\n").unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    if ready {
        std::fs::write(s.top.join("ready.txt"), "").unwrap();
    }
    steps::build(&s.ctx())
}

#[test]
fn a_repository_turns_on_per_test_results_for_the_typescript_pack() {
    if !support::needs_node(
        "a_repository_turns_on_per_test_results_for_the_typescript_pack",
        false,
    ) {
        return;
    }
    let on = json!({"typescript": "junit"});
    assert_eq!(
        build_with_results("results-pass", "pass", on.clone(), false),
        Verdict::Pass
    );
    for (mode, reason) in [
        ("skip", "was skipped or filtered out"),
        ("other", "no test case in the results names this file"),
        ("none", "no test case in the results names this file"),
        ("empty", "no test case in the results names this file"),
    ] {
        let verdict = build_with_results(&format!("results-{mode}"), mode, on.clone(), true);
        refusal(verdict, reason);
    }
    // Default: exit code only, so a command that writes no results still passes.
    assert_eq!(
        build_with_results("results-off", "none", json!({}), true),
        Verdict::Pass
    );
}
