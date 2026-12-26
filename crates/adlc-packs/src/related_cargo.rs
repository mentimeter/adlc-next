//! Conservative nextest selection for changed integration tests.
use std::path::{Component, Path};

use crate::test_targets::{manifest_package, module_of, target_of};

/// Select changed integration targets or standalone modules without changing Cargo's
/// package or feature selection. Each command has one package/target filterset.
///
/// The caller runs the commands at `top` and must check execution evidence separately.
/// A returned command does not prove that a test exists, ran, or passed. Nextest may
/// still build unrelated binaries before applying its filterset.
pub fn nextest_targets(top: &Path, command: &str, files: &[String]) -> Option<Vec<String>> {
    if files.is_empty() || command.chars().any(|c| c.is_control() && c != '\t') {
        return None;
    }
    let selection = parse_nextest_selection(command)?;
    let root = read_file(top, "Cargo.toml")?;
    let mut groups: Vec<Group> = Vec::new();
    for file in files {
        // Check every path component before consulting the target helpers, which follow paths.
        read_file(top, file)?;
        let (dir, target, module) = if let Some((dir, target)) = target_of(file) {
            (dir, target, None)
        } else {
            let (dir, target, module) = module_of(top, file)?;
            let main = format!(
                "{dir_prefix}tests/{target}/main.rs",
                dir_prefix = prefix(dir)
            );
            let text = read_file(top, &main)?;
            let folder = top.join(dir).join("tests").join(&target);
            if !plain_module_root(&text) || !isolated_module(&folder, &module) {
                return None;
            }
            (dir, target, Some(module))
        };
        let manifest = if dir.is_empty() {
            root.clone()
        } else {
            read_file(top, &format!("{dir}/Cargo.toml"))?
        };
        let package = package(&manifest)?;
        if !member(top, dir, &manifest, &root) || !selection.covers(dir, &package, &root) {
            return None;
        }
        // Cargo cannot unambiguously auto-discover both forms under one target name.
        let single = format!("{}tests/{target}.rs", prefix(dir));
        let nested = format!("{}tests/{target}/main.rs", prefix(dir));
        let single_exists = top.join(&single).exists();
        let nested_exists = top.join(&nested).exists();
        if single_exists == nested_exists {
            return None;
        }
        if single_exists {
            read_file(top, &single)?;
        } else {
            read_file(top, &nested)?;
        }
        let index = groups
            .iter()
            .position(|group| group.package == package && group.target == target);
        let group = match index {
            Some(index) => &mut groups[index],
            None => {
                groups.push(Group {
                    package,
                    target,
                    whole: false,
                    modules: Vec::new(),
                });
                groups.last_mut()?
            }
        };
        if let Some(module) = module {
            if !group.modules.contains(&module) {
                group.modules.push(module);
            }
        } else {
            group.whole = true;
        }
    }
    groups
        .into_iter()
        .map(|group| {
            let mut filter = format!(
                "package(={}) & kind(=test) & binary(={})",
                group.package, group.target
            );
            if !group.whole {
                let modules = group
                    .modules
                    .iter()
                    .map(|module| format!("test(/^{module}::/)"))
                    .collect::<Vec<_>>()
                    .join(" | ");
                filter.push_str(&format!(" & ({modules})"));
            }
            let result = format!("{} -E '{filter}'", command.trim_end());
            crate::command::parse(&result).ok()?;
            Some(result)
        })
        .collect()
}

/// The packages and workspace flag that a nextest command selects, when the command uses
/// only the options that nextest narrowing knows.
pub(crate) fn nextest_command_selection(command: &str) -> Option<(Vec<String>, bool)> {
    let selection = parse_nextest_selection(command)?;
    Some((selection.packages, selection.workspace))
}

struct OwnedSelection {
    packages: Vec<String>,
    workspace: bool,
}

impl OwnedSelection {
    fn covers(&self, dir: &str, package: &str, root: &str) -> bool {
        if self.workspace {
            true
        } else if !self.packages.is_empty() {
            self.packages.iter().any(|selected| selected == package)
        } else {
            dir.is_empty() && !root.contains("default-members")
        }
    }
}

