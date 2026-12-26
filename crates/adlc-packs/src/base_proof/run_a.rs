//! Run A and C1 commands, resolved against the tree that those runs use alone.
use crate::config::SelectedTest;
use crate::manifest::Pack;
use crate::{PackError, manifest, test_targets};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// How Run A selected what it ran (contract §6, "`base-proof`": Run A).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Control {
    /// Run A ran narrowed changed tests that the tree has.
    Narrowed,
    /// Every changed test is new, so Run A ran the nearest existing test file.
    Runnable,
    /// Every changed test is new with no existing test file, so Run A built only.
    BuildOnly,
    /// The command ran as configured.
    Configured,
}

impl Control {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Narrowed => "narrowed",
            Self::Runnable => "runnable-control",
            Self::BuildOnly => "build-only",
            Self::Configured => "configured",
        }
    }
}

/// One Run A command and the command Run B runs for it on a red base.
#[derive(Clone, Debug)]
pub(crate) struct Group {
    pub(crate) a: String,
    pub(crate) red_b: String,
    /// The changed test files that this Run A command covers.
    pub(crate) files: Vec<String>,
    /// Whether the runner form selected those files, so its result belongs to them.
    pub(crate) narrowed: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Resolved {
    pub(crate) groups: Vec<Group>,
    pub(crate) control: Control,
    pub(crate) control_files: Vec<String>,
}

/// Resolve the commands of Run A or C1 for `tests` against `base_root` and `base_files`.
/// `head_narrowed` holds the narrowed Run B commands at HEAD.
pub(crate) fn resolve(
    top: &Path,
    base_root: &Path,
    base_files: &BTreeSet<String>,
    selected: &SelectedTest,
    tests: &[String],
    base_commit: &str,
    head_narrowed: &[String],
) -> Result<Resolved, PackError> {
    let packs = manifest::builtin()?;
    let configured: Vec<String> = selected.commands().into_iter().map(str::to_owned).collect();
    let present: Vec<String> = tests
        .iter()
        .filter(|path| base_files.contains(path.as_str()))
        .cloned()
        .collect();
    if !present.is_empty() {
        let (resolved, mapped) =
            test_targets::for_changed_tests_mapped_at(top, selected, &present, base_commit);
        let mut commands: Vec<String> =
            resolved.commands().into_iter().map(str::to_owned).collect();
        add_nextest_zero_options(top, base_root, &present, base_files, &mut commands);
        let control = if commands == configured {
            Control::Configured
        } else {
            Control::Narrowed
        };
        let meta: Vec<(Vec<String>, bool)> = (0..commands.len())
            .map(|index| {
                mapped.get(index).map_or((Vec::new(), false), |entry| {
                    (entry.files.clone(), entry.narrowed)
                })
            })
            .collect();
        let groups = map_groups(&commands, head_narrowed, None, &meta);
        return Ok(Resolved {
            groups,
            control,
            control_files: Vec::new(),
        });
    }

    let head = test_targets::for_changed_tests_at(top, selected, tests, base_commit);
    let head_commands: Vec<String> = head.commands().into_iter().map(str::to_owned).collect();
    if head_commands == configured {
        let groups = configured
            .iter()
            .map(|command| Group {
                a: command.clone(),
                red_b: command.clone(),
                files: Vec::new(),
                narrowed: false,
            })
            .collect();
        return Ok(Resolved {
            groups,
            control: Control::Configured,
            control_files: Vec::new(),
        });
    }

    if let Some(controls) = runnable_controls(
        top,
        base_root,
        base_files,
        selected,
        tests,
        packs,
        &configured,
    ) {
        let resolved = test_targets::for_changed_tests_at(top, selected, &controls, base_commit);
        let commands: Vec<String> = resolved.commands().into_iter().map(str::to_owned).collect();
        if !commands.is_empty() && commands != configured {
            let mut union = controls.clone();
            union.extend(tests.iter().cloned());
            union.sort();
            union.dedup();
            let union_resolved =
                test_targets::for_changed_tests_at(top, selected, &union, base_commit);
            let union_commands: Vec<String> = union_resolved
                .commands()
                .into_iter()
                .map(str::to_owned)
                .collect();
            let groups = map_groups(&commands, &union_commands, Some(tests), &[]);
            return Ok(Resolved {
                groups,
                control: Control::Runnable,
                control_files: controls,
            });
        }
    }

    let rust_only = !configured.is_empty()
        && configured
            .iter()
            .all(|command| build_only(command).is_some());
    if rust_only {
        let groups = configured
            .iter()
            .filter_map(|command| build_only(command))
            .map(|command| Group {
                red_b: command.clone(),
                a: command,
                files: Vec::new(),
                narrowed: false,
            })
            .collect();
        return Ok(Resolved {
            groups,
            control: Control::BuildOnly,
            control_files: Vec::new(),
        });
    }

    for file in tests {
        crate::trace::narrow_fallback(format!("base-lacks:{file}"));
    }
    let groups = configured
        .iter()
        .map(|command| Group {
            a: command.clone(),
            red_b: command.clone(),
            files: Vec::new(),
            narrowed: false,
        })
        .collect();
    Ok(Resolved {
        groups,
        control: Control::Configured,
        control_files: Vec::new(),
    })
}

/// The build-only form of a Rust test command: the same packages and options, no target or
/// filter, and `--no-run`.
pub(crate) fn build_only(command: &str) -> Option<String> {
    if crate::nextest::is_nextest_run(command) {
        let base = command.split(" -E ").next().unwrap_or(command).trim_end();
        if base.contains("--no-run") {
            return Some(base.to_owned());
        }
        return Some(format!("{base} --no-run"));
    }
    if !is_cargo_test(command) {
        return None;
    }
    if command.contains("--no-run") {
        return Some(command.trim_end().to_owned());
    }
    let words = crate::command::words(command);
    let mut kept: Vec<String> = Vec::new();
    let mut skip = false;
    let mut at = 0;
    while at < words.len() {
        let word = words[at].as_str();
        at += 1;
        if skip {
            skip = false;
            continue;
        }
        if word == "--" {
            break;
        }
        if matches!(word, "--test" | "--bin" | "--example" | "--bench") {
            skip = true;
            continue;
        }
        if word == "--lib" {
            continue;
        }
        if let Some((flag, _)) = word.split_once('=')
            && matches!(flag, "--test" | "--bin" | "--example" | "--bench")
        {
            continue;
        }
        kept.push(crate::test_targets::shell_word(word));
    }
    if kept.is_empty() {
        return None;
    }
    Some(format!("{} --no-run", kept.join(" ")))
}

fn is_cargo_test(command: &str) -> bool {
    let words = crate::command::words(command);
    let Some(first) = words.first() else {
        return false;
    };
    if Path::new(first)
        .file_name()
        .and_then(|name| name.to_str())
        .is_none_or(|name| !matches!(name, "cargo" | "cargo.exe"))
    {
        return false;
    }
    let rest = if words.get(1).is_some_and(|word| word.starts_with('+')) {
        &words[2..]
    } else {
        &words[1..]
    };
    rest.first().is_some_and(|word| word == "test")
}

fn map_groups(
    commands: &[String],
    head: &[String],
    _added: Option<&[String]>,
    meta: &[(Vec<String>, bool)],
) -> Vec<Group> {
    commands
        .iter()
        .enumerate()
        .map(|(index, command)| {
            let base = command.strip_suffix(" --no-tests=pass").unwrap_or(command);
            let red_b = if let Some(found) = head
                .iter()
                .find(|head| head.as_str() == command || head.as_str() == base)
            {
                found.clone()
            } else if head.len() == 1 {
                head[0].clone()
            } else if let Some(found) = head
                .iter()
                .find(|head| head.starts_with(command) || command.starts_with(head.as_str()))
            {
                found.clone()
            } else if let Some(found) = head.iter().find(|head| head.starts_with(base)) {
                found.clone()
            } else {
                command.clone()
            };
            Group {
                a: command.clone(),
                red_b,
                files: meta
                    .get(index)
                    .map(|(files, _)| files.clone())
                    .unwrap_or_default(),
                narrowed: meta.get(index).is_some_and(|(_, narrowed)| *narrowed),
            }
        })
        .collect()
}

/// Add `--no-tests=pass` to a nextest Run A command that keeps a target but names a module
/// that the base lacks. Cargo test exits 0 for the same filter.
fn add_nextest_zero_options(
    top: &Path,
    base_root: &Path,
    present: &[String],
    base_files: &BTreeSet<String>,
    commands: &mut [String],
) {
    let mut modules: Vec<String> = Vec::new();
    for file in present {
        if !file.ends_with("/main.rs") {
            continue;
        }
        let Ok(before) = std::fs::read_to_string(base_root.join(file)) else {
            continue;
        };
        let Some(added) = test_targets::harness_added_modules(top, file, &before) else {
            continue;
        };
        for module_file in added {
            if base_files.contains(&module_file) {
                continue;
            }
            if let Some(name) = module_file
                .rsplit('/')
                .next()
                .and_then(|name| name.strip_suffix(".rs"))
            {
                modules.push(name.to_owned());
            }
        }
    }
    if modules.is_empty() {
        return;
    }
    for command in commands {
        if !crate::nextest::is_nextest_run(command) || command.contains("--no-tests") {
            continue;
        }
        if modules
            .iter()
            .any(|module| command.contains(&format!("test(/^{module}::/)")))
        {
            command.push_str(" --no-tests=pass");
        }
    }
}

fn runnable_controls(
    top: &Path,
    base_root: &Path,
    base_files: &BTreeSet<String>,
    selected: &SelectedTest,
    tests: &[String],
    packs: &[Pack],
    configured: &[String],
) -> Option<Vec<String>> {
    let mut controls: Vec<String> = Vec::new();
    for (command, paths) in selected.runs() {
        let patterns: Option<Vec<String>> = paths
            .as_ref()
            .map(|patterns| patterns.iter().map(|p| (*p).to_owned()).collect());
        let covered: Vec<&String> = tests
            .iter()
            .filter(|file| match &patterns {
                Some(patterns) => adlc_paths::glob::any_match(patterns, file),
                None => true,
            })
            .collect();
        if covered.is_empty() {
            continue;
        }
        let mut packages: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for file in &covered {
            let (kind, key) = package_of(command, file, base_root, base_files, packs)?;
            packages
                .entry(format!("{kind}:{key}"))
                .or_default()
                .push((*file).clone());
        }
        for files in packages.values() {
            let candidates = candidates_for(top, command, files, base_root, base_files, packs);
            let chosen = nearest(files, candidates)?;
            if !controls.contains(&chosen) {
                controls.push(chosen);
            }
        }
    }
    if controls.is_empty() || controls == configured {
        return None;
    }
    controls.sort();
    Some(controls)
}

fn package_of(
    command: &str,
    file: &str,
    base_root: &Path,
    base_files: &BTreeSet<String>,
    packs: &[Pack],
) -> Option<(&'static str, String)> {
    if is_rust_runner(command) {
        return Some(("rust", rust_dir(file)));
    }
    if is_js_runner(packs, file) {
        return Some(("js", package_folder(base_files, file)));
    }
    let pack = pack_for(packs, file)?;
    let kind = match pack.id.as_str() {
        "python" => "python",
        "ruby" => "ruby",
        _ => "other",
    };
    let dir = nearest_package_marker(base_files, file);
    if dir.starts_with('/') {
        return None;
    }
    let _ = base_root;
    Some((kind, dir))
}

fn is_rust_runner(command: &str) -> bool {
    is_cargo_test(command) || crate::nextest::is_nextest_run(command)
}

fn is_js_runner(packs: &[Pack], file: &str) -> bool {
    pack_for(packs, file).is_some_and(|pack| pack.id == "typescript")
}

fn pack_for<'a>(packs: &'a [Pack], file: &str) -> Option<&'a Pack> {
    packs.iter().find(|pack| pack.is_test(file))
}

