//! The `test-first` form of a Cargo test command: the same command, limited to the
//! integration test targets, library test modules and included test support files of
//! the changed test files (contract §11.1).
//!
//! `test-first` needs the new tests to fail. Running only their targets proves that
//! in seconds instead of running the whole scope suite. Any form this module cannot
//! prove safe keeps the configured command: a missing target would make Cargo exit
//! with an error, which must never count as the failing test.
use crate::config::{SelectedScope, SelectedTest};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Why a selected test command could not be narrowed to the changed test files.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum NarrowFallback {
    /// The command is not a runner form that ADLC can narrow.
    RunnerForm,
    /// A changed file is not a test file of the runner form.
    FileCategory,
    /// The command covers one or more changed test data files.
    DataFile(Vec<String>),
    /// The changed test files are in no workspace package, or in more than one.
    NotOnePackage,
    /// The configured command does not select the package that owns a changed file.
    PackageNotSelected,
    /// The narrowed command could not be quoted as plain words.
    Unquotable,
}

impl NarrowFallback {
    /// The reason in the `testNarrowFallback` log field.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::RunnerForm => "runner-form",
            Self::FileCategory => "file-category",
            Self::DataFile(_) => "data-file",
            Self::NotOnePackage => "not-one-package",
            Self::PackageNotSelected => "package-not-selected",
            Self::Unquotable => "unquotable",
        }
    }

    /// The entries in the `testNarrowFallback` log field. A changed test data file adds its
    /// path after the reason, so the log names the file that stopped narrowing.
    pub fn log_entries(&self) -> Vec<String> {
        match self {
            Self::DataFile(files) => files
                .iter()
                .map(|file| format!("{}:{file}", self.as_str()))
                .collect(),
            other => vec![other.as_str().to_owned()],
        }
    }
}

/// The reason to record when every narrowing form is rejected: the first that is more than
/// a runner form, else the runner form.
fn fallback_reason(first: NarrowFallback, next: NarrowFallback) -> NarrowFallback {
    if first == NarrowFallback::RunnerForm {
        next
    } else {
        first
    }
}

/// One command after narrowing, with the changed test files that it covers. `narrowed` is
/// true when the runner form itself selected those files; a command that ran as configured
/// has `narrowed` false and only its command-level result is known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CommandFiles {
    pub(crate) command: String,
    pub(crate) files: Vec<String>,
    pub(crate) narrowed: bool,
}

/// `selected` with each Cargo, Vitest, Jest, Node or Bun test command limited to the test
/// targets or test files of the changed test files it covers. A command it cannot limit stays
/// as it is. `test-first` uses it at HEAD, and `build` uses it when CI runs the broad tests.
pub fn for_changed_tests(top: &Path, selected: &SelectedTest, tests: &[String]) -> SelectedTest {
    let before = |_: &str| None;
    for_changed_tests_with(top, selected, tests, &[], &before, true).0
}

/// [`for_changed_tests_at`], reading a changed Cargo test harness at `base`: a harness that
/// only gained plain `mod` lines narrows to the added modules.
pub fn for_changed_tests_at(
    top: &Path,
    selected: &SelectedTest,
    tests: &[String],
    base: &str,
) -> SelectedTest {
    let before = |file: &str| -> Option<String> { harness_before(top, base, file) };
    for_changed_tests_with(top, selected, tests, &[], &before, true).0
}

/// [`for_changed_tests_at`] with the changed test files that each returned command covers.
pub(crate) fn for_changed_tests_mapped_at(
    top: &Path,
    selected: &SelectedTest,
    tests: &[String],
    base: &str,
) -> (SelectedTest, Vec<CommandFiles>) {
    let before = |file: &str| -> Option<String> { harness_before(top, base, file) };
    let (selected, _, mapped) = for_changed_tests_with(top, selected, tests, &[], &before, true);
    (selected, mapped)
}

/// [`for_changed_tests_at`] with the changed test data files. A command that covers one stays
/// as configured and records which data file stopped its narrowing; other commands narrow on
/// their own changed test files.
pub fn for_changed_tests_with_data_at(
    top: &Path,
    selected: &SelectedTest,
    tests: &[String],
    data_files: &[String],
    base: &str,
) -> SelectedTest {
    let before = |file: &str| -> Option<String> { harness_before(top, base, file) };
    for_changed_tests_with(top, selected, tests, data_files, &before, true).0
}

/// [`for_changed_tests_at`] without the run log side effect, with each reason a command
/// could not be narrowed. ADLC uses the reasons for the first-time build notice.
pub fn for_changed_tests_fallback_at(
    top: &Path,
    selected: &SelectedTest,
    tests: &[String],
    base: &str,
) -> (SelectedTest, Vec<NarrowFallback>) {
    let before = |file: &str| -> Option<String> { harness_before(top, base, file) };
    let (selected, reasons, _) = for_changed_tests_with(top, selected, tests, &[], &before, false);
    (selected, reasons)
}

/// [`for_changed_tests_with_data_at`] without the run log side effect, with each reason a
/// command could not be narrowed.
pub fn for_changed_tests_with_data_fallback_at(
    top: &Path,
    selected: &SelectedTest,
    tests: &[String],
    data_files: &[String],
    base: &str,
) -> (SelectedTest, Vec<NarrowFallback>) {
    let before = |file: &str| -> Option<String> { harness_before(top, base, file) };
    let (selected, reasons, _) =
        for_changed_tests_with(top, selected, tests, data_files, &before, false);
    (selected, reasons)
}

fn harness_before(top: &Path, base: &str, file: &str) -> Option<String> {
    let out = crate::changes::git(top, &["cat-file", "blob", &format!("{base}:{file}")]).ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

fn for_changed_tests_with(
    top: &Path,
    selected: &SelectedTest,
    tests: &[String],
    data_files: &[String],
    harness_before: &dyn Fn(&str) -> Option<String>,
    record: bool,
) -> (SelectedTest, Vec<NarrowFallback>, Vec<CommandFiles>) {
    if selected.skipped {
        // No command runs, so there is nothing to limit.
        return (selected.clone(), Vec::new(), Vec::new());
    }
    let runs = selected.runs();
    let mut reasons = Vec::new();
    let mut narrowed = |command: &str| -> Vec<CommandFiles> {
        let paths = runs
            .iter()
            .find(|(run, _)| *run == command)
            .and_then(|(_, paths)| paths.clone());
        let matches_paths = |file: &str| {
            paths.as_ref().is_none_or(|paths| {
                let paths: Vec<String> = paths.iter().map(|p| (*p).to_string()).collect();
                adlc_paths::glob::any_match(&paths, file)
            })
        };
        // A changed test data file has no test target of its own. Its scope command runs as
        // configured; other selected commands narrow on their own changed test files.
        let covered_data: Vec<String> = data_files
            .iter()
            .filter(|file| matches_paths(file))
            .cloned()
            .collect();
        if !covered_data.is_empty() {
            let reason = NarrowFallback::DataFile(covered_data);
            if record {
                for entry in reason.log_entries() {
                    crate::trace::narrow_fallback(entry);
                }
            }
            if !reasons.contains(&reason) {
                reasons.push(reason);
            }
            return vec![CommandFiles {
                command: command.to_string(),
                files: Vec::new(),
                narrowed: false,
            }];
        }
        let covered: Vec<&str> = tests
            .iter()
            .map(String::as_str)
            .filter(|file| matches_paths(file))
            .collect();
        if covered.is_empty() {
            return vec![CommandFiles {
                command: command.to_string(),
                files: Vec::new(),
                narrowed: false,
            }];
        }
        let all_files = || covered.iter().map(|file| (*file).to_owned()).collect();
        let attempt = cargo_commands_why(top, command, &covered, harness_before)
            .map(|scopes| {
                scopes
                    .into_iter()
                    .map(|scope| CommandFiles {
                        command: scope.command,
                        files: scope.files,
                        narrowed: true,
                    })
                    .collect()
            })
            .or_else(|first| {
                if crate::nextest::is_nextest_run(command) {
                    return nextest_test_targets_why(top, command, &covered, harness_before).map(
                        |one| {
                            vec![CommandFiles {
                                command: one,
                                files: all_files(),
                                narrowed: true,
                            }]
                        },
                    );
                }
                Err(first)
            })
            .or_else(|first| {
                js_test_targets_why(top, command, &covered)
                    .map(|one| {
                        vec![CommandFiles {
                            command: one,
                            files: all_files(),
                            narrowed: true,
                        }]
                    })
                    .map_err(|next| fallback_reason(first, next))
            })
            .or_else(|first| {
                turbo_test_targets_why(top, command, &covered)
                    .map(|one| {
                        vec![CommandFiles {
                            command: one,
                            files: all_files(),
                            narrowed: true,
                        }]
                    })
                    .map_err(|next| fallback_reason(first, next))
            })
            .or_else(|first| {
                direct_runner_test_targets_why(command, &covered)
                    .map(|one| {
                        vec![CommandFiles {
                            command: one,
                            files: all_files(),
                            narrowed: true,
                        }]
                    })
                    .map_err(|next| fallback_reason(first, next))
            });
        match attempt {
            Ok(narrowed) => narrowed,
            Err(reason) => {
                // The narrow form was rejected; the broad command runs. Record why this pass is slow.
                if record {
                    for entry in reason.log_entries() {
                        crate::trace::narrow_fallback(entry);
                    }
                }
                if !reasons.contains(&reason) {
                    reasons.push(reason);
                }
                vec![CommandFiles {
                    command: command.to_string(),
                    files: all_files(),
                    narrowed: false,
                }]
            }
        }
    };
    let mut entries: Vec<(CommandFiles, Option<Vec<String>>, bool)> = Vec::new();
    for command in narrowed(&selected.command) {
        entries.push((command, selected.paths.clone(), selected.derived));
    }
    for scope in &selected.more {
        for command in narrowed(&scope.command) {
            entries.push((command, Some(scope.paths.clone()), scope.derived));
        }
    }
    let mut entries = entries.into_iter();
    let first = entries.next().unwrap_or_else(|| {
        (
            CommandFiles {
                command: selected.command.clone(),
                files: Vec::new(),
                narrowed: false,
            },
            selected.paths.clone(),
            selected.derived,
        )
    });
    let mut more: Vec<SelectedScope> = Vec::new();
    let mut mapped: Vec<CommandFiles> = vec![CommandFiles {
        command: first.0.command.clone(),
        files: first.0.files.clone(),
        narrowed: first.0.narrowed,
    }];
    for (command, paths, derived) in entries {
        if let Some(known) = mapped
            .iter_mut()
            .find(|known| known.command == command.command)
        {
            for file in command.files {
                if !known.files.contains(&file) {
                    known.files.push(file);
                }
            }
            known.narrowed &= command.narrowed;
        } else {
            mapped.push(command.clone());
        }
        more.push(SelectedScope {
            command: command.command,
            paths: paths.unwrap_or_default(),
            derived,
        });
    }
    let narrowed = SelectedTest {
        command: first.0.command,
        paths: first.1,
        more,
        uncovered: selected.uncovered.clone(),
        partial: selected.partial.clone(),
        derived: first.2,
        skipped: selected.skipped,
        ci_only: selected.ci_only.clone(),
        config_keeps_tests: selected.config_keeps_tests,
    };
    (narrowed, reasons, mapped)
}

/// The built-in pack whose related tests take a file, the pack of Vitest and Jest.
pub(crate) fn file_test_pack() -> Option<&'static crate::manifest::Pack> {
    crate::manifest::builtin().ok()?.iter().find(|pack| {
        pack.mutation
            .related
            .iter()
            .any(|rule| rule.args.iter().any(|arg| arg == "{file}"))
    })
}

/// `command` limited to the changed JS/TS test `files` when it runs Vitest (`vitest run`)
/// or Jest (`jest`) directly or through a plain `package.json` script, or `None`.
pub fn js_test_targets(top: &Path, command: &str, files: &[&str]) -> Option<String> {
    js_test_targets_why(top, command, files).ok()
}

fn js_test_targets_why(
    top: &Path,
    command: &str,
    files: &[&str],
) -> Result<String, NarrowFallback> {
    if files.is_empty() {
        return Err(NarrowFallback::FileCategory);
    }
    let file_pack = file_test_pack().ok_or(NarrowFallback::RunnerForm)?;
    let files: Vec<&str> = files
        .iter()
        .copied()
        .filter(|file| is_js_test_file(file_pack, file))
        .collect();
    if files.is_empty() {
        return Err(NarrowFallback::FileCategory);
    }
    if let Some(narrowed) = direct_js_test_targets(file_pack, command, &files) {
        return Ok(narrowed);
    }
    script_js_test_targets(top, file_pack, command, &files).ok_or(NarrowFallback::RunnerForm)
}

/// The `turbo run` options that a narrowed turbo command keeps. `--affected` is left out: the
/// filter names the package. `--only` stays, so the narrowed run still skips the tasks that
/// the task depends on.
fn kept_turbo_option(word: &str) -> bool {
    matches!(word, "--continue" | "--only")
        || ["--output-logs=", "--log-order=", "--concurrency=", "--ui="]
            .iter()
            .any(|prefix| word.starts_with(prefix))
}

/// The words of a `turbo run <task>` command, after any `TURBO_*` variable assignments: the
/// words that start turbo, the task and the options that it keeps. `None` for any other
/// command, for another variable, or for an option that ADLC does not know.
fn turbo_run(text: &str, prefixes: bool) -> Option<(Vec<String>, String, Vec<String>)> {
    // The leading assignments, such as `TURBO_SCM_BASE=${TURBO_SCM_BASE:-origin/main}`, only
    // set the base of `--affected`. The narrowed command leaves them out.
    let mut rest = text.trim_start();
    while let Some((name, _)) = rest.split_once('=')
        && !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    {
        let (word, after) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        if !name.starts_with("TURBO_")
            || word.contains([';', '&', '|', '<', '>', '`', '\\', '\'', '"'])
            || word.contains("$(")
        {
            return None;
        }
        rest = after.trim_start();
    }
    let parsed = adlc_ticket::program::words(rest).ok()?;
    if parsed
        .iter()
        .any(|word| word.assignment_ok && word.text.contains('='))
    {
        return None;
    }
    let words: Vec<String> = parsed.into_iter().map(|word| word.text).collect();
    let words = words.iter().map(String::as_str);
    let rest: Vec<&str> = words.collect();
    let at = rest.iter().position(|word| {
        Path::new(word)
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name == "turbo")
    })?;
    let start = &rest[..at];
    if !(start.is_empty()
        || prefixes
            && matches!(
                start,
                ["npx"] | ["pnpm"] | ["pnpm", "exec"] | ["yarn"] | ["bunx"]
            ))
    {
        return None;
    }
    let [turbo, run, task, options @ ..] = &rest[at..] else {
        return None;
    };
    if *run != "run" || task.starts_with('-') {
        return None;
    }
    let mut kept = Vec::new();
    for option in options {
        if *option == "--affected" {
        } else if kept_turbo_option(option) {
            kept.push((*option).to_owned());
        } else {
            return None;
        }
    }
    let mut program: Vec<String> = start.iter().map(|word| (*word).to_owned()).collect();
    program.push((*turbo).to_owned());
    Some((program, (*task).to_owned(), kept))
}

/// `command` limited to the changed JS/TS test `files` when it runs `turbo run <task>`, directly
/// or through a root `package.json` script, such as a `--affected` run (contract §11.1,
/// "Related test selection"). Each file must be in one workspace package, whose own `<task>`
/// script runs Vitest or Jest plainly. The narrowed command runs that task of only that
/// package, with the files: `turbo run <task> --filter=<package> -- <files>`. `None` when
/// ADLC cannot prove the package or the runner form.
pub fn turbo_test_targets(top: &Path, command: &str, files: &[&str]) -> Option<String> {
    turbo_test_targets_why(top, command, files).ok()
}

fn turbo_test_targets_why(
    top: &Path,
    command: &str,
    files: &[&str],
) -> Result<String, NarrowFallback> {
    if files.is_empty() {
        return Err(NarrowFallback::FileCategory);
    }
    let pack = file_test_pack().ok_or(NarrowFallback::RunnerForm)?;
    let files: Vec<&str> = files
        .iter()
        .copied()
        .filter(|file| is_js_test_file(pack, file))
        .collect();
    if files.is_empty() {
        return Err(NarrowFallback::FileCategory);
    }
    let (program, task, kept) = turbo_parts(top, command)?;
    let groups = crate::mutation::workspace::file_packages(top, &files)
        .ok_or(NarrowFallback::NotOnePackage)?;
    let one = groups.len() == 1;
    let mut filters: Vec<String> = Vec::new();
    let mut rendered: Vec<String> = Vec::new();
    let mut jest = false;
    for (folder, name, owned) in &groups {
        let manifest = read_manifest(top, &format!("{folder}/package.json"))
            .ok_or(NarrowFallback::RunnerForm)?;
        let text = manifest
            .get("scripts")
            .and_then(|scripts| scripts.get(&task))
            .and_then(serde_json::Value::as_str)
            .ok_or(NarrowFallback::RunnerForm)?;
        if !crate::test_runner::plain_script(text) {
            return Err(NarrowFallback::RunnerForm);
        }
        let script_words =
            crate::test_runner::program_words(text).ok_or(NarrowFallback::RunnerForm)?;
        let (runner, inner) =
            match_direct_js_runner(pack, &script_words).ok_or(NarrowFallback::RunnerForm)?;
        filters.push(format!("--filter={name}"));
        if one {
            let dir = match inner {
                None => folder.clone(),
                Some(inner) => format!("{folder}/{}", inner.trim_start_matches("./")),
            };
            let owned: Vec<&str> = owned.iter().map(String::as_str).collect();
            rendered =
                render_js_test_files(Some(&dir), &owned).ok_or(NarrowFallback::Unquotable)?;
            jest = runner == JsTestRunner::Jest;
        }
    }
    let mut narrowed: Vec<String> = Vec::new();
    for word in program {
        narrowed.push(crate::mutation::related::literal(&word).ok_or(NarrowFallback::Unquotable)?);
    }
    narrowed.push("run".into());
    narrowed.push(crate::mutation::related::literal(&task).ok_or(NarrowFallback::Unquotable)?);
    for filter in filters {
        narrowed
            .push(crate::mutation::related::literal(&filter).ok_or(NarrowFallback::Unquotable)?);
    }
    for option in kept {
        narrowed
            .push(crate::mutation::related::literal(&option).ok_or(NarrowFallback::Unquotable)?);
    }
    if one {
        narrowed.push("--".into());
        if jest {
            narrowed.push("--runTestsByPath".into());
        }
        narrowed.extend(rendered);
    }
    let narrowed = narrowed.join(" ");
    crate::command::parse(&narrowed).map_err(|_| NarrowFallback::Unquotable)?;
    Ok(narrowed)
}

/// The words that start turbo, the task and the kept options of a `turbo run <task>` command,
/// directly or through a root `package.json` script. A script starts turbo through its
/// package manager.
fn turbo_parts(
    top: &Path,
    command: &str,
) -> Result<(Vec<String>, String, Vec<String>), NarrowFallback> {
    match turbo_run(command, true) {
        Some(found) => Ok(found),
        None => {
            // A root script that runs turbo. The narrowed command starts turbo through the
            // same package manager.
            let runner_form = || NarrowFallback::RunnerForm;
            let script = crate::test_proof::script_of(command).ok_or_else(runner_form)?;
            if script.file != "package.json" || script.pass_through().is_none() {
                return Err(runner_form());
            }
            let root = read_manifest(top, "package.json").ok_or_else(runner_form)?;
            let text = root
                .get("scripts")
                .and_then(|scripts| scripts.get(&script.name))
                .and_then(serde_json::Value::as_str)
                .ok_or_else(runner_form)?;
            let (_, task, kept) = turbo_run(text, false).ok_or_else(runner_form)?;
            let start: &[&str] = match script.manager.as_str() {
                "pnpm" => &["pnpm", "exec", "turbo"],
                "yarn" => &["yarn", "turbo"],
                "npm" => &["npx", "--no-install", "turbo"],
                "bun" => &["bunx", "turbo"],
                _ => return Err(runner_form()),
            };
            Ok((
                start.iter().map(|word| (*word).to_owned()).collect(),
                task,
                kept,
            ))
        }
    }
}

/// `command` limited to the workspace packages that hold `files`, any files, when it runs
/// `turbo run <task>` as [`turbo_test_targets`] reads it: `turbo run <task> --filter=<package>`
/// for each package, with the kept options and no file list (contract §11.1, "Broad tests in
/// CI"). Each file must be in one workspace package other than the root, with a plain name
/// and a `<task>` script. `None` when ADLC cannot prove that.
pub(crate) fn turbo_package_targets(top: &Path, command: &str, files: &[&str]) -> Option<String> {
    let (program, task, kept) = turbo_parts(top, command).ok()?;
    let groups = crate::mutation::workspace::file_packages(top, files)?;
    let mut words = program;
    words.push("run".into());
    words.push(task.clone());
    for (folder, name, _) in &groups {
        read_manifest(top, &format!("{folder}/package.json"))?
            .get("scripts")
            .and_then(|scripts| scripts.get(&task))
            .and_then(serde_json::Value::as_str)?;
        words.push(format!("--filter={name}"));
    }
    words.extend(kept);
    let narrowed = words
        .iter()
        .map(|word| crate::mutation::related::literal(word))
        .collect::<Option<Vec<String>>>()?
        .join(" ");
    crate::command::parse(&narrowed).ok()?;
    Some(narrowed)
}

/// The `package.json` at `relative` from `top`, when it is a plain file that ADLC reads.
fn read_manifest(top: &Path, relative: &str) -> Option<serde_json::Value> {
    let bytes = match std::fs::symlink_metadata(top.join(relative)) {
        Ok(meta) if meta.is_file() => std::fs::read(top.join(relative)).ok()?,
        _ => return None,
    };
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    serde_json::from_slice(bytes).ok()
}

/// Whether `word` sets the worker limit of a Vitest or Jest run, or runs its files in one
/// worker.
fn sets_js_workers(word: &str) -> bool {
    matches!(
        word,
        "--maxWorkers" | "-w" | "--runInBand" | "-i" | "--no-file-parallelism" | "--maxThreads"
    ) || ["--maxWorkers=", "--maxThreads=", "--fileParallelism="]
        .iter()
        .any(|prefix| word.starts_with(prefix))
}

/// `command` with `--maxWorkers=<workers>` once, for a direct or plain-script `vitest run` or
/// `jest` command, such as the rerun of its failed test files (contract §6, "`build`: a failed
/// test command"). A command or script that already sets a worker limit keeps its text. `None`
/// for any other command, such as a task runner: it reruns as configured.
pub fn js_fewer_workers(top: &Path, command: &str, workers: usize) -> Option<String> {
    let pack = file_test_pack()?;
    let limit = format!("--maxWorkers={workers}");
    let words = crate::command::words(command);
    let keeps = |runner: &[adlc_ticket::program::Word]| {
        runner.iter().any(|word| sets_js_workers(&word.text))
            || words.iter().any(|word| sets_js_workers(word))
    };
    let trimmed = command.trim_end();
    if let Some(args) = crate::test_runner::program_words(command)
        && match_direct_js_runner(pack, &args).is_some()
    {
        return Some(if keeps(&args) {
            trimmed.to_owned()
        } else {
            format!("{trimmed} {limit}")
        });
    }
    let script = crate::test_proof::script_of(command)?;
    let bytes = match std::fs::symlink_metadata(top.join(&script.file)) {
        Ok(meta) if meta.is_file() => std::fs::read(top.join(&script.file)).ok()?,
        _ => return None,
    };
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let manifest: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let text = manifest.get("scripts")?.get(&script.name)?.as_str()?;
    if !crate::test_runner::plain_script(text) {
        return None;
    }
    let script_words = crate::test_runner::program_words(text)?;
    match_direct_js_runner(pack, &script_words)?;
    if keeps(&script_words) {
        return Some(trimmed.to_owned());
    }
    let mut out = trimmed.to_owned();
    match script.pass_through() {
        Some(separator) => {
            for word in separator {
                out.push(' ');
                out.push_str(word);
            }
        }
        // The command already passes words to the script. npm passes them only after `--`.
        None if script.manager == "npm" && !words.iter().any(|word| word == "--") => {
            return None;
        }
        None => {}
    }
    out.push(' ');
    out.push_str(&limit);
    crate::command::parse(&out).ok()?;
    Some(out)
}