fn parse_nextest_selection(command: &str) -> Option<OwnedSelection> {
    let words = crate::command::parse(command).ok()?;
    let start = words.iter().position(|word| !word.assignment_ok)?;
    if words[..start].iter().any(|word| {
        word.text
            .split_once('=')
            .is_some_and(|(name, _)| name.eq_ignore_ascii_case("CARGO_ALIAS_NEXTEST"))
    }) {
        return None;
    }
    let program = words.get(start)?;
    if !std::path::Path::new(&program.text)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| matches!(name, "cargo" | "cargo.exe"))
    {
        return None;
    }
    let mut at = start + 1;
    if words
        .get(at)
        .is_some_and(|word| !word.assignment_ok && word.text.starts_with('+'))
    {
        if !words[at].text.strip_prefix('+').is_some_and(safe_word) {
            return None;
        }
        at += 1;
    }
    if words.get(at).is_none_or(|word| word.text != "nextest")
        || words.get(at + 1).is_none_or(|word| word.text != "run")
    {
        return None;
    }
    at += 2;
    let args: Vec<&str> = words[at..].iter().map(|word| word.text.as_str()).collect();
    let args = args.as_slice();
    let selection = selection(args)?;
    Some(OwnedSelection {
        packages: selection.packages.into_iter().map(str::to_owned).collect(),
        workspace: selection.workspace,
    })
}

struct Group {
    package: String,
    target: String,
    whole: bool,
    modules: Vec<String>,
}

struct Selection<'a> {
    packages: Vec<&'a str>,
    workspace: bool,
}

fn selection<'a>(args: &[&'a str]) -> Option<Selection<'a>> {
    let mut packages = Vec::new();
    let mut workspace = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i];
        let (key, inline) = arg
            .split_once('=')
            .map_or((arg, None), |(k, v)| (k, Some(v)));
        match key {
            "--workspace" | "--all" if inline.is_none() => workspace = true,
            "--offline"
            | "--locked"
            | "--frozen"
            | "--all-features"
            | "--no-default-features"
            | "--release"
            | "-r"
            | "--fail-fast"
            | "--no-fail-fast"
            | "--no-capture"
            | "--no-pager"
            | "--no-output-indent"
            | "--no-input-handler"
            | "--override-version-check"
            | "--cargo-quiet"
            | "--cargo-verbose"
            | "--ignore-rust-version"
            | "--future-incompat-report"
            | "-v"
            | "--verbose"
                if inline.is_none() => {}
            "-p"
            | "--package"
            | "-F"
            | "--features"
            | "--build-jobs"
            | "--cargo-profile"
            | "--target"
            | "--target-dir"
            | "-j"
            | "--test-threads"
            | "--jobs"
            | "--retries"
            | "--flaky-result"
            | "--max-fail"
            | "--no-tests"
            | "--color"
            | "--failure-output"
            | "--success-output"
            | "--status-level"
            | "--final-status-level"
            | "--show-progress"
            | "--max-progress-running"
            | "--cargo-message-format"
            | "--config-file"
            | "--user-config-file"
            | "--tool-config-file"
            | "-P"
            | "--profile" => {
                let value = match inline {
                    Some(value) => value,
                    None => {
                        i += 1;
                        *args.get(i)?
                    }
                };
                if !safe_value(value) {
                    return None;
                }
                if matches!(key, "-p" | "--package") {
                    if !safe_word(value) {
                        return None;
                    }
                    packages.push(value);
                }
            }
            _ if inline.is_none() && arg.starts_with("-p") && arg.len() > 2 => {
                let package = &arg[2..];
                if !safe_word(package) {
                    return None;
                }
                packages.push(package);
            }
            _ => return None,
        }
        i += 1;
    }
    if workspace && !packages.is_empty() {
        return None;
    }
    Some(Selection {
        packages,
        workspace,
    })
}

fn safe_word(word: &str) -> bool {
    !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
fn safe_value(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && value.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'_' | b'-' | b'.' | b'/' | b':' | b',' | b'+' | b'@' | b' '
                )
        })
}
fn prefix(dir: &str) -> String {
    if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    }
}

