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
            let old = &old[prefix..old.len() - suffix];
            let new = &new[prefix..new.len() - suffix];
            edit_distance(old, new).unwrap_or(old.len() + new.len()) as u64
        }
        _ => 0,
    }
}

/// The most removed and added lines that `edit_distance` looks for in one file.
const DIFF_CAP: usize = 2_000;

/// The number of lines to remove from `old` and add to `new` to turn one into the other, which
/// is `old + new - 2 * LCS`. This is the length of the shortest edit script (Myers). `None`
/// means it is longer than `DIFF_CAP`; the caller then counts every line of both sides.
fn edit_distance(old: &[&str], new: &[&str]) -> Option<usize> {
    let (n, m) = (old.len(), new.len());
    if n == 0 || m == 0 {
        return Some(n + m);
    }
    let max = (n + m).min(DIFF_CAP);
    // `reach[k + max + 1]` is the furthest `x` on diagonal `k = x - y`.
    let mut reach = vec![0usize; 2 * max + 3];
    let at = |k: isize| (k + max as isize + 1) as usize;
    for d in 0..=max as isize {
        for k in (-d..=d).step_by(2) {
            let mut x = if k == -d || (k != d && reach[at(k - 1)] < reach[at(k + 1)]) {
                reach[at(k + 1)]
            } else {
                reach[at(k - 1)] + 1
            };
            let mut y = (x as isize - k) as usize;
            while x < n && y < m && old[x] == new[y] {
                x += 1;
                y += 1;
            }
            reach[at(k)] = x;
            if x >= n && y >= m {
                return Some(d as usize);
            }
        }
    }
    None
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

    fn lines(range: std::ops::Range<usize>) -> Vec<String> {
        range.map(|i| format!("line {i}")).collect()
    }

    #[test]
    fn a_modified_file_counts_only_the_lines_that_differ() {
        let old = lines(0..512);
        let mut new = old.clone();
        new.drain(121..124);
        new.drain(407..412);
        let file = |old: &[String], new: &[String]| FileChange {
            path: "src/a.ts".into(),
            status: Status::Modified,
            old: Some(old.join("\n") + "\n"),
            new: Some(new.join("\n") + "\n"),
            binary: false,
            mode_changed: false,
            symlink_changed: false,
            old_link: false,
            new_link: false,
            generated: false,
        };
        assert_eq!(changed_lines(&file(&old, &new)), 8);
        // Moved and replaced lines count on both sides.
        let mut swapped = old.clone();
        swapped.swap(10, 400);
        assert_eq!(changed_lines(&file(&old, &swapped)), 4);
        // Past the cap the count is every line between the first and the last change.
        let big_old = lines(0..3_000);
        let big_new: Vec<String> = (0..3_000).map(|i| format!("new {i}")).collect();
        assert_eq!(changed_lines(&file(&big_old, &big_new)), 6_000);
    }
}
