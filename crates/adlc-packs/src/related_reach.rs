//! Tests that can reach a changed file through a path that they build at run time (contract
//! §11.1, "Related test selection", "Paths built at run time").
//!
//! A runner's import graph, the Cargo package graph and an agent that reads files can all miss
//! a test that builds the path of a file at run time, such as `path.join(__dirname, name)` or
//! a `std::fs` read of a data file. This module finds such tests with text rules, not with a
//! compiler, and never runs code of the repository. When a rule cannot tell, it names the test
//! or says that the scan is incomplete.
use crate::{changes, manifest::Pack};
use std::{io::Read, path::Path};

/// The most bytes of a test file that the rules read. A longer file is unread (see
/// [`Found::unread`]).
const FILE_BYTES: u64 = 1024 * 1024;
/// The most candidate test files that the rules read for one selection.
const MAX_CANDIDATES: usize = 2_000;
/// The most changed files that the scan looks for. More make the scan incomplete.
const MAX_CHANGED: usize = 500;
/// The longest quoted text that the rules read as a path.
const QUOTED_BYTES: usize = 300;
/// File names without their extension that are too common to name a file alone.
const ENTRY_NAMES: &[&str] = &["index", "mod", "lib", "main"];

/// Words that show that a test builds a path or reads a file at run time.
const SIGNS: &[&str] = &[
    // JavaScript.
    "__dirname",
    "__filename",
    "import.meta",
    "process.cwd(",
    "path.join(",
    "path.resolve(",
    "createRequire",
    "fileURLToPath",
    "require.resolve(",
    "readFile",
    "readdir",
    "createReadStream",
    "existsSync",
    "fs.",
    "fs/promises",
    "new URL(",
    // Rust.
    "std::fs",
    "fs::",
    "File::open",
    "read_dir",
    "include_str!",
    "include_bytes!",
    "include!",
    "#[path",
    "CARGO_MANIFEST_DIR",
    "current_dir(",
];

/// Calls whose argument is a path. With an argument other than one plain quoted text, the
/// test builds the path at run time.
const LOADERS: &[&str] = &[
    "require(",
    "import(",
    "jest.mock(",
    "jest.doMock(",
    "jest.requireActual(",
    "vi.mock(",
    "vi.doMock(",
    "vi.importActual(",
];

/// A test file that may reach a changed file at run time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reach {
    /// The test file.
    pub test: String,
    /// The first changed file, in path order, that it may reach.
    pub changed: String,
}

/// What the scan found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// Each test file that may reach a changed file, in path order.
    pub reaches: Vec<Reach>,
    /// The scan stopped at a limit, so it may miss a test.
    pub cap_reached: bool,
    /// The candidate files that the rules could not read, such as a file longer than the
    /// limit, in path order. Each may reach a changed file. A selection that runs such a test
    /// misses nothing from it; otherwise the scan is incomplete.
    pub unread: Vec<String>,
    /// Git could not search the repository, so the scan may miss a test.
    pub scan_error: bool,
    /// The selection time budget of `"auto"` ran out during the scan.
    pub timed_out: bool,
}

/// The `runTimePathGaps` value of a related-tests record: what a selection may miss.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gaps {
    /// The test files that may reach a changed file and that no command runs.
    pub count: u64,
    /// The scan stopped at a limit or could not search, so it may miss more.
    pub incomplete: bool,
}

impl Gaps {
    /// The gaps of the related-tests `record`, or `None` when the record has none or its value
    /// has another shape.
    pub fn of(record: &serde_json::Value) -> Option<Gaps> {
        let gaps = record.get("runTimePathGaps")?.as_object()?;
        let count = gaps.get("count")?.as_u64()?;
        let missed = gaps.get("missed")?.as_array()?;
        let cap = gaps.get("capReached")?.as_bool()?;
        let error = gaps.get("scanError")?.as_bool()?;
        let valid = gaps.len() == 4
            && missed.len() as u64 <= count
            && missed.iter().all(|entry| {
                entry.as_object().is_some_and(|entry| {
                    entry.len() == 2
                        && entry["test"].as_str().is_some_and(|text| !text.is_empty())
                        && entry["changed"]
                            .as_str()
                            .is_some_and(|text| !text.is_empty())
                })
            })
            && (count > 0 || cap || error);
        valid.then_some(Gaps {
            count,
            incomplete: cap || error,
        })
    }

