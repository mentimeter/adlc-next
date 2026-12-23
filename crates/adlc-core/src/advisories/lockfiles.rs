//! Package names and versions from the lockfiles that `dependency-change` covers.
//!
//! The readers keep only registry packages with a plain version. They skip path,
//! git, link and workspace entries, because a public advisory database knows
//! nothing about them.
use std::collections::BTreeSet;

/// The advisory database's name for a package ecosystem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Ecosystem {
    Crates,
    Npm,
}

impl Ecosystem {
    /// The OSV ecosystem name.
    pub fn osv(self) -> &'static str {
        match self {
            Ecosystem::Crates => "crates.io",
            Ecosystem::Npm => "npm",
        }
    }
}

/// One package version that a lockfile pins.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Package {
    pub ecosystem: Ecosystem,
    pub name: String,
    pub version: String,
}

/// The lockfile kind for a repository path, from its file name.
pub fn kind(path: &str) -> Option<Kind> {
    Some(match path.rsplit('/').next()? {
        "Cargo.lock" => Kind::Cargo,
        "package-lock.json" | "npm-shrinkwrap.json" => Kind::Npm,
        "pnpm-lock.yaml" => Kind::Pnpm,
        "yarn.lock" => Kind::Yarn,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Cargo,
    Npm,
    Pnpm,
    Yarn,
}

/// The packages that a lockfile pins. A file that cannot be read gives an error
/// that names the file.
pub fn read(kind: Kind, text: &str) -> Result<BTreeSet<Package>, String> {
    let packages = match kind {
        Kind::Cargo => cargo(text),
        Kind::Npm => npm(text)?,
        Kind::Pnpm => pnpm(text),
        Kind::Yarn => yarn(text),
    };
    Ok(packages
        .into_iter()
        .filter(|p| plain_version(&p.version) && !p.name.is_empty())
        .collect())
}

/// The packages in `new` that `old` does not pin at the same version.
pub fn added(old: &BTreeSet<Package>, new: &BTreeSet<Package>) -> BTreeSet<Package> {
    new.difference(old).cloned().collect()
}

/// A semver-like version: digits first, then only version characters.
fn plain_version(version: &str) -> bool {
    version.starts_with(|c: char| c.is_ascii_digit())
        && version.len() <= 128
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-+_".contains(&b))
}

fn unquote(text: &str) -> &str {
    let text = text.trim();
    text.strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .or_else(|| text.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')))
        .unwrap_or(text)
}

fn cargo(text: &str) -> Vec<Package> {
    let mut out = vec![];
    let mut current: Option<(Option<String>, Option<String>, Option<String>)> = None;
    let mut flush = |entry: Option<(Option<String>, Option<String>, Option<String>)>| {
        if let Some((Some(name), Some(version), Some(source))) = entry
            && (source.starts_with("registry+") || source.starts_with("sparse+"))
        {
            out.push(Package {
                ecosystem: Ecosystem::Crates,
                name,
                version,
            });
        }
    };
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            flush(current.take());
            if line == "[[package]]" {
                current = Some((None, None, None));
            }
            continue;
        }
        let Some(entry) = current.as_mut() else {
            continue;
        };
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = unquote(value).to_string();
        match key.trim() {
            "name" => entry.0 = Some(value),
            "version" => entry.1 = Some(value),
            "source" => entry.2 = Some(value),
            _ => {}
        }
    }
    flush(current);
    out
}

fn npm(text: &str) -> Result<Vec<Package>, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("it is not valid JSON ({e})"))?;
    let mut out = vec![];
    if let Some(packages) = value["packages"].as_object() {
        for (path, entry) in packages {
            // An installed registry package records where it came from. The root,
            // workspace folders and links do not, so their private names never leave.
            let installed = entry["resolved"].is_string() || entry["integrity"].is_string();
            if path.is_empty() || !installed || entry["link"].as_bool() == Some(true) {
                continue;
            }
            // The key is a folder path; the package name is its last one or two parts.
            let mut parts = path.rsplit('/');
            let last = parts.next().unwrap_or_default();
            let tail = match parts.next() {
                Some(scope) if scope.starts_with('@') => format!("{scope}/{last}"),
                _ => last.to_string(),
            };
            let name = entry["name"].as_str().map_or(tail, String::from);
            if let Some(version) = entry["version"].as_str() {
                out.push(Package {
                    ecosystem: Ecosystem::Npm,
                    name,
                    version: version.into(),
                });
            }
        }
        return Ok(out);
    }
    fn walk(deps: &serde_json::Value, out: &mut Vec<Package>) {
        let Some(deps) = deps.as_object() else {
            return;
        };
        for (name, entry) in deps {
            if let Some(version) = entry["version"].as_str() {
                out.push(Package {
                    ecosystem: Ecosystem::Npm,
                    name: name.clone(),
                    version: version.into(),
                });
            }
            walk(&entry["dependencies"], out);
        }
    }
    walk(&value["dependencies"], &mut out);
    Ok(out)
}

