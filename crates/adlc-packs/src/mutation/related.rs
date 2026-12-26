use super::workspace::Workspace;
use super::*;
use crate::{static_commands, test_proof, test_runner};
use adlc_ticket::program::{Word, words};
use std::collections::BTreeSet;

pub(crate) fn literal(word: &str) -> Option<String> {
    if word.contains(['\r', '\n']) {
        return None;
    }
    if words(word).is_ok_and(|parsed| {
        parsed.len() == 1
            && parsed[0].unquoted
            && !parsed[0].assignment_ok
            && parsed[0].text == word
    }) {
        return Some(word.into());
    }
    Some(format!("'{}'", word.replace('\'', "'\"'\"'")))
}

pub(crate) fn render_prefix(words: &[Word], program: usize) -> Option<Vec<String>> {
    words
        .iter()
        .enumerate()
        .map(|(i, word)| {
            if i < program {
                let (name, value) = word.text.split_once('=')?;
                return Some(format!("{name}={}", literal(value)?));
            }
            literal(&word.text)
        })
        .collect()
}

pub(crate) fn program_name(word: &str) -> &str {
    let name = word.split(['/', '\\']).next_back().unwrap_or(word);
    name.strip_suffix(".cmd")
        .or_else(|| name.strip_suffix(".exe"))
        .unwrap_or(name)
}

pub(crate) fn matches_words(actual: &[Word], expected: &[String]) -> bool {
    let Some(((first, tail), (name, args))) = actual.split_first().zip(expected.split_first())
    else {
        return false;
    };
    program_name(&first.text) == name && tail.iter().map(|word| &word.text).eq(args.iter())
}

pub(crate) fn match_prefix<'a>(actual: &'a [Word], expected: &[String]) -> Option<Option<&'a str>> {
    match bind_prefix(actual, expected)? {
        Some(Bound::Workspace(_)) => None,
        Some(Bound::Dir(dir)) => Some(Some(dir)),
        None => Some(None),
    }
}

/// The word that a related prefix binds: a folder for `{dir}`, a workspace name for
/// `{workspace}`.
#[derive(Debug, Clone, Copy)]
enum Bound<'a> {
    Dir(&'a str),
    Workspace(&'a str),
}

fn bind_prefix<'a>(actual: &'a [Word], expected: &[String]) -> Option<Option<Bound<'a>>> {
    let (first, tail) = actual.split_first()?;
    let (name, args) = expected.split_first()?;
    if program_name(&first.text) != name || tail.len() != args.len() {
        return None;
    }
    let mut bound = None;
    for (word, expected) in tail.iter().zip(args) {
        if expected == "{dir}" {
            bound = Some(Bound::Dir(word.text.as_str()));
        } else if expected == "{workspace}" {
            bound = Some(Bound::Workspace(word.text.as_str()));
        } else if word.text != *expected {
            return None;
        }
    }
    Some(bound)
}

/// Whether `command` runs a runner of `pack`: its words hold the `endsWith` words of one of the
/// pack's related forms.
pub(crate) fn runs_runner(pack: &Pack, command: &str) -> bool {
    let Ok(words) = words(command) else {
        return false;
    };
    pack.mutation.related.iter().any(|rule| {
        !rule.ends_with.is_empty()
            && words
                .windows(rule.ends_with.len())
                .any(|window| matches_words(window, &rule.ends_with))
    })
}

/// The words after the runner in the selected command, checked against the form's options.
#[derive(Debug, Default)]
struct Trailing {
    /// The words that the related command and its checks keep, in their order.
    keep: Vec<String>,
    /// Every trailing word, for the commands that run as the selected command.
    all: Vec<String>,
}

/// Any trailing word that the form's options do not name gives none, so the mutant runs
/// the selected command.
fn trailing(rule: &manifest::RelatedForm, tail: &[Word]) -> Option<Trailing> {
    if tail.is_empty() {
        return Some(Trailing::default());
    }
    let options = rule.options.as_ref()?;
    let mut keep = Vec::new();
    let mut words = tail.iter();
    while let Some(word) = words.next() {
        let text = &word.text;
        if options.keep.contains(text) {
            keep.push(text.clone());
        } else if options.select.contains(text) {
            if !plain_name(&words.next()?.text) {
                return None;
            }
        } else if !options.select_all.contains(text) {
            return None;
        }
    }
    Some(Trailing {
        keep,
        all: tail.iter().map(|word| word.text.clone()).collect(),
    })
}

fn form<'a, 'b>(
    pack: &'a Pack,
    args: &'b [Word],
) -> Option<(
    usize,
    &'a manifest::RelatedForm,
    Option<Bound<'b>>,
    Trailing,
)> {
    pack.mutation.related.iter().find_map(|rule| {
        let last = args.len().checked_sub(rule.ends_with.len())?;
        // Prefer the runner at the end, as a form without options requires.
        (0..=last).rev().find_map(|start| {
            let (prefix, rest) = args.split_at(start);
            let (runner, tail) = rest.split_at(rule.ends_with.len());
            if !matches_words(runner, &rule.ends_with) {
                return None;
            }
            let trailing = trailing(rule, tail)?;
            let bound = if prefix.is_empty() {
                None
            } else {
                pack.mutation
                    .related_prefixes
                    .iter()
                    .find_map(|allowed| bind_prefix(prefix, allowed))?
            };
            Some((start, rule, bound, trailing))
        })
    })
}

/// The related form that `selected` runs directly for the pack that owns `file`, when that
/// form makes `build`'s command by leaving out packages (contract §11.1, "Left-out packages").
/// A prefix that runs the command in another folder gives none.
pub(crate) fn leave_out_form<'a>(
    packs: &'a [Pack],
    selected: &str,
    file: &str,
) -> Option<&'a manifest::RelatedForm> {
    let words = words(selected).ok()?;
    let program = words.iter().position(|word| !word.assignment_ok)?;
    let pack = packs.iter().find(|pack| pack.owns(file))?;
    let (_, rule, bound, _) = form(pack, &words[program..])?;
    (bound.is_none()
        && rule.leave_out.is_some()
        && rule.build.as_ref().is_some_and(|build| build.leave_out))
    .then_some(rule)
}

/// A package name that is safe as one word: ASCII letters, digits, `-` and `_`, not starting
/// with `-`.
fn plain_name(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn scoped_file<'a>(top: &Path, dir: &str, file: &'a str) -> Option<&'a str> {
    // Do not rely on Windows canonical paths to verify the no-symlink rule.
    if cfg!(windows)
        || dir.is_empty()
        || dir.starts_with('-')
        || dir.contains(['\\', '\0', '\r', '\n'])
        || Path::new(dir).is_absolute()
    {
        return None;
    }
    let dir = dir.strip_prefix("./").unwrap_or(dir).trim_end_matches('/');
    if dir.is_empty() || dir.split('/').any(|part| part == "." || part == "..") {
        return None;
    }
    let relative = file.strip_prefix(dir)?.strip_prefix('/')?;
    if relative.is_empty() {
        return None;
    }
    let top = top.canonicalize().ok()?;
    let folder = top.join(dir);
    if !folder.is_dir() || folder.canonicalize().ok()? != folder || !folder.starts_with(&top) {
        return None;
    }
    Some(relative)
}

/// Reads `key = "value"` from the `[table]` section of the nearest manifest above `file`.
/// Any form it does not know gives no name, so the mutant runs the selected command.
fn package_name(top: &Path, file: &str, package: &manifest::PackageKey) -> Option<String> {
    nearest_package(top, file, package).map(|(_, name)| name)
}

