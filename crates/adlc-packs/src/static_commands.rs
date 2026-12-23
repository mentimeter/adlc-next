//! Choose static check commands without running them or saving the choice.
use crate::{
    changes::BaseFiles,
    manifest::{ConfigMarker, Pack, StaticCheck},
};
use serde_json::Value;
use std::{borrow::Cow, cell::OnceCell, collections::BTreeMap, fs, io, path::Path};

struct Manager {
    name: &'static str,
    locks: &'static [&'static str],
}

const NPM: Manager = Manager {
    name: "npm",
    locks: &["npm-shrinkwrap.json", "package-lock.json"],
};
const MANAGERS: &[Manager] = &[
    Manager {
        name: "pnpm",
        locks: &["pnpm-lock.yaml"],
    },
    Manager {
        name: "yarn",
        locks: &["yarn.lock"],
    },
    Manager {
        name: "bun",
        locks: &["bun.lock", "bun.lockb"],
    },
    NPM,
];
const SETTINGS: &[&str] = &[
    ".npmrc",
    ".yarnrc",
    ".yarnrc.yml",
    ".pnpmfile.cjs",
    "pnpm-workspace.yaml",
    "bunfig.toml",
];

pub fn package_manager(top: &Path) -> &'static str {
    manager(|lock| top.join(lock).is_file()).name
}

fn manager(is_file: impl Fn(&str) -> bool) -> &'static Manager {
    MANAGERS
        .iter()
        .find(|manager| manager.locks.iter().copied().any(&is_file))
        .unwrap_or(&NPM)
}

fn working_file(top: &Path, name: &str) -> io::Result<Option<Vec<u8>>> {
    let path = top.join(name);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => fs::read(path).map(Some),
        Ok(_) => Err(io::Error::other("Expected a regular file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// One `package.json`, at the run base and in the working tree. A side that is missing or
/// that is not JSON reads as JSON `null`, so it has no script. A leading byte order mark does
/// not count.
struct PackageJson {
    base: Value,
    working: Value,
    /// Whether the working-tree file exists but is no regular file, cannot be read or is not
    /// JSON. Its scripts are then unknown.
    working_unreadable: bool,
}

/// The JSON value of a manifest, without a leading UTF-8 byte order mark.
fn parse_manifest(bytes: &[u8]) -> Option<Value> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    serde_json::from_slice(bytes).ok()
}

impl PackageJson {
    fn read(files: &BaseFiles<'_>, top: &Path, path: &str) -> Self {
        let base = files
            .bytes(path)
            .ok()
            .flatten()
            .and_then(|bytes| parse_manifest(&bytes))
            .unwrap_or_default();
        let (working, working_unreadable) = match working_file(top, path) {
            Ok(None) => (Value::Null, false),
            Ok(Some(bytes)) => match parse_manifest(&bytes) {
                Some(value) => (value, false),
                None => (Value::Null, true),
            },
            Err(_) => (Value::Null, true),
        };
        Self {
            base,
            working,
            working_unreadable,
        }
    }

    /// The text of script `name` at the run base and in the working tree.
    fn script(&self, name: &str) -> (Option<&str>, Option<&str>) {
        (
            self.base["scripts"][name].as_str(),
            self.working["scripts"][name].as_str(),
        )
    }
}

/// The text of one package script at the run base and in the working tree.
pub(crate) struct ScriptTexts {
    /// Whether the `package.json` is a regular file at the run base.
    pub in_base: bool,
    pub base: Option<String>,
    pub working: Option<String>,
    /// Whether the working-tree `package.json` exists but is no regular file, cannot be read
    /// or is not JSON. Then the working script is unknown, so it counts as changed.
    pub working_unreadable: bool,
}

/// Script `name` of the `package.json` at `path`, a path from the repository top, at the run
/// base and in the working tree. `None` when the base tree cannot be read.
pub(crate) fn script_texts(top: &Path, base: &str, path: &str, name: &str) -> Option<ScriptTexts> {
    let files = BaseFiles::read(top, base, &[path]).ok()?;
    let package = PackageJson::read(&files, top, path);
    let (before, after) = package.script(name);
    Some(ScriptTexts {
        in_base: files.is_file(path),
        base: before.map(str::to_owned),
        working: after.map(str::to_owned),
        working_unreadable: package.working_unreadable,
    })
}

struct Packages<'a> {
    files: BaseFiles<'a>,
    package: PackageJson,
}

impl<'a> Packages<'a> {
    fn read(top: &'a Path, base: &str) -> Option<Self> {
        let paths: Vec<_> = std::iter::once("package.json")
            .chain(SETTINGS.iter().copied())
            .chain(
                MANAGERS
                    .iter()
                    .flat_map(|manager| manager.locks.iter().copied()),
            )
            .collect();
        let files = BaseFiles::read(top, base, &paths).ok()?;
        Some(Self {
            package: PackageJson::read(&files, top, "package.json"),
            files,
        })
    }

    fn unchanged_manager(&self, top: &Path) -> Option<&'static str> {
        let manager = manager(|lock| self.files.is_file(lock));
        (self.package.base.get("packageManager") == self.package.working.get("packageManager")
            && SETTINGS.iter().chain(manager.locks).all(|path| {
                matches!(
                    (self.files.bytes(path), working_file(top, path)),
                    (Ok(base), Ok(working)) if base == working
                )
            }))
        .then_some(manager.name)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source<'a> {
    Config,
    Script(&'a str),
    Pack,
    /// The check has `configuredBy`, no override, and none of its markers is at the run
    /// base. The check does not run.
    Unconfigured,
}

pub struct Resolved<'a> {
    pub command: Cow<'a, str>,
    pub source: Source<'a>,
    pub fallback: Option<Fallback<'a>>,
}

pub enum Fallback<'a> {
    ScriptText(&'a str),
    ManagerSettings,
}

impl<'a> Fallback<'a> {
    pub fn reason(self) -> Cow<'a, str> {
        match self {
            Self::ScriptText(name) => {
                format!("root package.json script `{name}` must exist unchanged from the run base")
                    .into()
            }
            Self::ManagerSettings => {
                "package manager settings changed or could not be verified".into()
            }
        }
    }
}

