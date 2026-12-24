//! Runner results at `build` (contract §11.1, "Runner results at `build`").
//!
//! A pack can name test runner commands that report each test file themselves. When a
//! `build` test command has such a form, the core appends the reporter arguments of the
//! pack and reads the results file that the runner writes. This module finds the form of a
//! command and decides which frozen test files each command must prove.
use crate::{
    manifest::{Pack, RunnerForm},
    mutation::related::{literal, match_prefix, matches_words},
    static_commands, test_proof,
    test_record::FrozenFile,
};
use adlc_ticket::program::{Word, words};
use std::{collections::BTreeMap, path::Path};

/// The placeholder for the results file in the arguments of a runner form.
const RESULTS: &str = "{results}";

/// How the core asks one test command for runner results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ask {
    /// The words between the command and the runner arguments. `--` for an npm script.
    pub separator: Vec<String>,
    /// The arguments of the form. One of them holds [`RESULTS`].
    pub args: Vec<String>,
    /// The format of the results file.
    pub format: String,
    /// The frozen test files that the runner must report.
    pub files: Vec<String>,
    /// The markers with which a test file leaves its own tests out: the focus and skip
    /// markers of the pack, then the skip markers of the form.
    pub skip_markers: Vec<String>,
    /// How the core reads the failed tests from the output at `test-first`, such as `pytest`.
    pub failure_summary: Option<String>,
    /// The folder where the runner runs, from its `folderOption`. `""` for the repository root.
    pub dir: String,
}

impl Ask {
    /// The arguments that follow the configured command, with `results` as the results file.
    pub(crate) fn args(&self, results: &Path) -> Vec<String> {
        let results = results.to_string_lossy();
        self.separator
            .iter()
            .cloned()
            .chain(self.args.iter().map(|arg| arg.replace(RESULTS, &results)))
            .collect()
    }

    /// `command` and then the arguments, as one command text. Each argument is a literal
    /// word. `None` when an argument cannot be written as one.
    pub(crate) fn command(&self, command: &str, results: &Path) -> Option<String> {
        let mut text = command.trim_end().to_string();
        for arg in self.args(results) {
            text.push(' ');
            text.push_str(&literal(&arg)?);
        }
        Some(text)
    }

    /// The arguments as the refusal shows them, with the placeholder for the file.
    pub(crate) fn shown(&self) -> String {
        self.args.join(" ")
    }
}

/// Whether a word of a command sets an option that the form sets itself. `--name`,
/// `--name=value` and `--name.key=value` set the option `--name`.
pub(crate) fn refused(form: &RunnerForm, word: &str) -> bool {
    word == "--"
        || form.refuse_args.iter().any(|option| {
            word.strip_prefix(option.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(['=', '.']))
        })
}

/// The form of the words `args` when they are a plain runner command of `pack`, and the folder
/// where the runner runs, `""` for the repository root: nothing or one of the pack's prefixes,
/// then the words of a form, then arguments that set none of the options of the form. Without
/// `prefixes`, the runner must be the first word. A form with a `folderOption` can have that
/// option with a folder between its program and its other words, such as `go -C backend test`.
pub(crate) fn plain<'a>(
    pack: &'a Pack,
    args: &[Word],
    prefixes: bool,
) -> Option<(&'a RunnerForm, String)> {
    let runners = &pack.test.runners;
    let starts: Vec<usize> = std::iter::once(0)
        .chain(
            runners
                .prefixes
                .iter()
                .filter(|prefix| {
                    prefixes
                        && args
                            .get(..prefix.len())
                            .is_some_and(|words| match_prefix(words, prefix).is_some())
                })
                .map(Vec::len),
        )
        .collect();
    runners.forms.iter().find_map(|form| {
        starts.iter().find_map(|start| {
            let (end, dir) = form_end(form, args, *start)?;
            args[end..]
                .iter()
                .all(|word| !refused(form, &word.text))
                .then_some((form, dir))
        })
    })
}

