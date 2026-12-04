//! `build` proves the frozen tests of a known test runner from the results that the runner
//! itself writes (contract §11.1, "Runner results at `build`").
#![cfg(unix)]
use super::{Scenario, evidence_repo, refusal, support};
use adlc_packs::{
    changes,
    steps::{self, Verdict},
};

/// The frozen test file of each scenario.
const FROZEN: &str = "src/new.test.js";

/// A passing entry for the frozen test file, as vitest and jest write it.
const PASSED: &str = r#"{"name":"$PWD/src/new.test.js","status":"passed","assertionResults":[{"title":"adds","fullName":"sum adds","status":"passed"}]}"#;

/// A passing entry for another test file of the repository.
const OTHER: &str = r#"{"name":"$PWD/src/other.test.js","status":"passed","assertionResults":[{"title":"keeps","fullName":"keeps","status":"passed"}]}"#;

/// A fake runner or package manager. It prints the arguments that it received, one on each
/// line. It writes `{"testResults":[<entries>]}` to the file that `--outputFile=<file>`
/// names, then runs `after` with that file in `$out`. Without that argument it writes
/// nothing. It passes.
fn runner(entries: &str, after: &str) -> String {
    format!(
        "#!/bin/sh\nfor arg in \"$@\"; do echo \"arg: $arg\"; done\nout=\nfor arg in \"$@\"; do\n  case \"$arg\" in --outputFile=*) out=\"${{arg#--outputFile=}}\" ;; esac\ndone\n[ -n \"$out\" ] || exit 0\ncat > \"$out\" <<EOF\n{{\"testResults\":[{entries}]}}\nEOF\n{after}\nexit 0\n"
    )
}

/// The text of the frozen test file. It holds no focus or skip marker.
const FROZEN_TEXT: &str = "test('adds', () => { expect(1 + 1).toBe(2); });\n";

/// A run whose test command starts the program `program` of the repository top. The run base
/// holds `package` as `package.json`, when given. The run froze [`FROZEN`] with
/// [`FROZEN_TEXT`], then changed code. The program is `body` from then on.
fn scenario(
    label: &str,
    command: &str,
    program: &str,
    package: Option<&str>,
    body: &str,
) -> Scenario {
    scenario_with_test(label, command, program, package, body, FROZEN_TEXT)
}

/// As [`scenario`], with `test` as the text of the frozen test file.
fn scenario_with_test(
    label: &str,
    command: &str,
    program: &str,
    package: Option<&str>,
    body: &str,
    test: &str,
) -> Scenario {
    let s = Scenario::new(label, true, command);
    let path = s.top.join(program);
    evidence_repo::write_executable(&path, "#!/bin/sh\nexit 1\n", 0o755);
    if let Some(package) = package {
        std::fs::write(s.top.join("package.json"), package).unwrap();
    }
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    std::fs::write(s.top.join(FROZEN), test).unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    std::fs::write(s.top.join("src/change.rs"), "// Synthetic change.\n").unwrap();
    evidence_repo::write_executable(&path, body, 0o755);
    s
}

/// A run whose test command is `./vitest run`, with a fake `vitest`.
fn vitest(label: &str, entries: &str, after: &str) -> Scenario {
    scenario(
        label,
        "./vitest run",
        "vitest",
        None,
        &runner(entries, after),
    )
}

/// The arguments that the program of the test command received at `build`.
fn received(s: &Scenario) -> Vec<String> {
    let log = std::fs::read_to_string(s.state.join("output/build/test.log")).unwrap();
    log.lines()
        .filter_map(|line| line.strip_prefix("arg: "))
        .map(String::from)
        .collect()
}

