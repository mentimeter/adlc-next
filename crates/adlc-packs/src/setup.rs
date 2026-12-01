use crate::{
    ErrorKind, PackError, command,
    manifest::{self, Pack},
};
use std::{collections::BTreeMap, fs, io::Read, path::Path, time::Duration};

/// `folder` is the repository-relative folder where the tools belong; `""` is the root.
fn error(
    pack: Option<&Pack>,
    message: String,
    static_check: bool,
    folder: Option<&str>,
) -> PackError {
    let mut next = "To fix setup, install the missing tools.".to_owned();
    match folder {
        Some("") => next.push_str(" Install them in the repository root folder."),
        Some(folder) => next.push_str(&format!(" Install them in the `{folder}` folder.")),
        None => {}
    }
    if let Some(pack) = pack {
        if let Some(setup) = &pack.setup {
            next.push(' ');
            next.push_str(&setup.fix);
        }
        next.push_str(&format!(
            " See `packs/{}/README.md` (pack READMEs are at packs/<id>/README.md in the adlc repository).",
            pack.id
        ));
    }
    if static_check {
        next.push_str(
            " Or replace the command under staticChecks in .adlc/config.json before restarting the run.",
        );
    }
    next.push_str(" If you cannot install the tools, tell the owner. Otherwise call done.");
    let mut error = PackError::new(message, next).with_cause("setup");
    error.kind = ErrorKind::Setup;
    error
}

pub(crate) fn preflight(
    top: &Path,
    pack: &Pack,
    label: &str,
    command: &str,
    static_check: bool,
    limits: &command::Limits,
) -> Result<(), PackError> {
    let Some(setup) = &pack.setup else {
        return Ok(());
    };
    let words = command::words(command);
    for tool in &setup.tools {
        if words.iter().any(|word| {
            let word = word.replace('\\', "/");
            word.strip_prefix("./").unwrap_or(&word) == tool
        }) && !top.join(tool).is_file()
        {
            let mut message = format!("{label} needs `{tool}`, which is missing.");
            if let Some((dir, _)) = tool.split_once('/')
                && !top.join(dir).exists()
            {
                message.push_str(&format!(" The `{dir}` directory is missing entirely."));
            }
            crate::trace::command(limits, Duration::ZERO, None);
            return Err(error(Some(pack), message, static_check, Some("")));
        }
    }
    Ok(())
}

/// One `syntaxCheck` run: the repository-relative folder it starts in (`""` is the
/// root) and its files, relative to that folder.
#[derive(Debug, PartialEq)]
pub(crate) struct SyntaxRun {
    pub dir: String,
    pub files: Vec<String>,
}

fn join(dir: &str, path: &str) -> String {
    if dir.is_empty() {
        path.to_owned()
    } else {
        format!("{dir}/{path}")
    }
}

/// Whether `folder` is a real folder inside the repository, not a link out of it.
/// A run never starts outside the repository.
fn inside(top: &Path, folder: &str) -> bool {
    if folder.is_empty() {
        return true;
    }
    match (top.canonicalize(), top.join(folder).canonicalize()) {
        (Ok(top), Ok(folder)) => folder.starts_with(&top) && folder != top,
        _ => false,
    }
}

/// The folders from the nearest package of `file` up to the root, nearest first.
/// The nearest package is the nearest folder that holds `package_file`; without
/// one, it is the root.
fn package_folders(top: &Path, package_file: &str, file: &str) -> Vec<String> {
    let mut folders: Vec<String> = Vec::new();
    let mut dir = file;
    while let Some((parent, _)) = dir.rsplit_once('/') {
        folders.push(parent.to_owned());
        dir = parent;
    }
    folders.push(String::new());
    let nearest = folders
        .iter()
        .position(|folder| top.join(join(folder, package_file)).is_file())
        .unwrap_or(folders.len() - 1);
    folders.split_off(nearest)
}

