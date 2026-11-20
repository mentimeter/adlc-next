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

struct Packages<'a> {
    files: BaseFiles<'a>,
    base: Value,
    working: Value,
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
        let parse = |bytes: Option<Vec<u8>>| {
            bytes
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default()
        };
        Some(Self {
            base: parse(files.bytes("package.json").ok().flatten()),
            working: parse(working_file(top, "package.json").ok().flatten()),
            files,
        })
    }

    fn unchanged_manager(&self, top: &Path) -> Option<&'static str> {
        let manager = manager(|lock| self.files.is_file(lock));
        (self.base.get("packageManager") == self.working.get("packageManager")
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

impl Source<'_> {
    pub fn name(self) -> &'static str {
        match self {
            Self::Config => "config",
            Self::Script(_) => "script",
            Self::Pack => "pack",
        }
    }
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
                let before = packages.base["scripts"][name].as_str();
                let after = packages.working["scripts"][name].as_str();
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
