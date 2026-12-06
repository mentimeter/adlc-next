//! Finding and reading the vector files.

use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// One vector: one line of a `.jsonl` file under `conformance/vectors/`.
#[derive(Debug, Clone)]
pub struct Case {
    /// The file, relative to `conformance/vectors/`, with `/` separators.
    pub file: String,
    /// The line number, from 1.
    pub line: usize,
    pub value: Value,
}

impl Case {
    /// The vector's id, or an empty string when it has none (the schema check
    /// reports that).
    pub fn id(&self) -> &str {
        self.value.get("id").and_then(Value::as_str).unwrap_or("")
    }

    /// Where the vector is, for messages: `file:line (id)`.
    pub fn at(&self) -> String {
        format!("{}:{} ({})", self.file, self.line, self.id())
    }

    /// A field of the vector. Panics with the vector's place when it is
    /// missing; run the schema test first to see why.
    pub fn get(&self, key: &str) -> &Value {
        self.value
            .get(key)
            .unwrap_or_else(|| panic!("{}: no field {key:?}", self.at()))
    }

    /// The `expect` object of a `tool-before` vector on this platform: `expect.windows` on
    /// Windows when the vector has one, else `expect`. The schema allows a Windows
    /// expectation only when it says why and is equal or stricter.
    pub fn platform_expect(&self) -> &Value {
        let expect = self.get("expect");
        match expect.get("windows") {
            Some(windows) if cfg!(windows) => windows,
            _ => expect,
        }
    }

    /// A string field of the vector. Panics like [`Case::get`].
    pub fn str(&self, key: &str) -> &str {
        self.get(key)
            .as_str()
            .unwrap_or_else(|| panic!("{}: field {key:?} is not a string", self.at()))
    }
}

/// The root of the repository.
pub fn repo_root() -> PathBuf {
    // This crate is at <root>/crates/adlc-conformance.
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

/// Reads one vector file. `rel` is relative to `conformance/vectors/`.
/// Blank lines are skipped. Every other line must be one JSON object.
pub fn load(rel: &str) -> Result<Vec<Case>, String> {
    let path = vectors_dir().join(rel);
    let text =
        fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    parse(rel, &text)
}

/// Parses the text of a vector file. Split from [`load`] so tests can feed
/// it bad input.
pub fn parse(rel: &str, text: &str) -> Result<Vec<Case>, String> {
    let mut cases = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        if raw.trim().is_empty() {
            continue;
        }
        let value: Value = serde_json::from_str(raw).map_err(|e| {
            format!("{rel}:{line}: not JSON: {e}. Fix the line; each line is one JSON object.")
        })?;
        if !value.is_object() {
            return Err(format!("{rel}:{line}: a vector must be a JSON object"));
        }
        cases.push(Case {
            file: rel.to_string(),
            line,
            value,
        });
    }
    if cases.is_empty() {
        return Err(format!(
            "{rel}: holds no vectors. Add one or delete the file."
        ));
    }
    Ok(cases)
}

/// The section numbers that `docs/contract.md` has as headings, such as `8`
/// and `7.2`, read from lines like `## 8. The adapter` or `### 7.2 For the agent`.
pub fn contract_sections(contract: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for line in contract.lines() {
        let Some(rest) = line.strip_prefix('#') else {
            continue;
        };
        let title = rest.trim_start_matches('#').trim_start();
        let Some(first) = title.split_whitespace().next() else {
            continue;
        };
        let number = first.trim_end_matches('.');
        if is_section_number(number) {
            out.insert(number.to_string());
        }
    }
    out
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
    fn reads_section_headings() {
        let text = "# Title\n## 1. Words\n### 7.2 For the agent\n## 11. Packs\n### 11.1 Language pack\n#### Not a number\n";
        let got: Vec<_> = contract_sections(text).into_iter().collect();
        assert_eq!(got, ["1", "11", "11.1", "7.2"]);
    }

    #[test]
    fn section_numbers() {
        assert!(is_section_number("8"));
        assert!(is_section_number("11.1"));
        assert!(!is_section_number(""));
        assert!(!is_section_number("8."));
        assert!(!is_section_number("a"));
        assert!(!is_section_number("7..2"));
    }

    #[test]
    fn parse_rejects_bad_lines() {
        assert!(parse("x.jsonl", "{\"id\":\"a\"}\n\n{\"id\":\"b\"}\n").is_ok());
        assert!(
            parse("x.jsonl", "{not json}\n")
                .unwrap_err()
                .contains("x.jsonl:1")
        );
        assert!(
            parse("x.jsonl", "[1]\n")
                .unwrap_err()
                .contains("JSON object")
        );
        assert!(parse("x.jsonl", "\n").unwrap_err().contains("no vectors"));
    }
}