/// Plan the `syntaxCheck` runs for `files`. Without `setup.packageFile`, or
/// when the command names no setup tool, one run starts at the root after the
/// root preflight. Otherwise each file runs in the nearest folder, from its
/// nearest package up to the root, that holds every tool the command names.
/// When no such folder exists, the core refuses as `setup` and names the
/// nearest package.
pub(crate) fn syntax_runs(
    top: &Path,
    pack: &Pack,
    label: &str,
    command: &str,
    files: &[String],
    limits: &command::Limits,
) -> Result<Vec<SyntaxRun>, PackError> {
    let words = command::words(command);
    let named: Vec<&String> = pack
        .setup
        .iter()
        .flat_map(|setup| &setup.tools)
        .filter(|tool| {
            words.iter().any(|word| {
                let word = word.replace('\\', "/");
                word.strip_prefix("./").unwrap_or(&word) == tool.as_str()
            })
        })
        .collect();
    let package_file = pack
        .setup
        .as_ref()
        .and_then(|setup| setup.package_file.as_deref());
    let (Some(package_file), false, false) = (package_file, named.is_empty(), files.is_empty())
    else {
        preflight(top, pack, label, command, false, limits)?;
        return Ok(vec![SyntaxRun {
            dir: String::new(),
            files: files.to_vec(),
        }]);
    };
    let mut runs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for file in files {
        let folders = package_folders(top, package_file, file);
        let Some(dir) = folders.iter().find(|folder| {
            inside(top, folder)
                && named
                    .iter()
                    .all(|tool| top.join(join(folder, tool)).is_file())
        }) else {
            let nearest = &folders[0];
            let tool = named
                .iter()
                .find(|tool| !top.join(join(nearest, tool)).is_file())
                .unwrap_or(&named[0]);
            let place = if nearest.is_empty() {
                "the repository root".to_owned()
            } else {
                format!("`{nearest}`")
            };
            let mut message = format!(
                "{label} needs `{tool}` for `{file}`, which is missing. The nearest package of `{file}` is {place}, and no folder from there up to the root holds the tool."
            );
            if let Some((first, _)) = tool.split_once('/')
                && !top.join(join(nearest, first)).exists()
            {
                message.push_str(&format!(
                    " The `{}` directory is missing entirely.",
                    join(nearest, first)
                ));
            }
            crate::trace::command(limits, Duration::ZERO, None);
            return Err(error(Some(pack), message, false, Some(nearest)));
        };
        let relative = if dir.is_empty() {
            file.clone()
        } else {
            file[dir.len() + 1..].to_owned()
        };
        runs.entry(dir.clone()).or_default().push(relative);
    }
    Ok(runs
        .into_iter()
        .map(|(dir, files)| SyntaxRun { dir, files })
        .collect())
}

pub(crate) fn program(
    error_from_command: PackError,
    pack: Option<&Pack>,
    label: &str,
    static_check: bool,
) -> PackError {
    if error_from_command.kind == ErrorKind::ProgramUnavailable {
        error(
            pack,
            format!("{label}: {}", error_from_command.message),
            static_check,
            None,
        )
    } else {
        error_from_command
    }
}

fn quoted_path(text: &str) -> Option<&str> {
    let start = text.find(['\'', '"'])?;
    let quote = text.as_bytes()[start] as char;
    let (path, _) = text[start + 1..].split_once(quote)?;
    (!path.is_empty()).then_some(path)
}

fn log_text(limits: &command::Limits) -> Option<String> {
    let log = limits.log.as_ref()?;
    if !fs::symlink_metadata(log).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(log)
        .ok()?
        .take(command::LOG_BYTES as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The first line of the test output that starts with [`crate::FIXTURE_NOT_RUN`].
pub(crate) fn fixture_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim_start)
        .find(|line| line.starts_with(crate::FIXTURE_NOT_RUN))
        .map(|line| line.chars().take(400).collect())
}

/// Refuse a failing test run whose fixture says that it did not run. This only refuses.
pub(crate) fn fixture_not_run(
    ran: &command::Ran,
    limits: &command::Limits,
    label: &str,
) -> Result<(), PackError> {
    if ran.passed() {
        return Ok(());
    }
    match fixture_line(&ran.tail).or_else(|| fixture_line(&log_text(limits)?)) {
        Some(line) => Err(fixture_error(label, &line)),
        None => Ok(()),
    }
}

pub(crate) fn fixture_error(label: &str, line: &str) -> PackError {
    PackError::new(
        format!(
            "{label} failed because a test fixture did not run, not because behaviour is missing: {line}"
        ),
        "Fix the fixture so the test runs, and let it fail only for the missing behaviour. Commit only the test files, then call done.",
    )
    .with_cause("fixture-not-run")
}

pub(crate) fn failed_output(
    top: &Path,
    ran: &command::Ran,
    limits: &command::Limits,
    label: &str,
    static_check: bool,
) -> Result<(), PackError> {
    if ran.passed() {
        return Ok(());
    }
    let packs = manifest::builtin()?;
    let find = |text: &str| {
        text.lines().find_map(|line| {
            packs.iter().find_map(|pack| {
                let setup = pack.setup.as_ref()?;
                setup.missing.iter().find_map(|marker| {
                    let (_, after_marker) = line.split_once(marker)?;
                    let path_line = line.replace('\\', "/");
                    let path = quoted_path(after_marker);
                    setup.tools.iter().find_map(|tool| {
                        (path_line.contains(tool.as_str())
                            && matches!(top.join(path.unwrap_or(tool)).try_exists(), Ok(false)))
                        .then_some((pack, tool))
                    })
                })
            })
        })
    };
    let matched = find(&ran.tail).or_else(|| find(&log_text(limits)?));
    match matched {
        Some((pack, tool)) => Err(error(
            Some(pack),
            format!("{label} reported a missing tool: `{tool}`."),
            static_check,
            None,
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests;
