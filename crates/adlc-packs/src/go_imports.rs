//! The Go packages whose tests can reach a changed file (contract §11.1, "Import-related
//! changes").
//!
//! A Go test can link a changed file only from the package that holds it, or from a package that
//! imports it, directly or through other packages. The core reads the `import` declarations of
//! the `.go` files as text and runs no Go tool. A text scan ignores build tags, so it can name
//! more packages than the Go tool builds, and never fewer.
use crate::manifest::{Pack, TestImports};
use crate::mutation::related::{Why, literal, matches_words, render_prefix};
use adlc_ticket::program::words;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

/// The reason of a command that runs only the packages that can reach a changed file.
pub(crate) const IMPORTS_REASON: &str = "changed Go packages and the packages that import them";

const NO_MODULE: Why = "the core cannot read the module path of the repository";
const NOT_OWNED: Why = "a changed file is not a Go source file, so a related run cannot trace it";
const BUILD_FILE: Why = "a changed file is a build file that a related run cannot trace";
const SKIPPED_FOLDER: Why =
    "a changed file is in a folder that the Go tool skips, or in another module";
const UNREADABLE: Why = "the core cannot read every Go file of the repository";
const NO_PACKAGE: Why = "no Go package that exists reaches the changed files";
const NO_ALL: Why = "the test command does not select every package with one plain word";
const UNSAFE_WORD: Why = "a word of the test command cannot be passed on as one plain word";
const OPTION: Why = "the test command has an option that a related run does not keep";

/// The most `.go` files that the core reads for one plan.
const MAX_FILES: usize = 50_000;
/// The most bytes that the core reads of one file.
const MAX_BYTES: u64 = 1024 * 1024;

/// The command that runs the tests of the packages that can reach the changed `files`, for the
/// configured command `selected`, and its reason. `None` when no pack names an import rule for
/// the command. When every package can reach a changed file, the command is `selected` itself.
pub(crate) fn command(
    top: &Path,
    packs: &[Pack],
    selected: &str,
    files: &[String],
) -> Option<Result<(String, &'static str), Why>> {
    let parsed = words(selected).ok()?;
    let program = parsed.iter().position(|word| !word.assignment_ok)?;
    let (pack, rule) = packs.iter().find_map(|pack| {
        let rule = pack.test.imports.as_ref()?;
        let end = program + rule.words.len();
        let runner = parsed.get(program..end)?;
        matches_words(runner, &rule.words).then_some((pack, rule))
    })?;
    Some(related(top, pack, rule, selected, &parsed, program, files))
}

fn related(
    top: &Path,
    pack: &Pack,
    rule: &TestImports,
    selected: &str,
    parsed: &[adlc_ticket::program::Word],
    program: usize,
    files: &[String],
) -> Result<(String, &'static str), Why> {
    // Every word after the runner is an option to keep, or the one word that selects every package.
    let tail = &parsed[program + rule.words.len()..];
    let mut all_at = None;
    for (at, word) in tail.iter().enumerate() {
        if word.text == rule.all {
            if all_at.replace(at).is_some() {
                return Err(NO_ALL);
            }
        } else if !keeps(&rule.keep, &word.text) {
            return Err(OPTION);
        }
    }
    let all_at = program + rule.words.len() + all_at.ok_or(NO_ALL)?;
    for file in files {
        if adlc_paths::glob::any_match(&rule.build_files, file) {
            return Err(BUILD_FILE);
        }
        if !pack.owns(file) {
            return Err(NOT_OWNED);
        }
    }
    let graph = Graph::read(top, rule)?;
    let mut start: BTreeSet<String> = BTreeSet::new();
    let mut with_importers: BTreeSet<String> = BTreeSet::new();
    for file in files {
        let (folder, name) = file.rsplit_once('/').unwrap_or(("", file));
        if graph.skipped(file) {
            return Err(SKIPPED_FOLDER);
        }
        start.insert(folder.to_owned());
        // A test file is compiled only into the tests of its own package.
        if !pack.is_test(name) {
            with_importers.insert(folder.to_owned());
        }
    }
    let reached = graph.reach(&start, &with_importers);
    let packages: Vec<&String> = reached.intersection(&graph.packages).collect();
    if packages.is_empty() {
        return Err(NO_PACKAGE);
    }
    let mut rendered = render_prefix(parsed, program).ok_or(UNSAFE_WORD)?;
    if packages.len() == graph.packages.len() {
        return Ok((
            selected.trim().to_owned(),
            crate::mutation::leave_out::EVERY_PACKAGE,
        ));
    }
    let words: Vec<String> = packages
        .iter()
        .map(|folder| {
            if folder.is_empty() {
                Some(".".to_owned())
            } else {
                literal(&format!("./{folder}"))
            }
        })
        .collect::<Option<_>>()
        .ok_or(UNSAFE_WORD)?;
    rendered.splice(all_at..=all_at, words);
    Ok((rendered.join(" "), IMPORTS_REASON))
}

