//! Per-test results at `build`, checked against the conformance vectors.

use adlc_packs::{manifest, test_record::FrozenFile, test_results};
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

fn frozen_test(path: &str, runs: &[usize], skip_marker: bool) -> test_results::FrozenTest {
    test_results::FrozenTest {
        path: path.to_owned(),
        runs: runs.to_vec(),
        skip_marker,
        skips_each_test: Err("the test gives no frozen text".into()),
    }
}

/// The skip and focus markers of the pack whose runner forms write `format`, and of its forms:
/// the TypeScript pack for `jest-json`, the Python pack for `junit-file`.
fn markers_of(format: &str) -> Vec<String> {
    let id = match format {
        "junit-file" => "python",
        "go-json" => "go",
        _ => "typescript",
    };
    let pack = manifest::builtin()
        .unwrap()
        .iter()
        .find(|pack| pack.id == id)
        .unwrap();
    let mut markers = pack.test_focus_skip_markers.clone();
    // Each runner form of the TypeScript pack names `.todo` in `skipMarkers`.
    if id == "typescript" {
        markers.push(".todo".into());
    }
    markers
}

#[test]
fn runner_results_vectors_pass() {
    const FILE: &str = "packs/runner-results.jsonl";
    const ARGS: &str = "--reporter=json --outputFile={results}";
    let cases = adlc_conformance::vectors::load(FILE).unwrap();
    assert!(!cases.is_empty(), "add vectors to {FILE}");
    let mut failures = Vec::new();
    for case in &cases {
        adlc_conformance::schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let id = case.str("id");
        let markers = markers_of(case.str("format"));
        let scratch = Scratch::new(id);
        let file = scratch.0.to_path_buf().join("test.results");
        let setup = case.value.get("setup").and_then(|v| v.as_str());
        if cfg!(not(unix)) && setup == Some("symlink") {
            continue;
        }
        // The core checks the path and marks the start before the command runs.
        test_results::prepare(&file).unwrap();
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
            if setup == Some("older") {
                let earlier =
                    std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(946_684_800);
                std::fs::File::options()
                    .write(true)
                    .open(&target)
                    .unwrap()
                    .set_modified(earlier)
                    .unwrap();
            }
            #[cfg(unix)]
            if setup == Some("symlink") {
                std::os::unix::fs::symlink(&target, &file).unwrap();
            }
        }
        // One test command covers every frozen file of the vector.
        // The frozen files of the vector that hold a skip or focus marker themselves.
        let marked: Vec<&str> = case
            .value
            .get("marked")
            .and_then(|paths| paths.as_array())
            .into_iter()
            .flatten()
            .map(|path| path.as_str().unwrap())
            .collect();
        // The frozen text of a file decides whether it skips each of its tests.
        let texts = case.value.get("texts").and_then(|texts| texts.as_object());
        let frozen: Vec<test_results::FrozenTest> = case.value["frozen"]
            .as_array()
            .unwrap()
            .iter()
            .map(|path| path.as_str().unwrap())
            .map(|path| {
                let mut file = frozen_test(path, &[0], marked.contains(&path));
                if let Some(text) = texts.and_then(|texts| texts.get(path)) {
                    let text = text.as_str().unwrap();
                    assert_eq!(
                        adlc_paths::focus_markers::find(text, &markers).is_some(),
                        file.skip_marker,
                        "{}: `marked` must list exactly the texts with a marker",
                        case.at()
                    );
                    file.skips_each_test = adlc_packs::whole_skip::skips_each_test(text);
                }
                file
            })
            .collect();
        assert!(
            marked
                .iter()
                .all(|path| frozen.iter().any(|file| file.path == *path)),
            "{}: `marked` names a file that is not in `frozen`",
            case.at()
        );
        let runs = [test_results::RunnerResults {
            command: "vitest run",
            file: &file,
            format: case.str("format"),
            args: ARGS,
            dir: case
                .value
                .get("dir")
                .and_then(|dir| dir.as_str())
                .unwrap_or(""),
        }];
        // The repository of a vector with `files`, or a folder that does not exist.
        let top = match case.value.get("files").and_then(|files| files.as_object()) {
            Some(files) => {
                let top = scratch.0.to_path_buf().join("repo");
                for (path, text) in files {
                    let path = top.join(path);
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(path, text.as_str().unwrap()).unwrap();
                }
                top
            }
            None => PathBuf::from("/repo"),
        };
        let result = test_results::prove_runner(&top, &frozen, &runs);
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
                if !error.next.contains(ARGS) || !error.next.contains("runner config") {
                    failures.push(format!(
                        "{}: next names no reporter arguments or runner config: {}",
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

#[test]
fn runner_results_of_several_commands_prove_the_files_that_each_covers() {
    let scratch = Scratch::new("runner-several");
    let first = scratch.0.to_path_buf().join("test.results");
    let second = scratch.0.to_path_buf().join("test-2.results");
    let entry = |path: &str| {
        format!(
            r#"{{"testResults":[{{"name":"/repo/{path}","status":"passed","assertionResults":[{{"title":"adds","status":"passed"}}]}}]}}"#
        )
    };
    for (file, path) in [(&first, "web/a.test.ts"), (&second, "api/b.test.ts")] {
        test_results::prepare(file).unwrap();
        std::fs::write(file, entry(path)).unwrap();
    }
    let run = |command: &'static str, file| test_results::RunnerResults {
        command,
        file,
        format: "jest-json",
        args: "--json --outputFile={results}",
        dir: "",
    };
    let runs = [run("npx jest web", &first), run("npx jest api", &second)];
    let top = Path::new("/repo");
    let frozen = [
        frozen_test("web/a.test.ts", &[0], false),
        frozen_test("api/b.test.ts", &[1], false),
    ];
    test_results::prove_runner(top, &frozen, &runs).unwrap();
    // The entry in the results of a command that does not cover the file does not count.
    let frozen = [frozen_test("web/a.test.ts", &[1], false)];
    let error = test_results::prove_runner(top, &frozen, &runs).unwrap_err();
    assert!(
        error
            .message
            .contains("`web/a.test.ts`: the runner results hold no entry for this file"),
        "{}",
        error.message
    );
    // A file that two commands cover needs its entry in the results of one of them.
    let frozen = [frozen_test("api/b.test.ts", &[0, 1], false)];
    test_results::prove_runner(top, &frozen, &runs).unwrap();
    // A command that the core asked needs its results file, also when it covers no file.
    std::fs::remove_file(&first).unwrap();
    let error = test_results::prove_runner(top, &frozen, &runs).unwrap_err();
    assert!(
        error
            .message
            .contains("`npx jest web`: the command passed, but the runner wrote no results file"),
        "{}",
        error.message
    );
    // With no command to ask, there is nothing to read.
    test_results::prove_runner(top, &[], &[]).unwrap();
}

#[test]
fn a_results_file_without_a_start_mark_is_refused() {
    // Only `prepare` marks the start of the command. Without it, the core cannot tell that
    // the file is from this run.
    let scratch = Scratch::new("runner-unmarked");
    let file = scratch.0.to_path_buf().join("test.results");
    std::fs::write(&file, r#"{"testResults":[]}"#).unwrap();
    let runs = [test_results::RunnerResults {
        command: "jest",
        file: &file,
        format: "jest-json",
        args: "--json --outputFile={results}",
        dir: "",
    }];
    let error = test_results::prove_runner(Path::new("/repo"), &[], &runs).unwrap_err();
    assert!(
        error
            .message
            .contains("the core cannot read the time of the results file"),
        "{}",
        error.message
    );
}

#[test]
fn the_shipped_typescript_pack_names_its_runner_forms_in_the_manifest() {
    // The core holds no runner name. The manifest names the commands, the reporter
    // arguments and the format.
    let text =
        std::str::from_utf8(manifest::builtin_file("typescript", "pack.json").unwrap()).unwrap();
    let value: serde_json::Value = serde_json::from_str(text).unwrap();
    let runners = &value["test"]["runners"];
    let forms = runners["forms"].as_array().unwrap();
    let form = |words: serde_json::Value| {
        forms
            .iter()
            .find(|form| form["words"] == words)
            .unwrap_or_else(|| panic!("no form for {words}"))
    };
    let vitest = form(serde_json::json!(["vitest", "run"]));
    assert_eq!(
        vitest["args"],
        serde_json::json!([
            "--reporter=default",
            "--reporter=json",
            "--outputFile={results}"
        ])
    );
    assert_eq!(
        vitest["refuseArgs"],
        serde_json::json!(["--reporter", "--outputFile"])
    );
    let jest = form(serde_json::json!(["jest"]));
    // `.todo` leaves a test out and is no focus or skip marker of `test-first`.
    for form in forms {
        assert_eq!(form["skipMarkers"], serde_json::json!([".todo"]));
    }
    assert!(
        !value["testFocusSkipMarkers"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!(".todo"))
    );
    assert_eq!(
        jest["args"],
        serde_json::json!(["--json", "--outputFile={results}"])
    );
    assert_eq!(
        jest["refuseArgs"],
        serde_json::json!(["--json", "--outputFile"])
    );
    for form in forms {
        assert_eq!(form["results"], "jest-json");
        let files = form["files"].as_array().unwrap();
        assert!(files.contains(&serde_json::json!("**/*.test.ts")), "{form}");
        // A file under `__tests__` without a test name can be a helper.
        assert!(
            !files.contains(&serde_json::json!("**/__tests__/**")),
            "{form}"
        );
    }
    let prefixes = runners["prefixes"].as_array().unwrap();
    assert!(prefixes.contains(&serde_json::json!(["npx"])));
    assert!(prefixes.contains(&serde_json::json!(["yarn", "exec", "--"])));
    // `yarn exec` without `--` reads the options itself.
    assert!(!prefixes.contains(&serde_json::json!(["yarn", "exec"])));
    // The other shipped packs name no runner form.
    let rust = std::str::from_utf8(manifest::builtin_file("rust", "pack.json").unwrap()).unwrap();
    let rust: serde_json::Value = serde_json::from_str(rust).unwrap();
    assert!(rust["test"].get("runners").is_none());
}

#[test]
fn a_manifest_with_a_broken_runner_form_is_refused() {
    let text =
        std::str::from_utf8(manifest::builtin_file("typescript", "pack.json").unwrap()).unwrap();
    let base: serde_json::Value = serde_json::from_str(text).unwrap();
    let with = |edit: &dyn Fn(&mut serde_json::Value)| {
        let mut value = base.clone();
        edit(&mut value["test"]["runners"]);
        manifest::parse("typescript", &value.to_string())
    };
    with(&|_| {}).unwrap();
    for (label, edit, reason) in [
        (
            "no results placeholder",
            (&|r: &mut serde_json::Value| r["forms"][0]["args"] = serde_json::json!(["--json"]))
                as &dyn Fn(&mut serde_json::Value),
            "args must be options that hold {results} exactly once",
        ),
        (
            "two results placeholders",
            &|r| {
                r["forms"][0]["args"] =
                    serde_json::json!(["--a={results}", "--outputFile={results}"])
            },
            "args must be options that hold {results} exactly once",
        ),
        (
            "an operand argument",
            &|r| r["forms"][0]["args"] = serde_json::json!(["--outputFile={results}", "src"]),
            "args must be options",
        ),
        (
            "an option as the program",
            &|r| r["forms"][0]["words"] = serde_json::json!(["--run"]),
            "words must name the program",
        ),
        (
            "an unknown format",
            &|r| r["forms"][0]["results"] = serde_json::json!("junit"),
            "/test/runners/forms/0/results",
        ),
        (
            "no form",
            &|r| r["forms"] = serde_json::json!([]),
            "/test/runners/forms",
        ),
        (
            "an unknown field",
            &|r| r["forms"][0]["shell"] = serde_json::json!(true),
            "/test/runners/forms/0",
        ),
        (
            "a folder as the first prefix word",
            &|r| r["prefixes"][0] = serde_json::json!(["{dir}", "exec"]),
            "may contain {dir} once as a noninitial word",
        ),
        (
            "a line break in a word",
            &|r| r["forms"][0]["refuseArgs"] = serde_json::json!(["--a\n"]),
            "must list literal words",
        ),
        (
            "a narrow option that is no option",
            &|r| r["forms"][0]["narrowOptions"] = serde_json::json!(["tests"]),
            "narrowOptions must list options",
        ),
        (
            "a narrow option that sets a refused option",
            &|r| {
                r["forms"][0]["refuseArgs"] = serde_json::json!(["--reporter"]);
                r["forms"][0]["narrowOptions"] = serde_json::json!(["--reporter=dot"]);
            },
            "narrowOptions must list options",
        ),
    ] {
        let error = with(edit).unwrap_err();
        assert!(error.message.contains(reason), "{label}: {}", error.message);
    }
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