/// The folder of the nearest manifest above `file`, relative to `top`, and the package
/// name in it. The folder is empty at the top. Any unclear case gives `None`.
pub(crate) fn nearest_package(
    top: &Path,
    file: &str,
    package: &manifest::PackageKey,
) -> Option<(String, String)> {
    // Do not rely on Windows canonical paths to verify the no-symlink rule.
    if cfg!(windows) {
        return None;
    }
    let top = top.canonicalize().ok()?;
    let mut dir = Path::new(file).parent();
    while let Some(folder) = dir {
        let path = top.join(folder).join(&package.manifest);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => {
                if top.join(folder).canonicalize().ok()? != top.join(folder) {
                    return None;
                }
                let name = manifest_value(&fs::read_to_string(path).ok()?, package)?;
                return Some((folder.to_str()?.to_owned(), name));
            }
            Ok(_) => return None,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
        dir = folder.parent();
    }
    None
}

pub(crate) fn manifest_value(text: &str, package: &manifest::PackageKey) -> Option<String> {
    manifest_text(text, package).filter(|value| plain_name(value))
}

/// The value of `key = "value"` in the `[table]` section of the manifest `text`, as written.
/// A key that appears twice, or a value that is not one text in double quotes, gives none.
pub(crate) fn manifest_text(text: &str, package: &manifest::PackageKey) -> Option<String> {
    let header = format!("[{}]", package.table);
    let mut inside = false;
    let mut found = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == header;
            continue;
        }
        let Some(value) = line
            .strip_prefix(package.key.as_str())
            .and_then(|rest| rest.trim_start().strip_prefix('='))
        else {
            continue;
        };
        if !inside {
            continue;
        }
        if found.is_some() {
            return None;
        }
        let value = value.trim().strip_prefix('"')?.strip_suffix('"')?;
        found = Some(value.to_owned());
    }
    found
}

/// The related command for one file, and the pair of commands that must agree first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Planned {
    pub command: String,
    pub require_test: bool,
    pub same_build: Vec<SameBuild>,
    /// The rendered words before the form's arguments, and the form's recheck, when it has one.
    pub recheck: Option<(Vec<String>, manifest::RecheckForm)>,
    /// The commands that find the tested packages that depend on this file's package.
    pub dependents: Option<DependentsPlan>,
    /// The kept options at the end of the related command, which stay last.
    pub keep: Vec<String>,
    /// How to measure which test units run a line, when the form says how.
    pub coverage: Option<manifest::Coverage>,
    /// How to build the mutants behind switches, when the form says how.
    pub switch: Option<manifest::Switch>,
    /// The rendered words before the form's arguments. A switch form with `files` puts its
    /// words after them.
    pub prefix: Vec<String>,
    /// How `build` runs the tests related to changed files, after `prefix`, when the form says
    /// how (contract §11.1, "Runner-related changes").
    pub build: Option<manifest::RelatedBuild>,
    /// The file as one rendered word of the related command, for a form with `{file}`.
    pub file_word: Option<String>,
}

/// The commands that list the tested packages and the dependents of one package, and the
/// words that add one dependent to the related command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DependentsPlan {
    pub package: String,
    pub roots: String,
    pub dependents: String,
    pub each: Vec<String>,
    /// The kept options at the end of the related command, which stay last.
    pub keep: Vec<String>,
    /// The manifest file name of a package, and the pack's signs that the test command builds
    /// a program of the package.
    pub manifest: String,
    pub program_paths: Vec<String>,
    pub program_tables: Vec<String>,
    pub program_starts: Vec<String>,
}

impl Planned {
    /// The command that runs `file` alone, after the same words as the related command.
    /// A name that could read as an option, or a project without a project form, gives none.
    pub(crate) fn recheck_command(&self, file: &adlc_mutator::TestFile) -> Option<String> {
        let (prefix, form) = self.recheck.as_ref()?;
        if file.file.starts_with('-') || file.project.as_deref().is_some_and(|p| p.starts_with('-'))
        {
            return None;
        }
        let mut command = prefix.clone();
        for word in &form.args {
            command.push(literal(if word == "{file}" { &file.file } else { word })?);
        }
        if let Some(project) = &file.project {
            for word in form.project.as_ref()? {
                command.push(literal(if word == "{project}" { project } else { word })?);
            }
        }
        // The kept options stay last, as on the related command.
        command.extend(self.keep.iter().cloned());
        Some(command.join(" "))
    }
}

/// One pair of commands whose outputs must agree, with the lines that both ignore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SameBuild {
    pub selected: String,
    pub related: String,
    pub ignore: Option<String>,
}

/// The related plan of `file` when the selected `words` run a runner themselves. `script` is
/// the form that a package script's text matched, with the script's options. The plan then
/// must come from that form, and the related command keeps the options at its end.
fn plan_file(
    top: &Path,
    pack: &Pack,
    file: &str,
    words: &[Word],
    program: usize,
    script: Option<(&manifest::RelatedForm, &[String])>,
) -> Result<Planned, Why> {
    plan_subject(top, pack, Subject::File(file), words, program, script)
}

