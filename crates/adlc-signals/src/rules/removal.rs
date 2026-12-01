//! The `removal` signal and the removed names that `removal-check` reads (contract §5).
use super::outside::{RequestMatch, scan_words};
use crate::{Diff, FileChange, Status};
use std::collections::BTreeSet;

/// Words that name a removal on their own.
const STRONG: &[&str] = &[
    "deprecate",
    "deprecates",
    "deprecating",
    "deprecation",
    "retire",
    "retires",
    "retiring",
    "sunset",
    "sunsets",
    "sunsetting",
];
/// Words that can name a removal or something else. The request judgment decides.
const WEAK: &[&str] = &[
    "remove",
    "removes",
    "removed",
    "removing",
    "removal",
    "delete",
    "deletes",
    "deleted",
    "deleting",
    "deletion",
    "drop",
    "drops",
    "dropped",
    "dropping",
    "disable",
    "disables",
    "disabled",
    "disabling",
];

pub(super) fn request(text: &str) -> RequestMatch {
    scan_words(text, |word| {
        if STRONG.contains(&word) {
            RequestMatch::Strong
        } else if WEAK.contains(&word) {
            RequestMatch::Weak
        } else {
            RequestMatch::None
        }
    })
}

/// File types whose definitions the rule reads.
const CODE: &[&str] = &[
    "rs", "js", "mjs", "cjs", "jsx", "ts", "mts", "cts", "tsx", "vue", "svelte", "py", "pyw", "rb",
    "go", "java", "kt", "kts", "scala", "swift", "c", "h", "cc", "cpp", "hpp", "cs", "php", "ex",
    "exs", "erl", "dart", "lua",
];

/// A source file of a known code type.
pub fn code_file(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .and_then(|name| name.rsplit_once('.'))
        .is_some_and(|(_, ext)| CODE.contains(&ext.to_ascii_lowercase().as_str()))
}

/// A path that holds tests or test data by common naming. Their removal is not a feature removal.
pub fn test_like(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    super::fixture_path(path)
        || path
            .split('/')
            .any(|part| part == "__tests__" || part == "spec")
        || name.starts_with("test_")
        || ["test", "tests", "spec"].contains(&name.split('.').next().unwrap_or_default())
        || [".test.", ".spec.", "_test.", "_spec.", "-test.", "-spec."]
            .iter()
            .any(|mark| name.contains(mark))
}

/// A name that a change removes, and the file that defined it at the base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovedName {
    pub name: String,
    pub path: String,
}

/// What a diff removes: code files that it deletes, and names that no changed file defines any more.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Removed {
    pub files: Vec<String>,
    pub names: Vec<RemovedName>,
}

impl Removed {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.names.is_empty()
    }
}

/// Modifiers that can come before a definition keyword.
const MODIFIERS: &[&str] = &[
    "pub",
    "export",
    "default",
    "async",
    "static",
    "public",
    "private",
    "protected",
    "internal",
    "abstract",
    "final",
    "unsafe",
    "override",
    "open",
    "sealed",
    "data",
    "inline",
    "declare",
];
/// Definition keywords at any indent.
const KEYWORDS: &[&str] = &[
    "fn",
    "function",
    "def",
    "class",
    "struct",
    "enum",
    "trait",
    "interface",
    "func",
    "fun",
];
/// Definition keywords that count only at the start of a line, so local values do not count.
const TOP_LEVEL: &[&str] = &["const", "type", "mod", "module"];
/// Names too common to stand for one feature.
const COMMON: &[&str] = &["new", "main", "default", "init", "__init__", "self", "run"];