/// The rerun of the failed test `files` of a JavaScript test command, and whether it runs
/// only those files (contract §6, "`build`: a failed test command"). A direct or plain-script
/// `vitest run` or `jest` command runs only the files when ADLC can narrow it, with
/// [`js_fewer_workers`]. Any other command, such as a task runner, runs once more as
/// configured.
pub fn js_failed_rerun(
    top: &Path,
    command: &str,
    files: &[&str],
    workers: usize,
) -> (String, bool) {
    let fewer = || js_fewer_workers(top, command, workers);
    match js_test_targets(top, command, files) {
        Some(narrowed) => {
            let limited = js_fewer_workers(top, &narrowed, workers)
                .or_else(|| fewer().and_then(|fewer| js_test_targets(top, &fewer, files)))
                .unwrap_or(narrowed);
            (limited, true)
        }
        None => (
            fewer().unwrap_or_else(|| command.trim_end().to_owned()),
            false,
        ),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JsTestRunner {
    Vitest,
    Jest,
}

fn is_js_test_file(pack: &crate::manifest::Pack, file: &str) -> bool {
    if file.is_empty()
        || file.starts_with('/')
        || file.contains(['\\', '\0', '\r', '\n'])
        || file
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return false;
    }
    let has_js_ext = [".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs"]
        .iter()
        .any(|ext| file.ends_with(ext));
    has_js_ext && pack.is_test(file)
}

fn match_direct_js_runner<'a>(
    pack: &crate::manifest::Pack,
    args: &'a [adlc_ticket::program::Word],
) -> Option<(JsTestRunner, Option<&'a str>)> {
    let runners = &pack.test.runners;
    let mut candidates: Vec<(usize, Option<&'a str>)> = vec![(0, None)];
    for prefix in &runners.prefixes {
        if let Some(slice) = args.get(..prefix.len())
            && let Some(dir) = crate::mutation::related::match_prefix(slice, prefix)
        {
            candidates.push((prefix.len(), dir));
        }
    }
    for form in &runners.forms {
        let runner = match form.words.as_slice() {
            [a, b] if a == "vitest" && b == "run" => JsTestRunner::Vitest,
            [a] if a == "jest" => JsTestRunner::Jest,
            _ => continue,
        };
        for &(start, dir) in &candidates {
            let end = start + form.words.len();
            let Some(matched) = args.get(start..end) else {
                continue;
            };
            if !crate::mutation::related::matches_words(matched, &form.words) {
                continue;
            }
            let tail = &args[end..];
            if tail
                .iter()
                .all(|word| !crate::test_runner::refused(form, &word.text))
                && plain_js_runner_options(tail)
            {
                return Some((runner, dir));
            }
        }
    }
    None
}

fn plain_js_runner_options(tail: &[adlc_ticket::program::Word]) -> bool {
    let mut iter = tail.iter();
    while let Some(word) = iter.next() {
        let text = word.text.as_str();
        if text == "--" || !text.starts_with('-') {
            return false;
        }
        if matches!(
            text,
            "-t" | "--testNamePattern"
                | "--testPathPattern"
                | "--testPathPatterns"
                | "--runTestsByPath"
                | "--findRelatedTests"
                | "-f"
                | "--filename"
        ) || [
            "--testNamePattern=",
            "--testPathPattern=",
            "--testPathPatterns=",
            "--filename=",
        ]
        .iter()
        .any(|prefix| text.starts_with(prefix))
        {
            return false;
        }
        if matches!(
            text,
            "--config"
                | "-c"
                | "--project"
                | "--reporters"
                | "--maxWorkers"
                | "--pool"
                | "--environment"
                | "--root"
                | "--dir"
        ) && iter.next().is_none()
        {
            return false;
        }
    }
    true
}

fn render_js_test_files(dir: Option<&str>, files: &[&str]) -> Option<Vec<String>> {
    let mut rendered = Vec::with_capacity(files.len());
    for &file in files {
        let relative = match dir {
            Some(dir) if !dir.is_empty() => {
                let dir = dir.strip_prefix("./").unwrap_or(dir).trim_end_matches('/');
                if dir.is_empty()
                    || dir.starts_with(['/', '-'])
                    || dir.contains(['\\', '\0', '\r', '\n'])
                    || dir
                        .split('/')
                        .any(|part| part.is_empty() || part == "." || part == "..")
                {
                    return None;
                }
                file.strip_prefix(dir)?.strip_prefix('/')?
            }
            _ => file,
        };
        if relative.is_empty() {
            return None;
        }
        let arg = crate::mutation::related::literal(&crate::mutation::related::file_arg(relative))?;
        if !rendered.contains(&arg) {
            rendered.push(arg);
        }
    }
    (!rendered.is_empty()).then_some(rendered)
}

fn direct_js_test_targets(
    pack: &crate::manifest::Pack,
    command: &str,
    files: &[&str],
) -> Option<String> {
    let args = crate::test_runner::program_words(command)?;
    let (runner, dir) = match_direct_js_runner(pack, &args)?;
    let rendered = render_js_test_files(dir, files)?;
    let mut narrowed = command.trim_end().to_owned();
    if runner == JsTestRunner::Jest {
        narrowed.push_str(" --runTestsByPath");
    }
    for file in rendered {
        narrowed.push(' ');
        narrowed.push_str(&file);
    }
    crate::command::parse(&narrowed).ok()?;
    Some(narrowed)
}

fn script_js_test_targets(
    top: &Path,
    pack: &crate::manifest::Pack,
    command: &str,
    files: &[&str],
) -> Option<String> {
    let script = match crate::test_proof::script_of(command) {
        Some(script) => script,
        None => match crate::mutation::workspace::script(top, command)? {
            Ok(selected) => selected.script,
            // A command with several workspace filters narrows to the one filter whose
            // package holds the test files.
            Err(_) => {
                let one = crate::mutation::workspace::one_filter(top, command, files).ok()?;
                return script_js_test_targets(top, pack, &one, files);
            }
        },
    };
    let separator = script.pass_through()?;
    let bytes = match std::fs::symlink_metadata(top.join(&script.file)) {
        Ok(meta) if meta.is_file() => std::fs::read(top.join(&script.file)).ok()?,
        _ => return None,
    };
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let manifest: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let text = manifest.get("scripts")?.get(&script.name)?.as_str()?;
    if !crate::test_runner::plain_script(text) {
        return None;
    }
    let script_words = crate::test_runner::program_words(text)?;
    let (runner, inner_dir) = match_direct_js_runner(pack, &script_words)?;
    let folder = script
        .file
        .strip_suffix("package.json")?
        .trim_end_matches('/');
    let combined_dir = match (folder.is_empty(), inner_dir) {
        (true, d) => d.map(str::to_owned),
        (false, None) => Some(folder.to_owned()),
        (false, Some(inner)) => Some(format!("{folder}/{}", inner.trim_start_matches("./"))),
    };
    let rendered = render_js_test_files(combined_dir.as_deref(), files)?;
    let mut narrowed = command.trim_end().to_owned();
    for word in separator {
        narrowed.push(' ');
        narrowed.push_str(word);
    }
    if runner == JsTestRunner::Jest {
        narrowed.push_str(" --runTestsByPath");
    }
    for file in rendered {
        narrowed.push(' ');
        narrowed.push_str(&file);
    }
    crate::command::parse(&narrowed).ok()?;
    Some(narrowed)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DirectRunner {
    Node,
    Bun,
}

/// `command` with its test file or folder arguments replaced by the changed test `files`,
/// when it runs Node's test runner or Bun's test runner directly. The options that the runner
/// keeps stay in place. `None` when ADLC cannot prove the form.
fn direct_runner_test_targets_why(command: &str, files: &[&str]) -> Result<String, NarrowFallback> {
    if files.is_empty() {
        return Err(NarrowFallback::FileCategory);
    }
    let parsed = crate::command::parse(command).map_err(|_| NarrowFallback::RunnerForm)?;
    let program = parsed
        .iter()
        .position(|word| !word.assignment_ok)
        .ok_or(NarrowFallback::RunnerForm)?;
    let name = crate::mutation::related::program_name(&parsed[program].text);
    let runner = match name {
        "node" => DirectRunner::Node,
        "bun" => DirectRunner::Bun,
        _ => return Err(NarrowFallback::RunnerForm),
    };
    let args = &parsed[program + 1..];
    let kept = direct_runner_kept_indexes(runner, args)?;
    if files
        .iter()
        .any(|file| !direct_runner_test_file(runner, file))
    {
        return Err(NarrowFallback::FileCategory);
    }
    let mut rendered = Vec::new();
    for (index, word) in parsed.iter().enumerate() {
        if index < program {
            let (name, value) = word
                .text
                .split_once('=')
                .ok_or(NarrowFallback::Unquotable)?;
            let value =
                crate::mutation::related::literal(value).ok_or(NarrowFallback::Unquotable)?;
            rendered.push(format!("{name}={value}"));
        } else if index == program || kept.iter().any(|kept| *kept == index - program - 1) {
            rendered.push(
                crate::mutation::related::literal(&word.text).ok_or(NarrowFallback::Unquotable)?,
            );
        }
    }
    let mut seen: Vec<&str> = Vec::new();
    for &file in files {
        if seen.contains(&file) {
            continue;
        }
        seen.push(file);
        let argument = format!("./{file}");
        rendered
            .push(crate::mutation::related::literal(&argument).ok_or(NarrowFallback::Unquotable)?);
    }
    let narrowed = rendered.join(" ");
    crate::command::parse(&narrowed).map_err(|_| NarrowFallback::Unquotable)?;
    Ok(narrowed)
}

/// The indexes of the words after the runner program that a narrowed command keeps, such as
/// its options and the `test` subcommand of Bun. `None` when an option is unknown or a value
/// is missing.
fn direct_runner_kept_indexes(
    runner: DirectRunner,
    args: &[adlc_ticket::program::Word],
) -> Result<Vec<usize>, NarrowFallback> {
    match runner {
        DirectRunner::Node => {
            let flags = [
                "--test",
                "--experimental-test-coverage",
                "--test-force-exit",
                "--enable-source-maps",
            ];
            let values = [
                "--import",
                "--require",
                "-r",
                "--loader",
                "--test-concurrency",
                "--test-timeout",
                "--test-reporter",
                "--test-reporter-destination",
                "--test-global-setup",
            ];
            let mut kept = Vec::new();
            let mut tests = 0;
            let mut index = 0;
            while index < args.len() {
                let text = args[index].text.as_str();
                if flags.contains(&text) {
                    tests += usize::from(text == "--test");
                    kept.push(index);
                    index += 1;
                } else if values.contains(&text) {
                    kept.push(index);
                    let value = args.get(index + 1).ok_or(NarrowFallback::RunnerForm)?;
                    if value.text.is_empty() || value.text.starts_with('-') {
                        return Err(NarrowFallback::RunnerForm);
                    }
                    kept.push(index + 1);
                    index += 2;
                } else if let Some((name, value)) = text.split_once('=')
                    && values.contains(&name)
                {
                    if value.is_empty() || value.chars().any(char::is_control) {
                        return Err(NarrowFallback::RunnerForm);
                    }
                    kept.push(index);
                    index += 1;
                } else if text.starts_with('-') {
                    return Err(NarrowFallback::RunnerForm);
                } else {
                    index += 1;
                }
            }
            if tests != 1 {
                return Err(NarrowFallback::RunnerForm);
            }
            Ok(kept)
        }
        DirectRunner::Bun => {
            let Some((test, rest)) = args.split_first() else {
                return Err(NarrowFallback::RunnerForm);
            };
            if test.text != "test" || rest.iter().any(|word| word.text.starts_with('-')) {
                return Err(NarrowFallback::RunnerForm);
            }
            Ok(vec![0])
        }
    }
}

fn direct_runner_test_file(runner: DirectRunner, file: &str) -> bool {
    if file.is_empty()
        || file.starts_with('/')
        || file
            .chars()
            .any(|c| c.is_control() || "\\:*?[]{}!()".contains(c))
        || file
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return false;
    }
    let extensions: &[&str] = match runner {
        DirectRunner::Node => &[".js", ".mjs", ".cjs", ".ts", ".mts", ".cts"],
        DirectRunner::Bun => &[".js", ".mjs", ".cjs", ".ts", ".mts", ".cts", ".jsx", ".tsx"],
    };
    extensions.iter().any(|extension| file.ends_with(extension))
}

/// The crate folder and package name of an existing Rust file whose package manifest
/// ADLC reads, for widening a file that maps to no test target to its package.
fn readable_package(top: &Path, file: &str) -> Option<(String, String)> {
    if !top.join(file).is_file() {
        return None;
    }
    let (dir, _) = crate_split(file)?;
    let text = std::fs::read_to_string(top.join(&dir).join("Cargo.toml")).ok()?;
    let package = manifest_package(&text)?;
    Some((dir, package))
}

/// Whether `file` is a library source file whose module subtree holds a library test that
/// libtest names. A changed source file with no such test adds no target.
pub(crate) fn library_test_file(top: &Path, file: &str) -> bool {
    if !top.join(file).is_file() {
        return false;
    }
    let before = |_: &str| None;
    covered_targets(top, file, &before).is_some_and(|covered| {
        covered
            .iter()
            .any(|covered| matches!(covered.target, NarrowTarget::Lib { .. }))
    })
}

/// One narrowed Cargo command and the files that it covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CargoScope {
    pub(crate) command: String,
    pub(crate) files: Vec<String>,
}

/// `command` limited to the test targets or modules of `files`. A command splits when its
/// targets need different filters, because libtest applies every filter after `--` to every
/// test binary that the command builds.
pub fn cargo_test_commands(top: &Path, command: &str, files: &[&str]) -> Option<Vec<String>> {
    let before = |_: &str| None;
    cargo_commands_why(top, command, files, &before)
        .ok()
        .map(|scopes| scopes.into_iter().map(|scope| scope.command).collect())
}

/// `command` narrowed to one command when all files fit one command. A mix that needs
/// separate commands gives `None`; callers that run commands use [`cargo_test_commands`].
pub fn cargo_test_targets(top: &Path, command: &str, files: &[&str]) -> Option<String> {
    let before = |_: &str| None;
    let mut scopes = cargo_commands_why(top, command, files, &before).ok()?;
    (scopes.len() == 1).then(|| scopes.remove(0).command)
}

#[cfg(test)]
fn cargo_test_targets_why(
    top: &Path,
    command: &str,
    files: &[&str],
    harness_before: &dyn Fn(&str) -> Option<String>,
) -> Result<String, NarrowFallback> {
    let mut scopes = cargo_commands_why(top, command, files, harness_before)?;
    (scopes.len() == 1)
        .then(|| scopes.remove(0).command)
        .ok_or(NarrowFallback::FileCategory)
}

pub(crate) fn cargo_commands_at(
    top: &Path,
    command: &str,
    files: &[&str],
    harness_before: &dyn Fn(&str) -> Option<String>,
) -> Option<Vec<CargoScope>> {
    cargo_commands_why(top, command, files, harness_before).ok()
}

fn cargo_commands_why(
    top: &Path,
    command: &str,
    files: &[&str],
    harness_before: &dyn Fn(&str) -> Option<String>,
) -> Result<Vec<CargoScope>, NarrowFallback> {
    let runner_form = || NarrowFallback::RunnerForm;
    let file_category = || NarrowFallback::FileCategory;
    if files.is_empty() {
        return Err(file_category());
    }
    let words = crate::command::words(command);
    let (program, args) = words.split_first().ok_or_else(runner_form)?;
    let name = Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(runner_form)?;
    if !matches!(name, "cargo" | "cargo.exe") {
        return Err(runner_form());
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let args = match args.as_slice() {
        [toolchain, "test", rest @ ..] if toolchain.starts_with('+') => rest,
        ["test", rest @ ..] => rest,
        _ => return Err(runner_form()),
    };
    let selection = packages(args).ok_or_else(runner_form)?;
    let selected = |dir: &str, package: &str| match &selection {
        Selection::Packages(names) => names.contains(&package),
        Selection::Workspace => true,
        Selection::Current => dir.is_empty(),
    };
    let mut contributions: Vec<Contribution> = Vec::new();
    for file in files {
        let covered = covered_targets(top, file, harness_before);
        let Some(covered) = covered else {
            let Some((dir, package)) = readable_package(top, file) else {
                return Err(file_category());
            };
            if !selected(&dir, &package) {
                return Err(NarrowFallback::PackageNotSelected);
            }
            contributions.push(Contribution::PackageWide {
                package,
                file: (*file).to_string(),
            });
            continue;
        };
        for covered in covered {
            let dir = covered.dir.as_str();
            let manifest = top.join(dir).join("Cargo.toml");
            let package = match package_name(&manifest) {
                Some(package) => package,
                None => {
                    let Some(package) =
                        manifest_package(&std::fs::read_to_string(&manifest).unwrap_or_default())
                    else {
                        return Err(file_category());
                    };
                    if !selected(dir, &package) {
                        return Err(NarrowFallback::PackageNotSelected);
                    }
                    contributions.push(Contribution::PackageWide {
                        package,
                        file: (*file).to_string(),
                    });
                    continue;
                }
            };
            if !selected(dir, &package) {
                return Err(NarrowFallback::PackageNotSelected);
            }
            let file = (*file).to_string();
            match covered.target {
                NarrowTarget::Lib { filter } => contributions.push(Contribution::Lib {
                    package,
                    filter,
                    file,
                }),
                NarrowTarget::Integration { target, filter } => {
                    contributions.push(Contribution::Integration {
                        package,
                        target,
                        filter,
                        file,
                    })
                }
            }
        }
    }
    // A file that widens to its package runs the whole package, so its other target
    // restrictions add nothing. Other packages keep their own targets and filters.
    let widened: BTreeSet<String> = contributions
        .iter()
        .filter_map(|contribution| match contribution {
            Contribution::PackageWide { package, .. } => Some(package.clone()),
            _ => None,
        })
        .collect();
    contributions.retain(|contribution| match contribution {
        Contribution::PackageWide { .. } => true,
        Contribution::Lib { package, .. } | Contribution::Integration { package, .. } => {
            !widened.contains(package)
        }
    });

    let base = |packages: &[String]| -> Option<String> {
        let only_owners = match &selection {
            Selection::Packages(names) => names
                .iter()
                .all(|name| packages.iter().any(|owner| owner == name)),
            Selection::Workspace => false,
            Selection::Current => true,
        };
        if only_owners {
            Some(command.trim_end().to_string())
        } else {
            with_packages(command, packages)
        }
    };
    let mut scopes: Vec<CargoScope> = Vec::new();

    // Whole packages first: one command can run several packages whole.
    let mut packages: Vec<String> = Vec::new();
    let mut scope_files: Vec<String> = Vec::new();
    for contribution in &contributions {
        if let Contribution::PackageWide { package, file } = contribution {
            push_unique(&mut packages, package);
            push_unique(&mut scope_files, file);
        }
    }
    if !packages.is_empty() {
        scopes.push(CargoScope {
            command: base(&packages).ok_or_else(runner_form)?,
            files: scope_files,
        });
    }

    // Whole integration targets: no filter, so they can share one command.
    let mut whole_packages: Vec<String> = Vec::new();
    let mut whole_targets: Vec<String> = Vec::new();
    let mut whole_files: Vec<String> = Vec::new();
    let mut integrations: Vec<IntegrationCoverage> = Vec::new();
    for contribution in &contributions {
        let Contribution::Integration {
            package,
            target,
            filter,
            file,
        } = contribution
        else {
            continue;
        };
        let index = integrations
            .iter()
            .position(|group| group.package == *package && group.target == *target);
        let group = match index {
            Some(index) => &mut integrations[index],
            None => {
                integrations.push(IntegrationCoverage {
                    package: package.clone(),
                    target: target.clone(),
                    whole: false,
                    filters: Vec::new(),
                    files: Vec::new(),
                });
                integrations.last_mut().ok_or_else(runner_form)?
            }
        };
        push_unique(&mut group.files, file);
        match filter {
            Some(filter) => {
                if !group.whole && !group.filters.contains(filter) {
                    group.filters.push(filter.clone());
                }
            }
            None => {
                group.whole = true;
                group.filters.clear();
            }
        }
    }
    for group in integrations.iter().filter(|group| group.whole) {
        push_unique(&mut whole_packages, &group.package);
        push_unique(&mut whole_targets, &group.target);
        for file in &group.files {
            push_unique(&mut whole_files, file);
        }
    }
    if !whole_targets.is_empty() {
        let mut narrowed = base(&whole_packages).ok_or_else(runner_form)?;
        for target in &whole_targets {
            narrowed.push_str(" --test ");
            narrowed.push_str(target);
        }
        scopes.push(CargoScope {
            command: narrowed,
            files: whole_files,
        });
    }

    // Library filters: packages with the same filter set can share one command.
    let mut libs: Vec<(String, Vec<String>, Vec<String>)> = Vec::new();
    for contribution in &contributions {
        let Contribution::Lib {
            package,
            filter,
            file,
        } = contribution
        else {
            continue;
        };
        let index = libs.iter().position(|(owner, ..)| owner == package);
        let (_, filters, files) = match index {
            Some(index) => &mut libs[index],
            None => {
                libs.push((package.clone(), Vec::new(), Vec::new()));
                &mut libs.last_mut().ok_or_else(runner_form)?
            }
        };
        push_unique(filters, filter);
        push_unique(files, file);
    }
    let mut lib_groups: Vec<(Vec<String>, Vec<String>, Vec<String>)> = Vec::new();
    for (package, filters, files) in libs {
        let index = lib_groups.iter().position(|(kept, ..)| *kept == filters);
        let (_, packages, group_files) = match index {
            Some(index) => &mut lib_groups[index],
            None => {
                lib_groups.push((filters, Vec::new(), Vec::new()));
                &mut lib_groups.last_mut().ok_or_else(runner_form)?
            }
        };
        push_unique(packages, &package);
        for file in files {
            push_unique(group_files, &file);
        }
    }
    for (filters, packages, files) in lib_groups {
        let mut narrowed = base(&packages).ok_or_else(runner_form)?;
        narrowed.push_str(" --lib");
        push_filters(&mut narrowed, &filters);
        scopes.push(CargoScope {
            command: narrowed,
            files,
        });
    }

    // Filtered integration targets: a command carries one target name and one filter set,
    // so its filters cannot apply to another target.
    let mut integration_groups: Vec<FilteredIntegration> = Vec::new();
    for group in integrations.into_iter().filter(|group| !group.whole) {
        let index = integration_groups
            .iter()
            .position(|kept| kept.target == group.target && kept.filters == group.filters);
        let kept = match index {
            Some(index) => &mut integration_groups[index],
            None => {
                integration_groups.push(FilteredIntegration {
                    target: group.target.clone(),
                    filters: group.filters.clone(),
                    packages: Vec::new(),
                    files: Vec::new(),
                });
                &mut integration_groups.last_mut().ok_or_else(runner_form)?
            }
        };
        push_unique(&mut kept.packages, &group.package);
        for file in &group.files {
            push_unique(&mut kept.files, file);
        }
    }
    for group in integration_groups {
        let mut narrowed = base(&group.packages).ok_or_else(runner_form)?;
        narrowed.push_str(" --test ");
        narrowed.push_str(&group.target);
        push_filters(&mut narrowed, &group.filters);
        scopes.push(CargoScope {
            command: narrowed,
            files: group.files,
        });
    }
    if scopes.is_empty() {
        return Err(file_category());
    }
    Ok(scopes)
}

enum Contribution {
    PackageWide {
        package: String,
        file: String,
    },
    Lib {
        package: String,
        filter: String,
        file: String,
    },
    Integration {
        package: String,
        target: String,
        filter: Option<String>,
        file: String,
    },
}

struct IntegrationCoverage {
    package: String,
    target: String,
    whole: bool,
    filters: Vec<String>,
    files: Vec<String>,
}

struct FilteredIntegration {
    target: String,
    filters: Vec<String>,
    packages: Vec<String>,
    files: Vec<String>,
}

fn push_unique<T: Clone + PartialEq>(items: &mut Vec<T>, item: &T) {
    if !items.contains(item) {
        items.push(item.clone());
    }
}

fn push_filters(narrowed: &mut String, filters: &[String]) {
    if filters.is_empty() {
        return;
    }
    narrowed.push_str(" --");
    for filter in filters {
        narrowed.push(' ');
        narrowed.push_str(filter);
    }
}

/// `command` limited to the test targets or modules of `files` with one nextest filterset.
fn nextest_test_targets_why(
    top: &Path,
    command: &str,
    files: &[&str],
    harness_before: &dyn Fn(&str) -> Option<String>,
) -> Result<String, NarrowFallback> {
    let runner_form = || NarrowFallback::RunnerForm;
    let file_category = || NarrowFallback::FileCategory;
    if files.is_empty() {
        return Err(file_category());
    }
    let (packages, workspace) =
        crate::related_cargo::nextest_command_selection(command).ok_or_else(runner_form)?;
    let root = std::fs::read_to_string(top.join("Cargo.toml")).map_err(|_| runner_form())?;
    let mut groups: Vec<NextestGroup> = Vec::new();
    let selected = |dir: &str, package: &str| {
        if workspace {
            true
        } else if !packages.is_empty() {
            packages.iter().any(|name| name.as_str() == package)
        } else {
            dir.is_empty() && !root.contains("default-members")
        }
    };
    fn add_group(
        groups: &mut Vec<NextestGroup>,
        package: String,
        binary: Option<String>,
        whole_package: bool,
    ) {
        if let Some(group) = groups
            .iter_mut()
            .find(|group| group.package == package && group.binary == binary)
        {
            if whole_package {
                group.whole_package = true;
                group.whole = true;
                group.filters.clear();
            }
            return;
        }
        groups.push(NextestGroup {
            package,
            binary,
            whole: whole_package,
            whole_package,
            filters: Vec::new(),
        });
    }
    for file in files {
        let covered = covered_targets(top, file, harness_before);
        let Some(covered) = covered else {
            let Some((dir, package)) = readable_package(top, file) else {
                return Err(file_category());
            };
            if !selected(&dir, &package) {
                return Err(NarrowFallback::PackageNotSelected);
            }
            add_group(&mut groups, package, None, true);
            continue;
        };
        for covered in covered {
            let dir = covered.dir.as_str();
            let manifest = top.join(dir).join("Cargo.toml");
            let package = match package_name(&manifest) {
                Some(package) => package,
                None => {
                    let Some(package) =
                        manifest_package(&std::fs::read_to_string(&manifest).unwrap_or_default())
                    else {
                        return Err(file_category());
                    };
                    if !selected(dir, &package) {
                        return Err(NarrowFallback::PackageNotSelected);
                    }
                    add_group(&mut groups, package, None, true);
                    continue;
                }
            };
            if !selected(dir, &package) {
                return Err(NarrowFallback::PackageNotSelected);
            }
            let (binary, filter) = match covered.target {
                NarrowTarget::Lib { filter } => (None, Some(filter)),
                NarrowTarget::Integration { target, filter } => (Some(target), filter),
            };
            add_group(&mut groups, package.clone(), binary.clone(), false);
            let Some(group) = groups
                .iter_mut()
                .find(|group| group.package == package && group.binary == binary)
            else {
                return Err(runner_form());
            };
            match filter {
                Some(filter) => {
                    let pattern = format!("/^{filter}/");
                    if !group.whole && !group.filters.contains(&pattern) {
                        group.filters.push(pattern);
                    }
                }
                None => {
                    group.whole = true;
                    group.filters.clear();
                }
            }
        }
    }
    // A widened package runs whole, so its other groups add nothing.
    let widened: BTreeSet<String> = groups
        .iter()
        .filter(|group| group.whole_package)
        .map(|group| group.package.clone())
        .collect();
    groups.retain(|group| group.whole_package || !widened.contains(&group.package));
    if groups.is_empty() {
        return Err(file_category());
    }
    let mut clauses = Vec::new();
    for group in groups {
        if group.whole_package {
            clauses.push(format!("package(={})", group.package));
            continue;
        }
        let mut clause = format!("package(={})", group.package);
        match &group.binary {
            Some(binary) => {
                clause.push_str(&format!(" & kind(=test) & binary(={binary})"));
            }
            None => clause.push_str(" & (kind(=lib) | kind(=proc-macro))"),
        }
        if !group.whole {
            let filters = group
                .filters
                .iter()
                .map(|filter| format!("test({filter})"))
                .collect::<Vec<_>>()
                .join(" | ");
            clause.push_str(&format!(" & ({filters})"));
        }
        clauses.push(clause);
    }
    let filter = clauses.join(" | ");
    let narrowed = format!("{} -E '{}'", command.trim_end(), filter);
    crate::command::parse(&narrowed).map_err(|_| NarrowFallback::Unquotable)?;
    Ok(narrowed)
}

struct NextestGroup {
    package: String,
    binary: Option<String>,
    whole: bool,
    whole_package: bool,
    filters: Vec<String>,
}

/// A narrowed target for one covered test file.
#[derive(Clone, PartialEq, Eq)]
enum NarrowTarget {
    /// An integration test target with an optional module filter. `None` runs every test
    /// of the target.
    Integration {
        target: String,
        filter: Option<String>,
    },
    /// The library test target with a module filter.
    Lib { filter: String },
}

/// A covered file's crate folder and the target that runs its tests.
struct CoveredTarget {
    dir: String,
    target: NarrowTarget,
}

/// The narrowed targets that run the tests of `file`.
///
/// The forms are the integration targets and test modules that [`module_of`] reads, a
/// library source file whose module path Cargo finds from `src/lib.rs`, and a file under
/// `tests/support/` that a test target or library file includes with `#[path]` or
/// `include!`.
fn covered_targets(
    top: &Path,
    file: &str,
    harness_before: &dyn Fn(&str) -> Option<String>,
) -> Option<Vec<CoveredTarget>> {
    if let Some((dir, target)) = target_of(file) {
        // A changed harness that only gained plain `mod` lines runs the added modules.
        if file.ends_with("/main.rs")
            && let Some(before) = harness_before(file)
            && let Some(modules) = harness_added_modules(top, file, &before)
        {
            let mut covered = Vec::new();
            for module_file in modules {
                let (module_dir, module_target, module) = module_of(top, &module_file)?;
                push_covered(
                    &mut covered,
                    module_dir,
                    NarrowTarget::Integration {
                        target: module_target,
                        filter: Some(format!("{module}::")),
                    },
                );
            }
            if !covered.is_empty() {
                return Some(covered);
            }
        }
        return Some(vec![CoveredTarget {
            dir: dir.to_string(),
            target: NarrowTarget::Integration {
                target,
                filter: None,
            },
        }]);
    }
    if let Some((dir, target, module)) = module_of(top, file) {
        return Some(vec![CoveredTarget {
            dir: dir.to_string(),
            target: NarrowTarget::Integration {
                target,
                filter: Some(format!("{module}::")),
            },
        }]);
    }
    if let Some((dir, target, _)) = shared_module_of(top, file) {
        return Some(vec![CoveredTarget {
            dir: dir.to_string(),
            target: NarrowTarget::Integration {
                target,
                filter: None,
            },
        }]);
    }
    include_targets(top, file)
}

/// Whether `file` is a Rust file that a crate target cannot include without its path.
fn include_targets(top: &Path, file: &str) -> Option<Vec<CoveredTarget>> {
    let (dir, rest) = crate_split(file)?;
    let lib_source = rest.starts_with("src/");
    let shared = rest.starts_with("tests/support/");
    if !lib_source && !shared {
        return None;
    }
    if !top.join(file).is_file() {
        return None;
    }
    let crate_root = top.join(&dir);
    package_name(&crate_root.join("Cargo.toml"))?;
    let graph = include_graph(top, &dir)?;
    if graph.unknown {
        return None;
    }
    let lib_ok = lib_eligible(top, &dir);
    let mut context = IdentityContext {
        top,
        dir: &dir,
        graph: &graph,
        lib_ok,
        base: BTreeMap::new(),
        memo: BTreeMap::new(),
    };
    let identities = context.identities(file, &mut BTreeSet::new())?;
    let mut covered: Vec<CoveredTarget> = Vec::new();
    for identity in identities {
        match identity.zone {
            Zone::Lib => {
                if identity.prefix.is_empty() || !lib_prefix_has_tests(top, &dir, &identity.prefix)
                {
                    continue;
                }
                let filter = format!("{}::", identity.prefix.join("::"));
                push_covered(&mut covered, &dir, NarrowTarget::Lib { filter });
            }
            Zone::Integration(target) => {
                let filter = if identity.whole_target {
                    None
                } else {
                    match identity.prefix.first() {
                        None => None,
                        Some(_) => {
                            if !integration_prefix_has_tests(top, &dir, &target, &identity.prefix) {
                                continue;
                            }
                            Some(format!("{}::", identity.prefix[0]))
                        }
                    }
                };
                push_covered(
                    &mut covered,
                    &dir,
                    NarrowTarget::Integration { target, filter },
                );
            }
        }
    }
    (!covered.is_empty()).then_some(covered)
}

fn push_covered(covered: &mut Vec<CoveredTarget>, dir: &str, target: NarrowTarget) {
    if !covered
        .iter()
        .any(|other| other.dir == dir && other.target == target)
    {
        covered.push(CoveredTarget {
            dir: dir.to_string(),
            target,
        });
    }
}

/// The crate folder and the part of `file` inside it, or `None` for a file outside `src/`
/// and `tests/`.
fn crate_split(file: &str) -> Option<(String, String)> {
    let src = file.find("/src/").map(|at| (at, "/src/"));
    let tests = file.find("/tests/").map(|at| (at, "/tests/"));
    let hit = match (src, tests) {
        (Some(a), Some(b)) => Some(if a.0 < b.0 { a } else { b }),
        (Some(a), None) | (None, Some(a)) => Some(a),
        (None, None) => None,
    };
    if let Some((at, _)) = hit {
        let dir = &file[..at];
        if dir.is_empty() || dir.contains("/src/") || dir.contains("/tests/") {
            return None;
        }
        return Some((dir.to_string(), file[at + 1..].to_string()));
    }
    if file.starts_with("src/") || file.starts_with("tests/") {
        return Some((String::new(), file.to_string()));
    }
    None
}

/// A module path that a test file's tests live under, in one target.
#[derive(Clone, PartialEq, Eq)]
struct Identity {
    zone: Zone,
    prefix: Vec<String>,
    /// A file under `tests/` that a harness `tests/<name>/main.rs` includes with a plain
    /// `#[path = "…"] mod <name>;`. A helper can be called by any test of the target, so it
    /// maps to the whole target.
    whole_target: bool,
}

#[derive(Clone, PartialEq, Eq)]
enum Zone {
    Integration(String),
    Lib,
}

/// How another file includes a changed file.
#[derive(Clone)]
enum EdgeKind {
    /// A plain `mod <name>;` declaration. Its child module is `<name>`.
    Plain(String),
    /// A `#[path = "…"] mod <name>;` declaration.
    Path(String),
    /// An `include!("…")` call.
    Include,
}

/// The module declarations and includes of the crate's Rust files, as edges from the
/// included file to its including files.
struct IncludeGraph {
    edges: BTreeMap<String, Vec<(String, EdgeKind)>>,
    scans: BTreeMap<String, FileScan>,
    unknown: bool,
}

/// A parsed Rust file's top-level `mod` declarations and `include!` paths.
#[derive(Clone, Default)]
struct FileScan {
    mods: Vec<ScannedMod>,
    includes: Vec<String>,
    unknown: bool,
}

#[derive(Clone)]
struct ScannedMod {
    name: String,
    path: Option<String>,
}

struct IdentityContext<'a> {
    top: &'a Path,
    dir: &'a str,
    graph: &'a IncludeGraph,
    lib_ok: bool,
    base: BTreeMap<String, Vec<Identity>>,
    memo: BTreeMap<String, Option<Vec<Identity>>>,
}