    /// The words that end `may miss …` in a notice or a caveat.
    pub fn describe(&self) -> String {
        let scan = if self.incomplete {
            " (scan incomplete)"
        } else {
            ""
        };
        match self.count {
            0 => format!("tests that reach a changed file through a run-time path{scan}"),
            1 => format!("1 test file that reaches a changed file through a run-time path{scan}"),
            count => format!(
                "{count} test files that reach a changed file through a run-time path{scan}"
            ),
        }
    }
}

/// The test files of the repository that may reach one of the files `changed` at run time.
///
/// A candidate is a file that a pack names as a test file, or a file of a pack's
/// `testModules` rule whose text holds the rule's attribute. Git finds the files that hold a
/// sign or a name at all. The rules then read only those, at most [`FILE_BYTES`] each.
pub fn scan(top: &Path, packs: &[Pack], changed: &[String]) -> Found {
    let compiled = |path: &str| {
        packs
            .iter()
            .any(|pack| pack.compiled && pack.owns(path) && !pack.is_test(path))
    };
    let candidate = |path: &str| {
        packs
            .iter()
            .any(|pack| pack.is_test(path) || pack.has_test_modules(path))
    };
    let mut found = Found::default();
    let Some(files) = search(top, changed, &compiled, &candidate, &mut found) else {
        return found;
    };
    for (test, text) in &files {
        if crate::auto_selection::budget_expired() {
            found.timed_out = true;
            return found;
        }
        let test = test.as_str();
        let is_test = packs.iter().any(|pack| pack.is_test(test));
        let has_modules = || {
            packs.iter().any(|pack| {
                pack.test_modules.as_ref().is_some_and(|rule| {
                    adlc_paths::glob::any_match(&rule.files, test)
                        && text
                            .split_whitespace()
                            .collect::<String>()
                            .contains(&rule.attribute)
                })
            })
        };
        if !is_test && !has_modules() {
            continue;
        }
        let prepared = prepare(text);
        if let Some(path) = changed_paths(changed)
            .into_iter()
            .find(|path| reaches_prepared(test, &prepared, path, compiled(path)))
        {
            if crate::auto_selection::budget_expired() {
                found.timed_out = true;
                return found;
            }
            found.reaches.push(Reach {
                test: test.to_string(),
                changed: path.to_string(),
            });
        }
    }
    found
}

/// The most bytes of a source file that [`readers`] reads. The scan of a longer file is
/// incomplete.
const SOURCE_BYTES: u64 = 4 * 1024 * 1024;

/// Each source file of the repository that may read one of the files `changed`, which are no
/// source files, at build or run time (contract §11.1, "Related test selection", "Rust
/// changes"). `source` tells whether a path is a source file. The rules are those of
/// [`reaches`] for a file that is not compiled. Each pair of a source file and a changed file
/// that it may read is one entry, in path order.
pub fn readers(top: &Path, source: &dyn Fn(&str) -> bool, changed: &[String]) -> Found {
    let mut found = Found::default();
    let files = search_with(top, changed, &|_| false, source, SOURCE_BYTES, &mut found);
    // A reader that the rules could not read may read any changed file.
    if !found.unread.is_empty() {
        found.cap_reached = true;
    }
    let Some(files) = files else {
        return found;
    };
    let changed = changed_paths(changed);
    for (file, text) in &files {
        let prepared = prepare(text);
        for path in &changed {
            if reaches_prepared(file, &prepared, path, false) {
                found.reaches.push(Reach {
                    test: file.to_string(),
                    changed: path.to_string(),
                });
            }
        }
    }
    found
}

/// The changed paths that a scan looks for, sorted, without run data.
fn changed_paths(changed: &[String]) -> Vec<&str> {
    let mut changed: Vec<&str> = changed
        .iter()
        .map(String::as_str)
        .filter(|path| !path.starts_with(".adlc/") && !path.is_empty())
        .collect();
    changed.sort_unstable();
    changed.dedup();
    changed.truncate(MAX_CHANGED);
    changed
}

/// [`search_with`] with the bound of a test file.
fn search(
    top: &Path,
    changed: &[String],
    compiled: &dyn Fn(&str) -> bool,
    candidate: &dyn Fn(&str) -> bool,
    found: &mut Found,
) -> Option<Vec<(String, String)>> {
    search_with(top, changed, compiled, candidate, FILE_BYTES, found)
}