pub struct Resolver<'a> {
    top: &'a Path,
    base: &'a str,
    overrides: &'a BTreeMap<String, String>,
    packages: OnceCell<Option<Packages<'a>>>,
    manager: OnceCell<Option<&'static str>>,
}

impl<'a> Resolver<'a> {
    pub fn new(top: &'a Path, base: &'a str, overrides: &'a BTreeMap<String, String>) -> Self {
        Self {
            top,
            base,
            overrides,
            packages: OnceCell::new(),
            manager: OnceCell::new(),
        }
    }

    pub fn resolve<'b>(&'b self, key: &str, check: &'b StaticCheck) -> Resolved<'b> {
        if let Some(command) = self.overrides.get(key) {
            return Resolved {
                command: command.as_str().into(),
                source: Source::Config,
                fallback: None,
            };
        }
        if !configured(self.top, self.base, check) {
            return Resolved {
                command: check.command.as_str().into(),
                source: Source::Unconfigured,
                fallback: None,
            };
        }
        let mut fallback = None;
        if !check.scripts.is_empty()
            && let Some(packages) = self
                .packages
                .get_or_init(|| Packages::read(self.top, self.base))
        {
            for name in &check.scripts {
                let (before, after) = packages.package.script(name);
                if before.is_some() && before == after {
                    let manager = self
                        .manager
                        .get_or_init(|| packages.unchanged_manager(self.top));
                    let Some(manager) = manager else {
                        fallback = Some(Fallback::ManagerSettings);
                        break;
                    };
                    return Resolved {
                        command: format!("{manager} run {name}").into(),
                        source: Source::Script(name),
                        fallback: None,
                    };
                }
                if before.is_some() || after.is_some() {
                    fallback.get_or_insert(Fallback::ScriptText(name));
                }
            }
        }
        Resolved {
            command: check.command.as_str().into(),
            source: Source::Pack,
            fallback,
        }
    }
}

/// Whether the repository configures the tool of `check` at `base`: the check names no
/// `configuredBy`, or one of its markers is at the repository root at `base`, and no
/// `setAsideBy` marker of its pack is there. A base that cannot be read counts as
/// configured, so the check runs and its result stays visible.
pub fn configured(top: &Path, base: &str, check: &StaticCheck) -> bool {
    if check.configured_by.is_empty() && check.set_aside_by.is_empty() {
        return true;
    }
    let paths: Vec<&str> = check
        .configured_by
        .iter()
        .chain(&check.set_aside_by)
        .map(|marker| marker.file.as_str())
        .collect();
    let Ok(files) = BaseFiles::read(top, base, &paths) else {
        return true;
    };
    configured_with(check, |file| root_file(&files, file))
}

/// The bytes of `file` in `files` when it is a regular file.
fn root_file(files: &BaseFiles<'_>, file: &str) -> Option<Vec<u8>> {
    files
        .is_file(file)
        .then(|| files.bytes(file).ok().flatten().unwrap_or_default())
}

/// Whether `check` names no `configuredBy`, or one of its markers is in the files that `read`
/// gives, and no `setAsideBy` marker is there. `read` gives the bytes of a root file that is
/// a regular file, or `None`.
pub fn configured_with(check: &StaticCheck, read: impl Fn(&str) -> Option<Vec<u8>>) -> bool {
    (check.configured_by.is_empty() || any_marker(&check.configured_by, &read))
        && !any_marker(&check.set_aside_by, &read)
}

fn any_marker(markers: &[ConfigMarker], read: &impl Fn(&str) -> Option<Vec<u8>>) -> bool {
    markers.iter().any(|marker| {
        read(&marker.file).is_some_and(|bytes| marks(&String::from_utf8_lossy(&bytes), marker))
    })
}

/// The `setAsideBy` marker of `pack` that is at the repository root at `base`, if any. A base
/// that cannot be read sets nothing aside (contract §11.1, "Packs that step aside").
pub fn set_aside(top: &Path, base: &str, pack: &Pack) -> Option<String> {
    if pack.set_aside_by.is_empty() {
        return None;
    }
    let paths: Vec<&str> = pack
        .set_aside_by
        .iter()
        .map(|marker| marker.file.as_str())
        .collect();
    let files = BaseFiles::read(top, base, &paths).ok()?;
    set_aside_with(&pack.set_aside_by, |file| root_file(&files, file))
}

