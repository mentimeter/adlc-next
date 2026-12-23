//! Whether another file of the repository can include a test module file by path
//! (contract §6, "A test outside the change fails": the standalone test module).
//!
//! The check reads paths, not words: a source module with the same name as a test module
//! does not include the test module.

use std::path::{Component, Path, PathBuf};

/// Whether the Rust source `text` of `file` can include `own`, the absolute path of a
/// test module file whose module name is `module`. Every path is absolute. It can when:
///
/// - a `mod <module>;` declaration is in a file whose folder holds the folder of `own`.
///   An inline module can move the declaration into a subfolder, so any such folder counts;
/// - a `path = "…"` attribute, resolved against the folder of `file`, names `own` or a
///   folder that holds it, or ends in the file name of `own`. A value that is not a plain
///   literal, such as a raw string or one with a backslash, counts too;
/// - an `include!` with a literal path, resolved against the folder of `file`, names `own`;
/// - an `include!` has an argument that is not a literal path. The core cannot tell where it
///   points. The one exception is `concat!(env!("OUT_DIR"), "…")` with no `..` in the
///   literal: that file is in the build output folder. A build script can still write
///   code there that includes `own`; the core does not read generated code.
///
/// Only code counts: the rules skip comments and the text of string and character
/// literals, so fixture code inside a test string includes nothing.
pub(crate) fn rust_includes(file: &Path, text: &str, own: &Path, module: &str) -> bool {
    let Some(folder) = file.parent() else {
        return true;
    };
    let code = crate::test_imports::code_only(text);
    let declared = own
        .parent()
        .is_some_and(|own_folder| own_folder.starts_with(folder))
        && declares_module(&code, module);
    declared
        || path_values(&code, text, true).iter().any(|value| {
            let Some(value) = value else {
                return true;
            };
            let resolved = normalize(&folder.join(value));
            resolved == own
                || own.starts_with(&resolved)
                || Path::new(value).file_name() == own.file_name()
        })
        || includes(&code, text).iter().any(|include| match include {
            Include::Literal(value) => normalize(&folder.join(value)) == own,
            Include::BuildOutput => false,
            Include::Unknown => true,
        })
}

/// Like [`rust_includes`], but a path value counts only when it resolves to `own` (or a
/// folder that holds `own`), not when it merely ends in its file name. The core uses this to
/// follow an include to the exact file in another crate.
pub(crate) fn rust_includes_exact(file: &Path, text: &str, own: &Path, module: &str) -> bool {
    let Some(folder) = file.parent() else {
        return true;
    };
    let own = normalize(own);
    let code = crate::test_imports::code_only(text);
    let declared = own
        .parent()
        .is_some_and(|own_folder| own_folder.starts_with(folder))
        && declares_module(&code, module);
    let resolved = |value: &str| normalize(&folder.join(value));
    declared
        || path_values(&code, text, true)
            .iter()
            .any(|value| match value {
                Some(value) => {
                    let value = resolved(value);
                    value == own || own.starts_with(value)
                }
                None => true,
            })
        || includes(&code, text).iter().any(|include| match include {
            Include::Literal(value) => resolved(value) == own,
            Include::BuildOutput => false,
            Include::Unknown => true,
        })
}

/// Whether a `Cargo.toml` at `manifest` names `own` in a `path = "…"` entry. A `path`
/// whose value is not a plain string, such as a table or an array, names no file.
pub(crate) fn manifest_includes(manifest: &Path, text: &str, own: &Path) -> bool {
    let Some(folder) = manifest.parent() else {
        return true;
    };
    path_values(text, text, false)
        .iter()
        .flatten()
        .any(|value| normalize(&folder.join(value)) == own)
}

/// Whether the Rust source `text` of `file` has a `path = "…"` attribute or `include!` that
/// resolves to `dir` or a path inside `dir`, or an unknown `path` / `include!` value.
pub(crate) fn rust_reaches_dir(file: &Path, text: &str, dir: &Path) -> bool {
    let Some(folder) = file.parent() else {
        return true;
    };
    let code = crate::test_imports::code_only(text);
    path_values(&code, text, true)
        .iter()
        .any(|value| match value {
            Some(value) => normalize(&folder.join(value)).starts_with(dir),
            None => true,
        })
        || includes(&code, text).iter().any(|include| match include {
            Include::Literal(value) => normalize(&folder.join(value)).starts_with(dir),
            Include::BuildOutput => false,
            Include::Unknown => true,
        })
}