/// The text of each `candidate` file that Git finds with a sign, a loader or a name of a
/// changed file. A file name without its extensions counts for a changed file that is not
/// `compiled`. A scan that cannot run, or that stops at a limit, marks `found`. `None` when
/// there is nothing to look for or Git cannot search.
fn search_with(
    top: &Path,
    changed: &[String],
    compiled: &dyn Fn(&str) -> bool,
    candidate: &dyn Fn(&str) -> bool,
    bytes: u64,
    found: &mut Found,
) -> Option<Vec<(String, String)>> {
    let all = changed
        .iter()
        .filter(|path| !path.starts_with(".adlc/") && !path.is_empty())
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    let changed = changed_paths(changed);
    if changed.is_empty() {
        return None;
    }
    if all > MAX_CHANGED {
        found.cap_reached = true;
    }
    let mut patterns: Vec<String> = SIGNS
        .iter()
        .chain(LOADERS)
        .map(|sign| (*sign).to_string())
        .collect();
    for path in &changed {
        let file = path.rsplit('/').next().unwrap_or(path);
        patterns.push(file.to_string());
        if let Some(stem) = stem_of(file).filter(|_| !compiled(path)) {
            patterns.push(stem.to_string());
        }
    }
    patterns.sort_unstable();
    patterns.dedup();
    let mut args = vec!["grep", "-l", "-z", "-I", "--untracked", "-F"];
    for pattern in &patterns {
        args.extend(["-e", pattern.as_str()]);
    }
    let output = match changes::git(top, &args) {
        // Exit code 1 means that no file holds a pattern.
        Ok(output) if output.status.success() || output.status.code() == Some(1) => output,
        _ => {
            found.scan_error = true;
            return None;
        }
    };
    let mut candidates: Vec<&str> = std::str::from_utf8(&output.stdout)
        .unwrap_or_default()
        .split_terminator('\0')
        .filter(|path| !path.starts_with(".adlc/"))
        .filter(|path| candidate(path))
        .collect();
    candidates.sort_unstable();
    if candidates.len() > MAX_CANDIDATES {
        candidates.truncate(MAX_CANDIDATES);
        found.cap_reached = true;
    }
    let mut files = Vec::new();
    for path in candidates {
        if crate::auto_selection::budget_expired() {
            found.timed_out = true;
            return None;
        }
        match read_bounded(&top.join(path), bytes) {
            Some(text) => files.push((path.to_string(), text)),
            None => found.unread.push(path.to_string()),
        }
    }
    Some(files)
}

/// Whether a command of `plan` runs the test file `test`, as far as the core can tell:
/// - a command lists it in its `tests`;
/// - a word of a command is its path, or the path of a folder that holds it;
/// - a plain `cargo test` command runs every test of the package that owns it.
///
/// Any other command, such as one with a target, a filter or an unknown runner, does not count.
pub fn selects(top: &Path, plan: &crate::related_plan::Plan, test: &str) -> bool {
    let owner = owning_package(top, test);
    plan.commands.iter().any(|command| {
        command.tests.iter().any(|listed| listed.path == test)
            || crate::command::words(&command.command).iter().any(|word| {
                // A word without `/`, such as `test` or `run`, is no folder.
                let path_like = word.contains('/');
                let word = word.strip_prefix("./").unwrap_or(word);
                let word = word.trim_end_matches('/');
                word == test
                    || (path_like
                        && !word.is_empty()
                        && test
                            .strip_prefix(word)
                            .is_some_and(|rest| rest.starts_with('/')))
            })
            || owner.as_ref().is_some_and(|(dir, package)| {
                crate::test_targets::cargo_runs_package(&command.command, dir, package)
            })
    })
}

/// The folder and the `[package]` name of the nearest `Cargo.toml` above `test`, or `None`.
fn owning_package(top: &Path, test: &str) -> Option<(String, String)> {
    let mut dir = test.rsplit_once('/').map_or("", |(dir, _)| dir);
    loop {
        let manifest = top.join(dir).join("Cargo.toml");
        if manifest.is_file() {
            let text = read_bounded(&manifest, FILE_BYTES)?;
            return crate::test_targets::manifest_package(&text)
                .map(|package| (dir.to_string(), package));
        }
        if dir.is_empty() {
            return None;
        }
        dir = dir.rsplit_once('/').map_or("", |(parent, _)| parent);
    }
}

/// The text of a regular file of at most `limit` bytes, or `None`.
fn read_bounded(path: &Path, limit: u64) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= limit).then(|| String::from_utf8_lossy(&bytes).into_owned())
}

/// The file name `file` without its extensions, when it can name the file alone.
fn stem_of(file: &str) -> Option<&str> {
    let (stem, _) = file.split_once('.')?;
    (!stem.is_empty() && !ENTRY_NAMES.contains(&stem)).then_some(stem)
}