impl IdentityContext<'_> {
    /// The identities that a file has by its own place in a crate target.
    fn base_identities(&mut self, file: &str) -> Vec<Identity> {
        if let Some(found) = self.base.get(file) {
            return found.clone();
        }
        let mut found = Vec::new();
        if let Some((dir, target)) = target_of(file) {
            if dir == self.dir {
                found.push(Identity {
                    zone: Zone::Integration(target),
                    prefix: Vec::new(),
                    whole_target: false,
                });
            }
        } else if let Some((dir, target, module)) = module_of(self.top, file) {
            if dir == self.dir {
                found.push(Identity {
                    zone: Zone::Integration(target),
                    prefix: vec![module],
                    whole_target: false,
                });
            }
        } else if self.lib_ok {
            let rest = if self.dir.is_empty() {
                Some(file)
            } else {
                file.strip_prefix(&format!("{}/", self.dir))
            };
            if let Some(rest) = rest
                && rest.starts_with("src/")
                && let Some(prefix) = standard_lib_module(self.top, self.dir, rest)
            {
                found.push(Identity {
                    zone: Zone::Lib,
                    prefix,
                    whole_target: false,
                });
            }
        }
        self.base.insert(file.to_string(), found.clone());
        found
    }

    /// Every identity of `file`: its own place, and each place that an including file
    /// gives it, transitively.
    fn identities(&mut self, file: &str, visiting: &mut BTreeSet<String>) -> Option<Vec<Identity>> {
        if let Some(done) = self.memo.get(file) {
            return done.clone();
        }
        if !visiting.insert(file.to_string()) {
            return None;
        }
        let mut found = self.base_identities(file);
        if let Some(parents) = self.graph.edges.get(file).cloned() {
            for (parent, edge) in parents {
                for identity in self.identities(&parent, visiting)? {
                    let harness_path = matches!(edge, EdgeKind::Path(_))
                        && identity.prefix.is_empty()
                        && target_of(&parent).is_some()
                        && parent.ends_with("/main.rs");
                    let prefix = match &edge {
                        EdgeKind::Plain(name) => {
                            let mut path = identity.prefix.clone();
                            path.push(name.clone());
                            path
                        }
                        EdgeKind::Path(name) => {
                            if identity.prefix.is_empty() {
                                vec![name.clone()]
                            } else {
                                identity.prefix.clone()
                            }
                        }
                        EdgeKind::Include => identity.prefix.clone(),
                    };
                    let next = Identity {
                        zone: identity.zone.clone(),
                        prefix,
                        whole_target: identity.whole_target || harness_path,
                    };
                    if !found.contains(&next) {
                        found.push(next);
                    }
                }
            }
        }
        visiting.remove(file);
        self.memo.insert(file.to_string(), Some(found.clone()));
        Some(found)
    }
}

/// Whether the crate in `dir` has a plain library target at `src/lib.rs` that Cargo
/// discovers, with no binary that may compile the same source files.
fn lib_eligible(top: &Path, dir: &str) -> bool {
    let root = top.join(dir);
    if !root.join("src/lib.rs").is_file() {
        return false;
    }
    if root.join("src/main.rs").exists() || root.join("src/bin").is_dir() {
        return false;
    }
    let Ok(manifest) = std::fs::read_to_string(root.join("Cargo.toml")) else {
        return false;
    };
    let mut section = "";
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            if line.starts_with("[[bin]]") {
                return false;
            }
            section = line;
            continue;
        }
        if section == "[lib]"
            && line
                .split_once('=')
                .is_some_and(|(key, _)| key.trim() == "path")
        {
            return false;
        }
    }
    true
}

/// The module path of the library source file `rest` (such as `src/area/mod.rs`), when
/// every parent from `src/lib.rs` down declares its part with a plain `mod` line.
fn standard_lib_module(top: &Path, dir: &str, rest: &str) -> Option<Vec<String>> {
    let rel = rest.strip_prefix("src/")?.strip_suffix(".rs")?;
    if rel == "lib" {
        return Some(Vec::new());
    }
    let mut parts: Vec<&str> = rel.split('/').collect();
    if parts.last() == Some(&"mod") {
        parts.pop();
    }
    if parts.is_empty() || !parts.iter().all(|part| identifier(part)) {
        return None;
    }
    let src = top.join(dir).join("src");
    for depth in 0..parts.len() {
        let parent = if depth == 0 {
            src.join("lib.rs")
        } else {
            let ancestors = parts[..depth].join("/");
            let flat = src.join(format!("{ancestors}.rs"));
            let nested = src.join(&ancestors).join("mod.rs");
            match (flat.is_file(), nested.is_file()) {
                (true, false) => flat,
                (false, true) => nested,
                _ => return None,
            }
        };
        let text = std::fs::read_to_string(&parent).ok()?;
        let scan = scan_rust(&text);
        let declared = scan
            .mods
            .iter()
            .any(|item| item.name == parts[depth] && item.path.is_none());
        if !declared {
            return None;
        }
    }
    Some(parts.into_iter().map(str::to_owned).collect())
}

/// The declarations and includes of every Rust file of the crate, with each file mapped
/// to the files that include it.
fn include_graph(top: &Path, dir: &str) -> Option<IncludeGraph> {
    let root = top.join(dir);
    let mut files = Vec::new();
    collect_rust_files(&root.join("src"), &mut files);
    collect_rust_tests(&root.join("tests"), &mut files);
    files.sort();
    let mut graph = IncludeGraph {
        edges: BTreeMap::new(),
        scans: BTreeMap::new(),
        unknown: false,
    };
    let mut path_files: BTreeSet<String> = BTreeSet::new();
    for path in &files {
        let Some(rel) = rel_path(top, path) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let scan = scan_rust(&text);
        if scan.unknown {
            graph.unknown = true;
        }
        let folder = path.parent().unwrap_or(top).to_path_buf();
        for item in &scan.mods {
            if let Some(value) = &item.path {
                let target = crate::module_paths::normalize(&folder.join(value));
                let Some(target_rel) = rel_path(top, &target) else {
                    continue;
                };
                let is_mod = target.file_name().and_then(|name| name.to_str()) == Some("mod.rs");
                if !is_mod && !is_root_rust_file(&target_rel) {
                    path_files.insert(target_rel.clone());
                }
                graph
                    .edges
                    .entry(target_rel)
                    .or_default()
                    .push((rel.clone(), EdgeKind::Path(item.name.clone())));
            }
        }
        for value in &scan.includes {
            let target = crate::module_paths::normalize(&folder.join(value));
            if let Some(target_rel) = rel_path(top, &target) {
                graph
                    .edges
                    .entry(target_rel)
                    .or_default()
                    .push((rel.clone(), EdgeKind::Include));
            }
        }
        graph.scans.insert(rel, scan);
    }
    for (rel, scan) in &graph.scans {
        let Some(child_dir) = plain_child_dir(top, rel) else {
            if scan.mods.iter().any(|item| item.path.is_none()) {
                graph.unknown = true;
            }
            continue;
        };
        if path_files.contains(rel) && !rel.ends_with("/mod.rs") && !is_root_rust_file(rel) {
            if scan.mods.iter().any(|item| item.path.is_none()) {
                graph.unknown = true;
            }
            continue;
        }
        for item in &scan.mods {
            if item.path.is_some() {
                continue;
            }
            let single = child_dir.join(format!("{}.rs", item.name));
            let nested = child_dir.join(&item.name).join("mod.rs");
            let target = match (single.is_file(), nested.is_file()) {
                (true, false) => single,
                (false, true) => nested,
                (true, true) => {
                    graph.unknown = true;
                    continue;
                }
                (false, false) => continue,
            };
            if let Some(target_rel) = rel_path(top, &target) {
                graph
                    .edges
                    .entry(target_rel)
                    .or_default()
                    .push((rel.clone(), EdgeKind::Plain(item.name.clone())));
            }
        }
    }
    Some(graph)
}

fn rel_path(top: &Path, path: &Path) -> Option<String> {
    let base = crate::module_paths::normalize(top);
    let full = crate::module_paths::normalize(path);
    full.strip_prefix(&base)
        .ok()
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
}

fn collect_rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if kind.is_dir() {
            if name.starts_with('.') || name == "target" || path.join("Cargo.toml").exists() {
                continue;
            }
            collect_rust_files(&path, out);
        } else if kind.is_file() && name.ends_with(".rs") {
            out.push(path);
        }
    }
}

/// The Rust files of the test targets of `tests`, and of `tests/support`.
fn collect_rust_tests(tests: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(tests) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if kind.is_file() && name.ends_with(".rs") {
            out.push(path);
        } else if kind.is_dir() && (name == "support" || path.join("main.rs").is_file()) {
            collect_rust_files(&path, out);
        }
    }
}

/// Where the plain child modules of `file` sit.
fn plain_child_dir(top: &Path, file: &str) -> Option<PathBuf> {
    let path = top.join(file);
    let folder = path.parent()?.to_path_buf();
    let name = path.file_name()?.to_str()?;
    if matches!(name, "mod.rs" | "main.rs" | "lib.rs") || target_of(file).is_some() {
        return Some(folder);
    }
    let stem = name.strip_suffix(".rs")?;
    Some(folder.join(stem))
}

fn is_root_rust_file(file: &str) -> bool {
    let name = file.rsplit('/').next().unwrap_or(file);
    matches!(name, "lib.rs" | "main.rs") || target_of(file).is_some()
}

fn identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The name of a top-level `mod <name>;` declaration line, with optional `pub` or
/// `pub(...)`, or `None`.
fn plain_mod_decl(line: &str) -> Option<&str> {
    let line = line.trim();
    let line = if let Some(after) = line.strip_prefix("pub") {
        if after.starts_with('(') {
            let close = after.find(')')?;
            after[close + 1..].trim_start()
        } else if after.starts_with(|c: char| c.is_whitespace()) {
            after.trim_start()
        } else {
            return None;
        }
    } else {
        line
    };
    let after = line.strip_prefix("mod")?;
    if !after.starts_with(|c: char| c.is_whitespace()) {
        return None;
    }
    let name = after.trim_start().strip_suffix(';')?.trim();
    identifier(name).then_some(name)
}

enum PathAttr {
    None,
    Path(String),
    Unknown,
}

fn attribute_has_path(attribute: &str) -> bool {
    let code = attribute.trim();
    let Some(inner) = code
        .strip_prefix("#[")
        .and_then(|rest| rest.strip_suffix(']'))
    else {
        return contains_word(code, "path");
    };
    let inner = inner.trim();
    let name: String = inner
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    name == "path" || (name == "cfg_attr" && contains_word(inner, "path"))
}

fn path_attribute(code: &str, original: &str) -> PathAttr {
    let code = code.trim();
    if !code.starts_with("#[") || !code.ends_with(']') {
        return PathAttr::None;
    }
    let inner_code = code[2..code.len() - 1].trim();
    let name: String = inner_code
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    if name == "cfg_attr" {
        return if contains_word(inner_code, "path") {
            PathAttr::Unknown
        } else {
            PathAttr::None
        };
    }
    if name != "path" {
        return PathAttr::None;
    }
    let original = original.trim();
    if !original.starts_with("#[") || !original.ends_with(']') {
        return PathAttr::Unknown;
    }
    let inner = original[2..original.len() - 1].trim();
    let Some(rest) = inner.strip_prefix("path") else {
        return PathAttr::Unknown;
    };
    let Some(rest) = rest.trim_start().strip_prefix('=') else {
        return PathAttr::Unknown;
    };
    let Some(rest) = rest.trim_start().strip_prefix('"') else {
        return PathAttr::Unknown;
    };
    let Some(end) = rest.find('"') else {
        return PathAttr::Unknown;
    };
    let value = &rest[..end];
    if value.is_empty() || value.contains('\\') || !rest[end + 1..].trim().is_empty() {
        return PathAttr::Unknown;
    }
    PathAttr::Path(value.to_string())
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn contains_word(text: &str, word: &str) -> bool {
    let bytes = text.as_bytes();
    text.match_indices(word).any(|(at, _)| {
        let before = at
            .checked_sub(1)
            .map(|index| !is_word_byte(bytes[index]))
            .unwrap_or(true);
        let after = bytes
            .get(at + word.len())
            .map(|byte| !is_word_byte(*byte))
            .unwrap_or(true);
        before && after
    })
}

/// The top-level `mod` declarations and `include!` paths of a Rust file, and whether it
/// has a path attribute or include that the narrowing cannot resolve.
fn scan_rust(text: &str) -> FileScan {
    let code = crate::test_imports::code_only(text);
    let mut scan = FileScan::default();
    let mut depth = 0i32;
    let mut attrs: Vec<(String, String)> = Vec::new();
    for (code_line, original_line) in code.split_inclusive('\n').zip(text.split_inclusive('\n')) {
        let mut rest_code = code_line;
        let mut rest_original = original_line;
        loop {
            let lead = rest_code.len() - rest_code.trim_start().len();
            let trimmed = &rest_code[lead..];
            if !trimmed.starts_with("#[") {
                break;
            }
            let mut brackets = 0usize;
            let mut end = None;
            for (index, c) in trimmed.char_indices() {
                match c {
                    '[' => brackets += 1,
                    ']' => {
                        brackets -= 1;
                        if brackets == 0 {
                            end = Some(index);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let original_lead = rest_original.len() - rest_original.trim_start().len();
            let Some(end) = end else {
                let attribute_code = trimmed.trim_end().to_string();
                let attribute_original = rest_original[original_lead..].trim_end().to_string();
                if attribute_has_path(&attribute_code) {
                    scan.unknown = true;
                }
                attrs.push((attribute_code, attribute_original));
                rest_code = "";
                break;
            };
            let attribute_code = trimmed[..=end].to_string();
            let attribute_original =
                rest_original[original_lead..original_lead + end + 1].to_string();
            attrs.push((attribute_code, attribute_original));
            rest_code = &rest_code[lead + end + 1..];
            rest_original = &rest_original[original_lead + end + 1..];
        }
        let trimmed = rest_code.trim();
        if trimmed.is_empty() {
            continue;
        }
        if depth == 0 {
            if let Some(name) = plain_mod_decl(trimmed) {
                let mut path: Option<String> = None;
                let mut bad = false;
                for (attribute_code, attribute_original) in &attrs {
                    match path_attribute(attribute_code, attribute_original) {
                        PathAttr::None => {}
                        PathAttr::Path(value) => {
                            if path.is_some() {
                                bad = true;
                            } else {
                                path = Some(value);
                            }
                        }
                        PathAttr::Unknown => bad = true,
                    }
                }
                if bad {
                    scan.unknown = true;
                } else {
                    scan.mods.push(ScannedMod {
                        name: name.to_string(),
                        path,
                    });
                }
            } else {
                for (attribute_code, attribute_original) in &attrs {
                    if !matches!(
                        path_attribute(attribute_code, attribute_original),
                        PathAttr::None
                    ) {
                        scan.unknown = true;
                    }
                }
            }
        } else {
            for (attribute_code, attribute_original) in &attrs {
                if !matches!(
                    path_attribute(attribute_code, attribute_original),
                    PathAttr::None
                ) {
                    scan.unknown = true;
                }
            }
        }
        attrs.clear();
        for byte in trimmed.bytes() {
            match byte {
                b'{' => depth += 1,
                b'}' => depth -= 1,
                _ => {}
            }
        }
    }
    scan_includes(&code, text, &mut scan);
    scan
}

fn scan_includes(code: &str, text: &str, scan: &mut FileScan) {
    let bytes = code.as_bytes();
    let mut at = 0usize;
    while let Some(found) = code[at..].find("include") {
        let start = at + found;
        let end = start + "include".len();
        let before_ok = start
            .checked_sub(1)
            .map(|index| !is_word_byte(bytes[index]))
            .unwrap_or(true);
        let after_ok = bytes
            .get(end)
            .map(|byte| !is_word_byte(*byte))
            .unwrap_or(true);
        at = end;
        if !before_ok || !after_ok {
            continue;
        }
        let mut index = end;
        while bytes
            .get(index)
            .is_some_and(|byte| byte.is_ascii_whitespace())
        {
            index += 1;
        }
        if bytes.get(index) != Some(&b'!') {
            continue;
        }
        index += 1;
        while bytes
            .get(index)
            .is_some_and(|byte| byte.is_ascii_whitespace())
        {
            index += 1;
        }
        let open = match bytes.get(index) {
            Some(b'(') => b')',
            Some(b'[') => b']',
            Some(b'{') => b'}',
            _ => continue,
        };
        let mut nest = 0i32;
        let mut close = None;
        for (offset, byte) in bytes.iter().enumerate().skip(index) {
            if *byte == bytes[index] {
                nest += 1;
            } else if *byte == open {
                nest -= 1;
                if nest == 0 {
                    close = Some(offset);
                    break;
                }
            }
        }
        let Some(close) = close else {
            scan.unknown = true;
            at = index + 1;
            continue;
        };
        let inner_code = &code[index + 1..close];
        let inner_original = &text[index + 1..close];
        let trimmed = inner_code.trim_start();
        if trimmed.starts_with('"') {
            let lead = inner_original.len() - inner_original.trim_start().len();
            if let Some((value, tail)) = plain_string(&inner_original[lead..])
                && tail.trim().is_empty()
            {
                scan.includes.push(value.to_string());
            } else {
                scan.unknown = true;
            }
        } else {
            let compact: String = inner_original
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let build_output = compact.starts_with("concat!(env!(\"OUT_DIR\"),")
                && compact.ends_with(')')
                && !compact.contains("..");
            if !build_output {
                scan.unknown = true;
            }
        }
        at = close + 1;
    }
}

fn plain_string(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix('"')?;
    let end = rest.find('"')?;
    let value = &rest[..end];
    if value.contains('\\') {
        return None;
    }
    Some((value, &rest[end + 1..]))
}

/// Whether the module subtree of `prefix` in the library of the crate in `dir` holds a
/// test that libtest names.
fn lib_prefix_has_tests(top: &Path, dir: &str, prefix: &[String]) -> bool {
    if prefix.is_empty() {
        return false;
    }
    let root = top.join(dir);
    let mut file = root.join("src/lib.rs");
    let mut child_dir = Some(root.join("src"));
    let mut custom = false;
    for segment in prefix {
        let Ok(text) = std::fs::read_to_string(&file) else {
            return false;
        };
        let scan = scan_rust(&text);
        let Some(item) = scan.mods.iter().find(|item| &item.name == segment) else {
            return false;
        };
        let folder = file.parent().unwrap_or(&root).to_path_buf();
        let (next, next_dir, next_custom) = if let Some(value) = &item.path {
            let path = crate::module_paths::normalize(&folder.join(value));
            let is_mod = path.file_name().and_then(|name| name.to_str()) == Some("mod.rs");
            let next_dir =
                is_mod.then(|| path.parent().map_or_else(PathBuf::new, Path::to_path_buf));
            (path, next_dir, !is_mod)
        } else {
            if custom {
                return false;
            }
            let Some(folder) = &child_dir else {
                return false;
            };
            let single = folder.join(format!("{segment}.rs"));
            let nested = folder.join(segment).join("mod.rs");
            let path = match (single.is_file(), nested.is_file()) {
                (true, false) => single,
                (false, true) => nested,
                _ => return false,
            };
            let next_dir = Some(folder.join(segment));
            (path, next_dir, false)
        };
        file = next;
        child_dir = next_dir;
        custom = next_custom;
    }
    subtree_has_tests(&file, child_dir.as_deref(), custom, &mut BTreeSet::new())
}

/// Whether the top-level module `prefix[0]` of the integration target `target` in the
/// crate in `dir` holds a test that libtest names.
fn integration_prefix_has_tests(top: &Path, dir: &str, target: &str, prefix: &[String]) -> bool {
    let Some(first) = prefix.first() else {
        return false;
    };
    let tests = top.join(dir).join("tests");
    let single = tests.join(format!("{target}.rs"));
    let main = tests.join(target).join("main.rs");
    let (root_file, root_dir) = if single.is_file() {
        (single, tests.clone())
    } else if main.is_file() {
        (main, tests.join(target))
    } else {
        return false;
    };
    let Ok(text) = std::fs::read_to_string(&root_file) else {
        return false;
    };
    let scan = scan_rust(&text);
    let Some(item) = scan.mods.iter().find(|item| &item.name == first) else {
        return false;
    };
    let folder = root_file.parent().unwrap_or(&tests).to_path_buf();
    let (file, child_dir, custom) = if let Some(value) = &item.path {
        let path = crate::module_paths::normalize(&folder.join(value));
        let is_mod = path.file_name().and_then(|name| name.to_str()) == Some("mod.rs");
        let next_dir = is_mod.then(|| path.parent().map_or_else(PathBuf::new, Path::to_path_buf));
        (path, next_dir, !is_mod)
    } else {
        let flat = root_dir.join(format!("{first}.rs"));
        let nested = root_dir.join(first).join("mod.rs");
        let path = match (flat.is_file(), nested.is_file()) {
            (true, false) => flat,
            (false, true) => nested,
            _ => return false,
        };
        let next_dir = Some(root_dir.join(first));
        (path, next_dir, false)
    };
    subtree_has_tests(&file, child_dir.as_deref(), custom, &mut BTreeSet::new())
}

/// Whether a module file or any module or include under it holds a test that libtest
/// names.
fn subtree_has_tests(
    file: &Path,
    child_dir: Option<&Path>,
    custom: bool,
    visited: &mut BTreeSet<PathBuf>,
) -> bool {
    let path = crate::module_paths::normalize(file);
    if !visited.insert(path.clone()) {
        return false;
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return false;
    };
    if !crate::test_proof::test_names(&bytes).is_empty() {
        return true;
    }
    let Ok(text) = String::from_utf8(bytes) else {
        return false;
    };
    let scan = scan_rust(&text);
    let folder = path.parent().map_or_else(PathBuf::new, Path::to_path_buf);
    for item in &scan.mods {
        let (next, next_dir, next_custom) = if let Some(value) = &item.path {
            let file = crate::module_paths::normalize(&folder.join(value));
            let is_mod = file.file_name().and_then(|name| name.to_str()) == Some("mod.rs");
            let dir = is_mod.then(|| file.parent().map_or_else(PathBuf::new, Path::to_path_buf));
            (file, dir, !is_mod)
        } else {
            if custom {
                continue;
            }
            let Some(dir) = child_dir else {
                continue;
            };
            let flat = dir.join(format!("{}.rs", item.name));
            let nested = dir.join(&item.name).join("mod.rs");
            let file = match (flat.is_file(), nested.is_file()) {
                (true, false) => flat,
                (false, true) => nested,
                _ => continue,
            };
            (file, Some(dir.join(&item.name)), false)
        };
        if subtree_has_tests(&next, next_dir.as_deref(), next_custom, visited) {
            return true;
        }
    }
    for value in &scan.includes {
        let next = crate::module_paths::normalize(&folder.join(value));
        if subtree_has_tests(&next, None, true, visited) {
            return true;
        }
    }
    false
}

/// `command` with its package selection replaced by one `-p <package>` per owner, at the
/// place of its first package option, or `None`.
///
/// A package that owns no changed test file may lack the target, and Cargo then exits with
/// an error. It may also have a target of the same name, whose tests the filters would run.
/// The words of `command` must be plain: no quote, backslash or `$`. The words before the
/// program, such as `NAME=value`, stay as they are.
fn with_packages(command: &str, owners: &[String]) -> Option<String> {
    if command.contains(['\'', '"', '\\', '$']) {
        return None;
    }
    let words = crate::command::words(command);
    let tokens: Vec<&str> = command.split_whitespace().collect();
    let prefix = tokens.len().checked_sub(words.len())?;
    if tokens[prefix..] != words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        return None;
    }
    let start = match words.get(1).map(String::as_str) {
        Some(toolchain) if toolchain.starts_with('+') => 3,
        _ => 2,
    };
    let mut out: Vec<String> = tokens[..prefix + start]
        .iter()
        .map(|t| (*t).to_string())
        .collect();
    let mut inserted = false;
    let mut insert = |out: &mut Vec<String>| {
        if !inserted {
            inserted = true;
            for owner in owners {
                out.push("-p".into());
                out.push(owner.clone());
            }
        }
    };
    let mut args = words[start..].iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-p" | "--package" => {
                args.next()?;
                insert(&mut out);
            }
            "--workspace" | "--all" => insert(&mut out),
            "--features" | "-F" | "-j" | "--jobs" | "--profile" | "--target-dir" => {
                out.push(arg.clone());
                out.push(args.next()?.clone());
            }
            other
                if other.starts_with("--package=")
                    || (other.starts_with("-p") && other.len() > 2) =>
            {
                insert(&mut out)
            }
            _ => out.push(arg.clone()),
        }
    }
    inserted.then(|| out.join(" "))
}

/// The crate folder, the test target and the module name of a test module file
/// `<crate>/tests/<name>/<module>.rs`, or `None`.
///
/// Every condition must hold, so that the filter `<module>::` selects the tests of that
/// file and nothing that other tests share:
/// - `<crate>/tests/<name>/main.rs` exists and declares the module with a plain
///   `mod <module>;` line at its start, with no attribute such as `#[path]` or `#[cfg]`
///   on it or on the line above;
/// - no other file of the target names the module as `<module>::`, `crate::<module>` or
///   `super::<module>`, or in a group such as `crate::{<module>}`, in its code. Comments
///   and the text of literals do not count. Such a module is a shared support module.
pub(crate) fn module_of<'a>(top: &Path, file: &'a str) -> Option<(&'a str, String, String)> {
    test_module(top, file, false)
}

