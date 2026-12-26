use crate::{
    ErrorKind, PackError, command,
    manifest::{self, Pack},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::Path,
    sync::Mutex,
    time::Duration,
};

/// The most bytes of a package file that the core reads for `setup.bins`.
const MANIFEST_BYTES: u64 = 1024 * 1024;

/// The notices for the tools that `setup.bins` found since the last [`take_bin_notices`].
static FOUND: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// The notices that name each tool that `setup.bins` found under another file name, since
/// the last call. The core adds them to its reply.
pub fn take_bin_notices() -> Vec<String> {
    FOUND
        .lock()
        .map(|mut found| std::mem::take(&mut *found).into_iter().collect())
        .unwrap_or_default()
}

/// The file that runs `tool` in the repository-relative `folder` (`""` is the root), relative
/// to that folder: `tool` itself when it is a file, or else the file that a `setup.bins`
/// entry finds (contract §11, "Tool setup"). `Err` holds why the `bin` field gives no file,
/// or is empty when no entry is for `tool`.
pub fn tool_file(
    top: &Path,
    folder: &str,
    setup: &manifest::Setup,
    tool: &str,
) -> Result<String, String> {
    if top.join(join(folder, tool)).is_file() {
        return Ok(tool.to_owned());
    }
    let Some(bin) = setup.bins.iter().find(|bin| bin.tool == tool) else {
        return Err(String::new());
    };
    let manifest_path = join(folder, &bin.manifest);
    let package = bin
        .manifest
        .rsplit_once('/')
        .map_or("", |(package, _)| package);
    let refuse = |why: String| Err(format!("The `bin` field of `{manifest_path}` {why}"));
    let Ok(file) = fs::File::open(top.join(&manifest_path)) else {
        return Err(format!("`{manifest_path}` is missing."));
    };
    let mut bytes = Vec::new();
    if file
        .take(MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MANIFEST_BYTES
    {
        return Err(format!("`{manifest_path}` cannot be read."));
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Err(format!("`{manifest_path}` is not valid JSON."));
    };
    // A string `bin` is the one entry of the package, named after it without its scope.
    let entries: Vec<(String, &str)> = match &value["bin"] {
        serde_json::Value::String(path) => {
            let name = value["name"].as_str().unwrap_or_default();
            let name = name.rsplit('/').next().unwrap_or_default();
            vec![(name.to_owned(), path.as_str())]
        }
        serde_json::Value::Object(map) => map
            .iter()
            .filter_map(|(name, path)| Some((name.clone(), path.as_str()?)))
            .collect(),
        _ => return refuse("is missing.".into()),
    };
    let path = match entries.iter().find(|(name, _)| *name == bin.name) {
        Some((_, path)) => *path,
        None => {
            let starts: Vec<&(String, &str)> = entries
                .iter()
                .filter(|(name, _)| name.starts_with(&bin.name))
                .collect();
            match starts.as_slice() {
                [(_, path)] => *path,
                [] => {
                    return refuse(format!(
                        "has no entry named `{}` or starting with it.",
                        bin.name
                    ));
                }
                many => {
                    let names: Vec<&str> = many.iter().map(|(name, _)| name.as_str()).collect();
                    return refuse(format!(
                        "has more than one entry starting with `{}`: {}.",
                        bin.name,
                        names.join(", ")
                    ));
                }
            }
        }
    };
    let relative = path.strip_prefix("./").unwrap_or(path);
    if relative.is_empty()
        || relative.starts_with('/')
        || relative.contains(['\\', ':', '\'', '"'])
        || relative.contains(char::is_whitespace)
        || relative
            .split('/')
            .any(|part| matches!(part, "" | "." | ".."))
    {
        return refuse(format!(
            "names `{path}`, which is not a relative path inside the package."
        ));
    }
    let found = join(package, relative);
    let disk = top.join(join(folder, &found));
    let package_dir = top.join(join(folder, package));
    let regular = fs::symlink_metadata(&disk).is_ok_and(|meta| meta.is_file());
    let inside = match (disk.canonicalize(), package_dir.canonicalize()) {
        (Ok(file), Ok(dir)) => file.starts_with(dir),
        _ => false,
    };
    if !regular || !inside {
        return refuse(format!(
            "names `{path}`, which is not a regular file inside the package."
        ));
    }
    let shown = join(folder, &found);
    if let Ok(mut notices) = FOUND.lock() {
        notices.insert(format!(
            "The core runs `{shown}` for the missing `{}`, because the `bin` field of `{manifest_path}` names it.",
            join(folder, tool)
        ));
    }
    Ok(found)
}

/// `command` as it runs in `dir`: each missing tool that it names is replaced by the file
/// that `setup.bins` finds there. A tool with no file stays as it is, so the command fails
/// as it would without `setup.bins`.
pub(crate) fn resolved(dir: &Path, pack: &Pack, command: &str) -> String {
    let Some(setup) = &pack.setup else {
        return command.to_owned();
    };
    let words = command::words(command);
    let mut out = command.to_owned();
    for tool in &setup.tools {
        let named = words.iter().any(|word| {
            let word = word.replace('\\', "/");
            word.strip_prefix("./").unwrap_or(&word) == tool
        });
        if named && let Ok(file) = tool_file(dir, "", setup, tool) {
            out = replace_word(&out, tool, &file);
        }
    }
    out
}

/// `command` with each word that is `from`, with or without `./`, replaced by `to`.
fn replace_word(command: &str, from: &str, to: &str) -> String {
    let mut out = String::with_capacity(command.len());
    let mut rest = command;
    loop {
        let space = rest.len() - rest.trim_start().len();
        out.push_str(&rest[..space]);
        rest = &rest[space..];
        if rest.is_empty() {
            return out;
        }
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let word = &rest[..end];
        let bare = word.replace('\\', "/");
        if bare.strip_prefix("./").unwrap_or(&bare) == from {
            out.push_str(to);
        } else {
            out.push_str(word);
        }
        rest = &rest[end..];
    }
}

/// `folder` is the repository-relative folder where the tools belong; `""` is the root.
fn error(
    pack: Option<&Pack>,
    message: String,
    static_check: bool,
    folder: Option<&str>,
) -> PackError {
    error_with(pack, message, static_check, folder, None)
}

/// [`error`] with a local fix to try first, such as a copy of a tool that the package ships
/// under another name.
fn error_with(
    pack: Option<&Pack>,
    message: String,
    static_check: bool,
    folder: Option<&str>,
    workaround: Option<String>,
) -> PackError {
    let mut next = "To fix setup, install the missing tools.".to_owned();
    match folder {
        Some("") => next.push_str(" Install them in the repository root folder."),
        Some(folder) => next.push_str(&format!(" Install them in the `{folder}` folder.")),
        None => {}
    }
    if let Some(workaround) = workaround {
        next.push(' ');
        next.push_str(&workaround);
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
    next.push_str(" Try each fix that the step allows before you report a blocker. A fix to local, untracked tool setup, such as installed packages, links or caches, is allowed. A change to a tracked file outside the step's write list is not. If no fix works, call done with a blocker report for the owner in `reason` that says what you tried. Otherwise call done.");
    let mut error = PackError::new(message, next).with_cause("setup");
    error.kind = ErrorKind::Setup;
    error
}

/// The fix for a missing `tool` in `folder` when its package ships the tool under another
/// name that starts with the same name, such as `bin/fmt2` for `bin/fmt`. It names both files
/// and the copy that makes the check run.
fn other_name(top: &Path, folder: &str, tool: &str) -> Option<String> {
    let (dir, name) = tool.rsplit_once('/')?;
    let mut found: Vec<String> = fs::read_dir(top.join(join(folder, dir)))
        .ok()?
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|other| other.len() > name.len() && other.starts_with(name))
        .collect();
    found.sort();
    let other = found.first()?;
    let place = if folder.is_empty() {
        "the repository root folder".to_owned()
    } else {
        format!("the `{folder}` folder")
    };
    Some(format!(
        "The package ships `{dir}/{other}` but not `{tool}`. Try this first: in {place}, run `cp {dir}/{other} {tool}`, or link it with `ln -s {other} {tool}`, then call done."
    ))
}

/// `command` as it runs at the repository root: each missing tool that it names is replaced
/// by the file that `setup.bins` finds. Refuses as `setup` when a named tool has no file.
pub(crate) fn preflight(
    top: &Path,
    pack: &Pack,
    label: &str,
    command: &str,
    static_check: bool,
    limits: &command::Limits,
) -> Result<String, PackError> {
    let Some(setup) = &pack.setup else {
        return Ok(command.to_owned());
    };
    let words = command::words(command);
    let mut resolved = command.to_owned();
    for tool in &setup.tools {
        if !words.iter().any(|word| {
            let word = word.replace('\\', "/");
            word.strip_prefix("./").unwrap_or(&word) == tool
        }) {
            continue;
        }
        match tool_file(top, "", setup, tool) {
            Ok(file) => resolved = replace_word(&resolved, tool, &file),
            Err(why) => {
                let mut message = format!("{label} needs `{tool}`, which is missing.");
                if let Some((dir, _)) = tool.split_once('/')
                    && !top.join(dir).exists()
                {
                    message.push_str(&format!(" The `{dir}` directory is missing entirely."));
                }
                if !why.is_empty() {
                    message.push(' ');
                    message.push_str(&why);
                }
                crate::trace::command(limits, Duration::ZERO, None);
                return Err(error_with(
                    Some(pack),
                    message,
                    static_check,
                    Some(""),
                    other_name(top, "", tool),
                ));
            }
        }
    }
    Ok(resolved)
}

/// The folders below the repository root that hold `package_file`, sorted, as
/// repository-relative paths with `/`. The scan skips hidden folders and any folder named
/// `skip` (the pack's installed dependencies), follows no link, and stops at depth 4 and at
/// 2,000 folders.
pub fn nested_package_folders(top: &Path, package_file: &str, skip: Option<&str>) -> Vec<String> {
    const DEPTH: usize = 4;
    const VISITS: usize = 2000;
    let mut found = Vec::new();
    let mut pending = vec![(String::new(), 0usize)];
    let mut visited = 0;
    while let Some((folder, depth)) = pending.pop() {
        let Ok(entries) = fs::read_dir(top.join(&folder)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if !kind.is_dir()
                || name.starts_with('.')
                || skip == Some(name.as_str())
                || depth >= DEPTH
                || visited >= VISITS
            {
                continue;
            }
            visited += 1;
            let path = join(&folder, &name);
            if entry.path().join(package_file).is_file() {
                found.push(path.clone());
            }
            pending.push((path, depth + 1));
        }
    }
    found.sort();
    found
}

/// One `syntaxCheck` run: the repository-relative folder it starts in (`""` is the
/// root) and its files, relative to that folder.
#[derive(Debug, PartialEq)]
pub(crate) struct SyntaxRun {
    pub dir: String,
    pub files: Vec<String>,
    /// The command for this folder, with each missing tool replaced by the file that
    /// `setup.bins` finds.
    pub command: String,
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
    static_check: bool,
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
    let (Some(setup), Some(package_file), false, false) = (
        pack.setup.as_ref(),
        package_file,
        named.is_empty(),
        files.is_empty(),
    ) else {
        let command = preflight(top, pack, label, command, static_check, limits)?;
        return Ok(vec![SyntaxRun {
            dir: String::new(),
            files: files.to_vec(),
            command,
        }]);
    };
    // The command for a folder that holds every named tool, or `None`.
    let command_in = |folder: &str| -> Option<String> {
        let mut resolved = command.to_owned();
        for tool in &named {
            let file = tool_file(top, folder, setup, tool).ok()?;
            resolved = replace_word(&resolved, tool, &file);
        }
        Some(resolved)
    };
    let mut runs: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    for file in files {
        let folders = package_folders(top, package_file, file);
        let Some((dir, resolved)) = folders
            .iter()
            .filter(|folder| inside(top, folder))
            .find_map(|folder| Some((folder, command_in(folder)?)))
        else {
            let nearest = &folders[0];
            let (tool, why) = named
                .iter()
                .find_map(|tool| {
                    tool_file(top, nearest, setup, tool)
                        .err()
                        .map(|why| (*tool, why))
                })
                .unwrap_or((named[0], String::new()));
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
            if !why.is_empty() {
                message.push(' ');
                message.push_str(&why);
            }
            crate::trace::command(limits, Duration::ZERO, None);
            return Err(error_with(
                Some(pack),
                message,
                static_check,
                Some(nearest),
                other_name(top, nearest, tool),
            ));
        };
        let relative = if dir.is_empty() {
            file.clone()
        } else {
            file[dir.len() + 1..].to_owned()
        };
        runs.entry(dir.clone())
            .or_insert_with(|| (resolved, Vec::new()))
            .1
            .push(relative);
    }
    Ok(runs
        .into_iter()
        .map(|(dir, (command, files))| SyntaxRun {
            dir,
            files,
            command,
        })
        .collect())
}

/// Run a shipped `command` once for each folder that `syntax_runs` plans, and stop at the
/// first run that does not pass. `static_check` says which refusal text a missing tool gets.
/// The runs share `limits.timeout`.
pub(crate) fn run_planned(
    top: &Path,
    pack: &Pack,
    label: &str,
    command: &str,
    files: &[String],
    static_check: bool,
    limits: &command::Limits,
) -> Result<command::Ran, PackError> {
    let started = adlc_base::clock::now();
    let mut ran = None;
    for run in syntax_runs(top, pack, label, command, files, static_check, limits)? {
        let left = limits
            .timeout
            .saturating_sub(adlc_base::clock::since(started));
        if ran.is_some() && left.is_zero() {
            return Ok(command::Ran {
                exit: command::Exit::TimedOut,
                tail: String::new(),
                took: adlc_base::clock::since(started),
                stderr: None,
                late_output: false,
            });
        }
        let limits = command::Limits {
            kind: limits.kind,
            id: limits.id.clone(),
            timeout: left,
            tail_bytes: limits.tail_bytes,
            log: limits.log.clone(),
            git_config: limits.git_config,
        };
        let next = command::run_args(&top.join(&run.dir), &run.command, &run.files, &limits)
            .map_err(|error| program(error, Some(pack), label, static_check))?;
        if !next.passed() {
            return Ok(next);
        }
        ran = Some(next);
    }
    Ok(ran.expect("syntax_runs plans at least one run"))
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

/// The longest list of timed-out test names that a refusal shows.
const TIMED_OUT_SHOWN: usize = 20;

/// The tests that libtest flagged as running for over 60 seconds and that then
/// failed, in output order. Such a failure is likely a test's own time limit.
pub(crate) fn timed_out_tests(text: &str) -> Vec<String> {
    let mut slow = std::collections::BTreeSet::new();
    let mut failed = Vec::new();
    for line in text.lines() {
        let line = crate::mutation::test_report::strip_csi(line);
        let Some(rest) = line.trim_end().strip_prefix("test ") else {
            continue;
        };
        if let Some(name) = rest.strip_suffix(" has been running for over 60 seconds") {
            slow.insert(name.to_owned());
        } else if let Some(name) = rest.strip_suffix(" ... FAILED") {
            failed.push(name.to_owned());
        }
    }
    let mut names = Vec::new();
    for name in failed {
        if slow.contains(&name) && !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// The names of every test that libtest reports as `test <name> ... FAILED`, in output order.
fn failed_tests(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let line = crate::mutation::test_report::strip_csi(line);
            let name = line
                .trim_end()
                .strip_prefix("test ")?
                .strip_suffix(" ... FAILED")?;
            (!name.is_empty()).then(|| name.to_owned())
        })
        .collect()
}

/// The function names in a run's changed test files. At `test-first` a libtest name
/// whose last path segment is one of them counts as one of the run's tests.
#[derive(Debug, Default)]
pub(crate) struct RunTests(std::collections::BTreeSet<String>);

impl RunTests {
    /// The function names in `files`, relative to `top`, and the paths of `files`. A file that
    /// cannot be read adds no function name.
    pub(crate) fn read(top: &Path, files: &[String]) -> Self {
        let mut names = std::collections::BTreeSet::new();
        for file in files {
            names.insert(file.clone());
            if let Ok(text) = fs::read_to_string(top.join(file)) {
                names.extend(fn_names(&text));
            }
        }
        Self(names)
    }

    /// Whether `name` is a Vitest test name `<file> > <suite> > <test>` whose file is a run
    /// file. `None` for any other name.
    fn vitest_file(&self, name: &str) -> Option<bool> {
        let (file, _) = name.split_once(" > ")?;
        Some(self.0.contains(file.trim()))
    }

    pub(crate) fn from_names<I: IntoIterator<Item = String>>(names: I) -> Self {
        Self(names.into_iter().collect())
    }

    /// Whether the libtest name `name`, such as `module::case - should panic`, is a run test.
    fn has(&self, name: &str) -> bool {
        if let Some(run) = self.vitest_file(name) {
            return run;
        }
        let name = name.split(" - ").next().unwrap_or(name);
        let last = name.rsplit("::").next().unwrap_or(name).trim();
        self.0.contains(last)
    }
}

impl RunTests {
    /// Whether the last part of the libtest name `name` is a function name of the run, or
    /// the part before it. A macro such as a test-case macro makes a module named after
    /// the run function and puts its cases in it, as in `parses_flag::case_1`. A matrix
    /// macro nests more modules, as in `parses_flag::case_1::a_2`, so when the first part
    /// of a name with more than two parts is a run function, the test counts too. A second
    /// part `tests` marks a unit test module such as `config::tests::parse`, where the
    /// first part is a module, so then the first part does not count.
    pub(crate) fn named_in(&self, name: &str) -> bool {
        if let Some(run) = self.vitest_file(name) {
            return run;
        }
        let name = name.split(" - ").next().unwrap_or(name);
        let parts: Vec<&str> = name.split("::").map(str::trim).collect();
        parts
            .iter()
            .rev()
            .take(2)
            .any(|part| self.0.contains(*part))
            || (parts.len() > 2 && parts[1] != "tests" && self.0.contains(parts[0]))
    }
}

/// The distinct names of the tests that libtest reports as `test <name> ... FAILED`.
pub(crate) fn failed_test_names(text: &str) -> Vec<String> {
    let mut names = failed_tests(text);
    let mut seen = std::collections::BTreeSet::new();
    names.retain(|name| seen.insert(name.clone()));
    names
}

/// The `test-first` refusal for failing libtest output in which no run test failed
/// (contract §6, "`test-first`: only a run test is proof"), or `None` when the output is
/// proof. A failed test is a run test when [`RunTests`] names it (`RunTests::named_in`),
/// or when `own` says so. Output that names no failed test, such as a compile error, is
/// proof.
pub(crate) fn outside_run_refusal(
    text: &str,
    label: &str,
    run: &RunTests,
    own: impl Fn(&str) -> bool,
) -> Option<PackError> {
    outside_run_names(failed_test_names(text), label, run, own)
}

/// As [`outside_run_refusal`], with the failed test names that the caller read.
pub(crate) fn outside_run_names(
    failed: Vec<String>,
    label: &str,
    run: &RunTests,
    own: impl Fn(&str) -> bool,
) -> Option<PackError> {
    if failed.is_empty() || failed.iter().any(|name| run.named_in(name) || own(name)) {
        return None;
    }
    Some(
        PackError::new(
            format!(
                "{label} failed, but no test that this run wrote or changed failed. Only these tests failed, and they are not part of this run: {}. Their failure does not prove that the behaviour is missing.",
                shown_names(&failed)
            ),
            "Make one of the run's tests fail for the missing behaviour. Do not change the unrelated tests. Commit only the test files, then call done.",
        )
        .with_cause("test-failed-outside-run"),
    )
}

/// The identifiers that follow the keyword `fn` in Rust source.
fn fn_names(text: &str) -> Vec<String> {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("fn ") {
        let keyword = at == 0 || !rest[..at].chars().next_back().is_some_and(ident);
        rest = &rest[at + 3..];
        if !keyword {
            continue;
        }
        let name: String = rest
            .trim_start()
            .chars()
            .take_while(|c| ident(*c))
            .collect();
        if !name.is_empty() {
            names.push(name);
        }
    }
    names
}

/// Refuse a failing test run in which a test failed after it ran past libtest's
/// 60-second warning. A timeout is not proof of missing behaviour. This only refuses.
///
/// With `run`, as at `test-first`, only the run's own tests count as proof. A timeout
/// of another test does not refuse when one of the run's tests failed fast. When no
/// run test failed fast, the refusal names the environment as the likely cause.
pub(crate) fn tests_timed_out(
    ran: &command::Ran,
    limits: &command::Limits,
    label: &str,
    run: Option<&RunTests>,
) -> Result<(), PackError> {
    if ran.passed() {
        return Ok(());
    }
    let mut text = ran.tail.clone();
    if let Some(log) = log_text(limits) {
        text.push('\n');
        text.push_str(&log);
    }
    timeout_refusal(&text, label, run).map_or(Ok(()), Err)
}

/// The refusal for failing test output with timed-out tests, if any (contract §6,
/// "Tests that timed out").
pub(crate) fn timeout_refusal(
    text: &str,
    label: &str,
    run: Option<&RunTests>,
) -> Option<PackError> {
    let timed_out = timed_out_tests(text);
    if timed_out.is_empty() {
        return None;
    }
    let Some(run) = run else {
        return Some(own_timeout(label, &timed_out));
    };
    let own: Vec<String> = timed_out
        .iter()
        .filter(|name| run.has(name))
        .cloned()
        .collect();
    if !own.is_empty() {
        return Some(own_timeout(label, &own));
    }
    let proof = failed_tests(text)
        .iter()
        .any(|name| !timed_out.contains(name) && run.has(name));
    if proof {
        return None;
    }
    Some(environment_timeout(label, &timed_out))
}

/// The names as a list for a refusal: scrubbed, quoted and cut to [`TIMED_OUT_SHOWN`].
fn shown_names(names: &[String]) -> String {
    // Names come from test output: scrub secrets and drop control characters.
    let known = adlc_evidence::known_from_env();
    let known: Vec<_> = known.iter().map(String::as_str).collect();
    let mut shown: Vec<String> = names
        .iter()
        .take(TIMED_OUT_SHOWN)
        .map(|name| {
            let name: String = adlc_evidence::scrub(name, &known)
                .chars()
                .filter(|c| !c.is_control() && *c != '`')
                .take(200)
                .collect();
            format!("`{name}`")
        })
        .collect();
    if names.len() > TIMED_OUT_SHOWN {
        shown.push(format!("and {} more", names.len() - TIMED_OUT_SHOWN));
    }
    shown.join(", ")
}

fn own_timeout(label: &str, names: &[String]) -> PackError {
    PackError::new(
        format!(
            "{label} failed, but these tests ran for over 60 seconds before they failed, so they likely timed out: {}. A timeout is not proof of missing behaviour.",
            shown_names(names)
        ),
        "Make the named tests fail fast for the missing behaviour, not by waiting for a time limit. A test that starts adlc-next itself gets the outer core's lock and must not wait for it. Commit only the test files, then call done.",
    )
    .with_cause("test-timed-out")
}

fn environment_timeout(label: &str, names: &[String]) -> PackError {
    PackError::new(
        format!(
            "{label} failed, but no test that this run changed failed fast. These tests are not part of this run and ran for over 60 seconds before they failed: {}. The environment, such as a loaded machine, is the likely cause. A timeout is not proof of missing behaviour.",
            shown_names(names)
        ),
        "Do not change the named tests; they are not part of this run. Make sure a test that this run changed fails for the missing behaviour. Reduce the load on the machine, for example stop leftover processes, then call done again.",
    )
    .with_cause("environment-timed-out")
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
