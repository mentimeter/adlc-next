//! Contract: at `build`, the core asks a known test runner for results that name each test
//! file, and it records the frozen tests that it did not prove to run.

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

fn assert_contains(section: &str, texts: &[&str]) {
    for text in texts {
        assert!(section.contains(text), "section must describe {text:?}");
    }
}

#[test]
fn contract_describes_runner_results_at_build() {
    let contract = contract();
    let runner = section(&contract, "#### Runner results at `build`");
    assert_contains(
        &runner,
        &[
            "the core asks the runner for that file itself. The repository changes no command and no config.",
            "A pack names its runners in `test.runners` of the manifest.",
            "\"args\": [\"--reporter=default\", \"--reporter=json\", \"--outputFile={results}\"]",
            "\"args\": [\"--json\", \"--outputFile={results}\"]",
            "\"refuseArgs\": [\"--reporter\", \"--outputFile\"]",
            "\"refuseArgs\": [\"--json\", \"--outputFile\"]",
            "\"results\": \"jest-json\"",
            "The core holds no runner name.",
            "`yarn exec` without `--` is no prefix",
            // Which frozen tests need the results.
            "A deleted frozen test needs none.",
            "With a format, only the rule of [per-test results at `build`](#per-test-results-at-build) applies to the file.",
            "`test.command` covers every file. A scope command covers the files that its `paths` match.",
            "A file that only `**/__tests__/**` matches can be a helper, so it needs none.",
            // The known forms.
            "After its variable assignments, the command is nothing or one prefix, then the `words` of a form, then any other arguments.",
            "The command runs one package script and has no word after the script name",
            "The text of the script is the same at the run base and in the working tree, and that text is a runner command.",
            "So no shell syntax can change what the appended options mean.",
            "A command is not known when an argument after the `words` is `--`, or sets an option of `refuseArgs`.",
            "`vitest run --reporter=junit`, `vitest run --outputFile.junit=out.xml` and `jest --json` are not known",
            "the `package.json` holds no script of that name, at the run base and in the working tree",
            // What the core appends.
            "| An npm script | `<command> -- <args>` |",
            "| A pnpm, yarn or bun script | `<command> <args>` |",
            "bun does not run a script after a folder option",
            "The folder is outside the working tree.",
            "The core refuses when the file exists before the command runs. Otherwise it writes `<id>.start` beside that path, and then it starts the command.",
            "the options on the command line win over the runner config",
            "The core asks only a command that covers a frozen test that needs runner results.",
            // The results file.
            "The file is missing.",
            "The path is a symlink or not a regular file, or the core cannot read it.",
            "The time of the file is before the time of `<id>.start`, or the core cannot read one of the two times.",
            "An entry names a test file that is not inside the repository.",
            "| Any other `status` of a test, such as `skipped`, `pending`, `todo` or `disabled` | The test was skipped |",
            "A `name` is inside the repository only when it is an absolute path below the repository top",
            "A path with an empty part, a `.` part or a `..` part is not inside.",
            // The proof.
            "No entry names the file. A runner config that leaves the file out gives no entry. So does an entry file that no longer loads the test.",
            "The entries of the file hold no test.",
            "The runner reports the file as failed, or one of its tests did not pass.",
            "One of its tests was skipped. A test name filter gives such a status, and so does a skip that a setup file adds.",
            "A results file can hold many test files that are not frozen. They change nothing, whatever their status.",
            "the runner config (the patterns that include or exclude test files, a test name filter, the projects), the setup files and the files that load the tests",
            "Each command has one results file, and each entry names a file inside this repository.",
            // Reruns and the other steps.
            "A failed runner command fails as every failed test command",
            "A rerun of only the failed tests gets no reporter arguments.",
            "the core removes the results file, asks the command again and reads the results of that run",
            "The same build checks that `static-checks` runs on a moved tree ask the runner too.",
            "`test-first`, `base-proof`, mutation, the quick test rerun before re-review and the done-when checks never ask.",
            // The limits.
            "**Another command form.**",
            "**A program that writes the file.** The path of the results file is in the arguments of the command.",
            "The core cannot tell that file from the file of the runner.",
            "**The runner.** The core trusts what the runner reports.",
            "**Versions.**",
            "Yarn 2 and later, pnpm before 10, and Windows are not checked.",
            "**A frozen file with a marker.** In a frozen test file that holds a skip or focus marker, the core cannot tell which of its tests the marker covers.",
            "So a filter or a skip from outside the file can leave other tests of that file out, and their status passes.",
            "One test that passed is enough.",
            "**A frozen file that skips each of its tests.** The reading of the text is lexical. Code in the arguments of a call that skips still runs when the runner loads the file",
            "A marker in a comment or in a string counts as a marker.",
            // A frozen file that leaves its own tests out.
            "\"skipMarkers\": [\".todo\"]",
            "| `skipMarkers` | Literal markers, besides `testFocusSkipMarkers`, with which a test file leaves its own tests out. |",
            "One case passes: the frozen file itself holds a skip marker, as the next rule says.",
            "It says that only a skip or focus marker in the frozen test file itself allows a test that is skipped, pending or todo.",
            "So a test with the status `skipped`, `pending` or `todo` does not refuse when the frozen file itself holds a marker.",
            "The markers are the pack's `testFocusSkipMarkers` and the `skipMarkers` of the form. A focus marker counts",
            "`testFocusSkipMarkers` does not hold it, because the check of text appended to an existing test file uses that list and allows a `todo` test.",
            "The match is the match of that check",
            "The core reads the file only when its bytes have the frozen digest. A file with other bytes holds no marker.",
            "so the change of a run cannot add a marker",
            "The rule is for the whole file. It does not name the tests that a marker covers.",
            "The frozen file holds a skip marker, and none of its tests passed. One case passes: the frozen file skips each of its tests",
            "It says that such a file still needs a test that passed, unless the frozen file skips each of its tests.",
            "A file with a marker still needs a test that passed. A filter from outside the file can leave out every test of the file",
            "each test of the file in the results is `skipped`, `pending` or `todo`, and the frozen text of the file skips each of its tests. The refusal names the file and the reason",
            // Which frozen text skips each of its tests.
            "The text skips each of its tests when each call of `describe`, `it`, `test`, `suite`, `xdescribe`, `xit`, `xtest`, `fdescribe` or `fit` skips, or sits inside the brackets of a call that skips.",
            "A call skips when its name is `xdescribe`, `xit` or `xtest`. A call also skips when one of its member names before the first bracket is `skip` or `todo`",
            "So a top-level `describe.skip` holds each test inside it, and a call after it is not inside.",
            "`.only`, `.skipIf`, `.runIf`, `.each` and a bracket member such as `describe['skip']` do not skip.",
            "Strings, comments, member names after a `.` and the names in an `import` declaration are no calls. Any other use of such a name counts as a call, also an alias or a key.",
            "The reading is lexical, and it errs toward a refusal.",
            "a `/` outside a comment, because the core cannot tell a regular expression from a division;",
            "a template literal with `${`;",
            "../crates/adlc-packs/src/whole_skip.rs",
            "A failed test refuses. Another status, such as `disabled`, refuses. In a frozen file without a marker, each test that did not run refuses.",
            "**A test file of another runner.** `build` refuses a frozen `.test.` or `.spec.` file that the runner of a covering command never runs",
            "`.adlc/config.json` and the script text are frozen, so the change of a run cannot do either.",
            "../conformance/vectors/packs/runner-results.jsonl",
        ],
    );
    for name in [
        "build_proves_a_frozen_test_from_the_results_of_vitest_and_jest",
        "build_asks_the_runner_through_the_package_script",
        "build_asks_a_runner_that_follows_a_package_manager_with_no_script_of_its_name",
        "build_refuses_when_the_runner_config_leaves_the_frozen_test_file_out",
        "build_refuses_when_no_entry_file_loads_the_frozen_test",
        "build_refuses_a_frozen_test_that_the_runner_reports_as_skipped",
        "build_allows_a_not_run_test_in_a_frozen_file_that_holds_a_skip_marker",
        "build_refuses_what_a_skip_marker_in_the_frozen_file_does_not_allow",
        "build_allows_a_frozen_file_that_skips_each_of_its_tests",
        "build_refuses_a_marked_frozen_file_in_which_no_test_passed",
        "a_skip_marker_that_the_change_adds_to_a_frozen_file_allows_nothing",
        "build_keeps_its_reporter_arguments_when_the_runner_config_sets_a_reporter",
        "build_refuses_a_missing_results_file_of_the_runner",
        "build_refuses_a_results_file_older_than_the_command",
        "build_refuses_runner_results_that_name_a_file_outside_the_repository",
        "build_refuses_runner_results_that_the_core_cannot_read",
        "a_failed_runner_command_fails_as_before",
        "only_the_scope_command_that_covers_the_frozen_test_is_asked",
    ] {
        assert!(
            runner.contains(&format!("`{name}`")),
            "section must pin {name}"
        );
    }
    // The sections that the runner results replace or extend point to them.
    let files = section(&contract, "#### Test files and results");
    assert_contains(
        &files,
        &[
            "`test.runners` is optional. It names the test runner commands that the core can ask for results itself.",
        ],
    );
    let results = section(&contract, "#### Per-test results at `build`");
    assert_contains(
        &results,
        &[
            "So the TypeScript pack names runner forms instead. The core asks a vitest or jest command for results itself",
            "When no test command has a form that the core knows, the exit code decides, and the run records the frozen tests that the core did not prove",
        ],
    );
    let without = section(&contract, "#### Frozen tests without a results file");
    assert_contains(
        &without,
        &[
            "the two below, and the results of a known test runner ([runner results at `build`](#runner-results-at-build))",
            "`build` refuses that only when the test command has a known runner form, because then the results of the runner name each test file that ran.",
            "**Another command form.** For a frozen test of a pack with runner forms, a test command with no known form keeps the exit code only.",
        ],
    );
}

