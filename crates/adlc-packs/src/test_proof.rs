//! Proof at `build` that the frozen tests still run (contract §11.1, "Frozen tests without a
//! results file").
//!
//! A pack without a results file proves the frozen tests from the exit code of the test
//! command. So the core also checks two things that it can read:
//!
//! - the package script behind the test command is the script of the run base;
//! - a plain `cargo test` prints a result line for each test of a frozen integration test
//!   file.
//!
//! Each check only refuses. Where the core cannot read the fact, it keeps the exit code.
use crate::{
    PackError,
    manifest::{self, Pack},
    static_commands,
    test_record::FrozenFile,
};
use adlc_mutator::grammar::Sandboxed;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};
use tree_sitter::Node;

/// The package script that a test command runs.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Script {
    /// The `package.json` that holds the script, from the repository top.
    pub file: String,
    pub name: String,
    /// Whether the command names the script without `run`, such as `pnpm lint`. The manager
    /// then runs a program of that name when the package has no such script.
    pub bare: bool,
    /// The package manager: `npm`, `pnpm`, `yarn` or `bun`.
    pub manager: String,
    /// Whether an option names the package folder, such as `--dir`.
    pub folder_option: bool,
    /// The count of words after the script name.
    pub rest: usize,
}

impl Script {
    /// The words that stand between the command and arguments for the script, or `None`
    /// when the core does not pass arguments through this form. npm needs `--`. pnpm, yarn
    /// and bun pass the words after the script name to the script. A command that already
    /// has words after the script name gets none.
    pub(crate) fn pass_through(&self) -> Option<&'static [&'static str]> {
        if self.rest != 0 {
            return None;
        }
        match self.manager.as_str() {
            "npm" => Some(&["--"]),
            "pnpm" | "yarn" => Some(&[]),
            "bun" if !self.folder_option => Some(&[]),
            _ => None,
        }
    }
}

/// Words after `pnpm` or `yarn` that are commands of the manager, not package scripts.
const MANAGER_COMMANDS: &[&str] = &[
    "add",
    "audit",
    "bin",
    "cache",
    "config",
    "create",
    "dedupe",
    "deploy",
    "dlx",
    "env",
    "exec",
    "fetch",
    "import",
    "info",
    "init",
    "install",
    "link",
    "list",
    "node",
    "npm",
    "outdated",
    "pack",
    "patch",
    "prune",
    "publish",
    "rebuild",
    "remove",
    "root",
    "set",
    "setup",
    "store",
    "unlink",
    "up",
    "update",
    "upgrade",
    "why",
    "workspace",
    "workspaces",
];

/// The package script that `command` runs, or `None` when the core cannot name one script
/// in one `package.json`.
///
/// The forms are `<manager> test`, `<manager> run <name>` and, for pnpm and yarn,
/// `<manager> <name>`. The folder options `--dir`, `-C`, `--prefix` and `--cwd` name the
/// package folder. Any other option before the script name gives `None`, and so does an
/// option that selects other packages.
pub(crate) fn script_of(command: &str) -> Option<Script> {
    let words = crate::command::words(command);
    let (program, args) = words.split_first()?;
    let program = Path::new(program).file_name()?.to_str()?;
    let manager = program
        .strip_suffix(".cmd")
        .or_else(|| program.strip_suffix(".exe"))
        .unwrap_or(program);
    if !matches!(manager, "npm" | "pnpm" | "yarn" | "bun") {
        return None;
    }
    let mut dir = String::new();
    let mut folder_option = false;
    let mut args = args.iter().map(String::as_str);
    let mut run = false;
    let name = loop {
        let arg = args.next()?;
        if let Some(value) = ["--dir=", "--prefix=", "--cwd="]
            .iter()
            .find_map(|option| arg.strip_prefix(option))
        {
            dir = value.to_string();
            folder_option = true;
        } else if matches!(arg, "--dir" | "-C" | "--prefix" | "--cwd") {
            dir = args.next()?.to_string();
            folder_option = true;
        } else if matches!(arg, "--silent" | "-s" | "--if-present") {
        } else if arg.starts_with('-') {
            return None;
        } else if !run && matches!(arg, "run" | "run-script") {
            run = true;
        } else {
            break arg;
        }
    };
    // npm reads its own options after the script name too, up to `--`.
    if manager == "npm"
        && args
            .clone()
            .take_while(|arg| *arg != "--")
            .any(|arg| arg.starts_with('-') && !matches!(arg, "--silent" | "-s" | "--if-present"))
    {
        return None;
    }
    let rest = args.clone().count();
    let (name, bare) = match (run, manager, name) {
        (true, _, name) => (name, false),
        (false, "npm" | "pnpm", "test" | "t" | "tst") | (false, "yarn", "test") => ("test", false),
        (false, "pnpm" | "yarn", name) if !MANAGER_COMMANDS.contains(&name) => (name, true),
        _ => return None,
    };
    let mut parts = Vec::new();
    for part in dir.replace('\\', "/").split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            part => parts.push(part.to_string()),
        }
    }
    // A rooted folder (`/abs`, and on Windows `\abs`) or a drive folder (`C:\abs`, `C:abs`) is
    // not a folder of the repository, on any platform.
    let folder = Path::new(&dir);
    if folder.has_root()
        || matches!(
            folder.components().next(),
            Some(std::path::Component::Prefix(_))
        )
    {
        return None;
    }
    parts.push("package.json".into());
    Some(Script {
        file: parts.join("/"),
        name: name.to_string(),
        bare,
        manager: manager.to_string(),
        folder_option,
        rest,
    })
}