/// Whether a `Cargo.toml` at `manifest` names a `path = "…"` entry inside `dir`.
pub(crate) fn manifest_reaches_dir(manifest: &Path, text: &str, dir: &Path) -> bool {
    let Some(folder) = manifest.parent() else {
        return true;
    };
    path_values(text, text, false)
        .iter()
        .flatten()
        .any(|value| normalize(&folder.join(value)).starts_with(dir))
}

/// The `path` values of the target tables of a manifest, and its `build` script, as written.
/// Only the target tables count, and the keys before the first table, not the `path` of a
/// dependency. With `tests`, `[[test]]` paths count too; without it they do not.
fn target_path_values(text: &str, tests: bool) -> Vec<Option<String>> {
    let mut kept = String::new();
    let mut target = true;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('[') {
            let name: String = trimmed
                .split('#')
                .next()
                .unwrap_or("")
                .chars()
                .filter(|c| !c.is_whitespace() && !matches!(c, '[' | ']'))
                .collect();
            target = matches!(
                name.as_str(),
                "lib" | "bin" | "test" | "example" | "bench" | "package"
            ) && (tests || name != "test");
            continue;
        }
        if target {
            // A build script is a target too: read `build = "…"` as a path.
            match trimmed.strip_prefix("build") {
                Some(rest) if rest.trim_start().starts_with('=') => {
                    kept.push_str("path");
                    kept.push_str(rest);
                }
                _ => kept.push_str(line),
            }
            kept.push('\n');
        }
    }
    path_values(&kept, &kept, false)
        .into_iter()
        .map(|value| value.map(str::to_owned))
        .collect()
}

/// Whether the resolved path `path` is inside one of `folders`, or names one of `files`.
fn reaches_any(path: &Path, folders: &[PathBuf], files: &[PathBuf]) -> bool {
    folders
        .iter()
        .any(|folder| path == folder || path.starts_with(folder))
        || files.iter().any(|file| path == file)
}

/// The Rust files of the package in `folder`, without nested packages, hidden folders and
/// `target`. `None` when a folder cannot be read.
fn rust_files(folder: &Path) -> Option<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = std::fs::read_dir(&dir).ok()?;
        for entry in entries {
            let entry = entry.ok()?;
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let kind = entry.file_type().ok()?;
            if kind.is_dir() {
                let nested = path.join("Cargo.toml").exists();
                if !name.starts_with('.') && name != "target" && !nested {
                    pending.push(path);
                }
            } else if name.ends_with(".rs") {
                files.push(path);
            }
        }
    }
    Some(files)
}

/// Whether the Rust source `text` of `file` can compile or read one of `changed` or a file
/// inside one of `folders` (contract §11.1, "Rust changes"). A `path = "…"` attribute and an
/// `include!` count for both. An `include_str!` or `include_bytes!` counts only for a
/// changed file. A value that is not a plain literal counts too, except a file in the build
/// output folder. Every path is absolute.
fn rust_reaches_into(file: &Path, text: &str, folders: &[PathBuf], changed: &[PathBuf]) -> bool {
    let Some(base) = file.parent() else {
        return true;
    };
    let code = crate::test_imports::code_only(text);
    let names = |value: &str| reaches_any(&normalize(&base.join(value)), folders, changed);
    path_values(&code, text, true)
        .iter()
        .any(|value| value.is_none_or(names))
        || includes(&code, text).iter().any(|include| match include {
            Include::Literal(value) => names(value),
            Include::BuildOutput => false,
            Include::Unknown => true,
        })
        || ["include_str", "include_bytes"]
            .iter()
            .flat_map(|name| macro_calls(&code, text, name))
            .any(|include| match include {
                Include::Literal(value) => changed.contains(&normalize(&base.join(value))),
                Include::BuildOutput => false,
                Include::Unknown => true,
            })
}

