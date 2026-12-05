//! Existing tests that a plan may affect (contract section 4, "Changed tests").
//!
//! At `plan` and `questions`, the core takes the code names in the spec's inline code
//! spans: symbols, flags and file names. It searches the committed test files for each
//! name as literal text. Each test file that holds a name is a hint, not proof: the
//! planner lists it under `## Changed tests` with a reason, or says under `### Test plan`
//! that it stays unchanged. A name that the spec only names together with a test file,
//! such as a test name, is searched in those test files only. The search is bounded, so
//! its result is the same for the same commit and spec.

use crate::refusal::Refusal;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The most names that one search looks for. Later names are left out.
pub(crate) const MAX_TERMS: usize = 32;
/// A name that more test files than this hold is too common to point at a test.
pub(crate) const MAX_TERM_FILES: usize = 10;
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

/// A name to search for, and the test files that the spec names it in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Term {
    /// The name, as literal text.
    pub name: String,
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
    // Each name, with its bound files, or `None` once a line names it without a test file.
    let mut found: Vec<(String, Option<BTreeSet<String>>)> = Vec::new();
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
            let Some(name) = term(span, is_test) else {
                continue;
            };
            let index = match found.iter().position(|(known, _)| *known == name) {
                Some(index) => index,
                None if found.len() == MAX_TERMS => {
                    truncated = true;
                    continue;
                }
                None => {
                    found.push((name, Some(BTreeSet::new())));
                    found.len() - 1
                }
            };
            let entry = &mut found[index].1;
            match (entry.as_mut(), line_files.is_empty()) {
                (Some(_), true) => *entry = None,
                (Some(files), false) => files.extend(line_files.iter().cloned()),
                (None, _) => {}
            }
        }
    }
    let terms = found
        .into_iter()
        .map(|(name, files)| Term {
            name,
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

fn term(span: &str, is_test: &dyn Fn(&str) -> bool) -> Option<String> {
    let span = span.trim();
    if span.is_empty()
        || span.chars().any(|c| c.is_whitespace() || c.is_control())
        || STD_ROOTS.iter().any(|root| span.starts_with(root))
    {
        return None;
    }
    let (name, plain_ok) = if span.contains('/') || file_name(span) {
        if is_test(span) {
            return None;
        }
        let last = span.rsplit('/').next().unwrap_or_default();
        let stem = last.split('.').next().unwrap_or_default();
        if GENERIC_STEMS.contains(&stem) {
            return None;
        }
        (stem, true)
    } else if let Some(flag) = span.strip_prefix('-') {
        (flag.trim_start_matches('-').split('=').next()?, true)
    } else {
        let name = span.trim_end_matches("()");
        (name.rsplit("::").next()?.rsplit('.').next()?, false)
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
        || crate::verbs::find(&name.to_ascii_lowercase()).is_some()
    {
        return None;
    }
    let code_like = name.contains(['_', '-'])
        || name.chars().any(|c| c.is_ascii_digit())
        || name.chars().skip(1).any(char::is_uppercase);
    (plain_ok || code_like).then(|| name.to_string())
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

/// Search the test files committed at `HEAD` for each term, as literal text.
///
/// A term bound to test files finds only those files. Files under `.adlc/` are left out.
/// A repository without a commit has no hints.
pub(crate) fn search(
    top: &Path,
    terms: &[Term],
    is_test: &dyn Fn(&str) -> bool,
) -> Result<Hints, Refusal> {
    let mut hints = Hints::default();
    for term in terms {
        let mut files = files_with(top, &term.name, is_test)?;
        if !term.files.is_empty() {
            files.retain(|file| term.files.contains(file));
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

/// The test files committed at `HEAD` that hold `term`.
fn files_with(
    top: &Path,
    term: &str,
    is_test: &dyn Fn(&str) -> bool,
) -> Result<Vec<String>, Refusal> {
    let args = [
        "-c",
        "core.quotePath=false",
        "grep",
        "-z",
        "-l",
        "-I",
        "-F",
        "--no-color",
        "--no-textconv",
        "-e",
        term,
        "HEAD",
        "--",
        ".",
        ":(exclude).adlc",
    ];
    let output = crate::git::git_input(top, &args, &[])?;
    // Exit 1 means no match; any other failure, such as no commit yet, finds nothing.
    if !output.status.success() {
        return Ok(Vec::new());
    }
    Ok(output
        .stdout
        .split(|byte| *byte == 0)
        .filter_map(|entry| std::str::from_utf8(entry).ok())
        .filter_map(|entry| entry.strip_prefix("HEAD:"))
        .filter(|path| !path.is_empty() && is_test(path))
        .map(str::to_string)
        .collect())
}

/// Refuse a plan that neither lists nor keeps each test file that the search finds.
///
/// The refusal names every such file, one line each, with each name that it holds. Its
/// next action lets the agent fix `spec.md` itself or resume its planner, so the hint
/// costs no new planner dispatch.
pub(crate) fn check(top: &Path, run: &str) -> Result<(), Refusal> {
    let plan = crate::planning::checked_plan(top, run)?;
    let text = std::fs::read_to_string(top.join(format!(".adlc/changes/{run}/spec.md")))
        .unwrap_or_default();
    let is_test = crate::signals::test_path_matcher()?;
    let (terms, many_terms) = terms(&text, &is_test);
    let hints = search(top, &terms, &is_test)?;
    let listed = plan.spec.changed_test_paths();
    let kept = plan.spec.unchanged_test_paths();
    let kept: Vec<&str> = kept.iter().map(String::as_str).collect();
    let missing: Vec<_> = hints
        .files
        .iter()
        .filter(|(path, _)| !listed.contains(&path.as_str()) && !kept.contains(&path.as_str()))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    adlc_packs::trace::cause(HINT_CAUSE);
    Err(refusal(
        &missing,
        &hints.common,
        many_terms,
        &plan.spec.unread_unchanged_lines(),
    ))
}

/// The note for the approval request that names the names the hint did not check,
/// because too many test files hold them. Empty when there are none.
pub(crate) fn common_names_notice(top: &Path, run: &str) -> String {
    let text = std::fs::read_to_string(top.join(format!(".adlc/changes/{run}/spec.md")))
        .unwrap_or_default();
    let Ok(is_test) = crate::signals::test_path_matcher() else {
        return String::new();
    };
    let (terms, _) = terms(&text, &is_test);
    let Ok(hints) = search(top, &terms, &is_test) else {
        return String::new();
    };
    if hints.common.is_empty() {
        return String::new();
    }
    format!(
        "\n\nThe existing-tests hint did not check {}: more than {MAX_TERM_FILES} test files hold each one. Check that the plan names the tests that it changes.",
        quoted(&hints.common)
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

fn refusal(
    missing: &[(&String, &Vec<String>)],
    common: &[String],
    many_terms: bool,
    unread: &[(usize, &str)],
) -> Refusal {
    let mut message = String::from(
        "Existing tests use names that the spec names. The search is a hint, not proof.",
    );
    for (path, names) in missing {
        let names = names
            .iter()
            .map(|name| format!("`{name}`"))
            .collect::<Vec<_>>()
            .join(", ");
        message.push_str(&format!("\n`{path}` holds {names}."));
    }
    let mut next = String::from(
        "Fix spec.md in this session, or resume the planner that wrote it. A new planner dispatch is not needed. Read each file. If the plan changes what it expects, list it under ## Changed tests with a reason. Otherwise, add Unchanged: `<test file>`: <reason> under ### Test plan. One line may keep several files: Unchanged: `<a>`, `<b>`: <reason>. A test that only calls a helper which the plan reads without changing stays unchanged: keep it with its own Unchanged: entry. Then call done.",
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
        let names = quoted(common);
        next.push_str(&format!(
            " Too many tests hold {names} for a hint. If the plan changes what one of these names does, list the affected tests too."
        ));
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
    fn a_spec_that_names_the_stats_command_gets_no_hint() {
        use crate::testutil::{git, temp_repo};
        let repo = temp_repo("stats-hint");
        std::fs::create_dir_all(repo.join("tests")).unwrap();
        std::fs::write(
            repo.join("tests/spend.rs"),
            "#[test]\nfn spend() {\n    let _ = (\"stats\", \"--stats\", \"feedback\");\n}\n",
        )
        .unwrap();
        git(&repo, &["add", "-A"]).unwrap();
        git(&repo, &["commit", "-q", "-m", "tests"]).unwrap();
        let spec = "Show the spend per run in `stats`, `src/stats.rs` and `--stats`, as `feedback.rs` does.";
        let (terms, _) = terms(spec, &rust_test);
        assert!(terms.is_empty(), "{terms:?}");
        assert_eq!(search(&repo, &terms, &rust_test).unwrap(), Hints::default());
    }

    #[test]
    fn std_common_and_short_names_are_not_searched() {
        let spec = "Use `serde_json`, `std::fs::symlink_metadata`, `fs::symlink_metadata()`, `HashMap`, `src/state.rs`, `--config`, `rows` and `--kept-flag`.";
        assert_eq!(names(spec), ["kept-flag"]);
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
    fn the_refusal_lets_the_agent_fix_the_plan_without_a_new_planner() {
        let path = "tests/rows.rs".to_string();
        let names = vec!["legacy-rows".to_string()];
        let refused = refusal(&[(&path, &names)], &[], false, &[]);
        assert!(refused.message.contains("hint, not proof"), "{refused:?}");
        assert!(
            refused.next.starts_with(
                "Fix spec.md in this session, or resume the planner that wrote it. A new planner dispatch is not needed."
            ),
            "{refused:?}"
        );
        assert!(refused.next.ends_with("Then call done."), "{refused:?}");
    }

    #[test]
    fn unchanged_lines_give_no_names() {
        let spec = "Change `write_rows`.\n### Test plan\n- Unchanged: `src/stats_table.rs` unit tests: They only call `write_rows`.\n  Unchanged: `crates/x/src/row_stats.rs`: Same.\n";
        assert_eq!(names(spec), ["write_rows"]);
        // A line that only mentions the word still gives its names.
        let spec = "Change `write_rows`. Unchanged: none.\nThe helper `load_rows` stays.";
        assert_eq!(names(spec), ["write_rows", "load_rows"]);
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
    fn a_bound_name_finds_only_its_own_test_file() {
        use crate::testutil::{git, temp_repo};
        let repo = temp_repo("bound-hint");
        std::fs::create_dir_all(repo.join("tests")).unwrap();
        for file in ["cli", "provider"] {
            std::fs::write(
                repo.join(format!("tests/{file}.rs")),
                "#[test]\nfn usage_errors_exit_2() {}\n",
            )
            .unwrap();
        }
        git(&repo, &["add", "-A"]).unwrap();
        git(&repo, &["commit", "-q", "-m", "tests"]).unwrap();
        let files = |spec: &str| {
            let (terms, _) = terms(spec, &rust_test);
            let hints = search(&repo, &terms, &rust_test).unwrap();
            hints.files.into_keys().collect::<Vec<_>>()
        };
        assert_eq!(
            files("Change `usage_errors_exit_2` in `tests/cli.rs`."),
            ["tests/cli.rs"]
        );
        assert_eq!(
            files("Change `usage_errors_exit_2`."),
            ["tests/cli.rs", "tests/provider.rs"]
        );
    }

    #[test]
    fn check_lines_need_a_number() {
        assert!(is_check_line("Check 12: `x`"));
        assert!(is_check_line("- Check 1: `scripts/verify_rows.sh`"));
        assert!(!is_check_line("Check the `legacy_rows` flag: it goes"));
    }
}