/// Refuse when the change edits the package script behind one of the test `commands`
/// (contract §11.1, "Frozen tests without a results file").
///
/// The rule is the one of a static check's script: the text is identical at the run base and
/// in the working tree. It applies when the `package.json` is a file at the run base and
/// the script is there. A script that the command names without `run` must also not appear.
/// A working `package.json` that exists but is no regular file or is not JSON counts as a
/// change. A leading byte order mark does not count.
pub(crate) fn scripts_unchanged(
    top: &Path,
    base: &str,
    commands: &[&str],
) -> Result<(), PackError> {
    for command in commands {
        let Some(script) = script_of(command) else {
            continue;
        };
        let Some(texts) = static_commands::script_texts(top, base, &script.file, &script.name)
        else {
            continue;
        };
        // A working manifest that cannot be read may hide any script, so it counts as changed.
        let changed = texts.in_base
            && (texts.working_unreadable
                || (texts.base != texts.working && (texts.base.is_some() || script.bare)));
        if changed && texts.working_unreadable {
            let Script { file, name, .. } = &script;
            return Err(PackError::new(
                format!(
                    "The test command `{command}` runs the script `{name}` of `{file}`, and `{file}` in the working tree is no regular file or is not JSON, so the core cannot read that script. The script must stay as it is at the run base, so that the test command still runs the frozen tests."
                ),
                format!(
                    "Restore `{file}` to a regular JSON file with the script `{name}` as it is at the run base, then call done."
                ),
            )
            .with_cause("code-changed"));
        }
        if changed {
            let Script { file, name, .. } = &script;
            return Err(PackError::new(
                format!(
                    "The test command `{command}` runs the script `{name}` of `{file}`, and the change edits that script. The script must stay as it is at the run base, so that the test command still runs the frozen tests."
                ),
                format!(
                    "Restore the script `{name}` in `{file}` to its text at the run base, then call done. When the script must change, the owner changes it on the base branch in a separate pull request and starts a new run."
                ),
            )
            .with_cause("code-changed"));
        }
    }
    Ok(())
}

/// One test command of a `build` check, with the logs of its runs.
pub(crate) struct Run {
    pub command: String,
    /// The paths of the selected scopes that name the command. `None` for `test.command`.
    pub scope: Option<Vec<String>>,
    /// The full logs of the command's runs in this check.
    pub logs: Vec<PathBuf>,
}

/// The size limit of one log, for a message.
const LOG_LIMIT: &str = "1 MiB";

/// Refuse when a plain `cargo test` printed no passing result line for a test of a frozen
/// integration test file (contract §11.1, "Frozen tests without a results file").
///
/// A frozen file needs lines when all of these hold:
/// - it is `<crate>/tests/<name>.rs` or `<crate>/tests/<name>/main.rs`, and `<crate>` holds a
///   `Cargo.toml` with a package name;
/// - that manifest does not set its test targets itself, so Cargo finds the file by its name;
/// - the crate is the root package or a sure member of the root workspace;
/// - a run covers the file, and its command is a plain `cargo test` that selects that
///   package and does not ask for quiet output.
///
/// The crate's manifest and the root manifest are read at the run base, so the change cannot
/// turn the check off. A crate whose manifest the run base does not hold is new in this run.
/// Its manifest and the root manifest are then read in the working tree.
///
/// A test without a line refuses, also when the log is cut at its size limit. One case keeps
/// the exit code: the logs hold no result line at all, and quiet output or a target runner
/// is set where the change cannot set it ([`Ambient`], or a Cargo config file of the run
/// base). A test that the output reports as ignored always refuses.
pub(crate) fn cargo_lines(
    top: &Path,
    base: &str,
    frozen: &[FrozenFile],
    runs: &[Run],
) -> Result<(), PackError> {
    cargo_lines_with(top, base, frozen, runs, || Ambient::read(top).set())
}

