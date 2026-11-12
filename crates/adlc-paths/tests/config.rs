//! `.adlc/config.json`: the harness-owned patterns.

use adlc_paths::config::{HARNESS_OWNED_KEY, harness_owned, load_harness_owned};
use std::fs;
use std::path::PathBuf;

const FILE: &str = ".adlc/config.json";

/// A fresh folder for one test, under the build's temporary folder.
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("adlc-paths-config")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_config(root: &std::path::Path, text: &str) {
    fs::create_dir_all(root.join(".adlc")).unwrap();
    fs::write(root.join(".adlc").join("config.json"), text).unwrap();
}

#[test]
fn the_key_is_harness_owned() {
    assert_eq!(HARNESS_OWNED_KEY, "harnessOwned");
}

#[test]
fn a_missing_file_or_key_is_an_empty_list() {
    assert_eq!(harness_owned(None).unwrap(), Vec::<String>::new());
    assert_eq!(harness_owned(Some("{}")).unwrap(), Vec::<String>::new());
    assert_eq!(
        harness_owned(Some(r#"{"other": 1}"#)).unwrap(),
        Vec::<String>::new()
    );
    assert_eq!(
        harness_owned(Some(r#"{"harnessOwned": []}"#)).unwrap(),
        Vec::<String>::new()
    );
}

#[test]
fn a_good_list_is_returned_in_order() {
    let text = r#"{"other": true, "harnessOwned": [".harness/scratch/**", "tmp/*.json"]}"#;
    assert_eq!(
        harness_owned(Some(text)).unwrap(),
        [".harness/scratch/**", "tmp/*.json"]
    );
}

#[test]
fn every_bad_value_names_the_file_and_the_fix() {
    let bad = [
        ("not json", "not json {"),
        ("empty text", ""),
        ("array at the top", "[]"),
        ("string value", r#"{"harnessOwned": ".harness/**"}"#),
        ("null value", r#"{"harnessOwned": null}"#),
        ("object value", r#"{"harnessOwned": {}}"#),
        ("number in list", r#"{"harnessOwned": [1]}"#),
        ("empty pattern", r#"{"harnessOwned": [""]}"#),
        ("absolute pattern", r#"{"harnessOwned": ["/tmp/**"]}"#),
        ("dot slash pattern", r#"{"harnessOwned": ["./a/**"]}"#),
        ("dot dot segment", r#"{"harnessOwned": ["a/../b/**"]}"#),
        ("leading dot dot", r#"{"harnessOwned": ["../a"]}"#),
        ("only dot dot", r#"{"harnessOwned": [".."]}"#),
        ("one bad among good", r#"{"harnessOwned": ["a/**", ""]}"#),
    ];
    for (what, text) in bad {
        let error = harness_owned(Some(text)).expect_err(what);
        assert!(error.message.contains(FILE), "{what}: {error}");
        assert!(error.to_string().contains(FILE), "{what}: {error}");
    }
}

#[test]
fn a_dotted_name_is_not_a_dot_dot_segment() {
    assert_eq!(
        harness_owned(Some(
            r#"{"harnessOwned": ["a..b/**", "..hidden", ".hidden/**"]}"#
        ))
        .unwrap(),
        ["a..b/**", "..hidden", ".hidden/**"]
    );
}

#[test]
fn load_reads_the_file_under_the_root() {
    let root = scratch("load-good");
    write_config(&root, r#"{"harnessOwned": [".harness/**"]}"#);
    assert_eq!(load_harness_owned(&root).unwrap(), [".harness/**"]);
}

#[test]
fn load_of_a_missing_file_is_an_empty_list() {
    let root = scratch("load-missing");
    assert_eq!(load_harness_owned(&root).unwrap(), Vec::<String>::new());
    fs::create_dir_all(root.join(".adlc")).unwrap();
    assert_eq!(load_harness_owned(&root).unwrap(), Vec::<String>::new());
}

#[test]
fn load_of_a_bad_file_names_the_file() {
    let root = scratch("load-bad");
    write_config(&root, "{ nope");
    let error = load_harness_owned(&root).unwrap_err();
    assert!(error.message.contains(FILE), "{error}");

    let root = scratch("load-bad-value");
    write_config(&root, r#"{"harnessOwned": [""]}"#);
    let error = load_harness_owned(&root).unwrap_err();
    assert!(error.message.contains(FILE), "{error}");
}

#[test]
fn load_of_an_unreadable_file_names_the_file() {
    // A folder where the file should be cannot be read as text.
    let root = scratch("load-unreadable");
    fs::create_dir_all(root.join(".adlc").join("config.json")).unwrap();
    let error = load_harness_owned(&root).unwrap_err();
    assert!(error.message.contains(FILE), "{error}");
}