/// The crate folder, the test target and the module name of a test module file that other
/// modules of its target name in their code (contract §6, "A test outside the change
/// fails"), or `None`. It meets every condition of [`module_of`] except that other files
/// of the target may name the module. At `build`, its tests have the kind of the file and
/// every other failed test of the target keeps the kind of the target.
pub(crate) fn used_module_of<'a>(top: &Path, file: &'a str) -> Option<(&'a str, String, String)> {
    test_module(top, file, true)
}

fn test_module<'a>(
    top: &Path,
    file: &'a str,
    allow_used: bool,
) -> Option<(&'a str, String, String)> {
    test_module_inner(top, file, allow_used, false)
}

/// The crate folder, the test target and the module name of a test module file that another
/// file of its target names in their code, when the harness otherwise meets every condition
/// of [`module_of`]. A whole target covers every test that can use the module.
fn shared_module_of<'a>(top: &Path, file: &'a str) -> Option<(&'a str, String, String)> {
    test_module_inner(top, file, false, true)
}

fn test_module_inner<'a>(
    top: &Path,
    file: &'a str,
    allow_used: bool,
    require_used: bool,
) -> Option<(&'a str, String, String)> {
    let (dir, rest) = match file.split_once("/tests/") {
        Some((dir, rest)) if !dir.contains("/tests/") => (dir, rest),
        _ => ("", file.strip_prefix("tests/")?),
    };
    let (target, module_file) = rest.split_once('/')?;
    let module = module_file.strip_suffix(".rs")?;
    let identifier = |name: &str, extra: u8| {
        name.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == extra)
    };
    if !identifier(target, b'-') || !identifier(module, b'_') || matches!(module, "main" | "mod") {
        return None;
    }
    let folder = top.join(dir).join("tests").join(target);
    // Comments and the text of literals name no module.
    let main =
        crate::test_imports::code_only(&std::fs::read_to_string(folder.join("main.rs")).ok()?);
    let declaration = format!("mod {module};");
    let mut declared = false;
    let mut above = "";
    for line in main.lines() {
        if line.trim_end() == declaration && !above.trim_start().starts_with("#[") {
            declared = true;
        }
        if !line.trim().is_empty() {
            above = line;
        }
    }
    if !declared || names_module_in_group(&main, module) {
        return None;
    }
    let main_names = file_names_module(&main, module, true);
    if (require_used || !allow_used) && main_names {
        return None;
    }
    // Read every other Rust file of the target, at most `FILES` of them. A file that names
    // the module as a local path makes it a shared support module, which no module filter
    // of a narrowed selection can cover. The `allow_used` reader accepts it, and still
    // refuses a file that reaches the module by a path (`steps::test_module`). The
    // `require_used` reader accepts a file only when another file names the module.
    const FILES: usize = 512;
    let (own, main_file) = (folder.join(module_file), folder.join("main.rs"));
    let mut folders = vec![folder];
    let mut read = 0;
    let mut used_by_other = false;
    while let Some(next) = folders.pop() {
        for entry in std::fs::read_dir(&next).ok()? {
            let entry = entry.ok()?;
            let path = entry.path();
            let kind = entry.file_type().ok()?;
            if kind.is_dir() {
                folders.push(path);
            } else if path != own
                && path != main_file
                && path.extension().is_some_and(|ext| ext == "rs")
            {
                read += 1;
                let text = crate::test_imports::code_only(&std::fs::read_to_string(&path).ok()?);
                let names = read <= FILES && file_names_module(&text, module, false);
                if read > FILES {
                    return None;
                }
                if names {
                    if allow_used {
                        continue;
                    }
                    if require_used {
                        used_by_other = true;
                    } else {
                        return None;
                    }
                }
            }
        }
    }
    if require_used && !used_by_other {
        return None;
    }
    Some((dir, target.to_string(), module.to_string()))
}

/// The test module files that a Cargo test harness `<crate>/tests/<name>/main.rs` added since
/// it held `before`, or `None` (contract §11.1, "One selection per tree").
///
/// Every condition must hold, so that the filters of the added modules select every test that
/// the change of the harness can change:
/// - the file now is `before` with only added lines, and each added line is blank or a plain
///   `mod <module>;` at the start of a line, outside any block, comment or literal, with no
///   attribute on the line above;
/// - each added module has the file `<crate>/tests/<name>/<module>.rs`, and that file is a test
///   module of the target (see [`module_of`]);
/// - at least one line was added.
pub(crate) fn harness_added_modules(top: &Path, file: &str, before: &str) -> Option<Vec<String>> {
    let folder = file.strip_suffix("main.rs")?;
    if !folder.ends_with('/') || target_of(file).is_none() {
        return None;
    }
    let now = std::fs::read_to_string(top.join(file)).ok()?;
    let code = crate::test_imports::code_only(&now);
    let before: Vec<&str> = before.lines().collect();
    let mut kept = 0;
    let mut depth = 0i64;
    let mut above = "";
    let mut added: Vec<String> = Vec::new();
    for (line, code) in now.lines().zip(code.lines()) {
        if before.get(kept) == Some(&line) {
            kept += 1;
        } else if line.trim().is_empty() {
            // A blank line changes no code.
        } else {
            let module = line.strip_prefix("mod ")?.strip_suffix(';')?;
            if code != line || depth != 0 || above.contains("#[") {
                return None;
            }
            let module_file = format!("{folder}{module}.rs");
            if !top.join(&module_file).is_file()
                || module_of(top, &module_file)?.2 != module
                || added.contains(&module_file)
            {
                return None;
            }
            added.push(module_file);
        }
        for b in code.bytes() {
            match b {
                b'{' | b'(' | b'[' => depth += 1,
                b'}' | b')' | b']' => depth -= 1,
                _ => {}
            }
        }
        if !code.trim().is_empty() {
            above = code;
        }
    }
    (kept == before.len() && !added.is_empty()).then_some(added)
}

/// Whether the code `text` of a file names `module` as a local module.
///
/// A path segment in a `use` group whose path starts with another crate does not count, on
/// one line or more. A bare `<module>::` path counts only in the harness that declares the
/// module, or in a file that imports the module by a local path or a local glob such as
/// `crate::*` or `super::*`. When ADLC cannot read the `use` statements, it keeps the
/// conservative answer: the module is used.
fn file_names_module(text: &str, module: &str, harness_declares: bool) -> bool {
    let Some(masked) = mask_foreign_uses(text, module) else {
        return text.lines().any(|line| names_module(line, module))
            || names_module_in_group(text, module);
    };
    if names_module_in_group(&masked, module)
        || local_path_names_module(&masked, module)
        || local_use_root_names_module(&masked, module)
    {
        return true;
    }
    (harness_declares || local_glob_names_module(&masked)) && bare_names_module(&masked, module)
}

/// Whether a `use` statement starts with `module`, such as `use module::item;`. ADLC
/// cannot tell whether that is a local module, so it names it.
fn local_use_root_names_module(text: &str, module: &str) -> bool {
    let bytes = text.as_bytes();
    text.match_indices("use").any(|(start, _)| {
        let end = start + "use".len();
        if (start > 0 && word_byte(bytes[start - 1]))
            || bytes.get(end).copied().is_some_and(word_byte)
        {
            return false;
        }
        let rest = text[end..].trim_start();
        let rest = rest.strip_prefix("::").unwrap_or(rest).trim_start();
        rest.strip_prefix(module)
            .is_some_and(|after| after.trim_start().starts_with("::"))
    })
}

fn word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// `code` with every `use` statement whose path starts with another crate replaced by spaces.
/// `None` when a `use` statement cannot be read.
fn mask_foreign_uses(code: &str, module: &str) -> Option<String> {
    let bytes = code.as_bytes();
    let mut out = bytes.to_vec();
    let mut at = 0usize;
    while let Some(found) = code[at..].find("use") {
        let start = at + found;
        let end = start + "use".len();
        at = end;
        let before_ok = start == 0 || !word_byte(bytes[start - 1]);
        let after_ok = bytes.get(end).is_none_or(|byte| !word_byte(*byte));
        if !before_ok || !after_ok {
            continue;
        }
        let mut index = end;
        let mut depth = 0i32;
        let mut statement_end = None;
        while index < bytes.len() {
            match bytes[index] {
                b'{' | b'(' | b'[' => depth += 1,
                b'}' | b')' | b']' => {
                    depth -= 1;
                    if depth < 0 {
                        return None;
                    }
                }
                b';' if depth == 0 => {
                    statement_end = Some(index + 1);
                    break;
                }
                _ => {}
            }
            index += 1;
        }
        let statement_end = statement_end?;
        let mut root_at = end;
        while root_at < statement_end && bytes[root_at].is_ascii_whitespace() {
            root_at += 1;
        }
        let mut external = false;
        if bytes.get(root_at..root_at + 2) == Some(b"::") {
            external = true;
            root_at += 2;
            while root_at < statement_end && bytes[root_at].is_ascii_whitespace() {
                root_at += 1;
            }
        }
        let root_start = root_at;
        while root_at < statement_end && word_byte(bytes[root_at]) {
            root_at += 1;
        }
        if root_at > root_start && !external {
            let root = std::str::from_utf8(&bytes[root_start..root_at]).ok()?;
            if !matches!(root, "crate" | "super" | "self") && root != module {
                external = true;
            }
        }
        if external {
            for byte in &mut out[start..statement_end] {
                if *byte != b'\n' && *byte != b'\r' {
                    *byte = b' ';
                }
            }
        }
        at = statement_end;
    }
    String::from_utf8(out).ok()
}

fn local_path_names_module(text: &str, module: &str) -> bool {
    let local = |path: &str| {
        ["crate", "super", "self"].iter().any(|keyword| {
            path.strip_suffix(keyword)
                .is_some_and(|rest| !rest.bytes().last().is_some_and(word_byte))
        })
    };
    text.match_indices(module).any(|(at, _)| {
        let end = at + module.len();
        if text.as_bytes().get(end).copied().is_some_and(word_byte) {
            return false;
        }
        text[..at].strip_suffix("::").is_some_and(local)
    })
}

fn local_glob_names_module(text: &str) -> bool {
    let bytes = text.as_bytes();
    ["crate", "super", "self"].iter().any(|keyword| {
        text.match_indices(keyword).any(|(at, _)| {
            let end = at + keyword.len();
            if (at > 0 && word_byte(bytes[at - 1]))
                || bytes.get(end).copied().is_some_and(word_byte)
            {
                return false;
            }
            let Some(rest) = text[end..].trim_start().strip_prefix("::") else {
                return false;
            };
            let rest = rest.trim_start();
            rest.starts_with('*')
                || rest.strip_prefix('{').is_some_and(|group| {
                    let group = group.split('}').next().unwrap_or(group);
                    group
                        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '*'))
                        .any(|part| part == "*")
                })
        })
    })
}

fn bare_names_module(text: &str, module: &str) -> bool {
    let bytes = text.as_bytes();
    text.match_indices(module).any(|(at, _)| {
        let end = at + module.len();
        if bytes.get(end).copied().is_some_and(word_byte) {
            return false;
        }
        let before = &text[..at];
        match before.strip_suffix("::") {
            Some(path) => ["crate", "super", "self"].iter().any(|keyword| {
                path.strip_suffix(keyword)
                    .is_some_and(|rest| !rest.bytes().last().is_some_and(word_byte))
            }),
            None => (at == 0 || !word_byte(bytes[at - 1])) && text[end..].starts_with("::"),
        }
    })
}

/// Whether `line` names `module` as a local path: `<module>::` at the start of a path, or
/// `crate::<module>`, `super::<module>` or `self::<module>`.
///
/// A path segment after another crate or module, such as `other_crate::<module>::item`,
/// names a different module and does not count.
fn names_module(line: &str, module: &str) -> bool {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let bytes = line.as_bytes();
    let local = |path: &str| {
        ["crate", "super", "self"].iter().any(|keyword| {
            path.strip_suffix(keyword)
                .is_some_and(|rest| !rest.bytes().last().is_some_and(word))
        })
    };
    line.match_indices(module).any(|(at, _)| {
        let end = at + module.len();
        if bytes.get(end).copied().is_some_and(word) {
            return false;
        }
        let before = &line[..at];
        match before.strip_suffix("::") {
            Some(path) => local(path),
            None => (at == 0 || !word(bytes[at - 1])) && line[end..].starts_with("::"),
        }
    })
}

/// Whether `text` names `module` in a group after a local path, such as
/// `use crate::{module, other};` or `super::{\n    module::helper,\n}`, on one line or
/// more. Any whole word `module` in the group counts.
fn names_module_in_group(text: &str, module: &str) -> bool {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    ["crate", "super", "self"].iter().any(|keyword| {
        text.match_indices(keyword).any(|(at, _)| {
            if at > 0 && word(text.as_bytes()[at - 1]) {
                return false;
            }
            let Some(rest) = text[at + keyword.len()..]
                .trim_start()
                .strip_prefix("::")
                .and_then(|rest| rest.trim_start().strip_prefix('{'))
            else {
                return false;
            };
            let mut depth = 1usize;
            let end = rest
                .char_indices()
                .find(|(_, c)| {
                    match c {
                        '{' => depth += 1,
                        '}' => depth -= 1,
                        _ => {}
                    }
                    depth == 0
                })
                .map_or(rest.len(), |(index, _)| index);
            rest[..end]
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .any(|part| part == module)
        })
    })
}

/// The failed integration test targets of a `cargo test --no-fail-fast` run, or
/// `None` when the pack cannot select them (contract §11.1).
///
/// Every condition must hold:
/// - the command is `cargo test` with `--no-fail-fast` and only package, feature,
///   profile, job and network options, so every target ran and none is filtered;
/// - the output ends with Cargo's `error: <n> target(s) failed:` list, and nothing
///   but blank lines follows it;
/// - the list has exactly `<n>` entries, and each one is `--test <name>`, with an
///   optional `-p <package>` before it. A failed library, binary or doc test target
///   gives `None`.
pub fn cargo_failed_targets(command: &str, output: &str) -> Option<Vec<String>> {
    let words = crate::command::words(command);
    let (program, args) = words.split_first()?;
    let name = Path::new(program).file_name()?.to_str()?;
    if !matches!(name, "cargo" | "cargo.exe") {
        return None;
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let args = match args.as_slice() {
        [toolchain, "test", rest @ ..] if toolchain.starts_with('+') => rest,
        ["test", rest @ ..] => rest,
        _ => return None,
    };
    if !args.contains(&"--no-fail-fast") {
        return None;
    }
    packages(args)?;
    let lines: Vec<String> = output
        .lines()
        .map(crate::mutation::test_report::strip_csi)
        .collect();
    let end = lines.iter().rposition(|line| !line.trim().is_empty())?;
    let mut targets = Vec::new();
    let mut index = end;
    loop {
        let line = &lines[index];
        if let Some(entry) = line
            .strip_prefix("    `")
            .and_then(|rest| rest.strip_suffix('`'))
        {
            targets.push(failed_target(entry)?);
            index = index.checked_sub(1)?;
            continue;
        }
        let count = line
            .strip_prefix("error: ")?
            .strip_suffix(" targets failed:")
            .or_else(|| {
                line.strip_prefix("error: ")?
                    .strip_suffix(" target failed:")
            })?
            .parse::<usize>()
            .ok()?;
        if count == 0 || count != targets.len() {
            return None;
        }
        break;
    }
    targets.sort();
    targets.dedup();
    Some(targets)
}

/// What the lines of a `cargo test` output name as failed, wherever they stand
/// (contract §11.1, "Rerun of failed test files").
#[derive(Debug, Default, PartialEq, Eq)]
pub struct NamedFailures {
    /// The lines that start a failed-target list: they hold `target failed:` or
    /// `targets failed:`.
    pub lists: usize,
    /// Each integration test target that a line names as failed.
    pub targets: Vec<String>,
}

/// Every failed-target list and every failed integration test target that `output` names.
///
/// A rerun must not trust only the end of the output: a test can print text shaped like
/// Cargo's list. So this reads each line on its own and asks for little:
/// - a line that holds `target failed:` or `targets failed:` starts a list;
/// - a line that ends with `` `<target>` `` names that target, when `<target>` is
///   `--test <name>` with an optional `-p <package>` before it. Cargo's list entries and
///   its `to rerun pass` lines end this way. Text before the quoted target does not matter,
///   so bytes that another process wrote in front of a Cargo line hide nothing.
pub fn cargo_named_failures(output: &str) -> NamedFailures {
    let mut named = NamedFailures::default();
    for line in output.lines().map(crate::mutation::test_report::strip_csi) {
        let line = line.trim_end();
        if line.contains("target failed:") || line.contains("targets failed:") {
            named.lists += 1;
        }
        let Some(before) = line.strip_suffix('`') else {
            continue;
        };
        let Some((_, entry)) = before.rsplit_once('`') else {
            continue;
        };
        if let Some(target) = failed_target(entry)
            && !named.targets.contains(&target)
        {
            named.targets.push(target);
        }
    }
    named
}

/// The failed integration test targets that a failed `cargo test` run names, so ADLC can
/// tell the owner which tests failed (contract §6, "A test outside the change fails"). This
/// only names targets; it never selects a rerun. It reads the complete `--no-fail-fast` list
/// of [`cargo_failed_targets`], or the one target that a fail-fast run names in its last line,
/// `error: test failed, to rerun pass `<target>``. Any other output, or a failed library,
/// binary or doc test target, gives `None`.
///
/// Cargo prints these lines on standard error. ADLC reads the two streams of a command on
/// two threads, so in the mixed `output` a line of standard output can come after Cargo's last
/// line. So this reads the end of `stderr` first, when ADLC holds it, and then the end of
/// `output`.
pub fn cargo_failed_test_targets(
    command: &str,
    stderr: Option<&str>,
    output: &str,
) -> Option<Vec<String>> {
    stderr
        .and_then(|stderr| cargo_failed_test_targets_at_end(command, stderr))
        .or_else(|| cargo_failed_test_targets_at_end(command, output))
}

/// [`cargo_failed_test_targets`] for one text, which must end with Cargo's lines.
fn cargo_failed_test_targets_at_end(command: &str, output: &str) -> Option<Vec<String>> {
    if let Some(targets) = cargo_failed_targets(command, output) {
        return Some(targets);
    }
    let words = crate::command::words(command);
    let (program, args) = words.split_first()?;
    let name = Path::new(program).file_name()?.to_str()?;
    if !matches!(name, "cargo" | "cargo.exe") {
        return None;
    }
    let test = match args {
        [toolchain, test, ..] if toolchain.starts_with('+') => test,
        [test, ..] => test,
        [] => return None,
    };
    if test != "test" {
        return None;
    }
    let last = output
        .lines()
        .map(crate::mutation::test_report::strip_csi)
        .rfind(|line| !line.trim().is_empty())?;
    let entry = last
        .trim_end()
        .strip_prefix("error: test failed, to rerun pass `")?
        .strip_suffix('`')?;
    Some(vec![failed_target(entry)?])
}

/// One failed test of a failed `cargo test` run (§11.1, "Rerun of failed tests by name").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedTest {
    /// The target as Cargo names it in `to rerun pass`, such as `-p shipping --lib`.
    pub target: String,
    /// The libtest name of the test, such as `machine_lock::tests::a_free_lock`.
    pub name: String,
}

impl FailedTest {
    /// The integration test target name, or `None` for a library or binary target.
    pub fn integration_target(&self) -> Option<&str> {
        let words: Vec<&str> = self.target.split(' ').collect();
        match words.as_slice() {
            ["--test", name] | ["-p", _, "--test", name] => Some(name),
            _ => None,
        }
    }
}

/// The failed tests of a failed `cargo test` run, by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedTests {
    /// The failed tests, in output order, each once.
    pub tests: Vec<FailedTest>,
    /// Whether the command stops at its first failed target, so later targets never ran.
    pub fail_fast: bool,
}

/// Whether `name` has the shape of a libtest test name that the pack reads.
pub fn test_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 256
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b':')
        && !name.starts_with(':')
        && !name.ends_with(':')
}

