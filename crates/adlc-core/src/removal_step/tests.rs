use super::*;
use adlc_signals::{FileChange, Status};
use serde_json::json;
use std::process::Command;

fn change(path: &str, status: Status, old: Option<&str>, new: Option<&str>) -> FileChange {
    FileChange {
        path: path.into(),
        status,
        old: old.map(String::from),
        new: new.map(String::from),
        binary: false,
        mode_changed: false,
        symlink_changed: false,
        old_link: false,
        new_link: false,
        generated: false,
    }
}

fn diff(files: Vec<FileChange>) -> Diff {
    Diff {
        files,
        base_links: vec![],
        base_rule_imports: vec![],
    }
}

fn rust_test(path: &str) -> bool {
    path.starts_with("tests/")
}

fn unused(_: &str) -> Result<bool, Refusal> {
    Ok(false)
}

const CODE_OLD: &str = "pub fn run_report() {}\n\npub fn legacy_export() {}\n";
const CODE_NEW: &str = "pub fn run_report() {}\n";

fn removes_export(test: FileChange) -> Diff {
    diff(vec![
        change(
            "src/lib.rs",
            Status::Modified,
            Some(CODE_OLD),
            Some(CODE_NEW),
        ),
        test,
    ])
}

#[test]
fn a_new_test_of_a_removed_name_is_a_finding() {
    let test = "#[test]\nfn exports() {\n    let out = app::legacy_export();\n    assert_eq!(out.len(), 3);\n}\n";
    let found = findings(
        &removes_export(change("tests/cli.rs", Status::Added, None, Some(test))),
        &rust_test,
        &unused,
    )
    .unwrap();
    assert_eq!(
        found,
        [Finding {
            path: "tests/cli.rs".into(),
            line: 3,
            uses: "legacy_export".into(),
            removed_by: "which `src/lib.rs` no longer defines".into(),
        }]
    );
}

#[test]
fn a_test_that_asserts_the_absence_passes() {
    for test in [
        "#[test]\nfn export_is_gone() {\n    let out = app::help();\n    assert!(!out.contains(\"legacy_export\"));\n}\n",
        "#[test]\nfn export_fails() {\n    let out = run(&[\"legacy_export\"]);\n    assert!(out.is_err());\n}\n",
    ] {
        let found = findings(
            &removes_export(change("tests/cli.rs", Status::Added, None, Some(test))),
            &rust_test,
            &unused,
        )
        .unwrap();
        assert_eq!(found, [], "{test}");
    }
}

#[test]
fn a_name_that_code_still_uses_is_not_removed() {
    let test = "#[test]\nfn exports() {\n    app::legacy_export();\n}\n";
    let found = findings(
        &removes_export(change("tests/cli.rs", Status::Added, None, Some(test))),
        &rust_test,
        &|word: &str| Ok(word == "legacy_export"),
    )
    .unwrap();
    assert_eq!(found, []);
}

#[test]
fn only_added_lines_of_test_files_count() {
    let old = "#[test]\nfn exports() {\n    app::legacy_export();\n}\n";
    let new = format!("{old}\n#[test]\nfn reports() {{\n    app::run_report();\n}}\n");
    let kept = removes_export(change(
        "tests/cli.rs",
        Status::Modified,
        Some(old),
        Some(&new),
    ));
    assert_eq!(findings(&kept, &rust_test, &unused).unwrap(), []);
    // The same line in a file that is not a test is not a new test.
    let code = removes_export(change(
        "src/other.rs",
        Status::Added,
        None,
        Some("fn other() { legacy_export(); }\n"),
    ));
    assert_eq!(findings(&code, &rust_test, &unused).unwrap(), []);
}

#[test]
fn a_new_test_of_a_deleted_file_is_a_finding() {
    let removed = diff(vec![
        change(
            "src/legacy_report.rs",
            Status::Deleted,
            Some("pub fn build() {}\n"),
            None,
        ),
        change(
            "tests/report.rs",
            Status::Added,
            None,
            Some(
                "#[test]\nfn reads() {\n    let path = \"src/legacy_report.rs\";\n    assert_eq!(path.len(), 20);\n}\n",
            ),
        ),
    ]);
    let found = findings(&removed, &rust_test, &unused).unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].uses, "src/legacy_report");
    assert_eq!(
        found[0].removed_by,
        "which the change deletes as `src/legacy_report.rs`"
    );
}

