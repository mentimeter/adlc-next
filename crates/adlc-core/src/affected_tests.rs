//! Existing tests that a plan may affect (contract section 4, "Changed tests").
//!
//! At `plan` and `questions`, the core takes the code names in the spec's inline code
//! spans: symbols, flags and file names. It searches the committed test files for each
//! name as literal text. Each test file that holds a name is a hint, not proof: the
//! planner lists it under `## Changed tests` with a reason, or says under `### Test plan`
//! that it stays unchanged. A name that the spec only names together with a test file,
//! such as a test name, is searched in those test files only. The search is bounded, so
//! its result is the same for the same commit and spec.
//!
//! A file holds a name only as code. A word in a string literal or a comment, such as a
//! fixture label, is no use of the name. A file stem names a module, so it counts only as a
//! module reference: an import, or a path such as `stem::item`. A flag counts as text
//! anywhere, because tests pass flags as strings.

mod code_text;

use crate::refusal::Refusal;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The most names that one search looks for. Later names are left out.
pub(crate) const MAX_TERMS: usize = 32;
/// A name that more test files than this hold is too common to point at a test.
pub(crate) const MAX_TERM_FILES: usize = 10;
/// The most test files that one search reads to tell code from text. A name that more test
/// files hold as text is too common, as if more than [`MAX_TERM_FILES`] held it as code.
const MAX_CANDIDATE_FILES: usize = 100;
/// The shortest name that the search looks for.
const MIN_TERM_CHARS: usize = 5;
/// File stems that name no single module.
const GENERIC_STEMS: [&str; 10] = [
    "index", "main", "init", "__init__", "test", "tests", "spec", "util", "utils", "README",
];

/// Common words that spec text uses as flags, file names and verbs. A name on this list
/// is not searched, so a test file that holds only these words is not a hint.
const STOP_WORDS: [&str; 25] = [
    "json", "session", "schema", "contract", "test", "run", "step", "state", "status", "config",
    "error", "errors", "result", "output", "input", "value", "types", "model", "models", "setup",
    "build", "package", "helpers", "common", "verbs",
];

/// Names from standard libraries and common crates. Many tests use them, so a test
/// file that holds one is not a hint.
const STD_NAMES: [&str; 42] = [
    "serde",
    "serde_json",
    "to_json",
    "from_json",
    "symlink_metadata",
    "read_to_string",
    "read_dir",
    "create_dir_all",
    "remove_file",
    "remove_dir_all",
    "to_string",
    "to_owned",
    "as_str",
    "is_empty",
    "unwrap_or",
    "unwrap_or_default",
    "unwrap_or_else",
    "into_iter",
    "iter_mut",
    "from_str",
    "split_once",
    "starts_with",
    "ends_with",
    "trim_start",
    "trim_end",
    "to_vec",
    "HashMap",
    "HashSet",
    "BTreeMap",
    "BTreeSet",
    "PathBuf",
    "String",
    "Option",
    "Result",
    "Default",
    "Display",
    "Command",
    "process",
    "tempfile",
    "assert_eq",
    "assert_ne",
    "println",
];

/// Path roots of standard libraries. A name under one of them is not searched.
const STD_ROOTS: [&str; 3] = ["std::", "core::", "alloc::"];

/// The test files that hold a searched name, and the names that are too common.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Hints {
    /// Each test file, with the searched names that it holds, in spec order.
    pub files: BTreeMap<String, Vec<String>>,
    /// Names that more than [`MAX_TERM_FILES`] test files hold. They make no hint.
    pub common: Vec<String>,
}

/// Where a name comes from. It sets what counts as a use of the name in a test file. A name
/// that the spec gives in more than one form keeps the widest form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    /// The stem of a file path, such as `timing` from `src/timing.rs`. It names a module, so
    /// only a module reference uses it: an import, or a path such as `timing::phase`.
    Stem,
    /// A symbol, such as `LegacyWriter`. Code outside strings and comments uses it.
    Symbol,
    /// A flag, such as `legacy-rows`. Any text uses it, as tests pass flags as strings.
    Flag,
}

/// A name to search for, and the test files that the spec names it in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Term {
    /// The name, as literal text.
    pub name: String,
    /// What counts as a use of the name.
    pub kind: Kind,
    /// The test files that every line which names it also names. Empty when one such line
    /// names no test file: then every test file can hold it.
    pub files: Vec<String>,
}

