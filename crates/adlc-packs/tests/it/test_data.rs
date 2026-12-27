//! The test data vectors (contract §6, "Test data files").

use adlc_packs::test_data::{TestData, counted_diff};
use adlc_signals::{Diff, FileChange, RepoRules, Status, WideCounts, wide_counts};
use std::collections::BTreeSet;

const FILE: &str = "test-first/test-data.jsonl";

#[test]
fn test_data_vectors_pass() {
    let cases = adlc_conformance::vectors::parse(
        FILE,
        include_str!("../../../../conformance/vectors/test-first/test-data.jsonl"),
    )
    .expect("read test data vectors");
    let mut failures = Vec::new();
    for case in cases {
        adlc_conformance::schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        let config = case.get("config").to_string();
        let parsed = TestData::from_config(Some(&config));
        let checked = adlc_packs::config::check_test_settings(&config);
        let valid = case.str("expect") == "valid";
        if parsed.is_ok() != valid || checked.is_ok() != valid {
            failures.push(format!(
                "{}: parse = {:?}, settings = {:?}",
                case.at(),
                parsed.as_ref().err().map(|e| &e.message),
                checked.as_ref().err().map(|e| &e.message)
            ));
            continue;
        }
        let Ok(data) = parsed else {
            continue;
        };
        // A matched path that is not test data: `test-first` refuses it and names build.
        let at_build = case.value.get("atBuild").and_then(|paths| paths.as_array());
        for path in at_build.into_iter().flatten() {
            let path = path.as_str().unwrap();
            let refusal = adlc_packs::steps::refuse_unsafe_test_data(
                adlc_packs::manifest::builtin().unwrap(),
                &data,
                &[path.to_owned()],
                true,
            );
            match refusal {
                Err(error)
                    if data.matches(path)
                        && !data.covers(path)
                        && error.cause == Some("code-changed")
                        && error.message.contains(path)
                        && error.next.ends_with(adlc_packs::steps::WAITS_FOR_BUILD) => {}
                other => failures.push(format!("{}: atBuild `{path}`: {other:?}", case.at())),
            }
        }
        for (field, want) in [("covered", true), ("notCovered", false)] {
            let paths = case.value.get(field).and_then(|paths| paths.as_array());
            for path in paths.into_iter().flatten() {
                let path = path.as_str().unwrap();
                if data.covers(path) != want {
                    failures.push(format!("{}: {field} `{path}`", case.at()));
                }
            }
        }
        // The repository's own test files (contract §6, "Repository test files").
        let packs = data.with_tests(adlc_packs::manifest::builtin().unwrap());
        for (field, want) in [("tests", true), ("notTests", false)] {
            let paths = case.value.get(field).and_then(|paths| paths.as_array());
            for path in paths.into_iter().flatten() {
                let path = path.as_str().unwrap();
                let pack_test = packs.iter().any(|pack| pack.is_test(path));
                if data.is_test(path) != want || pack_test != want {
                    failures.push(format!("{}: {field} `{path}`", case.at()));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn no_config_and_no_key_give_no_test_data() {
    assert!(TestData::from_config(None).unwrap().globs().is_empty());
    assert!(
        TestData::from_config(Some("{}"))
            .unwrap()
            .globs()
            .is_empty()
    );
    assert!(!TestData::none().covers("conformance/vectors/a.jsonl"));
}

#[test]
fn counted_diff_leaves_out_test_data_of_the_base() {
    let data_config = r#"{"test":{"dataFiles":["vectors/**/*.jsonl"]}}"#;
    let production = FileChange {
        path: "src/app.js".into(),
        status: Status::Modified,
        old: Some("old\n".into()),
        new: Some("new\n".into()),
        binary: false,
        mode_changed: false,
        symlink_changed: false,
        old_link: false,
        new_link: false,
        generated: false,
        same_bytes: false,
    };
    let data = FileChange {
        path: "vectors/rows.jsonl".into(),
        status: Status::Added,
        old: None,
        new: Some("row one\nrow two\nrow three\nrow four\n".into()),
        binary: false,
        mode_changed: false,
        symlink_changed: false,
        old_link: false,
        new_link: false,
        generated: false,
        same_bytes: false,
    };
    let diff = Diff {
        files: vec![production, data],
        ..Diff::default()
    };
    let working = TestData::from_config(Some(data_config)).unwrap();
    assert!(working.covers("vectors/rows.jsonl"));
    assert!(!TestData::none().covers("vectors/rows.jsonl"));
    for (name, base, expected) in [
        (
            "base data globs",
            Some(data_config),
            WideCounts {
                lines: 2,
                files: 1,
                modules: Some(1),
            },
        ),
        (
            "working config only",
            Some("{}"),
            WideCounts {
                lines: 4,
                files: 2,
                modules: Some(2),
            },
        ),
        (
            "no test data",
            None,
            WideCounts {
                lines: 4,
                files: 2,
                modules: Some(2),
            },
        ),
    ] {
        let test_data = TestData::from_config(base).unwrap();
        let counted = counted_diff(&diff, &test_data);
        let counts = wide_counts(
            &counted,
            &RepoRules::default(),
            &|_| false,
            Some(&BTreeSet::new()),
        );
        assert_eq!(counts, expected, "{name}");
    }
}

#[test]
fn a_refused_path_names_its_reason() {
    let data = TestData::from_config(Some(
        r#"{"test":{"dataFiles":["fixtures/**/*.input.txt"]},"signals":{"trust-root-change":{"paths":["fixtures/keys/**"]}}}"#,
    ))
    .unwrap();
    let refused = data.refused([
        "fixtures/keys/a.input.txt",
        "fixtures/a.input.txt",
        "other/a.input.txt",
    ]);
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].0, "fixtures/keys/a.input.txt");
    assert!(refused[0].1.contains("trust-root"), "{refused:?}");
}

#[test]
fn this_repository_writes_its_conformance_vectors_as_test_data() {
    let config = include_str!("../../../../.adlc/config.json");
    adlc_packs::config::check_test_settings(config).expect("the repository config is valid");
    let data = TestData::from_config(Some(config)).unwrap();
    assert!(data.covers("conformance/vectors/run-state/stats.jsonl"));
    assert!(!data.covers("conformance/vectors/run-state/stats.rs"));
    assert!(!data.covers("crates/adlc/src/lib.rs"));
}

#[test]
fn the_build_route_is_named_only_at_test_first() {
    let data = TestData::from_config(Some(
        r#"{"test":{"dataFiles":["conformance/**/*.jsonl"]},"humanGates":{"floorPaths":["conformance/schema/**"]}}"#,
    ))
    .unwrap();
    let packs = adlc_packs::manifest::builtin().unwrap();
    let files = ["conformance/schema/rows.jsonl".to_owned()];
    let next = |test_first| {
        adlc_packs::steps::refuse_unsafe_test_data(packs, &data, &files, test_first)
            .unwrap_err()
            .next
    };
    assert!(next(true).contains("changes at build"), "{}", next(true));
    // base-proof checks committed work: nothing waits for a later step there.
    assert!(!next(false).contains("build"), "{}", next(false));
    // Plain test data is not refused.
    adlc_packs::steps::refuse_unsafe_test_data(
        packs,
        &data,
        &["conformance/vectors/rules/new-rule.jsonl".to_owned()],
        true,
    )
    .unwrap();
}
