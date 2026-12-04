//! Changed test files that code outside the tests uses (contract §6, "Mutation: files that
//! are not mutated").
//!
//! Mutation does not mutate a test file. Code in a path that a pack's `testFiles` match
//! would then stay unchecked when other code imports it. This module finds such files with
//! text rules, not with a compiler. When a rule cannot tell, it names the file.
use crate::{PackError, changes};
use serde_json::{Value, json};
use std::{ops::Range, path::Path};

/// The `skipped` reason in `result.json` for a changed test file that code uses.
pub(crate) const USED_REASON: &str = "test file that code uses";
/// The most used test files that a not-run reason names one by one.
const NAMED: usize = 20;

/// The `skipped` entry of `result.json` for the test file `test` that the code file `by` uses.
pub(crate) fn skipped(test: &str, by: &str) -> Value {
    json!({"file":test,"reason":USED_REASON,"usedBy":by})
}

/// The not-run reason when the saved mutation result skipped a test file that code uses.
pub(crate) fn not_run_reason(result: &Value) -> Option<String> {
    let used: Vec<String> = result["skipped"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["reason"] == USED_REASON)
        .filter_map(|entry| {
            Some(format!(
                "`{}` (used by `{}`)",
                entry["file"].as_str()?,
                entry["usedBy"].as_str()?
            ))
        })
        .collect();
    if used.is_empty() {
        return None;
    }
    let mut named = used
        .iter()
        .take(NAMED)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if used.len() > NAMED {
        named.push_str(&format!(" and {} more", used.len() - NAMED));
    }
    Some(format!(
        "Code uses changed test files: {named}. Mutation does not mutate a test file, so it cannot show that tests check the code in these files. Move that code to a file outside the test paths, or remove the import."
    ))
}

/// The longest quoted text that can name a file.
const QUOTED_BYTES: usize = 300;
/// Words on a line that make a quoted path an import of the file it names.
const IMPORT_WORDS: &[&str] = &["import", "require", "from", "include", "#[path"];

/// Each of the changed test files `tests` that a code file uses, with the first such code
/// file in path order. `is_code` tells whether a path is a pack's file that is no test.
pub(crate) fn used_by_code(
    top: &Path,
    tests: &[String],
    is_code: impl Fn(&str) -> bool,
) -> Result<Vec<(String, String)>, PackError> {
    let tests: Vec<(&str, String)> = tests
        .iter()
        .filter(|test| top.join(test).is_file())
        .filter_map(|test| Some((test.as_str(), name_of(test)?)))
        .collect();
    if tests.is_empty() {
        return Ok(Vec::new());
    }
    // Git finds the files that hold a name at all. The rules then read only those.
    let mut args = vec!["grep", "-l", "-z", "-I", "--untracked", "-F"];
    for (_, name) in &tests {
        args.extend(["-e", name.as_str()]);
    }
    let found = changes::git(top, &args)?;
    // Exit code 1 means that no file holds a name.
    if !found.status.success() && found.status.code() != Some(1) {
        return Err(PackError::new(
            format!(
                "Cannot search for code that uses the changed test files: {}",
                String::from_utf8_lossy(&found.stderr).trim()
            ),
            "Make the repository readable for Git, then call done.",
        ));
    }
    let mut candidates: Vec<&str> = std::str::from_utf8(&found.stdout)
        .unwrap_or_default()
        .split_terminator('\0')
        .filter(|path| is_code(path))
        .collect();
    candidates.sort_unstable();
    let mut used: Vec<(String, String)> = Vec::new();
    for code in candidates {
        let pending: Vec<&str> = tests
            .iter()
            .map(|(test, _)| *test)
            .filter(|test| *test != code && !used.iter().any(|(known, _)| known == test))
            .collect();
        if pending.is_empty() {
            break;
        }
        let Ok(bytes) = std::fs::read(top.join(code)) else {
            continue;
        };
        for test in pending {
            if uses(code, &bytes, test) {
                used.push((test.to_string(), code.to_string()));
            }
        }
    }
    used.sort();
    Ok(used)
}