/// Whether the `keep` list keeps the option `word`: an entry is the word itself, or ends in `=`
/// and keeps that option with any value, such as `-timeout=` for `-timeout=5m`.
fn keeps(keep: &[String], word: &str) -> bool {
    keep.iter().any(|entry| match entry.strip_suffix('=') {
        Some(_) => word
            .strip_prefix(entry.as_str())
            .is_some_and(|value| !value.is_empty()),
        None => entry == word,
    })
}

/// The packages of one module and who imports whom.
struct Graph {
    /// The folders that hold a `.go` file that `go test ./...` reaches, `""` for the top.
    packages: BTreeSet<String>,
    /// For a folder, the folders of the packages that import it.
    importers: BTreeMap<String, BTreeSet<String>>,
    /// The folders that the Go tool skips or that hold another module.
    skipped: Vec<String>,
}

impl Graph {
    fn read(top: &Path, rule: &TestImports) -> Result<Self, Why> {
        let module =
            module_path(&std::fs::read_to_string(top.join(&rule.manifest)).map_err(|_| NO_MODULE)?)
                .ok_or(NO_MODULE)?;
        let mut graph = Graph {
            packages: BTreeSet::new(),
            importers: BTreeMap::new(),
            skipped: Vec::new(),
        };
        let mut count = 0usize;
        let mut pending = vec![String::new()];
        while let Some(folder) = pending.pop() {
            let dir = if folder.is_empty() {
                top.to_path_buf()
            } else {
                top.join(&folder)
            };
            let mut entries: Vec<_> = std::fs::read_dir(&dir)
                .map_err(|_| UNREADABLE)?
                .filter_map(Result::ok)
                .collect();
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                let Ok(name) = entry.file_name().into_string() else {
                    return Err(UNREADABLE);
                };
                let kind = entry.file_type().map_err(|_| UNREADABLE)?;
                let path = if folder.is_empty() {
                    name.clone()
                } else {
                    format!("{folder}/{name}")
                };
                if kind.is_symlink() {
                    continue;
                }
                if kind.is_dir() {
                    // The Go tool skips these folders, and a folder with its own module file.
                    if name.starts_with(['.', '_'])
                        || matches!(name.as_str(), "vendor" | "testdata")
                        || top.join(&path).join(&rule.manifest).exists()
                    {
                        graph.skipped.push(path);
                    } else {
                        pending.push(path);
                    }
                    continue;
                }
                if !name.ends_with(".go") || !kind.is_file() {
                    continue;
                }
                count += 1;
                if count > MAX_FILES {
                    return Err(UNREADABLE);
                }
                if count.is_multiple_of(256) && crate::auto_selection::budget_expired() {
                    return Err(crate::related_data::SELECTION_BUDGET_WHY);
                }
                let mut text = String::new();
                std::fs::File::open(entry.path())
                    .and_then(|file| file.take(MAX_BYTES + 1).read_to_string(&mut text))
                    .map_err(|_| UNREADABLE)?;
                if text.len() as u64 > MAX_BYTES {
                    return Err(UNREADABLE);
                }
                graph.packages.insert(folder.clone());
                for path in imports_of(&text) {
                    let target = if path == module {
                        Some("")
                    } else {
                        path.strip_prefix(&module)
                            .and_then(|rest| rest.strip_prefix('/'))
                    };
                    if let Some(target) = target.filter(|target| *target != folder) {
                        graph
                            .importers
                            .entry(target.to_owned())
                            .or_default()
                            .insert(folder.clone());
                    }
                }
            }
        }
        Ok(graph)
    }

    /// Whether `file` is in a folder that the Go tool skips or in another module.
    fn skipped(&self, file: &str) -> bool {
        self.skipped.iter().any(|folder| {
            file.strip_prefix(folder.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        })
    }

    /// The folders in `start`, and the folders that import a folder of `with_importers`,
    /// directly or through other packages.
    fn reach(
        &self,
        start: &BTreeSet<String>,
        with_importers: &BTreeSet<String>,
    ) -> BTreeSet<String> {
        let mut reached: BTreeSet<String> = start.clone();
        let mut expanded: BTreeSet<&String> = BTreeSet::new();
        let mut pending: Vec<&String> = with_importers.iter().collect();
        while let Some(folder) = pending.pop() {
            if !expanded.insert(folder) {
                continue;
            }
            for importer in self.importers.get(folder).into_iter().flatten() {
                reached.insert(importer.clone());
                pending.push(importer);
            }
        }
        reached
    }
}

