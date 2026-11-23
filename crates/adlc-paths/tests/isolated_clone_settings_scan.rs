//! Naming the reason for a settings-file refusal must not change what the scan allows or refuses.
//!
//! The scan answers yes or no. Some lines get "yes" because they write the settings file. Others get "yes"
//! because the scan cannot prove they leave it alone, such as a clone into a new folder outside the worktree
//! followed by a Git write there. These cases pin the answer for each kind. All paths are synthetic.

use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{ProtectedWrite, protected_file_write, writes_protected_file};
use serde_json::json;
use std::{fs, path::Path};

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

#[test]
fn the_scan_answer_is_the_same_for_direct_unproven_and_combined_lines() {
    let scratch = Scratch::new(
        Path::new(env!("CARGO_TARGET_TMPDIR")),
        "settings-scan-answer",
    )
    .unwrap();
    let base = scratch.path.canonicalize().unwrap();
    let root = base.join("repo");
    let work = base.join("work");
    let protected = base.join("home/.config/adlc/settings.json");
    for dir in [root.join("src"), root.join(".git"), work.clone()] {
        fs::create_dir_all(dir).unwrap();
    }
    let protected_text = protected.display();
    let clone_and_checkout = format!(
        "git clone --quiet --local example-source isolated-copy && git -C isolated-copy checkout --quiet --detach {SHA}"
    );
    let scan = |command: &str| {
        let args = json!({"command": command, "workdir": work.to_str().unwrap()});
        writes_protected_file(&root, &protected, "bash", &args)
    };
    for command in [
        // Unproven: no named write to the settings file.
        clone_and_checkout.clone(),
        "git -C \"$COPY\" rm unrelated.txt".to_string(),
        // Direct: a named write to the settings file.
        format!("echo x > '{protected_text}'"),
        format!("cp seed '{protected_text}'"),
        // Both in one line, in either order.
        format!("{clone_and_checkout} && echo x > '{protected_text}'"),
        format!("echo x > '{protected_text}' && {clone_and_checkout}"),
    ] {
        assert!(scan(&command), "must stay refused: {command}");
    }
    let reason = |command: &str| {
        let args = json!({"command": command, "workdir": work.to_str().unwrap()});
        protected_file_write(&root, &protected, "bash", &args)
    };
    assert_eq!(reason(&clone_and_checkout), Some(ProtectedWrite::Unproven));
    assert_eq!(
        reason("git -C \"$COPY\" rm unrelated.txt"),
        Some(ProtectedWrite::Unproven)
    );
    for command in [
        format!("echo x > '{protected_text}'"),
        format!("{clone_and_checkout} && echo x > '{protected_text}'"),
        format!("echo x > '{protected_text}' && {clone_and_checkout}"),
    ] {
        assert_eq!(reason(&command), Some(ProtectedWrite::Named), "{command}");
    }
    assert_eq!(reason("cat seed"), None);
    for command in [
        "git -C ../repo/src status --short",
        "git -C isolated-copy status --porcelain",
        "cat seed",
    ] {
        assert!(!scan(command), "must stay allowed: {command}");
    }
}

#[test]
fn a_partly_unreadable_mixed_line_stays_refused_as_unproven() {
    let scratch = Scratch::new(
        Path::new(env!("CARGO_TARGET_TMPDIR")),
        "settings-scan-unreadable",
    )
    .unwrap();
    let base = scratch.path.canonicalize().unwrap();
    let root = base.join("repo");
    let work = base.join("work");
    let protected = base.join("home/.config/adlc/settings.json");
    for dir in [root.join("src"), root.join(".git"), work.clone()] {
        fs::create_dir_all(dir).unwrap();
    }
    // The open quote at the end makes the whole line unreadable, so the direct write in it cannot be named.
    let command = format!(
        "git -C isolated-copy checkout --quiet --detach {SHA} && echo x > '{}' && echo 'unfinished",
        protected.display()
    );
    let args = json!({"command": command, "workdir": work.to_str().unwrap()});
    assert!(
        writes_protected_file(&root, &protected, "bash", &args),
        "must stay refused: {command}"
    );
    assert_eq!(
        protected_file_write(&root, &protected, "bash", &args),
        Some(ProtectedWrite::Unproven),
        "{command}"
    );
}