/// The end of the words of `form` in `args` from `start`, and the folder that its
/// `folderOption` names, `""` without one. `None` when the words do not match or the folder is
/// not a plain folder inside the repository.
fn form_end(form: &RunnerForm, args: &[Word], start: usize) -> Option<(usize, String)> {
    let end = start + form.words.len();
    if args
        .get(start..end)
        .is_some_and(|words| matches_words(words, &form.words))
    {
        return Some((end, String::new()));
    }
    let option = form.folder_option.as_deref()?;
    let (program, rest) = form.words.split_first()?;
    if !args
        .get(start..=start)
        .is_some_and(|word| matches_words(word, std::slice::from_ref(program)))
    {
        return None;
    }
    let next = args.get(start + 1)?;
    let (dir, after) = if next.text == option {
        (args.get(start + 2)?.text.as_str(), start + 3)
    } else {
        (
            next.text.strip_prefix(option)?.strip_prefix('=')?,
            start + 2,
        )
    };
    let dir = plain_folder(dir)?;
    let end = after + rest.len();
    args.get(after..end)?
        .iter()
        .map(|word| &word.text)
        .eq(rest.iter())
        .then_some((end, dir))
}

/// `dir` as a folder from the repository root without `./` or a trailing `/`, `""` for the root.
/// `None` when it is absolute, leaves the root or holds a `\` or a character outside plain names.
fn plain_folder(dir: &str) -> Option<String> {
    if dir.is_empty()
        || dir.starts_with('/')
        || !dir
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
    {
        return None;
    }
    let mut parts = Vec::new();
    for part in dir.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// `command` with the test files `files`, when a runner form of a built-in pack narrows it
/// (contract §11.1, "Supported narrowing"). The words before the runner are nothing or one of
/// the pack's prefixes without a folder, the words after it are options that the form lists in
/// `narrowOptions`, and each file is a test file of the form. The files are repository paths,
/// and the command runs at the repository root. `None` otherwise.
pub(crate) fn with_test_files(command: &str, files: &[String]) -> Option<String> {
    if files.is_empty() || command.chars().any(|c| c.is_control() && c != '\t') {
        return None;
    }
    let args = program_words(command)?;
    let packs = crate::manifest::builtin().ok()?;
    let narrows = packs.iter().any(|pack| {
        let runners = &pack.test.runners;
        let starts: Vec<usize> = std::iter::once(0)
            .chain(
                runners
                    .prefixes
                    .iter()
                    .filter(|prefix| {
                        // A prefix that names a folder runs elsewhere than the root.
                        args.get(..prefix.len())
                            .is_some_and(|words| match_prefix(words, prefix) == Some(None))
                    })
                    .map(Vec::len),
            )
            .collect();
        runners.forms.iter().any(|form| {
            let Some(options) = &form.narrow_options else {
                return false;
            };
            starts.iter().any(|start| {
                let end = start + form.words.len();
                args.get(*start..end)
                    .is_some_and(|words| matches_words(words, &form.words))
                    && args[end..].iter().all(|word| options.contains(&word.text))
                    && files.iter().all(|file| {
                        form.files
                            .iter()
                            .any(|pattern| adlc_paths::glob::matches(pattern, file))
                    })
            })
        })
    });
    if !narrows {
        return None;
    }
    let mut result = command.trim_end().to_owned();
    for file in files {
        if file.is_empty() || file.starts_with('/') || file.split('/').any(|part| part == "..") {
            return None;
        }
        result.push(' ');
        result.push_str(&literal(&format!("./{file}"))?);
    }
    words(&result).ok()?;
    Some(result)
}

/// The words of `command` after its variable assignments.
pub(crate) fn program_words(command: &str) -> Option<Vec<Word>> {
    let mut all = words(command).ok()?;
    let program = all.iter().position(|word| !word.assignment_ok)?;
    Some(all.split_off(program))
}

/// Whether the text of a package script is plain words. The package manager gives the text
/// to a shell, so any other character can change what the appended arguments mean.
pub(crate) fn plain_script(text: &str) -> bool {
    !text.trim().is_empty()
        && text.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, ' ' | '-' | '_' | '.' | '/' | '=' | ':' | '@' | ',' | '+')
        })
}

