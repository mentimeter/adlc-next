//! Choose static check commands without running them or saving the choice.
use crate::{changes::BaseFiles, manifest::StaticCheck};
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
/// that is not JSON reads as JSON `null`, so it has no script.
struct PackageJson {
    base: Value,
    working: Value,
}

impl PackageJson {
    fn read(files: &BaseFiles<'_>, top: &Path, path: &str) -> Self {
        let parse = |bytes: Option<Vec<u8>>| {
            bytes
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default()
        };
        Self {
            base: parse(files.bytes(path).ok().flatten()),
            working: parse(working_file(top, path).ok().flatten()),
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
