use crate::{
    manifest,
    mutation::carry::{carries, identity, tests},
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
        verification: Vec::new(),
        reuse: None,
        later_review: false,
        round_base: None,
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
        fs::write(top.join("other.test.ts"), "// other test\n").unwrap();
        let kill = |file: &str| json!({"outcome": "killed", "killingFile": {"file": file}, "killingFileIdentity": identity(top, file)});
        assert!(
            !carries(top, &kill(path), edited.as_ref().unwrap()),
            "{append}"
        );
        assert!(
            carries(top, &kill("other.test.ts"), edited.as_ref().unwrap()),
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

/// Writes `text` to `path` under `top`, with its folders.
fn put(top: &Path, path: &str, text: &str) {
    let file = top.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

/// Points the symbolic link `link` under `top` at `target`, replacing an earlier link.
#[cfg(unix)]
fn link(top: &Path, target: &str, link: &str) {
    let _ = fs::remove_file(top.join(link));
    std::os::unix::fs::symlink(target, top.join(link)).unwrap();
}

/// Each row: the earlier mutant, what changes after the kill, the edited test files, and
/// whether its outcome carries over. The kill records the identity of its killing file before
/// the change.
#[test]
fn after_an_edit_only_a_kill_by_an_unedited_test_file_carries_over() {
    type Change = fn(&Path);
    type Row<'a> = (
        &'a str,
        Option<&'a str>,
        Value,
        Change,
        &'a BTreeSet<String>,
        bool,
    );
    let edited = BTreeSet::from(["tests/a.test.ts".to_owned()]);
    let none = BTreeSet::new();
    let unchanged: Change = |_| {};
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut rows: Vec<Row> = vec![
        (
            "a kill by file B after an edit to A",
            Some("tests/b.test.ts"),
            json!({}),
            unchanged,
            &edited,
            true,
        ),
        (
            "a kill by file A after an edit to A",
            Some("tests/a.test.ts"),
            json!({}),
            unchanged,
            &edited,
            false,
        ),
        (
            "a kill by a named test after an edit",
            None,
            json!({}),
            unchanged,
            &edited,
            false,
        ),
        (
            "a kill by a named test after only added tests",
            None,
            json!({}),
            unchanged,
            &none,
            true,
        ),
        (
            "a kill by file A after only added tests",
            Some("tests/a.test.ts"),
            json!({}),
            unchanged,
            &none,
            true,
        ),
        (
            "a timeout never carries",
            Some("tests/b.test.ts"),
            json!({"outcome": "timeout"}),
            unchanged,
            &none,
            false,
        ),
        (
            "a survivor never carries",
            None,
            json!({"outcome": "survived"}),
            unchanged,
            &none,
            false,
        ),
        (
            "a kill by a file without a saved identity",
            Some("tests/b.test.ts"),
            json!({"killingFileIdentity": null}),
            unchanged,
            &none,
            false,
        ),
        (
            "a kill by a file that is gone",
            Some("tests/b.test.ts"),
            json!({}),
            |top| fs::remove_file(top.join("tests/b.test.ts")).unwrap(),
            &none,
            false,
        ),
        (
            "a kill by a hard link whose content is unchanged",
            Some("tests/hard.test.ts"),
            json!({}),
            unchanged,
            &none,
            true,
        ),
        (
            "a kill by a hard link whose content changed through its other name",
            Some("tests/hard.test.ts"),
            json!({}),
            |top| put(top, "shared/hard.ts", "test('changed', () => {});\n"),
            &none,
            false,
        ),
    ];
    #[cfg(unix)]
    rows.extend([
        (
            "a kill by a file link whose target is unchanged",
            Some("tests/link.test.ts"),
            json!({}),
            unchanged,
            &none,
            true,
        ),
        (
            "a kill by a file link that now points elsewhere",
            Some("tests/link.test.ts"),
            json!({}),
            (|top| link(top, "../shared/two.ts", "tests/link.test.ts")) as Change,
            &none,
            false,
        ),
        (
            "a kill by a file link to the same content in another file",
            Some("tests/link.test.ts"),
            json!({}),
            |top| link(top, "../shared/copy.ts", "tests/link.test.ts"),
            &none,
            false,
        ),
        (
            "a kill by a file link whose target content changed",
            Some("tests/link.test.ts"),
            json!({}),
            |top| put(top, "shared/one.ts", "test('changed', () => {});\n"),
            &none,
            false,
        ),
        (
            "a kill through a folder link that is unchanged",
            Some("linked/one.test.ts"),
            json!({}),
            unchanged,
            &none,
            true,
        ),
        (
            "a kill through a folder link that now points elsewhere",
            Some("linked/one.test.ts"),
            json!({}),
            |top| link(top, "other", "linked"),
            &none,
            false,
        ),
    ]);
    for (row, file, fields, change, edited, carried) in rows {
        let scratch = repo();
        let top = &scratch.path;
        for path in ["tests/a.test.ts", "tests/b.test.ts", "shared/one.ts"] {
            put(top, path, "test('one', () => {});\n");
        }
        put(top, "shared/two.ts", "test('two', () => {});\n");
        put(top, "shared/copy.ts", "test('one', () => {});\n");
        put(top, "shared/hard.ts", "test('one', () => {});\n");
        fs::hard_link(top.join("shared/hard.ts"), top.join("tests/hard.test.ts")).unwrap();
        put(top, "real/one.test.ts", "test('one', () => {});\n");
        put(top, "other/one.test.ts", "test('one', () => {});\n");
        #[cfg(unix)]
        {
            link(top, "../shared/one.ts", "tests/link.test.ts");
            link(top, "real", "linked");
        }
        let mut old = match file {
            Some(file) => json!({
                "outcome": "killed",
                "killingFile": {"file": file},
                "killingFileIdentity": identity(top, file).unwrap(),
            }),
            None => json!({"outcome": "killed", "killingTest": {"name": "a", "command": "run"}}),
        };
        for (key, value) in fields.as_object().unwrap() {
            old[key] = value.clone();
        }
        change(top);
        assert_eq!(carries(top, &old, edited), carried, "{row}");
    }
}
