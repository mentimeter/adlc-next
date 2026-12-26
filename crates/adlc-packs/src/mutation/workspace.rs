//! The package folder that an npm or pnpm workspace option or a `yarn workspace` command
//! selects, for related tests (contract, "Mutation: related tests").
//!
//! The core resolves the option to a folder only when the match is certain. Any case that it
//! cannot prove gives a reason, and the mutants run the selected command.
use super::related::{Why, literal};
use crate::test_proof::{self, Script};
use serde_json::Value;
use std::{collections::BTreeSet, fs, io, path::Path};

const NO_NPM_WORKSPACES: Why =
    "the root `package.json` has no `workspaces` list of folder patterns that the core reads";
const NO_PNPM_WORKSPACES: Why =
    "the repository top has no `pnpm-workspace.yaml` with a `packages` list that the core reads";
const PATTERN: Why = "a workspace pattern uses negation or a form that the core does not read";
const UNREADABLE: Why = "the core cannot read the `package.json` of each workspace package";
const SELECTOR: Why =
    "the workspace filter is a selector, not one plain package name or `./` folder";
const MANY: Why = "the test command names more than one workspace filter";
const REF: Why = "the git range filter names no plain git ref, or the core cannot read the files that changed since it";
const CHANGED: Why = "the files that changed since the git range filter's ref are in no workspace package other than the root, or in more than one";
const IGNORED: Why = "a pnpm setting leaves out some changed files from the git range filter";
const NOT_ONE: Why = "the workspace value matches no workspace package or more than one";
const NOT_FOLDER: Why = "the npm workspace value is not the folder of exactly one listed workspace";
const WIDE: Why = "the test command runs the script in more than one package";
const UNKNOWN: Why = "the test command has a package manager option that the core does not know";
const FOLDER_AND_WORKSPACE: Why = "the test command names both a folder and a workspace";
const WINDOWS: Why = "the core does not check workspace folders on Windows";
const YARN_VERSION: Why = "the core is not certain of the Yarn major version: the root `package.json` `packageManager` field names no `yarn@<version>`, or a Yarn config file sets another Yarn";
const YARN_FORM: Why = "the `yarn workspace` words before the runner are not the `exec` form of the project's Yarn major version";

/// The package manager options that run a script in more than one package or in the
/// workspace root.
const WIDE_OPTIONS: &[&str] = &[
    "-r",
    "--recursive",
    "--workspaces",
    "-ws",
    "--include-workspace-root",
    "--workspace-root",
];

/// The options of `script_of` that name a folder, with their value in the next word.
const FOLDER_OPTIONS: &[&str] = &["--dir", "-C", "--prefix", "--cwd"];

/// The package script that a workspace command runs.
#[derive(Debug)]
pub(crate) struct Selected {
    pub script: Script,
    /// How the `exec` of the related command selects the same folder. `None` when `--dir`
    /// does.
    pub workspace: Option<Workspace>,
}

/// A workspace selection that the `exec` of the related command must repeat, because the
/// package manager has no other `exec` form for the folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Workspace {
    /// npm selected the folder with `-w` or `--workspace`.
    Npm,
    /// `yarn workspace <name>` selected the folder.
    Yarn { major: Yarn, name: String },
}

/// The Yarn major versions, which give the same words different behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Yarn {
    /// Yarn 1.
    Classic,
    /// Yarn 2 and later.
    Berry,
}

impl Yarn {
    /// The words after `yarn workspace <name>` that run a program in the package folder and
    /// pass every later word to it. Yarn 1 takes the first `--` itself, so it needs two.
    pub(crate) fn exec(self) -> &'static [&'static str] {
        match self {
            Yarn::Classic => &["exec", "--", "--"],
            Yarn::Berry => &["exec"],
        }
    }
}

/// One package of a workspace: its folder from the repository top, empty at the top, and the
/// `name` of its `package.json`.
#[derive(Debug)]
struct Package {
    folder: String,
    name: Option<String>,
}

/// The words of an npm or pnpm command that names a workspace, or that runs a script in
/// more than one package.
struct Parsed {
    program: String,
    manager: &'static str,
    /// The values of the workspace options.
    values: Vec<String>,
    /// The other words after the program, in their order.
    rest: Vec<String>,
    wide: bool,
    unknown: bool,
}