fn rust_dir(file: &str) -> String {
    if let Some((dir, _)) = file.split_once("/tests/")
        && !dir.contains("/tests/")
    {
        return dir.to_owned();
    }
    if file.starts_with("tests/") {
        return String::new();
    }
    if let Some((dir, _)) = file.split_once("/src/")
        && !dir.contains("/src/")
    {
        return dir.to_owned();
    }
    String::new()
}

fn package_folder(base_files: &BTreeSet<String>, file: &str) -> String {
    let mut dir = file.rsplit_once('/').map_or("", |(dir, _)| dir);
    loop {
        let manifest = if dir.is_empty() {
            "package.json".to_owned()
        } else {
            format!("{dir}/package.json")
        };
        if base_files.contains(&manifest) {
            return dir.to_owned();
        }
        let Some((parent, _)) = dir.rsplit_once('/') else {
            if dir.is_empty() {
                return String::new();
            }
            dir = "";
            continue;
        };
        dir = parent;
    }
}

fn nearest_package_marker(base_files: &BTreeSet<String>, file: &str) -> String {
    const MARKERS: [&str; 7] = [
        "pyproject.toml",
        "setup.cfg",
        "setup.py",
        "go.mod",
        "Gemfile",
        "Cargo.toml",
        "package.json",
    ];
    let mut dir = file.rsplit_once('/').map_or("", |(dir, _)| dir);
    loop {
        for marker in MARKERS {
            let path = if dir.is_empty() {
                marker.to_owned()
            } else {
                format!("{dir}/{marker}")
            };
            if base_files.contains(&path) {
                return dir.to_owned();
            }
        }
        let Some((parent, _)) = dir.rsplit_once('/') else {
            if dir.is_empty() {
                return "/".to_owned();
            }
            dir = "";
            continue;
        };
        dir = parent;
    }
}

