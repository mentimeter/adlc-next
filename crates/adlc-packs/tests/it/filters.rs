use crate::support;

use adlc_packs::changes;
use std::{path::Path, process::Command};

const ORIGINAL: &str = "one\ntwo\nthree\nfour\n";
const EDITED: &str = "one\nedited two\nthree\nedited four\n";
const CLEAN: &str = "echo ran > .git/filter-ran; cat .git/base-content";

fn config(top: &Path, global: bool, key: &str, value: &str) {
    let scope = if global { "--global" } else { "--local" };
    support::git(top, &["config", scope, key, value]);
}

fn scenario(name: &str, global: bool, info: bool, edit: &str, lines_only: bool) {
    // Change the global scope only in a child, never in the test runner's env.
    if global && std::env::var("ADLC_FILTER_SCENARIO").as_deref() != Ok(name) {
        let root = support::scratch("filter-global");
        let file = root.join(".git/global-config");
        std::fs::write(&file, "").unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                format!("filters::{name}").as_str(),
                "--nocapture",
            ])
            .env("ADLC_FILTER_SCENARIO", name)
            .env("GIT_CONFIG_GLOBAL", file)
            .env(adlc_conformance::test_env::GIT_CONFIG_FROM_PARENT, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("running 1 test"),
            "the child ran no test"
        );
        return;
    }
    let top = support::scratch(name);
    std::fs::write(top.join("value.txt"), ORIGINAL).unwrap();
    if !info {
        std::fs::write(top.join(".gitattributes"), "value.txt filter=constant\n").unwrap();
    }
    support::commit(&top);
    let base = support::git(&top, &["rev-parse", "HEAD"]);
    if info {
        std::fs::write(
            top.join(".git/info/attributes"),
            "value.txt filter=constant\n",
        )
        .unwrap();
    }
    std::fs::write(top.join(".git/base-content"), ORIGINAL).unwrap();
    config(&top, global, "filter.constant.clean", CLEAN);
    config(&top, global, "filter.constant.required", "true");
    std::fs::write(top.join("value.txt"), EDITED).unwrap();
    if edit != "unstaged" {
        support::git(&top, &["add", "value.txt"]);
        assert!(top.join(".git/filter-ran").exists());
        assert_eq!(support::git(&top, &["show", ":value.txt"]), ORIGINAL.trim());
        if edit == "committed" {
            support::git(
                &top,
                &[
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "--allow-empty",
                    "-qm",
                    "filtered edit",
                ],
            );
            assert_eq!(
                support::git(&top, &["rev-parse", "HEAD^{tree}"]),
                support::git(&top, &["rev-parse", &format!("{base}^{{tree}}")])
            );
        }
    }
    assert!(support::git(&top, &["diff", &base, "--", "value.txt"]).is_empty());
    std::fs::remove_file(top.join(".git/filter-ran")).unwrap();
    if lines_only {
        let lines = changes::changed_lines(&top, &base, "value.txt");
        assert!(
            !top.join(".git/filter-ran").exists(),
            "changed_lines ran the filter"
        );
        assert_eq!(
            lines.unwrap().unwrap().into_iter().collect::<Vec<_>>(),
            [2, 4]
        );
    } else {
        let files = changes::changed_files(&top, &base);
        assert!(
            !top.join(".git/filter-ran").exists(),
            "changed_files ran the filter"
        );
        assert_eq!(files.unwrap(), ["value.txt"]);
    }
}

macro_rules! filter_test {
    ($name:ident, $global:expr, $info:expr, $edit:expr, $lines:expr) => {
        #[test]
        fn $name() {
            scenario(stringify!($name), $global, $info, $edit, $lines);
        }
    };
}

filter_test!(local_attributes_unstaged, false, false, "unstaged", false);
filter_test!(local_attributes_staged, false, false, "staged", false);
filter_test!(local_attributes_committed, false, false, "committed", false);
filter_test!(local_info_unstaged, false, true, "unstaged", false);
filter_test!(local_info_staged, false, true, "staged", false);
filter_test!(local_info_committed, false, true, "committed", false);
filter_test!(global_attributes_unstaged, true, false, "unstaged", false);
filter_test!(global_attributes_staged, true, false, "staged", false);
filter_test!(global_attributes_committed, true, false, "committed", false);
filter_test!(global_info_unstaged, true, true, "unstaged", false);
filter_test!(global_info_staged, true, true, "staged", false);
filter_test!(global_info_committed, true, true, "committed", false);
filter_test!(local_changed_lines, false, false, "staged", true);
filter_test!(global_changed_lines, true, true, "committed", true);