/// One Cargo target entry, such as `-p shipping --lib` or `--test api`, or `None` for a doc
/// test target or any other shape.
fn target_entry(entry: &str) -> Option<String> {
    let valid = |name: &str| {
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    let words: Vec<&str> = entry.split(' ').collect();
    let rest = match words.as_slice() {
        ["-p", package, rest @ ..] if valid(package) => rest,
        rest => rest,
    };
    let ok = match rest {
        ["--lib"] => true,
        ["--bin" | "--test", name] => valid(name),
        _ => false,
    };
    ok.then(|| entry.to_string())
}

/// The failed tests that a failed `cargo test` run names, by target and test name, or `None`
/// when the pack cannot name every one of them (contract §11.1, "Rerun of failed tests by
/// name").
///
/// Every condition must hold:
/// - the command is `cargo test` with only package, feature, profile, job and network
///   options, and no target, filter or `--` arguments;
/// - each failed target prints libtest's `failures:` list of test names, its
///   `test result: FAILED` line and then Cargo's `error: test failed, to rerun pass
///   `<target>`` line;
/// - each target is `--lib`, `--bin <name>` or `--test <name>`, with an optional
///   `-p <package>` before it. A failed doc test target gives `None`;
/// - with `--no-fail-fast`, the output ends with Cargo's `error: <n> target(s) failed:` list,
///   which names exactly the targets read above. Without it, the output ends with the one
///   `to rerun pass` line.
pub fn cargo_failed_tests(command: &str, output: &str) -> Option<FailedTests> {
    if crate::nextest::is_nextest_run(command) {
        return crate::nextest::failed_tests(command, output);
    }
    let words = crate::command::words(command);
    let (program, args) = words.split_first()?;
    let name = Path::new(program).file_name()?.to_str()?;
    if !matches!(name, "cargo" | "cargo.exe") {
        return None;
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let args = match args.as_slice() {
        [toolchain, "test", rest @ ..] if toolchain.starts_with('+') => rest,
        ["test", rest @ ..] => rest,
        _ => return None,
    };
    packages(args)?;
    cargo_failed_tests_from_args(args, output)
}

/// Parses Cargo's `--no-fail-fast` closing summary block (`error: <n> target(s) failed:`
/// followed by `<n>` indented `` `<target>` `` lines) anywhere in `lines[..=end]`. Returns
/// `(listed_targets, last_closing_line_index)` when exactly one valid closing block exists.
fn closing_target_list(lines: &[String], end: usize) -> Option<(Vec<String>, usize)> {
    let mut found: Option<(Vec<String>, usize)> = None;
    let mut index = 0;
    while index <= end {
        let line = lines[index].trim_end();
        if let Some(count) = line
            .strip_prefix("error: ")
            .and_then(|rest| {
                rest.strip_suffix(" targets failed:")
                    .or_else(|| rest.strip_suffix(" target failed:"))
            })
            .and_then(|num| num.parse::<usize>().ok())
        {
            if count == 0 || found.is_some() {
                return None;
            }
            let mut listed = Vec::with_capacity(count);
            let mut cursor = index + 1;
            for _ in 0..count {
                if cursor > end {
                    return None;
                }
                let entry = lines[cursor]
                    .trim_end()
                    .strip_prefix("    `")
                    .and_then(|rest| rest.strip_suffix('`'))?;
                listed.push(target_entry(entry)?);
                cursor += 1;
            }
            // Reject an extra indented target entry immediately after the declared count.
            if cursor <= end
                && lines[cursor]
                    .trim_end()
                    .strip_prefix("    `")
                    .is_some_and(|rest| rest.ends_with('`'))
            {
                return None;
            }
            found = Some((listed, cursor - 1));
            index = cursor;
            continue;
        }
        index += 1;
    }
    found
}

fn cargo_failed_tests_from_args(args: &[&str], output: &str) -> Option<FailedTests> {
    let fail_fast = !args.contains(&"--no-fail-fast");
    let lines: Vec<String> = output
        .lines()
        .map(crate::mutation::test_report::strip_csi)
        .collect();
    let end = lines.iter().rposition(|line| !line.trim().is_empty())?;
    // `stdout` (`failures:` + `test result: FAILED`) and `stderr` (`to rerun pass`) are
    // captured on separate streams, so collect each FIFO sequence and zip them at the end.
    let mut list: Option<Vec<String>> = None;
    let mut finished: Vec<Vec<String>> = Vec::new();
    let mut rerun_targets: Vec<String> = Vec::new();
    let mut last_rerun_line = None;
    let mut last_failed_summary_line = None;
    for (index, line) in lines.iter().enumerate().take(end + 1) {
        let trimmed = line.trim_end();
        if trimmed == "failures:" {
            list = Some(Vec::new());
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("test result: FAILED") {
            let names = list.take().filter(|names| !names.is_empty())?;
            finished.push(names);
            last_failed_summary_line = Some(index);
            continue;
        }
        if let Some(entry) = trimmed
            .strip_prefix("error: test failed, to rerun pass `")
            .and_then(|rest| rest.strip_suffix('`'))
        {
            rerun_targets.push(target_entry(entry)?);
            last_rerun_line = Some(index);
            continue;
        }
        if let Some(names) = list.as_mut() {
            match trimmed.strip_prefix("    ") {
                Some(name) if test_name(name) => names.push(name.to_string()),
                _ => list = None,
            }
        }
    }
    if rerun_targets.is_empty() || finished.len() != rerun_targets.len() {
        return None;
    }
    let mut tests: Vec<FailedTest> = Vec::new();
    let mut targets: Vec<String> = Vec::new();
    for (target, names) in rerun_targets.into_iter().zip(finished) {
        for name in names {
            let test = FailedTest {
                target: target.clone(),
                name,
            };
            if !tests.contains(&test) {
                tests.push(test);
            }
        }
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    if tests.is_empty() {
        return None;
    }
    if fail_fast {
        // Cargo stopped at the one failed target. Normally stderr's `to rerun pass` ends
        // the output; if stderr drained before stdout flushed, the output ends cleanly at
        // that target's `test result: FAILED` line.
        let ends_cleanly = last_rerun_line == Some(end)
            || (last_rerun_line < last_failed_summary_line
                && last_failed_summary_line == Some(end));
        if !ends_cleanly || targets.len() != 1 {
            return None;
        }
    } else {
        // The closing list must name exactly the targets read above. Normally it ends the
        // output; if stderr drained before stdout finished (e.g., Doc-tests summary), the
        // output must end cleanly at a libtest `test result:` summary line.
        let (mut listed, closing_end) = closing_target_list(&lines, end)?;
        let ends_cleanly = closing_end == end || lines[end].trim_end().starts_with("test result: ");
        if !ends_cleanly {
            return None;
        }
        listed.sort();
        listed.dedup();
        let mut read = targets.clone();
        read.sort();
        if listed != read {
            return None;
        }
    }
    Some(FailedTests { tests, fail_fast })
}

/// Names failures in a targeted Cargo command for classification only. Unlike
/// [`cargo_failed_tests`], this does not prove that a rerun is safe.
///
/// It accepts integration target selections and libtest name filters, but not options
/// that can change the shape of libtest output. The full output must agree with the
/// selection and with each failure list and summary.
pub fn cargo_identified_failed_tests(command: &str, output: &str) -> Option<FailedTests> {
    if crate::nextest::is_nextest_run(command) {
        let found = crate::nextest::failed_tests(command, output)?;
        return crate::nextest::is_complete(output, &found).then_some(found);
    }
    let words = crate::command::words(command);
    let (program, args) = words.split_first()?;
    if !matches!(
        Path::new(program).file_name()?.to_str()?,
        "cargo" | "cargo.exe"
    ) {
        return None;
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let args = match args.as_slice() {
        [toolchain, "test", rest @ ..] if toolchain.starts_with('+') => rest,
        ["test", rest @ ..] => rest,
        _ => return None,
    };
    let mut base = Vec::new();
    let mut targets = Vec::new();
    let mut bins = Vec::new();
    let mut lib = false;
    let mut filters = Vec::new();
    let mut after_separator = false;
    let mut exact = false;
    let mut targeted = false;
    let mut iter = args.iter().copied();
    while let Some(arg) = iter.next() {
        if after_separator {
            if arg == "--exact" && !exact {
                exact = true;
            } else if filter_name(arg) {
                filters.push(arg);
            } else {
                return None;
            }
            continue;
        }
        match arg {
            "--" => {
                after_separator = true;
                targeted = true;
            }
            "--lib" => {
                lib = true;
                targeted = true;
            }
            "--test" => {
                let name = iter.next()?;
                target_entry(&format!("--test {name}"))?;
                targets.push(name);
                targeted = true;
            }
            arg if arg.starts_with("--test=") => {
                let name = arg.strip_prefix("--test=")?;
                target_entry(&format!("--test {name}"))?;
                targets.push(name);
                targeted = true;
            }
            "--bin" => {
                let name = iter.next()?;
                target_entry(&format!("--bin {name}"))?;
                bins.push(name);
                targeted = true;
            }
            arg if arg.starts_with("--bin=") => {
                let name = arg.strip_prefix("--bin=")?;
                target_entry(&format!("--bin {name}"))?;
                bins.push(name);
                targeted = true;
            }
            "-p" | "--package" | "--features" | "-F" | "-j" | "--jobs" | "--profile"
            | "--target-dir" => {
                base.push(arg);
                base.push(iter.next()?);
            }
            arg if !arg.starts_with('-') => {
                if !filter_name(arg) || !filters.is_empty() {
                    return None;
                }
                filters.push(arg);
                targeted = true;
            }
            _ => base.push(arg),
        }
    }
    if !targeted {
        return None;
    }
    let selection = packages(&base)?;
    let found = cargo_failed_tests_from_args(args, output)?;
    if !identified_output_agrees(output, &found) {
        return None;
    }
    let has_target_filter = lib || !targets.is_empty() || !bins.is_empty();
    for test in &found.tests {
        let words: Vec<&str> = test.target.split(' ').collect();
        let (package, target) = match words.as_slice() {
            ["-p", package, rest @ ..] => (Some(*package), rest),
            rest => (None, rest),
        };
        if let (Some(package), Selection::Packages(names)) = (package, &selection)
            && !names.contains(&package)
        {
            return None;
        }
        if has_target_filter {
            let matched = match target {
                ["--lib"] => lib,
                ["--test", name] => targets.contains(name),
                ["--bin", name] => bins.contains(name),
                _ => false,
            };
            if !matched {
                return None;
            }
        }
        if !filters.is_empty()
            && !filters.iter().any(|filter| {
                if exact {
                    test.name == *filter
                } else {
                    test.name.contains(filter)
                }
            })
        {
            return None;
        }
    }
    Some(found)
}

/// Names failed integration targets for classification, never for rerun selection.
/// Names are returned only when the full report also identifies every failed test.
pub fn cargo_identified_failed_test_targets(command: &str, output: &str) -> Option<Vec<String>> {
    let found = cargo_identified_failed_tests(command, output)?;
    let mut targets = Vec::new();
    for test in &found.tests {
        let target = test.integration_target()?.to_string();
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    targets.sort();
    Some(targets)
}

fn filter_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 256
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b':')
}

/// Check all lists, summaries and named targets, not only the end of the output.
/// Handles both interleaved and separated `stdout`/`stderr` capture orders.
pub(crate) fn identified_output_agrees(output: &str, found: &FailedTests) -> bool {
    let named = cargo_named_failures(output);
    if named.lists != usize::from(!found.fail_fast) {
        return false;
    }
    let lines: Vec<String> = output
        .lines()
        .map(crate::mutation::test_report::strip_csi)
        .collect();
    let Some(end) = lines.iter().rposition(|line| !line.trim().is_empty()) else {
        return false;
    };
    let mut list: Option<Vec<String>> = None;
    let mut finished: Vec<Vec<String>> = Vec::new();
    let mut targets: Vec<String> = Vec::new();
    let mut closing: Vec<String> = Vec::new();
    let mut closing_remaining: usize = 0;
    let mut closing_end: Option<usize> = None;
    for (index, raw) in lines.iter().enumerate().take(end + 1) {
        let line = raw.trim_end();
        if let Some(count) = line
            .strip_prefix("error: ")
            .and_then(|rest| {
                rest.strip_suffix(" targets failed:")
                    .or_else(|| rest.strip_suffix(" target failed:"))
            })
            .and_then(|num| num.parse::<usize>().ok())
        {
            if closing_end.is_some() || count == 0 {
                return false;
            }
            closing_remaining = count;
        } else if closing_remaining > 0 && !line.is_empty() {
            let Some(entry) = line.strip_prefix("    `").and_then(|s| s.strip_suffix('`')) else {
                return false;
            };
            if closing.contains(&entry.to_string()) {
                return false;
            }
            closing.push(entry.to_string());
            closing_remaining -= 1;
            if closing_remaining == 0 {
                closing_end = Some(index);
            }
        }
        if let Some(entry) = line
            .strip_suffix('`')
            .and_then(|s| s.rsplit_once('`').map(|(_, e)| e))
            && let Some(target) = target_entry(entry)
            && !found.tests.iter().any(|test| test.target == target)
        {
            return false;
        }
        if line == "failures:" {
            list = Some(Vec::new());
        } else if line.is_empty() {
            continue;
        } else if let Some(summary) = line.strip_prefix("test result: FAILED.") {
            let counts: Vec<usize> = summary
                .split(';')
                .filter_map(|field| field.trim().strip_suffix(" failed")?.parse().ok())
                .collect();
            let Some(names) = list.take() else {
                return false;
            };
            if counts.as_slice() != [names.len()] || names.is_empty() {
                return false;
            }
            finished.push(names);
        } else if let Some(entry) = line
            .strip_prefix("error: test failed, to rerun pass `")
            .and_then(|s| s.strip_suffix('`'))
        {
            if targets.contains(&entry.to_string()) {
                return false;
            }
            targets.push(entry.to_string());
        } else if let Some(names) = list.as_mut() {
            match line.strip_prefix("    ") {
                Some(name) if test_name(name) => names.push(name.to_string()),
                _ => list = None,
            }
        }
    }
    if closing_remaining != 0 || finished.len() != targets.len() {
        return false;
    }
    if !found.fail_fast {
        let Some(c_end) = closing_end else {
            return false;
        };
        if c_end != end && !lines[end].trim_end().starts_with("test result: ") {
            return false;
        }
        let mut sorted_closing = closing;
        sorted_closing.sort();
        let mut sorted_targets = targets.clone();
        sorted_targets.sort();
        if sorted_closing != sorted_targets {
            return false;
        }
    }
    let mut read = Vec::new();
    for (target, names) in targets.into_iter().zip(finished) {
        for name in names {
            let test = FailedTest {
                target: target.clone(),
                name,
            };
            if read.contains(&test) {
                return false;
            }
            read.push(test);
        }
    }
    read == found.tests
}

/// The command that reruns only `tests`, alone: the configured command (or, for a filtered or
/// targeted Cargo command, its base Cargo invocation without earlier target or name filters)
/// with each failed target once, in output order, then `-- --exact` and each test name once.
pub fn failed_tests_rerun(command: &str, tests: &[FailedTest]) -> Option<String> {
    if crate::nextest::is_nextest_run(command) {
        return crate::nextest::rerun_command(command, tests);
    }
    (!tests.is_empty()).then(|| cargo_rerun_tests(command, tests))
}

pub fn cargo_rerun_tests(command: &str, tests: &[FailedTest]) -> String {
    if crate::nextest::is_nextest_run(command)
        && let Some(rerun) = crate::nextest::rerun_command(command, tests)
    {
        return rerun;
    }
    let mut targets: Vec<&str> = Vec::new();
    let mut names: Vec<&str> = Vec::new();
    for test in tests {
        if !targets.contains(&test.target.as_str()) {
            targets.push(&test.target);
        }
        if !names.contains(&test.name.as_str()) {
            names.push(&test.name);
        }
    }
    let mut rerun = cargo_rerun_base(command, &targets);
    for target in targets {
        rerun.push(' ');
        rerun.push_str(target);
    }
    rerun.push_str(" -- --exact");
    for name in names {
        rerun.push(' ');
        rerun.push_str(name);
    }
    rerun
}

/// The command that reruns only the named failed tests `names` of `command`: the Cargo test
/// command with its earlier name filters and `--` tail left out, with its environment
/// assignments and target, package and feature options kept, then `-- --exact` and each name
/// once (contract §6, "`build` and `static-checks`: the named failed tests first on a retry"). `None` when
/// `command` is not a Cargo test command, has an option that ADLC does not know, has
/// execution options in its `--` tail, or a name is not a libtest test name.
pub fn cargo_rerun_named(command: &str, names: &[String]) -> Option<String> {
    if names.is_empty() || !names.iter().all(|name| test_name(name)) {
        return None;
    }
    let mut unique: Vec<&str> = Vec::new();
    for name in names {
        if !unique.contains(&name.as_str()) {
            unique.push(name);
        }
    }
    let words = adlc_ticket::program::words(command).ok()?;
    let mut at = 0;
    let mut kept: Vec<String> = Vec::new();
    while words.get(at).is_some_and(|word| word.assignment_ok) {
        let (name, value) = words[at].text.split_once('=')?;
        kept.push(format!("{name}={}", shell_word(value)));
        at += 1;
    }
    let program = words.get(at)?;
    let file = Path::new(&program.text).file_name()?.to_str()?;
    if !matches!(file, "cargo" | "cargo.exe") {
        return None;
    }
    kept.push(shell_word(&program.text));
    at += 1;
    if words
        .get(at)
        .is_some_and(|word| !word.assignment_ok && word.text.starts_with('+'))
    {
        kept.push(shell_word(&words[at].text));
        at += 1;
    }
    let test = words.get(at)?;
    if test.assignment_ok || test.text != "test" {
        return None;
    }
    kept.push("test".into());
    at += 1;
    // Options that the pack can also classify from the failed command's output
    // (`cargo_identified_failed_tests`). Any other option gives no rerun.
    const VALUED: &[&str] = &[
        "-p",
        "--package",
        "--features",
        "-F",
        "-j",
        "--jobs",
        "--profile",
        "--target-dir",
        "--test",
        "--bin",
    ];
    const FLAGS: &[&str] = &[
        "--workspace",
        "--all",
        "--offline",
        "--locked",
        "--frozen",
        "-q",
        "--quiet",
        "-v",
        "--verbose",
        "--all-features",
        "--no-default-features",
        "--release",
        "--no-fail-fast",
        "--lib",
    ];
    while let Some(word) = words.get(at) {
        at += 1;
        if word.assignment_ok {
            return None;
        }
        let arg = word.text.as_str();
        if arg == "--" {
            // Execution options in the tail can change what runs, so the full build handles them.
            for tail in &words[at..] {
                if tail.assignment_ok {
                    return None;
                }
                let option = tail.text.as_str();
                if matches!(
                    option,
                    "--ignored" | "--include-ignored" | "--skip" | "--list" | "--test-threads"
                ) || option.starts_with("--test-threads=")
                {
                    return None;
                }
            }
            break;
        }
        if !arg.starts_with('-') {
            // An earlier test name filter is replaced by `-- --exact <names>`.
            continue;
        }
        if arg == "--exact" {
            return None;
        }
        if let Some((flag, value)) = arg.split_once('=') {
            if !matches!(flag, "--package" | "--test" | "--bin") || value.is_empty() {
                return None;
            }
            if value.contains('\'') {
                return None;
            }
            kept.push(format!("{flag}={}", shell_word(value)));
            continue;
        }
        if VALUED.contains(&arg) {
            let value = words.get(at)?;
            if value.assignment_ok || value.text.contains('\'') {
                return None;
            }
            kept.push(shell_word(arg));
            kept.push(shell_word(&value.text));
            at += 1;
            continue;
        }
        let attached = arg.starts_with("-p") && arg.len() > 2;
        if FLAGS.contains(&arg) || (attached && !arg.contains('\'')) {
            kept.push(shell_word(arg));
            continue;
        }
        return None;
    }
    kept.push("--".into());
    kept.push("--exact".into());
    kept.extend(unique.into_iter().map(str::to_owned));
    let rerun = kept.join(" ");
    adlc_ticket::program::words(&rerun).ok()?;
    Some(rerun)
}

/// One shell word for a command that ADLC builds. Plain words stay as written; other
/// words are single-quoted.
pub(crate) fn shell_word(text: &str) -> String {
    let plain = !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-./:@%+=,".contains(&b));
    if plain {
        text.to_owned()
    } else {
        adlc_paths::quote::shell_quote(text)
    }
}

/// The whole Cargo test command `command`, run with at most `threads` test threads (contract
/// §6, "`build`: a failed test command"). ADLC runs it once more after the failed tests
/// of a command that stops at its first failed target passed alone. A test that fails only
/// under load then gets fewer tests beside it. The command keeps its text when its `--` tail
/// already sets the thread count or holds a second `--`.
pub fn cargo_fewer_threads(command: &str, threads: usize) -> String {
    let command = command.trim_end();
    let words = crate::command::words(command);
    if crate::nextest::is_nextest_run(command) {
        if words.iter().any(|word| {
            word == "-j"
                || word == "--jobs"
                || word == "--test-threads"
                || word.starts_with("--test-threads=")
                || (word.starts_with("-j") && word.len() > 2)
        }) {
            return command.to_string();
        }
        let limit = format!("--test-threads={threads}");
        return match word_offset(command, "--") {
            Some(at) => format!("{} {limit} {}", command[..at].trim_end(), &command[at..]),
            None => format!("{command} {limit}"),
        };
    }
    let Some(at) = words.iter().position(|word| word == "--") else {
        return format!("{command} -- --test-threads={threads}");
    };
    let tail = &words[at + 1..];
    if tail
        .iter()
        .any(|word| word == "--" || word == "--test-threads" || word.starts_with("--test-threads="))
    {
        return command.to_string();
    }
    format!("{command} --test-threads={threads}")
}

/// The byte offset of the unquoted whitespace-delimited word `word` in `command`.
fn word_offset(command: &str, word: &str) -> Option<usize> {
    let mut start = 0;
    let mut quote = None;
    for (index, ch) in command.char_indices() {
        match quote {
            Some(open) if ch == open => quote = None,
            Some(_) => {}
            None if ch == '\'' || ch == '"' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if &command[start..index] == word {
                    return Some(start);
                }
                start = index + ch.len_utf8();
            }
            None => {}
        }
    }
    (&command[start..] == word).then_some(start)
}

/// Half of the threads that this machine can run, and at least one: the test threads of
/// [`cargo_fewer_threads`]. Libtest runs as many test threads as the machine can run.
pub fn fewer_test_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |threads| (threads.get() / 2).max(1))
}

/// The base command prefix for [`cargo_rerun_tests`]. A plain `cargo test` command keeps its
/// exact text; a filtered or targeted command drops its earlier target selections, name
/// filters and `--` tail (and redundant `-p` / `--workspace` flags when every failed target
/// already carries `-p`).
fn cargo_rerun_base(command: &str, targets: &[&str]) -> String {
    let words = crate::command::words(command);
    let Some((program, rest)) = words.split_first() else {
        return command.trim_end().to_string();
    };
    let rest_str: Vec<&str> = rest.iter().map(String::as_str).collect();
    let (toolchain, args) = match rest_str.as_slice() {
        [tc, "test", args @ ..] if tc.starts_with('+') => (Some(*tc), args),
        ["test", args @ ..] => (None, args),
        _ => return command.trim_end().to_string(),
    };
    // Plain commands (accepted by `packages`) keep their exact original wording.
    if packages(args).is_some() {
        return command.trim_end().to_string();
    }
    let targets_name_package =
        !targets.is_empty() && targets.iter().all(|target| target.starts_with("-p "));
    let mut kept = vec![program.as_str()];
    if let Some(tc) = toolchain {
        kept.push(tc);
    }
    kept.push("test");
    let mut iter = args.iter().copied();
    while let Some(arg) = iter.next() {
        match arg {
            "--" => break,
            "--lib" => {}
            "--test" | "--bin" => {
                let _ = iter.next();
            }
            arg if arg.starts_with("--test=") || arg.starts_with("--bin=") => {}
            "-p" | "--package" => {
                let value = iter.next();
                if !targets_name_package {
                    kept.push(arg);
                    if let Some(value) = value {
                        kept.push(value);
                    }
                }
            }
            arg if arg.starts_with("--package=") && !targets_name_package => {
                kept.push(arg);
            }
            arg if arg.starts_with("--package=") => {}
            "--workspace" | "--all" if !targets_name_package => {
                kept.push(arg);
            }
            "--workspace" | "--all" => {}
            "--features" | "-F" | "-j" | "--jobs" | "--profile" | "--target-dir" => {
                kept.push(arg);
                if let Some(value) = iter.next() {
                    kept.push(value);
                }
            }
            arg if arg.starts_with('-') => kept.push(arg),
            // Positional test name filter is replaced by `-- --exact <names>`.
            _ => {}
        }
    }
    kept.join(" ")
}

/// Whether `line` is a libtest line for one passing test, such as `test api::get ... ok`.
fn passing_test_line(line: &str) -> bool {
    let line = crate::mutation::test_report::strip_csi(line);
    let line = line.trim_end();
    line.starts_with("test ") && line.ends_with(" ... ok")
}

/// Test output for a refusal: `output` without its passing `test … ok` lines, cut to its
/// last `limit` bytes at a line start (contract §6,
/// "`build`: the failure text"). A line between `failures:` and the next `test result:`
/// line always stays. Every other line stays in order too, so the failure blocks, the
/// `failures:` list and the summary line are kept. The last line always stays.
pub fn without_passing_tests(output: &str, limit: usize) -> Trimmed {
    let mut passing = 0;
    let mut kept: Vec<&str> = Vec::new();
    // A test's own output in a failure block stays whole, even a line shaped like a pass.
    let mut in_failures = false;
    for line in output.split_inclusive('\n') {
        let plain = crate::mutation::test_report::strip_csi(line);
        if plain.trim_end() == "failures:" {
            in_failures = true;
        } else if plain.starts_with("test result: ") {
            in_failures = false;
        }
        if !in_failures && passing_test_line(line) {
            passing += 1;
        } else {
            kept.push(line);
        }
    }
    let mut size: usize = kept.iter().map(|line| line.len()).sum();
    let mut start = 0;
    while size > limit && start + 1 < kept.len() {
        size -= kept[start].len();
        start += 1;
    }
    Trimmed {
        text: kept[start..].concat(),
        passing,
        cut: start,
    }
}

/// The result of [`without_passing_tests`].
#[derive(Debug, PartialEq, Eq)]
pub struct Trimmed {
    pub text: String,
    /// The passing `test … ok` lines left out.
    pub passing: usize,
    /// The other lines cut from the start to fit the limit.
    pub cut: usize,
}

/// The command that reruns only the failed integration test targets of a failed
/// `cargo test` run, with those targets, or `None` when the pack cannot name them
/// (contract §6, "`build`: the failure text"). A command with `--` gets none: a
/// `--test` after it would go to the test binaries.
pub fn cargo_failed_rerun(
    command: &str,
    stderr: Option<&str>,
    output: &str,
) -> Option<(Vec<String>, String)> {
    if crate::command::words(command)
        .iter()
        .any(|word| word == "--")
    {
        return None;
    }
    let targets = cargo_failed_test_targets(command, stderr, output)?;
    let rerun = cargo_rerun(command, &targets);
    Some((targets, rerun))
}

/// The target name of one entry of Cargo's failed-target list.
fn failed_target(entry: &str) -> Option<String> {
    let words: Vec<&str> = entry.split(' ').collect();
    let name = match words.as_slice() {
        ["--test", name] | ["-p", _, "--test", name] => *name,
        _ => return None,
    };
    let valid = !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    valid.then(|| name.to_string())
}

/// The package of each failed integration test target that `output` names with `-p`, as
/// `(target, package)` pairs in the order the output names them. Cargo names the package in
/// its `to rerun pass` lines and in its `--no-fail-fast` list when the command runs more than
/// one package, so a reader can tell two targets of the same name apart. A target that a line
/// names without `-p` has no pair. Each pair counts once.
pub fn cargo_target_packages(output: &str) -> Vec<(String, String)> {
    let valid = |name: &str| {
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    let mut pairs: Vec<(String, String)> = Vec::new();
    for line in output.lines().map(crate::mutation::test_report::strip_csi) {
        let Some(before) = line.trim_end().strip_suffix('`') else {
            continue;
        };
        let Some((_, entry)) = before.rsplit_once('`') else {
            continue;
        };
        let words: Vec<&str> = entry.split(' ').collect();
        if let ["-p", package, "--test", name] = words.as_slice()
            && valid(package)
            && valid(name)
            && !pairs
                .iter()
                .any(|(target, owner)| target == name && owner == package)
        {
            pairs.push(((*name).to_string(), (*package).to_string()));
        }
    }
    pairs
}

/// The command that reruns only `targets`: the configured command with one
/// `--test <name>` per target. [`cargo_failed_targets`] proved it has no `--`.
pub fn cargo_rerun(command: &str, targets: &[String]) -> String {
    let mut rerun = command.trim_end().to_string();
    for target in targets {
        rerun.push_str(" --test ");
        rerun.push_str(target);
    }
    rerun
}

/// The Cargo test target that an integration test file builds, such as `api` for
/// `crates/web/tests/api.rs`, or `None` for any other file.
pub fn cargo_target_of(file: &str) -> Option<String> {
    target_of(file).map(|(_, target)| target)
}

enum Selection<'a> {
    Packages(Vec<&'a str>),
    Workspace,
    Current,
}

/// The packages a `cargo test` argument list selects, or `None` for any other
/// argument, such as a target, a test name filter or `--`.
fn packages<'a>(args: &[&'a str]) -> Option<Selection<'a>> {
    let mut names = Vec::new();
    let mut workspace = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match *arg {
            "-p" | "--package" => names.push(*args.next()?),
            "--workspace" | "--all" => workspace = true,
            "--features" | "-F" | "-j" | "--jobs" | "--profile" | "--target-dir" => {
                args.next()?;
            }
            "--offline"
            | "--locked"
            | "--frozen"
            | "-q"
            | "--quiet"
            | "-v"
            | "--verbose"
            | "--all-features"
            | "--no-default-features"
            | "--release"
            | "--no-fail-fast" => {}
            other => {
                let value = other
                    .strip_prefix("--package=")
                    .or_else(|| other.strip_prefix("-p").filter(|rest| !rest.is_empty()))?;
                names.push(value);
            }
        }
    }
    if names
        .iter()
        .any(|name| name.is_empty() || name.contains(['*', '?', '[']))
    {
        return None;
    }
    Some(match (workspace, names.is_empty()) {
        (true, _) => Selection::Workspace,
        (false, false) => Selection::Packages(names),
        (false, true) => Selection::Current,
    })
}

/// Whether `command` is a plain `cargo test` that prints a libtest result line for each test
/// of the package `package` in the crate folder `dir`. It has only package, feature, profile,
/// job and network options, it does not ask for quiet output, and it selects that package.
pub(crate) fn cargo_prints_tests_of(command: &str, dir: &str, package: &str) -> bool {
    !crate::command::words(command)
        .iter()
        .any(|arg| matches!(arg.as_str(), "-q" | "--quiet"))
        && cargo_runs_package(command, dir, package)
}

/// Whether `command` is a plain `cargo test` that runs every test of the package `package` in
/// the crate folder `dir`: it has only package, feature, profile, job, network and output
/// options, and it selects that package.
pub(crate) fn cargo_runs_package(command: &str, dir: &str, package: &str) -> bool {
    let words = crate::command::words(command);
    let Some((program, args)) = words.split_first() else {
        return false;
    };
    let cargo = Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| matches!(name, "cargo" | "cargo.exe"));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let args = match args.as_slice() {
        [toolchain, "test", rest @ ..] if toolchain.starts_with('+') => rest,
        ["test", rest @ ..] => rest,
        _ => return false,
    };
    if !cargo {
        return false;
    }
    match packages(args) {
        Some(Selection::Packages(names)) => names.contains(&package),
        Some(Selection::Workspace) => true,
        Some(Selection::Current) => dir.is_empty(),
        None => false,
    }
}

/// The integration test targets of the crate that owns a Rust file under its `tests/`
/// folder (contract §6, "A test outside the change fails").
pub(crate) struct CrateTestTargets {
    pub package: String,
    pub targets: BTreeSet<String>,
}

impl CrateTestTargets {
    /// Whether a failed Cargo target, such as `-p shipping --test it` or `--test passing`,
    /// can be a test target of this crate that includes a file under its `tests/` folder.
    pub(crate) fn can_include(&self, target: &str) -> bool {
        let words: Vec<&str> = target.split(' ').collect();
        match words.as_slice() {
            ["-p", package, "--test", name] => {
                *package == self.package
                    && (self.targets.is_empty() || self.targets.contains(*name))
            }
            ["--test", name] => self.targets.contains(*name),
            // `cargo_failed_test_targets` names the target without its package.
            [name] => self.targets.contains(*name) || self.targets.is_empty(),
            _ => false,
        }
    }
}

