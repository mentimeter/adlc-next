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

/// The contract's section on the switched build.
fn section(contract: &str) -> &str {
    let start = contract.find("#### Mutation: switched build").unwrap();
    let end = contract[start..]
        .find("#### Mutation: covering tests")
        .unwrap();
    &contract[start..start + end]
}

#[test]
fn switched_contract_matches_the_rust_pack() {
    let root = vectors::repo_root();
    let contract = contract();
    let pack: Value =
        serde_json::from_slice(&fs::read(root.join("packs/rust/pack.json")).unwrap()).unwrap();
    let forms = pack["mutation"]["related"].as_array().unwrap();
    assert_eq!(forms.len(), 1);
    // The switch form belongs to a form with a package, beside its coverage form.
    assert!(forms[0]["package"].is_object() && forms[0]["coverage"].is_object());
    assert_eq!(
        forms[0]["switch"],
        json!({
            "env": [{"name":"CARGO_TARGET_DIR","value":"{dir}/build"}],
            "list": ["--no-run", "--message-format=json"],
            "units": [
                {"kind":"lib","select":["--lib"]},
                {"kind":"test","select":["--test","{name}"]},
                {"kind":"bin","select":["--bin","{name}"]}
            ],
            "rest": ["--doc"],
            "check": {"args":["--message-format=short"],"error":": error"},
            "workers": {"threads":"RUST_TEST_THREADS"}
        })
    );
    // A kill needs the line of a failed test, and a broken copy needs the syntax check.
    assert!(pack["mutation"]["stopAt"].is_object() && pack["syntaxCheck"].is_string());
    // Every rule of the pack has a switch template and a node for it.
    let rules: Value =
        serde_json::from_slice(&fs::read(root.join("packs/rust/rules.json")).unwrap()).unwrap();
    let templates = rules["switch"].as_object().unwrap();
    for rule in rules["rules"].as_array().unwrap() {
        let name = rule["switch"].as_str().unwrap_or_else(|| panic!("{rule}"));
        assert!(templates.contains_key(name), "{rule}");
        assert!(rule["query"].as_str().unwrap().contains("@wrap"), "{rule}");
    }
    for template in templates.values().map(|text| text.as_str().unwrap()) {
        // The switch reads the active mutant from a file whose path is fixed in the source.
        // The variable only names the reach record.
        assert!(
            template.contains("read_to_string(\"{dir}/active\")"),
            "{template}"
        );
        assert!(
            template.contains("::std::env::var(\"{name}\")"),
            "{template}"
        );
        assert!(template.contains("\"{dir}/reach/{unit}\""), "{template}");
        assert!(template.contains("\"none\""), "{template}");
        // Without the variable, the switch reads its unit from the unit file, and writes no
        // thread name.
        assert!(
            template.contains("::std::fs::read_to_string(\"{dir}/unit\")")
                && template.contains("if own {"),
            "{template}"
        );
        // In record mode, each thread writes its name once, so the core can name the test.
        assert!(
            template.contains("::std::thread::current()")
                && template.contains("::std::thread_local!")
                && template.contains("format!(\"{id}\\t{}\\t{}\\n\""),
            "{template}"
        );
        assert!(template.contains("::std::process::abort()"), "{template}");
        // While workers run, a process reads its worker's value: from its own variable, or
        // from the nearest parent that has it. A process that finds neither says so.
        assert!(
            template.contains("if active.trim() == \"workers\"")
                && template.contains("::std::env::var(\"{name}_ON\")")
                && template.contains("format!(\"/proc/{}/environ\", pid)")
                && template.contains("strip_prefix(b\"{name}_ON=\")")
                && template.contains("open(\"{dir}/stray\")"),
            "{template}"
        );
        assert!(!template.contains('\n'));
        for placeholder in ["{id}", "{mutated}", "{original}"] {
            assert!(template.contains(placeholder), "{template}");
        }
    }
    // The pack form and the rule data are in the lists of pack data, with each field.
    for field in [
        "`mutation.related[].switch`, for a form with `package` or `files`",
        "A form without `files` needs `env`, `list` and `units`.",
        "`files` is optional. It holds the words that run the named test files in place of the form's `args`. It contains `{files}` once, as its own word.",
        "`check` has `args` and `error`, and an optional `command`.",
        "`rest` is optional.",
        "`workers` is optional, for a form without `files`.",
        "The rules file may hold `switch`, a set of named **switch templates**",
        "its query then also captures `@wrap`",
        "It holds `{id}`, and `{mutated}` and `{original}` once each.",
    ] {
        assert!(contract.contains(field), "contract must list {field}");
    }
}