fn candidates_for(
    top: &Path,
    command: &str,
    changed: &[String],
    base_root: &Path,
    base_files: &BTreeSet<String>,
    packs: &[Pack],
) -> Vec<String> {
    let _ = base_root;
    let key = changed.first().map(String::as_str).unwrap_or("");
    let rust = is_rust_runner(command);
    let js = is_js_runner(packs, key);
    let dir = if rust {
        rust_dir(key)
    } else if js {
        package_folder(base_files, key)
    } else {
        nearest_package_marker(base_files, key)
    };
    let pack_id = if rust {
        "rust"
    } else if js {
        "typescript"
    } else {
        pack_for(packs, key).map_or("", |pack| pack.id.as_str())
    };
    let candidates: Vec<String> = base_files
        .iter()
        .filter(|path| {
            if rust {
                rust_dir(path) == dir
                    && is_rust_candidate(path)
                    && pack_for(packs, path).is_some_and(|pack| pack.id == "rust")
            } else {
                let same_package = if js {
                    package_folder(base_files, path) == dir
                } else {
                    nearest_package_marker(base_files, path) == dir
                };
                same_package
                    && !pack_id.is_empty()
                    && pack_for(packs, path).is_some_and(|pack| pack.id == pack_id)
            }
        })
        .cloned()
        .collect();
    if rust {
        let modules: Vec<String> = candidates
            .iter()
            .filter(|path| {
                test_targets::module_of(top, path).is_some()
                    || test_targets::library_test_file(top, path)
            })
            .cloned()
            .collect();
        if !modules.is_empty() {
            return modules;
        }
    }
    candidates
}

fn is_rust_candidate(path: &str) -> bool {
    let tail = path.split_once("/tests/").map_or_else(
        || path.strip_prefix("tests/").unwrap_or(""),
        |(_, tail)| tail,
    );
    if tail.contains('/') && tail.ends_with("/main.rs") {
        return false;
    }
    !tail.starts_with("support/") && !tail.contains("/support/")
}

fn nearest(changed: &[String], candidates: Vec<String>) -> Option<String> {
    candidates
        .into_iter()
        .min_by_key(|candidate| distance(changed, candidate))
}

fn distance(changed: &[String], candidate: &str) -> (std::cmp::Reverse<usize>, usize, String) {
    let best = changed
        .iter()
        .map(|file| {
            let a: Vec<&str> = file.split('/').collect();
            let b: Vec<&str> = candidate.split('/').collect();
            let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
            let extra = a.len() + b.len() - 2 * common;
            (std::cmp::Reverse(common), extra)
        })
        .min()
        .unwrap_or((std::cmp::Reverse(0), usize::MAX));
    (best.0, best.1, candidate.to_owned())
}
