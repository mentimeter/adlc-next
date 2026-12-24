//! The switched build for a selected command that no related form matches, such as a chain
//! of kept related commands (contract, "Mutation: switched build", "A selected command
//! without a related form").
//!
//! The core joins the parts of the selected command that test the package of a mutated file
//! into one full command. That command runs at least every test that the parts run, so a
//! survivor of the full command also survives the selected command, and a kill is a failed
//! test of that package. Every rule comes from the pack's data: the runner of its related
//! form with a package, the words that select a package or a unit, the kept options, and
//! the `--` that starts the words of the pack's `stopAt.alone`.
use super::*;
use adlc_ticket::program::words;
use std::collections::BTreeSet;

/// The full command of one file on the switched build, when the selected command has no
/// related form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeptFull {
    /// The runner, the package, the kept options and, after `--`, the name filters.
    pub command: String,
    /// The words at the end of `command` that other words go before: the kept options, then
    /// `--` and the name filters.
    pub keep: Vec<String>,
    /// The words that select the test units of the parts. Empty when a part runs every unit.
    pub targets: Vec<String>,
    /// Whether the tests that are no unit run too, as with a part that names no unit.
    pub rest: bool,
    /// Whether a part that tests only other packages stays out of `command`. A mutant that
    /// survives `command` then runs the classic path, which runs every part.
    pub foreign: bool,
}

/// Why no file of a selected command without a related form gets a switch form.
pub(crate) const NO_PACKAGE_FORM: &str = "the test command matches no related form of the pack, and the pack has no form with a package and a switch";

/// The full command of `file` on the switched build, from the parts of `selected`, or why
/// there is none.
pub(crate) fn kept_full(
    top: &Path,
    pack: &Pack,
    file: &str,
    selected: &str,
) -> Result<(KeptFull, manifest::Switch), String> {
    let Some((rule, form)) = pack.mutation.related.iter().find_map(|rule| {
        let form = rule.switch.as_ref().filter(|form| form.files.is_none())?;
        rule.package.as_ref()?;
        Some((rule, form))
    }) else {
        return Err(NO_PACKAGE_FORM.into());
    };
    let separator = pack
        .mutation
        .stop_at
        .as_ref()
        .and_then(|stop| stop.alone.first())
        .filter(|word| *word == "--")
        .ok_or("the pack's stopAt.alone does not start with `--`")?;
    let package = rule
        .package
        .as_ref()
        .and_then(|key| related::nearest_package(top, file, key))
        .map(|(_, name)| name)
        .ok_or("the core cannot read the package name of the file")?;
    let options = rule
        .options
        .as_ref()
        .ok_or("the related form of the pack names no options")?;
    let parts = command::chain_parts(selected).unwrap_or_else(|| vec![selected.to_owned()]);
    let mut runner: Option<Vec<String>> = None;
    let mut keep = BTreeSet::new();
    let mut targets: Vec<Vec<String>> = Vec::new();
    let mut every_unit = false;
    let mut filters = BTreeSet::new();
    let mut unfiltered = false;
    let mut foreign = false;
    for part in &parts {
        let words = words(part).map_err(|_| format!("`{part}` cannot be read as plain words"))?;
        if words.iter().any(|word| word.assignment_ok) {
            return Err(format!("`{part}` sets a variable"));
        }
        let end = rule.ends_with.len();
        if words.len() < end || !related::matches_words(&words[..end], &rule.ends_with) {
            return Err(format!(
                "`{part}` does not start with the runner of the pack"
            ));
        }
        let head = words[..end]
            .iter()
            .map(|word| related::literal(&word.text))
            .collect::<Option<Vec<_>>>()
            .ok_or("a word of the test command cannot be passed on as one plain word")?;
        if runner.as_ref().is_some_and(|known| *known != head) {
            return Err("the parts of the test command start with other runners".into());
        }
        runner = Some(head);
        let mut packages = Vec::new();
        let mut units = Vec::new();
        let mut names = Vec::new();
        let mut kept_words = Vec::new();
        let mut rest = words[end..].iter().map(|word| word.text.as_str());
        let mut after = false;
        while let Some(word) = rest.next() {
            if after {
                if word.starts_with('-') {
                    return Err(format!(
                        "`{part}` passes an option to the test program: `{word}`"
                    ));
                }
                names.push(word.to_owned());
            } else if word == separator {
                after = true;
            } else if options.keep.iter().any(|kept| kept == word) {
                kept_words.push(word.to_owned());
            } else if options.select.iter().any(|select| select == word) {
                packages.push(rest.next().ok_or(format!("`{part}` ends after `{word}`"))?);
            } else if let Some(unit) = unit_words(form, word, &mut rest) {
                units.push(unit.ok_or(format!("`{part}` ends after `{word}`"))?);
            } else if word.starts_with('-') {
                return Err(format!(
                    "`{part}` has an option that the pack does not allow: `{word}`"
                ));
            } else if names.is_empty() {
                // A name before the separator is a filter of the test program too.
                names.push(word.to_owned());
            } else {
                return Err(format!("`{part}` names more than one filter before `--`"));
            }
        }
        // A part of only other packages stays out of the full command, and survivors go to
        // the classic path.
        if !packages.is_empty() && !packages.contains(&package.as_str()) {
            foreign = true;
            continue;
        }
        if packages != [package.as_str()] {
            return Err(format!(
                "`{part}` does not test exactly the package `{package}` of the file"
            ));
        }
        keep.extend(kept_words);
        if units.is_empty() {
            every_unit = true;
        }
        for unit in units {
            if !targets.contains(&unit) {
                targets.push(unit);
            }
        }
        if names.is_empty() {
            unfiltered = true;
        }
        filters.extend(names);
    }
    let runner = runner.ok_or("the test command has no part")?;
    if targets.is_empty() && !every_unit {
        return Err(format!(
            "no part of the test command tests the package `{package}` of the file"
        ));
    }
    let mut tail = keep.into_iter().collect::<Vec<_>>();
    // A part without a filter runs every test of its units, so the joined command keeps none.
    if !unfiltered {
        tail.push(separator.clone());
        tail.extend(filters);
    }
    let tail = tail
        .iter()
        .map(|word| related::literal(word))
        .collect::<Option<Vec<_>>>()
        .ok_or("a word of the test command cannot be passed on as one plain word")?;
    let mut command = runner;
    for word in rule.args.iter().skip(rule.ends_with.len() - 1) {
        command.push(
            related::literal(if word == "{package}" { &package } else { word })
                .ok_or("a word of the test command cannot be passed on as one plain word")?,
        );
    }
    command.extend(tail.iter().cloned());
    let targets = if every_unit {
        Vec::new()
    } else {
        targets.concat()
    };
    Ok((
        KeptFull {
            command: command.join(" "),
            keep: tail,
            targets,
            rest: every_unit,
            foreign,
        },
        form.clone(),
    ))
}