// Do not follow a symlink in a supplied path, manifest, or target entry point.
fn read_file(top: &Path, file: &str) -> Option<String> {
    let path = Path::new(file);
    let mut current = top.to_path_buf();
    for part in path.components() {
        let Component::Normal(part) = part else {
            return None;
        };
        current.push(part);
        if std::fs::symlink_metadata(&current)
            .ok()?
            .file_type()
            .is_symlink()
        {
            return None;
        }
    }
    if !current.is_file()
        || file.contains('\\')
        || file
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
    {
        return None;
    }
    std::fs::read_to_string(current).ok()
}

// Refuse TOML shapes we cannot check without a TOML parser. In particular, a
// quoted or spaced [[test]], an inline test array, and dotted autotests keys
// must not escape the check.
fn package(text: &str) -> Option<String> {
    if ["\"\"\"", "'''", "\\", "autotests"]
        .iter()
        .any(|part| text.contains(part))
    {
        return None;
    }
    for raw in text.lines() {
        let line = raw.split('#').next()?.trim();
        let compact: String = line
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '"' && *c != '\'')
            .collect();
        if compact.starts_with("[[test]]")
            || compact.starts_with("test=")
            || compact.starts_with("test.")
        {
            return None;
        }
    }
    let name = manifest_package(text)?;
    if !safe_word(&name) {
        return None;
    }
    let exact = format!("name = \"{name}\"");
    let mut in_package = false;
    let mut names = 0;
    for raw in text.lines() {
        let line = raw.split('#').next()?.trim();
        if line.starts_with('[') {
            in_package = line == "[package]";
        }
        if in_package
            && line
                .split_once('=')
                .is_some_and(|(key, _)| key.trim() == "name")
        {
            if line != exact {
                return None;
            }
            names += 1;
        }
    }
    (names == 1).then_some(name)
}

// Other modules must not refer to this name, including grouped imports. Macros
// and nontrivial attributes can hide a reference, so refuse them too. This is
// intentionally stricter than the general-purpose module_of check.
fn isolated_module(root: &Path, module: &str) -> bool {
    let mut pending = vec![root.to_path_buf()];
    let mut count = 0;
    let own = root.join(format!("{module}.rs"));
    let main = root.join("main.rs");
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                return false;
            };
            let Ok(kind) = entry.file_type() else {
                return false;
            };
            let path = entry.path();
            count += 1;
            if count > 2048 || kind.is_symlink() {
                return false;
            }
            if kind.is_dir() {
                pending.push(path);
            } else if path != own && path != main && path.extension().is_some_and(|ext| ext == "rs")
            {
                let Ok(text) = std::fs::read_to_string(path) else {
                    return false;
                };
                let text = text
                    .replace("#[test]", "")
                    .replace("#[ignore]", "")
                    .replace("#[should_panic]", "");
                if text.contains(['!', '#'])
                    || text
                        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                        .any(|word| word == module)
                {
                    return false;
                }
            }
        }
    }
    true
}

// A minimal workspace proof: one literal, single-line members array; no excludes.
fn member(top: &Path, dir: &str, manifest: &str, root: &str) -> bool {
    if dir.is_empty() {
        return true;
    }
    if ["\"\"\"", "'''", "\\", "exclude"]
        .iter()
        .any(|part| root.contains(part))
        || manifest.lines().any(|line| {
            let compact: String = line
                .chars()
                .filter(|c| !c.is_whitespace() && *c != '"' && *c != '\'')
                .collect();
            compact.starts_with("[workspace]")
                || compact.starts_with("workspace=")
                || compact.starts_with("package.workspace=")
        })
    {
        return false;
    }
    let parts: Vec<&str> = dir.split('/').collect();
    for end in 1..parts.len() {
        if top.join(parts[..end].join("/")).join("Cargo.toml").exists() {
            return false;
        }
    }
    let mut workspace = false;
    let mut found = false;
    for raw in root.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.starts_with('[') {
            workspace = line == "[workspace]";
            continue;
        }
        if workspace
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == "members"
        {
            if found {
                return false;
            }
            found = true;
            let Some(array) = value
                .trim()
                .strip_prefix('[')
                .and_then(|v| v.strip_suffix(']'))
            else {
                return false;
            };
            let mut includes = false;
            for item in array.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let Some(item) = item.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
                    return false;
                };
                if member_matches(item, dir) {
                    includes = true;
                }
            }
            if !includes {
                return false;
            }
        }
    }
    found
}

