//! The test commands of the mutants when a change has `test.scopes` (contract §11, "Scoped
//! test commands"). Every mutant of a file in a selected scope runs that scope's command,
//! with one baseline per scope command. A file that gets no scope command runs
//! `test.command`, and the result and the summary say why.
use super::test_report;
use crate::PackError;
use crate::config::SelectedTest;
use crate::manifest::Pack;
use adlc_mutator::Mutant;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Instant;

/// The test commands of the mutants.
pub(crate) struct Choice {
    /// The selected command: `test.command` unless one command covers the change.
    pub command: String,
    /// Why `test.command` runs, or `null`. A change with several scopes sets it only in
    /// [`prepare`], for the files that get no scope command. With `broadTests: "ci"`, the
    /// choice for the preview names the uncovered code files before mutants are generated.
    pub fallback: Value,
    /// The selected scope commands with their paths, in run order, when there are several,
    /// or when rule 8 ran `test.command` for uncovered files.
    pub scopes: Vec<(String, Vec<String>)>,
}

/// The changed files that mutation can mutate: each exists, a pack owns it, its owner does
/// not call it a test, and it is not test support.
pub(crate) fn uncovered_code(top: &Path, packs: &[Pack], files: &[String]) -> Vec<String> {
    files
        .iter()
        .filter(|file| {
            let file = file.as_str();
            top.join(file).is_file()
                && !adlc_signals::test_support(file)
                && packs
                    .iter()
                    .find(|pack| pack.owns(file))
                    .is_some_and(|pack| !pack.is_test(file))
        })
        .cloned()
        .collect()
}

/// The commands that run the mutants. `ci` is true when `test.broadTests` is `"ci"`.
/// `full` reads `test.command`.
pub(crate) fn choose(
    selected: SelectedTest,
    ci: bool,
    full: impl FnOnce() -> Result<String, PackError>,
) -> Result<Choice, PackError> {
    let runs = selected.runs();
    if runs.len() > 1 {
        let scopes = runs
            .into_iter()
            .map(|(command, paths)| {
                let paths = paths.unwrap_or_default().into_iter().map(str::to_owned);
                (command.to_owned(), paths.collect())
            })
            .collect();
        return Ok(Choice {
            command: full()?,
            fallback: Value::Null,
            scopes,
        });
    }
    // A derived related-test command lists files, not a scope. Mutation runs test.command
    // instead and applies its own per-file related runner, so this is no fallback.
    if selected.derived && crate::scope_derive::is_affected_command(&selected.command) {
        return Ok(Choice {
            command: full()?,
            fallback: Value::Null,
            scopes: Vec::new(),
        });
    }
    // Rule 8 runs test.command for uncovered files. Each other file runs the mutants of its
    // entry when every uncovered file is inert, or when CI runs the broad tests. A derived
    // related-test command is no scope: mutation applies its own related tests per file.
    if !selected.partial.is_empty() && (ci || crate::scope_derive::all_inert(&selected.uncovered)) {
        let mut scopes: Vec<(String, Vec<String>)> = Vec::new();
        for scope in &selected.partial {
            if scope.derived && crate::scope_derive::is_affected_command(&scope.command) {
                continue;
            }
            match scopes
                .iter_mut()
                .find(|(command, _)| *command == scope.command)
            {
                Some((_, paths)) => paths.extend(scope.paths.iter().cloned()),
                None => scopes.push((scope.command.clone(), scope.paths.clone())),
            }
        }
        if !scopes.is_empty() || crate::scope_derive::all_inert(&selected.uncovered) {
            return Ok(Choice {
                command: selected.command,
                fallback: Value::Null,
                scopes,
            });
        }
    }
    let fallback = if selected.uncovered.is_empty() {
        Value::Null
    } else {
        json!({"reason":"uncovered","files":selected.uncovered})
    };
    Ok(Choice {
        command: selected.command,
        fallback,
        scopes: Vec::new(),
    })
}

/// What [`prepare`] reads and writes.
pub(crate) struct Prepare<'a> {
    pub top: &'a Path,
    pub packs: &'a [Pack],
    pub key: &'a str,
    pub deadline: Instant,
    /// The baseline record of each command, shared with the related commands.
    pub records: &'a mut Map<String, Value>,
    /// The command of each file whose mutants do not run the selected command.
    pub related: &'a mut BTreeMap<String, String>,
}

