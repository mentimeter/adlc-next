//! Existing tests that a plan may affect (contract section 4, "Changed tests").
//!
//! At `plan` and `questions`, the core takes the code names in the spec's inline code
//! spans: symbols, flags and file names. It searches the committed test files for each
//! name as literal text. Each test file that holds a name is a hint, not proof: the
//! planner lists it under `## Changed tests` with a reason, or says under `### Test plan`
//! that it stays unchanged. The search is bounded, so its result is the same for the
//! same commit and spec.

use crate::refusal::Refusal;
use std::path::Path;

/// The most names that one search looks for. Later names are left out.
pub(crate) const MAX_TERMS: usize = 32;
/// The most test files that one refusal names.
pub(crate) const MAX_HINTS: usize = 20;
/// The shortest name that the search looks for.
const MIN_TERM_CHARS: usize = 4;
/// File stems that name no single module.
const GENERIC_STEMS: [&str; 10] = [
    "index", "main", "init", "__init__", "test", "tests", "spec", "util", "utils", "README",
];

/// Common words that spec text uses as flags, file names and verbs. A name on this list
/// is not searched, so a test file that holds only these words is not a hint.
const STOP_WORDS: [&str; 7] = [
    "json", "session", "schema", "contract", "test", "run", "step",
];

/// The test files that hold a searched name, and whether the search stopped early.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Hints {
    /// Each test file, with the first searched name that it holds.
    pub files: Vec<(String, String)>,
    /// True when the spec names more than [`MAX_TERMS`] names or more than
    /// [`MAX_HINTS`] test files hold one.
    pub truncated: bool,
}

/// The names to search for, in the order the spec first names them.
///
/// Each one comes from an inline code span of one token outside a fenced block and
/// outside `Check N:` lines:
/// - A path or file name gives its file stem. A path that is a test file gives nothing.
/// - A flag such as `--legacy-rows` gives the name without its leading dashes.
/// - A qualified symbol such as `rows::Writer` gives its last part.
///
/// A name must have at least [`MIN_TERM_CHARS`] characters and look like code: it holds
/// `_`, `-` or a digit, has a capital letter after its first character, or comes from a
/// path or a flag. A name on the [`STOP_WORDS`] list is left out, in any letter case.
pub(crate) fn terms(spec: &str, is_test: &dyn Fn(&str) -> bool) -> (Vec<String>, bool) {
    let mut terms: Vec<String> = Vec::new();
    let mut truncated = false;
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
        if is_check_line(trimmed) {
            continue;
        }
        for span in trimmed.split('`').skip(1).step_by(2) {
            let Some(term) = term(span, is_test) else {
                continue;
            };
            if terms.contains(&term) {
                continue;
            }
            if terms.len() == MAX_TERMS {
                truncated = true;
                continue;
            }
            terms.push(term);
        }
    }
    (terms, truncated)
}

fn is_check_line(line: &str) -> bool {
    line.strip_prefix("Check ").is_some_and(|rest| {
        rest.split_once(':')
            .is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

fn term(span: &str, is_test: &dyn Fn(&str) -> bool) -> Option<String> {
    let span = span.trim();
    if span.is_empty() || span.chars().any(|c| c.is_whitespace() || c.is_control()) {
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
        .any(|word| name.eq_ignore_ascii_case(word))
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
/// Files under `.adlc/` are left out. A repository without a commit has no hints.
pub(crate) fn search(
    top: &Path,
    terms: &[String],
    is_test: &dyn Fn(&str) -> bool,
) -> Result<Hints, Refusal> {
    let mut hints = Hints::default();
    if terms.is_empty() {
        return Ok(hints);
    }
    let mut args = vec![
        "-c",
        "core.quotePath=false",
        "grep",
        "-z",
        "-l",
        "-I",
        "-F",
        "--no-color",
        "--no-textconv",
    ];
    for term in terms {
        args.push("-e");
        args.push(term);
    }
    args.extend(["HEAD", "--", ".", ":(exclude).adlc"]);
    let output = crate::git::git_input(top, &args, &[])?;
    // Exit 1 means no match; any other failure, such as no commit yet, finds nothing.
    if !output.status.success() {
        return Ok(hints);
    }
    let paths = output
        .stdout
        .split(|byte| *byte == 0)
        .filter_map(|entry| std::str::from_utf8(entry).ok())
        .filter_map(|entry| entry.strip_prefix("HEAD:"))
        .filter(|path| !path.is_empty() && is_test(path));
    for path in paths {
        if hints.files.len() == MAX_HINTS {
            hints.truncated = true;
            break;
        }
        let term = first_term(top, path, terms).unwrap_or_else(|| terms[0].clone());
        hints.files.push((path.to_string(), term));
    }
    Ok(hints)
}

/// The first term that the committed file holds, for the refusal text.
fn first_term(top: &Path, path: &str, terms: &[String]) -> Option<String> {
    let spec = format!("HEAD:{path}");
    let output = crate::git::git_input(top, &["cat-file", "blob", &spec], &[]).ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    terms
        .iter()
        .find(|term| text.contains(term.as_str()))
        .cloned()
}

/// Refuse a plan that neither lists nor keeps each test file that the search finds.
pub(crate) fn check(top: &Path, run: &str) -> Result<(), Refusal> {
    let plan = crate::planning::checked_plan(top, run)?;
    let text = std::fs::read_to_string(top.join(format!(".adlc/changes/{run}/spec.md")))
        .unwrap_or_default();
    let is_test = crate::signals::test_path_matcher()?;
    let (terms, many_terms) = terms(&text, &is_test);
    let hints = search(top, &terms, &is_test)?;
    let listed = plan.spec.changed_test_paths();
    let kept = plan.spec.unchanged_test_paths();
    let missing: Vec<_> = hints
        .files
        .iter()
        .filter(|(path, _)| !listed.contains(&path.as_str()) && !kept.contains(&path.as_str()))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let named = missing
        .iter()
        .map(|(path, term)| format!("`{path}` (holds `{term}`)"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut next = String::from(
        "Read each file. If the plan changes what it expects, list it under ## Changed tests with a reason. Otherwise, add Unchanged: `<test file>`: <reason> under ### Test plan. Then call done.",
    );
    if hints.truncated || many_terms {
        next.push_str(
            " The search stopped early, so also read the other tests that use these names.",
        );
    }
    Err(Refusal::new(
        "not-ready",
        format!(
            "Existing tests use names that the spec names: {named}. The search is a hint, not proof."
        ),
        next,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rust_test(path: &str) -> bool {
        path.starts_with("tests/") && path.ends_with(".rs")
    }

    fn names(spec: &str) -> Vec<String> {
        terms(spec, &rust_test).0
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
    fn terms_stop_at_the_limit_and_say_so() {
        let spec: String = (0..MAX_TERMS + 3).map(|n| format!("`name_{n}` ")).collect();
        let (terms, truncated) = terms(&spec, &rust_test);
        assert_eq!(terms.len(), MAX_TERMS);
        assert!(truncated);
        let (_, truncated) = super::terms("`name_1` `name_1`", &rust_test);
        assert!(!truncated);
    }

    #[test]
    fn check_lines_need_a_number() {
        assert!(is_check_line("Check 12: `x`"));
        assert!(!is_check_line("Check the `legacy_rows` flag: it goes"));
    }
}
