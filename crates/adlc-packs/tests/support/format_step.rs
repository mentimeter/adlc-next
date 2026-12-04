use super::*;

#[test]
fn format_path_matching_requires_a_complete_changed_path() {
    for output in [
        "tests/a.rs(3,5): error",
        "tests/a.rs.bak",
        "/repo/crates/x/tests/a.rs",
        "other-tests/a.rs",
        "prefix/a/tests/a.rs",
        "tests/a.rs/child",
        "tests/a.rs-extra",
    ] {
        assert!(
            !format_output_names(output, "tests/a.rs", "/repo/tests/a.rs"),
            "{output}"
        );
    }
    for output in [
        "tests/a.rs",
        "Diff in /repo/tests/a.rs:1:",
        "a/tests/a.rs",
        "b/tests/a.rs",
        "\"tests/a.rs\"",
        "'tests/a.rs'",
        "tests/a.rs)",
        "tests/a.rs,",
        "tests/a.rs remaining",
        "a\\tests\\a.rs",
    ] {
        assert!(
            format_output_names(output, "tests/a.rs", "/repo/tests/a.rs"),
            "{output}"
        );
    }
}

#[test]
fn static_output_matches_plain_and_pretty_typescript_diagnostics() {
    let plain = "src/a.test.ts(3,5): error TS2322: Wrong type.";
    let pretty = "\x1b[96msrc/a.test.ts\x1b[0m:\x1b[93m3\x1b[0m:5 - \x1b[91merror\x1b[0m TS2345: Wrong argument.";
    let output = format!("{plain}\n{pretty}\n");
    assert_eq!(
        static_output_failures(
            &output,
            Path::new("/repo"),
            &["src/a.test.ts".into()],
            &[],
            &[]
        ),
        [plain, "src/a.test.ts:3:5 - error TS2345: Wrong argument."]
    );
}

#[test]
fn static_output_ignores_typescript_continuations_and_filters_each_diagnostic() {
    let refused = "src/a.test.ts(6,5): error TS2307: Cannot find module 'external'.";
    let output = format!(
        "src/a.test.ts:3:5 - error TS2305: Missing export.\n\
         3  import {{ missing }} from './code';\n\
         src/a.test.ts(4,5): error TS2307: Cannot find module './code'.\n\
         src/code.ts:4:2 - error TS2322: Wrong type.\n  src/a.test.ts:5:4\n\
         Found 2 errors in src/a.test.ts:3\n{refused}\n"
    );
    assert_eq!(
        static_output_failures(
            &output,
            Path::new("/repo"),
            &["src/a.test.ts".into()],
            &[
                "error TS2305:".into(),
                "error TS2307: Cannot find module '.".into()
            ],
            &[],
        ),
        [refused]
    );
}

#[test]
fn static_output_matches_generic_paths_and_bounds_the_refusal() {
    let line = "error in /repo/src/a.test.ts: invalid test";
    let output = format!(
        "error in src/a.test.ts.bak: ignored\n{}",
        format!("{line}\n").repeat(51)
    );
    let lines = static_output_failures(
        &output,
        Path::new("/repo"),
        &["src/a.test.ts".into()],
        &[],
        &[],
    );
    assert_eq!(lines.len(), 51);
    assert_eq!(lines.first().unwrap(), line);
    assert_eq!(lines.last().unwrap(), "and 1 more");
}

#[test]
fn static_output_only_allows_a_prefix_of_the_diagnostic() {
    let refused = r#"test/new.test.ts(5,7): error TS2322: Type '"error TS2339:"' is not assignable to type 'number'."#;
    let output = format!(
        "{refused}\ntest/new.test.ts:6:7 - error TS2339: Property 'missing' does not exist."
    );
    assert_eq!(
        static_output_failures(
            &output,
            Path::new("/repo"),
            &["test/new.test.ts".into()],
            &["error TS2339:".into()],
            &[],
        ),
        [refused]
    );
}

#[test]
fn static_output_caps_total_bytes_and_counts_omitted_lines() {
    let line = format!("test/new.test.ts(5,7): error TS2322: {}\n", "é".repeat(950));
    let lines = static_output_failures(
        &line.repeat(20),
        Path::new("/repo"),
        &["test/new.test.ts".into()],
        &[],
        &[],
    );
    assert!(lines.join("\n").len() <= 4096);
    assert!(lines[0].starts_with("test/new.test.ts(5,7): error TS2322:"));
    assert_eq!(
        lines.last().unwrap(),
        &format!("and {} more", 21 - lines.len())
    );
}