/// Whether the `Cargo.toml` text `text` of the package in `folder` sets a target `path`, or
/// the `build` script, inside one of `folders` or at one of `changed`.
fn manifest_reaches_into(
    folder: &Path,
    text: &str,
    folders: &[PathBuf],
    changed: &[PathBuf],
) -> bool {
    target_path_values(text, true)
        .into_iter()
        .any(|value| match value {
            None => true,
            Some(value) => reaches_any(&normalize(&folder.join(value)), folders, changed),
        })
}

/// Whether the `Cargo.toml` text `text` of the package in `folder` sets a target `path`, or
/// the `build` script, to the file `file` or a folder that holds it. A value that is not a
/// plain literal counts.
pub(crate) fn manifest_targets_file(folder: &Path, text: &str, file: &Path) -> bool {
    let file = normalize(file);
    target_path_values(text, false)
        .into_iter()
        .any(|value| match value {
            None => true,
            Some(value) => {
                let resolved = normalize(&folder.join(value));
                resolved == file || file.starts_with(&resolved)
            }
        })
}

/// Whether the package in the absolute folder `folder` can compile or read a changed file or
/// a file inside one of `folders`: by its `Cargo.toml` file or by a Rust file in its folder.
/// Nested packages, hidden folders and `target` are skipped. A file that cannot be read
/// counts.
pub(crate) fn package_reaches(folder: &Path, folders: &[PathBuf], changed: &[PathBuf]) -> bool {
    let Ok(manifest) = std::fs::read_to_string(folder.join("Cargo.toml")) else {
        return true;
    };
    if manifest_reaches_into(folder, &manifest, folders, changed) {
        return true;
    }
    let Some(files) = rust_files(folder) else {
        return true;
    };
    for path in files {
        if std::fs::read_to_string(&path).map_or(true, |text| {
            rust_reaches_into(&path, &text, folders, changed)
        }) {
            return true;
        }
    }
    false
}

/// Whether a Rust file of the package in `folder` holds one of `signs`, such as
/// `CARGO_BIN_EXE_`. An unreadable file counts.
pub(crate) fn package_holds(folder: &Path, signs: &[String]) -> bool {
    let Some(files) = rust_files(folder) else {
        return true;
    };
    files.iter().any(|path| {
        std::fs::read_to_string(path).map_or(true, |text| {
            signs.iter().any(|sign| text.contains(sign.as_str()))
        })
    })
}

/// `path` without `.` parts, and with each `..` part taking away the part before it.
pub(crate) fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// The byte offsets just after each whole word `word` in `text`.
fn words<'a>(text: &'a str, word: &'a str) -> impl Iterator<Item = usize> + 'a {
    let bytes = text.as_bytes();
    text.match_indices(word).filter_map(move |(at, _)| {
        let end = at + word.len();
        let before = at.checked_sub(1).and_then(|index| bytes.get(index));
        (!before.is_some_and(|byte| is_word(*byte))
            && !bytes.get(end).is_some_and(|byte| is_word(*byte)))
        .then_some(end)
    })
}

/// Whether `text` holds `mod <module>;`, with any space between the parts.
fn declares_module(text: &str, module: &str) -> bool {
    words(text, "mod").any(|end| {
        let rest = text[end..].trim_start();
        let rest = rest.strip_prefix("r#").unwrap_or(rest);
        rest.strip_prefix(module).is_some_and(|after| {
            !after.as_bytes().first().is_some_and(|byte| is_word(*byte))
                && after.trim_start().starts_with(';')
        })
    })
}

/// A string literal in one of `quotes` at the start of `text`, after spaces, and the
/// text after it. A literal with an escape is no plain path.
fn literal<'a>(text: &'a str, quotes: &[char]) -> Option<(&'a str, &'a str)> {
    let text = text.trim_start();
    let quote = text.chars().next().filter(|c| quotes.contains(c))?;
    let rest = &text[1..];
    let end = rest.find(quote)?;
    let value = &rest[..end];
    (!value.contains('\\')).then(|| (value, &rest[end + 1..]))
}

