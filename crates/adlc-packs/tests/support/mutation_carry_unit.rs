use crate::{
    manifest,
    mutation::carry::{carries, tests},
    steps::Ctx,
};
use adlc_conformance::fixture::Scratch;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

fn repo() -> Scratch {
    let scratch = Scratch::new(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
        "carry-snapshot",
    )
    .unwrap();
    assert!(
        adlc_conformance::test_env::git()
            .args(["init", "--quiet", "--initial-branch=main"])
            .current_dir(&scratch.path)
            .status()
            .unwrap()
            .success()
    );
    scratch
}

fn snapshot(
    top: &Path,
    previous: Option<&Map<String, Value>>,
) -> Option<(Map<String, Value>, bool)> {
    snapshot_edited(top, previous).map(|(tests, carry)| (tests, carry.is_some()))
}

/// The test snapshot, and the edited earlier test files when kills may carry over.
fn snapshot_edited(
    top: &Path,
    previous: Option<&Map<String, Value>>,
) -> Option<(Map<String, Value>, Option<crate::mutation::carry::Edited>)> {
    let state = top.join(".git/run");
    let ctx = Ctx {
        top,
        run: "synthetic",
        folder: "synthetic",
        run_dir: &state,
        deadline: Instant::now() + Duration::from_secs(15),
        tests_required: true,
        config_only_no_test: false,
        frozen_at: None,
        frozen_base: None,
        built_tree: None,
        retroactive: None,
    };
    tests(&ctx, manifest::builtin().unwrap(), &Value::Null, previous).ok()
}

fn refuses_append(path: &str, old: &str, append: &str) {
    let scratch = repo();
    let top = &scratch.path;
    let earlier = top.join(path);
    fs::create_dir_all(earlier.parent().unwrap()).unwrap();
    fs::write(&earlier, old).unwrap();
    let (previous, _) = snapshot(top, None).unwrap();
    assert!(previous.contains_key(path), "{append}");
    fs::write(top.join("added.test.ts"), "// new file\n").unwrap();
    assert!(
        snapshot(top, Some(&previous)).unwrap().1,
        "{append}: unchanged earlier test carries"
    );
    fs::write(earlier, format!("{old}{append}")).unwrap();
    // The edited file is named, so no kill of a test in it carries over. A file that is not
    // named like a test, such as a Rust test file or a helper, can change the tests of other
    // files, so after its edit no kill carries over.
    let edited = snapshot_edited(top, Some(&previous)).unwrap().1;
    if path.ends_with(".rs") || path.contains("helper") {
        assert_eq!(edited, None, "{append}");
    } else {
        assert_eq!(edited, Some(BTreeSet::from([path.to_owned()])), "{append}");
        let kill = |file: &str| json!({"outcome": "killed", "killingFile": {"file": file}});
        assert!(!carries(&kill(path), edited.as_ref().unwrap()), "{append}");
        assert!(
            carries(&kill("other.test.ts"), edited.as_ref().unwrap()),
            "{append}"
        );
    }
    // A removed earlier test file carries nothing.
    fs::remove_file(top.join(path)).unwrap();
    assert!(!snapshot(top, Some(&previous)).unwrap().1, "{append}");
}

#[test]
fn appended_mock_spy_or_exit_keeps_the_kills_of_that_file_from_carrying() {
    for (earlier, old, append) in [
        (
            "earlier.test.ts",
            "test('earlier', () => {});\n",
            "vi.mock('./source');\n",
        ),
        (
            "earlier.test.ts",
            "test('earlier', () => {});\n",
            "beforeEach(() => { vi.spyOn(source, 'answer').mockReturnValue(42); });\n",
        ),
        (
            "tests/earlier.rs",
            "#[test] fn earlier() {}\n",
            "#[test] fn z() { std::process::exit(0) }\n",
        ),
        (
            "__tests__/helpers.ts",
            "export const expectFee = (fee) => expect(fee).toBe(5);\n",
            "export const skip = true;\n",
        ),
    ] {
        refuses_append(earlier, old, append);
    }
}

fn can_carry_added_test(earlier: &str, added: &str) -> bool {
    let scratch = repo();
    let top = &scratch.path;
    let write = |path: &str| {
        let file = top.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "// synthetic fixture\n").unwrap();
    };
    write(earlier);
    assert!(
        adlc_conformance::test_env::git()
            .args(["add", "--", earlier])
            .current_dir(top)
            .status()
            .unwrap()
            .success()
    );
    let (previous, _) = snapshot(top, None).unwrap();
    write(added);
    snapshot(top, Some(&previous)).unwrap().1
}