/// The names to search for, in the order the spec first names them.
///
/// Each one comes from an inline code span of one token outside a fenced block, outside
/// `Check N:` lines and outside `Unchanged:` lines, which name kept tests:
/// - A path or file name gives its file stem. A path that is a test file gives nothing.
/// - A flag such as `--legacy-rows` gives the name without its leading dashes.
/// - A qualified symbol such as `rows::Writer` gives its last part.
///
/// A name must have at least [`MIN_TERM_CHARS`] characters and look like code: it holds
/// `_`, `-` or a digit, has a capital letter after its first character, or comes from a
/// path or a flag. A name on the [`STOP_WORDS`] or [`STD_NAMES`] list is left out, in any
/// letter case. A name of a core command, such as `stats`, is left out too: spec text that
/// names a command refers to the command, not to code that tests use. A span under a
/// [`STD_ROOTS`] path gives no name.
///
/// A line that names a test file binds each name on it to that file, as in
/// ``Change `usage_errors_exit_2` in `tests/cli.rs`.``. A name that every line binds is
/// searched only in the files that bind it. A name on a line without a test file is
/// searched in every test file.
pub(crate) fn terms(spec: &str, is_test: &dyn Fn(&str) -> bool) -> (Vec<Term>, bool) {
    // Each name, with its kind and bound files, or `None` once a line names it without a
    // test file.
    let mut found: Vec<(String, Kind, Option<BTreeSet<String>>)> = Vec::new();
    let mut truncated = false;
    for line in span_lines(spec) {
        if is_check_line(line) || is_unchanged_line(line) {
            continue;
        }
        let spans: Vec<&str> = line.split('`').skip(1).step_by(2).collect();
        let line_files: BTreeSet<String> = spans
            .iter()
            .map(|span| span.trim())
            .filter(|span| !span.is_empty() && is_test(span))
            .map(str::to_string)
            .collect();
        for span in spans {
            let Some((name, kind)) = term(span, is_test) else {
                continue;
            };
            let index = match found.iter().position(|(known, ..)| *known == name) {
                Some(index) => index,
                None if found.len() == MAX_TERMS => {
                    truncated = true;
                    continue;
                }
                None => {
                    found.push((name, kind, Some(BTreeSet::new())));
                    found.len() - 1
                }
            };
            found[index].1 = found[index].1.max(kind);
            let entry = &mut found[index].2;
            match (entry.as_mut(), line_files.is_empty()) {
                (Some(_), true) => *entry = None,
                (Some(files), false) => files.extend(line_files.iter().cloned()),
                (None, _) => {}
            }
        }
    }
    let terms = found
        .into_iter()
        .map(|(name, kind, files)| Term {
            name,
            kind,
            files: files.map(Vec::from_iter).unwrap_or_default(),
        })
        .collect();
    (terms, truncated)
}

/// The lines of `spec` outside fenced blocks, without leading whitespace.
fn span_lines(spec: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut fence: Option<&str> = None;
    for line in spec.lines() {
        let trimmed = line.trim_start();
        if let Some(open) = fence {
            if trimmed.starts_with(open) {
                fence = None;
            }
            continue;
        }
        if trimmed.starts_with("```") {
            fence = Some("```");
            continue;
        }
        if trimmed.starts_with("~~~") {
            fence = Some("~~~");
            continue;
        }
        lines.push(trimmed);
    }
    lines
}

/// A line that starts an ``Unchanged: `<test file>`: <reason>`` entry, optionally as a list item.
/// It names kept tests, not code that the plan changes.
fn is_unchanged_line(line: &str) -> bool {
    line.strip_prefix(['-', '*', '+'])
        .map_or(line, str::trim_start)
        .starts_with("Unchanged:")
}