/// The module path of the text of a `go.mod` file.
fn module_path(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let line = line.split("//").next().unwrap_or("").trim();
        let rest = line.strip_prefix("module")?;
        if !rest.starts_with(char::is_whitespace) {
            return None;
        }
        let path = rest.trim().trim_matches(['"', '`']);
        (!path.is_empty()).then(|| path.to_owned())
    })
}

/// The import paths of the text of a Go source file. Imports come before every other
/// declaration, so the scan ends at the first `func`, `type`, `var` or `const`.
pub(crate) fn imports_of(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut in_block = false;
    let mut in_comment = false;
    for raw in text.lines() {
        let line = without_comments(raw, &mut in_comment);
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let rest = if in_block {
            line
        } else if let Some(rest) = line.strip_prefix("import") {
            let rest = rest.trim_start();
            match rest.strip_prefix('(') {
                Some(rest) => {
                    in_block = true;
                    rest.trim_start()
                }
                None => {
                    found.extend(quoted(rest));
                    continue;
                }
            }
        } else if line.starts_with("package ") {
            continue;
        } else {
            // The first declaration that is not an import ends the imports.
            break;
        };
        if rest.starts_with(')') {
            in_block = false;
            continue;
        }
        found.extend(quoted(rest));
        if rest.contains(')') {
            in_block = false;
        }
    }
    found
}

/// The first quoted string of `text`, with its quotes removed.
fn quoted(text: &str) -> Option<String> {
    let start = text.find(['"', '`'])?;
    let quote = text[start..].chars().next()?;
    let rest = &text[start + 1..];
    let end = rest.find(quote)?;
    Some(rest[..end].to_owned())
}

/// `line` without its `//` comment and its `/* */` comments. `in_comment` carries an open
/// `/*` over to the next line. Text inside a quoted string stays.
fn without_comments(line: &str, in_comment: &mut bool) -> String {
    let mut out = String::new();
    let mut quote: Option<char> = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if *in_comment {
            if c == '*' && chars.peek() == Some(&'/') {
                chars.next();
                *in_comment = false;
            }
            continue;
        }
        match quote {
            Some(open) => {
                out.push(c);
                if c == open {
                    quote = None;
                }
            }
            None if c == '"' || c == '`' => {
                quote = Some(c);
                out.push(c);
            }
            None if c == '/' && chars.peek() == Some(&'/') => break,
            None if c == '/' && chars.peek() == Some(&'*') => {
                chars.next();
                *in_comment = true;
            }
            None => out.push(c),
        }
    }
    out
}