#[test]
fn switched_contract_matches_the_typescript_pack() {
    let root = vectors::repo_root();
    let contract = contract();
    let section = section(&contract);
    let pack: Value =
        serde_json::from_slice(&fs::read(root.join("packs/typescript/pack.json")).unwrap())
            .unwrap();
    let check = json!({
        "command": "node node_modules/typescript/bin/tsc --noEmit",
        "args": ["--pretty", "false"],
        "error": ": error TS"
    });
    // Each form names its test files in place of its arguments, and checks the types.
    let forms = pack["mutation"]["related"].as_array().unwrap();
    let switch = |ends: Value| {
        forms
            .iter()
            .find(|form| form["endsWith"] == ends)
            .map(|form| form["switch"].clone())
            .unwrap()
    };
    assert_eq!(
        switch(json!(["vitest", "run"])),
        json!({"files": ["run", "{files}", "--isolate"], "check": check})
    );
    assert_eq!(
        switch(json!(["jest"])),
        json!({"files": ["--runTestsByPath", "{files}"], "check": check})
    );
    assert!(forms.iter().all(|form| form["switch"].is_object()));
    // The kill reads the report of a test file, so the pack has no failed-test line.
    assert!(pack["mutation"]["stopAt"].is_null() && pack["syntaxCheck"].is_string());
    let rules: Value =
        serde_json::from_slice(&fs::read(root.join("packs/typescript/rules.json")).unwrap())
            .unwrap();
    let templates = rules["switch"].as_object().unwrap();
    for rule in rules["rules"].as_array().unwrap() {
        let name = rule["switch"].as_str().unwrap_or_else(|| panic!("{rule}"));
        assert!(templates.contains_key(name), "{rule}");
        assert!(rule["query"].as_str().unwrap().contains("@wrap"), "{rule}");
    }
    for template in templates.values().map(|text| text.as_str().unwrap()) {
        // The switch reads the same file as the Rust switch, once in each realm, through
        // `node:fs`. The variable only names the reach record.
        for part in [
            "getBuiltinModule?.(\"node:fs\")",
            "throw new Error(",
            "fs.readFileSync(\"{dir}/active\", \"utf8\")",
            "p.env.{name}",
            "\"{dir}/reach/\"",
            "\"none\"",
            "p.abort()",
            "(globalThis as any).{name} ??=",
            "(\"{id}\")",
            "{mutated}",
            "{original}",
        ] {
            assert!(template.contains(part), "{part}: {template}");
        }
        assert!(!template.contains('\n'));
    }
    for rule in [
        "The Rust and TypeScript packs do.",
        "The template of the TypeScript pack reads the same file, with the same values",
        "Without `node:fs`, the switch throws an error, so the run fails.",
        "The TypeScript forms of Vitest and Jest name their test files with `files`",
        "The runner does not check the types, so the check runs before any test runs on the copy.",
        "So a mutant that does not type-check behind its switch is dropped and runs the classic path.",
        "Each test file in its whole, passing report is a unit.",
        "The run is also the baseline of the whole command",
        "Run alone, the report must name only that file.",
        "When the run with the switch on was that file alone, it is also the run of that file alone with the switch on.",
        "the file that reaches the fewest mutants runs alone first.",
        "The mutant survives only when both runs pass.",
        "For a form with `files`, when switches hold the reported column, only the innermost of them holds the error.",
        "such as `node_modules`, are folders of links to the builder's folders",
    ] {
        assert!(section.contains(rule), "contract must state: {rule}");
    }
}