#[test]
fn contract_describes_the_record_of_frozen_tests_that_the_core_did_not_prove() {
    let contract = contract();
    let unproven = section(&contract, "#### Frozen tests that the core did not prove");
    assert_contains(
        &unproven,
        &[
            "Such a pass is recorded, not hidden.",
            "A deleted frozen test is never unproven.",
            "At least one selected test command covers the file.",
            "The core asked none of these commands for runner results that must name the file",
            "So a file under `__tests__` with no `.test.` or `.spec.` name is unproven, also beside a known runner command.",
            "The core saves the record in `unproven-tests.json` in the run folder. A new `build` or `static-checks` check removes the old record first.",
            "one `unproven-tests` evidence entry with schema `adlc.unproven-tests/1`",
            "It holds `step`, `tree`, `files` and `commands`",
            "The `done` reply says in `notice` that the step passed on the exit code of the test command.",
            "The `tests` reviewer's packet names the files in `unprovenTests`",
            "The gate status comment names them (§10, \"Frozen tests not proven\").",
            "The record refuses nothing and spends no try.",
            "The Rust pack names no runner form.",
            "`build_notes_frozen_tests_that_an_unknown_command_form_does_not_prove`",
            "`build_notes_a_frozen_test_behind_a_script_that_is_not_a_plain_runner_command`",
            "`a_new_build_removes_the_record_of_unproven_tests`",
            "`build_statement_records_frozen_tests_that_the_core_did_not_prove`",
        ],
    );
    assert_contains(
        &section(&contract, "#### `tests` reviewer: `unprovenTests`"),
        &[
            "An entry that equals the entry before it appears one time. The list keeps the last 5 entries.",
            "Each entry has `step`, `files`, `more` and `commands`. `files` holds at most 50 paths",
            "It flags a change that can leave such a test out, and cites the changed path.",
            "`tests_reviewer_packet_names_frozen_tests_not_proven_at_build`",
        ],
    );
    assert_contains(
        &section(
            &contract,
            "#### `tests` reviewer: evidence and packet hashes",
        ),
        &["`unprovenTests` follows the same two rules."],
    );
    assert_contains(
        &section(&contract, "#### Frozen tests not proven"),
        &[
            "do not fail the gate",
            "at most 10 of the files, with the count of the others",
            "only the exit code shows that their tests ran",
            "name the statement's step and tree",
            "`gate_comment_names_frozen_tests_not_proven_at_build`",
            "`unproven_tests_evidence_must_match_its_statement`",
        ],
    );
    assert!(
        contract.contains(
            "Each `unproven-tests` evidence entry matches its passing `build` or `static-checks` statement"
        ),
        "§10 must list the check of the chain"
    );
}