/// What a related plan is for: a file, or a package by its name.
#[derive(Clone, Copy)]
enum Subject<'a> {
    File(&'a str),
    Package(&'a str),
}

/// [`plan_file`] for `subject`. A package subject needs a form with a package.
fn plan_subject(
    top: &Path,
    pack: &Pack,
    subject: Subject<'_>,
    words: &[Word],
    program: usize,
    script: Option<(&manifest::RelatedForm, &[String])>,
) -> Result<Planned, Why> {
    let (start, rule, bound, mut trailing) = form(pack, &words[program..]).ok_or(NO_FORM)?;
    let manager = program_name(&words[program].text);
    let dir = match bound {
        // `npm -w <dir> exec` runs in `<dir>` only when `<dir>` is one listed workspace.
        Some(Bound::Dir(dir)) if manager == "npm" => {
            super::workspace::npm_folder(top, dir)?;
            Some(dir.to_owned())
        }
        Some(Bound::Dir(dir)) => Some(dir.to_owned()),
        // `yarn workspace <name> exec` runs in the folder of the one workspace `<name>`, with
        // the `exec` words of the project's Yarn major version.
        Some(Bound::Workspace(name)) if manager == "yarn" => {
            let [command, _, exec @ ..] = &words[program + 1..program + start] else {
                return Err(NO_FORM);
            };
            if command.text != "workspace" {
                return Err(NO_FORM);
            }
            let exec = exec
                .iter()
                .map(|word| word.text.as_str())
                .collect::<Vec<_>>();
            Some(super::workspace::yarn_exec_folder(top, name, &exec)?)
        }
        Some(Bound::Workspace(_)) => return Err(NO_FORM),
        None => None,
    };
    let dir = dir.as_deref();
    if let Some((expected, options)) = script {
        if !std::ptr::eq(rule, expected) {
            return Err(NO_FORM);
        }
        trailing.keep.extend(options.iter().cloned());
        trailing.all.extend(options.iter().cloned());
    }
    let prefix = render_prefix(&words[..=program + start], program).ok_or(UNSAFE_WORD)?;
    let literals = |words: &[String]| -> Result<Vec<String>, Why> {
        words
            .iter()
            .map(|word| literal(word).ok_or(UNSAFE_WORD))
            .collect()
    };
    let keep = literals(&trailing.keep)?;
    let all = literals(&trailing.all)?;
    let (placeholder, value) = if let Some(package) = &rule.package {
        let name = match subject {
            Subject::File(file) => package_name(top, file, package),
            Subject::Package(name) => plain_name(name).then(|| name.to_owned()),
        };
        (
            "{package}",
            name.ok_or("the core cannot read the package name of the file")?,
        )
    } else {
        let Subject::File(file) = subject else {
            return Err(NO_FORM);
        };
        let relative = if let Some(dir) = dir {
            scoped_file(top, dir, file).ok_or(OUTSIDE_FOLDER)?
        } else {
            file
        };
        ("{file}", file_arg(relative))
    };
    // A form with leaveOut runs the selected tests without the packages that cannot reach the
    // file. Its words come after the form's args.
    let leave = match (&rule.leave_out, subject) {
        (Some(leave_out), Subject::File(file)) => super::leave_out::words(top, leave_out, file)?,
        (Some(_), Subject::Package(_)) => return Err(NO_FORM),
        (None, _) => Vec::new(),
    };
    // Keep the matched executable and replace only its trailing arguments. The selected
    // command's own trailing words follow: all of them for a command that stands for the
    // selected command, and the kept ones for a related command.
    let render = |args: &[String], tail: &[String]| -> Option<String> {
        let mut command = prefix.clone();
        for word in args {
            command.push(literal(if word == placeholder { &value } else { word })?);
        }
        command.extend(tail.iter().cloned());
        Some(command.join(" "))
    };
    let same_build = rule
        .same_build
        .iter()
        .map(|same| {
            Some(SameBuild {
                selected: render(&same.selected, &all)?,
                related: render(&same.related, &keep)?,
                ignore: same.ignore_lines_ending_with.clone(),
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(UNSAFE_WORD)?;
    let dependents = rule
        .dependents
        .as_ref()
        .zip(rule.package.as_ref())
        .map(|(dependents, package)| {
            Some(DependentsPlan {
                package: value.clone(),
                roots: render(&dependents.roots, &all)?,
                dependents: render(&dependents.args, &all)?,
                each: dependents.each.clone(),
                keep: keep.clone(),
                manifest: package.manifest.clone(),
                program_paths: dependents.program_paths.clone(),
                program_tables: dependents.program_tables.clone(),
                program_starts: dependents.program_starts.clone(),
            })
        })
        .map_or(Some(None), |plan| plan.map(Some))
        .ok_or(UNSAFE_WORD)?;
    // A leaveOut form names no file in its command, so it has no file word and no build form.
    let by_file = placeholder == "{file}" && rule.leave_out.is_none();
    Ok(Planned {
        // A build form with leaveOut makes its command from the selected one, not per file.
        build: rule
            .build
            .clone()
            .filter(|build| by_file && !build.leave_out),
        file_word: if by_file {
            Some(literal(&value).ok_or(UNSAFE_WORD)?)
        } else {
            None
        },
        command: render(&rule.args, &[leave.as_slice(), keep.as_slice()].concat())
            .ok_or(UNSAFE_WORD)?,
        require_test: rule.require_test,
        same_build,
        recheck: rule.recheck.clone().map(|form| (prefix.clone(), form)),
        dependents,
        keep,
        coverage: rule.coverage.clone(),
        switch: rule.switch.clone(),
        prefix,
    })
}

/// A file path as one runner argument. A path that could read as an option starts with `./`.
pub(crate) fn file_arg(relative: &str) -> String {
    if relative.starts_with('-') {
        format!("./{relative}")
    } else {
        relative.into()
    }
}

/// The package script that the selected command runs, when its text is a plain runner call
/// that the core can reach (contract, "Mutation: related tests").
#[derive(Debug)]
struct ScriptRun {
    script: test_proof::Script,
    /// The words between the selected command and arguments for the script.
    separator: &'static [&'static str],
    /// The words of the script's text. The first word is the program.
    words: Vec<Word>,
    /// The folder of the script's `package.json`, from the repository top. Empty at the top.
    folder: String,
    /// Whether the `package.json` has a `pre` or `post` script for this script. The package
    /// manager runs them around the script, so a run without the script would leave them out.
    hooks: bool,
    /// How the `exec` of the related command selects the same workspace folder.
    workspace: Option<super::workspace::Workspace>,
}

/// The script run of `selected`, or `None` when the core cannot prove its text plain. The
/// rule is the one of runner results at `build`: the manager passes arguments through to
/// the script, the text is the same at the run base and in the working tree, and it holds
/// only plain words. The text must also set no variables.
fn script_run(top: &Path, base: &str, selected: &str) -> Result<ScriptRun, Why> {
    let (script, workspace) = match super::workspace::script(top, selected) {
        Some(selected) => selected.map(|selected| (selected.script, selected.workspace))?,
        None => (test_proof::script_of(selected).ok_or(NO_FORM)?, None),
    };
    let separator = script
        .pass_through()
        .ok_or("the package manager does not pass arguments through to the script")?;
    let changed = "the package script is not the same at the run base and in the working tree";
    let texts =
        static_commands::script_texts(top, base, &script.file, &script.name).ok_or(changed)?;
    let text = match (texts.base, texts.working) {
        (Some(before), Some(after)) if texts.in_base && before == after => after,
        _ => return Err(changed),
    };
    let plain = "the package script is not plain words";
    if !test_runner::plain_script(&text) {
        return Err(plain);
    }
    let words = words(&text).map_err(|_| plain)?;
    if words.first().is_none_or(|word| word.assignment_ok) {
        return Err(plain);
    }
    let hooks = ["pre", "post"].iter().any(|when| {
        static_commands::script_texts(top, base, &script.file, &format!("{when}{}", script.name))
            .is_none_or(|texts| texts.base.is_some() || texts.working.is_some())
    });
    let folder = script
        .file
        .strip_suffix("package.json")
        .ok_or(NO_FORM)?
        .trim_end_matches('/')
        .to_owned();
    Ok(ScriptRun {
        script,
        separator,
        words,
        folder,
        hooks,
        workspace,
    })
}

/// The related plan of `file` through the package script that the selected command runs.
///
/// - When the form's arguments only add words after the runner, the related command is the
///   selected command, the manager's words that pass arguments through, and those words.
/// - Otherwise the related command runs the runner through the manager's `exec`, in the
///   script's folder, with the form's arguments and the script's options. The `exec` never
///   fetches a runner that the project lacks. The form's prefixes
///   must allow that `exec`, and the script must have no `pre` or `post` script.
fn script_plan(
    top: &Path,
    pack: &Pack,
    file: &str,
    run: &ScriptRun,
    selected: &str,
    words: &[Word],
    program: usize,
) -> Result<Planned, Why> {
    let no_runner = "the package script does not start with a runner that the pack knows";
    let rule = pack
        .mutation
        .related
        .iter()
        .find(|rule| {
            let ends = rule.ends_with.len();
            run.words.len() >= ends
                && run.words[0].text == rule.ends_with[0]
                && matches_words(&run.words[..ends], &rule.ends_with)
        })
        .ok_or(no_runner)?;
    if rule.package.is_some()
        || !rule.same_build.is_empty()
        || rule.dependents.is_some()
        || rule.coverage.is_some()
    {
        return Err(no_runner);
    }
    let (runner, options) = run.words.split_at(rule.ends_with.len());
    let options: Vec<String> = options.iter().map(|word| word.text.clone()).collect();
    if !options
        .iter()
        .all(|word| rule.script_options.contains(word))
    {
        return Err("the package script has an option that the pack does not allow");
    }
    if let Some(added) = rule.args.strip_prefix(&rule.ends_with[1..]) {
        let relative = if run.folder.is_empty() {
            file
        } else {
            scoped_file(top, &run.folder, file).ok_or(OUTSIDE_FOLDER)?
        };
        let value = file_arg(relative);
        let mut command = selected.trim_end().to_owned();
        for word in run
            .separator
            .iter()
            .copied()
            .chain(added.iter().map(|word| {
                if word == "{file}" {
                    value.as_str()
                } else {
                    word.as_str()
                }
            }))
        {
            command.push(' ');
            command.push_str(&literal(word).ok_or(UNSAFE_WORD)?);
        }
        // The build form follows the same words, so it must start as the form's arguments do.
        let build = rule
            .build
            .as_ref()
            .filter(|build| !build.leave_out)
            .and_then(|build| {
                Some(manifest::RelatedBuild {
                    // The script's own options already stand, so the form does not repeat them.
                    args: build
                        .args
                        .strip_prefix(&rule.ends_with[1..])?
                        .iter()
                        .filter(|word| !options.contains(word))
                        .cloned()
                        .collect(),
                    build_files: build.build_files.clone(),
                    leave_out: false,
                })
            });
        return Ok(Planned {
            build,
            file_word: Some(literal(&value).ok_or(UNSAFE_WORD)?),
            command,
            require_test: rule.require_test,
            same_build: Vec::new(),
            recheck: None,
            dependents: None,
            keep: Vec::new(),
            coverage: None,
            // Only a form that names its test files can switch here: the words of a test
            // file follow the script's own words, as the form's arguments do.
            switch: rule.switch.clone().filter(|form| form.files.is_some()),
            prefix: render_prefix(words, program)
                .ok_or(UNSAFE_WORD)?
                .into_iter()
                .chain(run.separator.iter().map(|word| (*word).to_owned()))
                .collect(),
        });
    }
    if run.hooks {
        return Err("the package script has a pre or post script, which `exec` leaves out");
    }
    let manager = &words[program].text;
    let exec: Vec<&str> = match (
        run.script.manager.as_str(),
        run.folder.as_str(),
        &run.workspace,
    ) {
        ("yarn", _, Some(Workspace::Yarn { major, name })) => [manager.as_str(), "workspace", name]
            .into_iter()
            .chain(major.exec().iter().copied())
            .collect(),
        // `--no` and `--no-install` refuse to fetch a runner that the project lacks.
        ("npm", "", _) => vec![manager, "exec", "--no", "--"],
        ("pnpm", "", _) => vec![manager, "exec"],
        ("pnpm", folder, _) => vec![manager, "--dir", folder, "exec"],
        ("npm", folder, Some(Workspace::Npm)) => {
            vec![manager, "-w", folder, "exec", "--no", "--"]
        }
        ("yarn", "", _) => vec![manager, "exec", "--"],
        ("bun", "", _) if manager == "bun" => vec!["bunx", "--no-install"],
        _ => return Err("the package manager has no `exec` form that runs in the script's folder"),
    };
    let mut direct = render_prefix(&words[..program], program).ok_or(UNSAFE_WORD)?;
    for word in exec
        .into_iter()
        .chain(runner.iter().map(|word| word.text.as_str()))
    {
        direct.push(literal(word).ok_or(UNSAFE_WORD)?);
    }
    let direct = adlc_ticket::program::words(&direct.join(" ")).map_err(|_| UNSAFE_WORD)?;
    plan_file(top, pack, file, &direct, program, Some((rule, &options))).map_err(|why| {
        if why == NO_FORM {
            "the pack does not allow the `exec` form of the package manager"
        } else {
            why
        }
    })
}

#[cfg(test)]
pub(crate) fn planned(
    top: &Path,
    base: Option<&str>,
    packs: &[Pack],
    selected: &str,
    mutants: &[Mutant],
) -> BTreeMap<String, Planned> {
    plans(top, base, packs, selected, mutants).0
}

/// Why the mutants of a file run the selected command, in plain words.
pub(crate) type Why = &'static str;

pub(crate) const NO_FORM: Why =
    "the test command does not end in a runner form that the pack knows";
pub(crate) const UNSAFE_WORD: Why =
    "a word of the test command cannot be passed on as one plain word";
const OUTSIDE_FOLDER: Why = "the file is not inside the folder that the test command names";

/// The related plan of each pending file, and why the first file without a plan has none.
pub(crate) fn plans(
    top: &Path,
    base: Option<&str>,
    packs: &[Pack],
    selected: &str,
    mutants: &[Mutant],
) -> (BTreeMap<String, Planned>, Option<Why>) {
    let files = mutants
        .iter()
        .filter(|m| m.outcome == "pending")
        .map(|m| m.file.as_str())
        .collect::<BTreeSet<_>>();
    file_plans(top, base, packs, selected, files)
}

/// The related plan of each file of `files`, and why the first file without a plan has none.
pub(crate) fn file_plans(
    top: &Path,
    base: Option<&str>,
    packs: &[Pack],
    selected: &str,
    files: BTreeSet<&str>,
) -> (BTreeMap<String, Planned>, Option<Why>) {
    if files.is_empty() {
        return (BTreeMap::new(), None);
    }
    let Ok(words) = words(selected) else {
        return (BTreeMap::new(), Some(UNSAFE_WORD));
    };
    let Some(program) = words.iter().position(|word| !word.assignment_ok) else {
        return (BTreeMap::new(), Some(NO_FORM));
    };
    // The script is the same for every file, so the core reads it once.
    let mut script: Option<Result<ScriptRun, Why>> = None;
    let mut why = None;
    let mut plans = BTreeMap::new();
    for file in files {
        let Some(pack) = packs.iter().find(|pack| pack.owns(file)) else {
            why.get_or_insert("no pack owns the file");
            continue;
        };
        if pack.mutation.related.is_empty() {
            why.get_or_insert("the pack names no related tests");
            continue;
        }
        let direct = match plan_file(top, pack, file, &words, program, None) {
            Ok(plan) => {
                plans.insert(file.to_owned(), plan);
                continue;
            }
            Err(why) => why,
        };
        let through_script = script
            .get_or_insert_with(|| match base {
                Some(base) => script_run(top, base, selected),
                None if test_proof::script_of(selected).is_some()
                    || super::workspace::selects(selected) =>
                {
                    Err("the one-off reply has no run base to check the package script")
                }
                None => Err(NO_FORM),
            })
            .as_ref()
            .map_err(|why| *why)
            .and_then(|run| script_plan(top, pack, file, run, selected, &words, program));
        match through_script {
            Ok(plan) => {
                plans.insert(file.to_owned(), plan);
            }
            // A direct form that matched says more than a command that runs no script.
            Err(script) => {
                why.get_or_insert(if direct == NO_FORM { script } else { direct });
            }
        }
    }
    (plans, why)
}

/// The line of the step summary that says why no file used a related command. Empty when
/// one did.
pub(crate) fn summary(result: &Value) -> String {
    // A run on build's related selection names the selection, and no per-file related form.
    if let Some(commands) = result["selection"]["commands"].as_array() {
        return format!(
            "\nrelated selection: {} {} from build ({}); broad tests are left to CI",
            commands.len(),
            if commands.len() == 1 {
                "command"
            } else {
                "commands"
            },
            result["selection"]["selection"]
                .as_str()
                .unwrap_or("same tree"),
        );
    }
    if let Some(why) = result["selectionUnavailable"].as_str() {
        return format!("\nrelated selection unavailable: {why}");
    }
    result["relatedUnavailable"]
        .as_str()
        .map(|why| format!("\nrelated unavailable: {why}"))
        .unwrap_or_default()
}

pub(crate) struct Baselines<'a> {
    pub key: &'a str,
    pub records: &'a mut serde_json::Map<String, Value>,
}

pub(crate) fn passed(record: &Value, key: &str, command: &str) -> bool {
    record["passed"] == true
        && record["key"] == key
        && record["command"] == command
        && record["baselineMs"].is_u64()
}

pub(crate) fn verified_kill(result: &Value, mutant: &Value) -> bool {
    // A classic verdict that removes a mutant from the survivors needs the classic baseline
    // of this key. A carried outcome had the baseline of its own key.
    let switched = mutant["path"] == "switch" || mutant["path"] == "switch-whole";
    let decisive = ["killed", "timeout", "unviable"]
        .iter()
        .any(|outcome| mutant["outcome"] == *outcome);
    if !switched && decisive && mutant["carried"] != true && !result["baselineMs"].is_u64() {
        return false;
    }
    if mutant["tests"] == "recheck" && mutant["outcome"] == "killed" && mutant["carried"] != true {
        return super::incremental::verified_recheck(result, mutant);
    }
    if mutant["tests"] == "covering" && mutant["outcome"] == "killed" && mutant["carried"] != true {
        return super::coverage::verified(result, mutant);
    }
    // A kill by a check of the run's own spec needs that check under this key and the line
    // of the failed test that it stopped at.
    if mutant["tests"] == "checks" && mutant["outcome"] == "killed" && mutant["carried"] != true {
        return mutant["stoppedAt"].is_string()
            && result["checksFirst"]
                .as_array()
                .is_some_and(|checks| checks.contains(&mutant["command"]));
    }
    // An outcome of the switched build needs that build under this key.
    if (mutant["path"] == "switch" || mutant["path"] == "switch-whole") && mutant["carried"] != true
    {
        return super::switched::verified(result, mutant);
    }
    // A carried kill was established under its source key, not this one.
    mutant["outcome"] != "killed"
        || mutant["tests"] != "related"
        || mutant["carried"] == true
        || result["key"]
            .as_str()
            .zip(mutant["command"].as_str())
            .is_some_and(|(key, command)| {
                passed(&result["relatedBaselines"][command], key, command)
            })
}

/// Output above this size may be cut, so it cannot show that two builds agree.
const SAME_BUILD_OUTPUT: usize = 8 * 1024 * 1024;

fn output_lines(
    top: &Path,
    command: &str,
    ignore: Option<&str>,
    deadline: Instant,
) -> Option<BTreeSet<String>> {
    let timeout = super::time_left(deadline);
    if timeout.is_zero() {
        return None;
    }
    let limits = Limits {
        kind: Kind::Baseline,
        id: "same-build".into(),
        timeout,
        tail_bytes: SAME_BUILD_OUTPUT,
        log: None,

        git_config: Default::default(),
    };
    let ran = crate::trace::without_causes(|| command::run_test(top, command, &limits)).ok()?;
    // Lossy decoding never shrinks text, so cut output stays within 3 bytes of the cap.
    (ran.passed() && ran.tail.len() + 3 < SAME_BUILD_OUTPUT).then(|| {
        ran.tail
            .lines()
            .filter(|line| !line.trim().is_empty() && ignore.is_none_or(|end| !line.ends_with(end)))
            .map(str::to_owned)
            .collect()
    })
}

type Outputs = BTreeMap<(String, Option<String>), Option<BTreeSet<String>>>;

/// True when every kept line of the related output is also a line of the selected output.
fn same_build(top: &Path, same: &SameBuild, deadline: Instant, outputs: &mut Outputs) -> bool {
    let ignore = same.ignore.as_deref();
    // Each selected output serves every package, so it runs once per call.
    let selected = outputs
        .entry((same.selected.clone(), same.ignore.clone()))
        .or_insert_with(|| output_lines(top, &same.selected, ignore, deadline))
        .clone();
    selected
        .zip(output_lines(top, &same.related, ignore, deadline))
        .is_some_and(|(selected, related)| !related.is_empty() && related.is_subset(&selected))
}

/// The package names that a listing prints, one per line, the name first. Any line whose
/// first word is not a plain name gives none.
fn names(lines: &BTreeSet<String>) -> Option<BTreeSet<String>> {
    lines
        .iter()
        .map(|line| {
            let name = line.split_whitespace().next()?;
            plain_name(name).then(|| name.to_owned())
        })
        .collect()
}

/// The tested packages that depend on the plan's package, the package itself included. Any
/// failed or unclear listing gives none. `all` is true when they are every tested package.
fn tested_dependents(
    top: &Path,
    found: &DependentsPlan,
    deadline: Instant,
    outputs: &mut Outputs,
) -> Option<(BTreeSet<String>, bool)> {
    let roots = listing(top, &found.roots, deadline, outputs)?;
    let dependents = listing(top, &found.dependents, deadline, outputs)?;
    if !roots.contains(&found.package) || !dependents.contains(&found.package) {
        return None;
    }
    let tested: BTreeSet<String> = dependents.intersection(&roots).cloned().collect();
    let all = tested.len() == roots.len();
    Some((tested, all))
}

/// The plan with `names` added as packages, before the kept options of its command and of
/// its related same-build commands.
fn with_packages<'a>(
    plan: &Planned,
    found: &DependentsPlan,
    names: impl IntoIterator<Item = &'a String>,
) -> Option<Planned> {
    let mut added = Vec::new();
    for name in names {
        if *name == found.package {
            continue;
        }
        for word in &found.each {
            added.push(literal(if word == "{package}" { name } else { word })?);
        }
    }
    let mut plan = plan.clone();
    if !added.is_empty() {
        // Each related command ends with the kept options. Add the packages before them.
        let keep = found
            .keep
            .iter()
            .map(|word| format!(" {word}"))
            .collect::<String>();
        let add = |command: &mut String| -> Option<()> {
            let head = command.strip_suffix(keep.as_str())?;
            *command = format!("{head} {}{keep}", added.join(" "));
            Some(())
        };
        add(&mut plan.command)?;
        for same in &mut plan.same_build {
            add(&mut same.related)?;
        }
    }
    Some(plan)
}

/// True when one of the packages `names` builds a program, by its folder in the roots
/// listing `roots`. A package whose folder the listing does not show inside `top` counts as
/// one with a program when `unclear` is true.
fn any_program<'a>(
    top: &Path,
    roots: &BTreeSet<String>,
    names: impl IntoIterator<Item = &'a String>,
    found: &DependentsPlan,
    unclear: bool,
) -> bool {
    names.into_iter().any(|name| {
        package_folder(top, roots, name).map_or(unclear, |dir| builds_programs(&dir, found))
    })
}

/// The tested packages whose tests can start a program, from the roots listing `lines`: a
/// package with a source file that holds one of the pack's `programStarts` signs. When the
/// pack names no sign, every package counts. A package folder that the listing does not show
/// counts as one when `unclear` is true.
fn program_starters(
    top: &Path,
    lines: &BTreeSet<String>,
    roots: &BTreeSet<String>,
    found: &DependentsPlan,
    unclear: bool,
) -> BTreeSet<String> {
    if found.program_starts.is_empty() {
        return roots.clone();
    }
    roots
        .iter()
        .filter(|name| {
            package_folder(top, lines, name).map_or(unclear, |dir| {
                crate::module_paths::package_holds(&dir, &found.program_starts)
            })
        })
        .cloned()
        .collect()
}

/// The plan with every tested package that depends on the file's package added, so the
/// related command runs every tested package whose tests link the mutated code. When one of
/// these packages builds a program, the package also runs each tested package whose tests can
/// start a program. Any failed or unclear listing gives none, so the mutant runs the selected
/// command too.
fn with_dependents(
    top: &Path,
    plan: &Planned,
    deadline: Instant,
    outputs: &mut Outputs,
) -> Option<Planned> {
    let Some(found) = &plan.dependents else {
        return Some(plan.clone());
    };
    let (mut tested, all) = tested_dependents(top, found, deadline, outputs)?;
    // The selected command already runs exactly these packages, so a related run would only
    // add a baseline.
    if all {
        return None;
    }
    // A package folder that the listing does not show leaves the package out of this check.
    // Then fewer tests run, which can only add survivors, never a false kill.
    let lines = outputs
        .get(&(found.roots.clone(), None))
        .cloned()
        .flatten()?;
    if any_program(top, &lines, &tested, found, false) {
        let roots = names(&lines)?;
        let starters = program_starters(top, &lines, &roots, found, false);
        tested.extend(starters);
        if tested == roots {
            return None;
        }
    }
    with_packages(plan, found, &tested)
}

/// The names that a listing prints, run once per call.
fn listing(
    top: &Path,
    command: &str,
    deadline: Instant,
    outputs: &mut Outputs,
) -> Option<BTreeSet<String>> {
    outputs
        .entry((command.to_owned(), None))
        .or_insert_with(|| output_lines(top, command, None, deadline))
        .clone()
        .as_ref()
        .and_then(names)
}

/// The tested packages whose tests can reach the package of `plan`: the package and the tested
/// packages that depend on it. A package that the selected command does not test counts by its
/// tested dependents, and adds none when the selected command does not build it. Any failed or
/// unclear listing gives none.
fn reaching_tested(
    top: &Path,
    plan: &Planned,
    deadline: Instant,
    outputs: &mut Outputs,
) -> Option<BTreeSet<String>> {
    let found = plan.dependents.as_ref()?;
    let roots = listing(top, &found.roots, deadline, outputs)?;
    if roots.contains(&found.package) {
        return tested_dependents(top, found, deadline, outputs).map(|(tested, _)| tested);
    }
    // The selected forms of the same-build checks list every package that the selected
    // command builds.
    let mut built = BTreeSet::new();
    for same in &plan.same_build {
        let lines = outputs
            .entry((same.selected.clone(), same.ignore.clone()))
            .or_insert_with(|| output_lines(top, &same.selected, same.ignore.as_deref(), deadline))
            .clone()?;
        built.extend(names(&lines)?);
    }
    if plan.same_build.is_empty() {
        return None;
    }
    if !built.contains(&found.package) {
        return Some(BTreeSet::new());
    }
    let dependents = listing(top, &found.dependents, deadline, outputs)?;
    dependents
        .contains(&found.package)
        .then(|| dependents.intersection(&roots).cloned().collect())
}

/// The package command that `build` selects, and why it runs every tested package when it does
/// (contract §11.1, "Related test selection").
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PackageSelection {
    pub command: String,
    pub every: Option<Every>,
}

/// Why `build` runs every tested package of the selected command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Every {
    /// The changed packages and their tested dependents are every tested package.
    Dependents,
    /// The packages whose tests can start a program fill the rest.
    ProgramStarters,
    /// A left-out package can compile or read a changed file.
    PackageReachesChange,
    /// A source file outside every package may read a changed file.
    ReaderOutsidePackages,
}