/// The values of each `path = "…"` in `text`, or `None` for a value that is not a plain
/// literal, such as `r"…"` or a value with a backslash. TOML also allows `'…'`. `code`
/// is `text` with its comments and literal text blanked at the same byte offsets: the
/// core finds each `path` in `code` and reads its value from `text`. With `attribute`,
/// only a `path` right after `[`, `(` or `,` counts, as in `#[path = "…"]` or
/// `#[cfg_attr(…, path = "…")]`, and not a variable such as `let path = "…"`.
fn path_values<'a>(code: &str, text: &'a str, attribute: bool) -> Vec<Option<&'a str>> {
    words(code, "path")
        .filter(|end| {
            !attribute
                || code[..end - "path".len()]
                    .trim_end()
                    .ends_with(['[', '(', ','])
        })
        .filter_map(|end| {
            let at = after_spaces(code, end);
            code[at..].strip_prefix('=')?;
            // `path == x` compares; it sets no path.
            if code[at + 1..].starts_with('=') {
                return None;
            }
            Some(literal(&text[at + 1..], &['"', '\'']).map(|(value, _)| value))
        })
        .collect()
}

/// The offset of the first character after `at` in `code` that is not a space.
fn after_spaces(code: &str, at: usize) -> usize {
    code.len() - code[at..].trim_start().len()
}

enum Include<'a> {
    Literal(&'a str),
    BuildOutput,
    Unknown,
}

/// Each `include!` call in the code `code` of `text` (see [`path_values`]). Text such as
/// `include!` in prose, with no delimiter after the `!`, is no call.
fn includes<'a>(code: &str, text: &'a str) -> Vec<Include<'a>> {
    macro_calls(code, text, "include")
}

