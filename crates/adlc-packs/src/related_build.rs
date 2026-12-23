//! The command that `build` runs for changed files through the build form of a pack's related
//! form (contract §11.1, "Runner-related changes"). It reuses the related plans of "Mutation:
//! related tests", so package scripts and workspace options follow the same rules.
use crate::manifest::{Pack, RelatedBuild};
use crate::mutation::related::{NO_FORM, UNSAFE_WORD, Why, file_plans, literal};
use std::path::Path;

/// The one command that runs the tests related to the changed `files` for the configured
/// command `selected`, by the build form of the pack's related form (contract §11.1,
/// "Runner-related changes"). Each file gets the related plan of "Mutation: related tests", and
/// every plan must share its words before and after the file. Any file that the form cannot
/// trace, or that needs another command, gives why.
pub(crate) fn build_command(
    top: &Path,
    base: &str,
    packs: &[Pack],
    selected: &str,
    files: &[String],
) -> Result<String, Why> {
    if files.is_empty() {
        return Err(NO_FORM);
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
    Ok(command.join(" "))
}