/// Gives each pending file in a selected scope that scope's command, unless the file already
/// has a related command. Each scope command runs one baseline under `key`; only a passing
/// one gives the command to its files. Returns the fallback record for the files that run
/// `test.command`.
pub(crate) fn prepare(
    choice: &Choice,
    mutants: &[Mutant],
    to: Prepare<'_>,
    mut verify: impl FnMut() -> Result<(), PackError>,
) -> Result<Value, PackError> {
    if choice.scopes.is_empty() {
        return Ok(choice.fallback.clone());
    }
    let in_scope = |file: &str| {
        choice
            .scopes
            .iter()
            .any(|(_, paths)| adlc_paths::glob::any_match(paths, file))
    };
    let mut unscoped: BTreeSet<String> = BTreeSet::new();
    let mut failed: BTreeSet<String> = BTreeSet::new();
    // A file whose mutants an earlier call decided with `test.command` stays a fallback.
    let left: BTreeSet<String> = mutants
        .iter()
        .filter(|mutant| {
            mutant.outcome != "pending"
                && mutant.tests == Some(adlc_mutator::TestSelection::Selected)
                && mutant.command.as_deref() == Some(choice.command.as_str())
        })
        .map(|mutant| mutant.file.clone())
        .collect();
    for file in left {
        if in_scope(&file) {
            failed.insert(file);
        } else {
            unscoped.insert(file);
        }
    }
    let files = mutants
        .iter()
        .filter(|mutant| mutant.outcome == "pending")
        .map(|mutant| mutant.file.as_str())
        .collect::<BTreeSet<_>>();
    for file in files {
        if to.related.contains_key(file) {
            continue;
        }
        let Some((command, _)) = choice
            .scopes
            .iter()
            .find(|(_, paths)| adlc_paths::glob::any_match(paths, file))
        else {
            unscoped.insert(file.to_owned());
            continue;
        };
        // An earlier call, or another file of the same scope, may have run this baseline.
        if !to.records.contains_key(command) {
            let time = super::time_left(to.deadline);
            if time.is_zero() {
                failed.insert(file.to_owned());
                continue;
            }
            let stop = to
                .packs
                .iter()
                .find(|pack| pack.owns(file))
                .and_then(|pack| super::stop_at(std::slice::from_ref(pack), command));
            let started = adlc_base::clock::now();
            let ran = crate::trace::without_causes(|| {
                super::run_baseline_tests(to.top, command, time, stop)
            })
            .ok();
            let ms = adlc_base::clock::since(started).as_millis();
            verify()?;
            let passed = ran.as_ref().is_some_and(|(ran, _)| ran.passed());
            let mut record = json!({"baselineMs":ms,"passed":passed,"scope":true});
            // Only a passing run vouches for this key and exact command.
            if let Some((ran, names)) = ran.filter(|_| passed) {
                record["key"] = json!(to.key);
                record["command"] = json!(command);
                if let Some(files) = test_report::executed_files(&ran.tail) {
                    record["testFiles"] = json!(files);
                }
                if let Some(names) = names {
                    record["passedTests"] = json!(names);
                }
            }
            to.records.insert(command.clone(), record);
        }
        if to
            .records
            .get(command)
            .is_some_and(|record| super::related::passed(record, to.key, command))
        {
            to.related.insert(file.to_owned(), command.clone());
        } else {
            failed.insert(file.to_owned());
        }
    }
    Ok(if unscoped.is_empty() && failed.is_empty() {
        Value::Null
    } else if unscoped.is_empty() {
        json!({"reason":"scope-baseline","files":failed})
    } else {
        let mut fallback = json!({"reason":"uncovered","files":unscoped,"scoped":true});
        if !failed.is_empty() {
            fallback["scopeBaseline"] = json!(failed);
        }
        fallback
    })
}

/// The line that says why mutants run `test.command`. Empty without a fallback.
pub(crate) fn summary(result: &Value) -> String {
    let fallback = &result["testCommandFallback"];
    let command = result["testCommand"].as_str().unwrap_or_default();
    let line = match fallback["reason"].as_str() {
        Some("uncovered") if fallback["scoped"] == true => {
            let mut line = format!(
                "the mutants of {} run test.command (`{command}`), the whole suite, because no test.scopes entry covers them",
                names(&fallback["files"])
            );
            if let Some(failed) = fallback
                .get("scopeBaseline")
                .filter(|files| files.as_array().is_some_and(|files| !files.is_empty()))
            {
                line.push_str(&format!(
                    "; also the mutants of {} run test.command (`{command}`), the whole suite, because the baseline of their test.scopes command did not pass in time",
                    names(failed)
                ));
            }
            line
        }
        Some("uncovered") => format!(
            "every mutant runs test.command (`{command}`), the whole suite, because no test.scopes entry covers {}",
            names(&fallback["files"])
        ),
        Some("scope-baseline") => format!(
            "the mutants of {} run test.command (`{command}`), the whole suite, because the baseline of their test.scopes command did not pass in time",
            names(&fallback["files"])
        ),
        _ => return String::new(),
    };
    format!("\ntest command fallback: {line}.")
}

