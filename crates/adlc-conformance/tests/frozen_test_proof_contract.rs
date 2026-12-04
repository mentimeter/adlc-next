//! Contract: without a results file, `build` still checks the script behind the test
//! command and the result lines of `cargo test`. Mutation reports a test file that code
//! uses, and a lint rule refuses a test that reads a source file.

use adlc_conformance::vectors;
use std::fs;

/// The text of one contract section, with each run of whitespace as one space.
fn section(contract: &str, heading: &str) -> String {
    let start = contract
        .find(heading)
        .unwrap_or_else(|| panic!("contract must have {heading}"));
    let section = &contract[start..];
    let section = &section[..section[4..]
        .find("\n#")
        .map_or(section.len(), |end| end + 4)];
    section.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn contract() -> String {
    fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap()
}

/// Each test that `text` pins in the file at `path` exists there.
fn assert_pinned(text: &str, path: &str, names: &[&str]) {
    let source = fs::read_to_string(vectors::repo_root().join(path)).unwrap();
    for name in names {
        assert!(
            text.contains(&format!("`{name}`")),
            "section must pin {name}"
        );
        assert!(
            source.contains(&format!("fn {name}(")),
            "{path} must hold the test {name}"
        );
    }
}

#[test]
fn contract_describes_the_proof_of_frozen_tests_without_a_results_file() {
    let contract = contract();
    let proof = section(&contract, "#### Frozen tests without a results file");
    for text in [
        "Each check only refuses. It never makes a step pass.",
        "the text is identical at the run's base and in the working tree",
        "`<manager> test`, `<manager> run <name>` and, for pnpm and yarn, `<manager> <name>`",
        "`build` refuses before it runs a command when that `package.json` is a file at the run base and the text of the script differs in the working tree",
        "A removed script differs too.",
        "A script that the run base does not hold has no earlier text, so the change can add it.",
        "so a new script of that name refuses",
        "the owner changes it on the base branch and starts a new run",
        "The file is `<crate>/tests/<name>.rs` or `<crate>/tests/<name>/main.rs`, and `<crate>/Cargo.toml` names a package.",
        "At the run base, that `Cargo.toml` has no `[[test]]` table and no `autotests` key, so Cargo finds the file by its name.",
        "It has no target, test name filter or `--` argument, and no `-q` or `--quiet`.",
        "The crate is the root package, or a sure member of the root workspace.",
        "`ADLC_NEXT_CARGO_TEST_WRAPPER` is not set.",
        "The log of that command holds at least one result line.",
        "A function with `#[ignore]`, `#[cfg(…)]`, `#[cfg_attr(…)]` or another macro attribute has no name.",
        "A named test has no line that starts with `test <name> ... `, and each log of the covering commands is whole.",
        "The line of a named test says `ignored`.",
        "`<id>-full.log`, counts too",
        "the core reads the log of that rerun, `output/<step>/test-1.log` in the run folder",
        "(`[[test]]`, `autotests`, `test`, `harness`, `required-features`)",
        // The limits name the script, the manifest and the runner config.
        "These checks do not prove that every frozen test ran.",
        "**The script.** The core compares the text of one script.",
        "**The manifest.** Only Rust integration test files need result lines.",
        "a removed `mod` line that names such a frozen file",
        "**The runner config.** The core does not read a runner config, such as a vitest or jest config file or the `jest` and `vitest` keys of `package.json`.",
        "**The output.** The result lines come from the command's own output",
        "A command that is not a plain `cargo test`, such as `cargo nextest run`, keeps the exit code only.",
    ] {
        assert!(proof.contains(text), "section must describe {text:?}");
    }
    assert_pinned(
        &proof,
        "crates/adlc-packs/tests/support/test_proof_step.rs",
        &[
            "build_refuses_a_changed_script_behind_the_test_command",
            "build_allows_a_test_script_that_the_run_base_does_not_hold",
            "build_refuses_a_new_script_that_replaces_the_program_of_the_test_command",
            "build_refuses_a_frozen_cargo_test_without_a_result_line",
            "build_refuses_a_frozen_cargo_test_that_the_output_reports_as_ignored",
            "build_refuses_when_the_change_turns_the_frozen_test_target_off",
            "build_needs_no_result_line_when_the_base_manifest_sets_its_test_targets",
            "build_needs_no_result_line_for_a_test_that_the_frozen_file_ignores_or_gates",
            "build_keeps_the_exit_code_when_it_cannot_read_result_lines",
            "a_flaky_pass_reads_the_result_lines_of_the_whole_command_run",
            "a_reused_review_rerun_proves_the_frozen_tests_from_its_own_log",
        ],
    );
    let results = section(&contract, "#### Per-test results at `build`");
    assert!(
        results.contains(
            "With no format, `build` proves the frozen tests from the test command's exit code and from the checks of [frozen tests without a results file](#frozen-tests-without-a-results-file)."
        ),
        "the results section must point to the checks"
    );
    let reuse = section(&contract, "#### Build reuse of the quick test rerun");
    assert!(
        reuse.contains("then reads the log of the reused rerun"),
        "build reuse must say which log the result-line check reads"
    );
}

#[test]
fn contract_describes_test_files_that_code_uses() {
    let contract = contract();
    let files = section(&contract, "#### Mutation: files that are not mutated");
    for text in [
        "`skipped` with reason `test file that code uses` and with `usedBy`",
        "Mutation does not pass when code uses a changed test file.",
        "This holds also when other files have mutants.",
        "The summary starts with `Mutation not run: code uses a changed test file.`",
        "The core finds a use with text rules, not with a compiler.",
        "holds `import`, `require`, `from`, `include` or `#[path`",
        "the code file declares the module of the test file with `mod <name>;`",
        "So `#[cfg(test)] mod tests;` is no use.",
        "When a rule cannot tell, it names the file.",
    ] {
        assert!(files.contains(text), "section must describe {text:?}");
    }
    assert_pinned(
        &files,
        "crates/adlc-packs/tests/support/mutation_used_tests.rs",
        &[
            "mutation_reports_not_run_when_code_uses_a_changed_test_file",
            "mutation_passes_when_only_tests_use_a_changed_test_file",
        ],
    );
    let limits = section(&contract, "#### Mutation: known limits");
    for text in [
        "**Test files that code uses.** The rules read text.",
        "**Tests that read source text.**",
    ] {
        assert!(limits.contains(text), "limits must name {text:?}");
    }
}

#[test]
fn contract_describes_the_rule_for_tests_that_read_source_files() {
    let contract = contract();
    let rule = section(&contract, "#### The `test-reads-source-file` rule");
    for text in [
        "refuses a changed line of a test file that reads a source file",
        "`.rs`, `.ts`, `.tsx`, `.mts`, `.cts`, `.js`, `.jsx`, `.mjs` or `.cjs`",
        "`include!`, `include_str!` and `include_bytes!`",
        "`CARGO_MANIFEST_DIR`, `__dirname`, `__filename`, `import.meta` or `process.cwd()`",
        "is test data. The rule does not report it.",
        "It checks test files only, and it allows the usual reasoned ignore.",
        "The rule reads one line.",
    ] {
        assert!(rule.contains(text), "section must describe {text:?}");
    }
    let lint = section(&contract, "#### Mutation: new-test lint");
    assert!(
        lint.contains("The common rule `test-reads-source-file` (§11.3) is part of this lint."),
        "the new-test lint must name the rule"
    );
    // The rule and its vectors exist under the id that the contract names.
    let rules = fs::read_to_string(vectors::repo_root().join("crates/adlc-lint/rules/common.json"))
        .unwrap();
    let rules: serde_json::Value = serde_json::from_str(&rules).unwrap();
    let found = rules["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|rule| rule["id"] == "test-reads-source-file")
        .expect("the common rules must hold test-reads-source-file");
    assert_eq!(found["severity"], "error");
    assert_eq!(found["tests"], "only");
    let cases =
        fs::read_to_string(vectors::repo_root().join("conformance/vectors/lint/common.jsonl"))
            .unwrap();
    let (mut reported, mut clean) = (0, 0);
    for case in cases
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|case| case["for"] == "test-reads-source-file")
    {
        if case["expect"].as_array().unwrap().is_empty() {
            clean += 1;
        } else {
            reported += 1;
        }
    }
    assert!(
        reported >= 5 && clean >= 5,
        "{reported} reported, {clean} clean"
    );
}
