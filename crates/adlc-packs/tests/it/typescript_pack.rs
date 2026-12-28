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

/// A stand-in for the TypeScript compiler for rows that do not exercise the real install.
/// It reports the recorded TS2322 error when the changed source assigns a string to a number.
const FAKE_TSC: &str = r#"const fs = require("node:fs");
const path = require("node:path");
function walk(dir, found) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === "node_modules" || entry.name === ".git") continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) walk(full, found);
    else if (entry.name.endsWith(".ts")) found.push(full);
  }
}
const files = [];
walk(process.cwd(), files);
const bad = files.filter((file) => /:\s*number\s*=\s*['"]/.test(fs.readFileSync(file, "utf8")));
if (bad.length > 0) {
  const file = path.relative(process.cwd(), bad[0]).replaceAll("\\", "/");
  console.log(file + "(1,1): error TS2322: Type 'string' is not assignable to type 'number'.");
  process.exit(1);
}
process.exit(0);
"#;

/// Installs the stand-in compiler in the root package, without the real dependencies.
fn install_fake_tsc(top: &std::path::Path) {
    let package = top.join("node_modules/typescript");
    std::fs::create_dir_all(package.join("bin")).unwrap();
    std::fs::write(
        package.join("package.json"),
        "{\"name\":\"typescript\",\"version\":\"5.9.3\",\"bin\":{\"tsc\":\"bin/tsc\"}}\n",
    )
    .unwrap();
    std::fs::write(package.join("bin/tsc"), FAKE_TSC).unwrap();
}

#[test]
fn typescript_test_first_requires_red_and_build_runs_an_edited_test() {
    if !support::needs_node(
        "typescript_test_first_requires_red_and_build_runs_an_edited_test",
        false,
    ) {
        return;
    }
    // (test, red, the compiler installed under an alias that ships only `bin/tsc6`, fake)
    // One row runs the real compiler, one row the real alias install, one row the recorded
    // output for the passing test refusal.
    let mut rows = vec![
        ("passing", false, false, true),
        ("failing", true, false, false),
    ];
    if cfg!(unix) {
        rows.push(("failing", true, true, false));
    }
    for (test, red, alias, fake) in rows {
        if !fake
            && !support::needs_node(
                "typescript_test_first_requires_red_and_build_runs_an_edited_test",
                true,
            )
        {
            continue;
        }
        let command = if fake {
            "git --version".to_string()
        } else {
            format!("node --test test/{test}.test.ts")
        };
        let s = Scenario::new("red-edit", true, &command, json!({}));
        if fake {
            install_fake_tsc(&s.top);
        } else if alias {
            alias_tools(&s.top);
        } else {
            s.tools();
        }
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
            // Build runs the test as the builder left it. The gate comment names the change.
            let passing = std::fs::read_to_string(s.top.join("test/passing.test.ts")).unwrap();
            std::fs::write(&file, passing).unwrap();
            assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
        } else {
            refusal(steps::test_first(&s.ctx()), "passed; it must fail first");
        }
    }
}

/// The type and export rules of `test-first` on synthetic `tsc` diagnostics. A real node
/// test-first path stays in `adlc-next`'s `typescript_lifecycle` tests.
#[test]
fn test_first_type_and_export_diagnostic_rows() {
    if !support::needs_node("test_first_type_and_export_diagnostic_rows", false) {
        return;
    }
    const TSC: &str = r#"const fs = require('fs');
const args = process.argv.slice(2);
const pretty = args.includes('--pretty');
const read = (p) => { try { return fs.readFileSync(p, 'utf8'); } catch (e) { return ''; } };
const lineOf = (text, needle) => {
  const at = text.indexOf(needle);
  return at < 0 ? 1 : text.slice(0, at).split('\n').length;
};
const test = read('test/new.test.ts');
const src = read('src/shipping.ts');
const out = [];
if (test.includes("const bad: number = 'x'")) {
  out.push(`test/new.test.ts(${lineOf(test, 'const bad')},1): error TS2322: Type 'string' is not assignable to type 'number'.`);
}
const importLine = test.split('\n').find((line) => line.includes('freightFee') && line.includes("from '"));
if (importLine && importLine.includes("'node:test'")) {
  out.push(`test/new.test.ts(${lineOf(test, 'freightFee')},1): error TS2305: Module '"node:test"' has no exported member 'freightFee'.`);
} else if (importLine && importLine.includes('shipping.ts')) {
  out.push(`test/new.test.ts(${lineOf(test, 'freightFee')},1): error TS2305: Module '"../src/shipping.ts"' has no exported member 'freightFee'.`);
}
if (src.includes("const bad: number = 'x'")) {
  out.push(`src/shipping.ts(${lineOf(src, 'const bad')},1): error TS2322: Type 'string' is not assignable to type 'number'.`);
}
if (out.length === 0) process.exit(0);
for (const line of out) console.log(pretty ? `\u001b[96m${line}\u001b[0m` : line);
process.exit(1);
"#;
    const RED: &str = "import assert from 'node:assert/strict';\nimport test from 'node:test';\nimport { shippingFee } from '../src/shipping.ts';\ntest('freight at 30', () => assert.equal(shippingFee(30, false), 9900));\n";
    const TYPE_ERROR: &str = "\nconst bad: number = 'x';\n";
    let row = |name: &str, test_file: &str, source_suffix: &str| {
        let s = Scenario::new(name, true, "node --test test/new.test.ts", json!({}));
        let tsc = s.top.join("node_modules/typescript/bin/tsc");
        std::fs::create_dir_all(tsc.parent().unwrap()).unwrap();
        std::fs::write(&tsc, TSC).unwrap();
        std::fs::write(s.top.join("test/new.test.ts"), test_file).unwrap();
        if !source_suffix.is_empty() {
            s.change_source(source_suffix);
        }
        s
    };
    // A new test with a type error is refused before the test command runs.
    let s = row("ts-type-error", &format!("{RED}{TYPE_ERROR}"), "");
    let message = match steps::test_first(&s.ctx()) {
        Verdict::NotReady { message, .. } => message,
        other => panic!("expected refusal, got {other:?}"),
    };
    assert!(message.contains("TS2322"), "{message}");
    assert!(message.contains("test/new.test.ts"), "{message}");
    assert!(!s.state.join("frozen.json").exists());
    // A missing export from a relative module is allowed in a new test.
    let missing_relative = RED.replace("shippingFee", "freightFee");
    let s = row("ts-missing-relative", &missing_relative, "");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    // A missing export from a non-relative module is refused.
    let missing_builtin = RED.replace(
        "import test from 'node:test';",
        "import { freightFee as test } from 'node:test';",
    );
    let s = row("ts-missing-builtin", &missing_builtin, "");
    let message = match steps::test_first(&s.ctx()) {
        Verdict::NotReady { message, .. } => message,
        other => panic!("expected refusal, got {other:?}"),
    };
    assert!(
        message.contains("typescript/typecheck") && message.contains("TS2305"),
        "{message}"
    );
    // A type error beside a relative missing export is refused and the missing export is not
    // reported as the cause.
    let s = row(
        "ts-type-beside-missing",
        &format!("{}{TYPE_ERROR}", missing_relative),
        "",
    );
    let message = match steps::test_first(&s.ctx()) {
        Verdict::NotReady { message, .. } => message,
        other => panic!("expected refusal, got {other:?}"),
    };
    assert!(message.contains("TS2322"), "{message}");
    assert!(!message.contains("TS2305"), "{message}");
    // A type error outside the test file is left to static checks.
    let s = row("ts-source-error", RED, TYPE_ERROR);
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let log = std::fs::read_to_string(s.state.join("output/test-first/typescript-typecheck.log"))
        .unwrap();
    assert!(
        log.contains("src/shipping.ts") && log.contains("TS2322"),
        "{log}"
    );
    // A lint error in the new test is refused.
    let s = row("ts-lint-error", &format!("// @ts-nocheck\n{RED}"), "");
    let message = match steps::test_first(&s.ctx()) {
        Verdict::NotReady { message, .. } => message,
        other => panic!("expected refusal, got {other:?}"),
    };
    assert!(
        message.contains("typescript/security-lint") && message.contains("lint-off-blanket"),
        "{message}"
    );
}

/// Installs the fixture's compiler under a package alias that ships only `bin/tsc6`, which
/// loads the real compiler, and names that file in its `bin` field.
fn alias_tools(top: &std::path::Path) {
    let installed = support::typescript_repo()
        .join("node_modules")
        .canonicalize()
        .unwrap();
    let package = top.join("node_modules/typescript");
    std::fs::create_dir_all(package.join("bin")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(installed.join("@types"), top.join("node_modules/@types")).unwrap();
    std::fs::write(
        package.join("package.json"),
        "{\"name\":\"@example/typescript6\",\"version\":\"6.0.2\",\"bin\":{\"tsc6\":\"bin/tsc6\"}}\n",
    )
    .unwrap();
    let compiler = installed.join("typescript/lib/tsc.js");
    std::fs::write(
        package.join("bin/tsc6"),
        format!("require({:?});\n", compiler.to_str().unwrap()),
    )
    .unwrap();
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
    // The done-when checks run before the test command, so the missing tool is in a check.
    let s = Scenario::new("mixed-build-failures", false, "node --version", json!({}));
    std::fs::write(
        s.top.join("missing.cjs"),
        "console.error(\"Cannot find module 'node_modules/typescript/bin/tsc'\"); process.exit(1);",
    )
    .unwrap();
    s.spec("node missing.cjs", "node --test test/failing.test.ts");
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
fn test_first_requires_the_marker_and_tool_on_one_line() {
    if !support::needs_node("test_first_requires_the_marker_and_tool_on_one_line", false) {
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
    setup_refusal(outcome, "node_modules/typescript/bin/tsc");
    std::fs::write(
        &script,
        "console.error('Cannot find module\\n/scratch/node_modules/typescript/bin/tsc'); process.exit(1);",
    )
    .unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
}

const NESTED_TOOL: &str = "require('fs').appendFileSync(require('path').join(__dirname, 'ran.txt'), process.cwd() + '\\n');\n";

/// A test that fails while `needsSignature` is changed from `>=` to `<`.
const RED_NEW_TEST: &str = "import assert from 'node:assert/strict';\nimport test from 'node:test';\nimport { needsSignature } from '../src/shipping.ts';\ntest('signature boundary', () => assert.equal(needsSignature(20000, false), true));\n";

/// A scenario whose `src` folder is a nested package, as in a repository whose
/// root `package.json` has no dependencies.
fn nested_package(
    label: &str,
    required: bool,
    command: &str,
    overrides: serde_json::Value,
) -> Scenario {
    Scenario::with_files(
        label,
        required,
        command,
        overrides,
        &[
            (
                "src/package.json",
                "{\"name\":\"nested\",\"private\":true}\n",
            ),
            ("src/.gitignore", "node_modules/\n"),
        ],
    )
}

/// Installs a stand-in for the TypeScript compiler in the nested package. It writes
/// the folder it ran in to `ran.txt` beside it.
fn install_nested_tool(s: &Scenario) {
    let path = s.top.join("src/node_modules/typescript/bin/tsc");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, NESTED_TOOL).unwrap();
}

/// Installs the stand-in under a package alias, as a TypeScript 6 build does: the package
/// ships only `bin/tsc6`, and its `bin` field names that file.
fn install_nested_alias(s: &Scenario) {
    let package = s.top.join("src/node_modules/typescript");
    std::fs::create_dir_all(package.join("bin")).unwrap();
    std::fs::write(
        package.join("package.json"),
        "{\"name\":\"@example/typescript6\",\"version\":\"6.0.2\",\"bin\":{\"tsc6\":\"bin/tsc6\"}}\n",
    )
    .unwrap();
    std::fs::write(package.join("bin/tsc6"), NESTED_TOOL).unwrap();
}

/// Installs the compiler in a scenario.
type Install = fn(&Scenario);

/// The ways the compiler can be installed: under its own name, or under an alias whose
/// `bin` field names another file.
const INSTALLS: [(&str, Install); 2] =
    [("tsc", install_nested_tool), ("tsc6", install_nested_alias)];

/// Asserts that the nested tool ran, first in the nested package.
fn assert_nested_tool_ran(s: &Scenario, what: &str) {
    let ran = std::fs::read_to_string(s.top.join("src/node_modules/typescript/bin/ran.txt"))
        .unwrap_or_else(|_| panic!("the nested {what} ran"));
    let first = std::path::Path::new(ran.lines().next().unwrap());
    assert_eq!(
        first.canonicalize().unwrap(),
        s.top.join("src").canonicalize().unwrap(),
        "{what} must start in the nested package"
    );
}

#[test]
fn mutation_runs_the_syntax_tool_of_the_nearest_package_and_names_it_when_missing() {
    if !support::needs_node(
        "mutation_runs_the_syntax_tool_of_the_nearest_package_and_names_it_when_missing",
        false,
    ) {
        return;
    }
    for (what, install) in INSTALLS {
        // Mutation reaches the baseline.
        let s = nested_package(
            &format!("mutation-nested-{what}"),
            true,
            "node --test test/strong.test.ts",
            json!({"typescript/typecheck":"node --version"}),
        );
        let source = s.top.join("src/shipping.ts");
        let original = std::fs::read_to_string(&source).unwrap();
        std::fs::write(&source, original.replace(">=", "<")).unwrap();
        std::fs::write(s.top.join("test/new.test.ts"), RED_NEW_TEST).unwrap();
        assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
        std::fs::write(
            &source,
            original.replace("valueCents >= 20000", "(valueCents >= 20000)"),
        )
        .unwrap();
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
        let outcome = steps::mutation(&s.ctx());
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
        install(&s);
        let outcome = steps::mutation(&s.ctx());
        assert!(
            !matches!(outcome, Verdict::Setup { .. }),
            "{what}: the nested tool must satisfy setup, got {outcome:?}"
        );
        assert_nested_tool_ran(&s, "syntaxCheck");
    }
}

/// A pack that steps aside mutates none of its files and runs no `syntaxCheck` (contract
/// §11.1, "Packs that step aside").
#[test]
fn mutation_skips_the_files_of_a_pack_that_steps_aside() {
    if !support::needs_node("mutation_skips_the_files_of_a_pack_that_steps_aside", false) {
        return;
    }
    let s = Scenario::with_files(
        "mutation-set-aside",
        true,
        "node --test test/strong.test.ts",
        json!({}),
        &[("deno.json", "{}\n")],
    );
    let source = s.top.join("src/shipping.ts");
    let original = std::fs::read_to_string(&source).unwrap();
    std::fs::write(&source, original.replace(">=", "<")).unwrap();
    std::fs::write(s.top.join("test/new.test.ts"), RED_NEW_TEST).unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    std::fs::write(
        &source,
        original.replace("valueCents >= 20000", "(valueCents >= 20000)"),
    )
    .unwrap();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::mutation(&s.ctx()), Verdict::Pass);
    let result: serde_json::Value =
        serde_json::from_slice(&std::fs::read(s.state.join("mutation/result.json")).unwrap())
            .unwrap();
    assert!(
        result["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["file"] == "src/shipping.ts" && entry["reason"] == "pack set aside"),
        "{result}"
    );
}

#[test]
fn scoped_script_runs_at_test_first_and_static_checks_and_is_rebuilt_as_evidence() {
    if !support::needs_node("scoped_script_runs_at_test_first_and_static_checks", false) {
        return;
    }
    for script in ["typecheck:affected", "typecheck"] {
        let s = Scenario::new(
            "scoped",
            true,
            "node --test test/failing.test.ts",
            json!({}),
        );
        write_script(&s, script, "node scoped.mjs");
        record_script_base(&s);
        let test = s.top.join("test/failing.test.ts");
        let text = std::fs::read_to_string(&test).unwrap();
        std::fs::write(&test, text.replace("shippingFee(1,", "shippingFee(29,")).unwrap();
        assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass, "{script}");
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
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{script}");
        assert_eq!(steps::static_checks(&s.ctx()), Verdict::Pass, "{script}");
        assert_scoped_marker(&s, "static-checks");
        let expected =
            [json!({"check":"typescript/typecheck","command":format!("npm run {script}")})];
        assert_eq!(steps::replaced_checks(&s.state).unwrap(), expected);
        std::fs::write(s.state.join("static-checks.json"), "[]").unwrap();
        assert_eq!(
            steps::statement_replaced_checks(&s.top, &s.state).unwrap(),
            expected
        );
    }
}

#[test]
fn scoped_script_falls_back_when_absent_added_or_edited() {
    if !support::needs_node(
        "scoped_script_falls_back_when_absent_added_or_edited",
        false,
    ) {
        return;
    }
    // The `absent` case is the shipped type check: it refuses a type error and accepts valid code.
    for case in ["absent", "edited"] {
        let s = Scenario::new(case, false, "node --version", json!({}));
        if case == "edited" {
            write_scoped_script(&s, "node scoped.mjs");
            record_script_base(&s);
        }
        if case != "absent" {
            write_scoped_script(&s, "node scoped.mjs changed");
        }
        install_fake_tsc(&s.top);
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

    for (label, before, after, lockfile, expected) in [
        (
            "only typecheck",
            json!({"typecheck":"node check.mjs"}),
            json!({"typecheck":"node check.mjs"}),
            None,
            "npm run typecheck",
        ),
        (
            "pnpm typecheck",
            json!({"typecheck":"node check.mjs"}),
            json!({"typecheck":"node check.mjs"}),
            Some("pnpm-lock.yaml"),
            "pnpm run typecheck",
        ),
        (
            "yarn typecheck",
            json!({"typecheck":"node check.mjs"}),
            json!({"typecheck":"node check.mjs"}),
            Some("yarn.lock"),
            "yarn run typecheck",
        ),
        (
            "bun typecheck",
            json!({"typecheck":"node check.mjs"}),
            json!({"typecheck":"node check.mjs"}),
            Some("bun.lock"),
            "bun run typecheck",
        ),
        (
            "both",
            json!({"typecheck:affected":"node affected.mjs","typecheck":"node check.mjs"}),
            json!({"typecheck:affected":"node affected.mjs","typecheck":"node check.mjs"}),
            None,
            "npm run typecheck:affected",
        ),
        (
            "neither",
            json!({}),
            json!({}),
            None,
            check.command.as_str(),
        ),
        (
            "edited typecheck",
            json!({"typecheck":"node check.mjs"}),
            json!({"typecheck":"node changed.mjs"}),
            None,
            check.command.as_str(),
        ),
        (
            "edited preferred",
            json!({"typecheck:affected":"node affected.mjs","typecheck":"node check.mjs"}),
            json!({"typecheck:affected":"node changed.mjs","typecheck":"node check.mjs"}),
            None,
            "npm run typecheck",
        ),
    ] {
        let scenario = Scenario::new(label, false, "node --version", json!({}));
        let package = scenario.top.join("package.json");
        let mut value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&package).unwrap()).unwrap();
        value["scripts"] = before;
        std::fs::write(&package, value.to_string()).unwrap();
        if let Some(lockfile) = lockfile {
            std::fs::write(scenario.top.join(lockfile), "").unwrap();
        }
        record_script_base(&scenario);
        value["scripts"] = after;
        std::fs::write(&package, value.to_string()).unwrap();
        let base = adlc_packs::changes::base(&scenario.state).unwrap();
        let resolved = Resolver::new(&scenario.top, &base, &Default::default())
            .resolve("typescript/typecheck", check)
            .command
            .into_owned();
        assert_eq!(resolved, expected, "{label}");
    }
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
    write_script(s, "typecheck:affected", command);
}

fn write_script(s: &Scenario, name: &str, command: &str) {
    let file = s.top.join("package.json");
    let mut package: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    package["scripts"] = json!({(name): command});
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

/// A root marker of `setAsideBy` at the run base sets the pack's command checks and their
/// tool setup aside (contract §11.1, "Packs that step aside"). A marker that only the change
/// adds does not.
#[test]
fn a_set_aside_marker_at_the_run_base_skips_the_type_check_and_its_setup() {
    if !support::needs_node(
        "a_set_aside_marker_at_the_run_base_skips_the_type_check_and_its_setup",
        false,
    ) {
        return;
    }
    // The name, the files at the run base, the files that the change adds, and whether the
    // type check and its setup are set aside.
    type Row = (
        &'static str,
        &'static [(&'static str, &'static str)],
        &'static [(&'static str, &'static str)],
        bool,
    );
    let rows: [Row; 4] = [
        ("no marker", &[], &[], false),
        ("deno.json", &[("deno.json", "{}\n")], &[], true),
        (
            "deno.jsonc",
            &[("deno.jsonc", "// Synthetic.\n{}\n")],
            &[],
            true,
        ),
        (
            "marker only in the change",
            &[],
            &[("deno.json", "{}\n")],
            false,
        ),
    ];
    for (name, base, added, aside) in rows {
        let s = Scenario::with_files("set-aside", false, "node --version", json!({}), base);
        for (file, text) in added {
            std::fs::write(s.top.join(file), text).unwrap();
        }
        s.change_source("\n// Changed source.\n");
        s.built();
        let outcome = steps::static_checks(&s.ctx());
        let instruction = steps::static_check_instruction(&s.top, &s.state)
            .unwrap()
            .unwrap_or_default();
        if aside {
            assert_eq!(outcome, Verdict::Pass, "{name}");
            assert!(
                instruction.contains("typescript/typecheck does not run"),
                "{name}: {instruction}"
            );
        } else {
            setup_refusal(outcome, "typescript/typecheck");
            assert!(
                !instruction.contains("typescript/typecheck does not run"),
                "{name}: {instruction}"
            );
        }
    }
}

#[test]
fn static_checks_run_the_shipped_type_check_in_the_nearest_package_and_name_it_when_missing() {
    if !support::needs_node(
        "static_checks_run_the_shipped_type_check_in_the_nearest_package_and_name_it_when_missing",
        false,
    ) {
        return;
    }
    for (what, install) in INSTALLS {
        let s = nested_package(
            &format!("static-nested-{what}"),
            false,
            "node --version",
            json!({}),
        );
        s.change_source("\n// Changed source.\n");
        s.built();
        let outcome = steps::static_checks(&s.ctx());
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
        install(&s);
        assert_eq!(steps::static_checks(&s.ctx()), Verdict::Pass, "{what}");
        assert_nested_tool_ran(&s, "type check");
    }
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
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":"node --test test/failing.test.ts"},
            "staticChecks":{"typescript/typecheck":"git --version"}})
        .to_string(),
    )
    .unwrap();
    support::commit_config(&s.top);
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
        "packages/billing/tests/test_refund.py:5: error: Cannot find implementation or library stub for module named \"billing.refund\"  [import-not-found]",
        "tests/test_a.py:3:5: error: Incompatible types in assignment  [assignment]",
        "C:\\repo\\tests\\test_a.py:3: error: Name \"x\" is not defined  [name-defined]",
        "tests/test_a.py:3:5:3:9: error: x  [misc]",
    ] {
        assert!(has_located_diagnostic(located), "{located}");
    }
    for unlocated in [
        "Version 5.9.2\ntsc: The TypeScript Compiler\n\nCOMMON COMMANDS\n  tsc --help",
        "usage: git [-v | --version] [-h | --help]",
        "error TS5083: Cannot read file 'tsconfig.json'.",
        "error: failed to parse manifest at `Cargo.toml`",
        "tests/test_a.py:5: note: See https://mypy.readthedocs.io/en/stable/running_mypy.html#missing-imports",
        "mypy: error: Missing target module, package, files, or command.",
        "Found 1 error in 1 file (checked 3 source files)",
        "usage: mypy [-h] [-v] [-V]",
        "",
    ] {
        assert!(!has_located_diagnostic(unlocated), "{unlocated}");
    }
}