/// Whether the test file `test`, with the text `text`, may reach the file `changed` through a
/// path that it builds at run time. A `compiled` file is a source file that a pack compiles
/// into a program: no test loads it at run time, so only the first rule below applies.
///
/// - A quoted text names the file name of `changed` as one part of a path.
/// - A quoted text that looks like a path (it holds `/` or `.`) names the file name without its
///   extensions as one part. Common entry names, such as `index` or `mod`, do not count alone.
/// - A quoted relative path, which starts with `./` or `../`, counts for the two rules above only
///   when it resolves to `changed` (see [`resolves_to`]). So a test that imports its own
///   package's file of the same name does not reach `changed`.
/// - The test builds paths at run time (see [`SIGNS`] and [`LOADERS`]), and the folder of the
///   test holds `changed`, or a quoted text names a folder that holds `changed`:
///   - a quoted path with `/` names one of its folder names as a part;
///   - a quoted single name is a folder that holds `changed` in the folder of the test or in a
///     folder above it, up to the repository root;
///   - a relative path from the folder of the test resolves to a folder that holds it.
pub fn reaches(test: &str, text: &str, changed: &str, compiled: bool) -> bool {
    reaches_prepared(test, &prepare(text), changed, compiled)
}

/// The quoted texts and path-building flag of one source text, computed once for every
/// changed file that the rules test against it.
pub(crate) struct Prepared<'a> {
    quoted: Vec<&'a str>,
    builds: bool,
}

/// Compute the [`Prepared`] value of the source text `text`.
pub(crate) fn prepare(text: &str) -> Prepared<'_> {
    Prepared {
        quoted: quoted(text),
        builds: builds_paths(text),
    }
}

/// [`reaches`] with the [`Prepared`] value of `text` already computed.
pub(crate) fn reaches_prepared(
    test: &str,
    prepared: &Prepared,
    changed: &str,
    compiled: bool,
) -> bool {
    if test == changed {
        return false;
    }
    let file = changed.rsplit('/').next().unwrap_or(changed);
    let test_dir = test.rsplit_once('/').map_or("", |(dir, _)| dir);
    let changed_dir = changed.rsplit_once('/').map_or("", |(dir, _)| dir);
    // A relative path names the file only where it resolves to it.
    let relative_names = |text: &str| -> Option<bool> {
        let text = slashes(text);
        is_relative(&text).then(|| resolves_to(test_dir, &text, changed))
    };
    if compiled {
        return prepared.quoted.iter().any(|text| {
            relative_names(text).unwrap_or_else(|| text.split(['/', '\\']).any(|part| part == file))
        });
    }
    let stem = stem_of(file);
    let names_file = prepared.quoted.iter().any(|text| {
        if let Some(names) = relative_names(text) {
            return names;
        }
        let path_like = text.contains(['/', '\\', '.']);
        text.split(['/', '\\']).any(|part| {
            part == file
                || stem.is_some_and(|stem| {
                    path_like
                        && (part == stem || part.split_once('.').map(|(s, _)| s) == Some(stem))
                })
        })
    });
    if names_file {
        return true;
    }
    if !prepared.builds {
        return false;
    }
    if holds(test_dir, changed_dir) {
        return true;
    }
    let folders: Vec<&str> = changed_dir
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    prepared.quoted.iter().any(|text| {
        let text = slashes(text);
        if is_relative(&text) {
            return resolve(test_dir, &text).is_some_and(|named| holds(&named, changed_dir));
        }
        if text.contains('/') {
            return text
                .split('/')
                .any(|part| !part.is_empty() && folders.contains(&part));
        }
        // A single name, such as a harness or command name, counts only as a folder next to
        // the test or above it.
        let mut dir = test_dir;
        loop {
            if holds_child(dir, &text, changed_dir) {
                return true;
            }
            if dir.is_empty() {
                return false;
            }
            dir = dir.rsplit_once('/').map_or("", |(parent, _)| parent);
        }
    })
}