/// The crate folder that holds a Rust file under a `tests/` folder, such as `crates/web`
/// or `""` for the repository root.
pub(crate) fn crate_dir_of(file: &str) -> Option<&str> {
    if let Some((dir, _)) = file.split_once("/tests/")
        && !dir.contains("/tests/")
    {
        return Some(dir);
    }
    file.starts_with("tests/").then_some("")
}

/// The package and integration test targets of the crate folder `dir`, or `None` when the
/// crate's package cannot be read.
pub(crate) fn crate_test_targets(top: &Path, dir: &str) -> Option<CrateTestTargets> {
    let root = if dir.is_empty() {
        top.to_path_buf()
    } else {
        top.join(dir)
    };
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).ok()?;
    let package = manifest_package(&manifest)?;
    let mut targets = BTreeSet::new();
    let tests = root.join("tests");
    if let Ok(entries) = std::fs::read_dir(&tests) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Some(name) = path.file_name().and_then(|n| n.to_str())
                    && let Some(target) = name.strip_suffix(".rs")
                    && valid_target(target)
                {
                    targets.insert(target.to_string());
                }
            } else if path.is_dir()
                && path.join("main.rs").is_file()
                && let Some(name) = path.file_name().and_then(|n| n.to_str())
                && valid_target(name)
            {
                targets.insert(name.to_string());
            }
        }
    }
    // Explicit `[[test]]` tables name targets Cargo does not find by file name alone.
    let mut in_test = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_test = line == "[[test]]";
            continue;
        }
        if in_test
            && let Some(rest) = line.strip_prefix("name")
            && let Some(value) = rest.trim_start().strip_prefix('=')
            && let Some(name) = value.trim().strip_prefix('"')
            && let Some(name) = name.strip_suffix('"')
            && valid_target(name)
        {
            targets.insert(name.to_string());
        }
    }
    Some(CrateTestTargets { package, targets })
}