/// `name@version` with an optional scope, as pnpm and yarn write it.
fn split_at_version(spec: &str) -> Option<(&str, &str)> {
    let at = spec.get(1..)?.find('@')? + 1;
    Some((&spec[..at], &spec[at + 1..]))
}

fn pnpm(text: &str) -> Vec<Package> {
    let mut out = vec![];
    let mut inside = false;
    for line in text.lines() {
        if !line.starts_with(' ') && !line.trim().is_empty() {
            inside = line.trim_end() == "packages:";
            continue;
        }
        if !inside || !line.starts_with("  ") || line.starts_with("   ") {
            continue;
        }
        let Some(key) = line.trim().strip_suffix(':') else {
            continue;
        };
        let key = unquote(key);
        let key = key.strip_prefix('/').unwrap_or(key);
        // Peer suffixes: `name@1.0.0(react@18.0.0)` or the older `_react@18.0.0`.
        let key = key.split('(').next().unwrap_or(key);
        let (name, version) = match split_at_version(key) {
            Some(found) => found,
            // pnpm 5 wrote `/name/1.0.0`.
            None => match key.rsplit_once('/') {
                Some(found) => found,
                None => continue,
            },
        };
        let version = version.split('_').next().unwrap_or(version);
        out.push(Package {
            ecosystem: Ecosystem::Npm,
            name: name.into(),
            version: version.into(),
        });
    }
    out
}

