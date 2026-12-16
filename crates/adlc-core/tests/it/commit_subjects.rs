//! Every commit subject that a packet, an instruction or a refusal tells the agent to use is a
//! conventional commit subject (contract §6, "`pull-request`: the title and commit subjects").

use std::path::{Path, PathBuf};

/// `type(scope): summary` or `type: summary`, with a lowercase summary.
fn conventional(subject: &str) -> bool {
    regex::Regex::new(
        r"^(feat|fix|docs|test|refactor|perf|ci|build|chore)(\([a-z0-9-]+\))?: [a-z{]",
    )
    .unwrap()
    .is_match(subject)
}

/// A subject that the agent or the code fills in: `<message>`, `{message}` or a command
/// substitution.
fn placeholder(subject: &str) -> bool {
    regex::Regex::new(r"^(<[a-z ]+>|\{[A-Za-z_]+\}|\$\(.*\))$")
        .unwrap()
        .is_match(subject)
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn every_commit_subject_in_packet_text_is_conventional() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&crates).unwrap() {
        let src = entry.unwrap().path().join("src");
        if src.is_dir() {
            rust_files(&src, &mut files);
        }
    }
    // A packet string holds `git commit -m \"<subject>\"`, with escaped quotes.
    let command = regex::Regex::new(r#"git commit -m \\"([^"\\]*)\\""#).unwrap();
    let mut seen = 0;
    let mut broken = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        for found in command.captures_iter(&text) {
            seen += 1;
            let subject = &found[1];
            if !conventional(subject) && !placeholder(subject) {
                broken.push(format!("{}: {subject}", file.display()));
            }
        }
    }
    assert!(seen > 10, "the scan found only {seen} commit commands");
    assert!(broken.is_empty(), "{broken:#?}");
    // The core fills these placeholders with its own messages.
    for message in [adlc_paths::restore::MESSAGE, adlc_review::revert::MESSAGE] {
        assert!(conventional(message), "{message}");
    }
}
