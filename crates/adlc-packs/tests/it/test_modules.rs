//! The inline test module vectors (contract 11.1).
use adlc_packs::test_modules::{self, Change, Modules};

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
                let want = match case.str("change") {
                    "tests" => Some(Change::Tests),
                    "code" => Some(Change::Code),
                    "unchanged" => Some(Change::Unchanged),
                    "none" => Some(Change::NoModules),
                    _ => None,
                };
                match (want, change) {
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