fn valid_target(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The crate folder and test target of an integration test file.
pub(crate) fn target_of(file: &str) -> Option<(&str, String)> {
    let (dir, rest) = match file.split_once("/tests/") {
        Some((dir, rest)) if !dir.contains("/tests/") => (dir, rest),
        _ => ("", file.strip_prefix("tests/")?),
    };
    let target = match rest.split_once('/') {
        None => rest.strip_suffix(".rs")?,
        Some((name, "main.rs")) => name,
        Some(_) => return None,
    };
    let valid = !target.is_empty()
        && target
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    valid.then(|| (dir, target.to_string()))
}

/// The `[package]` name of a manifest whose test targets Cargo finds by file name.
fn package_name(manifest: &Path) -> Option<String> {
    let text = std::fs::read_to_string(manifest).ok()?;
    if names_test_targets(&text) {
        return None;
    }
    manifest_package(&text)
}

/// Whether the text of a manifest sets its test targets itself, with a `[[test]]` table or
/// an `autotests` key. Cargo then does not find them by file name alone.
pub(crate) fn names_test_targets(text: &str) -> bool {
    text.lines().map(str::trim).any(|line| {
        line.starts_with("[[test]]")
            || (!line.starts_with('[')
                && line
                    .split_once('=')
                    .is_some_and(|(key, _)| key.trim() == "autotests"))
    })
}

/// The `[package]` name in the text of a manifest.
pub(crate) fn manifest_package(text: &str) -> Option<String> {
    let mut section = "";
    let mut name = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            section = line;
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if section == "[package]" && key.trim() == "name" {
            name = Some(value.trim().trim_matches('"').to_string());
        }
    }
    name.filter(|name| !name.is_empty() && !name.contains(['"', '\'', ' ']))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> adlc_conformance::fixture::Scratch {
        let root = adlc_conformance::fixture::Scratch::temp("test-targets");
        for (dir, manifest) in [
            ("", "[workspace]\nmembers = [\"crates/*\"]\n"),
            (
                "crates/core",
                "[package]\nname = \"demo-core\"\nversion = \"0.1.0\"\n",
            ),
            (
                "crates/gate",
                "[package]\nname = \"demo-gate\"\n\n[dependencies]\nname = \"x\"\n",
            ),
            (
                "crates/custom",
                "[package]\nname = \"demo-custom\"\n\n[[test]]\nname = \"other\"\npath = \"tests/a.rs\"\n",
            ),
            (
                "crates/manual",
                "[package]\nname = \"demo-manual\"\nautotests = false\n",
            ),
            (
                "crates/app",
                "[package]\nname = \"demo-app\"\nversion = \"0.1.0\"\n",
            ),
            (
                "crates/dynamic",
                "[package]\nname = \"demo-dynamic\"\nversion = \"0.1.0\"\n",
            ),
        ] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join("Cargo.toml"), manifest).unwrap();
        }
        // A test target whose test files are modules of `tests/it/main.rs`, a library with
        // inline and separate test modules, and shared files included by path.
        for (file, text) in [
            (
                "crates/core/src/lib.rs",
                "pub mod session_title;\nmod area;\nmod plain;\n#[cfg(test)]\n#[path = \"lib_support.rs\"]\nmod lib_support;\n#[cfg(test)]\nmod lib_tests {\n    #[test]\n    fn lib_test() {}\n}\n",
            ),
            (
                "crates/core/src/session_title.rs",
                "pub fn title() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn title_is_short() {}\n}\n",
            ),
            (
                "crates/core/src/area/mod.rs",
                "#[cfg(test)]\nmod tests;\n#[cfg(test)]\n#[path = \"other_tests.rs\"]\nmod other;\n#[cfg(test)]\nmod inline_tests {\n    #[test]\n    fn inline_test() {}\n}\n",
            ),
            (
                "crates/core/src/area/tests.rs",
                "#[test]\nfn area_test() {}\n",
            ),
            (
                "crates/core/src/area/other_tests.rs",
                "#[test]\nfn other_test() {}\n",
            ),
            ("crates/core/src/plain.rs", "pub fn plain() {}\n"),
            (
                "crates/core/src/lib_support.rs",
                "#[test]\nfn support_test() {}\n",
            ),
            (
                "crates/core/tests/it/main.rs",
                "//! Tests.\nmod foo;\nmod bar;\nmod support;\n#[path = \"other.rs\"]\nmod pathed;\n#[path = \"../support/one_harness.rs\"]\nmod one_harness;\n#[cfg(unix)]\nmod gated;\nmod deep;\nmod inline {\n    mod inner;\n}\nmod doctor;\nmod external;\nmod bare;\nmod parent;\nmod own;\nmod full_lifecycle;\n",
            ),
            // `doctor` shares its name with a module of the crate under test.
            ("crates/core/tests/it/doctor.rs", "#[test]\nfn four() {}\n"),
            (
                "crates/core/tests/it/external.rs",
                "use demo_core::doctor::run;\nuse ::doctor::x;\nfn f() { other::bar::g(); mycrate::doctor::h(); }\n",
            ),
            // Shared modules, named as `bare::`, `super::parent` and `self::own`.
            ("crates/core/tests/it/bare.rs", "pub fn helper() {}\n"),
            ("crates/core/tests/it/parent.rs", "pub fn helper() {}\n"),
            ("crates/core/tests/it/own.rs", "pub fn helper() {}\n"),
            (
                "crates/core/tests/it/deep/y.rs",
                "use crate::bare;\nfn f() { bare::helper(); super::super::parent::helper(); }\nuse self::own;\n",
            ),
            (
                "crates/core/tests/it/foo.rs",
                "#[path = \"../support/shared.rs\"]\nmod shared;\n#[path = \"../support/outer.rs\"]\nmod outer;\nuse crate::support::helper;\n#[test]\nfn one() {}\n",
            ),
            (
                "crates/core/tests/it/bar.rs",
                "#[path = \"../support/shared.rs\"]\nmod shared;\n#[test]\nfn two() {}\n",
            ),
            (
                "crates/core/tests/it/full_lifecycle.rs",
                "#[path = \"../support/builder_session.rs\"]\nmod builder_session;\n#[test]\nfn full_test() {}\n",
            ),
            (
                "crates/core/tests/support/shared.rs",
                "#[test]\nfn shared_test() {}\n",
            ),
            (
                "crates/core/tests/support/outer.rs",
                "#[path = \"inner.rs\"]\nmod inner;\n",
            ),
            (
                "crates/core/tests/support/inner.rs",
                "#[test]\nfn inner_test() {}\n",
            ),
            (
                "crates/core/tests/support/builder_session.rs",
                "#[test]\nfn builder_test() {}\n",
            ),
            (
                "crates/core/tests/support/unused.rs",
                "#[test]\nfn unused_test() {}\n",
            ),
            (
                "crates/core/tests/support/one_harness.rs",
                "pub fn helper() {}\n",
            ),
            ("crates/core/tests/it/support.rs", "pub fn helper() {}\n"),
            ("crates/core/tests/it/deep/mod.rs", "mod x;\n"),
            ("crates/core/tests/it/deep/x.rs", "#[test]\nfn three() {}\n"),
            (
                "crates/gate/tests/gate/main.rs",
                "#[path = \"../support/mod.rs\"]\nmod support;\n",
            ),
            (
                "crates/gate/tests/second/main.rs",
                "#[path = \"../support/mod.rs\"]\nmod support;\n",
            ),
            ("crates/gate/tests/it/main.rs", "mod bar;\n"),
            ("crates/gate/tests/it/bar.rs", "#[test]\nfn bar() {}\n"),
            ("crates/gate/tests/support/mod.rs", "pub mod helper;\n"),
            (
                "crates/gate/tests/support/helper.rs",
                "#[test]\nfn helper_test() {}\n",
            ),
            ("crates/app/src/main.rs", "mod thing;\n"),
            (
                "crates/app/src/thing.rs",
                "pub fn thing() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn thing_test() {}\n}\n",
            ),
            (
                "crates/dynamic/tests/it/main.rs",
                "include!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/generated.rs\"));\n",
            ),
            (
                "crates/dynamic/tests/support/file.rs",
                "#[test]\nfn dynamic_test() {}\n",
            ),
            ("crates/custom/tests/it/main.rs", "mod foo;\n"),
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        root
    }

    #[test]
    fn integration_tests_of_selected_packages_get_their_targets() {
        let top = workspace();
        let command = "cargo test --offline -p demo-core -p demo-gate";
        assert_eq!(
            cargo_test_targets(
                &top,
                command,
                &[
                    "crates/core/tests/plan.rs",
                    "crates/gate/tests/gate/main.rs"
                ]
            )
            .as_deref(),
            Some("cargo test --offline -p demo-core -p demo-gate --test plan --test gate")
        );
        assert_eq!(
            cargo_test_targets(
                &top,
                "cargo test --workspace --offline",
                &["crates/core/tests/plan.rs", "crates/core/tests/plan.rs"]
            )
            .as_deref(),
            Some("cargo test -p demo-core --offline --test plan")
        );
        assert_eq!(
            cargo_test_targets(
                &top,
                "cargo +stable test --package=demo-core",
                &["crates/core/tests/a_b-c.rs"]
            )
            .as_deref(),
            Some("cargo +stable test --package=demo-core --test a_b-c")
        );
        // A test module gets its target and a filter for its tests. A package that owns no
        // changed test file leaves the package selection.
        let core = "cargo test --offline -p demo-core";
        let both = "cargo test --offline -p demo-gate -p demo-core";
        for (command, files, narrowed) in [
            (
                core,
                &["crates/core/tests/it/foo.rs"][..],
                "cargo test --offline -p demo-core --test it -- foo::",
            ),
            (
                core,
                &["crates/core/tests/it/foo.rs", "crates/core/tests/it/bar.rs"],
                "cargo test --offline -p demo-core --test it -- foo:: bar::",
            ),
            (
                core,
                &["crates/core/tests/it/doctor.rs"],
                "cargo test --offline -p demo-core --test it -- doctor::",
            ),
            // A shared test module that another file of the target names runs its target.
            (
                core,
                &["crates/core/tests/it/support.rs"],
                "cargo test --offline -p demo-core --test it",
            ),
            (
                core,
                &["crates/core/tests/it/bare.rs"],
                "cargo test --offline -p demo-core --test it",
            ),
            (
                core,
                &[
                    "crates/core/tests/it/parent.rs",
                    "crates/core/tests/it/own.rs",
                ],
                "cargo test --offline -p demo-core --test it",
            ),
            (
                core,
                &[
                    "crates/core/tests/it/foo.rs",
                    "crates/core/tests/it/support.rs",
                ],
                "cargo test --offline -p demo-core --test it",
            ),
            (
                both,
                &[
                    "crates/core/tests/it/bar.rs",
                    "crates/core/tests/it/doctor.rs",
                ],
                "cargo test --offline -p demo-core --test it -- bar:: doctor::",
            ),
            (
                "RUST_LOG=off cargo +stable test --package=demo-gate -F x --package demo-core -j 2",
                &["crates/core/tests/plan.rs"],
                "RUST_LOG=off cargo +stable test -p demo-core -F x -j 2 --test plan",
            ),
            (
                "cargo test --all -p demo-gate --offline",
                &["crates/gate/tests/gate.rs"],
                "cargo test -p demo-gate --offline --test gate",
            ),
            // A library source file gets `--lib` and a filter for its module path.
            (
                core,
                &["crates/core/src/session_title.rs"],
                "cargo test --offline -p demo-core --lib -- session_title::",
            ),
            (
                core,
                &["crates/core/src/area/mod.rs"],
                "cargo test --offline -p demo-core --lib -- area::",
            ),
            (
                core,
                &["crates/core/src/area/tests.rs"],
                "cargo test --offline -p demo-core --lib -- area::tests::",
            ),
            (
                core,
                &["crates/core/src/area/other_tests.rs"],
                "cargo test --offline -p demo-core --lib -- area::",
            ),
            (
                core,
                &["crates/core/src/lib_support.rs"],
                "cargo test --offline -p demo-core --lib -- lib_support::",
            ),
            // A shared test file gets the module of each file that includes it, through
            // `#[path]`, `include!` or a plain `mod` line.
            (
                core,
                &["crates/core/tests/support/shared.rs"],
                "cargo test --offline -p demo-core --test it -- bar:: foo::",
            ),
            (
                core,
                &["crates/core/tests/support/outer.rs"],
                "cargo test --offline -p demo-core --test it -- foo::",
            ),
            (
                core,
                &["crates/core/tests/support/inner.rs"],
                "cargo test --offline -p demo-core --test it -- foo::",
            ),
            (
                core,
                &["crates/core/tests/support/builder_session.rs"],
                "cargo test --offline -p demo-core --test it -- full_lifecycle::",
            ),
            (
                core,
                &["crates/core/tests/support/one_harness.rs"],
                "cargo test --offline -p demo-core --test it",
            ),
            (
                "cargo test --offline -p demo-gate",
                &["crates/gate/tests/support/helper.rs"],
                "cargo test --offline -p demo-gate --test gate --test second",
            ),
            (
                "cargo test --offline -p demo-gate",
                &["crates/gate/tests/support/mod.rs"],
                "cargo test --offline -p demo-gate --test gate --test second",
            ),
            // A file that maps to no target widens to its own package only, not to every
            // package of the command. A file whose package cannot be read keeps the command.
            (
                "cargo test --offline -p demo-gate -p demo-core -p demo-app",
                &["crates/core/tests/support/unused.rs"],
                "cargo test --offline -p demo-core",
            ),
        ] {
            assert_eq!(
                cargo_test_targets(&top, command, files).as_deref(),
                Some(narrowed),
                "{command} {files:?}"
            );
        }
        // Targets that need different filters run in separate commands. One libtest filter
        // applies to every test binary of a command, so a whole target never shares a
        // command with a filtered target. Packages that own no covered file leave the
        // package selection.
        for (command, files, expected) in [
            (
                core,
                &["crates/core/tests/plan.rs", "crates/core/tests/it/foo.rs"][..],
                &[
                    "cargo test --offline -p demo-core --test plan",
                    "cargo test --offline -p demo-core --test it -- foo::",
                ][..],
            ),
            // A whole integration target and a library module filter never share a command.
            (
                core,
                &[
                    "crates/core/tests/support/one_harness.rs",
                    "crates/core/src/session_title.rs",
                ][..],
                &[
                    "cargo test --offline -p demo-core --test it",
                    "cargo test --offline -p demo-core --lib -- session_title::",
                ][..],
            ),
            (
                core,
                &[
                    "crates/core/src/session_title.rs",
                    "crates/core/tests/support/builder_session.rs",
                ][..],
                &[
                    "cargo test --offline -p demo-core --lib -- session_title::",
                    "cargo test --offline -p demo-core --test it -- full_lifecycle::",
                ][..],
            ),
            (
                both,
                &[
                    "crates/core/src/session_title.rs",
                    "crates/core/tests/support/builder_session.rs",
                ][..],
                &[
                    "cargo test --offline -p demo-core --lib -- session_title::",
                    "cargo test --offline -p demo-core --test it -- full_lifecycle::",
                ][..],
            ),
            // The same target name in two packages with different filters needs two
            // commands, so neither binary receives the other package's filter.
            (
                both,
                &["crates/core/tests/it/foo.rs", "crates/gate/tests/it/bar.rs"][..],
                &[
                    "cargo test --offline -p demo-core --test it -- foo::",
                    "cargo test --offline -p demo-gate --test it -- bar::",
                ][..],
            ),
        ] {
            let expected: Vec<String> = expected.iter().map(|line| (*line).to_owned()).collect();
            assert_eq!(
                cargo_test_commands(&top, command, files),
                Some(expected),
                "{command} {files:?}"
            );
        }
        // Nextest puts each binary's filter inside its own clause of one filterset, so a
        // whole target and a library filter remain separate in one command.
        let before = |_: &str| None;
        assert_eq!(
            nextest_test_targets_why(
                &top,
                "cargo nextest run --offline -p demo-core",
                &[
                    "crates/core/tests/support/one_harness.rs",
                    "crates/core/src/session_title.rs",
                ],
                &before,
            )
            .ok()
            .as_deref(),
            Some(
                "cargo nextest run --offline -p demo-core -E 'package(=demo-core) & kind(=test) & binary(=it) | package(=demo-core) & (kind(=lib) | kind(=proc-macro)) & (test(/^session_title::/))'"
            )
        );
    }

    /// Each row: name, extra text in the harness that declares `dashboard`, the text of
    /// `other.rs`, and whether `other.rs` names the local module `dashboard`.
    #[test]
    fn a_bare_module_path_and_a_foreign_use_group_name_a_local_module_only_when_they_can() {
        type Row<'a> = (&'a str, &'a str, &'a str, bool);
        let rows: &[Row] = &[
            (
                "a foreign group over lines and its bare path",
                "",
                "use adlc::{\n    dashboard::{self, State},\n};\nfn f() { dashboard::heavy_load_warning(load); }\n",
                false,
            ),
            (
                "a foreign group on one line",
                "",
                "use adlc::{ dashboard::{self, State} };\n",
                false,
            ),
            (
                "a foreign use path and a bare path",
                "",
                "use adlc::dashboard::State;\nfn f() { dashboard::heavy_load_warning(load); }\n",
                false,
            ),
            (
                "a bare path without a local import",
                "",
                "fn f() { dashboard::heavy_load_warning(load); }\n",
                false,
            ),
            (
                "a use path of this crate",
                "",
                "use crate::dashboard;\n",
                true,
            ),
            (
                "a use group of this crate",
                "",
                "use crate::{dashboard, other};\n",
                true,
            ),
            (
                "a path from super",
                "",
                "fn f() { super::dashboard::item(); }\n",
                true,
            ),
            (
                "a local glob and a bare path",
                "",
                "use crate::*;\nfn f() { dashboard::item(); }\n",
                true,
            ),
            (
                "a bare path in the harness that declares the module",
                "fn f() { dashboard::item(); }\n",
                "",
                true,
            ),
            (
                "a use that cannot be read",
                "",
                "use adlc::{\n    dashboard::item\n",
                true,
            ),
        ];
        for (index, (name, main_extra, other, used)) in rows.iter().enumerate() {
            let top = adlc_conformance::fixture::Scratch::temp(&format!("module-use-{index}"));
            let folder = top.join("crates/core/tests/it");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(
                top.join("crates/core/Cargo.toml"),
                "[package]\nname = \"demo-core\"\nversion = \"0.1.0\"\n",
            )
            .unwrap();
            std::fs::write(
                folder.join("main.rs"),
                format!("mod dashboard;\nmod other;\n{main_extra}"),
            )
            .unwrap();
            std::fs::write(folder.join("dashboard.rs"), "#[test]\nfn t() {}\n").unwrap();
            std::fs::write(folder.join("other.rs"), other).unwrap();
            assert_eq!(
                module_of(&top, "crates/core/tests/it/dashboard.rs").is_none(),
                *used,
                "{name}"
            );
        }
    }

    /// Each row: name, the harness at the run base, the harness now, the changed files, and
    /// the narrowed command, or `None` for the configured command.
    #[test]
    fn a_changed_harness_keeps_a_module_filter_only_for_added_plain_mod_lines() {
        type Row<'a> = (
            &'a str,
            Option<&'a str>,
            &'a str,
            &'a [&'a str],
            Option<&'a str>,
        );
        let all = &["tests/it/main.rs", "tests/it/new.rs", "tests/it/old.rs"][..];
        let harness_and_old = &["tests/it/main.rs", "tests/it/old.rs"][..];
        let rows: &[Row] = &[
            (
                "only plain mod lines added",
                Some("mod old;\n"),
                "mod old;\nmod new;\n",
                all,
                Some("cargo test --offline --test it -- new:: old::"),
            ),
            (
                "a new function in the harness",
                Some("mod old;\n"),
                "mod old;\nmod new;\nfn f() {}\n",
                harness_and_old,
                Some("cargo test --offline --test it"),
            ),
            (
                "a removed mod line",
                Some("mod old;\nmod gone;\n"),
                "mod old;\nmod new;\n",
                harness_and_old,
                Some("cargo test --offline --test it"),
            ),
            (
                "a path module",
                Some("mod old;\n"),
                "mod old;\n#[path = \"new.rs\"]\nmod new;\n",
                harness_and_old,
                Some("cargo test --offline --test it"),
            ),
            (
                "no harness at the run base",
                None,
                "mod old;\nmod new;\n",
                all,
                Some("cargo test --offline --test it"),
            ),
        ];
        for (index, (name, before, now, changed, expected)) in rows.iter().enumerate() {
            let top = adlc_conformance::fixture::Scratch::temp(&format!("harness-narrow-{index}"));
            let folder = top.join("tests/it");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(
                top.join("Cargo.toml"),
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
            )
            .unwrap();
            std::fs::write(folder.join("main.rs"), now).unwrap();
            std::fs::write(folder.join("new.rs"), "#[test]\nfn new() {}\n").unwrap();
            std::fs::write(folder.join("old.rs"), "#[test]\nfn old() {}\n").unwrap();
            let harness_before = |file: &str| {
                (file == "tests/it/main.rs")
                    .then(|| before.map(str::to_owned))
                    .flatten()
            };
            assert_eq!(
                cargo_test_targets_why(&top, "cargo test --offline", changed, &harness_before)
                    .ok()
                    .as_deref(),
                *expected,
                "{name}"
            );
        }
    }

    #[test]
    fn anything_unproven_keeps_the_configured_command() {
        let top = workspace();
        let core = ["crates/core/tests/plan.rs"];
        for (command, reason) in [
            (
                "cargo test --offline -p demo-gate",
                NarrowFallback::PackageNotSelected,
            ),
            (
                "cargo test --offline -p demo-gate -p 'demo-core'",
                NarrowFallback::RunnerForm,
            ),
            (
                "cargo test --offline -p demo-gate -p demo-core --features \"a b\"",
                NarrowFallback::RunnerForm,
            ),
            ("cargo test --offline", NarrowFallback::PackageNotSelected),
            (
                "cargo test --offline -p demo-core --lib",
                NarrowFallback::RunnerForm,
            ),
            (
                "cargo test --offline -p demo-core --test other",
                NarrowFallback::RunnerForm,
            ),
            (
                "cargo test --offline -p demo-core plan_",
                NarrowFallback::RunnerForm,
            ),
            (
                "cargo test --offline -p demo-core -- --nocapture",
                NarrowFallback::RunnerForm,
            ),
            (
                "cargo test --offline -p 'demo-*'",
                NarrowFallback::RunnerForm,
            ),
            ("cargo nextest run -p demo-core", NarrowFallback::RunnerForm),
            ("cargo build -p demo-core", NarrowFallback::RunnerForm),
            ("make test", NarrowFallback::RunnerForm),
            ("", NarrowFallback::RunnerForm),
        ] {
            let before = |_: &str| None;
            assert_eq!(
                cargo_test_targets_why(&top, command, &core, &before),
                Err(reason),
                "{command}"
            );
        }
        for files in [
            &["crates/core/tests/support/mod.rs"][..],
            &["crates/core/src/tests.rs"],
            &["crates/missing/tests/a.rs"],
            &[
                "crates/core/tests/plan.rs",
                "crates/core/tests/support/mod.rs",
            ],
            &["crates/core/tests/bad name.rs"],
            &[],
            // Attributes on the declaration, a module in a deeper folder, an undeclared file
            // and a crate with a `[[test]]` table.
            &["crates/core/tests/it/pathed.rs"],
            &["crates/core/tests/it/gated.rs"],
            &["crates/core/tests/it/inner.rs"],
            &["crates/core/tests/it/undeclared.rs"],
            &["crates/core/tests/it/main.rs.orig"],
        ] {
            assert_eq!(
                cargo_test_targets(&top, "cargo test --offline -p demo-core", files),
                None,
                "{files:?}"
            );
            let before = |_: &str| None;
            assert_eq!(
                cargo_test_targets_why(&top, "cargo test --offline -p demo-core", files, &before),
                Err(NarrowFallback::FileCategory),
                "{files:?}"
            );
        }
        // A file that maps to no target but whose package ADLC can read widens to that
        // package only.
        for files in [
            &["crates/core/tests/support/unused.rs"][..],
            &["crates/core/src/lib.rs"],
            &["crates/core/src/plain.rs"],
            &["crates/core/tests/it/deep/x.rs"],
        ] {
            assert_eq!(
                cargo_test_targets(&top, "cargo test --offline -p demo-core", files).as_deref(),
                Some("cargo test --offline -p demo-core"),
                "{files:?}"
            );
        }
        // A file in a package that the command does not select cannot be narrowed.
        for files in [
            &["crates/app/src/thing.rs"][..],
            &["crates/dynamic/tests/support/file.rs"],
            &["crates/custom/tests/a.rs"],
            &["crates/custom/tests/it/foo.rs"],
            &["crates/manual/tests/a.rs"],
        ] {
            let before = |_: &str| None;
            assert_eq!(
                cargo_test_targets_why(&top, "cargo test --offline -p demo-core", files, &before),
                Err(NarrowFallback::PackageNotSelected),
                "{files:?}"
            );
        }
        // A file whose package ADLC cannot read keeps the configured multi-package command.
        let before = |_: &str| None;
        assert_eq!(
            cargo_test_targets(
                &top,
                "cargo test --offline -p demo-gate -p demo-core",
                &["crates/missing/tests/a.rs"],
            ),
            None
        );
        assert_eq!(
            cargo_test_targets_why(
                &top,
                "cargo test --offline -p demo-gate -p demo-core",
                &["crates/missing/tests/a.rs"],
                &before,
            ),
            Err(NarrowFallback::FileCategory)
        );
    }

    /// Each row: the harness before, the harness now, the text of `a.rs`, whether `b.rs`
    /// exists, and the added module files, or none when the whole target must run.
    #[test]
    fn a_harness_that_only_gains_plain_mod_lines_names_the_added_modules() {
        let a = "#[test]\nfn a() {}\n";
        let shared = "use crate::b::helper;\n";
        let b = "crates/core/tests/it/b.rs";
        let c = "crates/core/tests/it/c.rs";
        type Row<'a> = (&'a str, &'a str, &'a str, bool, Option<&'a [&'a str]>);
        let rows: &[Row] = &[
            ("mod a;\n", "mod a;\nmod b;\n", a, true, Some(&[b])),
            ("mod a;\n", "mod b;\nmod a;\n", a, true, Some(&[b])),
            (
                "mod a;\n",
                "mod a;\nmod b;\n\nmod c;\n",
                a,
                true,
                Some(&[b, c]),
            ),
            (
                "//! It.\nmod a;\n",
                "//! It.\nmod a;\nmod b;",
                a,
                true,
                Some(&[b]),
            ),
            // Any other change, or no added line.
            ("mod a;\n", "mod a;\n", a, true, None),
            ("mod a;\n", "mod a;\nmod b;\nfn f() {}\n", a, true, None),
            ("mod a;\nfn f() {}\n", "mod a;\nmod b;\n", a, true, None),
            (
                "mod a;\nfn f() {}\n",
                "mod a;\nmod b;\nfn f() { }\n",
                a,
                true,
                None,
            ),
            ("mod a;\n", "mod a;\n#[cfg(unix)]\nmod b;\n", a, true, None),
            (
                "#[cfg(unix)]\nmod a;\n",
                "#[cfg(unix)]\nmod b;\nmod a;\n",
                a,
                true,
                None,
            ),
            ("mod a;\n", "mod a;\n    mod b;\n", a, true, None),
            ("mod a;\n", "mod a;\npub mod b;\n", a, true, None),
            ("mod a;\n", "mod a;\nmod b; \n", a, true, None),
            ("mod x {\n}\n", "mod x {\nmod b;\n}\n", a, true, None),
            ("/*\n*/\n", "/*\nmod b;\n*/\n", a, true, None),
            // A module without its own file, or one that another file names.
            ("mod a;\n", "mod a;\nmod b;\n", a, false, None),
            ("mod a;\n", "mod a;\nmod b;\n", shared, true, None),
            ("mod a;\n", "mod a;\nmod b;\nmod b;\n", a, true, None),
        ];
        for (index, (before, now, a_text, b_file, expected)) in rows.iter().enumerate() {
            let top = adlc_conformance::fixture::Scratch::temp(&format!("harness-{index}"));
            let folder = top.join("crates/core/tests/it");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("main.rs"), now).unwrap();
            std::fs::write(folder.join("a.rs"), a_text).unwrap();
            std::fs::write(folder.join("c.rs"), "#[test]\nfn c() {}\n").unwrap();
            if *b_file {
                std::fs::write(
                    folder.join("b.rs"),
                    "pub fn helper() {}\n#[test]\nfn b() {}\n",
                )
                .unwrap();
            } else {
                std::fs::create_dir_all(folder.join("b")).unwrap();
                std::fs::write(folder.join("b/mod.rs"), "#[test]\nfn b() {}\n").unwrap();
            }
            let got = harness_added_modules(&top, "crates/core/tests/it/main.rs", before);
            let expected: Option<Vec<String>> =
                expected.map(|files| files.iter().map(|file| (*file).to_owned()).collect());
            assert_eq!(got, expected, "{before:?} -> {now:?}");
        }
        // Only a harness file has added modules.
        let top = workspace();
        assert_eq!(
            harness_added_modules(&top, "crates/core/tests/it/foo.rs", ""),
            None
        );
    }

    #[test]
    fn root_package_tests_need_no_package_flag() {
        let top = workspace();
        std::fs::write(
            top.join("Cargo.toml"),
            "[package]\nname = \"demo\"\n\n[workspace]\n",
        )
        .unwrap();
        assert_eq!(
            cargo_test_targets(&top, "cargo test --offline", &["tests/flow.rs"]).as_deref(),
            Some("cargo test --offline --test flow")
        );
        assert_eq!(
            cargo_test_targets(&top, "cargo test --offline", &["crates/core/tests/plan.rs"]),
            None
        );
    }

    #[test]
    fn each_selected_scope_is_limited_to_the_tests_it_covers() {
        let top = workspace();
        let selected = SelectedTest {
            command: "cargo test --offline -p demo-core".into(),
            paths: Some(vec!["crates/core/**".into()]),
            more: vec![SelectedScope {
                command: "cargo test --offline -p demo-gate".into(),
                paths: vec!["crates/gate/**".into()],
                derived: false,
            }],
            uncovered: vec![],
            partial: vec![],
            derived: false,
            skipped: false,
            ci_only: vec![],
            config_keeps_tests: false,
        };
        let narrowed = for_changed_tests(
            &top,
            &selected,
            &[
                "crates/core/tests/plan.rs".into(),
                "crates/gate/tests/gate.rs".into(),
            ],
        );
        assert_eq!(
            narrowed.command,
            "cargo test --offline -p demo-core --test plan"
        );
        assert_eq!(
            narrowed.more[0].command,
            "cargo test --offline -p demo-gate --test gate"
        );
        assert_eq!(narrowed.paths, selected.paths);
        let full = SelectedTest {
            command: "cargo test --workspace --offline".into(),
            paths: None,
            more: vec![],
            uncovered: vec![],
            partial: vec![],
            derived: false,
            skipped: false,
            ci_only: vec![],
            config_keeps_tests: false,
        };
        let (kept, trace) = crate::trace::recording(|| {
            for_changed_tests(&top, &full, &["crates/core/tests/support/mod.rs".into()])
        });
        assert_eq!(kept.command, full.command);
        assert_eq!(
            trace
                .narrow_fallbacks
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            vec!["file-category"]
        );
        assert!(trace.causes.contains(&"test-narrow-fallback"));
        let two = SelectedTest {
            command: "cargo test --offline -p demo-gate -p demo-core".into(),
            paths: Some(vec!["crates/core/**".into()]),
            more: vec![],
            uncovered: vec![],
            partial: vec![],
            derived: false,
            skipped: false,
            ci_only: vec![],
            config_keeps_tests: false,
        };
        let modules = for_changed_tests(
            &top,
            &two,
            &[
                "crates/core/tests/it/bar.rs".into(),
                "crates/core/tests/it/doctor.rs".into(),
            ],
        );
        assert_eq!(
            modules.command,
            "cargo test --offline -p demo-core --test it -- bar:: doctor::"
        );
        let runner_cases: [(&str, &str, &str, &[&str], &str); 4] = [
            (
                "node glob",
                "node --test 'release/npm/test/*.test.mjs'",
                "release/npm/**",
                &[
                    "release/npm/test/archive.test.mjs",
                    "release/npm/test/pack.test.mjs",
                ],
                "node --test ./release/npm/test/archive.test.mjs ./release/npm/test/pack.test.mjs",
            ),
            (
                "node glob with options",
                "node --test --test-reporter=spec 'release/npm/test/*.test.mjs'",
                "release/npm/**",
                &["release/npm/test/archive.test.mjs"],
                "node --test --test-reporter=spec ./release/npm/test/archive.test.mjs",
            ),
            (
                "bun folder",
                "bun test apps/openchamber/test",
                "apps/openchamber/**",
                &["apps/openchamber/test/card-menu.test.ts"],
                "bun test ./apps/openchamber/test/card-menu.test.ts",
            ),
            (
                "bun folder with repeated file",
                "bun test apps/openchamber/test",
                "apps/openchamber/**",
                &[
                    "apps/openchamber/test/kit.test.ts",
                    "apps/openchamber/test/kit.test.ts",
                ],
                "bun test ./apps/openchamber/test/kit.test.ts",
            ),
        ];
        for (name, command, scope, files, expected) in runner_cases {
            let selected = SelectedTest {
                command: command.into(),
                paths: Some(vec![scope.into()]),
                more: vec![],
                uncovered: vec![],
                partial: vec![],
                derived: false,
                skipped: false,
                ci_only: vec![],
                config_keeps_tests: false,
            };
            let files: Vec<String> = files.iter().map(|file| (*file).into()).collect();
            let (narrowed, trace) =
                crate::trace::recording(|| for_changed_tests(&top, &selected, &files));
            assert_eq!(narrowed.command, expected, "{name}");
            assert!(
                trace.narrow_fallbacks.is_empty(),
                "{name}: {:?}",
                trace.narrow_fallbacks
            );
        }
    }

    #[test]
    fn js_test_targets_narrows_vitest_and_jest_and_keeps_test_runner_plan() {
        let scratch = adlc_conformance::fixture::Scratch::temp("js-test-targets");
        let top = scratch.path.as_path();
        std::fs::create_dir_all(top.join("src")).unwrap();
        std::fs::create_dir_all(top.join("apps/web/src")).unwrap();
        std::fs::write(
            top.join("package.json"),
            r#"{"scripts":{"test":"vitest run","jest":"jest --ci"}}"#,
        )
        .unwrap();
        std::fs::write(
            top.join("apps/web/package.json"),
            r#"{"name":"@repo/web","scripts":{"test":"vitest run"}}"#,
        )
        .unwrap();
        std::fs::create_dir_all(top.join("apps/api/src")).unwrap();
        std::fs::write(
            top.join("apps/api/package.json"),
            r#"{"name":"@repo/api","scripts":{"test":"vitest run"}}"#,
        )
        .unwrap();
        std::fs::write(top.join("pnpm-workspace.yaml"), "packages:\n  - apps/*\n").unwrap();
        adlc_conformance::test_env::init_repo(top);
        adlc_conformance::test_env::git_in(top, &["add", "-A"]).unwrap();
        adlc_conformance::test_env::git_in(
            top,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--quiet",
                "-m",
                "Base",
            ],
        )
        .unwrap();
        let base = adlc_conformance::test_env::git_in(top, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_owned();

        let files = ["src/a.test.ts", "src/b.spec.tsx"];
        let rows = [
            (
                "direct vitest run",
                "vitest run",
                &files[..],
                Some("vitest run src/a.test.ts src/b.spec.tsx"),
            ),
            (
                "pnpm exec vitest run",
                "pnpm exec vitest run --passWithNoTests",
                &files[..1],
                Some("pnpm exec vitest run --passWithNoTests src/a.test.ts"),
            ),
            (
                "pnpm dir exec vitest run",
                "pnpm --dir apps/web exec vitest run",
                &["apps/web/src/page.test.ts"][..],
                Some("pnpm --dir apps/web exec vitest run src/page.test.ts"),
            ),
            (
                "npm test script (vitest)",
                "npm test",
                &files[..1],
                Some("npm test -- src/a.test.ts"),
            ),
            (
                "pnpm test script (vitest)",
                "pnpm test",
                &files[..1],
                Some("pnpm test src/a.test.ts"),
            ),
            (
                "pnpm dir test script (vitest)",
                "pnpm --dir apps/web test",
                &["apps/web/src/page.test.ts"][..],
                Some("pnpm --dir apps/web test src/page.test.ts"),
            ),
            (
                "direct jest",
                "jest --ci",
                &files[..],
                Some("jest --ci --runTestsByPath src/a.test.ts src/b.spec.tsx"),
            ),
            (
                "npx jest",
                "npx jest",
                &files[..1],
                Some("npx jest --runTestsByPath src/a.test.ts"),
            ),
            (
                "npm run jest script",
                "npm run jest",
                &files[..1],
                Some("npm run jest -- --runTestsByPath src/a.test.ts"),
            ),
            (
                "pnpm run jest script",
                "pnpm run jest",
                &files[..1],
                Some("pnpm run jest --runTestsByPath src/a.test.ts"),
            ),
            (
                "pnpm script with several workspace filters",
                "pnpm --filter web --filter api test",
                &["apps/web/src/page.test.ts"][..],
                if cfg!(windows) {
                    None
                } else {
                    Some("pnpm --dir apps/web test src/page.test.ts")
                },
            ),
            (
                "pnpm script with several filters and the root left out",
                "pnpm --filter=!{.} --filter ./apps/api --filter web test",
                &["apps/api/src/list.test.ts"][..],
                if cfg!(windows) {
                    None
                } else {
                    Some("pnpm --dir apps/api test src/list.test.ts")
                },
            ),
            (
                "pnpm filters whose packages each hold a test file",
                "pnpm --filter web --filter api test",
                &["apps/web/src/page.test.ts", "apps/api/src/list.test.ts"][..],
                None,
            ),
            (
                "pnpm filter after the script name",
                "pnpm test --filter web --filter api",
                &["apps/web/src/page.test.ts"][..],
                None,
            ),
            (
                "pnpm filter that is a selector",
                "pnpm --filter web... --filter api test",
                &["apps/web/src/page.test.ts"][..],
                None,
            ),
            // Unproven / already filtered / non-JS test data stay un-narrowed.
            (
                "vitest already has positional filter",
                "vitest run src/other.test.ts",
                &files[..1],
                None,
            ),
            ("jest already has -t", "jest -t adds", &files[..1], None),
            (
                "vitest already has --reporter",
                "vitest run --reporter=junit",
                &files[..1],
                None,
            ),
            (
                "a non-test data file beside a changed test file",
                "vitest run",
                &["src/a.test.ts", "fixtures/data.json"][..],
                Some("vitest run src/a.test.ts"),
            ),
            (
                "file outside --dir",
                "pnpm --dir apps/web exec vitest run",
                &["src/a.test.ts"][..],
                None,
            ),
        ];
        let packs = crate::manifest::builtin().unwrap();
        let chosen = std::collections::BTreeMap::new();
        for (row, command, changed, expected) in rows {
            let narrowed = js_test_targets(top, command, changed);
            assert_eq!(narrowed.as_deref(), expected, "{row}");
            if let Some(narrowed) = narrowed {
                let frozen: Vec<crate::test_record::FrozenFile> = changed
                    .iter()
                    .map(|path| crate::test_record::FrozenFile {
                        path: (*path).to_owned(),
                        sha256: "a".repeat(64),
                        modules: None,
                    })
                    .collect();
                let plan = crate::test_runner::plan(
                    top,
                    &base,
                    packs,
                    &chosen,
                    &frozen,
                    &[(narrowed.as_str(), None)],
                );
                assert!(
                    plan.asks[0].is_some(),
                    "{row}: test_runner::plan must recognize narrowed command `{narrowed}`"
                );
                assert!(
                    plan.unproven.files.is_empty(),
                    "{row}: narrowed command `{narrowed}` left unproven files {:?}",
                    plan.unproven.files
                );
                let ask = plan.asks[0].as_ref().unwrap();
                let full_cmd = ask
                    .command(&narrowed, Path::new("/tmp/results.json"))
                    .unwrap();
                assert!(
                    crate::command::words(&full_cmd)
                        .iter()
                        .filter(|word| word.as_str() == "--")
                        .count()
                        <= 1,
                    "{row}: must not duplicate `--` in `{full_cmd}`"
                );
            }
        }
        // The worker limit of a whole or narrowed rerun (contract §6, "`build`: a failed test
        // command"): added once to a direct or plain-script `vitest run` or `jest`, kept when
        // the command or its script already sets one, and none for a task runner.
        std::fs::write(
            top.join("package.json"),
            r#"{"scripts":{"test":"vitest run","jest":"jest --ci","serial":"vitest run --no-file-parallelism","all":"turbo run test --affected"}}"#,
        )
        .unwrap();
        let workers = [
            (
                "direct vitest",
                "vitest run",
                Some("vitest run --maxWorkers=2"),
            ),
            ("direct jest", "npx jest", Some("npx jest --maxWorkers=2")),
            ("npm script", "npm test", Some("npm test -- --maxWorkers=2")),
            (
                "narrowed npm script",
                "npm test -- src/a.test.ts",
                Some("npm test -- src/a.test.ts --maxWorkers=2"),
            ),
            ("pnpm script", "pnpm test", Some("pnpm test --maxWorkers=2")),
            (
                "jest script",
                "pnpm run jest",
                Some("pnpm run jest --maxWorkers=2"),
            ),
            (
                "already set in the command",
                "vitest run --maxWorkers=8",
                Some("vitest run --maxWorkers=8"),
            ),
            (
                "already serial",
                "npx jest --runInBand",
                Some("npx jest --runInBand"),
            ),
            (
                "already set in the script",
                "pnpm serial",
                Some("pnpm serial"),
            ),
            ("task runner script", "pnpm run all", None),
            ("task runner", "turbo run test", None),
            ("cargo", "cargo test", None),
        ];
        for (row, command, expected) in workers {
            assert_eq!(
                js_fewer_workers(top, command, 2).as_deref(),
                expected,
                "{row}"
            );
        }
        // The rerun of failed test files: narrowed when ADLC can, with the worker limit.
        let reruns = [
            (
                "direct",
                "pnpm exec vitest run",
                "pnpm exec vitest run --maxWorkers=2 src/a.test.ts",
                true,
            ),
            (
                "script",
                "npm test",
                "npm test -- src/a.test.ts --maxWorkers=2",
                true,
            ),
            ("task runner", "pnpm run all", "pnpm run all", false),
        ];
        for (row, command, expected, narrowed) in reruns {
            assert_eq!(
                js_failed_rerun(top, command, &["src/a.test.ts"], 2),
                (expected.to_owned(), narrowed),
                "{row}"
            );
        }
        // A `turbo run` command, direct or through a root script, narrows to the one package that
        // holds the changed test files. Any doubt keeps the configured command.
        std::fs::write(
            top.join("package.json"),
            r#"{"scripts":{"all":"turbo run test --affected","affected":"TURBO_SCM_BASE=${TURBO_SCM_BASE:-origin/main} turbo run test --affected --continue","chained":"turbo run test --affected && echo done","other":"NODE_ENV=test turbo run test --affected","lint":"turbo run lint --affected","only":"turbo run test --affected --only --continue"}}"#,
        )
        .unwrap();
        std::fs::write(
            top.join("apps/api/package.json"),
            r#"{"name":"@repo/api","scripts":{"test":"jest --ci","lint":"eslint ."}}"#,
        )
        .unwrap();
        let web = ["apps/web/src/page.test.ts"];
        let turbo = [
            (
                "direct turbo --affected",
                "turbo run test --affected",
                &web[..],
                if cfg!(windows) {
                    None
                } else {
                    Some("turbo run test --filter=@repo/web -- src/page.test.ts")
                },
            ),
            (
                "pnpm script with a turbo variable",
                "pnpm run affected",
                &web[..],
                if cfg!(windows) {
                    None
                } else {
                    Some(
                        "pnpm exec turbo run test --filter=@repo/web --continue -- src/page.test.ts",
                    )
                },
            ),
            (
                "npm script",
                "npm run all",
                &web[..],
                if cfg!(windows) {
                    None
                } else {
                    Some("npx --no-install turbo run test --filter=@repo/web -- src/page.test.ts")
                },
            ),
            (
                "--only stays, so dependency tasks still do not run",
                "turbo run test --affected --only",
                &web[..],
                if cfg!(windows) {
                    None
                } else {
                    Some("turbo run test --filter=@repo/web --only -- src/page.test.ts")
                },
            ),
            (
                "--only in a root script",
                "pnpm run only",
                &["apps/web/src/page.test.ts", "apps/api/src/list.test.ts"][..],
                if cfg!(windows) {
                    None
                } else {
                    Some(
                        "pnpm exec turbo run test --filter=@repo/web --filter=@repo/api --only --continue",
                    )
                },
            ),
            (
                "jest package",
                "turbo run test --affected",
                &["apps/api/src/list.test.ts"][..],
                if cfg!(windows) {
                    None
                } else {
                    Some("turbo run test --filter=@repo/api -- --runTestsByPath src/list.test.ts")
                },
            ),
            (
                "files in two packages",
                "turbo run test --affected",
                &["apps/web/src/page.test.ts", "apps/api/src/list.test.ts"][..],
                if cfg!(windows) {
                    None
                } else {
                    Some("turbo run test --filter=@repo/web --filter=@repo/api")
                },
            ),
            (
                "a file in the root package",
                "turbo run test --affected",
                &["src/a.test.ts"][..],
                None,
            ),
            (
                "a filter already",
                "turbo run test --affected --filter=@repo/web",
                &web[..],
                None,
            ),
            ("a chained script", "pnpm run chained", &web[..], None),
            ("another variable", "pnpm run other", &web[..], None),
            (
                "a package task that runs no test runner",
                "pnpm run lint",
                &["apps/api/src/list.test.ts"][..],
                None,
            ),
            (
                "a task that the package lacks",
                "pnpm run lint",
                &web[..],
                None,
            ),
        ];
        for (row, command, changed, expected) in turbo {
            assert_eq!(
                turbo_test_targets(top, command, changed).as_deref(),
                expected,
                "{row}"
            );
        }
        for (row, command, changed, reason) in [
            (
                "only a non-test data file",
                "vitest run",
                &["fixtures/data.json"][..],
                NarrowFallback::FileCategory,
            ),
            (
                "jest already has a name filter",
                "jest -t adds",
                &files[..1],
                NarrowFallback::RunnerForm,
            ),
        ] {
            assert_eq!(
                js_test_targets_why(top, command, changed),
                Err(reason),
                "{row}"
            );
        }
        for (row, command, changed, reason) in [
            (
                "turbo file in the root package",
                "turbo run test --affected",
                &["src/a.test.ts"][..],
                NarrowFallback::NotOnePackage,
            ),
            (
                "not a turbo command",
                "pnpm run lint",
                &["apps/api/src/list.test.ts"][..],
                if cfg!(windows) {
                    NarrowFallback::NotOnePackage
                } else {
                    NarrowFallback::RunnerForm
                },
            ),
        ] {
            assert_eq!(
                turbo_test_targets_why(top, command, changed),
                Err(reason),
                "{row}"
            );
        }
    }

    #[test]
    fn without_passing_tests_keeps_every_failure_line() {
        let output = concat!(
            "     Running tests/api.rs\n",
            "running 3 tests\n",
            "test api::get ... ok\n",
            "test api::put ... FAILED\n",
            "\u{1b}[32mtest api::list ... ok\u{1b}[0m\n",
            "test api::slow ... ignored\n",
            "test api::noisy ... ok but printed\n",
            "\n",
            "failures:\n",
            "\n",
            "---- api::put stdout ----\n",
            "test api::put ... ok\n",
            "assertion failed: left == right\n",
            "\n",
            "failures:\n",
            "    api::put\n",
            "\n",
            "test result: FAILED. 1 passed; 1 failed; 1 ignored\n",
        );
        let trimmed = without_passing_tests(output, 4096);
        assert_eq!((trimmed.passing, trimmed.cut), (2, 0));
        let text = trimmed.text;
        let dropped = [2, 4];
        let kept: Vec<&str> = output
            .lines()
            .enumerate()
            .filter(|(index, _)| !dropped.contains(index))
            .map(|(_, line)| line)
            .collect();
        assert_eq!(text.lines().collect::<Vec<_>>(), kept);
        for line in [
            "test api::put ... ok",
            "test api::put ... FAILED",
            "test api::slow ... ignored",
            "test api::noisy ... ok but printed",
            "---- api::put stdout ----",
            "    api::put",
            "test result: FAILED. 1 passed; 1 failed; 1 ignored",
        ] {
            assert!(text.lines().any(|kept| kept == line), "{line}: {text}");
        }
        assert_eq!(
            without_passing_tests("test a ... ok\n", 4096),
            Trimmed {
                text: String::new(),
                passing: 1,
                cut: 0
            }
        );
        let plain = "error: could not compile\n";
        assert_eq!(without_passing_tests(plain, 4096).text, plain);
        assert_eq!(without_passing_tests(plain, 4096).passing, 0);
    }

    #[test]
    fn without_passing_tests_cuts_at_a_line_start_and_counts_the_cut() {
        let output = "first\n\nsecond\ntest a ... ok\nthird\nlast line\n";
        assert_eq!(
            without_passing_tests(output, 16),
            Trimmed {
                text: "third\nlast line\n".into(),
                passing: 1,
                cut: 3
            }
        );
        // The last line stays even when it alone passes the limit.
        assert_eq!(
            without_passing_tests("a long last line", 4).text,
            "a long last line"
        );
    }

    #[test]
    fn cargo_failed_rerun_names_the_targets_and_the_command() {
        assert_eq!(
            cargo_failed_rerun("cargo test --workspace --no-fail-fast", None, FAILED_TWO),
            Some((
                vec!["api".to_string(), "slow".to_string()],
                "cargo test --workspace --no-fail-fast --test api --test slow".to_string()
            ))
        );
        let fail_fast = "error: test failed, to rerun pass `-p demo --test report`\n";
        assert_eq!(
            cargo_failed_rerun("cargo test --workspace", None, fail_fast),
            Some((
                vec!["report".to_string()],
                "cargo test --workspace --test report".to_string()
            ))
        );
        assert_eq!(
            cargo_failed_rerun("cargo test -- --nocapture", None, fail_fast),
            None
        );
        let library = "error: test failed, to rerun pass `-p demo --lib`\n";
        assert_eq!(cargo_failed_rerun("cargo test", None, library), None);
        assert_eq!(cargo_failed_rerun("npm test", None, fail_fast), None);
    }

    const FAILED_TWO: &str = "test result: FAILED. 0 passed; 1 failed\n\nerror: test failed, to rerun pass `-p demo --test slow`\nerror: 2 targets failed:\n    `-p demo --test slow`\n    `--test api`\n";

    #[test]
    fn cargo_failed_targets_reads_the_complete_no_fail_fast_list() {
        let command = "cargo test --workspace --no-fail-fast";
        assert_eq!(
            cargo_failed_targets(command, FAILED_TWO),
            Some(vec!["api".to_string(), "slow".to_string()])
        );
        assert_eq!(
            cargo_failed_targets(
                command,
                "\u{1b}[1m\u{1b}[91merror\u{1b}[0m: 1 target failed:\n    `--test api`\n\n"
            ),
            Some(vec!["api".to_string()])
        );
        assert_eq!(
            cargo_rerun(command, &["api".into(), "slow".into()]),
            "cargo test --workspace --no-fail-fast --test api --test slow"
        );
    }

    #[test]
    fn cargo_failed_test_targets_names_the_failed_target_of_a_fail_fast_run() {
        let fail_fast = "test result: FAILED. 0 passed; 1 failed\n\nerror: test failed, to rerun pass `-p demo --test report`\n\n";
        let rerun_line = "error: test failed, to rerun pass `-p demo --test report`\n";
        // The reader thread of the standard output delivered libtest's lines after Cargo's.
        let late_stdout = "running 1 test\nerror: test failed, to rerun pass `-p demo --test report`\ntest report ... FAILED\n\ntest result: FAILED. 0 passed; 1 failed\n";
        let report = || Some(vec!["report".to_string()]);
        for (command, stderr, output, expected) in [
            (
                "cargo test --workspace --no-fail-fast",
                None,
                FAILED_TWO,
                Some(vec!["api".to_string(), "slow".to_string()]),
            ),
            (
                "cargo test --workspace --offline",
                None,
                fail_fast,
                report(),
            ),
            ("cargo +stable test -p demo", None, fail_fast, report()),
            // Cargo's line ends the standard error, so a late line of standard output in
            // the mixed output hides nothing.
            (
                "cargo test --offline",
                Some(rerun_line),
                late_stdout,
                report(),
            ),
            ("cargo test --offline", None, late_stdout, None),
            // The end of the mixed output still counts when the standard error does not
            // end with Cargo's line.
            (
                "cargo test --offline",
                Some("more output\n"),
                fail_fast,
                report(),
            ),
            ("npm test", None, fail_fast, None),
            ("cargo build", None, fail_fast, None),
            ("npm test", Some(rerun_line), fail_fast, None),
            (
                "cargo test",
                None,
                "error: test failed, to rerun pass `-p demo --lib`\n",
                None,
            ),
            (
                "cargo test",
                Some("error: test failed, to rerun pass `-p demo --lib`\n"),
                late_stdout,
                None,
            ),
            (
                "cargo test",
                None,
                "error: test failed, to rerun pass `--test api`\nmore output\n",
                None,
            ),
            (
                "cargo test",
                Some("error: test failed, to rerun pass `--test api`\nmore output\n"),
                "more output\n",
                None,
            ),
        ] {
            assert_eq!(
                cargo_failed_test_targets(command, stderr, output),
                expected,
                "{command}: {stderr:?}: {output}"
            );
        }
    }

    #[test]
    fn cargo_target_packages_names_the_package_of_each_target() {
        let output = "error: test failed, to rerun pass `-p adlc-conformance --test core`\n\
            error: 3 targets failed:\n    `-p adlc-conformance --test core`\n    `-p adlc --test core`\n    `--test report`\n";
        assert_eq!(
            cargo_target_packages(output),
            vec![
                ("core".to_string(), "adlc-conformance".to_string()),
                ("core".to_string(), "adlc".to_string())
            ]
        );
        assert_eq!(
            cargo_target_packages("    `-p web --test api`\n    `-p x y --test z`\n"),
            vec![("api".to_string(), "web".to_string())]
        );
        assert!(cargo_target_packages("    `--test report`\n").is_empty());
    }

    #[test]
    fn cargo_named_failures_reads_every_line() {
        let named = |output: &str| {
            let found = cargo_named_failures(output);
            (found.lists, found.targets)
        };
        let targets = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        // A real `--no-fail-fast` run: one line per failed target, then the list.
        assert_eq!(
            named(
                "error: test failed, to rerun pass `-p demo --test api`\nerror: test failed, to rerun pass `--test web`\nerror: 2 targets failed:\n    `-p demo --test api`\n    `--test web`\n"
            ),
            (1, targets(&["api", "web"]))
        );
        // Text in front of Cargo's words, colour codes and a Windows line end hide nothing.
        assert_eq!(
            named("noise error: test failed, to rerun pass `--test api`\r\n"),
            (0, targets(&["api"]))
        );
        assert_eq!(
            named("x\u{1b}[1merror\u{1b}[0m: 1 target failed:\n..    `--test api`  \n"),
            (1, targets(&["api"]))
        );
        // Each list counts, also one that names nothing readable.
        assert_eq!(
            named("error: 1 target failed:\nerror: 3 targets failed:\n").0,
            2
        );
        // Library, binary and doc test targets, and other quoted text, name no test file.
        assert_eq!(
            named(
                "error: test failed, to rerun pass `-p demo --lib`\n    `--doc`\n    `--bin tool`\nnote: `#[warn(dead_code)]`\n`--test api` is not at the end\n"
            ),
            (0, targets(&[]))
        );
    }

    #[test]
    fn cargo_failed_targets_refuses_what_it_cannot_select() {
        let one = "error: 1 target failed:\n    `--test api`\n";
        for (command, output) in [
            // Fail-fast Cargo stops at the first failed target: later targets never ran.
            (
                "cargo test --workspace",
                "error: test failed, to rerun pass `--test api`\n",
            ),
            ("cargo test --workspace", one),
            // A filter, a target or `--` changes what the first run covered.
            ("cargo test --no-fail-fast slow", one),
            ("cargo test --no-fail-fast --test api", one),
            ("cargo test --no-fail-fast -- --nocapture", one),
            ("npm test", one),
            // Library, binary and doc test targets are not test files.
            (
                "cargo test --no-fail-fast",
                "error: 1 target failed:\n    `--lib`\n",
            ),
            (
                "cargo test --no-fail-fast",
                "error: 1 target failed:\n    `-p demo --doc`\n",
            ),
            // A cut or padded list, text after it, or a missing header.
            (
                "cargo test --no-fail-fast",
                "error: 2 targets failed:\n    `--test api`\n",
            ),
            ("cargo test --no-fail-fast", "    `--test api`\n"),
            (
                "cargo test --no-fail-fast",
                "error: 1 target failed:\n    `--test api`\nmore output\n",
            ),
            ("cargo test --no-fail-fast", "error: 0 targets failed:\n"),
            (
                "cargo test --no-fail-fast",
                "error: 1 target failed:\n    `--test a b`\n",
            ),
            (
                "cargo test --no-fail-fast",
                "error: 1 target failed:\n    `--test ../x`\n",
            ),
            ("cargo test --no-fail-fast", ""),
        ] {
            assert_eq!(
                cargo_failed_targets(command, output),
                None,
                "{command} with {output:?}"
            );
        }
    }

    #[test]
    fn cargo_target_of_names_integration_test_files_only() {
        assert_eq!(cargo_target_of("tests/api.rs").as_deref(), Some("api"));
        assert_eq!(
            cargo_target_of("crates/web/tests/slow/main.rs").as_deref(),
            Some("slow")
        );
        assert_eq!(cargo_target_of("src/lib.rs"), None);
        assert_eq!(cargo_target_of("tests/support/mod.rs"), None);
    }

    /// The output of one failed libtest target, then Cargo's line for it.
    fn failed_block(names: &[&str], target: &str) -> String {
        let mut text = String::from("running 3 tests\ntest ok_one ... ok\n\nfailures:\n\n");
        for name in names {
            text.push_str(&format!("---- {name} stdout ----\n    indented output\n\n"));
        }
        text.push_str("\nfailures:\n");
        for name in names {
            text.push_str(&format!("    {name}\n"));
        }
        text.push_str(&format!(
            "\ntest result: FAILED. 1 passed; {} failed\n\nerror: test failed, to rerun pass `{target}`\n",
            names.len()
        ));
        text
    }

    #[test]
    fn cargo_failed_tests_names_each_failed_test_by_target_and_name() {
        let lib = failed_block(
            &["machine_lock::tests::free", "deep::case"],
            "-p core --lib",
        );
        let found = cargo_failed_tests("cargo test --workspace --offline", &lib).unwrap();
        assert!(found.fail_fast);
        assert_eq!(
            found.tests,
            [
                FailedTest {
                    target: "-p core --lib".into(),
                    name: "machine_lock::tests::free".into()
                },
                FailedTest {
                    target: "-p core --lib".into(),
                    name: "deep::case".into()
                },
            ]
        );
        assert_eq!(found.tests[0].integration_target(), None);
        assert_eq!(
            cargo_rerun_tests("cargo test --workspace --offline", &found.tests),
            "cargo test --workspace --offline -p core --lib -- --exact machine_lock::tests::free deep::case"
        );
        // A no-fail-fast run names every failed target in its closing list.
        let both = format!(
            "{lib}{}\nerror: 2 targets failed:\n    `-p core --lib`\n    `-p web --test api`\n",
            failed_block(&["get"], "-p web --test api")
        );
        let found = cargo_failed_tests("cargo test --no-fail-fast", &both).unwrap();
        assert!(!found.fail_fast);
        assert_eq!(found.tests.len(), 3);
        assert_eq!(found.tests[2].integration_target(), Some("api"));
        assert_eq!(
            cargo_rerun_tests("cargo test --no-fail-fast", &found.tests),
            "cargo test --no-fail-fast -p core --lib -p web --test api -- --exact machine_lock::tests::free deep::case get"
        );
        // Each row: the recorded command, the named failed tests, and the command that
        // reruns only them, or `None` when the record cannot name a Cargo rerun.
        let rows: [(&str, &[&str], Option<&str>); 11] = [
            (
                "cargo test --no-fail-fast",
                &["machine_lock::tests::free", "deep::case"],
                Some("cargo test --no-fail-fast -- --exact machine_lock::tests::free deep::case"),
            ),
            (
                "cargo test -p web --test api -- foo:: --nocapture",
                &["foo::one"],
                Some("cargo test -p web --test api -- --exact foo::one"),
            ),
            (
                "./cargo +stable test --package=web --features x -p other -- old --exact tail",
                &["foo::one", "foo::two"],
                Some(
                    "./cargo +stable test --package=web --features x -p other -- --exact foo::one foo::two",
                ),
            ),
            (
                "DATABASE_URL=postgres://x RUST_BACKTRACE=1 cargo test --features 'feat-a feat-b' --workspace --profile dev",
                &["api::one", "api::one", "api::two"],
                Some(
                    "DATABASE_URL=postgres://x RUST_BACKTRACE=1 cargo test --features 'feat-a feat-b' --workspace --profile dev -- --exact api::one api::two",
                ),
            ),
            (
                "cargo test --workspace --exclude slow-crate",
                &["api::one"],
                None,
            ),
            ("cargo test -- --test-threads=1", &["a::one"], None),
            ("cargo test -- --ignored", &["a::one"], None),
            ("cargo test --no-run", &["a::one"], None),
            ("cargo test", &["bad name"], None),
            ("pnpm vitest run", &["src/a.test.ts > adds"], None),
            ("cargo test", &[], None),
        ];
        for (command, names, rerun) in rows {
            let tests: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
            assert_eq!(
                cargo_rerun_named(command, &tests).as_deref(),
                rerun,
                "{command} {names:?}"
            );
        }
        // Separated stdout-then-stderr (two failed targets + trailing doc-tests stdout) and
        // stderr-before-stdout produce the exact same failed-test list and pass agreement checks.
        let separated = "\
running 2 tests\nfailures:\n    machine_lock::tests::free\n    deep::case\ntest result: FAILED. 0 passed; 2 failed\n\
running 1 test\nfailures:\n    get\ntest result: FAILED. 0 passed; 1 failed\n\
running 0 tests\ntest result: ok. 0 passed; 0 failed\n\
\x1b[1m\x1b[31merror\x1b[0m: test failed, to rerun pass `-p core --lib`\n\
\x1b[1m\x1b[31merror\x1b[0m: test failed, to rerun pass `-p web --test api`\n\
\x1b[1m\x1b[31merror\x1b[0m: 2 targets failed:\n    `-p core --lib`\n    `-p web --test api`\n";
        let sep_found = cargo_failed_tests("cargo test --no-fail-fast", separated).unwrap();
        assert_eq!(sep_found.tests, found.tests);
        assert!(identified_output_agrees(separated, &sep_found));

        let stderr_first = "\
error: test failed, to rerun pass `-p core --lib`\n\
running 2 tests\nfailures:\n    machine_lock::tests::free\n    deep::case\ntest result: FAILED. 0 passed; 2 failed\n";
        let rev_found = cargo_failed_tests("cargo test --offline", stderr_first).unwrap();
        assert!(rev_found.fail_fast);
        assert_eq!(rev_found.tests.len(), 2);
        assert!(identified_output_agrees(stderr_first, &rev_found));

        let identified =
            cargo_identified_failed_tests("cargo test --workspace --no-fail-fast --", &both)
                .unwrap();
        assert_eq!(identified.tests, found.tests);
        assert_eq!(
            cargo_identified_failed_test_targets("cargo test --workspace --no-fail-fast --", &both),
            None
        ); // A library failure is not an integration target.

        let api = failed_block(&["foo::one", "foo::two"], "-p web --test api");
        let api_list = format!("{api}error: 1 target failed:\n    `-p web --test api`\n");
        for (command, output) in [
            ("cargo test -p web --test api", api.as_str()),
            (
                "cargo +stable test --package=web --test=api foo",
                api.as_str(),
            ),
            ("cargo test -p web --test api -- foo:: bar::", api.as_str()),
            (
                "cargo test -p web --test api -- foo::one foo::two --exact",
                api.as_str(),
            ),
            (
                "cargo test -p web --test api --no-fail-fast -- foo::",
                api_list.as_str(),
            ),
            (
                "cargo test --workspace --test api --test other --no-fail-fast -- foo::",
                api_list.as_str(),
            ),
        ] {
            let identified = cargo_identified_failed_tests(command, output).unwrap();
            assert_eq!(identified.tests.len(), 2, "{command}");
            assert_eq!(identified.tests[0].target, "-p web --test api", "{command}");
            assert_eq!(identified.tests[0].name, "foo::one", "{command}");
            assert_eq!(
                cargo_identified_failed_test_targets(command, output),
                Some(vec!["api".into()]),
                "{command}"
            );
            // Plain `cargo_failed_tests` stays plain; filtered commands use `cargo_identified_failed_tests`.
            assert_eq!(cargo_failed_tests(command, output), None, "{command}");
            assert_eq!(cargo_failed_targets(command, output), None, "{command}");
        }
        // Library and binary target selections are identified too.
        let lib_one = failed_block(&["parser::case"], "-p core --lib");
        let bin_one = failed_block(&["cli::help"], "-p core --bin adlc");
        assert_eq!(
            cargo_identified_failed_tests(
                "cargo test --offline -p core --lib -- parser::",
                &lib_one
            )
            .unwrap()
            .tests,
            [FailedTest {
                target: "-p core --lib".into(),
                name: "parser::case".into()
            }]
        );
        assert_eq!(
            cargo_identified_failed_tests("cargo test -p core --bin adlc -- cli::", &bin_one)
                .unwrap()
                .tests,
            [FailedTest {
                target: "-p core --bin adlc".into(),
                name: "cli::help".into()
            }]
        );
        // Filtered commands rebuild a clean single-`--` exact rerun command.
        let api_tests =
            cargo_identified_failed_tests("cargo test --offline -p web --test api -- foo::", &api)
                .unwrap()
                .tests;
        for (command, expected) in [
            (
                "cargo test --offline -p web --test api -- foo::",
                "cargo test --offline -p web --test api -- --exact foo::one foo::two",
            ),
            (
                "cargo +stable test --package=web --test=api foo",
                "cargo +stable test -p web --test api -- --exact foo::one foo::two",
            ),
            (
                "cargo test --workspace --test api --test other --no-fail-fast -- foo::",
                "cargo test --no-fail-fast -p web --test api -- --exact foo::one foo::two",
            ),
        ] {
            assert_eq!(
                cargo_rerun_tests(command, &api_tests),
                expected,
                "{command}"
            );
        }
    }

    #[test]
    fn cargo_fewer_threads_sets_the_thread_count_once() {
        for (command, expected) in [
            ("cargo test", "cargo test -- --test-threads=2"),
            (
                "cargo test -p web ",
                "cargo test -p web -- --test-threads=2",
            ),
            (
                "cargo test -- foo::",
                "cargo test -- foo:: --test-threads=2",
            ),
            // The command already sets the count, or its tail ends libtest's options.
            (
                "cargo test -- --test-threads=8",
                "cargo test -- --test-threads=8",
            ),
            (
                "cargo test -- --test-threads 8",
                "cargo test -- --test-threads 8",
            ),
            ("cargo test -- -- foo", "cargo test -- -- foo"),
            (
                "cargo nextest run --offline -p a",
                "cargo nextest run --offline -p a --test-threads=2",
            ),
            (
                "cargo nextest run --offline -p a -- --exact x",
                "cargo nextest run --offline -p a --test-threads=2 -- --exact x",
            ),
            (
                "cargo nextest run --offline -p a -j 4",
                "cargo nextest run --offline -p a -j 4",
            ),
            (
                "cargo nextest run --offline -p a --test-threads=4",
                "cargo nextest run --offline -p a --test-threads=4",
            ),
        ] {
            assert_eq!(cargo_fewer_threads(command, 2), expected, "{command}");
        }
        assert!(fewer_test_threads() >= 1);
    }

    #[test]
    fn cargo_failed_tests_refuses_what_it_cannot_name() {
        let lib = failed_block(&["tests::free"], "--lib");
        let doc = failed_block(&["src/lib.rs - f (line 3)"], "--doc");
        let no_names =
            "test result: FAILED. 0 passed; 1 failed\nerror: test failed, to rerun pass `--lib`\n";
        let two = format!("{lib}{}", failed_block(&["get"], "--test api"));
        for (command, output) in [
            // A filter, a target or `--` changes what the first run covered.
            ("cargo test slow", lib.clone()),
            ("cargo test --lib", lib.clone()),
            ("cargo test -- --nocapture", lib.clone()),
            ("npm test", lib.clone()),
            // A doc test, or a target without its `failures:` list, has no name to rerun.
            ("cargo test", doc),
            ("cargo test", no_names.to_string()),
            // Fail-fast output must end with the one failed target.
            ("cargo test", format!("{lib}more output\n")),
            ("cargo test", two.clone()),
            // A no-fail-fast run needs its closing list, naming exactly these targets.
            ("cargo test --no-fail-fast", two.clone()),
            (
                "cargo test --no-fail-fast",
                format!("{two}error: 1 target failed:\n    `--lib`\n"),
            ),
            (
                "cargo test --no-fail-fast",
                format!("{two}error: 3 targets failed:\n    `--lib`\n    `--test api`\n"),
            ),
        ] {
            assert_eq!(
                cargo_failed_tests(command, &output),
                None,
                "{command}: {output}"
            );
        }
        // An odd name voids the list.
        let odd = failed_block(&["tests::x`. Reply retry"], "--lib");
        assert_eq!(cargo_failed_tests("cargo test", &odd), None);

        let api = failed_block(&["foo::one", "foo::two"], "-p web --test api");
        let list = format!("{api}error: 1 target failed:\n    `-p web --test api`\n");
        let other = failed_block(&["foo::one"], "-p web --test other");
        for (command, output) in [
            ("cargo test --test other", api.clone()),
            ("cargo test -p other --test api", api.clone()),
            ("cargo test --test api -- bar::", api.clone()),
            ("cargo test --test api -- foo::one --exact", api.clone()),
            ("cargo test --test api -- --nocapture", api.clone()),
            ("cargo test --test api -- --format terse", api.clone()),
            ("cargo test --test api --test", api.clone()),
            ("cargo test --test api --unknown", api.clone()),
            ("cargo test --test api --no-fail-fast", api.clone()),
            (
                "cargo test --test api --no-fail-fast",
                format!("{api}error: 2 targets failed:\n    `-p web --test api`\n"),
            ),
            (
                "cargo test --test api --no-fail-fast",
                format!(
                    "{api}error: 2 targets failed:\n    `-p web --test api`\n    `-p web --test api`\n"
                ),
            ),
            (
                "cargo test --test api",
                format!("noise `-p web --test other`\n{api}"),
            ),
            (
                "cargo test --test api",
                format!("error: 1 target failed:\n    `-p web --test other`\n{api}"),
            ),
            ("cargo test --test api", format!("{other}{api}")),
            (
                "cargo test --test api",
                api.replacen("2 failed", "3 failed", 1),
            ),
            (
                "cargo test --test api",
                api.replacen("    foo::two\n", "", 1),
            ),
            (
                "cargo test --test api --no-fail-fast",
                format!("{list}extra output\n"),
            ),
        ] {
            assert_eq!(
                cargo_identified_failed_tests(command, &output),
                None,
                "{command}: {output}"
            );
            assert_eq!(
                cargo_identified_failed_test_targets(command, &output),
                None,
                "{command}: {output}"
            );
        }
        assert!(test_name("a::b_1"));
        for bad in ["", "a b", "::a", "a::", "a-b"] {
            assert!(!test_name(bad), "{bad}");
        }
    }
}

