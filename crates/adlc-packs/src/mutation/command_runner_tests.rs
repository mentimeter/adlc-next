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
            Instant::now() + Duration::from_secs(30),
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
            stopped_at: None,
            classic: Classic::default(),
            passed_tests: BTreeMap::new(),
        };
        adlc_mutator::run(
            top,
            &top.join("state"),
            &mut mutants,
            Instant::now() + Duration::from_secs(30),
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
#[cfg(unix)]
fn mutant_missing_tool_diagnostic_does_not_change_classification() {
    use std::os::unix::fs::PermissionsExt;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch =
        adlc_conformance::fixture::Scratch::new(&root.join("target/tmp"), "mutant-tool-output")
            .unwrap();
    let top = &scratch.path;
    let script = top.join("check");
    let packs = manifest::builtin().unwrap();
    let mut pack = packs.iter().find(|pack| pack.id == "rust").unwrap().clone();
    let setup = packs.iter().find_map(|pack| pack.setup.as_ref()).unwrap();
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nif grep -q 'let _ = 1;' source.rs || test \"$1\" = pass; then exit 0; fi\nprintf \"%s\\n\" \"{} '{}'\"\nexit 1\n",
            setup.missing[0], setup.tools[0]
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let source = "fn main() { let _ = 1; }\n";
    fs::write(top.join("source.rs"), source).unwrap();
    for (syntax, expected) in [("pass", "killed"), ("fail", "unviable")] {
        pack.syntax_check = Some(format!("./check {syntax}"));
        let mut mutants = builtin("rust")
            .unwrap()
            .generate(vec![Input {
                file: "source.rs".into(),
                bytes: source.as_bytes().to_vec(),
                lines: None,
            }])
            .unwrap()
            .mutants;
        mutants.truncate(1);
        let mut runner = CommandRunner {
            switched: None,
            top,
            command: "./check",
            related: BTreeMap::new(),
            packs: std::slice::from_ref(&pack),
            log: None,
            setup_error: None,
            killing_file: None,
            syntax_check: None,
            rechecks: Default::default(),
            decided_by: None,
            stopped_at: None,
            classic: Classic::default(),
            passed_tests: BTreeMap::new(),
        };
        adlc_mutator::run(
            top,
            &top.join("state"),
            &mut mutants,
            Instant::now() + Duration::from_secs(30),
            Duration::from_secs(10),
            &mut runner,
        )
        .unwrap();
        assert_eq!(mutants[0].outcome, expected);
    }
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
fn pending_cached_timeout_is_not_reported_as_time_given_this_call() {
    let mut mutant = builtin("rust")
        .unwrap()
        .generate(vec![Input {
            file: "source.rs".into(),
            bytes: b"fn main() { let _ = 1; }".to_vec(),
            lines: None,
        }])
        .unwrap()
        .mutants
        .remove(0);
    reuse_outcome(
        &mut mutant,
        &json!({"outcome":"pending", "ms":123, "timeoutMs":987654321}),
    )
    .unwrap();
    assert_eq!(mutant.ms, 0);
    assert_eq!(mutant.timeout_ms, 0);
    let baseline = Duration::from_millis(12);
    let no_time = no_progress(&serde_json::to_value(&mutant).unwrap(), baseline);
    assert!(no_time.message.contains("no mutant started"));
    assert!(!no_time.message.contains("987654321"));
    mutant.timeout_ms = 456;
    let started = no_progress(&serde_json::to_value(&mutant).unwrap(), baseline);
    assert!(started.message.contains("received 456 ms"));
    assert!(!started.message.contains("987654321"));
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
            // Two files in the FAIL headers still kill, but name no single killing file.
            (proves_assertion && report.starts_with("vitest") && report != "vitest-two-files")
                .then(|| adlc_mutator::TestFile {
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
        std::thread::sleep(std::time::Duration::from_secs(30));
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
        stopped_at: None,
        classic: Classic::default(),
        passed_tests: BTreeMap::new(),
    };
    adlc_mutator::run(
        top,
        &top.join("state"),
        &mut mutants,
        Instant::now() + Duration::from_secs(3600),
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