/// The script that `selected` runs through a workspace option. `None` when the command is no
/// npm or pnpm command, or names no workspace and no option that runs more than one package.
pub(crate) fn script(top: &Path, selected: &str) -> Option<Result<Selected, Why>> {
    parse(selected).map(|parsed| resolve(top, &parsed))
}

/// True when `selected` names a workspace or runs a script in more than one package.
pub(crate) fn selects(selected: &str) -> bool {
    parse(selected).is_some()
}

fn parse(selected: &str) -> Option<Parsed> {
    let words = crate::command::words(selected);
    let (program, args) = words.split_first()?;
    let manager = manager(program)?;
    if manager == "yarn" {
        return parse_yarn(program, args);
    }
    let (flags, long): (&[&str], &str) = if manager == "npm" {
        (&["-w", "--workspace"], "--workspace=")
    } else {
        (&["--filter", "-F"], "--filter=")
    };
    let mut parsed = Parsed {
        program: program.clone(),
        manager,
        values: Vec::new(),
        rest: Vec::new(),
        wide: false,
        unknown: false,
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            parsed.rest.push(arg.clone());
            parsed.rest.extend(args.by_ref().cloned());
            break;
        }
        if flags.contains(&arg.as_str()) {
            match args.next() {
                Some(value) => parsed.values.push(value.clone()),
                None => parsed.unknown = true,
            }
            continue;
        }
        if let Some(value) = arg.strip_prefix(long) {
            parsed.values.push(value.to_owned());
            continue;
        }
        if WIDE_OPTIONS.contains(&arg.as_str()) || (manager == "pnpm" && arg == "-w") {
            parsed.wide = true;
        } else if arg.starts_with('-') && !folder_option(arg) && !quiet_option(arg) {
            parsed.unknown = true;
        }
        parsed.rest.push(arg.clone());
    }
    (!parsed.values.is_empty() || parsed.wide).then_some(parsed)
}

/// `yarn workspace <name> <words>` names one workspace, and `yarn workspaces <words>` runs in
/// more than one package. Any option before `workspace` is one that the core does not know.
fn parse_yarn(program: &str, args: &[String]) -> Option<Parsed> {
    let at = args.iter().position(|arg| !arg.starts_with('-'))?;
    let mut parsed = Parsed {
        program: program.to_owned(),
        manager: "yarn",
        values: Vec::new(),
        rest: Vec::new(),
        wide: false,
        unknown: at > 0,
    };
    match args[at].as_str() {
        "workspaces" => parsed.wide = true,
        "workspace" => match args.get(at + 1) {
            Some(name) if !name.starts_with('-') => {
                parsed.values.push(name.clone());
                parsed.rest.extend(args[at + 2..].iter().cloned());
            }
            _ => parsed.unknown = true,
        },
        _ => return None,
    }
    Some(parsed)
}

fn folder_option(arg: &str) -> bool {
    FOLDER_OPTIONS.contains(&arg)
        || ["--dir=", "--prefix=", "--cwd="]
            .iter()
            .any(|option| arg.starts_with(option))
}

fn quiet_option(arg: &str) -> bool {
    matches!(arg, "--silent" | "-s" | "--if-present")
}