/// Each call of the macro `name` in the code `code` of `text`, as [`includes`] reads it.
fn macro_calls<'a>(code: &str, text: &'a str, name: &'a str) -> Vec<Include<'a>> {
    words(code, name)
        .filter_map(|end| {
            let bang = after_spaces(code, end);
            code[bang..].strip_prefix('!')?;
            let open = after_spaces(code, bang + 1);
            let close = match code[open..].chars().next()? {
                '(' => ')',
                '[' => ']',
                '{' => '}',
                _ => return None,
            };
            let inner = text[open + 1..].trim_start();
            if let Some((value, after)) = literal(inner, &['"'])
                && after.trim_start().starts_with(close)
            {
                return Some(Include::Literal(value));
            }
            let compact: String = inner.chars().filter(|c| !c.is_whitespace()).collect();
            let build_output = compact
                .strip_prefix("concat!(env!(\"OUT_DIR\"),")
                .and_then(|rest| literal(rest, &['"']))
                .is_some_and(|(value, after)| {
                    after.starts_with(&format!("){close}"))
                        && !Path::new(value)
                            .components()
                            .any(|part| part == Component::ParentDir)
                });
            Some(if build_output {
                Include::BuildOutput
            } else {
                Include::Unknown
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_includes_reads_paths_not_words() {
        let own = Path::new("/repo/crate/tests/it/doctor.rs");
        // (label, file, text, includes)
        let rows = [
            (
                "same-named source module",
                "/repo/crate/src/lib.rs",
                "pub mod doctor;\n",
                false,
            ),
            (
                "word in a comment",
                "/repo/crate/src/x.rs",
                "// doctor\nfn doctor() {}\n",
                false,
            ),
            (
                "declaration above",
                "/repo/crate/tests/other.rs",
                "mod it {\n    mod doctor ;\n}\n",
                true,
            ),
            (
                "other module",
                "/repo/crate/tests/other.rs",
                "mod doctors;\n",
                false,
            ),
            (
                "path attribute",
                "/repo/crate/examples/a.rs",
                "#[path = \"../tests/it/doctor.rs\"]\nmod alias;\n",
                true,
            ),
            (
                "path to the folder",
                "/repo/crate/tests/b.rs",
                "#[path = \"it\"]\nmod inner {\n    mod doctor;\n}\n",
                true,
            ),
            (
                "path in cfg_attr",
                "/repo/x/src/a.rs",
                "#[cfg_attr(test, path = \"y/doctor.rs\")]\nmod a;\n",
                true,
            ),
            (
                "path elsewhere",
                "/repo/crate/src/a.rs",
                "#[path = \"gen/other.rs\"]\nmod a;\n",
                false,
            ),
            (
                "path variable",
                "/repo/crate/tests/x.rs",
                "let path = \"it/doctor.rs\";\n",
                false,
            ),
            (
                "literal include",
                "/repo/crate/src/a.rs",
                "include!(\"../tests/it/doctor.rs\");\n",
                true,
            ),
            (
                "literal include elsewhere",
                "/repo/crate/src/a.rs",
                "include!(\"parts.rs\");\n",
                false,
            ),
            (
                "include of the build output",
                "/repo/crate/src/a.rs",
                "include!(concat!(env!(\"OUT_DIR\"), \"/gen.rs\"));\n",
                false,
            ),
            (
                "include that leaves the build output",
                "/repo/crate/src/a.rs",
                "include!(concat!(env!(\"OUT_DIR\"), \"/../../../../tests/it/doctor.rs\"));\n",
                true,
            ),
            (
                "raw string path",
                "/repo/crate/src/a.rs",
                "#[path = r\"../tests/it/doctor.rs\"]\nmod a;\n",
                true,
            ),
            (
                "path with a backslash",
                "/repo/crate/src/a.rs",
                "#[path = \"..\\\\tests\\\\it\\\\doctor.rs\"]\nmod a;\n",
                true,
            ),
            (
                "path comparison",
                "/repo/crate/src/a.rs",
                "fn f(path: &str) -> bool {\n    g(path == \"x\")\n}\n",
                false,
            ),
            (
                "include in a string",
                "/repo/crate/src/a.rs",
                "const FIXTURE: &str = \"include!(\\\"tests.rs\\\");\";\n",
                false,
            ),
            (
                "path attribute in a raw string",
                "/repo/crate/src/a.rs",
                "const FIXTURE: &str = r#\"#[path = \"../tests/it/doctor.rs\"] mod x;\"#;\n",
                false,
            ),
            (
                "include and path in comments",
                "/repo/crate/src/a.rs",
                "// include!(env!(\"X\"));\n/* #[path = r\"doctor.rs\"] mod doctor; */\nfn a() {}\n",
                false,
            ),
            (
                "char literals and lifetimes",
                "/repo/crate/src/a.rs",
                "fn a<'a>(x: &'a str) -> char { '\"' }\ninclude!(\"../tests/it/doctor.rs\");\n",
                true,
            ),
            (
                "include of an unknown path",
                "/repo/crate/src/a.rs",
                "include!(concat!(env!(\"HOME\"), \"/gen.rs\"));\n",
                true,
            ),
            (
                "include with an escape",
                "/repo/crate/src/a.rs",
                "include!(\"a\\\\b.rs\");\n",
                true,
            ),
            (
                "include in prose",
                "/repo/crate/src/a.rs",
                "// The macro include! reads a file.\n",
                false,
            ),
        ];
        for (label, file, text, expected) in rows {
            assert_eq!(
                rust_includes(Path::new(file), text, own, "doctor"),
                expected,
                "{label}"
            );
        }
        // (label, manifest, text, includes)
        let manifests = [
            (
                "bin path",
                "/repo/other/Cargo.toml",
                "[[bin]]\nname = \"x\"\npath = \"../crate/tests/it/doctor.rs\"\n",
                true,
            ),
            (
                "path table in metadata",
                "/repo/Cargo.toml",
                "[package.metadata.x]\npath = { dir = \"crate\" }\nitems = [\"a\"]\n",
                false,
            ),
            (
                "crate dependency",
                "/repo/Cargo.toml",
                "[dependencies]\ncrate = { path = \"crate\" }\n",
                false,
            ),
        ];
        for (label, manifest, text, expected) in manifests {
            assert_eq!(
                manifest_includes(Path::new(manifest), text, own),
                expected,
                "{label}"
            );
        }
    }
}