/// `text` with `\` changed to `/`, without a copy when it holds none.
fn slashes(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains('\\') {
        std::borrow::Cow::Owned(text.replace('\\', "/"))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

/// Whether `dir/name` (or `name` when `dir` is empty) is `inner` or holds it.
fn holds_child(dir: &str, name: &str, inner: &str) -> bool {
    if dir.is_empty() {
        return holds(name, inner);
    }
    inner
        .strip_prefix(dir)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|rest| holds(name, rest))
}

/// Whether the quoted path `text`, with `/`, is relative: `.`, `..`, or a path that starts with
/// `./` or `../`.
fn is_relative(text: &str) -> bool {
    text == "." || text == ".." || text.starts_with("./") || text.starts_with("../")
}

/// Whether the relative path `text` names the file `changed`. It does when it resolves to
/// `changed`, to `changed` with other extensions or none, or, for an entry file such as
/// `index.ts`, to the folder of `changed`. The path resolves from the folder `dir` of the test,
/// or from a folder above it up to the repository root, because a test can read a path from
/// its own folder or from the folder that it runs in.
fn resolves_to(dir: &str, text: &str, changed: &str) -> bool {
    let (changed_dir, file) = changed.rsplit_once('/').unwrap_or(("", changed));
    let stem = file.split_once('.').map_or(file, |(stem, _)| stem);
    let mut dir = dir;
    loop {
        if let Some(named) = resolve(dir, text) {
            let (named_dir, last) = named.rsplit_once('/').unwrap_or(("", named.as_str()));
            let same_file = named_dir == changed_dir
                && (last == file || last.split_once('.').map_or(last, |(stem, _)| stem) == stem);
            if same_file || (named == changed_dir && ENTRY_NAMES.contains(&stem)) {
                return true;
            }
        }
        if dir.is_empty() {
            return false;
        }
        dir = dir.rsplit_once('/').map_or("", |(parent, _)| parent);
    }
}

/// Whether `text` builds a path or reads a file at run time.
fn builds_paths(text: &str) -> bool {
    if SIGNS.iter().any(|sign| text.contains(sign)) {
        return true;
    }
    LOADERS.iter().any(|loader| {
        text.match_indices(loader).any(|(at, _)| {
            let before = text[..at].chars().next_back();
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$' || c == '.') {
                return false;
            }
            !one_quoted_argument(&text[at + loader.len()..])
        })
    })
}

/// Whether the argument text `rest`, after an opening bracket, starts with one quoted text
/// without `${`, followed by `,` or `)`.
fn one_quoted_argument(rest: &str) -> bool {
    let rest = rest.trim_start();
    let Some(quote) = rest
        .chars()
        .next()
        .filter(|c| matches!(c, '"' | '\'' | '`'))
    else {
        return false;
    };
    let body = &rest[1..];
    let Some(end) = body.find(quote) else {
        return false;
    };
    if quote == '`' && body[..end].contains("${") {
        return false;
    }
    matches!(body[end + 1..].trim_start().chars().next(), Some(',' | ')'))
}