/// `selected` with only the one pnpm filter whose package holds every file of `files`, as a
/// `--dir` of that package's folder. The
/// files are test files, and a test file runs only in its own package, so the other filters
/// run none of them (contract §11.1, "Supported narrowing"). Each filter must be a plain
/// name or a `./` folder of one package, and each filter word must come before the script
/// name. Each file must belong to that package: no deeper package holds it.
pub(crate) fn one_filter(top: &Path, selected: &str, files: &[&str]) -> Result<String, Why> {
    let parsed = parse(selected).ok_or(NOT_ONE)?;
    if parsed.manager != "pnpm" || parsed.wide {
        return Err(WIDE);
    }
    if parsed.unknown {
        return Err(UNKNOWN);
    }
    if parsed.rest.iter().any(|arg| folder_option(arg)) {
        return Err(FOLDER_AND_WORKSPACE);
    }
    if cfg!(windows) {
        return Err(WINDOWS);
    }
    // A filter after the script name could be a word for the script.
    let words = crate::command::words(selected);
    let mut positional = false;
    let mut args = words.iter().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        if arg == "--filter" || arg == "-F" {
            if positional {
                return Err(MANY);
            }
            args.next();
        } else if arg.starts_with("--filter=") {
            if positional {
                return Err(MANY);
            }
        } else if !arg.starts_with('-') {
            positional = true;
        }
    }
    // One filter is no narrowing, so the command keeps the reason that it already has.
    if parsed
        .values
        .iter()
        .filter(|value| *value != "!{.}")
        .count()
        < 2
    {
        return Err(NOT_ONE);
    }
    let packages = pnpm_packages(top)?;
    let mut chosen: Option<String> = None;
    for value in parsed.values.iter().filter(|value| *value != "!{.}") {
        let folder = pnpm_folder(top, value)?;
        let owns = |file: &&str| {
            packages
                .iter()
                .filter(|package| package.folder.is_empty() || inside(file, &package.folder))
                .max_by_key(|package| package.folder.len())
                .is_some_and(|package| package.folder == folder)
        };
        if files.iter().all(owns) {
            if chosen.is_some() {
                return Err(MANY);
            }
            chosen = Some(folder);
        }
    }
    // The root package is no filter that the narrowed command needs.
    let folder = chosen.filter(|folder| !folder.is_empty()).ok_or(NOT_ONE)?;
    // `--dir` runs the script of the package's folder, as the filter does.
    let mut command = vec![literal(&parsed.program).ok_or(UNKNOWN)?];
    command.push("--dir".into());
    command.push(literal(&folder).ok_or(UNKNOWN)?);
    for word in &parsed.rest {
        command.push(literal(word).ok_or(UNKNOWN)?);
    }
    Ok(command.join(" "))
}

fn manager(program: &str) -> Option<&'static str> {
    let name = program.split(['/', '\\']).next_back()?;
    let name = name
        .strip_suffix(".cmd")
        .or_else(|| name.strip_suffix(".exe"))
        .unwrap_or(name);
    ["npm", "pnpm", "yarn"]
        .into_iter()
        .find(|manager| *manager == name)
}

fn resolve(top: &Path, parsed: &Parsed) -> Result<Selected, Why> {
    let Parsed {
        program,
        manager,
        values,
        rest,
        wide,
        unknown,
    } = parsed;
    if *wide {
        return Err(WIDE);
    }
    if *unknown {
        return Err(UNKNOWN);
    }
    let (value, root_out) = if *manager == "pnpm" {
        pnpm_filter(values)?
    } else {
        let [value] = values.as_slice() else {
            return Err(MANY);
        };
        (value.as_str(), false)
    };
    if rest.iter().any(|arg| folder_option(arg)) {
        return Err(FOLDER_AND_WORKSPACE);
    }
    if cfg!(windows) {
        return Err(WINDOWS);
    }
    let (folder, workspace) = match *manager {
        "npm" => (npm_folder(top, value)?, Some(Workspace::Npm)),
        "pnpm" => {
            let folder = match value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
                Some(reference) => pnpm_changed(top, reference, root_out)?,
                None => pnpm_folder(top, value)?,
            };
            // `!{.}` leaves out the root package, so it cannot be the selected one.
            if root_out && folder.is_empty() {
                return Err(NOT_ONE);
            }
            (folder, None)
        }
        _ => {
            let major = yarn_major(top)?;
            let workspace = Workspace::Yarn {
                major,
                name: value.to_owned(),
            };
            (yarn_folder(top, value, major)?, Some(workspace))
        }
    };
    // The script is the one of the selected folder's `package.json`, as with `--dir`.
    let mut command = vec![literal(program).ok_or(UNKNOWN)?];
    if !folder.is_empty() {
        command.push("--dir".into());
        command.push(literal(&folder).ok_or(UNKNOWN)?);
    }
    for word in rest {
        command.push(literal(word).ok_or(UNKNOWN)?);
    }
    let script = test_proof::script_of(&command.join(" ")).ok_or(UNKNOWN)?;
    Ok(Selected { script, workspace })
}

/// The folder that `npm -w <value>` selects. npm takes the value as a package name or as a
/// path, and a path also selects each workspace below it. So the value must be the folder of
/// one listed workspace, and it must match no other workspace.
pub(crate) fn npm_folder(top: &Path, value: &str) -> Result<String, Why> {
    if cfg!(windows) {
        return Err(WINDOWS);
    }
    let path = folder_value(value).ok_or(NOT_FOLDER)?;
    let (_, patterns) = root_workspaces(top)?;
    let packages = packages(top, &patterns, false)?;
    let mut matches = packages
        .iter()
        .filter(|package| package.name.as_deref() == Some(value) || inside(&package.folder, &path));
    match (matches.next(), matches.next()) {
        (Some(package), None) if package.folder == path => Ok(path),
        (Some(_), None) => Err(NOT_FOLDER),
        _ => Err(NOT_ONE),
    }
}

