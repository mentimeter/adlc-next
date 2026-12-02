//! `removal-check` (contract §6): a new test must not use what the change removes, unless it
//! asserts that the removed behavior is gone.
use crate::refusal::Refusal;
use crate::steps::{CheckCtx, Outcome, Step};
use adlc_signals::{Diff, Removed};
use std::path::Path;

pub fn step() -> Step {
    Step {
        id: "removal-check",
        instruction: "Call done. The core reads the names and code files that the change removes, and the test lines that the change adds. A new test line must not use a removed name or file, unless its test asserts that the removed behavior is gone. If done refuses, dispatch the builder to delete each listed test, or to rewrite it so that it asserts the absence. Commit only the files you changed, with `git add -- <paths>` and then `git commit -m \"<message>\" -- <paths>`, each run alone from the repository root. Then call done again.",
        may_write: adlc_packs::steps::may_write_test_first(),
        why: "A test of removed behavior adds work and protects nothing.",
        check,
        dispatch: None,
    }
}

/// The most findings that one refusal lists.
const LISTED: usize = 10;
/// The lines before and after a reference that can hold the absence assertion.
const WINDOW: usize = 3;

fn check(ctx: &CheckCtx) -> Outcome {
    if !ctx.on_done {
        return Outcome::Continue;
    }
    let refused = |refusal: Refusal| Outcome::NotReady {
        message: refusal.message,
        next: refusal.next,
    };
    let diff = match run_diff(ctx) {
        Ok(diff) => diff,
        Err(refusal) => return refused(refusal),
    };
    let is_test = match crate::signals::test_path_matcher() {
        Ok(is_test) => is_test,
        Err(refusal) => return refused(refusal),
    };
    let used = |word: &str| still_used(ctx.top, word, &is_test);
    let findings = match findings(&diff, &is_test, &used) {
        Ok(findings) => findings,
        Err(refusal) => return refused(refusal),
    };
    let _ = crate::state::append_log(
        ctx.state_dir,
        &serde_json::json!({"event":"removal-check","findings":findings.len()}),
    );
    if findings.is_empty() {
        return Outcome::Pass;
    }
    Outcome::NotReady {
        message: message(&findings),
        next: NEXT.into(),
    }
}

pub(crate) const NEXT: &str = "Delete each listed test, or rewrite it to assert that the removed behavior is gone, for example that the call fails or the name is absent. Commit only the files you changed, then call done.";

/// The committed change from the run base to `HEAD`.
fn run_diff(ctx: &CheckCtx) -> Result<Diff, Refusal> {
    let st = crate::state::load_from_dir(ctx.state_dir, ctx.run)?;
    let base = crate::signals::recorded_run_base(ctx.top, ctx.state_dir, st.signal_base.as_ref())?;
    let base = match base {
        Some(base) => base,
        None => adlc_packs::changes::empty_tree(ctx.top)
            .map_err(|e| Refusal::new("removal-check", e.message, e.next))?,
    };
    adlc_signals::diff_between(ctx.top, &base, "HEAD").map_err(|error| {
        Refusal::new(
            "removal-check",
            format!("Cannot read the change from the run base to HEAD: {error}."),
            "Check that git can read the run base and HEAD, then call done.",
        )
    })
}

/// A new test line that uses a removed name or file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Finding {
    pub path: String,
    pub line: usize,
    pub uses: String,
    pub removed_by: String,
}

fn message(findings: &[Finding]) -> String {
    let mut text = String::from(
        "New test lines use what the change removes, and their tests do not assert that it is gone:",
    );
    for finding in findings.iter().take(LISTED) {
        text.push_str(&format!(
            "\n- `{}` line {} uses `{}`, {}.",
            finding.path, finding.line, finding.uses, finding.removed_by
        ));
    }
    if findings.len() > LISTED {
        text.push_str(&format!("\n- and {} more.", findings.len() - LISTED));
    }
    text
}

/// One thing that the change removes, as test text can name it.
struct Reference {
    needle: String,
    /// A name matches only as a whole identifier. A path matches anywhere in the line.
    word: bool,
    removed_by: String,
}

fn references(
    removed: &Removed,
    used: &dyn Fn(&str) -> Result<bool, Refusal>,
) -> Result<Vec<Reference>, Refusal> {
    let mut out = vec![];
    for gone in &removed.names {
        if !used(&gone.name)? {
            out.push(Reference {
                needle: gone.name.clone(),
                word: true,
                removed_by: format!("which `{}` no longer defines", gone.path),
            });
        }
    }
    for path in &removed.files {
        let removed_by = format!("which the change deletes as `{path}`");
        let name = path.rsplit('/').next().unwrap_or(path);
        let stem = name.split('.').next().unwrap_or(name);
        let without_extension = path
            .rsplit_once('.')
            .map_or(path.as_str(), |(head, _)| head);
        out.push(Reference {
            needle: without_extension.to_owned(),
            word: false,
            removed_by: removed_by.clone(),
        });
        if stem.chars().count() >= 3 && !used(stem)? {
            out.push(Reference {
                needle: stem.to_owned(),
                word: true,
                removed_by,
            });
        }
    }
    Ok(out)
}