fn yarn(text: &str) -> Vec<Package> {
    let mut out = vec![];
    let mut name: Option<String> = None;
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        if !line.starts_with(' ') {
            name = None;
            let Some(head) = line.trim_end().strip_suffix(':') else {
                continue;
            };
            let first = unquote(head.split(',').next().unwrap_or_default());
            let Some((found, range)) = split_at_version(first) else {
                continue;
            };
            // Yarn 2 and later name the protocol. Only registry entries count.
            let (registry, found) = match range.split_once(':') {
                // An alias, `alias@npm:real@^1.0.0`, installs the real package.
                Some(("npm", rest)) => match split_at_version(rest) {
                    Some((real, _)) => (true, real),
                    None => (true, found),
                },
                Some(_) => (false, found),
                None => (true, found),
            };
            if registry {
                name = Some(found.to_string());
            }
            continue;
        }
        let Some(current) = name.as_ref() else {
            continue;
        };
        let line = line.trim();
        let version = line
            .strip_prefix("version:")
            .or_else(|| line.strip_prefix("version "));
        if let Some(version) = version {
            out.push(Package {
                ecosystem: Ecosystem::Npm,
                name: current.clone(),
                version: unquote(version).into(),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pins(kind: Kind, text: &str) -> Vec<String> {
        read(kind, text)
            .unwrap()
            .into_iter()
            .map(|p| format!("{}:{}@{}", p.ecosystem.osv(), p.name, p.version))
            .collect()
    }

    #[test]
    fn cargo_keeps_registry_crates_only() {
        let text = "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"left\"\nversion = \"1.2.3\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"00\"\n\n[[package]]\nname = \"right\"\nversion = \"0.4.0\"\nsource = \"git+https://example.com/right#abc\"\n\n[[package]]\nname = \"sparse\"\nversion = \"2.0.0\"\nsource = \"sparse+https://example.com/index/\"\n";
        assert_eq!(
            pins(Kind::Cargo, text),
            ["crates.io:left@1.2.3", "crates.io:sparse@2.0.0"]
        );
    }

    #[test]
    fn npm_reads_packages_and_old_dependencies() {
        // Test data lives outside src, so the core's sources stay free of package-manager paths.
        let v3 = include_str!("../../../adlc-next/tests/data/advisories/package-lock-v3.json");
        assert_eq!(
            pins(Kind::Npm, v3),
            ["npm:@s/b@2.0.0", "npm:a@1.0.0", "npm:real@3.0.0"]
        );
        let v1 = r#"{"lockfileVersion":1,"dependencies":{"a":{"version":"1.0.0","dependencies":{"b":{"version":"0.1.0"}}}}}"#;
        assert_eq!(pins(Kind::Npm, v1), ["npm:a@1.0.0", "npm:b@0.1.0"]);
        assert!(read(Kind::Npm, "{").is_err());
    }

    #[test]
    fn pnpm_reads_each_key_form() {
        let text = "lockfileVersion: '9.0'\n\nimporters:\n  .:\n    dependencies:\n      vite:\n        specifier: 7.3.8\n\npackages:\n  /old/1.0.0:\n    resolution: {integrity: sha512-a}\n  /vite@7.3.8:\n    resolution: {integrity: sha512-b}\n  '@scope/pkg@2.0.0':\n    resolution: {integrity: sha512-c}\n  peer@1.0.0(react@18.0.0):\n    resolution: {integrity: sha512-d}\n  legacy@1.0.0_react@18.0.0:\n    resolution: {integrity: sha512-e}\n\nsnapshots:\n  other@9.9.9: {}\n";
        assert_eq!(
            pins(Kind::Pnpm, text),
            [
                "npm:@scope/pkg@2.0.0",
                "npm:legacy@1.0.0",
                "npm:old@1.0.0",
                "npm:peer@1.0.0",
                "npm:vite@7.3.8"
            ]
        );
    }

    #[test]
    fn yarn_reads_classic_and_berry() {
        let classic = "# yarn lockfile v1\n\n\"@s/a@^1.0.0\", \"@s/a@^1.1.0\":\n  version \"1.2.0\"\n  resolved \"https://example.com/a\"\n\nb@^2:\n  version \"2.0.1\"\n";
        assert_eq!(pins(Kind::Yarn, classic), ["npm:@s/a@1.2.0", "npm:b@2.0.1"]);
        let berry = "__metadata:\n  version: 8\n\n\"c@npm:^3.0.0\":\n  version: 3.1.0\n  resolution: \"c@npm:3.1.0\"\n\n\"web@workspace:.\":\n  version: 0.0.0-use.local\n";
        assert_eq!(pins(Kind::Yarn, berry), ["npm:c@3.1.0"]);
    }

    #[test]
    fn yarn_reads_an_alias_as_its_real_package() {
        let classic = "# yarn lockfile v1\n\n\"alias@npm:real-pkg@^1.0.0\":\n  version \"1.2.0\"\n  resolved \"https://example.com/real-pkg\"\n\n\"scoped@npm:@s/real@^2\":\n  version \"2.0.1\"\n";
        assert_eq!(
            pins(Kind::Yarn, classic),
            ["npm:@s/real@2.0.1", "npm:real-pkg@1.2.0"]
        );
        let berry = "__metadata:\n  version: 8\n\n\"alias@npm:real-pkg@^1.0.0\":\n  version: 1.4.0\n  resolution: \"real-pkg@npm:1.4.0\"\n";
        assert_eq!(pins(Kind::Yarn, berry), ["npm:real-pkg@1.4.0"]);
    }

    #[test]
    fn added_keeps_only_new_versions() {
        let old = read(
            Kind::Yarn,
            "a@^1:\n  version \"1.0.0\"\nb@^1:\n  version \"1.0.0\"\n",
        )
        .unwrap();
        let new = read(
            Kind::Yarn,
            "a@^1:\n  version \"1.0.1\"\nb@^1:\n  version \"1.0.0\"\n",
        )
        .unwrap();
        let added: Vec<_> = added(&old, &new).into_iter().map(|p| p.version).collect();
        assert_eq!(added, ["1.0.1"]);
    }

    #[test]
    fn kind_comes_from_the_file_name() {
        assert_eq!(kind("web/yarn.lock"), Some(Kind::Yarn));
        assert_eq!(kind("npm-shrinkwrap.json"), Some(Kind::Npm));
        assert_eq!(kind("Cargo.toml"), None);
    }
}