#[test]
fn static_output_groups_errors_by_primary_location() {
    let refused = concat!(
        "error[E0308]: Wrong type\n",
        "  --> C:\\repo\\tests\\a.rs:5:7\n",
        "   |\n",
        "   | expected number\n",
        "note: detail\n",
        "help: fix this test\n",
    );
    let output = format!(
        concat!(
            "warning: advice\n  --> tests/a.rs:1:1\n",
            "error[E0425]: Missing function\n  --> ./tests/a.rs:3:5\n",
            "error[E0308]: Wrong source type\n",
            "  --> src/lib.rs:1:1\n  ::: tests/a.rs:2:2\n  --> tests/a.rs:3:3\n",
            "{refused}",
            "error: could not compile `fixture` (test \"a\")\n",
        ),
        refused = refused
    );
    assert_eq!(
        static_output_failures(
            &output,
            Path::new(r"C:\repo"),
            &["tests/a.rs".into()],
            &["error[E0425]".into()],
            &[],
        ),
        refused.lines().collect::<Vec<_>>()
    );
}

#[test]
fn static_output_counts_grouped_diagnostic_lines_toward_the_cap() {
    let output = format!(
        "error: Invalid test\n  --> tests/a.rs:1:1\n{}",
        "help: more context\n".repeat(50)
    );
    let lines = static_output_failures(
        &output,
        Path::new("/repo"),
        &["tests/a.rs".into()],
        &[],
        &[],
    );
    assert_eq!(lines.len(), 51);
    assert_eq!(lines.first().unwrap(), "error: Invalid test");
    assert_eq!(lines.last().unwrap(), "and 2 more");
}

#[test]
fn static_output_refuse_overrides_an_allowed_grouped_header() {
    let refused = concat!(
        "error[E0433]: failed to resolve\n",
        "  --> tests/a.rs:1:5\n",
        "help: undeclared crate\n",
    );
    let output = format!(
        "{refused}error[E0433]: missing module\n  --> tests/a.rs:2:5\n\
         error: could not compile `fixture`\n"
    );
    assert_eq!(
        static_output_failures(
            &output,
            Path::new("/repo"),
            &["tests/a.rs".into()],
            &["error[E0433]".into()],
            &["undeclared crate".into()],
        ),
        refused.lines().collect::<Vec<_>>()
    );
}

#[test]
fn format_path_matching_accepts_windows_absolute_and_verbatim_paths() {
    for top in [r"C:\repo\tests\a.rs", r"\\?\C:\repo\tests\a.rs"] {
        for output in [
            r"Diff in C:\repo\tests\a.rs:1:",
            r"Diff in \\?\C:\repo\tests\a.rs:1:",
        ] {
            assert!(format_output_names(output, "tests/a.rs", top), "{output}");
        }
    }
    assert!(format_output_names(
        r"\\?\UNC\server\repo\tests\a.rs",
        "tests/a.rs",
        r"\\server\repo\tests\a.rs"
    ));
    assert!(!format_output_names(
        r"C:\repo\crates\x\tests\a.rs",
        "tests/a.rs",
        r"C:\repo\tests\a.rs"
    ));
}

#[test]
fn passed_format_check_is_not_refused_after_the_deadline() {
    let ran = command::Ran {
        exit: Exit::Code(0),
        tail: String::new(),
        took: Duration::ZERO,
        stderr: None,
        late_output: false,
    };
    assert!(test_file_check_budget(Instant::now(), "rust/format", Some(&ran)).is_ok());
}

#[test]
fn failed_format_check_is_refused_after_the_deadline() {
    let ran = command::Ran {
        exit: Exit::Code(1),
        tail: String::new(),
        took: Duration::ZERO,
        stderr: None,
        late_output: false,
    };
    let error = test_file_check_budget(Instant::now(), "rust/format", Some(&ran)).unwrap_err();
    assert!(
        error
            .message
            .contains("while `rust/format` ran; nothing was frozen.")
    );
    assert!(error.next.contains("retry"));
}

#[test]
fn timed_out_format_check_is_refused_before_the_step_deadline() {
    let ran = command::Ran {
        exit: Exit::TimedOut,
        tail: String::new(),
        took: Duration::ZERO,
        stderr: None,
        late_output: false,
    };
    assert!(
        test_file_check_budget(
            Instant::now() + Duration::from_secs(1),
            "rust/format",
            Some(&ran)
        )
        .is_err()
    );
}

#[test]
fn head_and_tail_keeps_short_output_whole() {
    assert_eq!(super::head_and_tail("one\ntwo"), "one\ntwo");
}

#[test]
fn head_and_tail_cuts_usage_text_to_its_edges_and_says_so() {
    let usage = (1..=200)
        .map(|n| format!("  --option-{n}   Usage text line {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let cut = super::head_and_tail(&usage);
    assert!(cut.starts_with("  --option-1 "), "{cut}");
    assert!(cut.ends_with("Usage text line 200"), "{cut}");
    assert!(cut.contains("188 lines omitted"), "{cut}");
    assert!(cut.contains("usage text"), "{cut}");
    assert!(cut.len() < 1000, "{} bytes", cut.len());
}