/// The root `package.json` and the folder patterns of its `workspaces` field, an array or
/// `{"packages": [...]}`.
fn root_workspaces(top: &Path) -> Result<(Value, Vec<String>), Why> {
    let root = read_json(top, "package.json")
        .map_err(|_| NO_NPM_WORKSPACES)?
        .ok_or(NO_NPM_WORKSPACES)?;
    let list = match &root["workspaces"] {
        Value::Array(list) => list,
        Value::Object(fields) => fields
            .get("packages")
            .and_then(Value::as_array)
            .ok_or(NO_NPM_WORKSPACES)?,
        _ => return Err(NO_NPM_WORKSPACES),
    };
    let patterns = list
        .iter()
        .map(|pattern| pattern.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()
        .ok_or(NO_NPM_WORKSPACES)?;
    Ok((root, patterns))
}

/// The folder that `yarn workspace <name>` selects: the one listed workspace whose
/// `package.json` `name` is `<name>`. Yarn matches the whole name only. The root package must
/// not have that name too, because Yarn 2 and later count the root as a workspace. For Yarn 2
/// and later, the core reads only the array form of `workspaces`.
fn yarn_folder(top: &Path, name: &str, major: Yarn) -> Result<String, Why> {
    if cfg!(windows) {
        return Err(WINDOWS);
    }
    let (root, patterns) = root_workspaces(top)?;
    if major == Yarn::Berry && !root["workspaces"].is_array() {
        return Err(NO_NPM_WORKSPACES);
    }
    let packages = packages(top, &patterns, false)?;
    let mut matches = packages
        .iter()
        .filter(|package| package.name.as_deref() == Some(name));
    match (matches.next(), matches.next()) {
        (Some(package), None) if root["name"].as_str() != Some(name) => Ok(package.folder.clone()),
        _ => Err(NOT_ONE),
    }
}

/// The Yarn major version of the project, from the root `package.json` `packageManager` field,
/// such as `yarn@1.22.22`. A `yarnPath` in `.yarnrc.yml` or a `yarn-path` in `.yarnrc` can
/// run another Yarn, so either one makes the version uncertain.
pub(crate) fn yarn_major(top: &Path) -> Result<Yarn, Why> {
    for (file, key) in [(".yarnrc.yml", "yarnPath"), (".yarnrc", "yarn-path")] {
        match working(top, file) {
            Ok(None) => {}
            Ok(Some(bytes)) if !String::from_utf8_lossy(&bytes).contains(key) => {}
            _ => return Err(YARN_VERSION),
        }
    }
    let root = read_json(top, "package.json")
        .map_err(|_| YARN_VERSION)?
        .ok_or(YARN_VERSION)?;
    let version = root["packageManager"]
        .as_str()
        .and_then(|field| field.strip_prefix("yarn@"))
        .ok_or(YARN_VERSION)?;
    let (major, _) = version.split_once('.').ok_or(YARN_VERSION)?;
    if major.is_empty() || !major.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(YARN_VERSION);
    }
    match major.parse::<u32>().map_err(|_| YARN_VERSION)? {
        1 => Ok(Yarn::Classic),
        2.. => Ok(Yarn::Berry),
        0 => Err(YARN_VERSION),
    }
}

/// The folder of the `yarn workspace <name> <exec words>` prefix of a related command. The exec
/// words must be the form of the project's Yarn major version.
pub(crate) fn yarn_exec_folder(top: &Path, name: &str, exec: &[&str]) -> Result<String, Why> {
    let major = yarn_major(top)?;
    if major.exec() != exec {
        return Err(YARN_FORM);
    }
    yarn_folder(top, name, major)
}

