use adlc_conformance::vectors;
use serde_json::{Value, json};
use std::fs;

/// The contract with each run of white space as one space, so a line break in a sentence
/// does not hide it.
fn contract() -> String {
    fs::read_to_string(vectors::repo_root().join("docs/contract.md"))
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The contract's section on covering tests.
fn section(contract: &str) -> &str {
    let start = contract.find("#### Mutation: covering tests").unwrap();
    let end = contract[start..].find("#### Mutation: carry-over").unwrap();
    &contract[start..start + end]
}

#[test]
fn coverage_contract_matches_the_rust_pack() {
    let root = vectors::repo_root();
    let contract = contract();
    let section = section(&contract);
    let pack: Value =
        serde_json::from_slice(&fs::read(root.join("packs/rust/pack.json")).unwrap()).unwrap();
    let forms = pack["mutation"]["related"].as_array().unwrap();
    assert_eq!(forms.len(), 1);
    let form = &forms[0];
    // Coverage belongs to a form with a package, and the command keeps that form's words.
    assert!(form["package"].is_object());
    let coverage = &form["coverage"];
    assert_eq!(
        coverage["env"],
        json!([
            {"name":"RUSTFLAGS","value":"-C instrument-coverage"},
            {"name":"CARGO_TARGET_DIR","value":"{dir}/build"},
            {"name":"LLVM_PROFILE_FILE","value":"{dir}/raw/%m.profraw"}
        ])
    );
    assert_eq!(
        coverage["list"],
        json!(["--no-run", "--message-format=json"])
    );
    assert_eq!(
        coverage["units"],
        json!([
            {"kind":"lib","select":["--lib"]},
            {"kind":"test","select":["--test","{name}"]},
            {"kind":"bin","select":["--bin","{name}"]}
        ])
    );
    assert_eq!(coverage["objects"], json!(["bin"]));
    assert_eq!(coverage["object"], json!(["-object", "{object}"]));
    assert_eq!(
        coverage["tools"],
        json!({"dir":["rustc","--print","target-libdir"],"relative":"../bin"})
    );
    assert_eq!(
        coverage["merge"],
        json!([
            "llvm-profdata",
            "merge",
            "-sparse",
            "-o",
            "{profile}",
            "{raw}"
        ])
    );
    assert_eq!(
        coverage["report"],
        json!([
            "llvm-cov",
            "export",
            "-format=lcov",
            "-instr-profile",
            "{profile}",
            "{objects}",
            "-sources",
            "{sources}"
        ])
    );
    assert_eq!(coverage["fix"], "Run `rustup component add llvm-tools`.");
    // The words of the pack are the words of the contract.
    for text in [
        "`--lib`, `--test <name>` or `--bin <name>`",
        "`rustc --print target-libdir`, then `../bin`",
        "the full command with `--no-run --message-format=json`",
        "`llvm-profdata merge -sparse -o <profile> <raw folder>`",
        "`llvm-cov export -format=lcov -instr-profile <profile> -object <program>… -sources <files>`",
    ] {
        assert!(section.contains(text), "contract must describe {text}");
    }
    // The TypeScript pack has no coverage form, so its mutants run as before.
    let typescript: Value =
        serde_json::from_slice(&fs::read(root.join("packs/typescript/pack.json")).unwrap())
            .unwrap();
    for form in typescript["mutation"]["related"].as_array().unwrap() {
        assert!(form.get("coverage").is_none(), "{form}");
    }
    // The pack form is in the list of pack data, with each field.
    for field in [
        "`mutation.related[].coverage`, for a form with `package` only",
        "`env`",
        "`list`",
        "`units`",
        "`objects`",
        "`object`",
        "`tools`",
        "`merge` and `report`",
        "`fix`",
    ] {
        assert!(contract.contains(field), "contract must list {field}");
    }
}

#[test]
fn coverage_contract_states_each_rule_that_keeps_the_verdict() {
    let contract = contract();
    let section = section(&contract);
    for rule in [
        "Coverage only chooses which tests run first. It never decides an outcome.",
        "The covering tests can only kill a mutant.",
        "of a test that passed in the baseline of the full command. Then that test, run alone, fails with the same line.",
        "A kill also needs a proof that the test passes alone without the mutant, in the build that the mutants use.",
        "The `syntaxCheck` never makes a kill here.",
        "mutant is `survived` only after the full command passed.",
        "A mutant on a line that no measured unit runs has no covering tests. It runs the full command at once.",
        "So a measurement with such a unit chooses no tests",
        "Until every unit is measured, the record chooses no tests",
        "at least 4 pending mutants, and an estimate of at least 600 s",
        "The measurement may use at most half of the time left when it starts.",
        "A program of the same name on `PATH` does not count.",
        "Doctor does not look for the programs, because it never runs a pack command",
    ] {
        assert!(section.contains(rule), "contract must state: {rule}");
    }
    // Doctor's own rule stands.
    assert!(contract.contains("- It never runs a pack command."));
    assert!(!contract.contains("pack-coverage"));
}

#[test]
fn coverage_contract_names_its_checks() {
    let root = vectors::repo_root();
    let contract = contract();
    let section = section(&contract);
    // Each check that the section names exists in the file that it names.
    for (file, tests) in [
        (
            "crates/adlc-packs/src/mutation/coverage_tests.rs",
            &[
                "only_a_named_baseline_test_that_fails_again_alone_is_a_kill_by_the_covering_tests",
                "a_test_that_fails_alone_without_the_mutant_never_kills_by_the_covering_tests",
                "a_full_run_after_the_covering_tests_without_its_full_limit_stays_pending",
                "a_mutant_without_a_covering_unit_runs_the_full_command_at_once",
                "measurement_keeps_the_units_that_pass_and_the_mutated_lines_they_run",
                "measurement_is_cut_at_its_share_of_the_time_and_a_later_call_measures_the_rest",
                "mutants_that_run_the_selected_command_measure_it_and_add_the_words_at_its_end",
                "few_pending_mutants_measure_nothing",
                "pending_full_runs_that_would_take_little_time_measure_nothing",
                "missing_programs_and_failed_lists_give_a_note_and_no_covering_tests",
                "a_saved_kill_by_covering_tests_needs_its_measurement_and_related_baseline",
            ][..],
        ),
        (
            "crates/adlc-packs/tests/it/mutation_coverage.rs",
            &[
                "rust_coverage_run_of_the_workspace_decides_each_kind_of_mutant",
                "rust_mutant_runs_only_the_test_targets_that_cover_its_line",
                "rust_mutant_that_the_covering_tests_do_not_kill_runs_the_full_command",
                "rust_mutant_on_a_line_that_no_unit_covers_survives_only_after_the_full_command",
                "rust_target_that_fails_alone_never_kills_a_mutant",
                "rust_run_with_few_mutants_measures_no_coverage",
            ][..],
        ),
    ] {
        let source = fs::read_to_string(root.join(file)).unwrap();
        for test in tests {
            assert!(
                section.contains(&format!("`{test}`")),
                "contract must name {test}"
            );
            assert!(
                source.contains(&format!("fn {test}(")),
                "{file} must hold {test}"
            );
        }
    }
    // The pack schema accepts the form and refuses an unknown key in it.
    let schema =
        fs::read_to_string(root.join("crates/adlc-packs/schema/adlc.pack-1.schema.json")).unwrap();
    let schema: Value = serde_json::from_str(&schema).unwrap();
    let form = &schema["properties"]["mutation"]["properties"]["related"]["items"]["properties"]["coverage"];
    assert_eq!(form["additionalProperties"], false);
    assert_eq!(
        form["required"],
        json!(["env", "list", "units", "object", "merge", "report", "fix"])
    );
}