/// The first of `markers` in the files that `read` gives, in words, if any.
pub fn set_aside_with(
    markers: &[ConfigMarker],
    read: impl Fn(&str) -> Option<Vec<u8>>,
) -> Option<String> {
    markers
        .iter()
        .find(|marker| any_marker(std::slice::from_ref(marker), &read))
        .map(|marker| describe(std::slice::from_ref(marker)))
}

/// Why the shipped command of `check` does not run, after "the run base", given the files
/// that `read` gives: "has <marker>, which sets the pack aside" or "has no <markers>".
pub fn not_configured_reason(
    check: &StaticCheck,
    read: impl Fn(&str) -> Option<Vec<u8>>,
) -> String {
    match set_aside_with(&check.set_aside_by, read) {
        Some(marker) => format!("has {marker}, which sets the pack aside"),
        None => format!("has no {}", describe_markers(check)),
    }
}

/// [`not_configured_reason`] for the files at the repository root at `base`.
pub fn not_configured_reason_at(top: &Path, base: &str, check: &StaticCheck) -> String {
    let paths: Vec<&str> = check
        .set_aside_by
        .iter()
        .map(|marker| marker.file.as_str())
        .collect();
    match BaseFiles::read(top, base, &paths) {
        Ok(files) => not_configured_reason(check, |file| root_file(&files, file)),
        Err(_) => format!("has no {}", describe_markers(check)),
    }
}

/// Whether the text of a TOML or INI file has the table of `marker`, or one of its subtables,
/// and, when `marker` names a key, whether the table itself sets that key.
fn marks(text: &str, marker: &ConfigMarker) -> bool {
    let Some(table) = marker.table.as_deref() else {
        return true;
    };
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(header) = line
            .strip_prefix('[')
            .and_then(|rest| rest.split(']').next())
            .filter(|_| !line.starts_with("[["))
        {
            let header: String = header.chars().filter(|c| !c.is_whitespace()).collect();
            inside = header == table;
            let sub = header
                .strip_prefix(table)
                .is_some_and(|rest| rest.starts_with('.'));
            if marker.key.is_none() && (inside || sub) {
                return true;
            }
            continue;
        }
        if inside
            && let Some(key) = &marker.key
            && line
                .split(['=', ':'])
                .next()
                .is_some_and(|name| name.trim() == key && line.len() > name.len())
        {
            return true;
        }
    }
    false
}

/// The markers of `check` in words, such as "ruff.toml or a [tool.ruff] table in
/// pyproject.toml".
pub fn describe_markers(check: &StaticCheck) -> String {
    describe(&check.configured_by)
}

/// `markers` in words, joined with "or".
pub fn describe(markers: &[ConfigMarker]) -> String {
    let words: Vec<String> = markers
        .iter()
        .map(|marker| match (&marker.table, &marker.key) {
            (None, _) => marker.file.clone(),
            (Some(table), None) => format!("a [{table}] table in {}", marker.file),
            (Some(table), Some(key)) => {
                format!("`{key}` in the [{table}] table of {}", marker.file)
            }
        })
        .collect();
    match words.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod marker_tests {
    use super::*;

    fn marker(table: Option<&str>, key: Option<&str>) -> ConfigMarker {
        ConfigMarker {
            file: "pyproject.toml".into(),
            table: table.map(String::from),
            key: key.map(String::from),
        }
    }

    #[test]
    fn a_marker_reads_tables_subtables_and_keys() {
        let ruff = marker(Some("tool.ruff"), None);
        let files = marker(Some("tool.mypy"), Some("files"));
        let ini = marker(Some("mypy"), Some("files"));
        for (text, marker, want) in [
            ("[tool.ruff]\nline-length = 88\n", &ruff, true),
            ("[tool.ruff.lint]\nselect = [\"E\"]\n", &ruff, true),
            ("[ tool.ruff ] # lint\n", &ruff, true),
            ("[tool.ruffle]\n", &ruff, false),
            ("# [tool.ruff]\n", &ruff, false),
            ("[[tool.ruff]]\n", &ruff, false),
            ("[tool]\nruff = 1\n", &ruff, false),
            (
                "[tool.mypy]\nstrict = true\nfiles = [\"src\"]\n",
                &files,
                true,
            ),
            ("[tool.mypy]\nstrict = true\n", &files, false),
            (
                "[tool.mypy]\n[tool.other]\nfiles = [\"src\"]\n",
                &files,
                false,
            ),
            ("[tool.mypy.overrides]\nfiles = 1\n", &files, false),
            ("[tool.mypy]\nfiles_extra = 1\n", &files, false),
            ("[mypy]\nfiles: src\n", &ini, true),
            ("[mypy-tests.*]\nfiles = src\n", &ini, false),
        ] {
            assert_eq!(marks(text, marker), want, "{text}");
        }
    }
}
