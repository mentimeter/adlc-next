//! The package folder that an npm or pnpm workspace option selects, for related tests
//! (contract, "Mutation: related tests").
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
const NOT_ONE: Why = "the workspace value matches no workspace package or more than one";
const NOT_FOLDER: Why = "the npm workspace value is not the folder of exactly one listed workspace";
const WIDE: Why = "the test command runs the script in more than one package";
const UNKNOWN: Why = "the test command has a package manager option that the core does not know";
const FOLDER_AND_WORKSPACE: Why = "the test command names both a folder and a workspace";
const WINDOWS: Why = "the core does not check workspace folders on Windows";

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
    /// True when npm selected the folder with `-w` or `--workspace`. Its `exec` then needs the
    /// same option, because npm has no other `exec` form for a folder.
    pub npm: bool,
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

fn folder_option(arg: &str) -> bool {
    FOLDER_OPTIONS.contains(&arg)
        || ["--dir=", "--prefix=", "--cwd="]
            .iter()
            .any(|option| arg.starts_with(option))
}

fn quiet_option(arg: &str) -> bool {
    matches!(arg, "--silent" | "-s" | "--if-present")
}

fn manager(program: &str) -> Option<&'static str> {
    let name = program.split(['/', '\\']).next_back()?;
    let name = name
        .strip_suffix(".cmd")
        .or_else(|| name.strip_suffix(".exe"))
        .unwrap_or(name);
    ["npm", "pnpm"].into_iter().find(|manager| *manager == name)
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
    let [value] = values.as_slice() else {
        return Err(MANY);
    };
    if rest.iter().any(|arg| folder_option(arg)) {
        return Err(FOLDER_AND_WORKSPACE);
    }
    if cfg!(windows) {
        return Err(WINDOWS);
    }
    let folder = if *manager == "npm" {
        npm_folder(top, value)?
    } else {
        pnpm_folder(top, value)?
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
    Ok(Selected {
        script,
        npm: *manager == "npm",
    })
}

/// The folder that `npm -w <value>` selects. npm takes the value as a package name or as a
/// path, and a path also selects each workspace below it. So the value must be the folder of
/// one listed workspace, and it must match no other workspace.
pub(crate) fn npm_folder(top: &Path, value: &str) -> Result<String, Why> {
    if cfg!(windows) {
        return Err(WINDOWS);
    }
    let path = folder_value(value).ok_or(NOT_FOLDER)?;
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

/// The folder that `pnpm --filter <value>` selects. The value is a plain package name, which
/// also matches a scoped name with that last part, or a `./` folder, which also selects each
/// package below it.
fn pnpm_folder(top: &Path, value: &str) -> Result<String, Why> {
    let selector = if value.starts_with("./") {
        Selector::Folder(folder_value(value).ok_or(SELECTOR)?)
    } else if plain_package_name(value) {
        Selector::Name(value)
    } else {
        return Err(SELECTOR);
    };
    let text = match working(top, "pnpm-workspace.yaml") {
        Ok(Some(bytes)) => String::from_utf8(bytes).map_err(|_| NO_PNPM_WORKSPACES)?,
        _ => return Err(NO_PNPM_WORKSPACES),
    };
    let patterns = pnpm_patterns(&text)?;
    let packages = packages(top, &patterns, true)?;
    let mut matches = packages.iter().filter(|package| match &selector {
        Selector::Folder(path) => inside(&package.folder, path),
        Selector::Name(name) => package.name.as_deref().is_some_and(|own| {
            own == *name
                || (!name.contains('/')
                    && own
                        .split_once('/')
                        .is_some_and(|(scope, last)| scope.starts_with('@') && last == *name))
        }),
    });
    match (matches.next(), matches.next(), &selector) {
        (Some(package), None, Selector::Folder(path)) if package.folder == *path => {
            Ok(package.folder.clone())
        }
        (Some(package), None, Selector::Name(_)) => Ok(package.folder.clone()),
        _ => Err(NOT_ONE),
    }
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