#[test]
fn contract_places_each_runner_results_rule_in_its_section() {
    let contract = contract();
    let position = |text: &str| {
        contract
            .find(text)
            .unwrap_or_else(|| panic!("contract must have {text}"))
    };
    let steps = position("## 6. Steps");
    let interface = position("## 7. The core's interface");
    let gate = position("## 10. The pull request gate");
    let packs = position("## 11. Packs");
    let language = position("### 11.1 Language pack");
    let rule_pack = position("### 11.2 Rule pack");
    let per_test = position("#### Per-test results at `build`");
    let runner = position("#### Runner results at `build`");
    let without = position("#### Frozen tests without a results file");
    let unproven = position("#### Frozen tests that the core did not prove");
    let reviewer = position("#### `tests` reviewer: `unprovenTests`");
    let unproven_gate = position("#### Frozen tests not proven");
    assert!(
        language < per_test && per_test < runner && runner < without,
        "§11.1 states the runner results between the two other proofs"
    );
    assert!(
        without < unproven && unproven < rule_pack,
        "§11.1 states the record"
    );
    assert!(
        steps < reviewer && reviewer < interface,
        "§6 states the reviewer field"
    );
    assert!(
        gate < unproven_gate && unproven_gate < packs,
        "§10 states the gate line"
    );
}