/// The folder that `pnpm --filter <value>` selects. The value is a plain package name, which
/// selects the package with that exact name, else a scoped name with that last part, or a
/// `./` folder, which also selects each package below it.
fn pnpm_folder(top: &Path, value: &str) -> Result<String, Why> {
    let selector = if value.starts_with("./") {
        Selector::Folder(folder_value(value).ok_or(SELECTOR)?)
    } else if plain_package_name(value) {
        Selector::Name(value)
    } else {
        return Err(SELECTOR);
    };
    let packages = pnpm_packages(top)?;
    let matches: Vec<&Package> = match &selector {
        Selector::Folder(path) => packages
            .iter()
            .filter(|package| inside(&package.folder, path))
            .collect(),
        Selector::Name(name) => {
            // pnpm selects the package with the exact name first. It falls back to a scoped
            // package with the same last part only when no package has the exact name.
            let exact: Vec<&Package> = packages
                .iter()
                .filter(|package| package.name.as_deref() == Some(*name))
                .collect();
            if !exact.is_empty() {
                exact
            } else if name.contains('/') {
                Vec::new()
            } else {
                packages
                    .iter()
                    .filter(|package| {
                        package.name.as_deref().is_some_and(|own| {
                            own.split_once('/').is_some_and(|(scope, last)| {
                                scope.starts_with('@') && last == *name
                            })
                        })
                    })
                    .collect()
            }
        }
    };
    match (matches.first(), matches.get(1), &selector) {
        (Some(package), None, Selector::Folder(path)) if package.folder == *path => {
            Ok(package.folder.clone())
        }
        (Some(package), None, Selector::Name(_)) => Ok(package.folder.clone()),
        _ => Err(NOT_ONE),
    }
}

/// The non-root workspace packages that hold `files`, in first-file order. Each entry is the
/// package folder, its plain package name, and the files that it holds. `None` when the core
/// cannot read the workspace, when a file is in no package other than the root, or when a
/// package name is missing or not plain.
pub(crate) fn file_packages(
    top: &Path,
    files: &[&str],
) -> Option<Vec<(String, String, Vec<String>)>> {
    if cfg!(windows) || files.is_empty() {
        return None;
    }
    let packages = if working(top, "pnpm-workspace.yaml").ok()?.is_some() {
        pnpm_packages(top).ok()?
    } else {
        let (_, patterns) = root_workspaces(top).ok()?;
        packages(top, &patterns, true).ok()?
    };
    let mut groups: Vec<(String, String, Vec<String>)> = Vec::new();
    for file in files {
        let owner = packages
            .iter()
            .filter(|package| package.folder.is_empty() || inside(file, &package.folder))
            .max_by_key(|package| package.folder.len())?;
        if owner.folder.is_empty() {
            return None;
        }
        let name = owner.name.clone().filter(|name| plain_package_name(name))?;
        match groups
            .iter_mut()
            .find(|(folder, ..)| folder == &owner.folder)
        {
            Some((_, _, owned)) => owned.push((*file).to_owned()),
            None => groups.push((owner.folder.clone(), name, vec![(*file).to_owned()])),
        }
    }
    Some(groups)
}

fn pnpm_packages(top: &Path) -> Result<Vec<Package>, Why> {
    let text = pnpm_workspace_text(top)?;
    let patterns = pnpm_patterns(&text)?;
    packages(top, &patterns, true)
}

fn pnpm_workspace_text(top: &Path) -> Result<String, Why> {
    match working(top, "pnpm-workspace.yaml") {
        Ok(Some(bytes)) => String::from_utf8(bytes).map_err(|_| NO_PNPM_WORKSPACES),
        _ => Err(NO_PNPM_WORKSPACES),
    }
}

/// The one pnpm filter value that selects packages, and whether a `!{.}` filter leaves out
/// the root package. A command with only `!{.}` runs the script in every other package.
fn pnpm_filter(values: &[String]) -> Result<(&str, bool), Why> {
    let root_out = values.iter().any(|value| value == "!{.}");
    let mut include = values.iter().filter(|value| *value != "!{.}");
    match (include.next(), include.next()) {
        (Some(value), None) => Ok((value, root_out)),
        (None, _) => Err(WIDE),
        _ => Err(MANY),
    }
}

