//! The inline test module vectors (contract 11.1).
use adlc_packs::test_data::{TestData, counted_diff};
use adlc_packs::test_modules::{self, Change, Modules};
use adlc_signals::{Diff, FileChange, RepoRules, Status, WideCounts, wide_counts};
use std::collections::BTreeSet;

fn text(lines: &serde_json::Value) -> String {
    let lines: Vec<&str> = lines
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line.as_str().unwrap())
        .collect();
    format!("{}\n", lines.join("\n"))
}

#[test]
fn test_module_vectors() {
    const FILE: &str = "packs/test-modules.jsonl";
    let cases = adlc_conformance::vectors::parse(
        FILE,
        include_str!("../../../../conformance/vectors/packs/test-modules.jsonl"),
    )
    .expect("read test-module vectors");
    let mut failures = Vec::new();
    for case in cases {
        adlc_conformance::schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        let path = case.str("path");
        let source = text(case.get("source"));
        let found = test_modules::find(path, source.as_bytes());
        let ok = match case.str("expect") {
            "no-rule" => found.is_none(),
            "unparsed" => matches!(found, Some(Modules::Unparsed(_))),
            "modules" => match &found {
                Some(Modules::Parsed { spans, .. }) => {
                    let texts: Vec<&str> = spans.iter().map(|s| &source[s.clone()]).collect();
                    let want: Vec<&str> = case
                        .get("modules")
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|m| m.as_str().unwrap())
                        .collect();
                    let digest = found.as_ref().and_then(|m| m.digest(source.as_bytes()));
                    // Without module files, reading them keeps the digest of the file alone.
                    let read = |_: &str| Ok(None);
                    let with_files = test_modules::find_in(path, source.as_bytes(), &read)
                        .and_then(|m| m.digest(source.as_bytes()));
                    texts == want
                        && digest.as_deref() == Some(case.str("digest"))
                        && with_files == digest
                }
                _ => false,
            },
            // What a later check sees for a file frozen as `before`: the frozen digest
            // matches the file now, or it does not.
            "frozen" => {
                let before = text(case.get("before"));
                // The other files of the tree. A path that maps to `null` cannot be read.
                let tree = |key: &str| -> Vec<(String, Option<String>)> {
                    case.value
                        .get(key)
                        .and_then(serde_json::Value::as_object)
                        .into_iter()
                        .flatten()
                        .map(|(path, lines)| {
                            (path.clone(), (!lines.is_null()).then(|| text(lines)))
                        })
                        .collect()
                };
                let digest = |source: &str, files: Vec<(String, Option<String>)>| {
                    let read = move |wanted: &str| match files.iter().find(|(p, _)| p == wanted) {
                        None => Ok(None),
                        Some((_, None)) => Err("unreadable".to_string()),
                        Some((_, Some(text))) => Ok(Some(text.clone().into_bytes())),
                    };
                    test_modules::find_in(path, source.as_bytes(), &read)
                        .and_then(|modules| modules.digest(source.as_bytes()))
                };
                let frozen = digest(&before, tree("beforeFiles"));
                let now = digest(&source, tree("files"));
                let kept = frozen.is_some() && frozen == now;
                kept == (case.str("frozen") == "kept")
            }
            "change" => {
                let before = case.value.get("before").map(text);
                let change = test_modules::change(
                    path,
                    before.as_deref().map(str::as_bytes),
                    Some(source.as_bytes()),
                );
                let modules_changed = case
                    .value
                    .get("modulesChanged")
                    .and_then(serde_json::Value::as_bool)
                    .is_none_or(|want| {
                        want == test_modules::modules_changed(
                            path,
                            before.as_deref().map(str::as_bytes),
                            Some(source.as_bytes()),
                        )
                    });
                let want = match case.str("change") {
                    "tests" => Some(Change::Tests),
                    "code" => Some(Change::Code),
                    "unchanged" => Some(Change::Unchanged),
                    "none" => Some(Change::NoModules),
                    _ => None,
                };
                modules_changed
                    && match (want, change) {
                        (Some(want), Some(change)) => want == change,
                        (None, Some(Change::Unparsed(_))) => true,
                        _ => false,
                    }
            }
            other => panic!("{}: unknown expect {other}", case.at()),
        };
        if !ok {
            failures.push(format!("{}: found {found:?}", case.at()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn counted_diff_leaves_out_inline_test_module_lines() {
    let old = "pub fn answer() -> u8 {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        assert_eq!(answer(), 1);\n    }\n}\n"
        .to_string();
    let module_only = old.replace("assert_eq!(answer(), 1);", "assert_eq!(answer(), 2);");
    let mixed = old
        .replacen("    1\n", "    2\n", 1)
        .replace("assert_eq!(answer(), 1);", "assert_eq!(answer(), 2);");
    let unparsed = "pub fn answer() -> u8 {\n    2\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        assert_eq!(answer(), 2);\n    }\n"
        .to_string();
    for (name, before, after, expected, status) in [
        (
            "module-only change",
            old.clone(),
            module_only.clone(),
            Some(0),
            Status::Modified,
        ),
        (
            "moved module-only change",
            old.clone(),
            module_only,
            Some(0),
            Status::Renamed {
                from: "src/old.rs".into(),
            },
        ),
        (
            "mixed change",
            old.clone(),
            mixed,
            Some(2),
            Status::Modified,
        ),
        (
            "unparsed new side",
            old.clone(),
            unparsed.clone(),
            None,
            Status::Modified,
        ),
        ("unparsed old side", unparsed, old, None, Status::Modified),
    ] {
        let diff = Diff {
            files: vec![FileChange {
                path: "src/lib.rs".into(),
                status,
                old: Some(before),
                new: Some(after),
                binary: false,
                mode_changed: false,
                symlink_changed: false,
                old_link: false,
                new_link: false,
                generated: false,
                same_bytes: false,
            }],
            ..Diff::default()
        };
        let rules = RepoRules::default();
        let whole = wide_counts(&diff, &rules, &|_| false, Some(&BTreeSet::new()));
        let counted = counted_diff(&diff, &TestData::none());
        let got = wide_counts(&counted, &rules, &|_| false, Some(&BTreeSet::new()));
        let lines = expected.unwrap_or(whole.lines);
        assert_eq!(
            got,
            WideCounts {
                lines,
                files: 1,
                modules: Some(1),
            },
            "{name}"
        );
        if let Some(lines) = expected {
            assert!(whole.lines > lines, "{name}: whole diff {whole:?}");
        }
    }
}

/// Reading module files keeps the digest of each file that declares no module and has no
/// module file. So the digests that runs froze before stay valid.
#[test]
fn a_file_without_module_files_keeps_its_digest() {
    let none = |_: &str| Ok(None);
    for source in [
        "pub fn one() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n",
        "#[macro_use]\nmod helpers;\nmacro_rules! assert {\n    () => {};\n}\n#[cfg(test)]\nmod tests {}\n",
        "mod outer {\n    mod helpers;\n}\n#[cfg(test)]\nmod tests {\n    mod inner;\n}\n",
    ] {
        let bytes = source.as_bytes();
        let alone = test_modules::find("src/lib.rs", bytes).and_then(|m| m.digest(bytes));
        let read = test_modules::find_in("src/lib.rs", bytes, &none).and_then(|m| m.digest(bytes));
        assert!(alone.is_some(), "{source}");
        assert_eq!(alone, read, "{source}");
    }
}

#[test]
fn a_module_cycle_ends_with_a_line() {
    let lib = "#[macro_use]\nmod a;\n#[cfg(test)]\nmod tests {}\n";
    // `a.rs` loads itself through a path attribute.
    let read = |path: &str| {
        Ok((path == "src/a.rs").then(|| b"#[macro_use]\n#[path = \"a.rs\"]\nmod a;\n".to_vec()))
    };
    let Some(Modules::Parsed { module_macros, .. }) =
        test_modules::find_in("src/lib.rs", lib.as_bytes(), &read)
    else {
        panic!("the file parses");
    };
    assert!(
        module_macros
            .iter()
            .any(|line| line == "src/a.rs: the module file is reached more than once"),
        "{module_macros:?}"
    );
}

/// What `build` and the gate count as a changed test when test-first is off (contract §6,
/// "Test-first: off"). Each row: the path, the status, the old and the new text, the bytes are
/// the same, and whether it counts.
#[test]
fn a_changed_test_adds_test_content() {
    let module = "pub fn a() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n";
    type Row<'a> = (
        &'a str,
        Status,
        Option<&'a str>,
        Option<&'a str>,
        bool,
        bool,
    );
    let with_macros = format!("#[macro_use]\nextern crate log;\n{module}");
    let two_tests = module.replace("fn t() {}\n", "fn t() {}\n    #[test]\n    fn u() {}\n");
    let blank_inside = module.replace("mod tests {\n", "mod tests {\n\n");
    let rows: &[Row<'_>] = &[
        (
            "tests/a.rs",
            Status::Added,
            None,
            Some("#[test]\nfn t() {}\n"),
            false,
            true,
        ),
        (
            "tests/a.rs",
            Status::Modified,
            Some("#[test]\nfn t() {}\n"),
            Some("#[test]\nfn t() {}\n#[test]\nfn u() {}\n"),
            false,
            true,
        ),
        (
            "tests/a.rs",
            Status::Modified,
            Some("#[test]\nfn t() {}\n#[test]\nfn u() {}\n"),
            Some("#[test]\nfn t() {}\n"),
            false,
            false,
        ),
        (
            "tests/a.rs",
            Status::Deleted,
            Some("#[test]\nfn t() {}\n"),
            None,
            false,
            false,
        ),
        (
            "src/lib.rs",
            Status::Modified,
            Some("pub fn a() {}\n"),
            Some(module),
            false,
            true,
        ),
        (
            "src/lib.rs",
            Status::Modified,
            Some(module),
            Some("pub fn a() {}\n"),
            false,
            false,
        ),
        (
            "src/lib.rs",
            Status::Modified,
            Some("pub fn a() {}\n"),
            Some("pub fn b() {}\n"),
            false,
            false,
        ),
        // A macro import beside an unchanged module changes no test.
        (
            "src/lib.rs",
            Status::Modified,
            Some(module),
            Some(&with_macros),
            false,
            false,
        ),
        // A blank line or a removed test inside a module adds no test.
        (
            "src/lib.rs",
            Status::Modified,
            Some(&two_tests),
            Some(module),
            false,
            false,
        ),
        (
            "src/lib.rs",
            Status::Modified,
            Some(module),
            Some(&blank_inside),
            false,
            false,
        ),
        (
            "src/lib.rs",
            Status::Modified,
            Some(module),
            Some(&two_tests),
            false,
            true,
        ),
        // A mode change keeps the bytes.
        (
            "tests/a.rs",
            Status::Modified,
            Some("#[test]\nfn t() {}\n"),
            Some("#[test]\nfn t() {}\n"),
            true,
            false,
        ),
    ];
    let packs = adlc_packs::manifest::builtin().expect("built-in packs");
    for (path, status, old, new, same, want) in rows {
        let diff = Diff {
            files: vec![FileChange {
                path: (*path).into(),
                status: status.clone(),
                old: old.map(str::to_string),
                new: new.map(str::to_string),
                binary: false,
                mode_changed: false,
                symlink_changed: false,
                old_link: false,
                new_link: false,
                generated: false,
                same_bytes: *same,
            }],
            ..Diff::default()
        };
        assert_eq!(
            adlc_packs::test_data::changes_a_test(&diff, packs, &TestData::none()),
            *want,
            "{path} {status:?} {old:?} -> {new:?}"
        );
    }
    // A diff without rename detection shows a move as a deleted and an added file. Each row:
    // the old path and text, the new path and text, and whether it counts.
    let file = |path: &str, status: Status, old: Option<&str>, new: Option<&str>| FileChange {
        path: path.into(),
        status,
        old: old.map(str::to_string),
        new: new.map(str::to_string),
        binary: false,
        mode_changed: false,
        symlink_changed: false,
        old_link: false,
        new_link: false,
        generated: false,
        same_bytes: false,
    };
    let test = "#[test]\nfn t() {}\n";
    let grown = "#[test]\nfn t() {}\n#[test]\nfn u() {}\n";
    for (from, old, to, new, want) in [
        ("tests/a.rs", test, "tests/b.rs", test, false),
        ("src/a.rs", module, "src/b.rs", module, false),
        ("tests/a.rs", test, "tests/b.rs", grown, true),
    ] {
        let diff = Diff {
            files: vec![
                file(from, Status::Deleted, Some(old), None),
                file(to, Status::Added, None, Some(new)),
            ],
            ..Diff::default()
        };
        assert_eq!(
            adlc_packs::test_data::changes_a_test(&diff, packs, &TestData::none()),
            want,
            "{from} -> {to}"
        );
    }
    // A symbolic link whose target text looks like a test module is no changed test.
    let mut link = file("src/fake.rs", Status::Added, None, Some(module));
    link.new_link = true;
    link.symlink_changed = true;
    let diff = Diff {
        files: vec![link],
        ..Diff::default()
    };
    assert!(!adlc_packs::test_data::changes_a_test(
        &diff,
        packs,
        &TestData::none()
    ));
}
