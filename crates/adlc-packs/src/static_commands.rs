//! Choose static check commands without running them or saving the choice.
use crate::{changes, manifest::StaticCheck};
use serde_json::Value;
use std::{borrow::Cow, cell::OnceCell, collections::BTreeMap, path::Path};

pub fn package_manager(top: &Path) -> &'static str {
    [
        ("pnpm-lock.yaml", "pnpm"),
        ("yarn.lock", "yarn"),
        ("bun.lock", "bun"),
        ("bun.lockb", "bun"),
    ]
    .into_iter()
    .find(|(lock, _)| top.join(lock).is_file())
    .map_or("npm", |(_, manager)| manager)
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
    pub skipped_script: Option<&'a str>,
}

pub struct Resolver<'a> {
    top: &'a Path,
    base: &'a str,
    overrides: &'a BTreeMap<String, String>,
    packages: OnceCell<(Value, Value)>,
}

impl<'a> Resolver<'a> {
    pub fn new(top: &'a Path, base: &'a str, overrides: &'a BTreeMap<String, String>) -> Self {
        Self {
            top,
            base,
            overrides,
            packages: OnceCell::new(),
        }
    }

    pub fn resolve<'b>(&'b self, key: &str, check: &'b StaticCheck) -> Resolved<'b> {
        if let Some(command) = self.overrides.get(key) {
            return Resolved {
                command: command.as_str().into(),
                source: Source::Config,
                skipped_script: None,
            };
        }
        let mut skipped_script = None;
        if !check.scripts.is_empty() {
            let (base, working) = self.packages.get_or_init(|| {
                let file = self.top.join("package.json");
                let working = std::fs::symlink_metadata(&file)
                    .ok()
                    .filter(|meta| meta.is_file())
                    .and_then(|_| std::fs::read(file).ok());
                let base = changes::regular_file_at(self.top, self.base, "package.json");
                let parse = |bytes: Option<Vec<u8>>| {
                    bytes
                        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                        .unwrap_or_default()
                };
                (parse(base), parse(working))
            });
            for name in &check.scripts {
                let before = base["scripts"][name].as_str();
                let after = working["scripts"][name].as_str();
                if before.is_some() && before == after {
                    return Resolved {
                        command: format!("{} run {name}", package_manager(self.top)).into(),
                        source: Source::Script(name),
                        skipped_script: None,
                    };
                }
                if before.is_some() || after.is_some() {
                    skipped_script.get_or_insert(name.as_str());
                }
            }
        }
        Resolved {
            command: check.command.as_str().into(),
            source: Source::Pack,
            skipped_script,
        }
    }
}
