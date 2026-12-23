//! Finding the vector files and reading contract section numbers.

use std::fs;
use std::path::{Path, PathBuf};

/// The root of the repository.
pub fn repo_root() -> PathBuf {
    // This crate is at <root>/crates/adlc-schema.
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two levels below the repository root")
        .to_path_buf()
}

/// `conformance/vectors/` at the repository root.
pub fn vectors_dir() -> PathBuf {
    repo_root().join("conformance").join("vectors")
}

/// Every `.jsonl` file under `conformance/vectors/`, relative to it, with `/`
/// separators, sorted.
pub fn list_vector_files() -> Vec<String> {
    let mut out = Vec::new();
    walk(&vectors_dir(), "", &mut out);
    out.sort();
    out
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
    let entries =
        fs::read_dir(dir).unwrap_or_else(|e| panic!("cannot list {}: {e}", dir.display()));
    for entry in entries {
        let entry = entry.unwrap_or_else(|e| panic!("cannot list {}: {e}", dir.display()));
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if path.is_dir() {
            walk(&path, &rel, out);
        } else if name.ends_with(".jsonl") {
            out.push(rel);
        }
    }
}

/// True for `8`, `7.2`, `11.1` and the like.
pub fn is_section_number(text: &str) -> bool {
    !text.is_empty()
        && text
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_numbers() {
        assert!(is_section_number("8"));
        assert!(is_section_number("11.1"));
        assert!(!is_section_number(""));
        assert!(!is_section_number("8."));
        assert!(!is_section_number("a"));
        assert!(!is_section_number("7..2"));
    }
}
