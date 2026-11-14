use super::*;

#[test]
fn format_path_matching_requires_a_complete_changed_path() {
    for output in [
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
    };
    assert!(format_budget(Instant::now(), "rust/format", Some(&ran)).is_ok());
}

#[test]
fn failed_format_check_is_refused_after_the_deadline() {
    let ran = command::Ran {
        exit: Exit::Code(1),
        tail: String::new(),
        took: Duration::ZERO,
    };
    let error = format_budget(Instant::now(), "rust/format", Some(&ran)).unwrap_err();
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
    };
    assert!(
        format_budget(
            Instant::now() + Duration::from_secs(1),
            "rust/format",
            Some(&ran)
        )
        .is_err()
    );
}