/// Whether the folder `outer` is the folder `inner` or holds it. The empty folder is the
/// repository root.
fn holds(outer: &str, inner: &str) -> bool {
    outer.is_empty()
        || inner == outer
        || inner
            .strip_prefix(outer)
            .is_some_and(|rest| rest.starts_with('/'))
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

/// Each text between two equal quote characters on one line, without whitespace. A template
/// literal counts up to its first `${`.
fn quoted(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for line in text.lines() {
        let mut rest = line;
        while let Some(start) = rest.find(['"', '\'', '`']) {
            let quote = rest.as_bytes()[start] as char;
            let after = &rest[start + 1..];
            let Some(end) = after.find(quote) else {
                break;
            };
            let mut inner = &after[..end];
            if quote == '`' {
                inner = inner.split("${").next().unwrap_or_default();
            }
            if !inner.is_empty()
                && inner.len() <= QUOTED_BYTES
                && !inner.contains(char::is_whitespace)
            {
                found.push(inner);
            }
            rest = &after[end + 1..];
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::related_plan::{Plan, PlannedCommand, PlannedTest};

    /// Each row: a name, the test file, its text, the changed file, and whether the test may
    /// reach the changed file at run time.
    #[test]
    fn tests_that_build_a_path_at_run_time_reach_the_changed_file() {
        let rows: &[(&str, &str, &str, &str, bool)] = &[
            (
                "ts: path.join from __dirname to a parent folder",
                "src/cart/total.test.ts",
                "const file = path.join(__dirname, \"..\", name);",
                "src/rules/tax.ts",
                true,
            ),
            (
                "ts: new URL from import.meta.url",
                "src/plugins/load.test.ts",
                "const url = new URL(`./${name}.js`, import.meta.url);",
                "src/plugins/csv.js",
                true,
            ),
            (
                "ts: require of a variable",
                "src/loader.test.js",
                "const handler = require(modulePath);",
                "src/handlers/save.js",
                true,
            ),
            (
                "ts: import of a template literal",
                "src/routes.test.ts",
                "const route = await import(`./routes/${name}.js`);",
                "src/routes/home.ts",
                true,
            ),
            (
                "ts: vi.mock of a built path",
                "tests/app.test.ts",
                "const target = \"services/\" + name;\nvi.mock(target);",
                "src/services/mail.ts",
                true,
            ),
            (
                "ts: jest.mock of a built path",
                "tests/app.test.js",
                "jest.mock(root + \"/lib/\" + name);",
                "lib/store.js",
                true,
            ),
            (
                "ts: a fixture read with fs",
                "src/report.test.ts",
                "const data = readFileSync(join(__dirname, \"fixtures\", `${name}.json`));",
                "src/fixtures/monthly.json",
                true,
            ),
            (
                "rust: include_str! of a data file",
                "tests/schema.rs",
                "const SCHEMA: &str = include_str!(\"../schema/order.json\");",
                "schema/order.json",
                true,
            ),
            (
                "rust: a #[path] module",
                "tests/generated.rs",
                "#[path = \"../gen/codes.rs\"]\nmod codes;",
                "gen/codes.rs",
                true,
            ),
            (
                "rust: std::fs read of a data file",
                "tests/data.rs",
                "let text = std::fs::read_to_string(Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"fixtures\").join(name));",
                "fixtures/orders.csv",
                true,
            ),
            (
                "rust: an inline test module that reads a folder",
                "src/loader.rs",
                "#[cfg(test)]\nmod tests {\n    fn pages() { std::fs::read_dir(\"templates\").unwrap(); }\n}",
                "templates/page.html",
                true,
            ),
            (
                "ts: a static import of another file",
                "src/cart/total.test.ts",
                "import { total } from \"./total\";",
                "src/rules/tax.ts",
                false,
            ),
            (
                "ts: a require of one quoted path",
                "src/cart/total.test.ts",
                "const { total } = require(\"./total\");",
                "src/rules/tax.ts",
                false,
            ),
            (
                "rust: a test with no path",
                "tests/api.rs",
                "use shop::cart;\n#[test]\nfn adds() { assert_eq!(cart::total(&[1]), 1); }",
                "src/cart.rs",
                false,
            ),
            (
                "rust: std::fs of another folder",
                "tests/io.rs",
                "let text = std::fs::read_to_string(\"tests/data/a.txt\");",
                "src/cart.rs",
                false,
            ),
            (
                "ts: a common entry name alone",
                "src/app.test.ts",
                "expect(route).toBe(\"index\");",
                "pages/index.ts",
                false,
            ),
            (
                "ts: a plain word that is the name without its extension",
                "src/app.test.ts",
                "expect(kind).toBe(\"total\");",
                "src/rules/total.ts",
                false,
            ),
            (
                "rust: a single name that is no folder next to the test or above it",
                "crates/core/tests/it/doctor.rs",
                "std::fs::write(&path, text);\nlet harness = \"opencode\";",
                "adapters/opencode/undo.mjs",
                false,
            ),
            (
                "rust: a plain word that is the name without its extension",
                "crates/core/tests/it/doctor.rs",
                "std::fs::write(&path, text);\nrun(&[\"undo\"]);",
                "adapters/opencode/undo.mjs",
                false,
            ),
            (
                "rust: a quoted path that names the folder of the file",
                "crates/core/tests/it/doctor.rs",
                "let dir = root.join(\"adapters/opencode\");\nstd::fs::read_dir(dir);",
                "adapters/opencode/undo.mjs",
                true,
            ),
            (
                "ts: an import of a file of the same name in another package",
                "apps/b/test/delta.test.ts",
                "import * as mod from \"../src/delta.ts\";",
                "apps/a/src/delta.ts",
                false,
            ),
            (
                "ts: an import of the changed file",
                "apps/a/test/delta.test.ts",
                "import * as mod from \"../src/delta.ts\";",
                "apps/a/src/delta.ts",
                true,
            ),
            (
                "ts: an import with another extension than the changed file",
                "apps/a/test/delta.test.ts",
                "import { delta } from \"../src/delta.js\";",
                "apps/a/src/delta.ts",
                true,
            ),
            (
                "ts: an import of the folder of a changed entry file",
                "src/app.test.ts",
                "import { pages } from \"./pages\";",
                "src/pages/index.ts",
                true,
            ),
            (
                "ts: a read relative to the folder that the test runs in",
                "apps/a/test/source.test.ts",
                "const text = readFileSync(\"./src/delta.ts\", \"utf8\");",
                "apps/a/src/delta.ts",
                true,
            ),
            (
                "the changed file itself",
                "tests/data.rs",
                "std::fs::read(\"tests/data.rs\");",
                "tests/data.rs",
                false,
            ),
        ];
        for (name, test, text, changed, expected) in rows {
            assert_eq!(reaches(test, text, changed, false), *expected, "{name}");
        }
        // A source file that a pack compiles into a program: only its file name reaches it.
        let compiled: &[(&str, &str, &str, &str, bool)] = &[
            (
                "rust source: a bare word that is the file name without its extension",
                "crates/core/tests/it/cli.rs",
                "std::fs::write(&path, text);\ngit(&[\"worktree\", \"add\"]);",
                "crates/core/src/worktree.rs",
                false,
            ),
            (
                "rust source: a quoted path in a folder of the same name",
                "crates/core/tests/it/cli.rs",
                "std::fs::write(dir.join(\"src/lib.rs\"), text);",
                "crates/core/src/worktree.rs",
                false,
            ),
            (
                "rust source: a test in the folder that holds the file",
                "crates/core/src/engine/tests.rs",
                "let text = std::fs::read_to_string(name);",
                "crates/core/src/engine/adapter.rs",
                false,
            ),
            (
                "rust source: a read of the file by its path",
                "crates/core/tests/it/docs.rs",
                "let text = std::fs::read_to_string(\"../src/worktree.rs\");",
                "crates/core/src/worktree.rs",
                true,
            ),
            (
                "rust source: a relative path to a file of the same name in another crate",
                "crates/other/tests/docs.rs",
                "const SOURCE: &str = include_str!(\"../src/worktree.rs\");",
                "crates/core/src/worktree.rs",
                false,
            ),
            (
                "rust source: include_str! of the file",
                "crates/core/tests/it/docs.rs",
                "const SOURCE: &str = include_str!(\"../../src/worktree.rs\");",
                "crates/core/src/worktree.rs",
                true,
            ),
        ];
        for (name, test, text, changed, expected) in compiled {
            assert_eq!(reaches(test, text, changed, true), *expected, "{name}");
        }
    }

    /// The scan finds the test files of a repository, and the plan check tells which of them a
    /// command runs. Each row of `selects`: a name, a command, its listed tests, the test file,
    /// and whether the command runs it.
    #[test]
    fn the_scan_names_the_tests_that_no_command_runs() {
        let scratch = adlc_conformance::fixture::Scratch::temp("related-reach");
        let top = scratch.path.as_path();
        adlc_conformance::test_env::git_in(top, &["init", "-q"]).unwrap();
        for (path, text) in [
            (
                "crates/shop/Cargo.toml",
                "[package]\nname = \"shop\"\nversion = \"0.1.0\"\n",
            ),
            (
                "crates/shop/tests/data.rs",
                "let text = std::fs::read_to_string(Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"fixtures\").join(name));",
            ),
            ("crates/shop/tests/api.rs", "#[test]\nfn adds() {}\n"),
            (
                "crates/shop/src/loader.rs",
                "#[cfg(test)]\nmod tests {\n    fn pages() { std::fs::read_dir(\"fixtures\").unwrap(); }\n}",
            ),
            (
                "crates/shop/src/plain.rs",
                "fn pages() { std::fs::read_dir(\"fixtures\").unwrap(); }\n",
            ),
            (
                "web/report.test.ts",
                "const data = readFileSync(join(__dirname, \"reports\", `${name}.json`));",
            ),
            (
                "web/util.ts",
                "const data = readFileSync(\"fixtures/a.json\");",
            ),
            ("crates/shop/fixtures/orders.csv", "id\n"),
        ] {
            std::fs::create_dir_all(top.join(path).parent().unwrap()).unwrap();
            std::fs::write(top.join(path), text).unwrap();
        }
        let packs = crate::manifest::builtin().unwrap();
        let tests = |found: &Found| -> Vec<String> {
            found
                .reaches
                .iter()
                .map(|reach| reach.test.clone())
                .collect()
        };
        let found = scan(top, packs, &["crates/shop/fixtures/orders.csv".into()]);
        assert_eq!(
            tests(&found),
            ["crates/shop/src/loader.rs", "crates/shop/tests/data.rs"]
        );
        assert!(!found.cap_reached && !found.scan_error);
        let found = scan(top, packs, &["web/reports/monthly.json".into()]);
        assert_eq!(tests(&found), ["web/report.test.ts"]);
        // No test names the file or builds a path in a folder that holds it.
        let found = scan(top, packs, &["docs/guide.md".into()]);
        assert_eq!(found, Found::default());
        // A test file over the read limit is unread. The selection decides whether that makes
        // the scan incomplete. A reader of a data file over the limit makes it incomplete.
        std::fs::write(
            top.join("web/big.test.ts"),
            format!("readFileSync(x);\n{}", " ".repeat(FILE_BYTES as usize)),
        )
        .unwrap();
        let found = scan(top, packs, &["docs/guide.md".into()]);
        assert_eq!(found.unread, ["web/big.test.ts"]);
        assert!(!found.cap_reached && found.reaches.is_empty());
        std::fs::write(
            top.join("web/huge.ts"),
            format!("readFileSync(x);\n{}", " ".repeat(SOURCE_BYTES as usize)),
        )
        .unwrap();
        let found = readers(
            top,
            &|path| path.ends_with(".ts"),
            &["docs/guide.md".into()],
        );
        assert!(found.cap_reached);
        std::fs::remove_file(top.join("web/huge.ts")).unwrap();
        // Outside a repository Git cannot search.
        let outside = adlc_conformance::fixture::outside_git_scratch("related-reach-outside");
        let found = scan(&outside.path, packs, &["docs/guide.md".into()]);
        assert!(found.scan_error);

        let rows: &[(&str, &str, &[&str], &str, bool)] = &[
            (
                "a listed test",
                "custom check",
                &["web/report.test.ts"],
                "web/report.test.ts",
                true,
            ),
            (
                "a test path word",
                "npx vitest run web/report.test.ts",
                &[],
                "web/report.test.ts",
                true,
            ),
            (
                "a folder word",
                "npx vitest run ./web/",
                &[],
                "web/report.test.ts",
                true,
            ),
            (
                "another file",
                "npx vitest run web/other.test.ts",
                &[],
                "web/report.test.ts",
                false,
            ),
            (
                "a whole package",
                "cargo test -p shop",
                &[],
                "crates/shop/tests/data.rs",
                true,
            ),
            (
                "a whole package for an inline module",
                "cargo test -p shop --offline",
                &[],
                "crates/shop/src/loader.rs",
                true,
            ),
            (
                "one target of the package",
                "cargo test -p shop --test api",
                &[],
                "crates/shop/tests/data.rs",
                false,
            ),
            (
                "a name filter",
                "cargo test -p shop -- adds",
                &[],
                "crates/shop/tests/data.rs",
                false,
            ),
            (
                "another package",
                "cargo test -p other",
                &[],
                "crates/shop/tests/data.rs",
                false,
            ),
        ];
        for (name, command, listed, test, expected) in rows {
            let plan = Plan {
                tree: "0".repeat(40),
                commands: vec![PlannedCommand {
                    command: (*command).into(),
                    reason: "Synthetic".into(),
                    tests: listed
                        .iter()
                        .map(|path| PlannedTest {
                            path: (*path).into(),
                            name: None,
                        })
                        .collect(),
                }],
                uncertainty: None,
            };
            assert_eq!(selects(top, &plan, test), *expected, "{name}");
        }
    }

    /// Each row: a name, the `runTimePathGaps` value, and the words after `may miss`, or
    /// `None` for a value that is no gap.
    #[test]
    fn a_gap_record_reads_back_only_in_its_own_shape() {
        use serde_json::json;
        let missed = json!([{"test": "tests/data.rs", "changed": "fixtures/a.csv"}]);
        let rows = [
            (
                "one missed test",
                json!({"count": 1, "missed": missed, "capReached": false, "scanError": false}),
                Some("1 test file that reaches a changed file through a run-time path"),
            ),
            (
                "more tests than named",
                json!({"count": 25, "missed": missed, "capReached": true, "scanError": false}),
                Some(
                    "25 test files that reach a changed file through a run-time path (scan incomplete)",
                ),
            ),
            (
                "an incomplete scan alone",
                json!({"count": 0, "missed": [], "capReached": false, "scanError": true}),
                Some("tests that reach a changed file through a run-time path (scan incomplete)"),
            ),
            ("no gap", json!(null), None),
            (
                "nothing missed",
                json!({"count": 0, "missed": [], "capReached": false, "scanError": false}),
                None,
            ),
            (
                "fewer counted than named",
                json!({"count": 0, "missed": missed, "capReached": false, "scanError": false}),
                None,
            ),
            (
                "an unknown key",
                json!({"count": 1, "missed": missed, "capReached": false, "scanError": false, "more": 1}),
                None,
            ),
            (
                "an entry without its test",
                json!({"count": 1, "missed": [{"changed": "a"}], "capReached": false, "scanError": false}),
                None,
            ),
        ];
        for (name, value, expected) in rows {
            let gaps = Gaps::of(&json!({"runTimePathGaps": value}));
            assert_eq!(
                gaps.map(|gaps| gaps.describe()).as_deref(),
                expected,
                "{name}"
            );
        }
    }
}