/// The words of one unit that start with `word`, from the units of the switch form: `None`
/// when no unit starts with it, and `Some(None)` when the command ends before its name.
fn unit_words<'a>(
    form: &manifest::Switch,
    word: &str,
    rest: &mut impl Iterator<Item = &'a str>,
) -> Option<Option<Vec<String>>> {
    let select = form
        .units
        .values()
        .find(|select| select.first().is_some_and(|first| first == word))?;
    let mut unit = vec![word.to_owned()];
    for expected in &select[1..] {
        if expected == "{name}" {
            match rest.next() {
                Some(name) if !name.starts_with('-') => unit.push(name.to_owned()),
                _ => return Some(None),
            }
        } else {
            match rest.next() {
                Some(next) if next == expected => unit.push(next.to_owned()),
                _ => return Some(None),
            }
        }
    }
    Some(Some(unit))
}

/// Gives each pending file that no related form plans a switch form and a full command from
/// the parts of `selected`, the kept related selection. A file whose pack can switch but gets
/// no full command leaves the first reason in `no_switch`.
pub(crate) fn add(
    prepared: &mut related::Prepared,
    top: &Path,
    packs: &[Pack],
    selected: &str,
    mutants: &[Mutant],
) {
    for mutant in mutants.iter().filter(|m| m.outcome == "pending") {
        let file = &mutant.file;
        if prepared.plans.contains_key(file)
            || prepared.switch.contains_key(file)
            || prepared.kept.contains_key(file)
        {
            continue;
        }
        // Only a pack that can build mutants behind switches says why it does not.
        let Some(pack) = packs.iter().find(|pack| {
            pack.owns(file)
                && pack
                    .mutation
                    .related
                    .iter()
                    .any(|rule| rule.switch.is_some())
        }) else {
            continue;
        };
        match kept_full(top, pack, file, selected) {
            Ok((full, form)) => {
                prepared.switch.insert(file.clone(), form);
                prepared.kept.insert(file.clone(), full);
            }
            Err(reason) => {
                prepared.no_switch.get_or_insert(reason);
                prepared.no_switch_files.insert(file.clone());
            }
        }
    }
}