impl Every {
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Dependents => "dependents",
            Self::ProgramStarters => "program-starters",
            Self::PackageReachesChange => "package-reaches-change",
            Self::ReaderOutsidePackages => "reader-outside-packages",
        }
    }
}

/// The one command that runs every test of the selected command that can reach the changed
/// `files`: the packages that hold or read the files and every tested package that depends on
/// them, or every tested package when a rule widens the selection (contract §11.1, "Related
/// test selection"). Its same-build checks must pass first. `None` when no test of the
/// selected command can reach a file. Any file or listing that the core cannot read gives why.
pub(crate) fn package_command(
    top: &Path,
    packs: &[Pack],
    selected: &str,
    files: &[String],
    deadline: Instant,
    masked: &mut crate::related_data::Masked,
    quick: bool,
) -> Result<Option<PackageSelection>, Why> {
    if crate::auto_selection::budget_expired() {
        return Err(crate::related_data::SELECTION_BUDGET_WHY);
    }
    let deadline =
        crate::auto_selection::budget_deadline().map_or(deadline, |budget| budget.min(deadline));
    let words = words(selected).map_err(|_| UNSAFE_WORD)?;
    let program = words
        .iter()
        .position(|word| !word.assignment_ok)
        .ok_or(NO_FORM)?;
    // The pack whose package form the selected command has. Each other file is data that a
    // package of this pack may hold or read.
    let (pack, key, build_files) = packs
        .iter()
        .find_map(|pack| {
            let (_, rule, _, _) = form(pack, &words[program..])?;
            let key = rule.package.as_ref()?;
            let found = rule.dependents.as_ref()?;
            Some((pack, key, found.build_files.as_slice()))
        })
        .ok_or(NO_FORM)?;
    let canonical = crate::related_data::top_folder(top);
    let mut outputs = BTreeMap::new();
    let mut packages = BTreeSet::new();
    // The plan of each package that holds a source file, by name. The first one renders the
    // command.
    let mut plans = BTreeMap::new();
    let mut reach_folders: Vec<PathBuf> = Vec::new();
    let mut others = Vec::new();
    for file in files {
        if crate::auto_selection::budget_expired() {
            return Err(crate::related_data::SELECTION_BUDGET_WHY);
        }
        if !pack.owns(file) || crate::related_data::test_package(top, file, key)?.is_some() {
            others.push(file.clone());
            continue;
        }
        let plan = plan_file(top, pack, file, &words, program, None)?;
        let found = plan
            .dependents
            .as_ref()
            .filter(|_| !plan.same_build.is_empty())
            .ok_or(NO_FORM)?;
        // A failed or unclear listing reads as one that fails (contract, "Mutation: related
        // tests").
        let (tested, _) = tested_dependents(top, found, deadline, &mut outputs)
            .ok_or("the package listings name no smaller set of tests than the selected command")?;
        if let Some((folder, _)) = nearest_package(top, file, key) {
            let dir = crate::module_paths::normalize(&canonical.join(folder));
            if !reach_folders.contains(&dir) {
                reach_folders.push(dir);
            }
        }
        packages.extend(tested);
        plans.entry(found.package.clone()).or_insert(plan);
    }
    if crate::auto_selection::budget_expired() {
        return Err(crate::related_data::SELECTION_BUDGET_WHY);
    }
    // The roots listing names no package, so the plan of any plain name renders it.
    let any = plan_subject(top, pack, Subject::Package("_"), &words, program, None)?;
    let root_found = any.dependents.as_ref().ok_or(NO_FORM)?;
    let roots = listing(top, &root_found.roots, deadline, &mut outputs).ok_or(NO_FORM)?;
    let lines = outputs
        .get(&(root_found.roots.clone(), None))
        .cloned()
        .flatten()
        .ok_or(NO_FORM)?;
    if crate::auto_selection::budget_expired() {
        return Err(crate::related_data::SELECTION_BUDGET_WHY);
    }
    // When the changed source files already select every tested package, reading the other
    // files cannot add a package. `"auto"` skips that scan to stay inside its time budget.
    let reached = if quick && packages == roots {
        crate::related_data::Reached::empty()
    } else {
        crate::related_data::packages(top, pack, key, build_files, &others, masked)?
    };
    let reader_outside = reached.every;
    for (name, folder) in reached.library {
        if crate::auto_selection::budget_expired() {
            return Err(crate::related_data::SELECTION_BUDGET_WHY);
        }
        let plan = plan_subject(top, pack, Subject::Package(&name), &words, program, None)?;
        let tested = reaching_tested(top, &plan, deadline, &mut outputs)
            .ok_or("the package listings name no smaller set of tests than the selected command")?;
        packages.extend(tested);
        let dir = crate::module_paths::normalize(&canonical.join(folder));
        if !reach_folders.contains(&dir) {
            reach_folders.push(dir);
        }
    }
    for name in reached.tests {
        if roots.contains(&name) {
            packages.insert(name);
        }
    }
    if reader_outside {
        packages = roots.clone();
    }
    // A test of another tested package can run a program that this build makes from the
    // change. So when the selected packages include a program, the command also runs every
    // tested package whose tests can start a program.
    let mut program_starters_every = false;
    if any_program(top, &lines, &packages, root_found, true) {
        let starters = program_starters(top, &lines, &roots, root_found, true);
        let added = starters.iter().any(|name| !packages.contains(name));
        packages.extend(starters);
        if added && packages == roots {
            program_starters_every = true;
        }
    }
    // A tested package that the command leaves out can still compile a changed file, or read
    // a changed file as text, by a path outside its own folder. So such a package keeps every
    // tested package too.
    let changed: Vec<PathBuf> = files
        .iter()
        .map(|file| crate::module_paths::normalize(&canonical.join(file)))
        .collect();
    let reaches_change = roots.difference(&packages).any(|name| {
        package_folder(top, &lines, name)
            .is_none_or(|dir| crate::module_paths::package_reaches(&dir, &reach_folders, &changed))
    });
    if reaches_change {
        packages = roots.clone();
    }
    let every = (packages == roots).then_some(match (reader_outside, reaches_change) {
        (true, _) => Every::ReaderOutsidePackages,
        (false, true) => Every::PackageReachesChange,
        (false, false) if program_starters_every => Every::ProgramStarters,
        (false, false) => Every::Dependents,
    });
    let first = match plans.into_values().next() {
        Some(plan) => plan,
        None => match packages.first() {
            Some(name) => plan_subject(top, pack, Subject::Package(name), &words, program, None)?,
            None => return Ok(None),
        },
    };
    let found = first.dependents.as_ref().ok_or(NO_FORM)?;
    if crate::auto_selection::budget_expired() {
        return Err(crate::related_data::SELECTION_BUDGET_WHY);
    }
    let plan = with_packages(&first, found, &packages).ok_or(UNSAFE_WORD)?;
    if !plan
        .same_build
        .iter()
        .all(|same| same_build(top, same, deadline, &mut outputs))
    {
        if crate::auto_selection::budget_expired() {
            return Err(crate::related_data::SELECTION_BUDGET_WHY);
        }
        return Err("the related command builds other features than the selected command");
    }
    Ok(Some(PackageSelection {
        command: plan.command,
        every,
    }))
}

