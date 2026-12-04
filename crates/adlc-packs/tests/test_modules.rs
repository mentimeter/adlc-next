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
        include_str!("../../../conformance/vectors/packs/test-modules.jsonl"),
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
                    texts == want && digest.as_deref() == Some(case.str("digest"))
                }
                _ => false,
            },
            // What a later check sees for a file frozen as `before`: the frozen digest
            // matches the file now, or it does not.
            "frozen" => {
                let before = text(case.get("before"));
                let digest = |source: &str| {
                    test_modules::find(path, source.as_bytes())
                        .and_then(|modules| modules.digest(source.as_bytes()))
                };
                let kept = digest(&before).is_some() && digest(&before) == digest(&source);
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
