//! The command that `build` runs for changed files through the build form of a pack's related
//! form (contract §11.1, "Runner-related changes" and "Left-out packages"). It reuses the
//! related plans of "Mutation: related tests", so package scripts and workspace options follow
//! the same rules.
use crate::manifest::{Pack, RelatedBuild, RelatedForm};
use crate::mutation::leave_out::{self, EVERY_PACKAGE, NO_PACKAGES};
use crate::mutation::related::{NO_FORM, UNSAFE_WORD, Why, file_plans, leave_out_form, literal};
use std::path::Path;

/// The reason of a command that the core selects with a build form that relates files.
pub(crate) const RELATED_REASON: &str =
    "changed files and the tests that the runner relates to them";
/// The reason of a command that the core selects with a build form that leaves out packages.
pub(crate) const LEFT_OUT_REASON: &str =
    "changed files and the workspace packages that can reach them";

/// The one command that runs the tests related to the changed `files` for the configured
/// command `selected`, by the build form of the pack's related form, and its reason (contract
/// §11.1, "Runner-related changes" and "Left-out packages"). Each file gets the related plan of
/// "Mutation: related tests", and every plan must share its words before and after the file.
/// Any file that the form cannot trace, or that needs another command, gives why.
pub(crate) fn build_command(
    top: &Path,
    base: &str,
    packs: &[Pack],
    selected: &str,
    files: &[String],
) -> Result<(String, &'static str), Why> {
    if files.is_empty() {
        return Err(NO_FORM);
    }
    // A pack whose tests are selected by package reads the imports of its source files.
    if let Some(found) = crate::go_imports::command(top, packs, selected, files) {
        return found;
    }
    if let Some(rule) = leave_out_form(packs, selected, &files[0]) {
        return left_out_command(top, packs, rule, selected, files);
    }
    for file in files {
        if adlc_signals::test_support(file) {
            return Err("a changed file is test support, which a related run cannot trace");
        }
    }
    let (plans, why) = file_plans(
        top,
        Some(base),
        packs,
        selected,
        files.iter().map(String::as_str).collect(),
    );
    if let Some(why) = why {
        return Err(why);
    }
    let mut shared: Option<(&[String], &[String], &RelatedBuild)> = None;
    let mut words: Vec<&str> = Vec::new();
    for file in files {
        let plan = plans.get(file).ok_or(NO_FORM)?;
        let build = plan
            .build
            .as_ref()
            .ok_or("the related form of the pack has no build form")?;
        if adlc_paths::glob::any_match(&build.build_files, file) {
            return Err("a changed file is a build file that a related run cannot trace");
        }
        let word = plan.file_word.as_deref().ok_or(NO_FORM)?;
        let own = (plan.prefix.as_slice(), plan.keep.as_slice(), build);
        match shared {
            None => shared = Some(own),
            Some(first) if first == own => {}
            Some(_) => return Err("the changed files need different related commands"),
        }
        if !words.contains(&word) {
            words.push(word);
        }
    }
    let (prefix, keep, build) = shared.ok_or(NO_FORM)?;
    let mut command: Vec<String> = prefix.to_vec();
    for word in &build.args {
        if word == "{files}" {
            command.extend(words.iter().map(|word| (*word).to_owned()));
        } else if !keep.contains(word) {
            command.push(literal(word).ok_or(UNSAFE_WORD)?);
        }
    }
    command.extend(keep.iter().cloned());
    Ok((command.join(" "), RELATED_REASON))
}

/// The selected command with the words of the form's `leaveOut` for each package that no file
/// of `files` can reach. When every package can reach a changed file, or the core cannot read
/// the packages, the command is the selected command, and the reason says why.
fn left_out_command(
    top: &Path,
    packs: &[Pack],
    rule: &RelatedForm,
    selected: &str,
    files: &[String],
) -> Result<(String, &'static str), Why> {
    let leave = rule.leave_out.as_ref().ok_or(NO_FORM)?;
    let build = rule.build.as_ref().ok_or(NO_FORM)?;
    for file in files {
        let Some(own) = leave_out_form(packs, selected, file) else {
            return Err(if packs.iter().any(|pack| pack.owns(file)) {
                "the changed files need different related commands"
            } else {
                "no pack owns the file"
            });
        };
        if !std::ptr::eq(own, rule) {
            return Err("the changed files need different related commands");
        }
        if adlc_paths::glob::any_match(&build.build_files, file) {
            return Err("a changed file is a build file that a related run cannot trace");
        }
    }
    let selected = selected.trim();
    match leave_out::build_words(top, leave, files) {
        Ok(words) => Ok((format!("{selected} {}", words.join(" ")), LEFT_OUT_REASON)),
        Err(why) if why == EVERY_PACKAGE || why == NO_PACKAGES => Ok((selected.to_owned(), why)),
        Err(why) => Err(why),
    }
}
