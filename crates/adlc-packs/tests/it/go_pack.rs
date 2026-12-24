//! The shipped Go pack: what it owns, how it reads test files, its checks and its grammar.
use adlc_packs::manifest::builtin;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn go() -> adlc_packs::manifest::Pack {
    builtin()
        .unwrap()
        .iter()
        .find(|pack| pack.id == "go")
        .expect("built-in Go pack")
        .clone()
}

#[test]
fn the_pack_owns_go_files_and_reads_underscore_test_files_as_tests() {
    let pack = go();
    for (path, owned, test, test_first) in [
        ("main.go", true, false, false),
        ("billing/refund.go", true, false, false),
        ("billing/refund_test.go", true, true, true),
        ("refund_test.go", true, true, true),
        ("billing/testdata/input.go", true, false, false),
        ("billing/refund_test.txt", false, false, false),
        ("go.mod", false, false, false),
        ("billing/refund.rs", false, false, false),
    ] {
        assert_eq!(pack.owns(path), owned, "owns {path}");
        assert_eq!(pack.is_test(path), test, "is_test {path}");
        // A new test file is one that `test-first` may write.
        assert_eq!(
            adlc_packs::steps::may_write_test_first()
                .iter()
                .any(|pattern| adlc_paths::glob::matches(pattern, path)),
            test_first,
            "may write {path}"
        );
    }
}

#[test]
fn skip_markers_match_the_skip_calls_of_go_tests() {
    let pack = go();
    for text in [
        "\tt.Skip(\"later\")",
        "t.Skipf(\"no %s\", name)",
        "t.SkipNow()",
        "b.Skip(\"slow\")",
        "f.SkipNow()",
    ] {
        assert!(pack.has_test_focus_skip_marker(text), "{text}");
    }
    for text in [
        "if got != want {",
        "t.Fatal(\"skipped\")",
        "skip := true",
        "t.Run(\"skip\", func(t *testing.T) {})",
    ] {
        assert!(!pack.has_test_focus_skip_marker(text), "{text}");
    }
}

#[test]
fn the_checks_format_and_vet_the_changed_files_and_the_tools_have_a_version() {
    let pack = go();
    let checks: Vec<(&str, bool, bool)> = pack
        .static_checks
        .iter()
        .map(|check| (check.id.as_str(), check.format, check.test_first.is_some()))
        .collect();
    // A format check runs at `test-first` without an opt-in. `go vet` does not opt in: its
    // output has no `path:row:col: error:` lines for the core to read.
    assert_eq!(checks, [("format", true, false), ("vet", false, false)]);
    let [check] = &pack.version_checks[..] else {
        panic!("{:?}", pack.version_checks);
    };
    assert_eq!(check.program, "go");
    assert_eq!(check.minimum_major, Some(1));
    assert_eq!(check.minimum_minor, Some(21));
    assert_eq!(check.version_args, ["version"]);
    assert!(pack.test.command.is_none() && pack.test.results.is_none());
    assert!(pack.test.imports.is_some());
}

#[test]
fn recorded_grammar_checksum_and_name() {
    use sha2::{Digest, Sha256};
    let dir = root().join("packs/go");
    let recorded = std::fs::read_to_string(dir.join("grammars.sha256")).unwrap();
    assert_eq!(recorded.lines().count(), 1);
    for line in recorded.lines() {
        let words: Vec<_> = line.split_whitespace().collect();
        assert_eq!(words.len(), 2);
        let bytes = std::fs::read(dir.join(words[1])).unwrap();
        assert_eq!(adlc_evidence::lower_hex(&Sha256::digest(&bytes)), words[0]);
        assert_eq!(
            adlc_mutator::wasm::inspect(&bytes).unwrap(),
            words[1].trim_end_matches(".wasm")
        );
    }
}