/// Check that `args` end with the reporter arguments `expected` and one results file
/// outside the working tree. Returns the arguments before them.
fn asked<'a>(s: &Scenario, args: &'a [String], expected: &[&str]) -> &'a [String] {
    let (file, rest) = args.split_last().expect("the program got arguments");
    let file = file
        .strip_prefix("--outputFile=")
        .unwrap_or_else(|| panic!("the last argument must name the results file: {args:?}"));
    let file = std::path::Path::new(file);
    assert!(file.is_absolute(), "{args:?}");
    assert!(
        !file.starts_with(&s.top) && !file.starts_with(s.top.canonicalize().unwrap()),
        "the results file must be outside the working tree: {args:?}"
    );
    assert!(!file.exists(), "build removes its results folder");
    let at = rest
        .len()
        .checked_sub(expected.len())
        .unwrap_or_else(|| panic!("{args:?}"));
    assert_eq!(&rest[at..], expected, "{args:?}");
    &rest[..at]
}

const VITEST_ARGS: &[&str] = &["--reporter=default", "--reporter=json"];
const JEST_ARGS: &[&str] = &["--json"];

#[test]
fn build_proves_a_frozen_test_from_the_results_of_vitest_and_jest() {
    for (label, command, program, reporter) in [
        ("runner-vitest", "./vitest run", "vitest", VITEST_ARGS),
        ("runner-jest", "./jest", "jest", JEST_ARGS),
        ("runner-jest-args", "CI=1 ./jest --ci", "jest", JEST_ARGS),
    ] {
        let entries = format!("{OTHER},{PASSED}");
        let s = scenario(label, command, program, None, &runner(&entries, ""));
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{command}");
        let args = received(&s);
        let own: Vec<&str> = command
            .split(' ')
            .skip_while(|word| !word.starts_with("./"))
            .skip(1)
            .collect();
        assert_eq!(asked(&s, &args, reporter), own, "{command}");
        // Each frozen test is proven, so the run records no unproven test.
        assert!(!s.state.join(steps::UNPROVEN_FILE).exists(), "{command}");
    }
}

#[test]
fn build_asks_the_runner_through_the_package_script() {
    // The script text at the run base is the plain runner command. npm needs `--` before
    // the arguments of the script. pnpm, yarn and bun pass them on as they are.
    for (label, command, script, before, reporter) in [
        (
            "script-npm",
            "./npm test",
            "vitest run",
            &["test", "--"][..],
            VITEST_ARGS,
        ),
        (
            "script-npm-run",
            "./npm run test:unit",
            "jest --ci",
            &["run", "test:unit", "--"][..],
            JEST_ARGS,
        ),
        (
            "script-pnpm",
            "./pnpm test",
            "jest",
            &["test"][..],
            JEST_ARGS,
        ),
        (
            "script-pnpm-bare",
            "./pnpm unit",
            "vitest run",
            &["unit"][..],
            VITEST_ARGS,
        ),
        (
            "script-yarn",
            "./yarn run unit",
            "vitest run",
            &["run", "unit"][..],
            VITEST_ARGS,
        ),
        (
            "script-bun",
            "./bun run unit",
            "jest",
            &["run", "unit"][..],
            JEST_ARGS,
        ),
    ] {
        let name = command.rsplit(' ').next().unwrap();
        let package = serde_json::json!({"scripts": {name: script}}).to_string();
        let program = command.split(' ').next().unwrap().trim_start_matches("./");
        let s = scenario(label, command, program, Some(&package), &runner(PASSED, ""));
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{command}");
        let args = received(&s);
        assert_eq!(asked(&s, &args, reporter), before, "{command}");
        assert!(!s.state.join(steps::UNPROVEN_FILE).exists(), "{command}");
    }
}