fn is_check_line(line: &str) -> bool {
    let line = line.strip_prefix("- ").unwrap_or(line);
    line.strip_prefix("Check ").is_some_and(|rest| {
        rest.split_once(':')
            .is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

fn term(span: &str, is_test: &dyn Fn(&str) -> bool) -> Option<(String, Kind)> {
    let span = span.trim();
    if span.is_empty()
        || span.chars().any(|c| c.is_whitespace() || c.is_control())
        || STD_ROOTS.iter().any(|root| span.starts_with(root))
    {
        return None;
    }
    let (name, plain_ok, kind) = if span.contains('/') || file_name(span) {
        if is_test(span) {
            return None;
        }
        let last = span.rsplit('/').next().unwrap_or_default();
        let stem = last.split('.').next().unwrap_or_default();
        if GENERIC_STEMS.contains(&stem) {
            return None;
        }
        (stem, true, Kind::Stem)
    } else if let Some(flag) = span.strip_prefix('-') {
        (
            flag.trim_start_matches('-').split('=').next()?,
            true,
            Kind::Flag,
        )
    } else {
        let name = span.trim_end_matches("()");
        (
            name.rsplit("::").next()?.rsplit('.').next()?,
            false,
            Kind::Symbol,
        )
    };
    if name.chars().count() < MIN_TERM_CHARS
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
        || name.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    if STOP_WORDS
        .iter()
        .chain(&STD_NAMES)
        .any(|word| name.eq_ignore_ascii_case(word))
        || crate::cli_support::is_cli_verb(&name.to_ascii_lowercase())
    {
        return None;
    }
    let code_like = name.contains(['_', '-'])
        || name.chars().any(|c| c.is_ascii_digit())
        || name.chars().skip(1).any(char::is_uppercase);
    (plain_ok || code_like).then(|| (name.to_string(), kind))
}

/// Whether a token ends in a short file extension, such as `rows.rs` or `flags.ts`.
fn file_name(span: &str) -> bool {
    span.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty()
            && (1..=4).contains(&ext.len())
            && ext
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

/// Search the test files committed at `HEAD` for each term.
///
/// A term bound to test files finds only those files. Files under `.adlc/` are left out.
/// A file holds a term by its [`Kind`]: see [`holds`]. A repository without a commit has no
/// hints.
pub(crate) fn search(
    top: &Path,
    terms: &[Term],
    is_test: &dyn Fn(&str) -> bool,
) -> Result<Hints, Refusal> {
    search_with(top, terms, is_test, &mut |path| head_text(top, path))
}

/// [`search`] with the reader of a committed test file injected. `read` returns the file
/// text, or `None` when the file cannot be read.
fn search_with(
    top: &Path,
    terms: &[Term],
    is_test: &dyn Fn(&str) -> bool,
    read: &mut dyn FnMut(&str) -> Result<Option<String>, Refusal>,
) -> Result<Hints, Refusal> {
    let mut hints = Hints::default();
    let names: Vec<&str> = terms.iter().map(|t| t.name.as_str()).collect();
    let found = files_with(top, &names, is_test)?;
    let mut contents: std::collections::HashMap<String, Option<String>> =
        std::collections::HashMap::new();
    for (term, mut files) in terms.iter().zip(found) {
        if !term.files.is_empty() {
            files.retain(|file| term.files.contains(file));
        }
        if term.kind != Kind::Flag {
            if files.len() > MAX_CANDIDATE_FILES {
                hints.common.push(term.name.clone());
                continue;
            }
            let mut held = Vec::new();
            for file in files {
                let text = if let Some(cached) = contents.get(&file) {
                    cached.clone()
                } else {
                    let text = read(&file)?;
                    contents.insert(file.clone(), text.clone());
                    text
                };
                match text {
                    Some(text) if holds(&file, &text, term) => held.push(file),
                    Some(_) => {}
                    // A file that cannot be read counts as holding the name.
                    None => held.push(file),
                }
            }
            files = held;
        }
        if files.len() > MAX_TERM_FILES {
            hints.common.push(term.name.clone());
            continue;
        }
        for file in files {
            hints.files.entry(file).or_default().push(term.name.clone());
        }
    }
    Ok(hints)
}

/// The text of the committed test file `path` at `HEAD`.
fn head_text(top: &Path, path: &str) -> Result<Option<String>, Refusal> {
    let object = format!("HEAD:{path}");
    let output = crate::git::git_input(top, &["show", &object], &[])?;
    Ok(output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned()))
}

/// Whether the text of the test file `path` holds `term`:
/// - A flag is held by any text.
/// - A symbol is held by code outside string literals and comments.
/// - A file stem is held by a module reference in code: the stem as a path part, as in
///   `stem::item`, or on an import line, as in `use crate::stem;` or `import x from "./stem"`.
fn holds(path: &str, content: &str, term: &Term) -> bool {
    if term.kind == Kind::Flag {
        return true;
    }
    let code = code_text::mask(path, content);
    if term.kind == Kind::Symbol {
        return code.contains(&term.name);
    }
    let name = term.name.as_str();
    if words(&code, name)
        .any(|at| code[at + name.len()..].starts_with("::") || code[..at].ends_with("::"))
    {
        return true;
    }
    code.lines()
        .zip(content.lines())
        .any(|(code_line, line)| import_line(code_line) && words(line, name).next().is_some())
}

/// The byte offsets of `word` in `text` where it is not part of a longer name.
fn words<'a>(text: &'a str, word: &'a str) -> impl Iterator<Item = usize> + 'a {
    let name_char = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(word)
        .map(|(at, _)| at)
        .filter(move |at| {
            !text[..*at].chars().next_back().is_some_and(name_char)
                && !text[at + word.len()..]
                    .chars()
                    .next()
                    .is_some_and(name_char)
        })
}

/// Whether a line of code, with its strings blanked, imports a module.
fn import_line(code_line: &str) -> bool {
    const KEYWORDS: [&str; 8] = [
        "use",
        "pub use",
        "mod",
        "pub mod",
        "import",
        "from",
        "export",
        "extern crate",
    ];
    let line = code_line.trim_start();
    KEYWORDS.iter().any(|keyword| {
        line.strip_prefix(keyword)
            .is_some_and(|rest| rest.starts_with([' ', '\t', '{', '(', '*']))
    }) || line.starts_with("#include")
        || line.contains("require(")
        || (line.starts_with('}') && words(line, "from").next().is_some())
}

/// The test files committed at `HEAD` that hold each of `names`, from one grep that
/// prints matching lines. One list per name, in the order of `names`.
fn files_with(
    top: &Path,
    names: &[&str],
    is_test: &dyn Fn(&str) -> bool,
) -> Result<Vec<Vec<String>>, Refusal> {
    let mut found: Vec<std::collections::BTreeSet<String>> =
        vec![std::collections::BTreeSet::new(); names.len()];
    let mut args: Vec<&str> = vec![
        "-c",
        "core.quotePath=false",
        "grep",
        "-z",
        "-I",
        "-F",
        "--no-color",
        "--no-textconv",
        "--no-line-number",
        "--no-column",
    ];
    for name in names {
        args.push("-e");
        args.push(name);
    }
    args.extend(["HEAD", "--", ".", ":(exclude).adlc"]);
    let output = crate::git::git_input(top, &args, &[])?;
    // Exit 1 means no match; any other failure, such as no commit yet, finds nothing.
    if !output.status.success() {
        return Ok(vec![Vec::new(); names.len()]);
    }
    let mut bytes: &[u8] = &output.stdout;
    while let Some(nul) = bytes.iter().position(|b| *b == 0) {
        let path_bytes = &bytes[..nul];
        bytes = &bytes[nul + 1..];
        let newline = bytes.iter().position(|b| *b == b'\n');
        let line_bytes = match newline {
            Some(end) => {
                let line = &bytes[..end];
                bytes = &bytes[end + 1..];
                line
            }
            None => {
                let line = bytes;
                bytes = &[];
                line
            }
        };
        let Some(path) = std::str::from_utf8(path_bytes)
            .ok()
            .and_then(|entry| entry.strip_prefix("HEAD:"))
        else {
            continue;
        };
        if path.is_empty() || !is_test(path) {
            continue;
        }
        let line = String::from_utf8_lossy(line_bytes);
        for (index, name) in names.iter().enumerate() {
            if line.contains(name) {
                found[index].insert(path.to_string());
            }
        }
    }
    Ok(found
        .into_iter()
        .map(|set| set.into_iter().collect())
        .collect())
}

/// Refuse a plan that neither lists nor keeps each test file that the search finds.
///
/// The refusal names every such file, one line each, with each name that it holds. Its
/// next action lets the agent fix `spec.md` itself or resume its planner, so the hint
/// costs no new planner dispatch.
pub(crate) fn check(top: &Path, run: &str) -> Result<(), Refusal> {
    let plan = crate::planning::checked_plan(top, run)?;
    let folder = crate::state::folder_at(top, run);
    let text = std::fs::read_to_string(top.join(format!(".adlc/changes/{folder}/spec.md")))
        .unwrap_or_default();
    match hint(top, &plan.spec, &text)? {
        None => Ok(()),
        Some(refusal) => {
            adlc_packs::trace::cause(HINT_CAUSE);
            Err(refusal)
        }
    }
}

/// The hint refusal for a spec that other plan rules refuse too, so that one refusal lists
/// every problem (contract §4, "Changed tests"). `None` when the spec structure cannot be
/// read, or when the hint finds no unlisted file. The caller's refusal keeps its own cause.
pub(crate) fn hint_with_other_problems(top: &Path, folder: &str) -> Option<Refusal> {
    let text = std::fs::read_to_string(top.join(format!(".adlc/changes/{folder}/spec.md"))).ok()?;
    let spec = adlc_ticket::spec::parse(&text).ok()?;
    hint(top, &spec, &text).ok().flatten()
}

/// The refusal for each test file that the search finds and the spec neither lists nor keeps.
fn hint(
    top: &Path,
    spec: &adlc_ticket::spec::Spec,
    text: &str,
) -> Result<Option<Refusal>, Refusal> {
    let is_test = crate::signals::test_path_matcher()?;
    let (terms, many_terms) = terms(text, &is_test);
    let hints = search(top, &terms, &is_test)?;
    let listed = spec.changed_test_paths();
    let kept = spec.unchanged_test_paths();
    let kept: Vec<&str> = kept.iter().map(String::as_str).collect();
    let missing: Vec<_> = hints
        .files
        .iter()
        .filter(|(path, _)| !listed.contains(&path.as_str()) && !kept.contains(&path.as_str()))
        .collect();
    if missing.is_empty() {
        return Ok(None);
    }
    Ok(Some(refusal(
        &missing,
        &hints.common,
        many_terms,
        &spec.unread_unchanged_lines(),
    )))
}

/// The sentence for a planner refusal that names the names the hint did not check, because
/// too many test files hold them (contract §4, "Changed tests"). `None` when there are none.
/// The owner's approval text never holds it.
pub(crate) fn common_names_next(top: &Path, folder: &str) -> Option<String> {
    let text = std::fs::read_to_string(top.join(format!(".adlc/changes/{folder}/spec.md"))).ok()?;
    let is_test = crate::signals::test_path_matcher().ok()?;
    let (terms, _) = terms(&text, &is_test);
    let hints = search(top, &terms, &is_test).ok()?;
    (!hints.common.is_empty()).then(|| common_names_line(&hints.common))
}

/// The next-action sentence for names that too many tests hold.
fn common_names_line(common: &[String]) -> String {
    format!(
        " Too many tests hold {} for a hint. If the plan changes what one of these names does, list the affected tests too.",
        quoted(common)
    )
}

fn quoted(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The trace cause of a hint refusal. The engine counts no try for a hint refusal that
/// names a new file (contract section 6, tries).
pub(crate) const HINT_CAUSE: &str = "existing-tests-hint";

/// The first line of a hint refusal. The lines after it each name one test file.
const HINT_INTRO: &str =
    "Existing tests use names that the spec names. The search is a hint, not proof.";

/// The lines of a refusal message without the existing-tests hint that rides on it.
pub(crate) fn without_hint(message: &str) -> String {
    match message.split_once(HINT_INTRO) {
        Some((before, _)) => before.trim_end().to_string(),
        None => message.to_string(),
    }
}

fn refusal(
    missing: &[(&String, &Vec<String>)],
    common: &[String],
    many_terms: bool,
    unread: &[(usize, &str)],
) -> Refusal {
    let mut message = String::from(HINT_INTRO);
    for (path, names) in missing {
        let names = names
            .iter()
            .map(|name| format!("`{name}`"))
            .collect::<Vec<_>>()
            .join(", ");
        message.push_str(&format!("\n`{path}` holds {names}."));
    }
    let mut next = String::from(
        "Fix spec.md in this session, or resume the planner that wrote it. A new planner dispatch is not needed. Read each file. If the plan changes what it expects, list it under ## Changed tests with a reason. Otherwise, add Unchanged: `<test file>`: <reason> under ### Test plan. For several files with one reason, write - Unchanged: <reason> with one indented - `<test file>` item per file below it. A test that only calls a helper which the plan reads without changing stays unchanged: keep it with its own Unchanged: entry. Then call done.",
    );
    if !unread.is_empty() {
        let lines = unread
            .iter()
            .map(|(line, _)| line.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        next.push_str(&format!(
            " The Unchanged: entries at spec.md lines {lines} keep no file. Put each file in backticks and end the files with a colon and a reason."
        ));
    }
    if many_terms {
        next.push_str(
            " The spec names more names than the search uses, so also read the other tests that use these names.",
        );
    }
    if !common.is_empty() {
        next.push_str(&common_names_line(common));
    }
    Refusal::new("not-ready", message, next)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rust_test(path: &str) -> bool {
        path.starts_with("tests/") && path.ends_with(".rs")
    }

    fn names(spec: &str) -> Vec<String> {
        terms(spec, &rust_test)
            .0
            .into_iter()
            .map(|term| term.name)
            .collect()
    }

    #[test]
    fn terms_come_from_code_like_spans() {
        let spec = "# Remove a flag\n\n## Intent\nRemove `--legacy-rows` and `LegacyWriter` from `src/rows_out.rs`.\nKeep `rows`, `Rows` and `x_y`.\nCall `crate::rows::write_all()`.\nSee `run --fast` and `tests/rows.rs`.\n```text\n`in_fence`\n```\n### Checks\nCheck 1: `cargo_test`\n";
        assert_eq!(
            names(spec),
            ["legacy-rows", "LegacyWriter", "rows_out", "write_all"]
        );
    }

    #[test]
    fn generic_file_stems_and_numbers_are_left_out() {
        assert!(names("`src/index.ts` `lib/main.rs` `1234` `--x`").is_empty());
        assert_eq!(names("`--level=2` `flags.json`"), ["level", "flags"]);
    }

    #[test]
    fn common_words_are_not_searched_but_identifiers_are() {
        let spec = "Add `--json`, `--session`, `schema.rs`, `docs/contract.md`, `run` and `Step`.\nKeep `json_out`, `session_id` and `schema_v2.rs`.";
        assert_eq!(names(spec), ["json_out", "session_id", "schema_v2"]);
    }

    #[test]
    fn serialization_helpers_and_verbs_are_not_searched() {
        let spec = "Change `to_json`, `Row::from_json()`, `src/verbs.rs` and `--verbs`.\nKeep `to_json_rows` and `verbs_table`.";
        assert_eq!(names(spec), ["to_json_rows", "verbs_table"]);
    }

    #[test]
    fn command_names_are_not_searched() {
        let spec = "Show the spend in `stats`, `src/stats.rs`, `--stats` and `STATS`.\nAlso `review-eval`, `--feedback` and `doctor.rs`.\nKeep `stats_table` and `run_stats`.";
        assert_eq!(names(spec), ["stats_table", "run_stats"]);
    }

    #[test]
    fn terms_stop_at_the_limit_and_say_so() {
        let spec: String = (0..MAX_TERMS + 3).map(|n| format!("`name_{n}` ")).collect();
        let (terms, truncated) = terms(&spec, &rust_test);
        assert_eq!(terms.len(), MAX_TERMS);
        assert!(truncated);
        let (_, truncated) = super::terms("`name_1` `name_1`", &rust_test);
        assert!(!truncated);
    }

    #[test]
    fn a_line_with_a_test_file_binds_its_names_to_that_file() {
        let spec = "Change `usage_errors_exit_2` in `tests/cli.rs`.\n## Changed tests\n- `tests/cli.rs`: `usage_errors_exit_2` and `exit_codes` expect 2.\nAlso `exit_codes` moves.\n";
        let (terms, _) = terms(spec, &rust_test);
        let bound = |name: &str| {
            terms
                .iter()
                .find(|term| term.name == name)
                .map(|term| term.files.clone())
        };
        assert_eq!(
            bound("usage_errors_exit_2"),
            Some(vec!["tests/cli.rs".into()])
        );
        // One line without a test file makes the name free again.
        assert_eq!(bound("exit_codes"), Some(vec![]));
    }

    #[test]
    fn a_name_keeps_the_widest_form_the_spec_gives_it() {
        let spec = "Edit `src/timing.rs`, `--legacy-rows`, `LegacyWriter` and `src/rows_out.rs`.\nAlso `rows_out` and `legacy-rows`.";
        let (terms, _) = terms(spec, &rust_test);
        let kinds: Vec<_> = terms.iter().map(|t| (t.name.as_str(), t.kind)).collect();
        assert_eq!(
            kinds,
            [
                ("timing", Kind::Stem),
                ("legacy-rows", Kind::Flag),
                ("LegacyWriter", Kind::Symbol),
                ("rows_out", Kind::Symbol),
            ]
        );
    }

    /// Each row: the kind, the name, the test file text, and whether the file holds the name.
    #[test]
    fn a_file_holds_a_name_by_its_kind() {
        let rs = "tests/a.rs";
        let ts = "tests/a.test.ts";
        let rows: [(Kind, &str, &str, &str, bool); 17] = [
            // A string label or a comment is no use of a symbol.
            (
                Kind::Symbol,
                "timing",
                rs,
                "let l = \"timing\"; // timing\n",
                false,
            ),
            (
                Kind::Symbol,
                "base_tests",
                rs,
                "let x = r#\"base_tests\"#;\n",
                false,
            ),
            (
                Kind::Symbol,
                "write_all",
                ts,
                "it('write_all', () => {});\n",
                false,
            ),
            (
                Kind::Symbol,
                "write_all",
                rs,
                "rows::write_all(&mut out);\n",
                true,
            ),
            (
                Kind::Symbol,
                "legacy_rows",
                rs,
                "fn legacy_rows() {}\n",
                true,
            ),
            // A flag is text, even in a string or a comment.
            (
                Kind::Flag,
                "legacy-rows",
                rs,
                "run(&[\"--legacy-rows\"]);\n",
                true,
            ),
            (Kind::Flag, "legacy-rows", rs, "// --legacy-rows\n", true),
            // A stem is a module reference only.
            (Kind::Stem, "timing", rs, "let timing = 1;\n", false),
            (Kind::Stem, "timing", rs, "let l = \"timing\";\n", false),
            (
                Kind::Stem,
                "base_tests",
                rs,
                "let base_tests = vec![];\n",
                false,
            ),
            (Kind::Stem, "timing", rs, "use rows::timing;\n", true),
            (Kind::Stem, "timing", rs, "mod timing;\n", true),
            (Kind::Stem, "timing", rs, "rows::timing::phase();\n", true),
            (
                Kind::Stem,
                "timing",
                rs,
                "use crate::timing_extra;\n",
                false,
            ),
            (
                Kind::Stem,
                "timing",
                ts,
                "import { t } from \"./timing\";\n",
                true,
            ),
            (
                Kind::Stem,
                "timing",
                ts,
                "const t = require('./timing');\n",
                true,
            ),
            (
                Kind::Stem,
                "timing",
                ts,
                "describe(\"timing\", () => {});\n",
                false,
            ),
        ];
        for (kind, name, path, text, expected) in rows {
            let term = Term {
                name: name.into(),
                kind,
                files: vec![],
            };
            assert_eq!(
                holds(path, text, &term),
                expected,
                "{kind:?} {name} in {text}"
            );
        }
    }

    #[test]
    fn check_lines_need_a_number() {
        assert!(is_check_line("Check 12: `x`"));
        assert!(is_check_line("- Check 1: `scripts/verify_rows.sh`"));
        assert!(!is_check_line("Check the `legacy_rows` flag: it goes"));
    }

    /// A name that more than `MAX_CANDIDATE_FILES` test files hold is common and costs no
    /// read. Other names keep the same hints as before, and one grep finds every name.
    #[test]
    fn common_names_are_not_read_and_other_hints_stay_the_same() {
        let top = crate::testutil::temp_repo("affected-common");
        let tests = top.join("tests");
        std::fs::create_dir_all(&tests).unwrap();
        for n in 0..=100 {
            std::fs::write(
                tests.join(format!("common_{n}.rs")),
                "fn shared_name() {}\n",
            )
            .unwrap();
        }
        std::fs::write(tests.join("rare.rs"), "fn rare_name() {}\n").unwrap();
        std::fs::write(
            tests.join("both.rs"),
            "fn shared_name() {}\nfn rare_name() {}\n",
        )
        .unwrap();
        std::fs::write(tests.join("flag.rs"), "run(&[\"--legacy-rows\"]);\n").unwrap();
        std::fs::write(tests.join("overlap.rs"), "let x = write_all_rows();\n").unwrap();
        std::fs::write(tests.join("crlf.rs"), "fn rare_crlf() {}\r\n").unwrap();
        std::fs::write(tests.join("latin1.rs"), b"fn rare_latin() {}\n// \xe9\n").unwrap();
        std::fs::write(tests.join("bound.rs"), "fn bound_name() {}\n").unwrap();
        std::fs::create_dir_all(top.join(".adlc/changes/x")).unwrap();
        std::fs::write(
            top.join(".adlc/changes/x/hidden.rs"),
            "fn rare_hidden() {}\n",
        )
        .unwrap();
        std::fs::create_dir_all(top.join("src")).unwrap();
        std::fs::write(top.join("src/lib.rs"), "fn rare_outside() {}\n").unwrap();
        crate::testutil::git(&top, &["add", "-A"]).unwrap();
        crate::testutil::git(&top, &["commit", "-q", "-m", "tests"]).unwrap();
        let terms = vec![
            Term {
                name: "shared_name".into(),
                kind: Kind::Symbol,
                files: vec![],
            },
            Term {
                name: "rare_name".into(),
                kind: Kind::Symbol,
                files: vec![],
            },
            Term {
                name: "--legacy-rows".into(),
                kind: Kind::Flag,
                files: vec![],
            },
            Term {
                name: "write_all".into(),
                kind: Kind::Symbol,
                files: vec![],
            },
            Term {
                name: "all_rows".into(),
                kind: Kind::Symbol,
                files: vec![],
            },
            Term {
                name: "rare_crlf".into(),
                kind: Kind::Symbol,
                files: vec![],
            },
            Term {
                name: "rare_latin".into(),
                kind: Kind::Symbol,
                files: vec![],
            },
            Term {
                name: "bound_name".into(),
                kind: Kind::Symbol,
                files: vec!["tests/bound.rs".into()],
            },
            Term {
                name: "rare_hidden".into(),
                kind: Kind::Symbol,
                files: vec![],
            },
            Term {
                name: "rare_outside".into(),
                kind: Kind::Symbol,
                files: vec![],
            },
        ];
        let mut reads = Vec::new();
        let hints = search_with(&top, &terms, &rust_test, &mut |path| {
            reads.push(path.to_string());
            head_text(&top, path)
        })
        .unwrap();
        assert!(hints.common.contains(&"shared_name".to_string()));
        assert!(
            !hints
                .files
                .keys()
                .any(|path| path.starts_with("tests/common_"))
        );
        assert!(!reads.iter().any(|path| path.starts_with("tests/common_")));
        assert!(
            hints
                .files
                .get("tests/rare.rs")
                .unwrap()
                .contains(&"rare_name".to_string())
        );
        assert!(
            hints
                .files
                .get("tests/overlap.rs")
                .unwrap()
                .contains(&"write_all".to_string())
        );
        assert!(
            hints
                .files
                .get("tests/overlap.rs")
                .unwrap()
                .contains(&"all_rows".to_string())
        );
        assert!(
            hints
                .files
                .get("tests/crlf.rs")
                .unwrap()
                .contains(&"rare_crlf".to_string())
        );
        assert!(
            hints
                .files
                .get("tests/latin1.rs")
                .unwrap()
                .contains(&"rare_latin".to_string())
        );
        assert!(
            hints
                .files
                .get("tests/bound.rs")
                .unwrap()
                .contains(&"bound_name".to_string())
        );
        assert!(
            !hints
                .files
                .keys()
                .any(|path| path.contains("hidden") || path.contains("outside"))
        );
        // A flag costs no read, and a name found in a file is read once even when two terms
        // share the file.
        assert!(!reads.iter().any(|path| path == "tests/flag.rs"));
        assert_eq!(
            reads.iter().filter(|path| *path == "tests/both.rs").count(),
            1
        );
        // An unreadable file counts only for the names the grep found in it.
        let hints = search_with(&top, &terms, &rust_test, &mut |path| {
            if path == "tests/overlap.rs" {
                Ok(None)
            } else {
                head_text(&top, path)
            }
        })
        .unwrap();
        assert!(
            hints
                .files
                .get("tests/overlap.rs")
                .unwrap()
                .contains(&"write_all".to_string())
        );
        assert!(
            hints
                .files
                .get("tests/overlap.rs")
                .unwrap()
                .contains(&"all_rows".to_string())
        );
    }
}