/// The folder that `pnpm --filter "[<ref>]"` selects: the one package with files that changed
/// since `<ref>`. pnpm reads the changed files with `git diff --name-only <ref>`, and gives
/// each file to the package with the deepest folder that holds it. The core also counts the
/// untracked files and each old path of a rename, so it can only see more packages than
/// pnpm. With `root_out`, the files of the root package do not count.
fn pnpm_changed(top: &Path, reference: &str, root_out: bool) -> Result<String, Why> {
    let packages = pnpm_packages(top)?;
    let npmrc = working(top, ".npmrc").map_err(|_| IGNORED)?;
    if pnpm_workspace_text(top)?.contains("changedFilesIgnorePattern")
        || npmrc.is_some_and(|bytes| {
            String::from_utf8_lossy(&bytes).contains("changed-files-ignore-pattern")
        })
    {
        return Err(IGNORED);
    }
    if !plain_ref(reference) {
        return Err(REF);
    }
    let commit = git_text(
        top,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{reference}^{{commit}}"),
        ],
    )?;
    let commit = commit.trim();
    let tracked = git_text(
        top,
        &[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--end-of-options",
            commit,
            "--",
        ],
    )?;
    let untracked = git_text(top, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let owners = |text: &str| -> BTreeSet<String> {
        text.split('\0')
            .filter(|path| !path.is_empty())
            .map(|path| {
                packages
                    .iter()
                    .map(|package| package.folder.as_str())
                    .filter(|folder| !folder.is_empty() && inside(path, folder))
                    .max_by_key(|folder| folder.len())
                    .unwrap_or("")
                    .to_owned()
            })
            .filter(|folder| !(root_out && folder.is_empty()))
            .collect()
    };
    let changed = owners(&tracked);
    let mut one = changed.iter();
    match (one.next(), one.next()) {
        (Some(folder), None) if owners(&untracked).iter().all(|other| other == folder) => {
            Ok(folder.clone())
        }
        _ => Err(CHANGED),
    }
}

/// A git ref without spaces, control characters, `..`, `:`, `{`, `}` or a leading `-`.
fn plain_ref(reference: &str) -> bool {
    !reference.is_empty()
        && !reference.starts_with('-')
        && !reference.contains("..")
        && !reference
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, ':' | '{' | '}' | '\\'))
}

/// The standard output of a git read in `top`. A failed run gives a reason.
fn git_text(top: &Path, args: &[&str]) -> Result<String, Why> {
    let out = crate::changes::git(top, args).map_err(|_| REF)?;
    if !out.status.success() {
        return Err(REF);
    }
    String::from_utf8(out.stdout).map_err(|_| REF)
}

enum Selector<'a> {
    Folder(String),
    Name(&'a str),
}

/// A package name without selector characters: `name` or `@scope/name`, each part of ASCII
/// letters, digits, `-`, `_` and `.`. A part does not start with `.` or `-`, does not end
/// with `.` and holds no `..`, so the `...` of a dependency selector is no name.
fn plain_package_name(value: &str) -> bool {
    let part = |part: &str| {
        !part.is_empty()
            && !part.starts_with(['.', '-'])
            && !part.ends_with('.')
            && !part.contains("..")
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    match value.strip_prefix('@') {
        Some(scoped) => scoped
            .split_once('/')
            .is_some_and(|(scope, name)| part(scope) && part(name)),
        None => part(value),
    }
}

/// A relative folder without `.` or `..` parts, with a leading `./` and trailing `/` taken
/// off. `None` for any other form.
fn folder_value(value: &str) -> Option<String> {
    let path = value
        .strip_prefix("./")
        .unwrap_or(value)
        .trim_end_matches('/');
    let plain = !path.is_empty()
        && !path.starts_with(['/', '-'])
        && !path.contains(['\\', '\0', '\r', '\n'])
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..");
    plain.then(|| path.to_owned())
}

fn inside(folder: &str, path: &str) -> bool {
    folder == path
        || folder
            .strip_prefix(path)
            .is_some_and(|tail| tail.starts_with('/'))
}

/// The `packages` list of a `pnpm-workspace.yaml`. The core reads one top-level `packages:`
/// key followed by `- <pattern>` items, each plain or quoted. Any other form of that key gives
/// a reason.
fn pnpm_patterns(text: &str) -> Result<Vec<String>, Why> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut patterns = None;
    let mut inside = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let top_level = !line.starts_with([' ', '\t']);
        if inside {
            // An item may stand at the key's own indent or deeper.
            if let Some(item) = trimmed.strip_prefix("- ") {
                let list: &mut Vec<String> = patterns.as_mut().ok_or(NO_PNPM_WORKSPACES)?;
                list.push(yaml_scalar(item.trim()).ok_or(NO_PNPM_WORKSPACES)?);
                continue;
            }
            if !top_level {
                return Err(NO_PNPM_WORKSPACES);
            }
            inside = false;
        }
        if top_level && let Some(rest) = line.strip_prefix("packages:") {
            let rest = rest.trim();
            if patterns.is_some() || !(rest.is_empty() || rest.starts_with('#')) {
                return Err(NO_PNPM_WORKSPACES);
            }
            patterns = Some(Vec::new());
            inside = true;
        }
    }
    patterns
        .filter(|list| !list.is_empty())
        .ok_or(NO_PNPM_WORKSPACES)
}

