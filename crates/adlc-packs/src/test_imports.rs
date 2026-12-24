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
pub(crate) fn uses(code: &str, bytes: &[u8], test: &str) -> bool {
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
    // In Rust, the text without comments and string text, for the `#[cfg(test)]` rules.
    let rust = code.ends_with(".rs");
    let code_text = if rust {
        code_only(&text)
    } else {
        String::new()
    };
    let code_lines: Vec<&str> = code_text.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        if !IMPORT_WORDS.iter().any(|word| line.contains(word)) {
            continue;
        }
        // A line of an inline test module, or under `#[cfg(test)]`, is for tests only.
        let at = line.as_ptr() as usize - text.as_ptr() as usize;
        if spans.iter().any(|span| span.contains(&at))
            || (rust && code_lines.len() == lines.len() && tests_only(&code_lines, index))
        {
            continue;
        }
        let statement = statement(&lines, index);
        for quoted in quoted(&statement) {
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

/// Whether line `index` of the Rust text `lines`, without comments and string text, is an
/// attribute line in a group of attribute lines that holds `#[cfg(test)]`, such as
/// `#[path = "…"]` under `#[cfg(test)]`. A group can hold blank lines, so comment lines in it
/// do not count. A line with other code ends the group.
fn tests_only(lines: &[&str], index: usize) -> bool {
    fn group(line: &&&str) -> bool {
        line.trim().is_empty() || attribute_line(line).is_some()
    }
    fn marked(line: &&str) -> bool {
        attribute_line(line).is_some_and(|attributes| attributes.iter().any(|a| a == MARKER))
    }
    attribute_line(lines[index]).is_some()
        && (lines[..=index].iter().rev().take_while(group).any(marked)
            || lines[index..].iter().take_while(group).any(marked))
}

/// The attribute that marks Rust code for tests only, without whitespace.
const MARKER: &str = "#[cfg(test)]";

/// The Rust source `bytes` of `path` without its inline test modules and the attribute lines
/// that mark test-only code, replaced by spaces at the same positions. Text that still reaches
/// a changed file reaches it from code outside tests.
pub(crate) fn without_test_code(path: &str, bytes: &[u8]) -> String {
    if !has_cfg_test(bytes) {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let text = String::from_utf8_lossy(bytes);
    let mut out = bytes.to_vec();
    let mut blank = |range: Range<usize>| {
        for byte in &mut out[range] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    };
    for span in test_spans(path, bytes) {
        blank(span);
    }
    let code = code_only(&text);
    let lines: Vec<&str> = code.lines().collect();
    let mut offset = 0usize;
    for (index, line) in text.lines().enumerate() {
        let len = line.len();
        if index < lines.len() && tests_only(&lines, index) {
            blank(offset..offset + len);
        }
        offset += len + 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether `bytes` can hold the marker `#[cfg(test)]`, with or without spaces between its
/// characters. Without it, no test module span and no test-only line exists.
fn has_cfg_test(bytes: &[u8]) -> bool {
    const MARKER: &[u8] = b"#[cfg(test)]";
    let mut at = 0;
    for &byte in bytes {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == MARKER[at] {
            at += 1;
            if at == MARKER.len() {
                return true;
            }
        } else {
            at = usize::from(byte == MARKER[0]);
        }
    }
    false
}

/// The attributes at the start of the Rust text `text`, each without whitespace, and the text
/// after them. An attribute that does not end on the text ends the list.
fn leading_attributes(text: &str) -> (Vec<String>, &str) {
    let mut found = Vec::new();
    let mut rest = text.trim_start();
    while rest.starts_with("#[") {
        let mut depth = 0usize;
        let mut end = None;
        for (at, c) in rest.char_indices() {
            match c {
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(at + 1);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(end) = end else {
            break;
        };
        found.push(rest[..end].chars().filter(|c| !c.is_whitespace()).collect());
        rest = rest[end..].trim_start();
    }
    (found, rest)
}

/// The attributes of a line that holds only whole attributes, each without whitespace.
fn attribute_line(line: &str) -> Option<Vec<String>> {
    let (attributes, rest) = leading_attributes(line);
    (!attributes.is_empty() && rest.trim().is_empty()).then_some(attributes)
}

/// The Rust text `text` with each comment and the text of each string or character literal
/// replaced by spaces. Line breaks stay, so line and byte positions stay. A comment or a
/// literal that does not end runs to the end of the text.
pub(crate) fn code_only(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = bytes.to_vec();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let blank = |out: &mut Vec<u8>, range: Range<usize>| {
        for b in &mut out[range] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    };
    let mut at = 0;
    while at < bytes.len() {
        let rest = &bytes[at..];
        if rest.starts_with(b"//") {
            let end = rest
                .iter()
                .position(|&b| b == b'\n')
                .map_or(bytes.len(), |n| at + n);
            blank(&mut out, at..end);
            at = end;
        } else if rest.starts_with(b"/*") {
            let mut depth = 0usize;
            let mut end = at;
            while end < bytes.len() {
                if bytes[end..].starts_with(b"/*") {
                    depth += 1;
                    end += 2;
                } else if bytes[end..].starts_with(b"*/") {
                    depth -= 1;
                    end += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    end += 1;
                }
            }
            let end = end.min(bytes.len());
            blank(&mut out, at..end);
            at = end;
        } else if bytes[at] == b'r'
            && (at == 0
                || !word(bytes[at - 1])
                || (bytes[at - 1] == b'b' && (at < 2 || !word(bytes[at - 2]))))
            && let Some(hashes) = rest[1..].iter().position(|&b| b != b'#')
            && rest.get(1 + hashes) == Some(&b'"')
        {
            // A raw string: `r"…"`, `r#"…"#` and so on.
            let close: Vec<u8> = std::iter::once(b'"')
                .chain(std::iter::repeat_n(b'#', hashes))
                .collect();
            let start = at + hashes + 2;
            let end = bytes[start..]
                .windows(close.len())
                .position(|window| window == close.as_slice())
                .map_or(bytes.len(), |n| start + n);
            blank(&mut out, start..end);
            at = (end + close.len()).min(bytes.len());
        } else if bytes[at] == b'"' {
            let mut end = at + 1;
            while end < bytes.len() && bytes[end] != b'"' {
                end += if bytes[end] == b'\\' { 2 } else { 1 };
            }
            let end = end.min(bytes.len());
            blank(&mut out, at + 1..end);
            at = end + 1;
        } else if bytes[at] == b'\'' {
            // A character literal, not a lifetime or a label: an escape, or one character and
            // then a quote.
            let after = &text[at + 1..];
            let mut chars = after.char_indices();
            let literal = match chars.next() {
                Some((_, '\\')) => after
                    .char_indices()
                    .skip(2)
                    .find(|(_, c)| *c == '\'')
                    .map(|(n, _)| at + 1 + n),
                Some((_, c)) if c != '\'' && c != '\n' => chars
                    .next()
                    .filter(|(_, next)| *next == '\'')
                    .map(|(n, _)| at + 1 + n),
                _ => None,
            };
            match literal {
                Some(end) => {
                    blank(&mut out, at + 1..end);
                    at = end + 1;
                }
                None => at += 1,
            }
        } else {
            at += 1;
        }
    }
    // Only ASCII bytes became spaces, and each byte of a multi-byte character inside a comment
    // or a literal did, so the text stays UTF-8 when the input was.
    String::from_utf8(out).unwrap_or_default()
}

/// The statement that starts on line `index`: the line, with each next line joined while a
/// bracket is open or the text ends with an import word, up to [`STATEMENT_LINES`] lines. So
/// `require(` with the path on the next line is one statement.
fn statement(lines: &[&str], index: usize) -> String {
    let mut joined = lines[index].to_string();
    for next in lines.iter().skip(index + 1).take(STATEMENT_LINES - 1) {
        let open = depth(&joined) > 0;
        let trimmed = joined.trim_end();
        let word = IMPORT_WORDS.iter().any(|word| trimmed.ends_with(word));
        if !open && !word {
            break;
        }
        joined.push(' ');
        joined.push_str(next);
    }
    joined
}

/// The most lines that one import statement joins.
const STATEMENT_LINES: usize = 10;

/// The count of open brackets in `text` minus the closed ones, outside quoted text.
fn depth(text: &str) -> i64 {
    let mut depth = 0i64;
    let mut quote = None;
    for c in text.chars() {
        match (quote, c) {
            (Some(open), c) if c == open => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'' | '`') => quote = Some(c),
            (None, '(' | '[' | '{') => depth += 1,
            (None, ')' | ']' | '}') => depth -= 1,
            _ => {}
        }
    }
    depth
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

/// Whether the Rust text `text` is empty or only a visibility, such as `pub(crate)`.
fn visibility(text: &str) -> bool {
    let text = text.trim();
    let Some(scope) = text.strip_prefix("pub") else {
        return text.is_empty();
    };
    let scope = scope.trim();
    scope.is_empty()
        || (scope.starts_with('(') && scope.ends_with(')') && scope.matches(')').count() == 1)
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
    // The `#[cfg(test)]` rules read the text without comments and string text. The search for
    // the declaration reads the whole text, so a declaration that only looks like one counts.
    let code_text = code_only(text);
    text.match_indices(&needle).any(|(at, _)| {
        let before = at.checked_sub(1).map(|i| text.as_bytes()[i]);
        let after = text[at + needle.len()..].trim_start();
        if before.is_some_and(word) || !after.starts_with(';') {
            return false;
        }
        if spans.iter().any(|span| span.contains(&at)) {
            return false;
        }
        if code_text.len() != text.len() {
            return true;
        }
        // The attributes right before the declaration: the start of its line, which may hold
        // only attributes and a visibility, and the attribute lines above it. Blank lines and
        // comment lines between them do not count. A line with other code ends them.
        let line_start = code_text[..at].rfind('\n').map_or(0, |i| i + 1);
        let (mut attributes, rest) = leading_attributes(&code_text[line_start..at]);
        if !visibility(rest) {
            return true;
        }
        for line in code_text[..line_start].lines().rev() {
            if line.trim().is_empty() {
                continue;
            }
            let Some(more) = attribute_line(line) else {
                break;
            };
            attributes.extend(more);
        }
        !attributes.iter().any(|attribute| attribute == MARKER)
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
    fn a_marker_in_a_comment_or_a_string_does_not_make_a_line_for_tests_only() {
        let test = "src/store/tests.rs";
        for text in [
            "// #[cfg(test)]\nmod tests;\n",
            "//#[cfg(test)]\npub mod tests;\n",
            "/// #[cfg(test)]\nmod tests;\n",
            "/* #[cfg(test)] */\nmod tests;\n",
            "/* #[cfg(test)] */ mod tests;\n",
            "/*\n#[cfg(test)]\n// */\nmod tests;\n",
            "/* /* nested */\n#[cfg(test)]\n*/\nmod tests;\n",
            "#[allow(unused)] // #[cfg(test)]\nmod tests;\n",
            "const S: &str = \"\n#[cfg(test)]\";\nmod tests;\n",
            "const S: &str = r#\"\n#[cfg(test)]\"#;\nmod tests;\n",
            "#[cfg(test)] fn helper() {}\nmod tests;\n",
            "#[cfg(test)] pub fn helper() {} mod tests;\n",
            "#[cfg(test)]\nfn helper() {}\nmod tests;\n",
            "// #[cfg(test)]\n#[path = \"tests.rs\"]\nmod logic;\n",
            "/* #[cfg(test)] */\n#[path = \"tests.rs\"]\nmod logic;\n",
            "#[cfg(test)]\nfn helper() {}\n#[path = \"tests.rs\"]\nmod logic;\n",
            "const S: &str = \"\n#[cfg(test)]\";\n#[path = \"tests.rs\"]\nmod logic;\n",
        ] {
            assert!(uses("src/store/mod.rs", text.as_bytes(), test), "{text}");
        }
        for text in [
            "#[cfg(test)] // the cases\nmod tests;\n",
            "#[cfg(test)]\n\n// The cases.\nmod tests;\n",
            "#[cfg(test)]\n/* The cases. */\npub(crate) mod tests;\n",
            "const C: char = '\"';\n#[cfg(test)]\nmod tests;\n",
            "fn a<'a>(x: &'a str) {}\n#[cfg(test)]\nmod tests;\n",
            "/// Docs.\n#[cfg(test)]\n/// More.\n#[path = \"tests.rs\"]\nmod unit;\n",
            "#[path = \"tests.rs\"]\n// The cases.\n#[cfg(test)]\nmod unit;\n",
        ] {
            assert!(!uses("src/store/mod.rs", text.as_bytes(), test), "{text}");
        }
    }

    #[test]
    fn an_import_with_its_path_on_the_next_line_is_found() {
        let test = "src/__tests__/impl.ts";
        for text in [
            "const m = require(\n  './__tests__/impl'\n);",
            "const m = require(\n\n  // the helpers\n  './__tests__/impl',\n);",
            "import\n  './__tests__/impl';",
            "export { run } from\n  './__tests__/impl';",
            "const m = await import(\n  `./__tests__/impl`\n);",
        ] {
            assert!(uses("src/index.ts", text.as_bytes(), test), "{text}");
        }
        for text in [
            "const m = require('./impl');\nconst p = './__tests__/impl';",
            "import { run } from './impl'\nconst p = './__tests__/impl';",
        ] {
            assert!(!uses("src/index.ts", text.as_bytes(), test), "{text}");
        }
        // A `#[path]` attribute that spans lines is found too.
        assert!(uses(
            "src/store/mod.rs",
            b"#[path =\n    \"tests.rs\"]\nmod logic;\n",
            "src/store/tests.rs"
        ));
    }

    #[test]
    fn code_only_keeps_code_and_line_breaks() {
        let text = "a // b\n/* c\n /* d */ e */ f \"g\\\"h\" r#\"i\"# 'j' '\\'' 'k: x<'l>\n";
        let code = code_only(text);
        assert_eq!(code.len(), text.len());
        assert_eq!(code.lines().count(), text.lines().count());
        for gone in ["b", "c", "d", "e", "g", "h", "i", "j"] {
            assert!(!code.contains(gone), "{gone}: {code}");
        }
        for kept in ["a", "f", "'k", "'l", "x"] {
            assert!(code.contains(kept), "{kept}: {code}");
        }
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