/// The folder of the package `name` from the line that a listing prints for it,
/// `<name> v<version> (<folder>)`. A folder outside `top`, or any other line, gives none.
fn package_folder(top: &Path, lines: &BTreeSet<String>, name: &str) -> Option<PathBuf> {
    let line = lines
        .iter()
        .find(|line| line.split_whitespace().next() == Some(name))?;
    let line = line.trim_end();
    let folder = line[line.rfind(" (")? + 2..].strip_suffix(')')?;
    let folder = Path::new(folder).canonicalize().ok()?;
    folder
        .starts_with(top.canonicalize().ok()?)
        .then_some(folder)
}

/// True when the test command builds a program of the package in `dir`: a path or a manifest
/// line that the pack names is there. A pack that names neither, or a manifest that cannot be
/// read, counts as one.
fn builds_programs(dir: &Path, found: &DependentsPlan) -> bool {
    let Ok(manifest) = fs::read_to_string(dir.join(&found.manifest)) else {
        return true;
    };
    // A line counts without its comment and its spaces, so `[[ name ]] # note` is
    // `[[name]]`. Before the first table, a `name = […]` key is the same table inline.
    let compact = |line: &str| -> String {
        line.split('#')
            .next()
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect()
    };
    let tables: Vec<String> = found.program_tables.iter().map(|t| compact(t)).collect();
    let keys: Vec<String> = tables
        .iter()
        .filter_map(|table| {
            Some(format!(
                "{}=",
                table.strip_prefix("[[")?.strip_suffix("]]")?
            ))
        })
        .collect();
    let mut top_level = true;
    (found.program_paths.is_empty() && found.program_tables.is_empty())
        || found
            .program_paths
            .iter()
            .any(|path| dir.join(path).exists())
        || manifest.lines().map(compact).any(|line| {
            top_level &= !line.starts_with('[');
            tables.contains(&line) || (top_level && keys.iter().any(|key| line.starts_with(key)))
        })
}

