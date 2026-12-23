//! A kept related selection that the build form of a related form made (contract, "Mutation:
//! related tests", "A kept command of a build form").
//!
//! `build` makes one command for all changed files from a configured command, such as
//! `npx vitest run`, with the build form of the pack's related form. That command matches no
//! related form. So the core finds the configured command that makes the same words for the
//! mutated file, and the file gets the related plan of that command: its own related command,
//! the switched build and the early stop. Every rule comes from the pack's data.
use super::*;
use adlc_ticket::program::words;
use std::collections::BTreeSet;

/// The configured command of `candidates` whose build form made `kept` for a set of files that
/// holds `file`, if any. The kept command must be exactly the words before the file, the build
/// form's arguments with one or more files in place of `{files}`, and the kept words.
pub(crate) fn source<'a>(
    top: &Path,
    base: &str,
    packs: &[Pack],
    kept: &str,
    candidates: &'a [String],
    file: &str,
) -> Option<&'a str> {
    let kept = rendered(kept)?;
    candidates
        .iter()
        .find(|candidate| made_by(top, base, packs, &kept, candidate, file))
        .map(String::as_str)
}

/// The words of `command`, each as one literal word, as the core renders them.
fn rendered(command: &str) -> Option<Vec<String>> {
    words(command)
        .ok()?
        .iter()
        .map(|word| (!word.assignment_ok).then(|| related::literal(&word.text))?)
        .collect()
}

/// Whether the build form of the related plan of `file` for `candidate` makes `kept`.
fn made_by(
    top: &Path,
    base: &str,
    packs: &[Pack],
    kept: &[String],
    candidate: &str,
    file: &str,
) -> bool {
    let (plans, _) = related::file_plans(top, Some(base), packs, candidate, BTreeSet::from([file]));
    let Some(plan) = plans.get(file) else {
        return false;
    };
    let (Some(build), Some(word)) = (&plan.build, &plan.file_word) else {
        return false;
    };
    let Some(middle) = kept
        .strip_prefix(plan.prefix.as_slice())
        .and_then(|rest| rest.strip_suffix(plan.keep.as_slice()))
    else {
        return false;
    };
    // A word of the form that the kept words already hold is left out, as at `build`.
    let Some(pattern) = build
        .args
        .iter()
        .filter(|arg| *arg == "{files}" || !plan.keep.contains(arg))
        .map(|arg| {
            if arg == "{files}" {
                Some(arg.clone())
            } else {
                related::literal(arg)
            }
        })
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let Some(at) = pattern.iter().position(|arg| arg == "{files}") else {
        return false;
    };
    let (before, after) = (&pattern[..at], &pattern[at + 1..]);
    middle
        .strip_prefix(before)
        .and_then(|rest| rest.strip_suffix(after))
        .is_some_and(|files| files.contains(word))
}

/// The configured commands that a kept command of a build form can come from: the selected
/// commands of the change and `test.command`, which a derived scope comes from.
pub(crate) fn candidates(ctx: &Ctx, files: &[String]) -> Result<Vec<String>, PackError> {
    let mut found: Vec<String> = Vec::new();
    if let Some(selected) =
        config::select_test_command(ctx.top, config::At::Run(ctx.run_dir), files)?
    {
        found.extend(selected.commands().into_iter().map(str::to_owned));
    }
    if let Some(command) = config::test_command(ctx.top, config::At::Run(ctx.run_dir))?
        && !found.contains(&command)
    {
        found.push(command);
    }
    Ok(found)
}
