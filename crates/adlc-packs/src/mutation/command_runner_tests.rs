use super::*;

#[cfg(unix)]
#[test]
fn mutation_records_baseline_mutant_and_syntax_kinds() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch =
        adlc_conformance::fixture::Scratch::new(&root.join("target/tmp"), "trace-mutation")
            .unwrap();
    let top = &scratch.path;
    let script = top.join("check");
    fs::write(&script, "#!/bin/sh\nif test \"$1\" = syntax; then exit 0; fi\nif grep -q 'let _ = 1;' source.rs; then exit 0; fi\nexit 1\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let mut pack = manifest::builtin()
        .unwrap()
        .iter()
        .find(|p| p.id == "rust")
        .unwrap()
        .clone();
    pack.syntax_check = Some("./check syntax".into());
    let packs = [pack];
    fs::write(top.join("source.rs"), "fn main() { let _ = 1; }\n").unwrap();
    let mut mutants = builtin("rust")
        .unwrap()
        .generate(vec![Input {
            file: "source.rs".into(),
            bytes: fs::read(top.join("source.rs")).unwrap(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    mutants.truncate(1);
    assert_eq!(mutants.len(), 1);
    let ((), trace) = crate::trace::recording(|| {
        baseline(
            top,
            "./check",
            adlc_base::clock::now() + Duration::from_secs(30),
            &[(&packs[0], vec!["source.rs".into()])],
        )
        .unwrap();
        let mut runner = CommandRunner {
            switched: None,
            top,
            command: "./check",
            related: BTreeMap::new(),
            packs: &packs,
            log: None,
            setup_error: None,
            killing_file: None,
            syntax_check: None,
            rechecks: Default::default(),
            decided_by: None,
            killing_test: None,
            stopped_at: None,
            classic: Classic::default(),
            passed_tests: BTreeMap::new(),
        };
        adlc_mutator::run(
            top,
            &top.join("state"),
            &mut mutants,
            adlc_base::clock::now() + Duration::from_secs(30),
            Duration::from_secs(10),
            &mut runner,
        )
        .unwrap();
    });
    assert_eq!(mutants[0].outcome, "killed");
    let kinds: Vec<_> = trace
        .commands
        .iter()
        .map(|command| command["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["syntax", "baseline", "mutant", "syntax"]);
}

#[test]
fn no_time_for_mutants_explains_setup_and_the_saved_baseline_without_hang_guidance() {
    let refusal = no_progress(
        &json!({"id":"synthetic", "timeoutMs":0}),
        Duration::from_millis(12),
    );
    assert_eq!(
        refusal.message,
        "No time was left for mutants after the baseline and syntaxCheck; no mutant started in this call."
    );
    assert_eq!(
        refusal.next,
        "Call done to continue. The next call reuses the saved baseline and gives mutants nearly the whole budget."
    );
}

#[test]
fn reported_assertions_skip_classification_but_build_failures_do_not() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch =
        adlc_conformance::fixture::Scratch::new(&root.join("target/tmp"), "reported-assertions")
            .unwrap();
    let top = &scratch.path;
    fs::write(
        top.join("helper.rs"),
        r#"
fn main() {
    match std::env::args().nth(1).as_deref().unwrap() {
        "rust" => println!("test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s"),
        "tap" => println!("not ok 1 - assertion\n  ---\n  failureType: 'testCodeFailure'\n  code: 'ERR_ASSERTION'\n  ..."),
        "spec" => println!("test at test/example.test.ts:5:1\n✖ assertion (1ms)\n  AssertionError [ERR_ASSERTION]: unequal"),
        "compile" => println!("error: could not compile example"),
        "tap-load" => println!("not ok 1 - test/example.test.ts\n  ---\n  failureType: 'testCodeFailure'\n  code: 'ERR_TEST_FAILURE'\n  ..."),
        "spec-load" => println!("test at test/example.test.ts:1:1\n✖ test/example.test.ts (1ms)\n  SyntaxError: unexpected token"),
        "empty-rust" => println!("test result: FAILED. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s"),
        "tap-truncated" => println!("not ok 1 - assertion\n  ---\n  failureType: 'testCodeFailure'\n  code: 'ERR_ASSERTION'"),
        "tap-outside" => println!("not ok 1 - load\n  ---\n  failureType: 'testCodeFailure'\n  ...\n  code: 'ERR_ASSERTION'"),
        "assertion-only" => println!("AssertionError [ERR_ASSERTION]: unequal"),
        "vitest" => println!(" RUN  v3.2.4 /synthetic\n Failed Tests 1\n FAIL  example.test.ts > assertion\nAssertionError: unequal\n Test Files  1 failed (1)\n      Tests  1 failed | 2 passed (3)"),
        "vitest-color" => println!("\x1b[7m RUN \x1b[27m \x1b[36mv3.2.4\x1b[39m /synthetic\n Failed Tests 1\n FAIL  example.test.ts > assertion\n\x1b[31mAssertionError:\x1b[39m unequal\n Test Files  \x1b[31m1 failed\x1b[39m (1)\n      Tests  \x1b[31m1 failed\x1b[39m | 2 passed (3)"),
        "vitest-load" => println!(" RUN  v3.2.4 /synthetic\n⎯⎯⎯⎯ Failed Suites 1 ⎯⎯⎯⎯\n Test Files  1 failed (1)\n      Tests  no tests"),
        "vitest-mixed" => println!(" RUN  v3.2.4 /synthetic\n⎯⎯⎯⎯ Failed Suites 1 ⎯⎯⎯⎯\n Test Files  2 failed (2)\n      Tests  1 failed (1)"),
        "vitest-errors" => println!(" RUN  v3.2.4 /synthetic\n Test Files  1 failed (1)\n      Tests  1 failed (1)\n     Errors  1 error"),
        "vitest-truncated" => println!(" Test Files  1 failed (1)\n      Tests  1 failed (1)"),
        "vitest-dynamic" => println!(" RUN  v3.2.4 /synthetic\n Failed Tests 1\n FAIL  example.test.ts > dynamic\nError: Transform failed with 1 error:\n Test Files  1 failed (1)\n      Tests  1 failed (1)"),
        "vitest-summary-only" => println!(" RUN  v3.2.4 /synthetic\n Test Files  1 failed (1)\n      Tests  1 failed (1)"),
        "vitest-two-files" => println!(" RUN  v3.2.4 /synthetic\n Failed Tests 2\n FAIL  example.test.ts > first\nAssertionError: unequal\n FAIL  other.test.ts > second\nAssertionError: unequal\n Test Files  2 failed (2)\n      Tests  2 failed (2)"),
        "vitest-grouped" => println!(" RUN  v3.2.4 /synthetic\n Failed Tests 2\n FAIL  example.test.ts > first\n FAIL  example.test.ts > second\nAssertionError: unequal\n Test Files  1 failed (1)\n      Tests  2 failed (2)"),
        "vitest-two-banners" => println!(" RUN  v3.2.4 /synthetic\n RUN  v3.2.4 /synthetic\n Failed Tests 1\n FAIL  example.test.ts > assertion\nAssertionError: unequal\n Test Files  1 failed (1)\n      Tests  1 failed (1)"),
        "vitest-before-banner" => println!("earlier output\n RUN  v3.2.4 /synthetic\n Failed Tests 1\n FAIL  example.test.ts > assertion\nAssertionError: unequal\n Test Files  1 failed (1)\n      Tests  1 failed (1)"),
        "vitest-long" | "vitest-huge" => {
            println!(" RUN  v3.2.4 /synthetic");
            let size = if std::env::args().nth(1).as_deref() == Some("vitest-long") { 10 * 1024 } else { 70 * 1024 };
            println!("{}", "x".repeat(size));
            println!(" Failed Tests 1\n FAIL  example.test.ts > assertion\nAssertionError: unequal\n Test Files  1 failed (1)\n      Tests  1 failed (1)");
        }
        "syntax" => std::fs::write("syntax-started", "yes").unwrap(),
        _ => unreachable!(),
    }
    std::process::exit(1);
}
"#,
    )
    .unwrap();
    let executable = format!("helper{}", std::env::consts::EXE_SUFFIX);
    assert!(
        std::process::Command::new("rustc")
            .current_dir(top)
            .args(["helper.rs", "-o", &executable])
            .status()
            .unwrap()
            .success()
    );
    let mut pack = manifest::builtin().unwrap()[0].clone();
    pack.files = vec!["**/*.rs".into()];
    pack.syntax_check = Some(format!("./{executable} syntax"));
    let packs = [pack];
    for (report, proves_assertion) in [
        ("rust", true),
        ("tap", true),
        ("spec", true),
        ("compile", false),
        ("tap-load", false),
        ("spec-load", false),
        ("empty-rust", false),
        ("tap-truncated", false),
        ("tap-outside", false),
        ("assertion-only", false),
        ("vitest", true),
        ("vitest-color", true),
        ("vitest-load", false),
        ("vitest-mixed", false),
        ("vitest-errors", false),
        ("vitest-truncated", false),
        ("vitest-long", true),
        ("vitest-huge", false),
        ("vitest-dynamic", false),
        ("vitest-summary-only", false),
        ("vitest-grouped", true),
        ("vitest-two-files", true),
        ("vitest-two-banners", false),
        ("vitest-before-banner", false),
    ] {
        let marker = top.join("syntax-started");
        if marker.exists() {
            fs::remove_file(&marker).unwrap();
        }
        let command = format!("./{executable} {report}");
        // The same log is reused: a previous assertion must not classify this run.
        let mut runner = CommandRunner {
            switched: None,
            top,
            related: BTreeMap::new(),
            command: &command,
            packs: &packs,
            log: Some(top.join("test.log")),
            setup_error: None,
            killing_file: None,
            syntax_check: None,
            rechecks: Default::default(),
            decided_by: None,
            killing_test: None,
            stopped_at: None,
            classic: Classic::default(),
            passed_tests: BTreeMap::new(),
        };
        assert_eq!(
            runner
                .classify("source.rs", &command, Duration::from_secs(10))
                .unwrap(),
            if proves_assertion {
                RunResult::Failed
            } else {
                RunResult::Unviable
            },
            "{report}"
        );
        assert_eq!(marker.exists(), !proves_assertion, "{report}");
        // Only a verified vitest assertion names the killing file.
        assert_eq!(
            runner.take_killing_file(),
            (proves_assertion && report.starts_with("vitest")).then(|| adlc_mutator::TestFile {
                file: "example.test.ts".into(),
                project: None,
            }),
            "{report}"
        );
        assert_eq!(runner.take_killing_file(), None, "{report}");
        // The syntaxCheck outcome is recorded only when the check ran, and a failure names a reason.
        let syntax = runner.take_syntax_check();
        if proves_assertion {
            assert_eq!(syntax, None, "{report}");
        } else {
            let syntax = syntax.unwrap_or_else(|| panic!("{report}: syntaxCheck must be recorded"));
            assert_eq!(syntax.status, adlc_mutator::SyntaxStatus::Fail, "{report}");
            assert!(syntax.reason.is_some_and(|r| !r.is_empty()), "{report}");
        }
        assert_eq!(runner.take_syntax_check(), None, "{report}");
    }
}

#[test]
fn vitest_captured_reports_are_classified() {
    // Real vitest 3.2.7 output from a synthetic project.
    // NO_COLOR=1 except the FORCE_COLOR=1 capture.
    // Only the project root, timestamps and durations have been normalized.
    for (name, report, failed) in [
        (
            "assertion",
            include_str!("../../tests/fixtures/vitest-3.2.7-assertion.txt"),
            true,
        ),
        (
            "missing-import",
            include_str!("../../tests/fixtures/vitest-3.2.7-missing-import.txt"),
            false,
        ),
        (
            "syntax",
            include_str!("../../tests/fixtures/vitest-3.2.7-syntax.txt"),
            false,
        ),
        (
            "dynamic-import",
            include_str!("../../tests/fixtures/vitest-3.2.7-dynamic-import.txt"),
            false,
        ),
        (
            "two-failures",
            include_str!("../../tests/fixtures/vitest-3.2.7-two-failures.txt"),
            true,
        ),
        (
            "color",
            include_str!("../../tests/fixtures/vitest-3.2.7-color.txt"),
            true,
        ),
    ] {
        assert_eq!(test_report::reports_failed_test(report), failed, "{name}");
        assert_eq!(
            test_report::killing_file(report),
            failed.then(|| adlc_mutator::TestFile {
                file: "source.test.ts".into(),
                project: None,
            }),
            "{name}"
        );
    }
}

#[test]
fn slow_classification_counts_as_timeout_without_a_viability_decision() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch =
        adlc_conformance::fixture::Scratch::new(&root.join("target/tmp"), "classification-timeout")
            .unwrap();
    let top = &scratch.path;
    fs::write(
        top.join("helper.rs"),
        r#"
fn main() {
    if std::env::args().nth(1).as_deref() == Some("syntax") {
        std::fs::write("syntax-started", "yes").unwrap();
        while !std::path::Path::new("syntax-release").exists() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    } else {
        std::process::exit(1);
    }
}
"#,
    )
    .unwrap();
    let executable = format!("helper{}", std::env::consts::EXE_SUFFIX);
    assert!(
        std::process::Command::new("rustc")
            .current_dir(top)
            .args(["helper.rs", "-o", &executable])
            .status()
            .unwrap()
            .success()
    );
    let command = format!("./{executable}");
    let mut pack = manifest::builtin()
        .unwrap()
        .iter()
        .find(|p| p.id == "rust")
        .unwrap()
        .clone();
    pack.syntax_check = Some(format!("{command} syntax"));
    let packs = [pack];
    fs::write(top.join("source.rs"), "fn main() { let _ = 1; }\n").unwrap();
    let mut mutants = builtin("rust")
        .unwrap()
        .generate(vec![Input {
            file: "source.rs".into(),
            bytes: fs::read(top.join("source.rs")).unwrap(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    mutants.truncate(1);
    assert_eq!(mutants.len(), 1);
    let mut runner = CommandRunner {
        switched: None,
        top,
        related: BTreeMap::new(),
        command: &command,
        packs: &packs,
        log: None,
        setup_error: None,
        killing_file: None,
        syntax_check: None,
        rechecks: Default::default(),
        decided_by: None,
        killing_test: None,
        stopped_at: None,
        classic: Classic::default(),
        passed_tests: BTreeMap::new(),
    };
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let _advance = crate::test_advance::AdvanceAfter::new(
        &clock,
        top.join("syntax-started"),
        Duration::from_secs(2),
    );
    adlc_mutator::run(
        top,
        &top.join("state"),
        &mut mutants,
        adlc_base::clock::now() + Duration::from_secs(3600),
        Duration::from_secs(2),
        &mut runner,
    )
    .unwrap();
    assert!(
        top.join("syntax-started").exists(),
        "exercise the real slow syntaxCheck"
    );
    assert_eq!(mutants[0].outcome, "timeout");
    assert_eq!(mutants[0].timeout_ms, 2000);
}

#[test]
fn the_checks_that_run_first_run_the_selected_test_runner_with_plain_words() {
    let spec = |checks: &[&str]| {
        let lines = checks
            .iter()
            .enumerate()
            .map(|(n, check)| {
                // An evidence check names what the pull request records; no command runs it.
                if check.starts_with("pull-request:") {
                    format!("Check {}: {check}\n", n + 1)
                } else {
                    format!("Check {}: `{check}`\n", n + 1)
                }
            })
            .collect::<String>();
        let outcomes = checks
            .iter()
            .enumerate()
            .map(|(n, _)| format!("Outcome {}.\n", n + 1))
            .collect::<String>();
        format!(
            "# Checks\n\n## Intent\nCheck shipping.\n\n## Done when\n{outcomes}\n## Out of scope\n\n---\n\n## Appendix\n### Checks\n{lines}"
        )
    };
    let selected = "cargo test --offline -p adlc-core";
    let many = (0..10)
        .map(|n| format!("cargo test -p adlc-core case_{n}"))
        .collect::<Vec<_>>();
    let many = many.iter().map(String::as_str).collect::<Vec<_>>();
    for (name, command, checks, expected) in [
        (
            "a check of the same runner runs first",
            selected,
            &["cargo test -p adlc-core --test it mutation_"][..],
            &["cargo test -p adlc-core --test it mutation_"][..],
        ),
        (
            "variables before the runner do not count",
            selected,
            &["RUST_LOG=off cargo test -p adlc-core waits"],
            &["RUST_LOG=off cargo test -p adlc-core waits"],
        ),
        (
            "another runner does not run first",
            selected,
            &[
                "cargo nextest run -p adlc-core",
                "grep -q done docs/contract.md",
            ],
            &[],
        ),
        (
            "the selected command itself does not run first",
            selected,
            &[selected],
            &[],
        ),
        (
            "options for the test program stop the early stop, so they do not run first",
            selected,
            &["cargo test -p adlc-core -- --nocapture"],
            &[],
        ),
        (
            "a shell operator makes more than one command",
            selected,
            &["cargo test -p adlc-core a && cargo test -p adlc-core b"],
            &[],
        ),
        (
            "a quoted word is not plain",
            selected,
            &["cargo test -p adlc-core 'a b'"],
            &[],
        ),
        (
            "a repeated check runs once",
            selected,
            &["cargo test -p adlc-core a", "cargo test -p adlc-core a"],
            &["cargo test -p adlc-core a"],
        ),
        ("at most eight run first", selected, &many[..], &many[..8]),
        (
            "an evidence check runs no command",
            selected,
            &[
                "pull-request: cargo test -p adlc-core timings",
                "cargo test -p adlc-core a",
            ],
            &["cargo test -p adlc-core a"],
        ),
        (
            "a selected command with an operator has no checks first",
            "cargo test || true",
            &["cargo test -p adlc-core a"],
            &[],
        ),
    ] {
        assert_eq!(checks_of_spec(&spec(checks), command), expected, "{name}");
    }
    assert!(checks_of_spec("not a spec", selected).is_empty());
}

/// Each row: the parts of a kept selection, whether the named test fails when it runs alone,
/// the outcome, the line that stopped the run, and the alone command that ran. The suite
/// prints `test b ... FAILED` in its part `two` and then hangs, so only a stop ends it in time.
#[cfg(unix)]
#[test]
fn a_kept_chain_stops_in_the_part_that_printed_the_line_and_runs_the_test_alone_there() {
    use std::os::unix::fs::PermissionsExt;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch =
        adlc_conformance::fixture::Scratch::new(&root.join("target/tmp"), "kept-chain-stop")
            .unwrap();
    let top = &scratch.path;
    // `alone-fails` says whether the run of `b` alone fails. Each start is logged.
    fs::write(
        top.join("suite"),
        "#!/bin/sh\necho \"$*\" >> calls\ncase \"$*\" in\n  syntax*) exit 0;;\n  *--exact*) if test -f alone-fails; then echo 'test b ... FAILED'; exit 101; fi; echo 'test b ... ok'; exit 0;;\n  one*) echo 'test a ... ok'; exit 0;;\n  two*) echo 'test b ... FAILED'; if test -f full-hangs; then while [ ! -e full-release ]; do sleep 0.02; done; fi; exit 101;;\nesac\nexit 2\n",
    )
    .unwrap();
    fs::set_permissions(top.join("suite"), fs::Permissions::from_mode(0o755)).unwrap();
    let mut pack = manifest::builtin()
        .unwrap()
        .iter()
        .find(|p| p.id == "rust")
        .unwrap()
        .clone();
    pack.syntax_check = Some("./suite syntax".into());
    let packs = [pack];
    type Row<'a> = (
        &'a str,
        &'a [&'a str],
        bool,
        RunResult,
        Option<&'a str>,
        &'a str,
    );
    let rows: &[Row] = &[
        (
            "a chain kills in its second part after the alone run",
            &["./suite one", "./suite two"],
            true,
            RunResult::Failed,
            Some("test b ... FAILED"),
            "two -- --exact b",
        ),
        (
            "a part with filters after `--` runs the test alone with its filters",
            &["./suite one", "./suite two -- filter"],
            true,
            RunResult::Failed,
            Some("test b ... FAILED"),
            "two -- filter --exact b",
        ),
        (
            "a test that passes alone does not kill, and the full chain decides",
            &["./suite one", "./suite two"],
            false,
            RunResult::Failed,
            None,
            "two -- --exact b",
        ),
    ];
    for (name, parts, alone_fails, outcome, stopped, alone) in rows {
        for file in ["calls", "alone-fails", "full-hangs"] {
            let _ = fs::remove_file(top.join(file));
        }
        if *alone_fails {
            fs::write(top.join("alone-fails"), "").unwrap();
            fs::write(top.join("full-hangs"), "").unwrap();
        }
        let parts = parts.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
        let command = command::chain(&parts);
        assert!(stop_at(&packs, &command).is_some(), "{name}");
        let mut runner = CommandRunner {
            switched: None,
            top,
            related: BTreeMap::new(),
            command: &command,
            packs: &packs,
            log: Some(top.join("test.log")),
            setup_error: None,
            killing_file: None,
            syntax_check: None,
            rechecks: Default::default(),
            decided_by: None,
            killing_test: None,
            stopped_at: None,
            classic: Classic::default(),
            passed_tests: BTreeMap::from([(
                command.clone(),
                std::sync::Arc::new(["a".to_owned(), "b".to_owned()].into()),
            )]),
        };
        let started = adlc_base::clock::now();
        let got = runner
            .classify("source.rs", &command, Duration::from_secs(40))
            .unwrap();
        assert!(
            adlc_base::clock::since(started) < Duration::from_secs(30),
            "{name}"
        );
        assert_eq!(got, *outcome, "{name}");
        assert_eq!(runner.take_stopped_at().as_deref(), *stopped, "{name}");
        let calls = fs::read_to_string(top.join("calls")).unwrap();
        assert!(calls.lines().any(|line| line == *alone), "{name}: {calls}");
    }
}

/// A failed selected baseline of the one-off reply names its failed tests and keeps them in
/// the run folder that the request names. A failure only in tests outside the run's files
/// says so, and never asks to change new tests or the implementation.
#[cfg(unix)]
#[test]
fn a_failed_selected_baseline_names_its_failed_tests_and_whether_they_are_the_runs() {
    use std::os::unix::fs::PermissionsExt;
    // Each row: the name, the failed-test line, whether the request names a run folder, and
    // whether the next action treats the failure as outside the change.
    let rows: [(&str, &str, bool, bool); 3] = [
        (
            "a test of the run fails",
            "test it::mine ... FAILED",
            true,
            false,
        ),
        (
            "only a test outside the run fails",
            "test other::slow ... FAILED",
            true,
            true,
        ),
        (
            "no run folder keeps no record",
            "test other::slow ... FAILED",
            false,
            false,
        ),
    ];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (row, line, with_run, outside) in rows {
        let scratch = adlc_conformance::fixture::Scratch::new(
            &root.join("target/tmp"),
            "failed-selected-baseline",
        )
        .unwrap();
        let top = &scratch.path;
        let run_dir = top.join(".git/run");
        fs::create_dir_all(top.join("tests")).unwrap();
        fs::create_dir_all(&run_dir).unwrap();
        fs::write(top.join("tests/it.rs"), "#[test]\nfn mine() {}\n").unwrap();
        let script = top.join("check");
        fs::write(&script, format!("#!/bin/sh\necho '{line}'\nexit 1\n")).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let mut input = json!({"repo":top,"pack":"rust","testCommand":"./check",
            "changed":[{"file":"tests/it.rs","lines":null}]});
        if with_run {
            input["runDir"] = json!(run_dir);
        }
        let reply = mutate_reply(&input);
        let message = reply["error"]
            .as_str()
            .unwrap_or_else(|| panic!("{row}: {reply}"));
        let next = reply["next"].as_str().unwrap();
        let name = line
            .strip_prefix("test ")
            .and_then(|rest| rest.strip_suffix(" ... FAILED"))
            .unwrap();
        let record = fs::read(run_dir.join(crate::failed_tests::FILE)).ok();
        assert_eq!(record.is_some(), with_run, "{row}: {reply}");
        assert_eq!(
            message.contains(&format!("`{name}`")),
            with_run,
            "{row}: {message}"
        );
        if let Some(record) = record {
            let record: Value = serde_json::from_slice(&record).unwrap();
            assert_eq!(record["step"], "mutation", "{row}");
            assert_eq!(record["commands"][0]["tests"], json!([name]), "{row}");
        }
        assert_eq!(
            next.contains("restore the implementation") || next.contains("new test file"),
            !outside,
            "{row}: {next}"
        );
        assert_eq!(
            next.contains("outside the change"),
            outside,
            "{row}: {next}"
        );
    }
}