/// The name that an import of `test` holds: the file name without its last extension, or
/// the folder name for an `index` or `mod` file.
fn name_of(test: &str) -> Option<String> {
    let (dir, stem) = module_of(test);
    let name = if matches!(stem, "index" | "mod") {
        dir.rsplit('/').next()?
    } else {
        stem
    };
    (!name.is_empty()).then(|| name.to_string())
}

/// The folder and the file name without its last extension.
fn module_of(path: &str) -> (&str, &str) {
    let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
    (dir, file.rsplit_once('.').map_or(file, |(stem, _)| stem))
}

/// `path` without the last extension of its file name.
fn without_extension(path: &str) -> &str {
    let file_start = path.rfind('/').map_or(0, |at| at + 1);
    match path[file_start..].rfind('.') {
        Some(dot) if dot > 0 => &path[..file_start + dot],
        _ => path,
    }
}

/// `path` from the folder `dir`, without `.` and `..` parts. `None` when it leaves the top.
fn resolve(dir: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = dir.split('/').filter(|part| !part.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// Whether the resolved path `named` names the file `test`: the file itself, the file with
/// no extension or another one, or the folder of an `index` or `mod` file.
fn names(named: &str, test: &str) -> bool {
    let (dir, stem) = module_of(test);
    named == test
        || named == without_extension(test)
        || without_extension(named) == without_extension(test)
        || (matches!(stem, "index" | "mod") && named == dir)
}

/// Whether the code file `code` with the text `bytes` uses the test file `test`.
fn uses(code: &str, bytes: &[u8], test: &str) -> bool {
    let text = String::from_utf8_lossy(bytes);
    let dir = code.rsplit_once('/').map_or("", |(dir, _)| dir);
    // The last two parts of the test path without its extension, such as `__tests__/impl`.
    // A path that is not relative, such as a path alias, counts when it ends with them.
    let (test_dir, stem) = module_of(test);
    let tail = if matches!(stem, "index" | "mod") {
        test_dir.to_string()
    } else {
        without_extension(test).to_string()
    };
    let tail: Vec<&str> = tail.rsplit('/').take(2).collect();
    let tail = (tail.len() == 2).then(|| format!("/{}/{}", tail[1], tail[0]));
    let spans = test_spans(code, bytes);
    let lines: Vec<&str> = text.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        if !IMPORT_WORDS.iter().any(|word| line.contains(word)) {
            continue;
        }
        // A line of an inline test module, or under `#[cfg(test)]`, is for tests only.
        let at = line.as_ptr() as usize - text.as_ptr() as usize;
        if spans.iter().any(|span| span.contains(&at)) || tests_only(&lines, index) {
            continue;
        }
        for quoted in quoted(line) {
            let quoted = quoted.replace('\\', "/");
            let relative = quoted.starts_with("./") || quoted.starts_with("../");
            if resolve(dir, &quoted).is_some_and(|named| names(&named, test)) {
                return true;
            }
            if relative {
                continue;
            }
            if resolve("", &quoted).is_some_and(|named| names(&named, test)) {
                return true;
            }
            let plain = format!("/{}", without_extension(&quoted));
            if tail
                .as_ref()
                .is_some_and(|tail| plain.ends_with(tail) || format!("/{quoted}").ends_with(tail))
            {
                return true;
            }
        }
    }
    code.ends_with(".rs") && test.ends_with(".rs") && declares_module(code, &spans, &text, test)
}

/// The inline test modules of the code file, as byte ranges. None when no rule covers it.
fn test_spans(code: &str, bytes: &[u8]) -> Vec<Range<usize>> {
    match crate::test_modules::find(code, bytes) {
        Some(crate::test_modules::Modules::Parsed { spans, .. }) => spans,
        _ => Vec::new(),
    }
}

/// Whether line `index` is an attribute line in a group of attribute lines that holds
/// `#[cfg(test)]`, such as `#[path = "…"]` under `#[cfg(test)]`.
fn tests_only(lines: &[&str], index: usize) -> bool {
    fn attribute(line: &str) -> bool {
        let line = line.trim();
        line.starts_with("#[") || line.starts_with("//")
    }
    fn marked(line: &str) -> bool {
        line.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .contains("#[cfg(test)]")
    }
    attribute(lines[index])
        && (lines[..=index]
            .iter()
            .rev()
            .take_while(|line| attribute(line))
            .any(|line| marked(line))
            || lines[index..]
                .iter()
                .take_while(|line| attribute(line))
                .any(|line| marked(line)))
}

/// Each text between two equal quote characters on `line`, without whitespace.
fn quoted(line: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find(['"', '\'', '`']) {
        let quote = rest.as_bytes()[start] as char;
        let after = &rest[start + 1..];
        let Some(end) = after.find(quote) else {
            rest = after;
            continue;
        };
        let text = &after[..end];
        if !text.is_empty() && text.len() <= QUOTED_BYTES && !text.contains(char::is_whitespace) {
            found.push(text);
        }
        rest = &after[end + 1..];
    }
    found
}

/// Whether the Rust file `code` declares the module of the Rust file `test` with a
/// `mod <name>;` line that is not for tests only. A line is for tests only when it is
/// inside an inline test module, or when a `#[cfg(test)]` attribute is right before it.
fn declares_module(code: &str, spans: &[Range<usize>], text: &str, test: &str) -> bool {
    let (test_dir, stem) = module_of(test);
    let (parent, name) = if stem == "mod" {
        match test_dir.rsplit_once('/') {
            Some((parent, name)) => (parent, name),
            None => ("", test_dir),
        }
    } else {
        (test_dir, stem)
    };
    // A crate root or a `mod.rs` file declares modules in its own folder. Any other file
    // declares them in the folder of its own name. A crate root can have any name, so the
    // own folder counts for every file.
    let (code_dir, code_stem) = module_of(code);
    let nested = if code_dir.is_empty() {
        code_stem.to_string()
    } else {
        format!("{code_dir}/{code_stem}")
    };
    if parent != code_dir && parent != nested {
        return false;
    }
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let needle = format!("mod {name}");
    text.match_indices(&needle).any(|(at, _)| {
        let before = at.checked_sub(1).map(|i| text.as_bytes()[i]);
        let after = text[at + needle.len()..].trim_start();
        if before.is_some_and(word) || !after.starts_with(';') {
            return false;
        }
        if spans.iter().any(|span| span.contains(&at)) {
            return false;
        }
        // The attributes right before the declaration: the start of its line and the
        // attribute and comment lines above it.
        let line_start = text[..at].rfind('\n').map_or(0, |i| i + 1);
        let mut attributes: String = text[line_start..at].to_string();
        for line in text[..line_start].lines().rev() {
            let line = line.trim();
            if !(line.starts_with("#[") || line.starts_with("//")) {
                break;
            }
            attributes.push_str(line);
        }
        let attributes: String = attributes.chars().filter(|c| !c.is_whitespace()).collect();
        !attributes.contains("#[cfg(test)]")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_import_names_the_test_file_by_its_resolved_path() {
        let test = "src/__tests__/impl.ts";
        for (code, text) in [
            ("src/index.ts", "import { run } from './__tests__/impl';"),
            (
                "src/index.ts",
                "import { run } from \"./__tests__/impl.js\";",
            ),
            ("src/index.ts", "export * from './__tests__/impl.ts'"),
            ("src/a/b.ts", "const m = await import(`../__tests__/impl`);"),
            ("src/index.ts", "const m = require('./__tests__/impl');"),
            (
                "src/index.ts",
                "import {\n  run,\n} from './__tests__/impl';",
            ),
            ("lib/index.ts", "import { run } from '@/__tests__/impl';"),
            ("lib/index.ts", "import { run } from 'src/__tests__/impl';"),
        ] {
            assert!(uses(code, text.as_bytes(), test), "{code}: {text}");
        }
        for (code, text) in [
            ("src/index.ts", "import { run } from './impl';"),
            ("src/index.ts", "import { run } from './__tests__/other';"),
            ("src/a/b.ts", "import { run } from './__tests__/impl';"),
            (
                "vitest.config.ts",
                "setupFiles: ['./src/__tests__/impl.ts'],",
            ),
            ("src/index.ts", "// see __tests__/impl for the cases"),
            ("src/index.ts", "import { impl } from 'impl';"),
        ] {
            assert!(!uses(code, text.as_bytes(), test), "{code}: {text}");
        }
        assert!(uses(
            "src/index.ts",
            b"import { add } from './add.test';",
            "src/add.test.ts"
        ));
        assert!(!uses(
            "src/index.ts",
            b"import { add } from './add';",
            "src/add.test.ts"
        ));
        assert!(uses(
            "src/index.ts",
            b"import { all } from './__tests__';",
            "src/__tests__/index.ts"
        ));
    }

    #[test]
    fn a_module_line_names_the_test_file_unless_it_is_for_tests_only() {
        let test = "src/store/tests.rs";
        for (code, text) in [
            ("src/store/mod.rs", "mod tests;\n"),
            ("src/store.rs", "pub mod tests;\n"),
            (
                "src/store.rs",
                "#[allow(dead_code)]\npub(crate) mod tests;\n",
            ),
            ("src/store/mod.rs", "#[cfg(not(test))]\nmod tests;\n"),
            ("src/store/mod.rs", "#[path = \"tests.rs\"]\nmod logic;\n"),
            ("src/store/mod.rs", "include!(\"tests.rs\");\n"),
        ] {
            assert!(uses(code, text.as_bytes(), test), "{code}: {text}");
        }
        for (code, text) in [
            ("src/store/mod.rs", "#[cfg(test)]\nmod tests;\n"),
            ("src/store.rs", "#[cfg(test)] mod tests;\n"),
            (
                "src/store.rs",
                "#[cfg(test)]\n// The cases.\n#[allow(dead_code)]\nmod tests;\n",
            ),
            ("src/store/mod.rs", "mod tests {\n    fn a() {}\n}\n"),
            ("src/store/mod.rs", "mod tests_helper;\nmod my_tests;\n"),
            ("src/other.rs", "mod tests;\n"),
            ("src/lib.rs", "mod tests;\n"),
            (
                "src/store.rs",
                "#[cfg(test)]\nmod checks {\n    mod tests;\n}\n",
            ),
        ] {
            assert!(!uses(code, text.as_bytes(), test), "{code}: {text}");
        }
        assert!(uses("src/lib.rs", b"mod tests;\n", "src/tests.rs"));
        assert!(!uses(
            "src/store/mod.rs",
            b"#[cfg(test)]\n#[path = \"tests.rs\"]\nmod unit;\n",
            test
        ));
        assert!(!uses(
            "src/store/mod.rs",
            b"fn a() {}\n#[cfg(test)]\nmod unit {\n    include!(\"tests.rs\");\n}\n",
            test
        ));
        assert!(uses(
            "src/store.rs",
            b"mod tests;\n",
            "src/store/tests/mod.rs"
        ));
    }

    #[test]
    fn quoted_reads_each_quote_kind() {
        assert_eq!(
            quoted("a 'one' \"two\" `three` 'has space' ''"),
            ["one", "two", "three"]
        );
        assert_eq!(
            quoted("fn a<'a>(x: &'a str) -> &'a str"),
            Vec::<&str>::new()
        );
    }
}