/// One YAML scalar: plain words of safe characters, or a quoted string without escapes.
fn yaml_scalar(text: &str) -> Option<String> {
    for quote in ['"', '\''] {
        if let Some(inner) = text.strip_prefix(quote) {
            let inner = inner.strip_suffix(quote)?;
            return (!inner.contains([quote, '\\'])).then(|| inner.to_owned());
        }
    }
    (!text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '*' | '@')))
    .then(|| text.to_owned())
}

/// The package manager of a workspace, for a command that runs a program in one package folder
/// from the repository root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Manager {
    Pnpm,
    Npm,
    Yarn(Yarn),
}

/// A workspace package other than the root: its `package.json` `name` and its folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Member {
    pub name: Option<String>,
    pub folder: String,
}

/// The package manager of the workspace at `top`, and the packages other than the root that
/// hold the program `tool`. A package holds it when `<dir>/.bin/<tool>` is in its folder, for a
/// dependency folder name `<dir>` that a built-in pack declares,
/// or when its `package.json` names it in `bin`, `dependencies` or `devDependencies`. `None`
/// when the core cannot read the workspace, or when the root holds the program too, so the
/// cause of the failure is something else.
pub(crate) fn tool_holders(top: &Path, tool: &str) -> Option<(Manager, Vec<Member>)> {
    if cfg!(windows) || tool.is_empty() || tool.contains(['/', '\\', '\0']) || tool.starts_with('.')
    {
        return None;
    }
    let (manager, packages) = if working(top, "pnpm-workspace.yaml").ok()?.is_some() {
        (Manager::Pnpm, pnpm_packages(top).ok()?)
    } else {
        let (_, patterns) = root_workspaces(top).ok()?;
        let manager = if working(top, "yarn.lock").ok()?.is_some() {
            Manager::Yarn(yarn_major(top).ok()?)
        } else {
            Manager::Npm
        };
        (manager, packages(top, &patterns, true).ok()?)
    };
    let dirs = crate::steps::dependency_dir_names();
    let holds = |folder: &str| -> Option<bool> {
        if dirs.iter().any(|dir| {
            fs::symlink_metadata(top.join(join(folder, dir)).join(".bin").join(tool)).is_ok()
        }) {
            return Some(true);
        }
        let manifest = read_json(top, &join(folder, "package.json")).ok()??;
        let named = |field: &str| {
            manifest[field]
                .as_object()
                .is_some_and(|map| map.contains_key(tool))
        };
        Some(
            named("bin")
                || named("dependencies")
                || named("devDependencies")
                || (manifest["bin"].is_string() && manifest["name"].as_str() == Some(tool)),
        )
    };
    if holds("").unwrap_or(false) {
        return None;
    }
    let members: Vec<Member> = packages
        .into_iter()
        .filter(|package| !package.folder.is_empty() && holds(&package.folder) == Some(true))
        .map(|package| Member {
            name: package.name,
            folder: package.folder,
        })
        .collect();
    Some((manager, members))
}