#[test]
fn switched_contract_states_each_verdict_rule() {
    let contract = contract();
    let section = section(&contract);
    for rule in [
        "The switched build never writes into the builder's tree.",
        "Anything that the switched build cannot decide runs the classic path.",
        "The path of that file is fixed in the switched source at build time.",
        "The environment adds only this to the switch.",
        "The core chooses it for each cache key, after the tests are frozen and after the new-test lint passed.",
        "The always-on lint rule `test-names-mutation-switch` (§11.3) refuses the prefix in a test file.",
        "So a `done` call that the step budget cuts in a stage does not start over",
        "A build or a baseline that the budget cuts in more than 3 calls is not used.",
        "The core drops every mutant whose switch holds a reported line",
        "A dropped mutant is recorded in `dropped` and runs the classic path, so the full command decides it.",
        "The core runs at most 4 syntax checks for one cache key.",
        "Then every mutant runs the classic path.",
        "The tests must pass on the copy with the switch off, before the switched build decides any mutant.",
        "When every unit passed alone and the `rest` run passed, these runs are the baseline.",
        "Otherwise the whole full command must pass on the copy with the switch off.",
        "The copy is a Git repository of its own, so its tests run inside a clone, as on the builder's tree.",
        "The repository has no template, no hook file, no remote and no commit.",
        "so the copy never names the repository of the checkout.",
        "In `.adlc/` it holds only the files that Git tracks, such as the repository settings, because tests can read them. The untracked run data stays out.",
        "The reach map stops at the first unit that fails alone. Then no record is complete, so the other units cannot change a verdict.",
        "When the baseline does not pass, the switched build is not used and every mutant runs the classic path.",
        "The map replaces the coverage measurement for the mutants that have a switch in a ready build.",
        "A test that passed in the switched baseline fails with the switch on. Then that test, run alone with the switch on, fails again with the same failed-test line. Then that test, run alone with the switch off, passes with its passed-test line.",
        "The record is complete and every unit that reaches the mutant passed with the switch on.",
        "so it is `survived` without a run.",
        "The whole full command runs on the copy with the switch on, and decides by the same two rules.",
        "**Anything else** runs the classic path.",
        "the core takes no sample of the mutants.",
        "Each attempted mutant of a file with a switch form records `path`, the path that decided it",
        "The mutants of a switched build never run in worker copies. Workers of the switched build share its copy and its build instead",
        "With the value `workers`, the process reads its worker's value in its place",
        "So a program that a test starts with a cleared environment reads the value of its test.",
        "A process that finds neither appends the mutant's number to the file `stray`, beside `active`, and runs the original.",
        "Each thread that reaches it appends one line to a reach record, once: the mutant's number, the name of the thread and the path of the program, with a tab between them.",
        "A line of a unit's record **names a test** when its thread name is the name of a test that passed in that unit's run.",
        "The name `main` never names a test, because it is the name of the first thread of any program.",
        "A mutant is in `tests`, with the names of its tests, when every line of every unit's record for it names a test.",
        "The units of such a mutant still run, when its reach record is complete.",
        "Then no mutant runs single tests.",
        "When the test map names every test that reached the mutant, the command of its units runs only those tests.",
        "so a test whose name starts another name runs alone.",
        "This run proves a survivor only when it shows the passed-test line of each of those tests. Otherwise the classic path decides.",
        "A test that a kill needs runs alone after the command of the units, as before.",
        "Without that variable, the switch reads the number of a test unit from the file `unit` beside `active`, at the same first reach, and writes an empty thread name.",
        "The reach map runs one unit at a time, never two at once.",
        "Before a unit runs alone, the core writes the number of that unit to the file `unit`. When the run ends, the core empties the file. In the build, the `rest` run and the baseline, the file is empty.",
        "Neither lets a mutant survive without a run of the tests that reached it.",
        "It does not read the file `unit`, so without the variable its record is `none`.",
        "A later call reuses the saved stages only when nothing that they read has changed. Otherwise every stage runs again.",
        "The record holds `inputs`: the SHA-256 digest of the core's version, the selected test command, each full command with its kept words and its switch form, the switched text of each mutated file, and each file that the copy holds, with its bytes, its link target and its executable bit.",
        "The test units are no input of their own. The build lists them from the copy and the full command, and both are in the digest.",
        "A record that cannot be read, a record without `inputs` and a record with other `inputs` are not reused: the stages start again, with a new name.",
        "Each file of the builder's tree and each switched text must still be in the copy with the same bytes, and the switch folder of the name must still be there. Otherwise the record is not reused.",
        "A saved name that is no switch name is never used.",
        "It keeps the folder after the reply, so a later one-off reply reuses the stages by the same rule. The folder is never in the repository.",
        "When no related command applies, the full command is the selected command, and the reach map narrows it in the same way.",
        "A one-off reply whose request does not name `switched` uses a saved build in that folder only when its record is `ready` and passes the checks above. Such a reply never runs or changes a stage.",
        "When the folder cannot be worked out, such as for a repository at the root of the file system, there is no saved build.",
        "With `\"switched\": false`, the reply uses no switched build.",
    ] {
        assert!(section.contains(rule), "contract must state: {rule}");
    }
    // The limits and the lint rule have their own places.
    let limits = &contract[contract.find("#### Mutation: known limits").unwrap()..];
    for limit in [
        "**The switch and the tests.**",
        "That can add a survivor, never a kill.",
        "**Tests that cannot run alone.**",
        "**Tests that need another test.**",
        "**Thread names.**",
        "**Files outside Git.**",
        "**The toolchain and reuse.**",
        "**Workers without `/proc`.**",
    ] {
        assert!(limits.contains(limit), "contract must state: {limit}");
    }
    assert!(contract.contains("#### The `test-names-mutation-switch` rule"));
    // The lint rule is in the common rules, for test files only, as an error.
    let rules: Value = serde_json::from_slice(
        &fs::read(vectors::repo_root().join("crates/adlc-lint/rules/common.json")).unwrap(),
    )
    .unwrap();
    let rule = rules["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|rule| rule["id"] == "test-names-mutation-switch")
        .expect("the common rules hold the rule");
    assert_eq!(rule["severity"], "error");
    assert_eq!(rule["tests"], "only");
    assert_eq!(rule["pattern"], "(?i)ADLC_SWITCH_");
}

#[test]
fn switched_contract_names_its_checks() {
    let root = vectors::repo_root();
    let contract = contract();
    let section = section(&contract);
    // Each check that the section names exists in the file that it names.
    for (file, tests) in [
        (
            "crates/adlc-packs/tests/it/mutation_switched.rs",
            &[
                "switch_verdict_vectors_pass",
                "rust_switched_build_of_the_full_workspace_decides_each_kind_of_mutant",
                "rust_mutants_are_built_once_and_decided_by_the_tests_that_reach_them",
                "rust_mutant_that_no_test_reaches_survives_without_a_run",
                "rust_mutant_that_does_not_compile_behind_a_switch_runs_the_classic_way",
                "rust_mutant_outside_code_has_no_switch",
                "rust_mutant_that_a_documentation_test_reaches_is_not_decided_by_the_units",
                "rust_test_that_fails_alone_without_the_mutant_cannot_kill_on_the_switched_build",
                "rust_child_with_a_cleared_environment_keeps_the_reach_of_its_unit_and_the_unit_decides",
                "rust_tests_that_need_a_git_clone_pass_on_the_copy",
                "rust_thread_that_a_test_starts_keeps_its_reach_and_the_unit_runs",
                "rust_test_that_panics_in_setup_keeps_its_reach",
                "rust_test_whose_name_starts_another_name_runs_alone",
                "rust_switched_path_never_writes_the_source",
                "rust_a_later_one_off_reply_reuses_the_switched_build_and_keeps_every_verdict",
                "rust_selected_command_without_a_related_command_runs_only_the_reaching_tests",
            ][..],
        ),
        (
            "crates/adlc-packs/src/mutation/switched_tests.rs",
            &[
                "the_stages_copy_build_measure_and_save_each_part",
                "a_call_cut_in_the_build_goes_on_from_the_saved_stage",
                "a_build_that_is_cut_too_often_runs_the_classic_way",
                "mutants_on_the_lines_of_a_build_error_lose_their_switch",
                "a_copy_that_still_does_not_build_runs_the_classic_way",
                "a_baseline_that_fails_on_the_copy_runs_the_classic_way",
                "a_unit_that_fails_alone_makes_the_whole_command_decide",
                "the_reach_map_stops_at_the_first_unit_that_fails_alone",
                "the_copy_is_a_repository_of_its_own",
                "the_copy_holds_the_tracked_settings_and_no_run_data",
                "a_report_without_a_test_unit_makes_the_whole_command_decide",
                "a_reach_file_with_a_broken_line_is_not_complete",
                "only_a_baseline_test_that_fails_alone_with_the_switch_on_and_passes_alone_with_it_off_is_a_kill",
                "a_mutant_that_no_unit_reaches_survives_without_a_run",
                "a_run_that_proves_nothing_goes_the_classic_way",
                "the_switch_name_is_new_for_each_build_and_absent_from_mutant_runs",
                "a_saved_outcome_of_the_switched_build_needs_that_build",
                "each_test_that_reaches_a_mutant_is_recorded_and_only_those_tests_run",
                "a_test_whose_name_starts_another_name_runs_alone_by_its_exact_name",
                "a_test_that_starts_a_child_or_a_thread_keeps_its_reach_and_its_units_run",
                "a_test_that_panics_in_setup_keeps_its_reach",
                "an_incomplete_record_runs_the_whole_command_and_no_single_test",
                "a_run_of_single_tests_without_their_result_lines_proves_nothing",
                "the_test_map_is_a_stage_of_its_own",
                "a_program_with_a_cleared_environment_writes_to_the_unit_that_runs_alone",
                "a_program_that_a_unit_left_running_adds_reach_only_to_a_later_unit",
                "a_program_that_writes_after_the_units_ran_makes_the_record_incomplete",
                "the_reach_map_runs_one_unit_at_a_time_and_names_only_that_unit",
                "a_later_call_with_the_same_inputs_reuses_the_reach_map",
                "verdicts_are_the_same_with_and_without_the_saved_reach_map",
                "any_change_to_an_input_of_the_reach_map_builds_it_again",
                "a_saved_record_that_cannot_be_read_or_checked_is_built_again",
                "a_selected_command_without_a_related_command_runs_only_the_units_that_reach_a_mutant",
                "a_call_that_only_reuses_uses_a_ready_record_of_the_same_inputs_and_builds_nothing",
                "a_reply_without_switched_looks_for_a_saved_build_only_where_it_can_be",
            ][..],
        ),
        (
            "crates/adlc-packs/tests/support/mutation_switched_steps.rs",
            &[
                "a_done_call_cut_in_the_switched_build_resumes_and_decides_every_mutant_without_a_rebuild",
            ][..],
        ),
        (
            "crates/adlc-mutator/tests/it/switched.rs",
            &[
                "each_mutant_stands_behind_its_own_switch_and_nested_nodes_nest",
                "a_switch_that_does_not_parse_is_left_out",
                "a_template_needs_its_placeholders_and_a_wrap_capture",
            ][..],
        ),
        (
            "crates/adlc-mutator/tests/it/run_loop.rs",
            &["a_switched_mutant_is_decided_without_a_write_to_the_source"][..],
        ),
        (
            "crates/adlc-packs/tests/it/mutation_switched_typescript.rs",
            &[
                "typescript_mutants_are_written_once_and_decided_by_the_test_files_that_reach_them",
                "typescript_mutant_that_does_not_type_check_behind_its_switch_runs_the_classic_way",
                "typescript_switched_and_classic_paths_give_the_same_verdicts",
            ][..],
        ),
        (
            "crates/adlc-packs/src/mutation/switched_files_tests.rs",
            &[
                "a_builtin_form_with_files_reads_its_words_and_its_check_command",
                "a_switch_form_needs_a_package_or_its_test_files",
                "a_form_with_files_runs_the_named_files_in_place_of_its_args",
                "the_check_reads_both_error_forms_and_the_innermost_switch_at_the_column_holds_the_error",
                "the_units_of_a_form_with_files_are_the_test_files_of_a_whole_report",
            ][..],
        ),
        (
            "crates/adlc-packs/src/mutation/test_report.rs",
            &["failed_and_passed_files_read_whole_vitest_and_jest_reports"][..],
        ),
        (
            "crates/adlc-conformance/tests/it/mutation_switched_contract.rs",
            &[
                "switched_contract_matches_the_rust_pack",
                "switched_contract_matches_the_typescript_pack",
                "switched_contract_states_each_verdict_rule",
                "switched_contract_names_its_checks",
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
    // Each verdict vector is a case of the section, and the README says how they run.
    let cases = vectors::load("mutator/switch-verdict.jsonl").unwrap();
    assert!(cases.len() >= 12);
    assert!(section.contains("conformance/vectors/mutator/switch-verdict.jsonl"));
    let readme = fs::read_to_string(root.join("conformance/README.md")).unwrap();
    assert!(readme.contains(
        "cargo test -p adlc-packs --test it mutation_switched::switch_verdict_vectors_pass"
    ));
    // The pack schema accepts the form and refuses an unknown key in it.
    let schema =
        fs::read_to_string(root.join("crates/adlc-packs/schema/adlc.pack-1.schema.json")).unwrap();
    let schema: Value = serde_json::from_str(&schema).unwrap();
    let form =
        &schema["properties"]["mutation"]["properties"]["related"]["items"]["properties"]["switch"];
    assert_eq!(form["additionalProperties"], false);
    // A form without `files` needs `env`, `list` and `units`. The loader checks that.
    assert_eq!(form["required"], json!(["check"]));
    assert!(form["properties"]["files"].is_object());
    assert!(form["properties"]["check"]["properties"]["command"].is_object());
    assert_eq!(form["properties"]["check"]["additionalProperties"], false);
}