fn cargo_lines_with(
    top: &Path,
    base: &str,
    frozen: &[FrozenFile],
    runs: &[Run],
    ambient: impl FnOnce() -> bool,
) -> Result<(), PackError> {
    // The wrapper is the owner's own program. Its output can have any form.
    if !matches!(crate::command::cargo_test_wrapper(), Ok(None)) {
        return Ok(());
    }
    let candidates: Vec<(&str, &str)> = frozen
        .iter()
        .filter(|file| file.sha256 != "deleted" && file.path.ends_with(".rs"))
        .filter_map(|file| {
            let (dir, _) = crate::test_targets::target_of(&file.path)?;
            Some((file.path.as_str(), dir))
        })
        .collect();
    if candidates.is_empty() {
        return Ok(());
    }
    let manifest = |dir: &str| {
        if dir.is_empty() {
            "Cargo.toml".to_string()
        } else {
            format!("{dir}/Cargo.toml")
        }
    };
    let mut wanted: Vec<String> = vec!["Cargo.toml".into()];
    for (_, dir) in &candidates {
        wanted.push(manifest(dir));
        wanted.extend(config_files(dir));
    }
    wanted.sort();
    wanted.dedup();
    let wanted: Vec<&str> = wanted.iter().map(String::as_str).collect();
    // Without the base tree, the core cannot tell how Cargo found the targets.
    let Ok(base_files) = crate::changes::BaseFiles::read(top, base, &wanted) else {
        return Ok(());
    };
    let base_text = |path: &str| match base_files.bytes(path) {
        Ok(Some(bytes)) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Ok(None) => Ok(None),
        Err(error) => Err(error),
    };
    let logs: BTreeMap<&Path, Log> = runs
        .iter()
        .flat_map(|run| &run.logs)
        .map(|log| (log.as_path(), Log::read(log)))
        .collect();
    let mut ambient = Some(ambient);
    let mut ambient_set = None;
    let mut problems = Vec::new();
    let mut cut = false;
    for (path, dir) in candidates {
        // The manifests of the run base decide, so the change cannot turn the check off. A
        // crate that is new in this run has only the working tree.
        let (text, root) = match base_text(&manifest(dir)) {
            Ok(Some(text)) => match base_text("Cargo.toml") {
                Ok(root) => (text, root),
                Err(_) => continue,
            },
            Ok(None) => {
                let Ok(text) = std::fs::read_to_string(top.join(dir).join("Cargo.toml")) else {
                    continue;
                };
                (text, std::fs::read_to_string(top.join("Cargo.toml")).ok())
            }
            Err(_) => continue,
        };
        if crate::test_targets::names_test_targets(&text) {
            continue;
        }
        let Some(package) = crate::test_targets::manifest_package(&text) else {
            continue;
        };
        if !workspace_member(dir, &text, root.as_deref()) {
            continue;
        }
        let mut read: Vec<&Log> = Vec::new();
        let mut command = None;
        for run in runs {
            let covered = run
                .scope
                .as_ref()
                .is_none_or(|scope| adlc_paths::glob::any_match(scope, path));
            if covered && crate::test_targets::cargo_prints_tests_of(&run.command, dir, &package) {
                read.extend(run.logs.iter().filter_map(|log| logs.get(log.as_path())));
                command.get_or_insert(run.command.as_str());
            }
        }
        let Some(command) = command else {
            continue;
        };
        if !read.iter().any(|log| log.prints_tests) {
            // No result line at all. Quiet output or a target runner explains that only
            // when the change cannot have set it.
            let in_base = config_files(dir).iter().any(|file| {
                base_text(file).map_or(true, |text| text.is_some_and(|text| config_sets(&text)))
            });
            let set = in_base
                || *ambient_set.get_or_insert_with(|| ambient.take().is_some_and(|read| read()));
            if set {
                continue;
            }
        }
        let Ok(bytes) = std::fs::read(top.join(path)) else {
            continue;
        };
        let whole = read.iter().all(|log| log.whole);
        for name in test_names(&bytes) {
            let status = read
                .iter()
                .filter_map(|log| log.tests.get(&name))
                .max()
                .copied();
            match status {
                Some(Status::Ran) => {}
                Some(Status::Ignored) => problems.push(format!(
                    "`{path}`: `{command}` reports the test `{name}` as ignored."
                )),
                None if whole => problems.push(format!(
                    "`{path}`: `{command}` printed no result line for the test `{name}`."
                )),
                None => {
                    cut = true;
                    problems.push(format!(
                        "`{path}`: `{command}` printed no result line for the test `{name}` in the first {LOG_LIMIT} of its output. The output passed that limit, so the core cannot read the rest."
                    ));
                }
            }
        }
    }
    if problems.is_empty() {
        return Ok(());
    }
    let mut next = "Make the test command run each named test again, then call done. Look at what the change does to the test target settings in Cargo.toml (`[[test]]`, `autotests`, `test`, `harness`, `required-features`), to the workspace members, to the Cargo config (`term.quiet`, a target `runner`) and to the features that select the test. Do not change or skip a frozen test.".to_string();
    if cut {
        next.push_str(&format!(
            " The core reads only the first {LOG_LIMIT} of the output of a test command. Make the command print less than that: remove output that tests or build scripts print, or split the suite with `test.scopes` in .adlc/config.json before a new run. A repository with a larger suite names a result format with `test.results`."
        ));
    }
    Err(PackError::new(
        format!(
            "The test output does not show that every test of test-first ran:\n- {}",
            problems.join("\n- ")
        ),
        next,
    )
    .with_cause("test-failed"))
}