/// True when `command` is the package form of the pack's related form with a package for the
/// configured command `base`: the same words before the runner, one or more packages, and the
/// kept options of `base` at the end. Each package must be one that `base` tests: a `-p`
/// name, any name with `--workspace`, or, when `base` names no package, a name that the roots
/// listing of `base` prints. That listing honours a virtual workspace and `default-members`
/// as `base` does. So the command runs no test that `base` would not run.
pub(crate) fn package_subset(
    top: &Path,
    packs: &[Pack],
    base: &str,
    command: &str,
    deadline: Instant,
) -> bool {
    let (Ok(base_words), Ok(candidate)) = (words(base), words(command)) else {
        return false;
    };
    let Some(program) = base_words.iter().position(|word| !word.assignment_ok) else {
        return false;
    };
    packs.iter().any(|pack| {
        let Some((start, rule, None, trailing)) = form(pack, &base_words[program..]) else {
            return false;
        };
        let (Some(_), Some(found), Some(options)) =
            (&rule.package, &rule.dependents, &rule.options)
        else {
            return false;
        };
        if found.each.is_empty() {
            return false;
        }
        // The packages that the configured command tests by its own words.
        let tail = &base_words[program + start + rule.ends_with.len()..];
        let mut named = BTreeSet::new();
        let mut every = false;
        let mut tail = tail.iter();
        while let Some(word) = tail.next() {
            if options.select.contains(&word.text) {
                if let Some(name) = tail.next() {
                    named.insert(name.text.clone());
                }
            } else if options.select_all.contains(&word.text) {
                every = true;
            }
        }
        let texts: Vec<&str> = candidate.iter().map(|word| word.text.as_str()).collect();
        let prefix: Vec<&str> = base_words[..=program + start]
            .iter()
            .map(|word| word.text.as_str())
            .collect();
        let Some(mut rest) = texts.strip_prefix(prefix.as_slice()) else {
            return false;
        };
        let mut packages = Vec::new();
        let mut take = |pattern: &[String], rest: &mut &[&str]| -> bool {
            if rest.len() < pattern.len() {
                return false;
            }
            for (word, expected) in rest.iter().zip(pattern) {
                if expected == "{package}" {
                    if !plain_name(word) {
                        return false;
                    }
                    packages.push((*word).to_owned());
                } else if word != expected {
                    return false;
                }
            }
            *rest = &rest[pattern.len()..];
            true
        };
        if !take(&rule.args, &mut rest) {
            return false;
        }
        let keep: Vec<&str> = trailing.keep.iter().map(String::as_str).collect();
        while rest != keep.as_slice() {
            if !take(&found.each, &mut rest) {
                return false;
            }
        }
        let unique: BTreeSet<_> = packages.iter().collect();
        if packages.is_empty() || unique.len() != packages.len() {
            return false;
        }
        if every || packages.iter().all(|name| named.contains(name)) {
            return true;
        }
        if !named.is_empty() {
            return false;
        }
        // Without package words, the runner tests the packages that the roots listing
        // prints: the root package, or the default members of the workspace.
        let Some(listing) =
            render_prefix(&base_words[..=program + start], program).and_then(|mut words| {
                for word in found.roots.iter().chain(&trailing.all) {
                    words.push(literal(word)?);
                }
                Some(words.join(" "))
            })
        else {
            return false;
        };
        output_lines(top, &listing, None, deadline)
            .as_ref()
            .and_then(names)
            .is_some_and(|roots| packages.iter().all(|name| roots.contains(name)))
    })
}

