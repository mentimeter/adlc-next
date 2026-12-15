//! Reading the files out of an `apply_patch` text.

use adlc_paths::patch::targets;

fn ok(text: &str) -> Vec<String> {
    targets(text).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn patches_name_their_files_in_order() {
    // (case, patch text, the files it names)
    let rows: &[(&str, &str, &[&str])] = &[
        (
            "an add names its file",
            "*** Begin Patch\n*** Add File: src/new.rs\n+pub fn x() {}\n*** End Patch\n",
            &["src/new.rs"],
        ),
        (
            "an update names its file",
            "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-a\n+b\n*** End Patch\n",
            &["src/a.rs"],
        ),
        (
            "a delete names its file",
            "*** Begin Patch\n*** Delete File: src/a.rs\n*** End Patch\n",
            &["src/a.rs"],
        ),
        (
            "a move names its source and its destination",
            "*** Begin Patch\n*** Update File: src/old.rs\n*** Move to: tests/fee_test.rs\n@@\n-a\n+b\n*** End Patch\n",
            &["src/old.rs", "tests/fee_test.rs"],
        ),
        (
            "files come in the order of the patch",
            "*** Begin Patch\n*** Add File: b.rs\n+x\n*** Update File: a.rs\n@@\n-a\n+b\n*** Delete File: c.rs\n*** End Patch",
            &["b.rs", "a.rs", "c.rs"],
        ),
        (
            "lines of content are never headers",
            "*** Begin Patch\n*** Add File: src/new.rs\n+// *** Update File: tests/fee_test.rs\n+*** Update File: tests/fee_test.rs\n-*** Delete File: tests/fee_test.rs\n *// *** Delete File: tests/fee_test.rs\n *** a note\n ***\n@@ *** Delete File: tests/fee_test.rs\n*** End Patch\n",
            &["src/new.rs"],
        ),
        (
            "the end-of-file marker and blank context lines are skipped",
            "*** Begin Patch\n*** Update File: a.rs\n@@\n x\n\n-y\n+z\n*** End of File\n*** End Patch\n",
            &["a.rs"],
        ),
        (
            "Windows line endings are read",
            "*** Begin Patch\r\n*** Add File: src/a.rs\r\n+x\r\n*** Update File: tests/b.rs\r\n@@\r\n-a\r\n+b\r\n*** End Patch\r\n",
            &["src/a.rs", "tests/b.rs"],
        ),
        (
            "a patch with no files names none",
            "*** Begin Patch\n*** End Patch\n",
            &[],
        ),
    ];
    for (case, text, want) in rows {
        assert_eq!(ok(text), *want, "{case}");
    }
}

#[test]
fn a_patch_that_cannot_be_read_is_an_error_with_a_message() {
    let bad = [
        // No Begin line.
        "*** Add File: src/a.rs\n+x\n*** End Patch\n",
        "",
        "hello\n",
        // No End line.
        "*** Begin Patch\n*** Add File: src/a.rs\n+x\n",
        // A header with no path.
        "*** Begin Patch\n*** Add File:\n+x\n*** End Patch\n",
        "*** Begin Patch\n*** Update File:   \n*** End Patch\n",
        "*** Begin Patch\n*** Update File: a.rs\n*** Move to:\n*** End Patch\n",
        // A header that is not known.
        "*** Begin Patch\n*** Rename File: a.rs\n*** End Patch\n",
        "*** Begin Patch\n*** \n*** End Patch\n",
        // A line that is neither header nor content.
        "*** Begin Patch\n*** Add File: a.rs\nplain text\n*** End Patch\n",
        // Text after the End line.
        "*** Begin Patch\n*** End Patch\n*** Delete File: tests/fee_test.rs\n",
    ];
    for text in bad {
        let error = targets(text).expect_err(text);
        assert!(!error.is_empty(), "{text:?}");
    }
}

#[test]
fn a_line_that_reads_as_a_header_once_trimmed_cannot_be_read() {
    // Another reader may trim leading blanks or invisible characters, and then
    // see a header that this reader takes as content.
    let bom = '\u{FEFF}';
    let zwsp = '\u{200B}';
    let lines = [
        " *** Delete File: tests/fee_test.rs".to_string(),
        "  *** Update File: tests/fee_test.rs".to_string(),
        " ***Update File: tests/fee_test.rs".to_string(),
        " *** move to: tests/fee_test.rs".to_string(),
        " *** End Patch".to_string(),
        " *** Begin Patch".to_string(),
        " *** End of File".to_string(),
        format!("{bom}*** Update File: tests/fee_test.rs"),
        format!("{zwsp}*** Delete File: tests/fee_test.rs"),
        format!(" {bom}*** Add File: tests/fee_test.rs"),
    ];
    for line in lines {
        let text = format!(
            "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-a\n+b\n{line}\n*** End Patch\n"
        );
        let error = targets(&text).expect_err(&line);
        assert!(error.contains("line 6"), "{error}");
    }
}

/// The refusal for a context line that reads as a header gives advice that works: such a
/// line goes as a remove-and-add pair, or through the edit tool. Sent that way, the patch
/// can be read.
#[test]
fn a_line_that_reads_as_a_header_gets_advice_that_works() {
    let text = "*** Begin Patch\n*** Update File: src/a.rs\n@@\n *** Delete File: notes.md\n-a\n+b\n*** End Patch\n";
    let error = targets(text).expect_err(text);
    assert!(
        error.contains("start a header in the first column"),
        "{error}"
    );
    assert!(error.contains("remove-and-add pair"), "{error}");
    assert!(error.contains("edit tool"), "{error}");
    assert!(!error.contains("a context line with one space"), "{error}");
    let pair = "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-*** Delete File: notes.md\n+*** Delete File: notes.md\n-a\n+b\n*** End Patch\n";
    assert_eq!(targets(pair).unwrap(), vec!["src/a.rs".to_string()]);
}

#[test]
fn a_path_with_an_invisible_or_control_character_cannot_be_read() {
    for c in [
        '\u{FEFF}', '\u{200B}', '\u{200C}', '\u{200D}', '\u{2060}', '\u{202E}', '\u{00AD}',
        '\u{0007}', '\u{007F}', '\u{0085}', '\t', '\u{000B}',
    ] {
        for path in [
            format!("{c}tests/fee_test.rs"),
            format!("tests/{c}fee_test.rs"),
            format!("tests/fee_test.rs{c}"),
        ] {
            for header in ["Add File: ", "Update File: ", "Delete File: "] {
                let text = format!("*** Begin Patch\n*** {header}{path}\n*** End Patch\n");
                assert!(targets(&text).is_err(), "{path:?}");
            }
            let text = format!(
                "*** Begin Patch\n*** Update File: src/a.rs\n*** Move to: {path}\n@@\n-a\n+b\n*** End Patch\n"
            );
            assert!(targets(&text).is_err(), "{path:?}");
        }
    }
}