/// The Cargo config files from the crate folder `dir` up to the repository top, as paths
/// from the top. Cargo reads the files of its working folder and of each parent folder.
fn config_files(dir: &str) -> Vec<String> {
    let mut folders = vec![String::new()];
    let mut folder = String::new();
    for part in dir.split('/').filter(|part| !part.is_empty()) {
        folder.push_str(part);
        folder.push('/');
        folders.push(folder.clone());
    }
    folders
        .iter()
        .flat_map(|folder| {
            [
                format!("{folder}.cargo/config.toml"),
                format!("{folder}.cargo/config"),
            ]
        })
        .collect()
}

/// Whether the text of a Cargo config file sets quiet output (`term.quiet`) or a target
/// runner (`target.<triple>.runner`, `target.<cfg>.runner`), or includes another file that
/// can set them. The reader is no TOML parser. When it cannot tell, it says yes.
fn config_sets(text: &str) -> bool {
    let mut section = String::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.starts_with('[') {
            section = line.chars().filter(|c| !c.is_whitespace()).collect();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key: String = key.chars().filter(|c| !c.is_whitespace()).collect();
        let quiet = (section == "[term]" && key == "quiet")
            || key == "term.quiet"
            || (key == "term" && value.contains("quiet"));
        if quiet && !value.trim().starts_with("false") {
            return true;
        }
        let target = section.starts_with("[target") || key.starts_with("target");
        if target && (key.contains("runner") || value.contains("runner")) {
            return true;
        }
        if section.is_empty() && key == "include" {
            return true;
        }
    }
    false
}

/// Quiet output or a target runner that the change cannot set: the environment of the core,
/// the Cargo config files in the parent folders of the repository, and the Cargo home.
pub(crate) struct Ambient {
    environment: bool,
    files: Vec<PathBuf>,
}

impl Ambient {
    fn read(top: &Path) -> Self {
        let mut files = Vec::new();
        for folder in top.ancestors().skip(1) {
            files.push(folder.join(".cargo/config.toml"));
            files.push(folder.join(".cargo/config"));
        }
        let home = std::env::var_os("CARGO_HOME")
            .filter(|home| !home.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .filter(|home| !home.is_empty())
                    .map(|home| PathBuf::from(home).join(".cargo"))
            });
        if let Some(home) = home {
            files.push(home.join("config.toml"));
            files.push(home.join("config"));
        }
        Self {
            environment: environment_sets(std::env::vars_os().map(|(name, value)| {
                (
                    name.to_string_lossy().into_owned(),
                    value.to_string_lossy().into_owned(),
                )
            })),
            files,
        }
    }

    /// A file that exists and cannot be read counts as a file that sets them.
    fn set(&self) -> bool {
        self.environment
            || self.files.iter().any(|file| match std::fs::read(file) {
                Ok(bytes) => config_sets(&String::from_utf8_lossy(&bytes)),
                Err(error) => !matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ),
            })
    }
}

/// Whether the environment sets quiet output or a target runner for Cargo:
/// `CARGO_TERM_QUIET` with a value other than `false`, or a `CARGO_TARGET_<TRIPLE>_RUNNER`.
fn environment_sets(variables: impl Iterator<Item = (String, String)>) -> bool {
    variables.into_iter().any(|(name, value)| {
        (name == "CARGO_TERM_QUIET" && !value.is_empty() && value != "false")
            || (name.starts_with("CARGO_TARGET_") && name.ends_with("_RUNNER"))
    })
}

/// Whether the crate in the folder `dir`, with the manifest text `manifest`, is surely a
/// package of the workspace at the repository top, whose manifest text is `root`. The root
/// package is. Another crate is when it has no `[workspace]` table of its own and the root
/// manifest names its folder in `workspace.members` and not in `workspace.exclude`.
fn workspace_member(dir: &str, manifest: &str, root: Option<&str>) -> bool {
    if dir.is_empty() {
        return true;
    }
    if manifest
        .lines()
        .any(|line| line.trim_start().starts_with("[workspace"))
    {
        return false;
    }
    let Some(root) = root else {
        return false;
    };
    let members = workspace_list(root, "members");
    let excluded = workspace_list(root, "exclude");
    adlc_paths::glob::any_match(&members, dir) && !adlc_paths::glob::any_match(&excluded, dir)
}