#[test]
fn no_removal_means_no_finding() {
    let same = diff(vec![
        change(
            "src/lib.rs",
            Status::Modified,
            Some(CODE_NEW),
            Some(CODE_NEW),
        ),
        change(
            "tests/cli.rs",
            Status::Added,
            None,
            Some("fn x() { run_report(); }\n"),
        ),
    ]);
    assert_eq!(findings(&same, &rust_test, &unused).unwrap(), []);
}

#[test]
fn the_message_lists_at_most_ten_findings() {
    let finding = |line| Finding {
        path: "tests/cli.rs".into(),
        line,
        uses: "legacy_export".into(),
        removed_by: "which `src/lib.rs` no longer defines".into(),
    };
    let text = message(&(1..=12).map(finding).collect::<Vec<_>>());
    assert!(text.contains(
        "`tests/cli.rs` line 1 uses `legacy_export`, which `src/lib.rs` no longer defines."
    ));
    assert!(text.contains("line 10 uses"));
    assert!(!text.contains("line 11 uses"));
    assert!(text.ends_with("- and 2 more."), "{text}");
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "{args:?}");
}

fn commit(dir: &Path, files: &[(&str, &str)], message: &str) {
    for (path, text) in files {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    git(dir, &["add", "--all"]);
    git(dir, &["commit", "--quiet", "-m", message]);
}

/// A run whose base has `legacy_export`, and whose branch removes it.
fn started(label: &str) -> (crate::testutil::Scratch, String, std::path::PathBuf) {
    let repo = crate::testutil::temp_repo(label);
    commit(
        &repo,
        &[
            ("src/lib.rs", CODE_OLD),
            ("src/main.rs", "fn main() { app::run_report(); }\n"),
        ],
        "Synthetic base",
    );
    let engine = crate::engine::Engine::new(repo.to_path_buf(), crate::steps::stubs());
    let reply = crate::testutil::serve_once(
        &engine,
        &json!({"session":"removal","op":"start","request":"Synthetic removal"}),
    );
    let run = reply["run"].as_str().expect("a started run").to_string();
    commit(&repo, &[("src/lib.rs", CODE_NEW)], "Remove the export");
    let common = crate::git::discover(&repo).unwrap().common_dir;
    let dir = crate::state::run_dir(&common, &run);
    (repo, run, dir)
}

#[test]
fn done_refuses_a_new_test_of_removed_behavior_and_names_the_next_action() {
    let (repo, run, dir) = started("removal-step-refuses");
    let ctx = CheckCtx {
        eval: None,
        top: &repo,
        run: &run,
        state_dir: &dir,
        answers: &[],
        on_done: true,
    };
    commit(
        &repo,
        &[(
            "tests/export.rs",
            "#[test]\nfn exports_three_rows() {\n    let rows = app::legacy_export();\n    assert_eq!(rows.len(), 3);\n}\n",
        )],
        "Test the export",
    );
    let Outcome::NotReady { message, next } = check(&ctx) else {
        panic!("removal-check must refuse a test of the removed name");
    };
    assert!(
        message.contains(
            "`tests/export.rs` line 3 uses `legacy_export`, which `src/lib.rs` no longer defines."
        ),
        "{message}"
    );
    assert_eq!(next, NEXT);
    // The builder rewrites the test so that it asserts the absence.
    commit(
        &repo,
        &[(
            "tests/export.rs",
            "#[test]\nfn export_is_gone() {\n    let help = app::help();\n    assert!(!help.contains(\"legacy_export\"));\n}\n",
        )],
        "Assert that the export is gone",
    );
    assert_eq!(check(&ctx), Outcome::Pass);
}

#[test]
fn done_passes_when_code_still_uses_the_name() {
    let (repo, run, dir) = started("removal-step-still-used");
    commit(
        &repo,
        &[
            ("src/compat.rs", "pub fn shim() { legacy_export(); }\n"),
            (
                "tests/export.rs",
                "#[test]\nfn exports() {\n    app::legacy_export();\n}\n",
            ),
        ],
        "Keep a caller",
    );
    let ctx = CheckCtx {
        eval: None,
        top: &repo,
        run: &run,
        state_dir: &dir,
        answers: &[],
        on_done: true,
    };
    assert_eq!(check(&ctx), Outcome::Pass);
    // The check reads git only on done.
    assert_eq!(
        check(&CheckCtx {
            on_done: false,
            ..ctx
        }),
        Outcome::Continue
    );
}
