//! Doctor's check of the `node` on PATH against the Node version that the repository's tests
//! need (§7.1, "Node version").
//!
//! The minimum is the first number of `engines.node` in the root `package.json`. The rule is
//! the one that a test which runs `node` uses: the first number of `node --version`, after an
//! optional `v`, must be at least the minimum. A version that the rule cannot read is too old.
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What `engines.node` in the root `package.json` asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Requirement {
    /// Node of this major version or newer.
    Major(u64),
    /// A value that doctor cannot read a lower bound from, as the file writes it.
    Unreadable(String),
}

/// What `engines.node` in `package_json` asks for, or `None` when the file is not JSON or sets
/// no `engines.node`. `*`, `x` and an empty range ask for no version, so they give `None` too.
///
/// `>=24`, `^24.1`, `~24`, `24.x` and `v24` give 24. With alternatives (`^22 || >=24`), the lowest
/// bound counts. A range with an upper bound alone, such as `<24`, is unreadable.
pub fn requirement(package_json: &str) -> Option<Requirement> {
    let value: serde_json::Value = serde_json::from_str(package_json).ok()?;
    let node = value.get("engines")?.get("node")?;
    let Some(range) = node.as_str() else {
        return Some(Requirement::Unreadable(node.to_string()));
    };
    if matches!(range.trim(), "" | "*" | "x") {
        return None;
    }
    let lowest = range
        .split("||")
        .map(|alternative| {
            let alternative = alternative.trim();
            if alternative.starts_with('<') {
                return None;
            }
            let bound = alternative.trim_start_matches(['>', '=', '^', '~', 'v', ' ']);
            let digits = bound.bytes().take_while(u8::is_ascii_digit).count();
            bound[..digits].parse::<u64>().ok()
        })
        .collect::<Option<Vec<u64>>>()
        .and_then(|majors| majors.into_iter().min());
    Some(match lowest {
        Some(major) => Requirement::Major(major),
        None => Requirement::Unreadable(range.to_owned()),
    })
}

/// The Node major version that `engines.node` in `package_json` asks for, or `None` when it asks
/// for none or doctor cannot read it.
pub fn minimum_major(package_json: &str) -> Option<u64> {
    match requirement(package_json)? {
        Requirement::Major(major) => Some(major),
        Requirement::Unreadable(_) => None,
    }
}

/// Doctor's `node` line when it cannot read `raw`, the value of `engines.node`. Never `ok`.
pub fn unreadable_line(raw: &str) -> String {
    format!(
        "node: warning: doctor cannot read a minimum Node version from engines.node {raw:?} in package.json, so it cannot check the node on PATH. Fix: set engines.node to a range with a lower bound, such as >=24, then run adlc-next doctor again"
    )
}

/// The first number of `version`, the output of `node --version`, read as the tests read it: an
/// optional `v`, then the number up to the first dot. `None` when that is not a number.
pub fn major(version: &str) -> Option<u64> {
    let version = version.trim();
    version
        .strip_prefix('v')
        .unwrap_or(version)
        .split('.')
        .next()
        .and_then(|major| major.parse::<u64>().ok())
}

/// Whether the Node that printed `version` is new enough for tests that need `minimum`.
pub fn new_enough(version: &str, minimum: u64) -> bool {
    major(version).is_some_and(|major| major >= minimum)
}

/// What doctor found about the `node` on PATH.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    /// PATH holds no `node`.
    Absent,
    /// `node --version` failed or did not answer within the probe limit.
    NoAnswer,
    /// Doctor did not run it: it is not at an absolute path outside the repository.
    NotRun,
    /// The first line of `node --version`.
    Version(String),
}

fn needs(minimum: u64) -> String {
    format!("the tests need Node {minimum} or newer (engines.node in package.json)")
}