/// The workspace packages that `patterns` select, with the root package when `root` is true.
/// A pattern part is a plain name or `*`. A symbolic link on the way gives a reason.
fn packages(top: &Path, patterns: &[String], root: bool) -> Result<Vec<Package>, Why> {
    let mut folders = BTreeSet::new();
    for pattern in patterns {
        let path = pattern
            .strip_prefix("./")
            .unwrap_or(pattern)
            .trim_end_matches('/');
        if path.is_empty()
            || path.starts_with('/')
            || path.contains(['\\', '\0', '\r', '\n'])
            || path.split('/').any(|part| {
                part.is_empty()
                    || part == "."
                    || part == ".."
                    || (part != "*" && part.contains(['*', '?', '[', ']', '{', '}', '!', '(', ')']))
            })
        {
            return Err(PATTERN);
        }
        let mut current = vec![String::new()];
        for part in path.split('/') {
            let mut next = Vec::new();
            for base in &current {
                if part == "*" {
                    let entries = match fs::read_dir(top.join(base)) {
                        Ok(entries) => entries,
                        Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                        Err(_) => return Err(UNREADABLE),
                    };
                    for entry in entries {
                        let entry = entry.map_err(|_| UNREADABLE)?;
                        let name = entry.file_name();
                        let name = name.to_str().ok_or(UNREADABLE)?;
                        if folder(&entry.path())? {
                            next.push(join(base, name));
                        }
                    }
                } else if folder(&top.join(base).join(part))? {
                    next.push(join(base, part));
                }
            }
            current = next;
        }
        folders.extend(current);
    }
    let mut packages = Vec::new();
    if root {
        folders.insert(String::new());
    }
    for folder in folders {
        let Some(manifest) =
            read_json(top, &join(&folder, "package.json")).map_err(|_| UNREADABLE)?
        else {
            continue;
        };
        let name = match &manifest["name"] {
            Value::String(name) => Some(name.clone()),
            Value::Null => None,
            _ => return Err(UNREADABLE),
        };
        packages.push(Package { folder, name });
    }
    Ok(packages)
}

fn join(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_owned()
    } else {
        format!("{base}/{name}")
    }
}

/// True for a folder, false for a missing path or another kind of file. A symbolic link gives
/// a reason, because the package manager may follow it.
fn folder(path: &Path) -> Result<bool, Why> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(UNREADABLE),
        Ok(meta) => Ok(meta.is_dir()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(UNREADABLE),
    }
}

/// The bytes of the regular file at `relative` below `top`, `None` when it is missing. Any
/// other kind of file is an error, and so is a path that could leave `top`: an absolute
/// path, or a part that is empty, `.` or `..`.
fn working(top: &Path, relative: &str) -> io::Result<Option<Vec<u8>>> {
    if relative.starts_with('/')
        || relative.contains(['\\', '\0'])
        || relative
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(io::Error::other("Expected a path inside the repository"));
    }
    let path = top.join(relative);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => fs::read(path).map(Some),
        Ok(_) => Err(io::Error::other("Expected a regular file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// A JSON file below `top`, `None` when it is missing. A file that is not JSON is an error.
fn read_json(top: &Path, relative: &str) -> io::Result<Option<Value>> {
    let Some(bytes) = working(top, relative)? else {
        return Ok(None);
    };
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    serde_json::from_slice(bytes)
        .map(Some)
        .map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// pnpm selects the package with the exact name first. It falls back to a scoped name
    /// only when no package has that exact name.
    #[test]
    fn pnpm_folder_prefers_the_exact_package_name() {
        // scratch: allow: this unit test removes its own folder at the end.
        let base = std::env::temp_dir().join(format!("adlc-pnpm-filter-{}", std::process::id()));
        for (name, packages, expected) in [
            (
                "exact wins over scoped",
                &[("app", "packages/app"), ("@scope/app", "packages/scoped")][..],
                Ok("packages/app"),
            ),
            (
                "scoped fallback",
                &[("@scope/app", "packages/scoped")][..],
                Ok("packages/scoped"),
            ),
            (
                "two scoped names are not certain",
                &[("@a/app", "packages/a"), ("@b/app", "packages/b")][..],
                Err(NOT_ONE),
            ),
        ] {
            let top = base.join(name.replace(' ', "-"));
            let _ = fs::remove_dir_all(&top);
            fs::create_dir_all(&top).unwrap();
            fs::write(
                top.join("pnpm-workspace.yaml"),
                "packages:\n  - 'packages/*'\n",
            )
            .unwrap();
            for (package, folder) in packages {
                let dir = top.join(folder);
                fs::create_dir_all(&dir).unwrap();
                fs::write(
                    dir.join("package.json"),
                    format!("{{\"name\":\"{package}\"}}"),
                )
                .unwrap();
            }
            assert_eq!(
                pnpm_folder(&top, "app"),
                expected.map(str::to_string),
                "{name}"
            );
            let _ = fs::remove_dir_all(&top);
        }
        let _ = fs::remove_dir_all(&base);
    }
}
