//! `wide-change`: the amount of work a diff holds, by changed lines, files and modules.
use super::{dependency, docs, generated_exempt, ignored, signal};
use crate::{Diff, FileChange, RepoRules, Signal, SignalId, Source, Status};
use std::collections::BTreeSet;

pub const LINES: u64 = 500;
pub const FILES: u64 = 20;
pub const MODULES: u64 = 3;

/// Raises `wide-change` when the counted part of the diff passes a limit.
///
/// Tests, docs, lockfiles, generated files and run data are not counted. A module is the
/// nearest folder that holds a manifest in `manifests`, or a path's first folder when none
/// does. `None` means the manifests could not be read, which adds the signal.
pub fn wide_change(
    diff: &Diff,
    repo: &RepoRules,
    is_test: &dyn Fn(&str) -> bool,
    manifests: Option<&BTreeSet<String>>,
) -> Option<Signal> {
    let Some(manifests) = manifests else {
        return Some(signal(
            SignalId::WideChange,
            Source::Diff,
            "Cannot read the package manifests to count modules; added conservatively",
        ));
    };
    let exempt = generated_exempt(diff);
    let mut files = 0u64;
    let mut lines = 0u64;
    let mut modules = BTreeSet::new();
    for file in &diff.files {
        if !counted(file, exempt, is_test) {
            continue;
        }
        files += 1;
        lines += changed_lines(file);
        modules.insert(module(&file.path, manifests));
        if let Some(from) = file.status.renamed_from() {
            modules.insert(module(from, manifests));
        }
    }
    let modules = modules.len() as u64;
    let limit = |set: Option<u64>, default: u64| set.map_or(default, |n| n.min(default));
    let over = [
        ("changed lines", lines, limit(repo.wide_lines, LINES)),
        ("files", files, limit(repo.wide_files, FILES)),
        ("modules", modules, limit(repo.wide_modules, MODULES)),
    ]
    .into_iter()
    .filter(|(_, count, limit)| count > limit)
    .map(|(what, count, limit)| format!("{count} {what} (limit {limit})"))
    .collect::<Vec<_>>();
    (!over.is_empty()).then(|| {
        signal(
            SignalId::WideChange,
            Source::Diff,
            format!("The change has {}", over.join(", ")),
        )
    })
}

fn counted(file: &FileChange, generated_exempt: bool, is_test: &dyn Fn(&str) -> bool) -> bool {
    let run_data = ignored(&file.path) && file.status.renamed_from().is_none_or(ignored);
    let name = file.path.rsplit('/').next().unwrap_or(&file.path);
    let skipped = run_data
        || docs(&file.path)
        || dependency::LOCKFILES.contains(&name)
        || (generated_exempt && file.generated)
        || is_test(&file.path);
    !skipped
}

fn changed_lines(file: &FileChange) -> u64 {
    // A side without text counts no line. A binary file has text when it is UTF-8 or a code file.
    let count = |text: &Option<String>| text.as_deref().map_or(0, |t| t.lines().count());
    match (&file.status, &file.old, &file.new) {
        (Status::Added, _, new) => count(new) as u64,
        (Status::Deleted, old, _) => count(old) as u64,
        (_, Some(old), Some(new)) => {
            let old: Vec<_> = old.lines().collect();
            let new: Vec<_> = new.lines().collect();
            let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
            let suffix = old[prefix..]
                .iter()
                .rev()
                .zip(new[prefix..].iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
            (old.len() - prefix - suffix + new.len() - prefix - suffix) as u64
        }
        _ => 0,
    }
}

fn module(path: &str, manifests: &BTreeSet<String>) -> String {
    let mut dir = path;
    while let Some((parent, _)) = dir.rsplit_once('/') {
        if manifests.contains(parent) {
            return parent.into();
        }
        dir = parent;
    }
    if manifests.contains("") {
        return String::new();
    }
    path.split_once('/').map_or("", |(first, _)| first).into()
}

/// The folders, relative to the repository root, that hold `package.json` or `Cargo.toml`.
/// The root is `""`.
pub fn manifest_dirs<'a>(paths: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    paths
        .into_iter()
        .filter_map(|path| {
            let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
            ["package.json", "Cargo.toml"]
                .contains(&name)
                .then(|| dir.to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modules_use_the_nearest_manifest_then_the_first_folder() {
        let manifests = manifest_dirs(["package.json", "packages/a/package.json"]);
        assert_eq!(module("packages/a/src/x.ts", &manifests), "packages/a");
        assert_eq!(module("packages/b/src/x.ts", &manifests), "");
        let none = BTreeSet::new();
        assert_eq!(module("packages/b/src/x.ts", &none), "packages");
        assert_eq!(module("x.ts", &none), "");
    }
}
