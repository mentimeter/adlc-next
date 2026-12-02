//! Per-test results at `build`, checked against the conformance vectors.

use adlc_packs::{freeze::FrozenFile, manifest, test_results};
use std::path::{Path, PathBuf};

struct Scratch(adlc_conformance::fixture::Scratch);
impl Scratch {
    fn new(name: &str) -> Self {
        Self(adlc_conformance::fixture::Scratch::temp(&format!(
            "test-results-{name}"
        )))
    }
}

#[test]
fn test_results_vectors_pass() {
    const FILE: &str = "packs/test-results.jsonl";
    let cases = adlc_conformance::vectors::load(FILE).unwrap();
    assert!(!cases.is_empty(), "add vectors to {FILE}");
    let mut failures = Vec::new();
    for case in &cases {
        adlc_conformance::schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let id = case.str("id");
        let scratch = Scratch::new(id);
        let file = scratch.0.to_path_buf().join("test.results");
        let setup = case.value.get("setup").and_then(|v| v.as_str());
        if cfg!(not(unix)) && setup == Some("symlink") {
            continue;
        }
        // The core checks the path before the command runs.
        let prepared = (setup != Some("pre-existing"))
            .then(|| test_results::prepare(&file))
            .transpose();
        if let Some(lines) = case.value.get("results") {
            let lines: Vec<&str> = lines
                .as_array()
                .unwrap()
                .iter()
                .map(|line| line.as_str().unwrap())
                .collect();
            let target = if setup == Some("symlink") {
                scratch.0.to_path_buf().join("target.results")
            } else {
                file.clone()
            };
            std::fs::write(&target, lines.join("\n")).unwrap();
            #[cfg(unix)]
            if setup == Some("symlink") {
                std::os::unix::fs::symlink(&target, &file).unwrap();
            }
        }
        let format = case.str("format");
        let needed: Vec<(String, String)> = case.value["frozen"]
            .as_array()
            .unwrap()
            .iter()
            .map(|path| (path.as_str().unwrap().to_owned(), format.to_owned()))
            .collect();
        let result = match prepared {
            Err(error) => Err(error),
            Ok(_) if setup == Some("pre-existing") => test_results::prepare(&file),
            Ok(_) => test_results::prove(Path::new("/repo"), &needed, &[file]),
        };
        match (case.str("expect"), result) {
            ("pass", Ok(())) => {}
            ("refuse", Err(error)) => {
                let reason = case.str("reason");
                if !error.message.contains(reason) {
                    failures.push(format!(
                        "{}: refused without {reason:?}: {}",
                        case.at(),
                        error.message
                    ));
                }
                if setup.is_none() && !error.next.contains(test_results::RESULTS_ENV) {
                    failures.push(format!(
                        "{}: next names no results file: {}",
                        case.at(),
                        error.next
                    ));
                }
            }
            (expect, result) => {
                failures.push(format!("{}: expected {expect}, got {result:?}", case.at()))
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn typescript(results: &str) -> manifest::Pack {
    let text = std::str::from_utf8(manifest::builtin_file("typescript", "pack.json").unwrap())
        .unwrap()
        .replace(r#""results": null"#, &format!(r#""results": {results}"#));
    manifest::parse("typescript", &text).unwrap()
}

fn frozen(path: &str, sha256: &str) -> FrozenFile {
    FrozenFile {
        path: path.into(),
        sha256: sha256.into(),
        modules: None,
    }
}

#[test]
fn only_frozen_tests_of_a_pack_with_a_format_need_results() {
    let files = [
        frozen("tests/a.test.ts", "00"),
        frozen("tests/gone.test.ts", "deleted"),
        frozen(".adlc/config.json", "00"),
        frozen("src/a.ts", "00"),
    ];
    let needed = test_results::needed(&[typescript(r#""junit""#)], &Default::default(), &files);
    assert_eq!(needed, [("tests/a.test.ts".to_owned(), "junit".to_owned())]);
    assert!(test_results::needed(&[typescript("null")], &Default::default(), &files).is_empty());
}

#[test]
fn shipped_packs_name_no_result_format() {
    // Contract 11.1 says why. A shipped format would need every repository's
    // test command to write that file.
    for pack in manifest::builtin().unwrap() {
        assert_eq!(pack.test.results, None, "{}", pack.id);
    }
}

#[test]
fn results_of_several_commands_count_together() {
    let scratch = Scratch::new("several");
    let first = scratch.0.to_path_buf().join("test.results");
    let second = scratch.0.to_path_buf().join("test-2.results");
    std::fs::write(
        &first,
        r#"<testsuite name="tests/a.test.ts"><testcase name="adds"/></testsuite>"#,
    )
    .unwrap();
    std::fs::write(
        &second,
        r#"<testsuite name="tests/b.test.ts"><testcase name="keeps"/></testsuite>"#,
    )
    .unwrap();
    let needed = [
        ("tests/a.test.ts".to_owned(), "junit".to_owned()),
        ("tests/b.test.ts".to_owned(), "junit".to_owned()),
    ];
    let top = Path::new("/repo");
    test_results::prove(top, &needed, &[first.clone(), second]).unwrap();
    let error = test_results::prove(top, &needed, &[first]).unwrap_err();
    assert!(
        error.message.contains("`tests/b.test.ts`: no test case"),
        "{}",
        error.message
    );
}

#[test]
fn no_needed_test_reads_no_results() {
    let missing = PathBuf::from("/nonexistent/test.results");
    test_results::prove(Path::new("/repo"), &[], &[missing]).unwrap();
}

#[test]
fn a_repository_turns_on_results_for_a_shipped_pack() {
    let packs = manifest::builtin().unwrap();
    let files = [
        frozen("tests/a.test.ts", "00"),
        frozen("tests/passing.rs", "00"),
    ];
    let text = r#"{"test":{"results":{"typescript":"junit"}}}"#;
    let chosen = adlc_packs::config::test_results_from(text, packs).unwrap();
    assert_eq!(
        test_results::needed(packs, &chosen, &files),
        [("tests/a.test.ts".to_owned(), "junit".to_owned())]
    );
    let text = r#"{"test":{"results":{"typescript":"junit","rust":"junit"}}}"#;
    let chosen = adlc_packs::config::test_results_from(text, packs).unwrap();
    assert_eq!(test_results::needed(packs, &chosen, &files).len(), 2);
    assert!(test_results::needed(packs, &Default::default(), &files).is_empty());
}

#[test]
fn the_results_setting_refuses_unknown_packs_and_formats() {
    let packs = manifest::builtin().unwrap();
    for (text, reason) in [
        (
            r#"{"test":{"results":{"cobol":"junit"}}}"#,
            "Unknown pack `cobol`",
        ),
        (
            r#"{"test":{"results":{"rust":"xunit"}}}"#,
            "must be \"junit\", \"tap\" or \"libtest-json\"",
        ),
        (r#"{"test":{"results":{"rust":null}}}"#, "must be \"junit\""),
        (r#"{"test":{"results":"junit"}}"#, "must be an object"),
    ] {
        let error = adlc_packs::config::test_results_from(text, packs).unwrap_err();
        assert!(error.message.contains(reason), "{text}: {}", error.message);
        let error = adlc_packs::config::check_test_settings(text).unwrap_err();
        assert!(error.message.contains(reason), "{text}: {}", error.message);
    }
    for format in ["junit", "tap", "libtest-json"] {
        let text = format!(r#"{{"test":{{"results":{{"rust":"{format}"}}}}}}"#);
        adlc_packs::config::check_test_settings(&text).unwrap();
        let chosen = adlc_packs::config::test_results_from(&text, packs).unwrap();
        assert_eq!(chosen["rust"], format);
    }
}

#[test]
fn two_formats_in_one_build_refuse() {
    let needed = [
        ("tests/a.test.js".to_owned(), "tap".to_owned()),
        ("tests/b.rs".to_owned(), "libtest-json".to_owned()),
    ];
    let error = test_results::prove(Path::new("/repo"), &needed, &[]).unwrap_err();
    assert!(
        error.message.contains("Each results file holds one format"),
        "{}",
        error.message
    );
}

#[test]
fn nextest_results_with_a_file_per_suite_prove_a_rust_test() {
    // `cargo nextest` names the test binary. The repository maps it to the file.
    let scratch = Scratch::new("nextest");
    let file = scratch.0.to_path_buf().join("test.results");
    let packs = manifest::builtin().unwrap();
    let chosen =
        adlc_packs::config::test_results_from(r#"{"test":{"results":{"rust":"junit"}}}"#, packs)
            .unwrap();
    let needed = test_results::needed(packs, &chosen, &[frozen("tests/passing.rs", "00")]);
    assert_eq!(
        needed,
        [("tests/passing.rs".to_owned(), "junit".to_owned())]
    );
    let suite = |case: &str| {
        format!(
            r#"<testsuites><testsuite name="shipping::passing" file="tests/passing.rs">{case}</testsuite></testsuites>"#
        )
    };
    let top = Path::new("/repo");
    std::fs::write(&file, suite(r#"<testcase name="adds"/>"#)).unwrap();
    test_results::prove(top, &needed, std::slice::from_ref(&file)).unwrap();
    std::fs::write(
        &file,
        suite(r#"<testcase name="adds"><skipped/></testcase>"#),
    )
    .unwrap();
    let error = test_results::prove(top, &needed, std::slice::from_ref(&file)).unwrap_err();
    assert!(
        error.message.contains("was skipped or filtered out"),
        "{}",
        error.message
    );
}