/// A stand-in test command. It fails when ADLC gave it no results file and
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
    let config = json!({
        "test": {
            "command": format!("node scripts/report.mjs {mode}"),
            "results": results,
            "selection": "configured"
        }
    });
    std::fs::write(s.top.join(".adlc/config.json"), config.to_string()).unwrap();
    support::commit_config(&s.top);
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

/// Each row: a wrong `build` of the first related form of the TypeScript pack, and the case it pins.
#[test]
fn a_build_form_names_its_files_once_and_has_no_package() {
    let text = String::from_utf8(
        adlc_packs::manifest::builtin_file("typescript", "pack.json")
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(adlc_packs::manifest::parse("typescript", &text).is_ok());
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let rust = String::from_utf8(
        adlc_packs::manifest::builtin_file("rust", "pack.json")
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    let mut with_package: serde_json::Value = serde_json::from_str(&rust).unwrap();
    with_package["mutation"]["related"][0]["build"] = json!({"args": ["{files}"]});
    let rows = [
        (json!({"args": ["related"]}), "no {files}"),
        (json!({"args": ["{files}", "{files}"]}), "{files} twice"),
        (
            json!({"args": ["{file}", "{files}"]}),
            "another placeholder",
        ),
        (
            json!({"args": ["{files}"], "buildFiles": ["/vitest.config.*"]}),
            "an absolute glob",
        ),
    ];
    for (wrong, why) in rows {
        let mut value = value.clone();
        value["mutation"]["related"][0]["build"] = wrong;
        let error = adlc_packs::manifest::parse("typescript", &value.to_string())
            .expect_err(why)
            .message;
        assert!(
            error.contains("only a form without package has build"),
            "{why}: {error}"
        );
    }
    let error = adlc_packs::manifest::parse("rust", &with_package.to_string())
        .expect_err("a form with package")
        .message;
    assert!(
        error.contains("only a form without package has build"),
        "{error}"
    );
}