/// The new test lines in `diff` that use a removed name or file without asserting its absence.
pub(crate) fn findings(
    diff: &Diff,
    is_test: &dyn Fn(&str) -> bool,
    used: &dyn Fn(&str) -> Result<bool, Refusal>,
) -> Result<Vec<Finding>, Refusal> {
    let removed = adlc_signals::removed(diff);
    if removed.is_empty() {
        return Ok(vec![]);
    }
    let references = references(&removed, used)?;
    let mut out = vec![];
    for file in &diff.files {
        if !is_test(&file.path) || file.binary || file.new_link {
            continue;
        }
        let Some(new) = file.new.as_deref() else {
            continue;
        };
        let lines: Vec<&str> = new.lines().collect();
        for index in added_lines(file.old.as_deref().unwrap_or_default(), &lines) {
            let line = lines[index];
            let Some(reference) = references.iter().find(|r| mentions(line, r)) else {
                continue;
            };
            let from = index.saturating_sub(WINDOW);
            let to = (index + WINDOW + 1).min(lines.len());
            if lines[from..to].iter().any(|line| asserts_absence(line)) {
                continue;
            }
            out.push(Finding {
                path: file.path.clone(),
                line: index + 1,
                uses: reference.needle.clone(),
                removed_by: reference.removed_by.clone(),
            });
        }
    }
    Ok(out)
}

/// The indexes of lines in `new` that `old` lacks. A second copy of an old line is new.
fn added_lines(old: &str, new: &[&str]) -> Vec<usize> {
    let mut counts = std::collections::HashMap::new();
    for line in old.lines() {
        *counts.entry(line).or_insert(0usize) += 1;
    }
    new.iter()
        .enumerate()
        .filter_map(|(index, line)| match counts.get_mut(line) {
            Some(count) if *count > 0 => {
                *count -= 1;
                None
            }
            _ => Some(index),
        })
        .collect()
}

fn name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn mentions(line: &str, reference: &Reference) -> bool {
    if !reference.word {
        return line.contains(&reference.needle);
    }
    line.match_indices(&reference.needle).any(|(at, found)| {
        line[..at].chars().next_back().is_none_or(|c| !name_char(c))
            && line[at + found.len()..]
                .chars()
                .next()
                .is_none_or(|c| !name_char(c))
    })
}

/// Words that mark an assertion of absence, in ASCII lowercase.
const ABSENCE_WORDS: &[&str] = &[
    "not",
    "none",
    "null",
    "nil",
    "undefined",
    "err",
    "is_err",
    "is_none",
    "iserr",
    "throw",
    "throws",
    "tothrow",
    "raise",
    "raises",
    "assertraises",
    "reject",
    "rejects",
    "absent",
    "missing",
    "removed",
    "gone",
    "unknown",
    "notfound",
    "not_found",
    "false",
    "falsy",
    "tobefalsy",
    "tobenull",
    "tobeundefined",
    "assertfalse",
    "assertnotin",
    "assertisnone",
    "404",
];
/// Marks of a negated assertion that are not words.
const ABSENCE_MARKS: &[&str] = &["(!", " !", "!=", "assert_ne"];

/// Whether a line holds a mark of an assertion that something is gone.
pub(crate) fn asserts_absence(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    ABSENCE_MARKS.iter().any(|mark| lower.contains(mark))
        || lower
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|word| ABSENCE_WORDS.contains(&word))
}

/// Whether a code file at `HEAD` that is not a test still uses `word`. Then the name is not
/// removed from the repository, and a test may use it.
fn still_used(top: &Path, word: &str, is_test: &dyn Fn(&str) -> bool) -> Result<bool, Refusal> {
    let mut command = adlc_evidence::git_read_command(top)
        .map_err(|e| Refusal::new("trusted-git", e.message, e.next))?;
    command.args(["grep", "-l", "-w", "-F", "-e", word, "HEAD", "--"]);
    let output = adlc_evidence::git_output(&mut command, &[]).map_err(|error| {
        Refusal::new(
            "removal-check",
            format!("Cannot search HEAD for `{word}`: {error}."),
            "Check that git can read HEAD, then call done.",
        )
    })?;
    match output.status.code() {
        Some(0) => {}
        Some(1) => return Ok(false),
        _ => {
            return Err(Refusal::new(
                "removal-check",
                format!(
                    "Cannot search HEAD for `{word}`: {}",
                    crate::signals::git_stderr("git grep", &output.stderr)
                ),
                "Check that git can read HEAD, then call done.",
            ));
        }
    }
    Ok(String::from_utf8_lossy(&output.stdout).lines().any(|line| {
        let path = line.strip_prefix("HEAD:").unwrap_or(line);
        adlc_signals::code_file(path) && !is_test(path) && !adlc_signals::test_like(path)
    }))
}

#[cfg(test)]
mod tests;