/// The quoted entries of the list `key` in the `[workspace]` table of a root manifest.
fn workspace_list(root: &str, key: &str) -> Vec<String> {
    let mut in_workspace = false;
    let mut list: Option<String> = None;
    for line in root.lines() {
        let line = line.trim();
        if let Some(text) = list.as_mut() {
            text.push_str(line);
            if line.contains(']') {
                break;
            }
            continue;
        }
        if line.starts_with('[') {
            in_workspace = line == "[workspace]";
            continue;
        }
        if in_workspace
            && let Some((name, value)) = line.split_once('=')
            && name.trim() == key
        {
            list = Some(value.to_string());
            if value.contains(']') {
                break;
            }
        }
    }
    let text = list.unwrap_or_default();
    let text = text.split(']').next().unwrap_or_default();
    text.split('"')
        .skip(1)
        .step_by(2)
        .map(|entry| {
            entry
                .trim_start_matches("./")
                .trim_end_matches('/')
                .to_string()
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Status {
    Ignored,
    Ran,
}

/// The libtest result lines of one log.
struct Log {
    /// Whether the log holds the whole output. A log at its size limit is cut.
    whole: bool,
    /// Whether the log holds a libtest result line at all.
    prints_tests: bool,
    tests: BTreeMap<String, Status>,
}

impl Log {
    /// A log that cannot be read holds no line.
    /// Only the first [`crate::command::LOG_BYTES`] count: a test log over that size keeps its
    /// end after a marker line, and a line there proves nothing.
    fn read(path: &Path) -> Self {
        let bytes = std::fs::read(path).unwrap_or_default();
        let first = &bytes[..bytes.len().min(crate::command::LOG_BYTES)];
        let mut log = Self::parse(&String::from_utf8_lossy(first));
        log.whole = bytes.len() < crate::command::LOG_BYTES;
        log
    }

    /// Read each `test <name> ... <result>` line. The command passed, so a test with a line
    /// ran and did not fail, unless the line says `ignored`. Other output can follow the
    /// ` ... ` on the same line when one test runs at a time, so only `ignored` is read.
    ///
    /// A result counts only at the start of a line. The log gets each stream in whole lines,
    /// so libtest's own line starts a line. Text after other text on a line can come from
    /// any program, such as a warning of a build script, so it is no result.
    fn parse(text: &str) -> Self {
        let mut tests = BTreeMap::new();
        let mut prints_tests = false;
        for line in text.lines() {
            let line = crate::mutation::test_report::strip_csi(line);
            let Some((name, result)) = line
                .strip_prefix("test ")
                .and_then(|rest| rest.split_once(" ... "))
            else {
                continue;
            };
            prints_tests = true;
            let name = name.strip_suffix(" - should panic").unwrap_or(name);
            if !crate::test_targets::test_name(name) {
                continue;
            }
            let status = if result.trim_start().starts_with("ignored") {
                Status::Ignored
            } else if result.trim_start().starts_with("FAILED") {
                continue;
            } else {
                Status::Ran
            };
            let known = tests.entry(name.to_string()).or_insert(status);
            *known = (*known).max(status);
        }
        Self {
            whole: true,
            prints_tests,
            tests,
        }
    }
}

/// The parse budget for one file. A slower parse gives no test names.
const BUDGET: Duration = Duration::from_secs(5);

/// The libtest names of the tests that the Rust integration test file `bytes` defines, such as
/// `api::returns_the_item` for a test in `mod api`.
///
/// The core names a test only when it is sure that libtest runs it under that name:
/// - the function has a `#[test]` attribute, or one whose path ends in `::test`;
/// - its other attributes are lints, docs or `#[should_panic]`. So a test with `#[ignore]`,
///   `#[cfg(…)]`, `#[cfg_attr(…)]` or another macro attribute has no name here;
/// - it is at the top of the file or inside inline modules, and no enclosing module, and not
///   the file itself, has a `cfg` attribute other than `#[cfg(test)]`.
///
/// A file that does not parse gives no names.
pub(crate) fn test_names(bytes: &[u8]) -> Vec<String> {
    let Some((pack, wasm)) = rust_grammar() else {
        return Vec::new();
    };
    thread_local! {
        static LOADED: RefCell<Option<Option<Sandboxed>>> = const { RefCell::new(None) };
    }
    LOADED.with(|loaded| {
        let mut loaded = loaded.borrow_mut();
        let parser = loaded.get_or_insert_with(|| {
            manifest::builtin_file(&pack.id, wasm)
                .and_then(|bytes| Sandboxed::load(wasm, bytes).ok())
        });
        let Some(tree) = parser
            .as_mut()
            .and_then(|parser| parser.parse(bytes, BUDGET))
        else {
            return Vec::new();
        };
        let root = tree.root_node();
        if root.has_error() {
            return Vec::new();
        }
        let mut names = Vec::new();
        collect(root, bytes, &mut Vec::new(), &mut names);
        names.sort();
        names.dedup();
        names
    })
}

/// The built-in pack and grammar file for a Rust integration test file.
fn rust_grammar() -> Option<(&'static Pack, &'static str)> {
    let path = "tests/a.rs";
    manifest::builtin().ok()?.iter().find_map(|pack| {
        let grammar = pack
            .grammars
            .iter()
            .find(|grammar| adlc_paths::glob::any_match(&grammar.files, path))?;
        pack.is_test(path).then_some((pack, grammar.wasm.as_str()))
    })
}

/// The text of an attribute node without its whitespace.
fn compact(node: Node<'_>, bytes: &[u8]) -> String {
    String::from_utf8_lossy(&bytes[node.byte_range()])
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect()
}

/// Whether an attribute makes the item depend on the build settings.
fn gates(attribute: &str) -> bool {
    let inner = attribute
        .strip_prefix("#![")
        .or_else(|| attribute.strip_prefix("#["))
        .unwrap_or(attribute);
    (inner.starts_with("cfg(") && inner != "cfg(test)]") || inner.starts_with("cfg_attr(")
}

/// The path of an outer attribute, such as `tokio::test` for `#[tokio::test(flavor = "x")]`.
fn attribute_path(attribute: &str) -> &str {
    let inner = attribute.strip_prefix("#[").unwrap_or(attribute);
    let end = inner.find(['(', ']', '=']).unwrap_or(inner.len());
    &inner[..end]
}

fn collect(node: Node<'_>, bytes: &[u8], modules: &mut Vec<String>, names: &mut Vec<String>) {
    let mut cursor = node.walk();
    let children: Vec<_> = node.children(&mut cursor).collect();
    // An inner `cfg` attribute gates the whole file or module.
    if children
        .iter()
        .any(|child| child.kind() == "inner_attribute_item" && gates(&compact(*child, bytes)))
    {
        return;
    }
    for (index, child) in children.iter().enumerate() {
        let kind = child.kind();
        if kind != "function_item" && kind != "mod_item" {
            continue;
        }
        let attributes: Vec<String> = children[..index]
            .iter()
            .rev()
            .filter(|before| !before.is_extra())
            .take_while(|before| before.kind() == "attribute_item")
            .map(|before| compact(*before, bytes))
            .collect();
        if attributes.iter().any(|attribute| gates(attribute)) {
            continue;
        }
        let Some(name) = child
            .child_by_field_name("name")
            .and_then(|name| std::str::from_utf8(&bytes[name.byte_range()]).ok())
        else {
            continue;
        };
        if kind == "mod_item" {
            if let Some(body) = child.child_by_field_name("body") {
                modules.push(name.to_string());
                collect(body, bytes, modules, names);
                modules.pop();
            }
            continue;
        }
        let paths: Vec<&str> = attributes.iter().map(|a| attribute_path(a)).collect();
        let test = paths
            .iter()
            .any(|path| *path == "test" || path.ends_with("::test"));
        let plain = paths.iter().all(|path| {
            *path == "test"
                || path.ends_with("::test")
                || matches!(
                    *path,
                    "should_panic" | "allow" | "expect" | "warn" | "deny" | "doc" | "must_use"
                )
        });
        if test && plain {
            let mut full = modules.clone();
            full.push(name.to_string());
            names.push(full.join("::"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(command: &str) -> Option<(String, String, bool)> {
        script_of(command).map(|script| (script.file, script.name, script.bare))
    }

    #[test]
    fn a_result_line_only_in_the_kept_end_of_a_log_proves_nothing() {
        let dir = std::env::temp_dir().join(format!("adlc-proof-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.log");
        let mut text = "test early ... ok\n".to_string();
        text.push_str(&"x".repeat(crate::command::LOG_BYTES));
        text.push_str(&format!(
            "\n{}\ntest late ... ok\n",
            crate::command::LOG_CUT_MARKER
        ));
        std::fs::write(&path, text).unwrap();
        let log = Log::read(&path);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!log.whole);
        assert!(log.tests.contains_key("early"));
        assert!(!log.tests.contains_key("late"));
    }

    #[test]
    fn script_of_names_the_script_and_its_package_file() {
        let root = |name: &str, bare| Some(("package.json".to_string(), name.to_string(), bare));
        assert_eq!(script("npm test"), root("test", false));
        assert_eq!(script("npm t"), root("test", false));
        assert_eq!(script("CI=1 pnpm test -- --run"), root("test", false));
        assert_eq!(script("yarn test"), root("test", false));
        assert_eq!(script("npm run test:ci"), root("test:ci", false));
        assert_eq!(script("npm run --silent unit"), root("unit", false));
        assert_eq!(script("bun run test"), root("test", false));
        assert_eq!(script("pnpm vitest run"), root("vitest", true));
        assert_eq!(script("yarn jest"), root("jest", true));
        assert_eq!(script("pnpm run run"), root("run", false));
        for (command, file) in [
            ("pnpm --dir apps/web test", "apps/web/package.json"),
            ("pnpm -C ./apps/web/ run test", "apps/web/package.json"),
            ("npm --prefix=apps/web test", "apps/web/package.json"),
            ("yarn --cwd apps/web test", "apps/web/package.json"),
        ] {
            assert_eq!(
                script(command),
                Some((file.to_string(), "test".to_string(), false)),
                "{command}"
            );
        }
    }

    #[test]
    fn pass_through_names_the_words_before_arguments_for_the_script() {
        let words = |command: &str| script_of(command).unwrap().pass_through();
        // npm reads the words after the script name itself, up to `--`.
        assert_eq!(words("npm test"), Some(&["--"][..]));
        assert_eq!(words("npm run --silent unit"), Some(&["--"][..]));
        assert_eq!(words("npm --prefix apps/web run unit"), Some(&["--"][..]));
        // pnpm, yarn and bun give the words after the script name to the script.
        for command in [
            "pnpm test",
            "pnpm unit",
            "pnpm run unit",
            "pnpm --dir apps/web run unit",
            "yarn test",
            "yarn run unit",
            "yarn --cwd apps/web unit",
            "bun run unit",
        ] {
            assert_eq!(words(command), Some(&[][..]), "{command}");
        }
        // A command with words after the script name already passes its own arguments.
        for command in [
            "npm test -- --coverage",
            "pnpm test --run",
            "CI=1 pnpm test -- --run",
            "yarn unit src",
            "bun run unit --bail",
            // bun does not run the script after a folder option.
            "bun --cwd apps/web run unit",
        ] {
            assert_eq!(words(command), None, "{command}");
        }
        let script = script_of("pnpm --dir apps/web vitest run").unwrap();
        assert_eq!(
            (script.manager.as_str(), script.folder_option, script.rest),
            ("pnpm", true, 1)
        );
    }

    #[test]
    fn script_of_names_no_script_when_it_cannot_tell() {
        for command in [
            "cargo test",
            "node --test",
            "npx vitest run",
            "bun test",
            "npm exec vitest",
            "pnpm exec vitest run",
            "pnpm dlx vitest",
            "yarn workspace web test",
            "pnpm --filter web test",
            "pnpm -r test",
            "npm test --workspaces",
            "npm --workspace web test",
            "pnpm --dir ../other test",
            "pnpm --dir /abs test",
            "npm",
            "npm run",
            "npm install",
        ] {
            assert_eq!(script(command), None, "{command}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn script_of_names_no_script_in_a_windows_drive_or_rooted_folder() {
        for command in [
            "pnpm --dir C:/abs test",
            "pnpm --dir C:abs test",
            r"pnpm --dir '\abs' test",
            r"pnpm --dir '\\host\share' test",
        ] {
            assert_eq!(script(command), None, "{command}");
        }
    }

    #[test]
    fn workspace_member_needs_a_named_folder_and_no_own_workspace() {
        let root = Some(
            "[workspace]\nresolver = \"3\"\nmembers = [\n    \"crates/*\", # every crate\n    \"./tools/gen/\",\n]\nexclude = [\"crates/old\"]\n\n[workspace.package]\nmembers = [\"other\"]\n",
        );
        let package = "[package]\nname = \"demo\"\n";
        assert!(workspace_member("", package, None));
        assert!(workspace_member("crates/core", package, root));
        assert!(workspace_member("tools/gen", package, root));
        // An excluded folder, a folder that no entry names and a nested crate are not members.
        assert!(!workspace_member("crates/old", package, root));
        assert!(!workspace_member("other", package, root));
        assert!(!workspace_member("crates/core/nested", package, root));
        // A crate with its own workspace table is a workspace of its own.
        assert!(!workspace_member(
            "crates/core",
            "[package]\nname = \"demo\"\n\n[workspace]\n",
            root
        ));
        assert!(!workspace_member(
            "crates/core",
            package,
            Some("[package]\nname = \"root\"\n")
        ));
        assert!(!workspace_member("crates/core", package, None));
    }

    #[test]
    fn config_sets_reads_quiet_output_and_target_runners() {
        for text in [
            "[term]\nquiet = true\n",
            "[term]\ncolor = \"auto\"\nquiet=true # less output\n",
            "term.quiet = true\n",
            "term = { quiet = true }\n",
            "[target.x86_64-unknown-linux-gnu]\nrunner = \"qemu\"\n",
            "[target.'cfg(target_os = \"linux\")']\nrunner = [\"run\", \"it\"]\n",
            "target.x86_64-unknown-linux-gnu.runner = \"qemu\"\n",
            "[target]\nx86_64-unknown-linux-gnu = { runner = \"qemu\" }\n",
            "include = [\"more.toml\"]\n",
        ] {
            assert!(config_sets(text), "{text}");
        }
        for text in [
            "",
            "[term]\nquiet = false\n",
            "[term]\n# quiet = true\ncolor = \"auto\"\n",
            "[build]\nquiet = true\n",
            "[target.'cfg(target_os = \"linux\")']\nrustflags = [\"-C\", \"split-debuginfo=unpacked\"]\n",
            "[alias]\nrunner = \"run\"\n",
            "[env]\ninclude = \"x\"\n",
        ] {
            assert!(!config_sets(text), "{text}");
        }
    }

    #[test]
    fn environment_sets_reads_the_variables_that_cargo_reads() {
        let vars = |pairs: &[(&str, &str)]| {
            environment_sets(
                pairs
                    .iter()
                    .map(|(name, value)| (name.to_string(), value.to_string())),
            )
        };
        assert!(vars(&[("CARGO_TERM_QUIET", "true")]));
        assert!(vars(&[(
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER",
            "qemu"
        )]));
        assert!(!vars(&[]));
        assert!(!vars(&[
            ("CARGO_TERM_QUIET", "false"),
            ("CARGO_TERM_COLOR", "always"),
            ("CARGO_TARGET_DIR", "target"),
            ("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER", "cc"),
        ]));
    }

    #[test]
    fn ambient_reads_the_config_files_outside_the_repository() {
        let outside = adlc_conformance::fixture::Scratch::temp("test-proof-ambient");
        let top = outside.join("repo");
        std::fs::create_dir_all(top.join(".cargo")).unwrap();
        // A file inside the repository is not ambient: the change can write it.
        std::fs::write(top.join(".cargo/config.toml"), "[term]\nquiet = true\n").unwrap();
        let ambient = |files: Vec<PathBuf>| Ambient {
            environment: false,
            files,
        };
        let read = Ambient::read(&top);
        assert!(!read.files.iter().any(|file| file.starts_with(&top)));
        let parent = outside.join(".cargo/config.toml");
        assert!(read.files.contains(&parent));
        assert!(!ambient(vec![parent.clone()]).set());
        std::fs::create_dir_all(parent.parent().unwrap()).unwrap();
        std::fs::write(&parent, "[target.'cfg(unix)']\nrunner = \"run\"\n").unwrap();
        assert!(ambient(vec![parent.clone()]).set());
        std::fs::write(&parent, "[build]\njobs = 2\n").unwrap();
        assert!(!ambient(vec![parent]).set());
        assert!(
            Ambient {
                environment: true,
                files: Vec::new()
            }
            .set()
        );
    }

    #[test]
    fn log_reads_each_result_line() {
        let log = Log::parse(
            "running 4 tests\ntest api::get ... ok\ntest slow ... ignored, needs a network\n\u{1b}[32mtest colour ... ok\u{1b}[0m\ntest fails - should panic ... ok\ntest busy ... child output\nok\ntest broken ... FAILED\ntest src/lib.rs - add (line 3) ... ok\n",
        );
        assert!(log.prints_tests);
        assert_eq!(log.tests.get("api::get"), Some(&Status::Ran));
        assert_eq!(log.tests.get("slow"), Some(&Status::Ignored));
        assert_eq!(log.tests.get("colour"), Some(&Status::Ran));
        assert_eq!(log.tests.get("fails"), Some(&Status::Ran));
        assert_eq!(log.tests.get("busy"), Some(&Status::Ran));
        assert_eq!(log.tests.get("broken"), None);
        assert_eq!(log.tests.len(), 5);
        // A result after other text on a line is no result line: any program can print it.
        let mixed = Log::parse(
            "warning: demo@0.1.0: test zero_weight_is_free ... ok\n     Running unittests src/lib.rs test in_words ... ignored\nlatest fastest ... ok\n",
        );
        assert!(!mixed.prints_tests);
        assert!(mixed.tests.is_empty());
        let quiet = Log::parse("running 2 tests\n..\ntest result: ok. 2 passed\n");
        assert!(!quiet.prints_tests);
        // A pass in one target wins over an ignored test of the same name in another.
        let both = Log::parse("test same ... ignored\ntest same ... ok\ntest same ... ignored\n");
        assert_eq!(both.tests.get("same"), Some(&Status::Ran));
    }

    #[test]
    fn test_names_are_the_tests_that_libtest_runs_under_a_known_name() {
        let source = br##"
use std::fs;

#[test]
fn top() {}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::unwrap_used)]
async fn asynchronous() {}

#[test]
#[should_panic(expected = "boom")]
fn panics() {}

fn helper() {}

mod api {
    // A comment between the attribute and the item.
    #[test]
    /// Docs.
    fn nested() {}

    mod deep {
        #[test]
        fn deeper() {}
    }
}

#[test]
#[ignore = "slow"]
fn ignored() {}

#[test]
#[cfg(unix)]
fn gated() {}

#[cfg_attr(windows, ignore)]
#[test]
fn maybe_ignored() {}

#[cfg(feature = "extra")]
mod extra {
    #[test]
    fn in_gated_module() {}
}

#[cfg(test)]
mod always {
    #[test]
    fn in_test_module() {}
}

#[rstest]
#[case(1)]
fn cases(#[case] n: u32) {}

#[test_case(1; "one")]
#[test]
fn with_cases(n: u32) {}

const TEXT: &str = r#"
#[test]
fn in_a_string() {}
"#;

macro_rules! make {
    ($name:ident) => {
        #[test]
        fn $name() {}
    };
}
make!(generated);
"##;
        assert_eq!(
            test_names(source),
            [
                "always::in_test_module",
                "api::deep::deeper",
                "api::nested",
                "asynchronous",
                "panics",
                "top"
            ]
        );
    }

    #[test]
    fn a_gated_or_broken_file_has_no_test_names() {
        assert!(test_names(b"#![cfg(unix)]\n#[test]\nfn a() {}\n").is_empty());
        assert!(test_names(b"#![cfg_attr(windows, ignore)]\n#[test]\nfn a() {}\n").is_empty());
        assert!(test_names(b"#[test]\nfn a( {}\n").is_empty());
        assert_eq!(
            test_names(b"#![allow(dead_code)]\n#[test]\nfn a() {}\n"),
            ["a"]
        );
    }
}