/// Doctor's `node` line for tests that need Node `minimum`.
pub fn line(minimum: u64, found: &Found) -> String {
    let needs = needs(minimum);
    let fix = format!(
        "Fix: install Node {minimum} or newer and put it first on PATH, then run adlc-next doctor again"
    );
    match found {
        Found::Version(version) if new_enough(version, minimum) => {
            format!("node: ok (node on PATH is {version}; {needs})")
        }
        Found::Version(version) if major(version).is_none() => format!(
            "node: warning: node --version printed {version:?}, which is not a Node version, and {needs}. Tests that run node can fail for that reason. {fix}"
        ),
        Found::Version(version) => format!(
            "node: warning: node on PATH is {version}, and {needs}. Tests that run node can fail for that reason. {fix}"
        ),
        Found::Absent => format!("node: missing: PATH holds no node, and {needs}. {fix}"),
        Found::NoAnswer => format!(
            "node: missing: node on PATH did not answer node --version within 5 seconds, and {needs}. {fix}"
        ),
        Found::NotRun => format!(
            "node: warning: doctor cannot tell the version of node on PATH, because it runs only a program at an absolute path outside the repository, and {needs}"
        ),
    }
}

/// The line that doctor prints before the base test run when the `node` on PATH is too old for
/// tests that need Node `minimum`, or `None` when it is new enough, absent or not run. `newer`
/// holds each newer Node that doctor found in the usual install folders, with its version.
pub fn base_tests_line(minimum: u64, found: &Found, newer: &[(PathBuf, String)]) -> Option<String> {
    let Found::Version(version) = found else {
        return None;
    };
    if new_enough(version, minimum) {
        return None;
    }
    let flag = "--run-base-tests";
    let then = format!("then run adlc-next doctor {flag} again");
    let next = match newer.first() {
        Some((path, newer_version)) => {
            let folder = path.parent().unwrap_or(path).display();
            let others: Vec<String> = newer[1..]
                .iter()
                .map(|(path, version)| format!("{} ({version})", path.display()))
                .collect();
            let others = if others.is_empty() {
                String::new()
            } else {
                format!(" Doctor also found {}.", others.join(", "))
            };
            format!(
                "A newer Node is at {} ({newer_version}).{others} Fix: put {folder} first on PATH, {then}",
                path.display()
            )
        }
        None => format!(
            "Doctor found no newer Node in the usual install folders. Fix: install Node {minimum} or newer and put it first on PATH, {then}"
        ),
    };
    Some(format!(
        "base-tests: warning: node on PATH is {version}, and {}. Adapter tests and other tests that run node can fail for that reason and not for the code. {next}",
        needs(minimum)
    ))
}

/// The usual places of a Node install, as path patterns. A `*` component matches each entry of
/// that folder. `home` is the user's home folder.
pub fn install_patterns(home: Option<&Path>) -> Vec<PathBuf> {
    let mut patterns: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        if let Some(files) = std::env::var_os("ProgramFiles") {
            patterns.push(PathBuf::from(files).join("nodejs").join("node.exe"));
        }
        if let Some(home) = home {
            patterns.push(home.join("AppData/Roaming/nvm/*/node.exe"));
        }
        return patterns;
    }
    for fixed in [
        "/opt/*/bin/node",
        "/usr/local/bin/node",
        "/usr/bin/node",
        "/opt/homebrew/bin/node",
        "/opt/homebrew/opt/*/bin/node",
        "/usr/local/opt/*/bin/node",
    ] {
        patterns.push(PathBuf::from(fixed));
    }
    if let Some(home) = home {
        for relative in [
            ".nvm/versions/node/*/bin/node",
            ".volta/bin/node",
            ".local/share/fnm/node-versions/*/installation/bin/node",
            ".asdf/installs/nodejs/*/bin/node",
        ] {
            patterns.push(home.join(relative));
        }
    }
    patterns
}

/// The most files that doctor probes in the install folders.
const MOST_CANDIDATES: usize = 32;

/// The regular files that `patterns` name, with each `*` component expanded. Follows no `*`
/// match into a hidden folder.
pub fn candidates(patterns: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for pattern in patterns {
        let mut paths = vec![PathBuf::new()];
        for component in pattern.components() {
            let next = if component.as_os_str() == "*" {
                paths
                    .iter()
                    .filter_map(|path| std::fs::read_dir(path).ok())
                    .flat_map(|entries| entries.flatten())
                    .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
                    .map(|entry| entry.path())
                    .collect::<Vec<_>>()
            } else {
                paths.iter().map(|path| path.join(component)).collect()
            };
            paths = next;
        }
        paths.sort();
        for path in paths {
            if path.is_file() && !found.contains(&path) {
                found.push(path);
            }
        }
    }
    found.truncate(MOST_CANDIDATES);
    found
}