#[test]
fn build_asks_a_runner_that_follows_a_package_manager_with_no_script_of_its_name() {
    // `pnpm vitest run` runs the program `vitest` while the package has no such script.
    let s = scenario(
        "runner-bare-manager",
        "./pnpm vitest run",
        "pnpm",
        Some(r#"{"scripts":{"lint":"eslint ."}}"#),
        &runner(PASSED, ""),
    );
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let args = received(&s);
    assert_eq!(asked(&s, &args, VITEST_ARGS), ["vitest", "run"]);
}

#[test]
fn build_refuses_when_the_runner_config_leaves_the_frozen_test_file_out() {
    // The runner config of the change excludes the frozen file, so the runner reports only
    // the other test file and passes.
    let s = vitest("runner-excluded", OTHER, "");
    std::fs::write(
        s.top.join("vitest.config.mjs"),
        "export default { test: { exclude: ['src/new.test.js'] } };\n",
    )
    .unwrap();
    let Verdict::NotReady { message, next } = steps::build(&s.ctx()) else {
        panic!("a frozen test file that the runner did not run must refuse");
    };
    assert!(
        message.contains("The runner results do not prove that every frozen test ran and passed")
            && message.contains(
                "`src/new.test.js`: the runner results hold no entry for this file, so the runner did not run it."
            ),
        "{message}"
    );
    assert!(
        next.contains("runner config")
            && next.contains("include or exclude test files")
            && next.contains("setup files")
            && next.contains("files that load the tests")
            && next.contains("`--reporter=default --reporter=json --outputFile={results}`")
            && next.contains("Do not change or skip a frozen test"),
        "{next}"
    );
    assert!(!s.state.join("built.json").exists());
    // The same command with the entry of the frozen file passes.
    evidence_repo::write_executable(
        &s.top.join("vitest"),
        &runner(&format!("{OTHER},{PASSED}"), ""),
        0o755,
    );
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
}

#[test]
fn build_refuses_when_no_entry_file_loads_the_frozen_test() {
    // The runner ran and found no test file at all, and still passed.
    let s = vitest("runner-not-loaded", "", "");
    refusal(
        steps::build(&s.ctx()),
        "`src/new.test.js`: the runner results hold no entry for this file",
    );
    // An entry without a test proves no test either.
    let empty = r#"{"name":"$PWD/src/new.test.js","status":"passed","assertionResults":[]}"#;
    evidence_repo::write_executable(&s.top.join("vitest"), &runner(empty, ""), 0o755);
    refusal(
        steps::build(&s.ctx()),
        "`src/new.test.js`: the runner results hold no test of this file, so none of its tests ran.",
    );
}

#[test]
fn build_refuses_a_frozen_test_that_the_runner_reports_as_skipped() {
    // The frozen file holds no marker that leaves a test out, so each of its tests must run.
    let pack = adlc_packs::manifest::builtin()
        .unwrap()
        .iter()
        .find(|pack| pack.id == "typescript")
        .unwrap();
    assert!(!pack.has_test_focus_skip_marker(FROZEN_TEXT) && !FROZEN_TEXT.contains("todo"));
    // A name filter in the runner config, or a skip that a setup file adds, leaves the test
    // out. vitest reports it as `skipped`, jest as `pending`. `todo` did not run either.
    for (label, status) in [
        ("runner-skipped", "skipped"),
        ("runner-pending", "pending"),
        ("runner-todo", "todo"),
        ("runner-disabled", "disabled"),
    ] {
        let entry = format!(
            r#"{{"name":"$PWD/src/new.test.js","status":"passed","assertionResults":[{{"title":"adds","fullName":"sum adds","status":"passed"}},{{"title":"keeps","fullName":"sum keeps","status":"{status}"}}]}}"#
        );
        let s = vitest(label, &entry, "");
        let message = refusal(
            steps::build(&s.ctx()),
            "`src/new.test.js`: test `sum keeps` was skipped or filtered out.",
        );
        assert!(!message.contains("`sum adds`"), "{message}");
    }
    // A test that the results report as failed did not pass, whatever the exit code says.
    let entry = r#"{"name":"$PWD/src/new.test.js","status":"failed","assertionResults":[{"title":"adds","status":"failed"}]}"#;
    let s = vitest("runner-failed-entry", entry, "");
    let message = refusal(
        steps::build(&s.ctx()),
        "`src/new.test.js`: test `adds` did not pass.",
    );
    assert!(
        message.contains("`src/new.test.js`: the runner reports the file as failed."),
        "{message}"
    );
}

/// An entry for the frozen test file with one passed test and one test of each `status`.
fn entry_with(file_status: &str, statuses: &[&str]) -> String {
    let tests: Vec<String> = statuses
        .iter()
        .enumerate()
        .map(|(at, status)| {
            format!(r#"{{"title":"t{at}","fullName":"sum t{at}","status":"{status}"}}"#)
        })
        .collect();
    format!(
        r#"{{"name":"$PWD/src/new.test.js","status":"{file_status}","assertionResults":[{{"title":"adds","fullName":"sum adds","status":"passed"}},{}]}}"#,
        tests.join(",")
    )
}

#[test]
fn build_allows_a_not_run_test_in_a_frozen_file_that_holds_a_skip_marker() {
    // The frozen test file itself leaves a test out. The builder cannot change a frozen file,
    // so the marker is the choice of the tests. The runner reports such a test as `skipped`
    // or `todo` (vitest), or as `pending` or `todo` (jest, which marks the file `focused`).
    for (label, command, program, test, entry) in [
        (
            "marker-skip-vitest",
            "./vitest run",
            "vitest",
            "test('adds', () => {});\ntest.skip('later', () => {});\nit.todo('plans');\n",
            entry_with("passed", &["skipped", "todo"]),
        ),
        (
            "marker-skip-jest",
            "./jest",
            "jest",
            "test('adds', () => {});\nxit('later', () => {});\n",
            entry_with("focused", &["pending"]),
        ),
        (
            "marker-todo-jest",
            "./jest",
            "jest",
            "test('adds', () => {});\ntest.todo('plans');\n",
            entry_with("passed", &["todo"]),
        ),
        // A focus marker makes the runner leave the other tests of the file out.
        (
            "marker-only-jest",
            "./jest",
            "jest",
            "test.only('adds', () => {});\ntest('other', () => {});\n",
            entry_with("focused", &["pending"]),
        ),
    ] {
        let s = scenario_with_test(label, command, program, None, &runner(&entry, ""), test);
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{label}");
        assert!(!s.state.join(steps::UNPROVEN_FILE).exists(), "{label}");
    }
}

#[test]
fn build_refuses_what_a_skip_marker_in_the_frozen_file_does_not_allow() {
    let marked = "test('adds', () => {});\ntest.skip('later', () => {});\n";
    let vitest = |label: &str, entries: &str| {
        scenario_with_test(
            label,
            "./vitest run",
            "vitest",
            None,
            &runner(entries, ""),
            marked,
        )
    };
    // A failed test did not pass, whatever the file skips.
    let s = vitest(
        "marker-failed",
        &entry_with("failed", &["skipped", "failed"]),
    );
    let message = refusal(
        steps::build(&s.ctx()),
        "`src/new.test.js`: test `sum t1` did not pass.",
    );
    assert!(
        !message.contains("was skipped or filtered out"),
        "{message}"
    );
    // A status that is not `skipped`, `pending` or `todo` is no test that a marker leaves out.
    let s = vitest(
        "marker-disabled",
        &entry_with("passed", &["skipped", "disabled"]),
    );
    let message = refusal(
        steps::build(&s.ctx()),
        "`src/new.test.js`: test `sum t1` was skipped or filtered out.",
    );
    assert!(!message.contains("`sum t0`"), "{message}");
    // The file still needs its entry, and the entry needs a test.
    let s = vitest("marker-no-entry", OTHER);
    refusal(
        steps::build(&s.ctx()),
        "`src/new.test.js`: the runner results hold no entry for this file",
    );
    let empty = r#"{"name":"$PWD/src/new.test.js","status":"skipped","assertionResults":[]}"#;
    let s = vitest("marker-no-test", empty);
    let Verdict::NotReady { message, next } = steps::build(&s.ctx()) else {
        panic!("an entry without a test must refuse");
    };
    assert!(
        message.contains("`src/new.test.js`: the runner results hold no test of this file"),
        "{message}"
    );
    assert!(
        next.contains(
            "A test can be skipped, pending or todo only when the frozen test file itself holds a skip or focus marker"
        ),
        "{next}"
    );
}

/// An entry for the frozen test file in which no test passed: one test of each `status`.
fn entry_none_passed(file_status: &str, statuses: &[&str]) -> String {
    let tests: Vec<String> = statuses
        .iter()
        .enumerate()
        .map(|(at, status)| {
            format!(r#"{{"title":"t{at}","fullName":"sum t{at}","status":"{status}"}}"#)
        })
        .collect();
    format!(
        r#"{{"name":"$PWD/src/new.test.js","status":"{file_status}","assertionResults":[{}]}}"#,
        tests.join(",")
    )
}

/// A frozen test file whose tests all sit inside a top-level `describe.skip`.
const WHOLE_SKIP_TEXT: &str = "import { describe, it } from 'vitest';\n\ndescribe.skip('sum', () => {\n  it('adds', () => {});\n  it('keeps', () => {});\n});\n";

#[test]
fn build_allows_a_frozen_file_that_skips_each_of_its_tests() {
    // The frozen file skips each of its tests itself, so no test of it can pass. vitest
    // reports each as `skipped`, jest as `pending`.
    for (label, command, program, test, entry) in [
        (
            "whole-skip-vitest",
            "./vitest run",
            "vitest",
            WHOLE_SKIP_TEXT,
            entry_none_passed("skipped", &["skipped", "skipped"]),
        ),
        (
            "whole-skip-jest",
            "./jest",
            "jest",
            "it.skip('adds', () => {});\nxit('keeps', () => {});\ntest.todo('plans');\n",
            entry_none_passed("pending", &["pending", "pending", "todo"]),
        ),
    ] {
        let s = scenario_with_test(label, command, program, None, &runner(&entry, ""), test);
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{label}");
    }
}

#[test]
fn build_refuses_a_marked_frozen_file_in_which_no_test_passed() {
    // The frozen file skips `later` but not `adds`. A filter from outside the file, such as
    // a test name filter in the runner config, leaves `adds` out too. So no test passed, and
    // the marker allows that only when the frozen file skips each of its tests.
    let marked = "test('adds', () => {});\ntest.skip('later', () => {});\n";
    for (label, entry) in [
        (
            "none-passed-vitest",
            entry_none_passed("skipped", &["skipped", "skipped"]),
        ),
        (
            "none-passed-jest",
            entry_none_passed("pending", &["pending", "todo"]),
        ),
    ] {
        let s = scenario_with_test(
            label,
            "./vitest run",
            "vitest",
            None,
            &runner(&entry, ""),
            marked,
        );
        let Verdict::NotReady { message, next } = steps::build(&s.ctx()) else {
            panic!("{label}: a marked file with no test that passed must refuse");
        };
        assert!(
            message.contains(
                "`src/new.test.js`: no test of this file passed, and the frozen file does not skip each of its tests: line 1 uses `test`"
            ),
            "{label}: {message}"
        );
        assert!(
            next.contains("Such a file still needs a test that passed, unless the frozen file skips each of its tests."),
            "{label}: {next}"
        );
    }
    // The reading names why it cannot tell, and refuses.
    let unclear =
        "describe.skip('sum', () => {\n  it('adds', () => { expect(4 / 2).toBe(2); });\n});\n";
    let s = scenario_with_test(
        "none-passed-unclear",
        "./vitest run",
        "vitest",
        None,
        &runner(&entry_none_passed("skipped", &["skipped"]), ""),
        unclear,
    );
    refusal(
        steps::build(&s.ctx()),
        "`src/new.test.js`: no test of this file passed, and the frozen file does not skip each of its tests: line 2 holds a `/` outside a comment",
    );
    // A file that skips each of its tests still refuses a test that failed.
    let s = scenario_with_test(
        "whole-skip-failed",
        "./vitest run",
        "vitest",
        None,
        &runner(&entry_none_passed("failed", &["skipped", "failed"]), ""),
        WHOLE_SKIP_TEXT,
    );
    refusal(
        steps::build(&s.ctx()),
        "`src/new.test.js`: test `sum t1` did not pass.",
    );
}

#[test]
fn a_skip_marker_that_the_change_adds_to_a_frozen_file_allows_nothing() {
    // The change cannot add a marker: the frozen check refuses the edited file before the
    // core reads any results. So only the frozen bytes can hold a marker.
    let s = vitest("marker-added", &entry_with("passed", &["skipped"]), "");
    std::fs::write(
        s.top.join(FROZEN),
        "test('adds', () => {});\ntest.skip('later', () => {});\n",
    )
    .unwrap();
    let verdict = steps::build(&s.ctx());
    assert_ne!(verdict, Verdict::Pass);
    let text = format!("{verdict:?}");
    assert!(text.contains("src/new.test.js"), "{text}");
    assert!(!s.state.join("built.json").exists());
    // With the frozen bytes back, the skipped test refuses, because the file holds no marker.
    std::fs::write(s.top.join(FROZEN), FROZEN_TEXT).unwrap();
    refusal(
        steps::build(&s.ctx()),
        "`src/new.test.js`: test `sum t0` was skipped or filtered out.",
    );
    // A change that makes the frozen file skip each of its tests allows nothing either.
    let s = vitest(
        "whole-skip-added",
        &entry_none_passed("skipped", &["skipped"]),
        "",
    );
    std::fs::write(s.top.join(FROZEN), WHOLE_SKIP_TEXT).unwrap();
    let verdict = steps::build(&s.ctx());
    assert_ne!(verdict, Verdict::Pass);
    assert!(
        format!("{verdict:?}").contains("src/new.test.js"),
        "{verdict:?}"
    );
    assert!(!s.state.join("built.json").exists());
    std::fs::write(s.top.join(FROZEN), FROZEN_TEXT).unwrap();
    let message = refusal(
        steps::build(&s.ctx()),
        "`src/new.test.js`: test `sum t0` was skipped or filtered out.",
    );
    assert!(
        !message.contains("no test of this file passed"),
        "{message}"
    );
}

#[test]
fn build_keeps_its_reporter_arguments_when_the_runner_config_sets_a_reporter() {
    // The change adds a runner config that names its own reporter and output file. The core
    // still appends its arguments, and the command line wins over the config in the runner.
    let s = vitest("runner-config-reporter", PASSED, "");
    std::fs::write(
        s.top.join("vitest.config.mjs"),
        "export default { test: { reporters: ['junit'], outputFile: './results.xml' } };\n",
    )
    .unwrap();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let args = received(&s);
    assert_eq!(asked(&s, &args, VITEST_ARGS), ["run"]);
    assert_eq!(args.len(), 4, "{args:?}");
    // The same holds for jest.
    let s = scenario(
        "runner-config-json",
        "./jest",
        "jest",
        None,
        &runner(PASSED, ""),
    );
    std::fs::write(
        s.top.join("jest.config.cjs"),
        "module.exports = { json: true, outputFile: './results.json' };\n",
    )
    .unwrap();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let args = received(&s);
    assert!(asked(&s, &args, JEST_ARGS).is_empty(), "{args:?}");
    assert_eq!(args.len(), 2, "{args:?}");
}

#[test]
fn build_refuses_a_missing_results_file_of_the_runner() {
    // The runner passes and writes its results to another place, or not at all.
    let s = vitest("runner-no-file", PASSED, "rm \"$out\"");
    let message = refusal(
        steps::build(&s.ctx()),
        "`./vitest run`: the command passed, but the runner wrote no results file, so the core cannot tell which test files ran.",
    );
    // The missing file is the one problem: the core does not also name each frozen file.
    assert!(!message.contains("hold no entry"), "{message}");
}

#[test]
fn build_refuses_a_results_file_older_than_the_command() {
    // A file with an earlier time is not from this run of the command.
    let s = vitest("runner-old-file", PASSED, "touch -t 200001010000 \"$out\"");
    refusal(
        steps::build(&s.ctx()),
        "`./vitest run`: the results file is older than the start of the command, so the results are not the results of this run.",
    );
}

#[test]
fn build_refuses_runner_results_that_name_a_file_outside_the_repository() {
    let outside = r#"{"name":"/elsewhere/src/new.test.js","status":"passed","assertionResults":[{"title":"adds","status":"passed"}]}"#;
    for (label, entries) in [
        ("runner-outside", format!("{PASSED},{outside}")),
        // A path that leaves the repository through `..` is outside too.
        (
            "runner-outside-dots",
            format!(
                r#"{PASSED},{{"name":"$PWD/../other/a.test.js","status":"passed","assertionResults":[]}}"#
            ),
        ),
        // A path from the working folder is not the absolute path that the runners write.
        (
            "runner-relative",
            r#"{"name":"src/new.test.js","status":"passed","assertionResults":[{"title":"adds","status":"passed"}]}"#.to_string(),
        ),
    ] {
        let s = vitest(label, &entries, "");
        refusal(
            steps::build(&s.ctx()),
            "which is not a path inside the repository. So the results are not the results of this run.",
        );
    }
}

#[test]
fn build_refuses_runner_results_that_the_core_cannot_read() {
    for (label, after, reason) in [
        (
            "runner-not-json",
            "echo 'Test Files  1 passed' > \"$out\"",
            "the core cannot read the results file of the runner. The results are not JSON.",
        ),
        (
            "runner-other-json",
            "echo '{\"numTotalTests\":1}' > \"$out\"",
            "The results have no `testResults` list.",
        ),
        ("runner-empty", ": > \"$out\"", "The results are not JSON."),
        (
            "runner-folder",
            "rm \"$out\"; mkdir \"$out\"",
            "is a symlink or not a regular file, so the core does not read it.",
        ),
        (
            "runner-symlink",
            "mv \"$out\" \"$out.real\"; ln -s \"$out.real\" \"$out\"",
            "is a symlink or not a regular file, so the core does not read it.",
        ),
    ] {
        let s = vitest(label, PASSED, after);
        refusal(steps::build(&s.ctx()), reason);
    }
}

#[test]
fn build_notes_frozen_tests_that_an_unknown_command_form_does_not_prove() {
    // The command is no form that the core knows, so the exit code alone decides. The run
    // records the frozen test files that the core did not prove.
    for (label, command, program) in [
        ("runner-unknown", "./run-tests all", "run-tests"),
        // The command sets its own reporter, so the core adds none.
        (
            "runner-own-reporter",
            "./vitest run --reporter=junit",
            "vitest",
        ),
    ] {
        let s = scenario(label, command, program, None, &runner(PASSED, ""));
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{command}");
        // The core added no argument.
        let own: Vec<&str> = command.split(' ').skip(1).collect();
        assert_eq!(received(&s), own, "{command}");
        let bytes = std::fs::read(s.state.join(steps::UNPROVEN_FILE)).unwrap();
        let record: adlc_evidence::UnprovenTests = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(record.shape_problem(), None);
        assert_eq!(record.schema, adlc_evidence::UNPROVEN_SCHEMA);
        assert_eq!(record.step, "build");
        assert_eq!(record.files, [FROZEN]);
        assert_eq!(record.commands, [command]);
        // The statement of the step that ran the tests carries the record.
        assert_eq!(
            steps::statement_unproven(&s.state, "build", &record.tree).unwrap(),
            Some(bytes)
        );
        assert_eq!(
            steps::statement_unproven(&s.state, "static-checks", &record.tree).unwrap(),
            None
        );
        assert!(
            steps::statement_unproven(&s.state, "build", &"0".repeat(40))
                .unwrap_err()
                .message
                .contains("names another tree")
        );
    }
}

#[test]
fn build_notes_a_frozen_test_behind_a_script_that_is_not_a_plain_runner_command() {
    // The script runs the runner after another program, so appended arguments would not be
    // arguments of the runner alone. A script that the run base does not hold is unknown too.
    for (label, base, working) in [
        (
            "script-not-plain",
            r#"{"scripts":{"test":"tsc --noEmit && vitest run"}}"#,
            None,
        ),
        (
            "script-new",
            r#"{"scripts":{}}"#,
            Some(r#"{"scripts":{"test":"vitest run"}}"#),
        ),
    ] {
        let s = scenario(label, "./npm test", "npm", Some(base), &runner(PASSED, ""));
        if let Some(working) = working {
            std::fs::write(s.top.join("package.json"), working).unwrap();
        }
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{label}");
        assert_eq!(received(&s), ["test"], "{label}");
        let bytes = std::fs::read(s.state.join(steps::UNPROVEN_FILE)).unwrap();
        let record: adlc_evidence::UnprovenTests = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(record.files, [FROZEN], "{label}");
        assert_eq!(record.commands, ["./npm test"], "{label}");
    }
}

#[test]
fn a_new_build_removes_the_record_of_unproven_tests() {
    let s = scenario(
        "runner-unknown-cleared",
        "./run-tests",
        "run-tests",
        None,
        "#!/bin/sh\nexit 0\n",
    );
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert!(s.state.join(steps::UNPROVEN_FILE).exists());
    // A build that fails leaves no record of an earlier pass.
    evidence_repo::write_executable(&s.top.join("run-tests"), "#!/bin/sh\nexit 1\n", 0o755);
    assert!(matches!(steps::build(&s.ctx()), Verdict::NotReady { .. }));
    assert!(!s.state.join(steps::UNPROVEN_FILE).exists());
}

#[test]
fn a_failed_runner_command_fails_as_before() {
    // The runner fails. The refusal is the one of every failed test command: the core
    // reruns nothing and reads no results.
    let s = scenario(
        "runner-fails",
        "./vitest run",
        "vitest",
        None,
        "#!/bin/sh\necho ' FAIL  src/new.test.js > adds'\nexit 1\n",
    );
    let Verdict::NotReady { message, next } = steps::build(&s.ctx()) else {
        panic!("a failed test command must refuse");
    };
    assert!(
        message.contains("Test command (`./vitest run`) failed with exit code 1.")
            && message.contains("FAIL  src/new.test.js > adds"),
        "{message}"
    );
    assert!(!message.contains("runner results"), "{message}");
    assert!(
        next.contains("Dispatch the builder to fix every failed check"),
        "{next}"
    );
    assert!(!s.state.join(steps::FLAKY_FILE).exists());
    assert!(!s.state.join(steps::UNPROVEN_FILE).exists());
    assert!(!s.state.join("output/build/test-rerun.log").exists());
    assert!(!s.state.join("output/build/test-full.log").exists());
    assert!(!s.state.join("built.json").exists());
}

#[test]
fn only_the_scope_command_that_covers_the_frozen_test_is_asked() {
    // Two scopes: the frozen test is under `src/`, whose command is the runner. The other
    // command covers no frozen test of the pack, so it runs as configured.
    let s = Scenario::new("runner-scopes", true, &support::file_check("missing-full"));
    std::fs::write(
        s.top.join(".adlc/config.json"),
        serde_json::json!({"test":{
            "command": support::file_check("missing-full"),
            "scopes":[
                {"paths":["src/**"],"command":"./src/vitest run"},
                {"paths":["docs/**"],"command":"./docs/jest"}
            ]
        }})
        .to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(s.top.join("docs")).unwrap();
    let programs = ["src/vitest", "docs/jest"];
    for program in programs {
        evidence_repo::write_executable(&s.top.join(program), "#!/bin/sh\nexit 1\n", 0o755);
    }
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    std::fs::write(
        s.top.join(FROZEN),
        "test('adds', () => { expect(1 + 1).toBe(2); });\n",
    )
    .unwrap();
    // The change touches both scopes, so both commands run.
    std::fs::write(s.top.join("docs/notes.txt"), "Synthetic notes.\n").unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    for program in programs {
        evidence_repo::write_executable(&s.top.join(program), &runner(PASSED, ""), 0o755);
    }
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let args = received(&s);
    assert_eq!(asked(&s, &args, VITEST_ARGS), ["run"]);
    let second = std::fs::read_to_string(s.state.join("output/build/test-2.log")).unwrap();
    assert_eq!(second, "", "the other scope command got no argument");
    assert!(!s.state.join(steps::UNPROVEN_FILE).exists());
}