/// How the core asks `command` for the runner results of `pack`, or `None` when the
/// command has no form that the core knows.
///
/// - A command that runs the runner itself asks with the arguments of the form.
/// - A command that runs a package script asks through the package manager, when the text of
///   the script at the run base is a plain runner command and the working tree holds the
///   same text.
pub(crate) fn ask(top: &Path, base: &str, pack: &Pack, command: &str) -> Option<Ask> {
    // A pack that steps aside claims no test command (contract §11.1, "Packs that step aside").
    if pack.test.runners.forms.is_empty() || static_commands::set_aside(top, base, pack).is_some() {
        return None;
    }
    let found = |(form, dir): (&RunnerForm, String), separator: &[&str]| Ask {
        dir,
        separator: separator.iter().map(|word| (*word).to_string()).collect(),
        args: form.args.clone(),
        format: form.results.clone(),
        files: form.files.clone(),
        skip_markers: pack
            .test_focus_skip_markers
            .iter()
            .chain(&form.skip_markers)
            .cloned()
            .collect(),
        failure_summary: form.failure_summary.clone(),
    };
    let args = program_words(command)?;
    let Some(script) = test_proof::script_of(command) else {
        return plain(pack, &args, true).map(|form| found(form, &[]));
    };
    let texts = static_commands::script_texts(top, base, &script.file, &script.name)?;
    // A working manifest that cannot be read may hold any script.
    if texts.working_unreadable {
        return None;
    }
    match (&texts.base, &texts.working) {
        // `pnpm vitest run` runs the program `vitest` when the package has no script of
        // that name. The runner must follow the manager with no option between them.
        (None, None)
            if script.bare
                && !script.folder_option
                && args.get(1).is_some_and(|word| word.text == script.name) =>
        {
            plain(pack, &args[1..], false).map(|form| found(form, &[]))
        }
        (Some(before), Some(after)) if texts.in_base && before == after => {
            let (separator, trailing) = script_pass_through(&script, &args)?;
            if !plain_script(before) {
                return None;
            }
            let script = program_words(before)?;
            let form = plain(pack, &script, true)?;
            if trailing.iter().any(|word| refused(form.0, &word.text)) {
                return None;
            }
            Some(found(form, separator))
        }
        _ => None,
    }
}

/// The separator before appended runner arguments and the existing trailing arguments that
/// the package manager passes through to `script`, or `None` when the command cannot safely
/// take extra runner arguments.
fn script_pass_through<'a>(
    script: &test_proof::Script,
    args: &'a [Word],
) -> Option<(&'static [&'static str], &'a [Word])> {
    if script.rest == 0 {
        return Some((script.pass_through()?, &[]));
    }
    let start = args.len().checked_sub(script.rest)?;
    let rest = &args[start..];
    match script.manager.as_str() {
        // npm already has `--` before its pass-through arguments, so do not add a second `--`.
        "npm" => match rest.split_first() {
            Some((first, tail)) if first.text == "--" => Some((&[], tail)),
            _ => None,
        },
        "pnpm" | "yarn" => Some((&[], rest)),
        "bun" if !script.folder_option => Some((&[], rest)),
        _ => None,
    }
}

/// The format of the failure summary of `command` at `test-first`: the `failureSummary` of
/// the runner form of the first built-in pack that knows the command (contract §6,
/// "`test-first`: pytest outcomes"). `None` when no pack knows the command or its form names
/// none.
pub(crate) fn failure_summary(
    top: &Path,
    base: &str,
    packs: &[Pack],
    command: &str,
) -> Option<String> {
    packs
        .iter()
        .find_map(|pack| ask(top, base, pack, command))
        .and_then(|ask| ask.failure_summary)
}

/// One frozen test file that a runner command must report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Required {
    pub path: String,
    /// The indexes of the test commands that cover the file and that the core asks.
    pub runs: Vec<usize>,
    /// The markers with which the file can leave its own tests out.
    pub skip_markers: Vec<String>,
}

/// `None` when the frozen test file `path` itself holds none of `markers`. Otherwise
/// whether its frozen bytes skip each of its tests ([`crate::whole_skip::skips_each_test`]).
///
/// A file with a marker leaves some of its own tests out. The core reads the file only when
/// its bytes are the frozen bytes. A file that changed since the freeze, or that the core
/// cannot read, holds none. The match is the match of the `test-first` focus and skip check
/// ([`adlc_paths::focus_markers`]).
pub(crate) fn frozen_marker(
    frozen: &crate::test_record::Frozen,
    top: &Path,
    path: &str,
    markers: &[String],
) -> Option<Result<(), String>> {
    let bytes = frozen.read_matching(top, path)?;
    let text = String::from_utf8_lossy(&bytes);
    adlc_paths::focus_markers::find(&text, markers)?;
    Some(crate::whole_skip::skips_each_test(&text))
}