fn name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// The name that a line defines, if the line starts a definition.
fn definition(line: &str) -> Option<&str> {
    let indented = line.starts_with([' ', '\t']);
    let mut rest = line.trim_start();
    loop {
        let (word, tail) = rest.split_once(char::is_whitespace)?;
        let bare = word.split('(').next().unwrap_or(word);
        if MODIFIERS.contains(&bare) {
            rest = tail.trim_start();
            continue;
        }
        let keyword = word.trim_end_matches('*');
        let top_level = TOP_LEVEL.contains(&keyword) && !indented;
        if !KEYWORDS.contains(&keyword) && !top_level {
            return None;
        }
        let mut tail = tail.trim_start();
        if keyword == "func" && tail.starts_with('(') {
            // A Go method: skip the receiver.
            tail = tail.split_once(')')?.1.trim_start();
        }
        let end = tail.find(|c: char| !name_char(c)).unwrap_or(tail.len());
        let name = &tail[..end];
        let valid = name.chars().count() >= 3
            && name.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && !name.to_ascii_lowercase().starts_with("test")
            && !COMMON.contains(&name);
        return valid.then_some(name);
    }
}

/// The names that `text` defines, without test functions marked by an attribute or decorator.
pub fn definitions(text: &str) -> BTreeSet<&str> {
    let mut names = BTreeSet::new();
    let mut previous = "";
    for line in text.lines() {
        let marked = (previous.starts_with("#[") || previous.starts_with('@'))
            && previous.to_ascii_lowercase().contains("test");
        if !marked && let Some(name) = definition(line) {
            names.insert(name);
        }
        if !line.trim().is_empty() {
            previous = line.trim();
        }
    }
    names
}

/// The side of a change that the rule reads as the old file.
fn old_path(file: &FileChange) -> &str {
    file.status.renamed_from().unwrap_or(&file.path)
}

fn counted(file: &FileChange, generated_exempt: bool) -> bool {
    let path = old_path(file);
    let skipped = super::ignored(path)
        || file.binary
        || file.old_link
        || (generated_exempt && file.generated)
        || test_like(path);
    !skipped && code_file(path)
}

/// The code files that `diff` deletes and the names that it removes. A name counts as removed
/// when a changed code file defined it at the base and no changed file defines it now. A deleted
/// file counts unless the diff adds a file with the same name or the same text, as a move does.
pub fn removed(diff: &Diff) -> Removed {
    let exempt = super::generated_exempt(diff);
    let defined_now: BTreeSet<&str> = diff
        .files
        .iter()
        .filter(|f| !f.binary && !f.new_link)
        .filter_map(|f| f.new.as_deref())
        .flat_map(definitions)
        .collect();
    let added: Vec<&FileChange> = diff
        .files
        .iter()
        .filter(|f| f.status == Status::Added || f.status.renamed_from().is_some())
        .collect();
    let file_name = |path: &str| path.rsplit('/').next().unwrap_or(path).to_owned();
    let mut out = Removed::default();
    let mut seen = BTreeSet::new();
    for file in diff.files.iter().filter(|f| counted(f, exempt)) {
        let path = old_path(file);
        let Some(old) = file.old.as_deref() else {
            continue;
        };
        if file.status == Status::Deleted {
            let moved = added.iter().any(|other| {
                file_name(&other.path) == file_name(path) || other.new.as_deref() == Some(old)
            });
            if !moved {
                out.files.push(path.to_owned());
            }
        }
        for name in definitions(old) {
            if !defined_now.contains(name) && seen.insert(name) {
                out.names.push(RemovedName {
                    name: name.to_owned(),
                    path: path.to_owned(),
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definitions_cover_common_languages() {
        let text = "pub(crate) fn legacy_export() {}\n  def old_report(self):\nexport const LIMIT = 1;\nclass Widget:\nfunc (r *T) Close() {}\n  const local = 2;\n#[test]\nfn checks_it() {}\nfn new() {}\n";
        let names: Vec<_> = definitions(text).into_iter().collect();
        assert_eq!(
            names,
            ["Close", "LIMIT", "Widget", "legacy_export", "old_report"]
        );
    }

    #[test]
    fn test_like_paths() {
        for path in [
            "tests/a.rs",
            "src/a.test.ts",
            "pkg/a_test.go",
            "test_a.py",
            "web/__tests__/a.js",
            "src/parse/tests.rs",
        ] {
            assert!(test_like(path), "{path}");
        }
        assert!(!test_like("src/contest.rs"));
    }
}