/// The related command for each file whose related baseline passed.
#[cfg(test)]
#[cfg_attr(not(unix), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare(
    top: &Path,
    base: Option<&str>,
    packs: &[Pack],
    selected: &str,
    mutants: &[Mutant],
    deadline: Instant,
    baselines: Baselines<'_>,
    verify: impl FnMut() -> Result<(), PackError>,
) -> Result<BTreeMap<String, String>, PackError> {
    prepare_plans(
        top, base, packs, selected, mutants, deadline, baselines, verify,
    )
    .map(|(prepared, _)| prepared.related)
}

/// As `prepare`, and also the plan of every candidate file. When no pending file has a related
/// command, it also says why (contract, "Mutation: related tests").
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_plans(
    top: &Path,
    base: Option<&str>,
    packs: &[Pack],
    selected: &str,
    mutants: &[Mutant],
    deadline: Instant,
    baselines: Baselines<'_>,
    mut verify: impl FnMut() -> Result<(), PackError>,
) -> Result<(Prepared, Option<Why>), PackError> {
    let mut outputs = BTreeMap::new();
    let (planned, mut why) = plans(top, base, packs, selected, mutants);
    // A file keeps its coverage form also when its mutants run the selected command.
    let coverage = planned
        .iter()
        .filter_map(|(file, plan)| Some((file.clone(), plan.coverage.clone()?)))
        .collect();
    // The same holds for its switch form.
    let switch = planned
        .iter()
        .filter_map(|(file, plan)| Some((file.clone(), plan.switch.clone()?)))
        .collect();
    let candidates: BTreeMap<_, _> = planned
        .into_iter()
        .filter_map(|(file, plan)| {
            let plan = with_dependents(top, &plan, deadline, &mut outputs);
            if plan.is_none() {
                why.get_or_insert(
                    "the package listings name no smaller set of tests than the selected command",
                );
            }
            plan.map(|plan| (file, plan))
        })
        .collect();
    // Commands that serve more than one file need the strongest requirement.
    let require_test: BTreeSet<_> = candidates
        .values()
        .filter_map(|plan| plan.require_test.then_some(plan.command.as_str()))
        .collect();
    let mut related = BTreeMap::new();
    for (file, plan) in &candidates {
        let command = &plan.command;
        // A command's scope or related baseline may not prove this form's requirements.
        // Remember which requirements were checked so another selected command cannot reuse
        // a weaker proof for the same command.
        let checks = json!({
            "requireTest": require_test.contains(command.as_str()),
            "sameBuild": plan.same_build.iter().map(|same| json!({
                "selected": same.selected, "related": same.related, "ignore": same.ignore
            })).collect::<Vec<_>>()
        });
        let scope = baselines
            .records
            .get(command)
            .is_some_and(|record| record["scope"] == true);
        let needs_run = baselines.records.get(command).is_none_or(|record| {
            if record.get("relatedProof").is_some() {
                record["relatedProof"]["checks"] != checks
                    || !record["relatedProof"]["passed"].is_boolean()
            } else {
                // A legacy record does not say which requirements were checked.
                scope || record["passed"] == false || passed(record, baselines.key, command)
            }
        });
        // A previous call may have run out of time before trying this command.
        if needs_run {
            let left = super::time_left(deadline);
            if left.is_zero() {
                why.get_or_insert("no time was left for the related baseline");
                break;
            }
            let started = adlc_base::clock::now();
            let same = plan
                .same_build
                .iter()
                .all(|same| same_build(top, same, deadline, &mut outputs));
            let stop = packs
                .iter()
                .find(|pack| pack.owns(file))
                .and_then(|pack| super::stop_at(std::slice::from_ref(pack), command));
            let (ran, names) = same
                .then(|| {
                    crate::trace::without_causes(|| {
                        super::run_baseline_tests(top, command, super::time_left(deadline), stop)
                    })
                    .ok()
                })
                .flatten()
                .unzip();
            let baseline_passed = ran.as_ref().is_some_and(|ran| {
                ran.passed()
                    && (!require_test.contains(command.as_str())
                        || test_report::reports_passing_test(&ran.tail))
            });
            let ms = adlc_base::clock::since(started).as_millis();
            verify()?;
            let mut record = json!({"baselineMs":ms,"passed":baseline_passed});
            if !plan.same_build.is_empty() {
                record["sameBuild"] = json!(same);
            }
            // Only a passing run vouches for this key and exact command.
            if baseline_passed {
                record["key"] = json!(baselines.key);
                record["command"] = json!(command);
                // The files the run itself reported, when its whole report can be read.
                // A recheck may run only a file listed here.
                if let Some(files) = ran
                    .as_ref()
                    .and_then(|ran| test_report::executed_files(&ran.tail))
                {
                    record["testFiles"] = json!(files);
                }
                // The tests that a mutant run of this command may stop early on.
                if let Some(names) = names.flatten() {
                    record["passedTests"] = json!(names);
                }
            }
            if let Some(original) = baselines.records.get(command)
                && passed(original, baselines.key, command)
            {
                // Keep its test files and timing for scope fallback and saved outcomes.
                // A stronger run may fill fields that the earlier baseline did not report.
                let mut saved = original.clone();
                for field in ["testFiles", "passedTests"] {
                    if saved.get(field).is_none()
                        && let Some(value) = record.get(field)
                    {
                        saved[field] = value.clone();
                    }
                }
                record = saved;
            }
            if scope {
                record["scope"] = json!(true);
            }
            record["relatedProof"] =
                json!({"checks":checks,"passed":baseline_passed,"sameBuild":same});
            baselines.records.insert(command.clone(), record);
        }
        match baselines.records.get(command) {
            Some(record)
                if passed(record, baselines.key, command)
                    && record["relatedProof"]["checks"] == checks
                    && record["relatedProof"]["passed"] == true =>
            {
                related.insert(file.clone(), command.clone());
            }
            Some(record)
                if record["sameBuild"] == false || record["relatedProof"]["sameBuild"] == false =>
            {
                why.get_or_insert(
                    "the related command builds other features than the selected command",
                );
            }
            _ => {
                why.get_or_insert("the related baseline did not pass or found no test");
            }
        }
    }
    // Only a run in which no file has a related command says why.
    let why = if related.is_empty() { why } else { None };
    let prepared = Prepared {
        related,
        plans: candidates,
        coverage,
        switch,
        kept: BTreeMap::new(),
        no_switch: None,
        no_switch_files: BTreeSet::new(),
    };
    Ok((prepared, why))
}

/// The related command for each file whose baseline passed, and the plan of every candidate file.
pub(crate) struct Prepared {
    pub related: BTreeMap<String, String>,
    pub plans: BTreeMap<String, Planned>,
    /// The coverage form of each file whose pack has one for the selected command.
    pub coverage: BTreeMap<String, manifest::Coverage>,
    /// The switch form of each file whose pack has one for the selected command.
    pub switch: BTreeMap<String, manifest::Switch>,
    /// The full command on the switched build of each file that no related form plans, but
    /// whose package the parts of the selected command test.
    pub kept: BTreeMap<String, super::kept_switch::KeptFull>,
    /// Why a file of the change has no switch form, when the core tried one for it.
    pub no_switch: Option<String>,
    /// The files whose kept selection had no full command for a switch.
    pub no_switch_files: BTreeSet<String>,
}
