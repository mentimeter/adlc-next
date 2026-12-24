#![cfg(unix)]

use adlc_conformance::{fixture::Scratch, vectors};
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn check_log(log: &str, os: &str) -> Output {
    check_log_at(log, os, &vectors::repo_root())
}

fn check_log_at(log: &str, os: &str, root: &Path) -> Output {
    let scratch = Scratch::temp("ci-conformance-log");
    let path = scratch.path.join("conformance.log");
    fs::write(&path, log).unwrap();
    Command::new("bash")
        .current_dir(root)
        .arg("scripts/ci-conformance.sh")
        .arg("--check-log")
        .arg(&path)
        .arg(os)
        .output()
        .unwrap()
}

#[test]
fn unexpected_skip_fails_and_names_the_line() {
    let line = "skipped: ADLC_NEXT_BIN not set (signals_rules_and_steps)";
    let output = check_log(&format!("running tests\n{line}\n"), "Linux");
    assert!(!output.status.success(), "an unexpected skip must fail");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(line),
        "print the unexpected skip: {output:?}"
    );
}

#[test]
fn clean_log_passes() {
    let output = check_log("running tests\ntest result: ok\n", "Linux");
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn symlink_skip_is_allowed_only_on_windows() {
    let plain = "skipped: tool-before.symlinked-root-path-by-alias-allowed needs Unix symlinks (fixture.symlinks)";
    for suffix in ["", "\u{1b}[0m"] {
        let line = format!("{plain}{suffix}");
        for os in ["Windows", "Linux", "macOS"] {
            let output = check_log(&format!("{line}\n"), os);
            assert_eq!(output.status.success(), os == "Windows", "{os}: {output:?}");
            if os != "Windows" {
                assert!(String::from_utf8_lossy(&output.stderr).contains(plain));
            }
        }
        // An allowed line must not hide another skip in the same log.
        let output = check_log(&format!("{line}\nskipped: node not found\n"), "Windows");
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("skipped: node not found"));
    }
    // A colored unexpected skip must still fail and name the skip.
    let output = check_log("\u{1b}[31mskipped: node not found\u{1b}[0m\n", "Windows");
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("skipped: node not found"));
}

#[test]
fn dirs_only_and_unknown_symlink_skips_fail_on_windows() {
    for id in [
        "tool-before.bash-cd-existing-folder-allowed",
        "tool-before.not-a-vector",
    ] {
        for suffix in ["", " (fixture.symlinks)"] {
            let line = format!("skipped: {id} needs Unix symlinks{suffix}");
            let output = check_log(&format!("{line}\n"), "Windows");
            assert!(!output.status.success(), "{line}: {output:?}");
            assert!(String::from_utf8_lossy(&output.stderr).contains(&line));
        }
    }
}

#[test]
fn empty_symlink_list_skip_fails_on_windows() {
    let scratch = Scratch::temp("ci-empty-symlinks");
    let root = &scratch.path;
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::copy(
        vectors::repo_root().join("scripts/ci-conformance.sh"),
        root.join("scripts/ci-conformance.sh"),
    )
    .unwrap();
    let vector_dir = root.join("conformance/vectors/path-rules");
    fs::create_dir_all(&vector_dir).unwrap();
    fs::write(
        vector_dir.join("tool-before.jsonl"),
        "{\"id\":\"tool-before.empty-symlinks\",\"fixture\":{\"dirs\":[\"repo\"],\"symlinks\":[]}}\n",
    )
    .unwrap();
    let line = "skipped: tool-before.empty-symlinks needs Unix symlinks (fixture.symlinks)";
    let output = check_log_at(&format!("{line}\n"), "Windows", root);
    assert!(
        !output.status.success(),
        "an empty symlink list must not permit a skip: {output:?}"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains(line));
}

#[test]
fn non_tool_before_symlink_skip_fails_on_windows() {
    let line = "skipped: signals.fixture needs Unix symlinks";
    let output = check_log(&format!("{line}\n"), "Windows");
    assert!(
        !output.status.success(),
        "only tool-before fixture skips may pass: {output:?}"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains(line));
}

#[test]
fn missing_log_argument_names_the_next_action() {
    let output = Command::new("bash")
        .current_dir(vectors::repo_root())
        .args(["scripts/ci-conformance.sh", "--check-log"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("Run: bash scripts/ci-conformance.sh --check-log <log> <os>"),
        "name the command to run next: {output:?}"
    );
}