/// Each Node in `candidates` that answers `--version` with a version new enough for `minimum`,
/// newest first. `skip` is the `node` on PATH, which is not listed again. `probe` runs
/// `<path> --version` and gives its first line.
pub fn newer_installs(
    candidates: Vec<PathBuf>,
    skip: Option<&Path>,
    minimum: u64,
    probe: impl Fn(&Path) -> Option<String> + Sync,
) -> Vec<(PathBuf, String)> {
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let skip = skip.map(real);
    let mut seen = Vec::new();
    let candidates: Vec<PathBuf> = candidates
        .into_iter()
        .filter(|path| {
            let real = real(path);
            if skip.as_ref() == Some(&real) || seen.contains(&real) {
                return false;
            }
            seen.push(real);
            true
        })
        .collect();
    let probe = &probe;
    let mut newer: Vec<(PathBuf, String)> = std::thread::scope(|scope| {
        let runs: Vec<_> = candidates
            .into_iter()
            .map(|path| scope.spawn(move || probe(&path).map(|version| (path, version))))
            .collect();
        runs.into_iter()
            .filter_map(|run| run.join().ok().flatten())
            .filter(|(_, version)| new_enough(version, minimum))
            .collect()
    });
    newer.sort_by_key(|(path, version)| (std::cmp::Reverse(major(version)), path.clone()));
    newer
}

/// How long doctor waits for one `--version` probe of an installed Node.
pub const PROBE_LIMIT: Duration = Duration::from_secs(5);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimum_major_reads_the_lower_bound_of_engines_node() {
        for (range, minimum) in [
            (">=24", Some(24)),
            (">= 24.1.0", Some(24)),
            ("^24.1", Some(24)),
            ("~22.3", Some(22)),
            ("24.x", Some(24)),
            ("v20", Some(20)),
            ("^22 || >=24", Some(22)),
        ] {
            let json = format!(r#"{{"engines":{{"node":"{range}"}}}}"#);
            assert_eq!(minimum_major(&json), minimum, "{range}");
        }
        for range in ["<24", "latest", "lts/*", ">=x"] {
            let json = format!(r#"{{"engines":{{"node":"{range}"}}}}"#);
            assert_eq!(
                requirement(&json),
                Some(Requirement::Unreadable(range.into())),
                "{range}"
            );
        }
        assert_eq!(
            requirement(r#"{"engines":{"node":24}}"#),
            Some(Requirement::Unreadable("24".into()))
        );
        for json in [
            r#"{"name":"app"}"#,
            r#"{"engines":{"npm":">=10"}}"#,
            r#"{"engines":{"node":"*"}}"#,
            r#"{"engines":{"node":""}}"#,
            "not json",
        ] {
            assert_eq!(requirement(json), None, "{json}");
        }
    }

    #[test]
    fn newer_installs_skips_the_node_on_path_and_too_old_ones() {
        let dir = crate::testutil::temp_dir("node-installs");
        let make = |name: &str| {
            let path = dir.join(name);
            std::fs::write(&path, name).unwrap();
            path
        };
        let (path_node, old, new, newest) = (make("path"), make("v22"), make("v24"), make("v26"));
        let found = newer_installs(
            vec![
                path_node.clone(),
                old,
                new.clone(),
                newest.clone(),
                new.clone(),
            ],
            Some(&path_node),
            24,
            |path| match path.file_name()?.to_str()? {
                "path" => Some("v24.0.0".into()),
                "v22" => Some("v22.1.0".into()),
                "v24" => Some("v24.2.0".into()),
                "v26" => Some("v26.0.0".into()),
                _ => None,
            },
        );
        assert_eq!(
            found,
            vec![(newest, "v26.0.0".into()), (new, "v24.2.0".into())]
        );
    }

    #[test]
    fn candidates_expand_a_star_component_and_skip_hidden_folders() {
        let dir = crate::testutil::temp_dir("node-candidates");
        for folder in ["node24", "node22", ".hidden"] {
            std::fs::create_dir_all(dir.join(folder).join("bin")).unwrap();
            std::fs::write(dir.join(folder).join("bin/node"), "").unwrap();
        }
        std::fs::create_dir_all(dir.join("empty/bin")).unwrap();
        let found = candidates(&[dir.join("*/bin/node"), dir.join("node24/bin/node")]);
        assert_eq!(
            found,
            vec![dir.join("node22/bin/node"), dir.join("node24/bin/node")]
        );
    }
}