/// Whether workspace member pattern `pattern` names folder `dir`. Each part is a plain
/// name or `*`, which matches any non-empty part. Any other glob character refuses, so the
/// proof stays conservative.
fn member_matches(pattern: &str, dir: &str) -> bool {
    let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
    let pattern = pattern.trim_end_matches('/');
    if pattern == dir {
        return true;
    }
    if pattern.contains(['?', '[', ']', '{', '}', '\\']) || pattern.contains("**") {
        return false;
    }
    let pattern: Vec<&str> = pattern.split('/').collect();
    let dir: Vec<&str> = dir.split('/').collect();
    pattern.len() == dir.len()
        && pattern
            .iter()
            .zip(&dir)
            .all(|(part, name)| *part == "*" || (part == name))
        && !dir.iter().any(|part| part.is_empty())
}

// Limit module proofs to simple, top-level declarations. This avoids treating text
// inside a comment, string, inline module, or attributed declaration as a module.
fn plain_module_root(text: &str) -> bool {
    text.lines().all(|line| {
        let line = line.trim();
        line.is_empty()
            || line.starts_with("//")
            || line
                .strip_prefix("mod ")
                .and_then(|s| s.strip_suffix(';'))
                .is_some_and(|name| safe_word(name) && !name.contains('-'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> adlc_conformance::fixture::Scratch {
        let top = adlc_conformance::fixture::Scratch::temp("related-cargo");
        for (file, text) in [
            (
                "Cargo.toml",
                "[workspace]\nmembers = [\"a\", \"b\", \"custom\"]\n",
            ),
            (
                "a/Cargo.toml",
                "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\n",
            ),
            (
                "b/Cargo.toml",
                "[package]\nname = \"beta\"\nversion = \"0.1.0\"\n",
            ),
            (
                "custom/Cargo.toml",
                "[package]\nname = \"custom\"\n[[ test ]]\nname = \"one\"\n",
            ),
            ("a/tests/one.rs", "#[test] fn one() {}\n"),
            ("b/tests/one.rs", "#[test] fn one() {}\n"),
            ("b/tests/two.rs", "#[test] fn two() {}\n"),
            ("custom/tests/one.rs", "#[test] fn one() {}\n"),
            ("a/tests/it/main.rs", "mod red;\nmod blue;\n"),
            ("a/tests/it/red.rs", "#[test] fn red() {}\n"),
            ("a/tests/it/blue.rs", "#[test] fn blue() {}\n"),
        ] {
            let path = top.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        top
    }

    #[test]
    fn nextest_selection_is_targeted_or_refused() {
        for (pattern, dir, expected) in [
            ("crates/*", "crates/app", true),
            ("crates/*", "crates/app/inner", false),
            ("crates/*", "tests/app", false),
            ("crates/**", "crates/app", false),
            ("crates/[a-z]*", "crates/app", false),
            ("./crates/app", "crates/app", true),
        ] {
            assert_eq!(member_matches(pattern, dir), expected, "{pattern} {dir}");
        }
        let top = fixture();
        let one = "a/tests/one.rs";
        let two = "b/tests/two.rs";
        let same = "b/tests/one.rs";
        let red = "a/tests/it/red.rs";
        let blue = "a/tests/it/blue.rs";
        let base = "cargo nextest run --workspace";
        for (command, files, expected) in [
            (
                base,
                vec![one],
                Some(vec![
                    "cargo nextest run --workspace -E 'package(=alpha) & kind(=test) & binary(=one)'",
                ]),
            ),
            (
                base,
                vec![one, same, two],
                Some(vec![
                    "cargo nextest run --workspace -E 'package(=alpha) & kind(=test) & binary(=one)'",
                    "cargo nextest run --workspace -E 'package(=beta) & kind(=test) & binary(=one)'",
                    "cargo nextest run --workspace -E 'package(=beta) & kind(=test) & binary(=two)'",
                ]),
            ),
            (
                base,
                vec![red, blue, red],
                Some(vec![
                    "cargo nextest run --workspace -E 'package(=alpha) & kind(=test) & binary(=it) & (test(/^red::/) | test(/^blue::/))'",
                ]),
            ),
            (
                base,
                vec![red, "a/tests/it/main.rs"],
                Some(vec![
                    "cargo nextest run --workspace -E 'package(=alpha) & kind(=test) & binary(=it)'",
                ]),
            ),
            (
                "MODE=fast cargo +stable nextest run --package alpha --features 'red blue' --no-default-features --profile ci --offline",
                vec![red],
                Some(vec![
                    "MODE=fast cargo +stable nextest run --package alpha --features 'red blue' --no-default-features --profile ci --offline -E 'package(=alpha) & kind(=test) & binary(=it) & (test(/^red::/))'",
                ]),
            ),
            (
                "cargo nextest run -palpha --features=red,blue -j 2",
                vec![one],
                Some(vec![
                    "cargo nextest run -palpha --features=red,blue -j 2 -E 'package(=alpha) & kind(=test) & binary(=one)'",
                ]),
            ),
            ("cargo nextest run -p beta", vec![one], None),
            ("cargo nextest run", vec![one], None),
            (base, vec![], None),
            (base, vec!["custom/tests/one.rs"], None),
            (base, vec!["a/tests/missing.rs"], None),
            (base, vec!["a/tests/../tests/one.rs"], None),
            (base, vec![one, "a/src/lib.rs"], None),
            ("cargo nextest run --workspace -E all()", vec![one], None),
            (
                "cargo nextest run --workspace --filterset=all",
                vec![one],
                None,
            ),
            ("cargo nextest run --workspace -- red::", vec![red], None),
            ("cargo nextest run --workspace red", vec![red], None),
            ("cargo nextest run --workspace --test one", vec![one], None),
            ("cargo nextest run --workspace --lib", vec![one], None),
            (
                "cargo nextest run --workspace --exclude beta",
                vec![one],
                None,
            ),
            (
                "cargo nextest run --workspace --partition hash:1/2",
                vec![one],
                None,
            ),
            (
                "cargo nextest run --workspace --run-ignored all",
                vec![one],
                None,
            ),
            (
                "cargo nextest run --workspace --manifest-path a/Cargo.toml",
                vec![one],
                None,
            ),
            ("cargo nextest run --workspace --no-run", vec![one], None),
            ("cargo nextest run --workspace && echo x", vec![one], None),
            (
                "CARGO_ALIAS_NEXTEST=other cargo nextest run --workspace",
                vec![one],
                None,
            ),
            (
                "cargo nextest run --workspace --features $FLAGS",
                vec![one],
                None,
            ),
            ("cargo nextest run --workspace --features", vec![one], None),
            ("cargo test --workspace", vec![one], None),
        ] {
            let files = files.into_iter().map(str::to_owned).collect::<Vec<_>>();
            let expected =
                expected.map(|commands| commands.into_iter().map(str::to_owned).collect());
            assert_eq!(
                nextest_targets(&top, command, &files),
                expected,
                "{command}: {files:?}"
            );
        }

        // Each row creates a new fixture so a refusal cannot leak into the next row.
        for (file, text, changed) in [
            (
                "a/Cargo.toml",
                "[package]\nname = \"alpha\"\nautotests = false\n",
                one,
            ),
            (
                "a/Cargo.toml",
                "[package]\nname = \"alpha\"\n[[ \"test\" ]]\nname = \"one\"\n",
                one,
            ),
            (
                "a/Cargo.toml",
                "test = [{name = \"one\"}]\n[package]\nname = \"alpha\"\n",
                one,
            ),
            (
                "Cargo.toml",
                "[workspace]\nmembers = [\"a\", \"b\"]\nexclude = [\"a\"]\n",
                one,
            ),
            ("Cargo.toml", "[workspace]\nmembers = [\"b\"]\n", one),
            ("a/tests/it/main.rs", "#[cfg(unix)]\nmod red;\n", red),
            ("a/tests/it/main.rs", "/*\nmod red;\n*/\n", red),
            ("a/tests/it/blue.rs", "use crate::red::helper;\n", red),
            ("a/tests/it/blue.rs", "use crate::{red};\n", red),
            (
                "a/tests/it/blue.rs",
                "#[test] fn example() { assert!(true); }\n",
                red,
            ),
            ("a/tests/one/main.rs", "#[test] fn duplicate() {}\n", one),
        ] {
            let top = fixture();
            let path = top.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
            assert_eq!(
                nextest_targets(&top, base, &[changed.to_string()]),
                None,
                "{file}: {text}"
            );
        }
    }
}