/// How far a Cargo test command got, read line by line from its whole output. A command
/// that ADLC stops at its time limit leaves no summary of its own, so these counts
/// say where it was.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CargoProgress {
    /// The last test binary that Cargo said it started, as Cargo names it, such as
    /// `tests/report.rs (target/debug/deps/report-0a1b)` or `adlc` for doc tests.
    pub last_started: Option<String>,
    /// The test binaries that Cargo started: its `Running` and `Doc-tests` lines.
    pub started: usize,
    /// The started test binaries that ended, each counted once and never more than
    /// `started`. A binary ends with its own `test result:` line, or when the next one
    /// starts: Cargo runs one test binary at a time.
    pub finished: usize,
    /// A failed test, a failed result line or a failed target appeared.
    pub failed: bool,
    /// The open `running N tests` levels of the started binary that has not ended yet,
    /// or `None` when no binary is open. A test that starts the test binary again as a
    /// child process prints its own `running` and `test result:` lines inside the
    /// parent's output, so only the result line that closes the last level ends it.
    open: Option<usize>,
}

impl CargoProgress {
    /// The most characters of a started binary's name that the progress keeps.
    const NAME_CHARS: usize = 200;

    /// Reads one line of output.
    pub fn line(&mut self, line: &str) {
        let line = crate::mutation::test_report::strip_csi(line.trim_end_matches(['\n', '\r']));
        let trimmed = line.trim();
        let started = trimmed
            .strip_prefix("Running ")
            .or_else(|| trimmed.strip_prefix("Doc-tests "));
        if let Some(name) = started.map(str::trim).filter(|name| !name.is_empty()) {
            if self.open.take().is_some() {
                self.finished += 1;
            }
            self.started += 1;
            self.open = Some(0);
            self.last_started = Some(
                name.chars()
                    .filter(|ch| !ch.is_control())
                    .map(|ch| if ch == '`' { '\'' } else { ch })
                    .take(Self::NAME_CHARS)
                    .collect(),
            );
        } else if let Some(result) = line.strip_prefix("test result: ") {
            self.failed |= result.starts_with("FAILED");
            match self.open {
                // The result line that closes the last open level, or the only result
                // line of a binary that printed no `running` line, ends the binary.
                Some(depth) if depth <= 1 => {
                    self.open = None;
                    self.finished += 1;
                }
                Some(depth) => self.open = Some(depth - 1),
                // A result line before any start line: the output began after the
                // binary started. It counts as one binary that started and ended.
                None if self.started == 0 => {
                    self.started = 1;
                    self.finished = 1;
                }
                None => {}
            }
        } else if Self::running_tests(trimmed) {
            if let Some(depth) = &mut self.open {
                *depth += 1;
            }
        } else if (line.starts_with("test ") && line.ends_with(" ... FAILED"))
            || line.starts_with("error: test failed")
        {
            self.failed = true;
        }
    }

    /// Whether a line is the `running N test(s)` line that opens the tests of a binary.
    fn running_tests(line: &str) -> bool {
        line.strip_prefix("running ")
            .and_then(|rest| rest.split_once(' '))
            .is_some_and(|(count, unit)| {
                !count.is_empty()
                    && count.bytes().all(|byte| byte.is_ascii_digit())
                    && matches!(unit, "test" | "tests")
            })
    }

    /// The progress of a whole output.
    pub fn of(output: &str) -> Self {
        let mut progress = Self::default();
        for line in output.lines() {
            progress.line(line);
        }
        progress
    }

    /// How far a stopped command got, as sentences for the owner.
    pub fn text(&self) -> String {
        let Some(last) = &self.last_started else {
            return "The output named no Cargo test target that started, so ADLC cannot say how far the tests got.".into();
        };
        let failed = if self.failed {
            "a test failed before the stop"
        } else {
            "no failed test was seen before the stop"
        };
        format!(
            "The last test target that started was `{last}`. {} of {} started test targets finished, and {failed}.",
            self.finished, self.started
        )
    }
}

#[cfg(test)]
mod progress_tests {
    use super::CargoProgress;

    #[test]
    fn progress_counts_started_and_finished_binaries_and_sees_a_failure() {
        let output = "   Compiling demo v0.1.0\n     Running unittests src/lib.rs (target/debug/deps/demo-0a1b)\n\nrunning 2 tests\ntest a ... ok\ntest b ... ok\n\ntest result: ok. 2 passed; 0 failed\n\n     Running tests/report.rs (target/debug/deps/report-2c3d)\n\nrunning 1 test\n";
        let progress = CargoProgress::of(output);
        assert_eq!(
            progress,
            CargoProgress {
                last_started: Some("tests/report.rs (target/debug/deps/report-2c3d)".into()),
                started: 2,
                finished: 1,
                failed: false,
                open: Some(1),
            }
        );
        let failed = CargoProgress::of(&format!("{output}test slow ... FAILED\n"));
        assert!(failed.failed);
        let result =
            CargoProgress::of("test result: FAILED. 0 passed; 1 failed\n   Doc-tests demo\n");
        assert_eq!(
            (
                result.finished,
                result.failed,
                result.last_started.as_deref()
            ),
            (1, true, Some("demo"))
        );

        // A unit test that starts the test binary again prints the child's own
        // `running` and `test result:` lines inside the parent target's output.
        let unit = "     Running unittests src/lib.rs (target/debug/deps/demo_core-0a1b)\n\nrunning 939 tests\n";
        let child = "running 1 test\ntest marker::tests::lives_as_long_as_its_guard ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 938 filtered out; finished in 0.03s\n\n";
        let children = child.repeat(5);
        let own = "test result: ok. 939 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 127.57s\n\n";
        let next = "     Running tests/it/main.rs (target/debug/deps/it-2c3d)\n\nrunning 3 tests\n";
        let next_result = "test result: ok. 3 passed; 0 failed\n";
        let docs =
            "   Doc-tests demo_core\n\nrunning 0 tests\n\ntest result: ok. 0 passed; 0 failed\n";
        let failed_child = "running 1 test\ntest marker::tests::lives ... FAILED\n\ntest result: FAILED. 0 passed; 1 failed\n";
        let unit_name = "unittests src/lib.rs (target/debug/deps/demo_core-0a1b)";
        let next_name = "tests/it/main.rs (target/debug/deps/it-2c3d)";
        // (case, output, started, finished, failed, last started)
        let cases: Vec<(&str, String, usize, usize, bool, &str)> = vec![
            (
                "child results before the own result",
                format!("{unit}{children}"),
                1,
                0,
                false,
                unit_name,
            ),
            (
                "child results and the own result",
                format!("{unit}{children}{own}"),
                1,
                1,
                false,
                unit_name,
            ),
            (
                "next target after child results",
                format!("{unit}{children}{own}{next}"),
                2,
                1,
                false,
                next_name,
            ),
            (
                "every target with child results",
                format!("{unit}{children}{own}{next}{next_result}{docs}"),
                3,
                3,
                false,
                "demo_core",
            ),
            (
                "missing result line, next running line",
                format!("{unit}{children}{next}"),
                2,
                1,
                false,
                next_name,
            ),
            (
                "missing result line, next doc-tests line",
                format!("{unit}test a ... ok\n{docs}"),
                2,
                2,
                false,
                "demo_core",
            ),
            (
                "failed child result",
                format!("{unit}{failed_child}"),
                1,
                0,
                true,
                unit_name,
            ),
            (
                "result lines after the target ended",
                format!("{unit}{own}{child}{child}"),
                1,
                1,
                false,
                unit_name,
            ),
        ];
        for (case, output, started, finished, failed, last) in cases {
            let mut progress = CargoProgress::default();
            for line in output.lines() {
                progress.line(line);
                assert!(
                    progress.finished <= progress.started,
                    "{case}: {progress:?} after {line:?}"
                );
            }
            assert_eq!(
                (
                    progress.started,
                    progress.finished,
                    progress.failed,
                    progress.last_started.as_deref()
                ),
                (started, finished, failed, Some(last)),
                "{case}"
            );
        }
    }

    #[test]
    fn progress_keeps_a_started_name_short_and_free_of_backticks_and_colours() {
        let progress = CargoProgress::of("\u{1b}[1m\u{1b}[32m     Running\u{1b}[0m tests/a`b.rs\n");
        assert_eq!(progress.last_started.as_deref(), Some("tests/a'b.rs"));
        let long = format!("     Running tests/{}.rs\n", "x".repeat(500));
        let progress = CargoProgress::of(&long);
        assert_eq!(progress.last_started.unwrap().chars().count(), 200);
        assert_eq!(
            CargoProgress::of("plain output\n"),
            CargoProgress::default()
        );
    }
}