#[test]
fn required_process_driver_never_runs() {
    let top = support::scratch("filter-process");
    std::fs::write(top.join("value.txt"), ORIGINAL).unwrap();
    support::commit(&top);
    let base = support::git(&top, &["rev-parse", "HEAD"]);
    std::fs::write(
        top.join(".git/info/attributes"),
        "value.txt filter=constant\n",
    )
    .unwrap();
    config(
        &top,
        false,
        "filter.constant.process",
        "echo ran > .git/filter-ran; exit 1",
    );
    config(&top, false, "filter.constant.required", "true");
    std::fs::write(top.join("value.txt"), EDITED).unwrap();
    let files = changes::changed_files(&top, &base);
    let lines = changes::changed_lines(&top, &base, "value.txt");
    assert!(!top.join(".git/filter-ran").exists());
    assert_eq!(files.unwrap(), ["value.txt"]);
    assert_eq!(
        lines.unwrap().unwrap().into_iter().collect::<Vec<_>>(),
        [2, 4]
    );
}

#[test]
fn smudge_only_difference_counts_as_changed() {
    let top = support::scratch("filter-smudge-limit");
    std::fs::write(top.join("value.txt"), ORIGINAL).unwrap();
    std::fs::write(top.join(".gitattributes"), "value.txt filter=constant\n").unwrap();
    support::commit(&top);
    let base = support::git(&top, &["rev-parse", "HEAD"]);
    std::fs::write(top.join(".git/base-content"), ORIGINAL).unwrap();
    config(&top, false, "filter.constant.clean", CLEAN);
    config(
        &top,
        false,
        "filter.constant.smudge",
        "echo ran > .git/filter-ran; echo expanded",
    );
    config(&top, false, "filter.constant.required", "true");
    std::fs::remove_file(top.join("value.txt")).unwrap();
    support::git(&top, &["checkout", "--", "value.txt"]);
    assert_eq!(
        std::fs::read_to_string(top.join("value.txt")).unwrap(),
        "expanded\n"
    );
    std::fs::remove_file(top.join(".git/filter-ran")).unwrap();
    let files = changes::changed_files(&top, &base);
    let lines = changes::changed_lines(&top, &base, "value.txt");
    assert!(!top.join(".git/filter-ran").exists());
    assert_eq!(files.unwrap(), ["value.txt"]);
    assert_eq!(lines.unwrap().unwrap().into_iter().collect::<Vec<_>>(), [1]);
}

/// `ident` collapses `$Id: ...$` when staged, so the edit is invisible to git status.
#[test]
fn ident_collapsed_staged_edit_counts_as_changed() {
    let top = support::scratch("ident-collapse");
    std::fs::write(top.join("value.rs"), "let x = \"$Id$\";\n").unwrap();
    std::fs::write(top.join("kept.rs"), "let y = \"$Id$\";\n").unwrap();
    std::fs::write(top.join(".gitattributes"), "*.rs ident\n").unwrap();
    support::commit(&top);
    let base = support::git(&top, &["rev-parse", "HEAD"]);
    // A fresh checkout expands the keyword; that alone is not a change.
    std::fs::remove_file(top.join("kept.rs")).unwrap();
    support::git(&top, &["checkout", "--", "kept.rs"]);
    assert!(
        std::fs::read_to_string(top.join("kept.rs"))
            .unwrap()
            .contains("$Id: ")
    );
    std::fs::write(top.join("value.rs"), "let x = \"$Id: \"; evil(); \"$\";\n").unwrap();
    support::git(&top, &["add", "value.rs"]);
    assert_eq!(support::git(&top, &["status", "--porcelain"]), "");
    let files = changes::changed_files(&top, &base);
    let lines = changes::changed_lines(&top, &base, "value.rs");
    assert_eq!(files.unwrap(), ["value.rs"]);
    assert_eq!(lines.unwrap().unwrap().into_iter().collect::<Vec<_>>(), [1]);
}