#[test]
fn runner_results_vectors_cover_each_refusal_and_a_pass() {
    let cases = vectors::load("packs/runner-results.jsonl").unwrap();
    let reasons: Vec<&str> = cases
        .iter()
        .filter(|case| case.value["expect"] == "refuse")
        .map(|case| case.str("reason"))
        .collect();
    for reason in [
        "hold no entry for this file",
        "was skipped or filtered out",
        "did not pass",
        "hold no test of this file",
        "the runner reports the file as failed",
        "wrote no results file",
        "older than the start of the command",
        "is a symlink or not a regular file",
        "The results are not JSON",
        "no `testResults` list",
        "not a path inside the repository",
        "no test of this file passed, and the frozen file does not skip each of its tests",
    ] {
        assert!(
            reasons.iter().any(|found| found.contains(reason)),
            "add a vector that refuses with {reason:?}"
        );
    }
    assert!(
        cases
            .iter()
            .filter(|case| case.value["expect"] == "pass")
            .count()
            >= 4,
        "keep the vectors that pass"
    );
    // Both sides of the marker rule: a not-run test passes only in a marked file.
    let marked = |case: &&vectors::Case| {
        case.value
            .get("marked")
            .and_then(|paths| paths.as_array())
            .is_some_and(|paths| !paths.is_empty())
    };
    let not_run = |case: &&vectors::Case| {
        case.value["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line.as_str()?).ok())
            .any(|results| {
                results["testResults"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|file| file["assertionResults"].as_array().into_iter().flatten())
                    .any(|test| {
                        matches!(
                            test["status"].as_str(),
                            Some("skipped" | "pending" | "todo")
                        )
                    })
            })
    };
    let count = |expect: &str, with_marker: bool| {
        cases
            .iter()
            .filter(|case| case.value["expect"] == expect)
            .filter(not_run)
            .filter(|case| marked(case) == with_marker)
            .count()
    };
    assert!(
        count("pass", true) >= 2,
        "add vectors that pass with a marker"
    );
    assert!(
        count("refuse", false) >= 3,
        "keep the vectors that refuse without a marker"
    );
    assert!(
        count("refuse", true) >= 2,
        "keep the vectors that refuse in a marked file"
    );
    // Both sides of the rule for a marked file in which no test passed: it passes only when
    // its frozen text skips each of its tests.
    let none_passed = |case: &&vectors::Case| {
        marked(case)
            && case.value["results"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|line| serde_json::from_str::<serde_json::Value>(line.as_str()?).ok())
                .all(|results| {
                    results["testResults"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .flat_map(|file| file["assertionResults"].as_array().into_iter().flatten())
                        .all(|test| test["status"] != "passed")
                })
    };
    let none_passed_count = |expect: &str| {
        cases
            .iter()
            .filter(|case| case.value["expect"] == expect)
            .filter(not_run)
            .filter(none_passed)
            .count()
    };
    assert!(
        none_passed_count("pass") >= 2,
        "add vectors in which a marked file that skips each of its tests passes with no test that passed"
    );
    assert!(
        none_passed_count("refuse") >= 3,
        "add vectors in which a marked file with no test that passed refuses"
    );
    // A marked vector gives the frozen text of its file.
    for case in cases.iter().filter(marked) {
        assert!(
            case.value.get("texts").is_some(),
            "{}: give the frozen text of the marked file",
            case.at()
        );
    }
}