/// Prints the fallback before any mutant runs, so a long whole-suite run is never silent.
pub(crate) fn notice(command: &str, fallback: &Value) {
    let line = summary(&json!({"testCommand":command,"testCommandFallback":fallback}));
    if !line.is_empty() {
        eprintln!("{}", line.trim_start());
    }
}

fn names(list: &Value) -> String {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// What doctor reports about the scopes of mutation (contract §7.1, "Mutation scopes").
#[derive(Debug, PartialEq, Eq)]
pub enum ScopeCover {
    /// The config has no `test.scopes`.
    NoScopes,
    /// Every tracked code file of a pack and every tracked test data file is in a scope.
    Covered { scopes: usize },
    /// The tracked code files of a pack and the tracked test data files that no scope
    /// covers, sorted.
    Uncovered {
        scopes: usize,
        files: Vec<String>,
        data_files: Vec<String>,
    },
}

/// Which tracked code files of the built-in packs and tracked test data files of
/// `test.dataFiles` no `test.scopes` entry of the working-tree config covers. A change to a
/// code file runs every mutant with `test.command`; a change to a data file runs `test.command`.
/// When `test.command` limits itself to the change, a workspace package with a test script
/// is covered by the package command that mutation derives.
pub fn scope_cover(top: &Path) -> Result<ScopeCover, PackError> {
    let scopes = crate::config::test_scope_paths(top, crate::config::At::Worktree)?;
    if scopes.is_empty() {
        return Ok(ScopeCover::NoScopes);
    }
    let ci_only_paths = crate::config::test_ci_only_paths(top, crate::config::At::Worktree)?;
    let text = match adlc_paths::config::read_regular_to_string(&top.join(".adlc/config.json")) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(PackError::new(
                format!(".adlc/config.json: Cannot read the file: {error}."),
                "Make .adlc/config.json readable, then run doctor again.",
            ));
        }
    };
    let data = crate::test_data::TestData::from_config(text.as_deref())?;
    let packs = crate::manifest::builtin()?;
    let out = crate::changes::git(top, &["ls-files", "-z"])?;
    if !out.status.success() {
        return Err(PackError::new(
            format!(
                "Cannot list the tracked files: {}",
                crate::changes::git_stopped(&out)
            ),
            "Run doctor inside a Git checkout that git ls-files can read.",
        ));
    }
    // When `test.command` limits itself to the change, mutation derives the workspace
    // sub-package scopes for packages with a test script (contract §7.1, "Mutation scopes").
    let derived_paths: Vec<Vec<String>> =
        match crate::config::test_command(top, crate::config::At::Worktree)? {
            Some(command) if crate::auto_selection::limits_to_changes(top, None, &command) => {
                crate::scope_derive::propose_scopes_for_command(top, None, Some(&command))
                    .scopes
                    .into_iter()
                    .map(|scope| scope.paths)
                    .collect()
            }
            _ => Vec::new(),
        };
    let covered = |path: &str| {
        scopes
            .iter()
            .any(|paths| adlc_paths::glob::any_match(paths, path))
            || derived_paths
                .iter()
                .any(|paths| adlc_paths::glob::any_match(paths, path))
    };
    let ci_only = |path: &str| {
        adlc_paths::glob::any_match(&ci_only_paths, path)
            && !crate::test_data::is_test_or_data(packs, &data, path)
    };
    let tracked: Vec<&str> = out
        .stdout
        .split(|byte| *byte == 0)
        .filter_map(|path| std::str::from_utf8(path).ok())
        .filter(|path| !path.is_empty() && !adlc_signals::ignored(path))
        .collect();
    let files = tracked
        .iter()
        .filter(|path| {
            packs.iter().any(|pack| pack.owns(path))
                && !packs.iter().any(|pack| pack.is_test(path))
                && !covered(path)
                && !ci_only(path)
        })
        .map(|path| (*path).to_owned())
        .collect::<BTreeSet<_>>();
    let data_files = tracked
        .iter()
        .filter(|path| data.covers(path) && !covered(path) && !ci_only(path))
        .map(|path| (*path).to_owned())
        .collect::<BTreeSet<_>>();
    Ok(if files.is_empty() && data_files.is_empty() {
        ScopeCover::Covered {
            scopes: scopes.len(),
        }
    } else {
        ScopeCover::Uncovered {
            scopes: scopes.len(),
            files: files.into_iter().collect(),
            data_files: data_files.into_iter().collect(),
        }
    })
}