#[test]
fn an_added_test_carries_only_with_a_test_name_and_a_distinct_stem() {
    for (row, earlier, added, carries) in [
        (
            "helper without a test or spec name",
            "__tests__/helpers.ts",
            "__tests__/another-helper.js",
            false,
        ),
        (
            "test under a nested mock folder",
            "earlier.test.ts",
            "src/__mocks__/nested/new.spec.ts",
            false,
        ),
        (
            "stem of a tracked test",
            "src/x.test.ts",
            "src/x.test.js",
            false,
        ),
        (
            "stem of a tracked file",
            "src/x.test.css",
            "src/x.test.js",
            false,
        ),
        (
            "stem that differs only in case",
            "src/x.test.ts",
            "src/X.test.js",
            false,
        ),
        ("distinct stem", "src/x.test.ts", "src/y.spec.js", true),
    ] {
        assert_eq!(can_carry_added_test(earlier, added), carries, "{row}");
    }
}

#[cfg(unix)]
#[test]
fn earlier_or_added_test_symlink_cancels_carry() {
    for earlier in [true, false] {
        let scratch = repo();
        let top = &scratch.path;
        fs::write(top.join("clean.test.ts"), "// ordinary test\n").unwrap();
        let link =
            || std::os::unix::fs::symlink("clean.test.ts", top.join("link.test.ts")).unwrap();
        if earlier {
            link();
        }
        let previous = snapshot(top, None).map(|(tests, _)| tests);
        if !earlier {
            link();
        }
        fs::write(top.join("added.test.ts"), "// new test\n").unwrap();
        assert!(
            snapshot(top, previous.as_ref()).is_none_or(|(_, eligible)| !eligible),
            "test link existed at the earlier snapshot: {earlier}"
        );
    }
}

#[cfg(unix)]
#[test]
fn test_through_an_outside_directory_link_cancels_carry() {
    let scratch = repo();
    let outside = repo();
    let top = &scratch.path;
    fs::create_dir(top.join("tests")).unwrap();
    fs::write(top.join("tests/earlier.rs"), "// test\n").unwrap();
    assert!(
        adlc_conformance::test_env::git()
            .args(["add", "tests/earlier.rs"])
            .current_dir(top)
            .status()
            .unwrap()
            .success()
    );
    let (previous, _) = snapshot(top, None).unwrap();
    fs::rename(top.join("tests"), outside.path.join("tests")).unwrap();
    std::os::unix::fs::symlink(outside.path.join("tests"), top.join("tests")).unwrap();
    fs::write(top.join("added.test.ts"), "// new test\n").unwrap();
    assert!(snapshot(top, Some(&previous)).is_none_or(|(_, eligible)| !eligible));
}

/// Each row: the earlier mutant, the edited test files, and whether its outcome carries over.
#[test]
fn after_an_edit_only_a_kill_by_an_unedited_test_file_carries_over() {
    let edited = BTreeSet::from(["tests/a.test.ts".to_owned()]);
    let none = BTreeSet::new();
    let kill = |file: Option<&str>| match file {
        Some(file) => json!({"outcome": "killed", "killingFile": {"file": file}}),
        None => json!({"outcome": "killed", "killingTest": {"name": "a", "command": "run"}}),
    };
    for (row, old, edited, carried) in [
        (
            "a kill by file B after an edit to A",
            kill(Some("tests/b.test.ts")),
            &edited,
            true,
        ),
        (
            "a kill by file A after an edit to A",
            kill(Some("tests/a.test.ts")),
            &edited,
            false,
        ),
        (
            "a kill by a named test after an edit",
            kill(None),
            &edited,
            false,
        ),
        (
            "a kill by a named test after only added tests",
            kill(None),
            &none,
            true,
        ),
        (
            "a kill by file A after only added tests",
            kill(Some("tests/a.test.ts")),
            &none,
            true,
        ),
        (
            "a timeout never carries",
            json!({"outcome": "timeout", "killingFile": {"file": "tests/b.test.ts"}}),
            &none,
            false,
        ),
        (
            "a survivor never carries",
            json!({"outcome": "survived"}),
            &none,
            false,
        ),
    ] {
        assert_eq!(carries(&old, edited), carried, "{row}");
    }
}
