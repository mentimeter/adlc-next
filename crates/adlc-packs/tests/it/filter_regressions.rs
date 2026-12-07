use crate::support;

use adlc_packs::changes;
use std::{fs::FileTimes, time::Duration};

fn removed_base_filter(row: &str, stage_attributes: bool, racy: bool) {
    let top = support::scratch("base-filter-removed");
    support::git(&top, &["config", "core.autocrlf", "false"]);
    std::fs::write(top.join("value.txt"), "one\ntwo\nthree\n").unwrap();
    std::fs::write(top.join(".gitattributes"), "value.txt filter=constant\n").unwrap();
    support::commit(&top);
    let base = support::git(&top, &["rev-parse", "HEAD"]);
    std::fs::write(top.join(".git/base-content"), "one\ntwo\nthree\n").unwrap();
    support::git(
        &top,
        &[
            "config",
            "filter.constant.clean",
            "echo ran > .git/filter-ran; cat .git/base-content",
        ],
    );
    support::git(&top, &["config", "filter.constant.required", "true"]);
    std::fs::write(top.join("value.txt"), "one\nedited two\nthree\n").unwrap();
    support::git(&top, &["add", "value.txt"]);
    assert_eq!(
        support::git(&top, &["show", ":value.txt"]),
        "one\ntwo\nthree",
        "{row}"
    );
    let modified = std::fs::metadata(top.join("value.txt"))
        .unwrap()
        .modified()
        .unwrap();
    // Prevent staging attributes from smudging a racy entry's cached size to zero.
    let set_index_time = |time| {
        std::fs::File::options()
            .write(true)
            .open(top.join(".git/index"))
            .unwrap()
            .set_times(FileTimes::new().set_modified(time))
            .unwrap();
    };
    set_index_time(modified + Duration::from_secs(60));
    support::git(&top, &["update-index", "--refresh"]);
    std::fs::write(top.join(".gitattributes"), "").unwrap();
    if stage_attributes {
        support::git(&top, &["add", ".gitattributes"]);
    }
    // Force Git's racy/stat-clean branch without waiting for the filesystem clock.
    let index_time = if racy {
        modified
    } else {
        modified + Duration::from_secs(60)
    };
    set_index_time(index_time);
    std::fs::remove_file(top.join(".git/filter-ran")).unwrap();
    let files = changes::changed_files(&top, &base).unwrap();
    assert!(!top.join(".git/filter-ran").exists(), "{row}");
    assert!(files.contains(&"value.txt".into()), "{row}: {files:?}");
    assert_eq!(
        changes::changed_lines(&top, &base, "value.txt")
            .unwrap()
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        [2],
        "{row}"
    );
    assert!(!top.join(".git/filter-ran").exists(), "{row}");
}

#[test]
fn base_filter_removed_marks_only_edited_lines_without_running_the_filter() {
    for (row, stage_attributes, racy) in [
        ("unstaged racy", false, true),
        ("staged racy", true, true),
        ("unstaged stat-clean", false, false),
        ("staged stat-clean", true, false),
    ] {
        removed_base_filter(row, stage_attributes, racy);
    }
}

fn crlf_lines(row: &str, attributes: &str, autocrlf: &str) {
    let top = support::scratch("crlf-changed-lines");
    support::git(&top, &["config", "core.autocrlf", "false"]);
    let original = (1..=12).map(|n| format!("line {n}\n")).collect::<String>();
    std::fs::write(top.join("value.txt"), &original).unwrap();
    std::fs::write(top.join(".gitattributes"), attributes).unwrap();
    support::commit(&top);
    let base = support::git(&top, &["rev-parse", "HEAD"]);
    support::git(&top, &["config", "core.autocrlf", autocrlf]);
    let edited = original
        .replace("line 2\n", "edited 2\n")
        .replace("line 9\n", "edited 9\n")
        .replace('\n', "\r\n");
    std::fs::write(top.join("value.txt"), edited).unwrap();
    assert_eq!(
        changes::changed_lines(&top, &base, "value.txt")
            .unwrap()
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        [2, 9],
        "{row}"
    );
}

#[test]
fn crlf_checkout_marks_only_edited_lines() {
    for (row, attributes, autocrlf) in [
        ("autocrlf", "", "true"),
        ("text attribute", "value.txt text\n", "false"),
        ("eol attribute", "value.txt eol=crlf\n", "false"),
    ] {
        crlf_lines(row, attributes, autocrlf);
    }
}