/// Whether the frozen test file `path` itself holds one of `markers` ([`frozen_marker`]).
#[cfg(test)]
pub(crate) fn holds_skip_marker(
    frozen: &crate::test_record::Frozen,
    top: &Path,
    path: &str,
    markers: &[String],
) -> bool {
    frozen_marker(frozen, top, path, markers).is_some()
}

/// The frozen test files that no test command proves, and the commands that cover them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Unproven {
    pub files: Vec<String>,
    pub commands: Vec<String>,
}

/// What `build` asks of its test commands, and what it cannot prove.
#[derive(Debug, Default)]
pub(crate) struct Plan {
    /// For each test command, in run order: how the core asks it for runner results.
    pub asks: Vec<Option<Ask>>,
    pub required: Vec<Required>,
    pub unproven: Unproven,
}

/// Decide which frozen test files the runner results must prove.
///
/// A frozen test file counts when a pack whose `testFiles` match it names runner forms, and
/// no such pack names a result format in `chosen` or in its manifest. `runs` are the selected
/// test commands, each with the paths of its scopes, or `None` for `test.command`.
///
/// - A command covers the file when it is `test.command` or its scope paths match the file.
/// - The core asks a covering command when it has a form of the pack and the form's `files`
///   match the file. The file is then required, unless it is a `go-json` test file that declares
///   no test.
/// - A file with covering commands and none that the core asks is unproven.
pub(crate) fn plan(
    top: &Path,
    base: &str,
    packs: &[Pack],
    chosen: &BTreeMap<String, String>,
    frozen: &[FrozenFile],
    runs: &[(&str, Option<Vec<&str>>)],
) -> Plan {
    let mut plan = Plan {
        asks: vec![None; runs.len()],
        ..Plan::default()
    };
    // The form of each command, per pack, found once.
    let mut known: BTreeMap<(usize, usize), Option<Ask>> = BTreeMap::new();
    for file in frozen.iter().filter(|file| file.sha256 != "deleted") {
        let own: Vec<(usize, &Pack)> = packs
            .iter()
            .enumerate()
            .filter(|(_, pack)| pack.is_test(&file.path))
            .collect();
        if own
            .iter()
            .any(|(_, pack)| chosen.contains_key(&pack.id) || pack.test.results.is_some())
        {
            continue;
        }
        let Some((at, pack)) = own
            .into_iter()
            .find(|(_, pack)| !pack.test.runners.forms.is_empty())
        else {
            continue;
        };
        let covering: Vec<usize> = runs
            .iter()
            .enumerate()
            .filter(|(_, (_, scope))| {
                scope.as_ref().is_none_or(|scope| {
                    scope
                        .iter()
                        .any(|pattern| adlc_paths::glob::matches(pattern, &file.path))
                })
            })
            .map(|(index, _)| index)
            .collect();
        if covering.is_empty() {
            continue;
        }
        let mut asked = Vec::new();
        for index in &covering {
            let ask = known
                .entry((at, *index))
                .or_insert_with(|| ask(top, base, pack, runs[*index].0));
            // A Go test file that declares no test, such as a helper, has no entry in the
            // results of `go test -json`. Without a module, the core cannot name the file of a
            // test, so it does not ask.
            if let Some(ask) = ask
                && adlc_paths::glob::any_match(&ask.files, &file.path)
                && (ask.format != crate::go_results::GO_JSON
                    || (crate::go_results::has_module(top, &ask.dir)
                        && crate::go_results::declares_test(top, &file.path)))
            {
                plan.asks[*index].get_or_insert_with(|| ask.clone());
                asked.push(*index);
            }
        }
        if asked.is_empty() {
            plan.unproven.files.push(file.path.clone());
            for index in covering {
                let command = runs[index].0.to_string();
                if !plan.unproven.commands.contains(&command) {
                    plan.unproven.commands.push(command);
                }
            }
        } else {
            // Each asking command has a form of the same pack. Their markers count together.
            let mut skip_markers: Vec<String> = Vec::new();
            for index in &asked {
                for marker in plan.asks[*index].iter().flat_map(|ask| &ask.skip_markers) {
                    if !skip_markers.contains(marker) {
                        skip_markers.push(marker.clone());
                    }
                }
            }
            plan.required.push(Required {
                path: file.path.clone(),
                runs: asked,
                skip_markers,
            });
        }
    }
    plan.unproven.files.sort();
    plan.unproven.files.dedup();
    plan
}
