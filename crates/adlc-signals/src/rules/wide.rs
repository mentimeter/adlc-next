//! `wide-change`: the amount of work a diff holds, by changed lines, files and modules.
use super::{
    dependency, docs, docs_type, fixture_path, generated_exempt, ignored, is_codeowners,
    non_production, signal, translations,
};
use crate::{Diff, FileChange, RepoRules, Signal, SignalId, Source, Status};
use std::collections::BTreeSet;

pub const LINES: u64 = 500;
pub const FILES: u64 = 20;
pub const MODULES: u64 = 3;

/// Counts used by `wide-change` and other diff-size rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WideCounts {
    pub lines: u64,
    pub files: u64,
    /// `None` means the manifests could not be read.
    pub modules: Option<u64>,
}

/// Count the diff with added-file lines at half weight, rounded up per file.
/// A rename counts as a deletion at the old path and an addition at the new path. A pure move
/// (see [`pure_move`]) counts nothing.
pub fn wide_counts(
    diff: &Diff,
    repo: &RepoRules,
    is_test: &dyn Fn(&str) -> bool,
    manifests: Option<&BTreeSet<String>>,
) -> WideCounts {
    counts(diff, repo, is_test, manifests, false)
}

/// Count the diff as [`wide_counts`] does, but count a move as one changed file, for
/// `wide-change-deep`. A move is a rename whose old and new paths both count; its lines are
/// the lines that differ between the two sides, as in a modified file.
fn deep_counts(diff: &Diff, repo: &RepoRules, is_test: &dyn Fn(&str) -> bool) -> WideCounts {
    counts(diff, repo, is_test, None, true)
}

fn counts(
    diff: &Diff,
    repo: &RepoRules,
    is_test: &dyn Fn(&str) -> bool,
    manifests: Option<&BTreeSet<String>>,
    fold_moves: bool,
) -> WideCounts {
    let mut files = 0u64;
    let mut lines = 0u64;
    let mut modules = BTreeSet::new();
    let mut add = |file: &FileChange| {
        if counted(file, repo, is_test) {
            files += 1;
            lines += changed_lines(file);
            if let Some(manifests) = manifests {
                modules.insert(module(&file.path, manifests));
            }
        }
    };
    for file in &diff.files {
        if let Some(from) = file.status.renamed_from() {
            if pure_move(file, repo, is_test) && !diff.generated_rename_sources.contains(from) {
                continue;
            }
            let mut old = file.clone();
            old.path = from.into();
            old.status = Status::Deleted;
            old.new = None;
            old.generated = diff.generated_rename_sources.contains(from);
            let mut new = file.clone();
            new.status = Status::Added;
            new.old = None;
            if fold_moves && counted(&old, repo, is_test) && counted(&new, repo, is_test) {
                let mut moved = file.clone();
                moved.status = Status::Modified;
                add(&moved);
            } else {
                add(&old);
                add(&new);
            }
        } else {
            add(file);
        }
    }
    WideCounts {
        lines,
        files,
        modules: manifests.map(|_| modules.len() as u64),
    }
}

/// Apply the original gate's wide-change rules to a chain without run-size evidence.
pub fn legacy_wide_change(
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
        let run_data = ignored(&file.path) && file.status.renamed_from().is_none_or(ignored);
        let name = file.path.rsplit('/').next().unwrap_or(&file.path);
        if run_data
            || docs(&file.path)
            || dependency::LOCKFILES.contains(&name)
            || (exempt && file.generated)
            || is_test(&file.path)
        {
            continue;
        }
        files += 1;
        // The old gate counted added files at full weight, and a rename as one file.
        lines += match (&file.status, &file.old, &file.new) {
            (Status::Added, _, new) => new.as_deref().map_or(0, |text| text.lines().count()) as u64,
            (Status::Renamed { .. }, Some(_), Some(_)) => {
                let mut modified = file.clone();
                modified.status = Status::Modified;
                changed_lines(&modified)
            }
            _ => changed_lines(file),
        };
        modules.insert(module(&file.path, manifests));
        if let Some(from) = file.status.renamed_from() {
            modules.insert(module(from, manifests));
        }
    }
    let limit = |set: Option<u64>, default: u64| set.map_or(default, |n| n.min(default));
    let over = [
        ("changed lines", lines, limit(repo.wide_lines, LINES)),
        ("files", files, limit(repo.wide_files, FILES)),
        (
            "modules",
            modules.len() as u64,
            limit(repo.wide_modules, MODULES),
        ),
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

/// Raises the review-level signal. Use [`wide_signals`] to also get the deep-level signal.
pub fn wide_change(
    diff: &Diff,
    repo: &RepoRules,
    is_test: &dyn Fn(&str) -> bool,
    manifests: Option<&BTreeSet<String>>,
) -> Option<Signal> {
    wide_signals(diff, repo, is_test, manifests)
        .into_iter()
        .find(|signal| signal.id == SignalId::WideChange)
}

/// Raises the review-level and, when applicable, the deep-level signal.
pub fn wide_signals(
    diff: &Diff,
    repo: &RepoRules,
    is_test: &dyn Fn(&str) -> bool,
    manifests: Option<&BTreeSet<String>>,
) -> Vec<Signal> {
    let counts = wide_counts(diff, repo, is_test, manifests);
    // A repository may set these limits within fixed bounds (contract §5, "Level limits").
    let (lines, files, modules_limit) = repo.wide_limits();
    let mut over = [
        ("changed lines", counts.lines, lines),
        ("files", counts.files, files),
    ]
    .into_iter()
    .filter(|(_, count, limit)| count > limit)
    .map(|(what, count, limit)| format!("{count} {what} (limit {limit})"))
    .collect::<Vec<_>>();
    match counts.modules {
        Some(modules) if modules > modules_limit => {
            over.push(format!("{modules} modules (limit {modules_limit})"));
        }
        None => over.push("unknown modules (cannot read package manifests)".into()),
        _ => {}
    }
    let mut signals = Vec::new();
    if !over.is_empty() {
        signals.push(signal(
            SignalId::WideChange,
            Source::Diff,
            format!("The change has {}", over.join(", ")),
        ));
    }
    // A move is mechanical, so it counts once toward the deep level (contract §5, "`wide-change`").
    let deep = deep_counts(diff, repo, is_test);
    let deep = [
        ("changed lines", deep.lines, 2_000),
        ("files", deep.files, 40),
    ]
    .into_iter()
    .filter(|(_, count, limit)| count > limit)
    .map(|(what, count, limit)| format!("{count} {what} (limit {limit})"))
    .collect::<Vec<_>>();
    if !deep.is_empty() {
        signals.push(signal(
            SignalId::WideChangeDeep,
            Source::Diff,
            format!("The change has {}", deep.join(", ")),
        ));
    }
    signals
}

/// Whether `path` is production code by its path alone (contract §5, "`wide-change`"). Run data,
/// CODEOWNERS files, docs and agent rule files, fixtures, snapshots, lockfiles, stories, files
/// that `is_test` matches and the paths of [`non_production`](super::non_production::non_production)
/// are not. The checks of the change itself stay in the count: a generated file, a version-only
/// or ignore-list-only edit and a translation-only edit count for nothing there either.
pub fn production_path(path: &str, repo: &RepoRules, is_test: &dyn Fn(&str) -> bool) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    // Reuse the documentation rule with a folded extension for instruction docs such as SKILL.MD.
    let folded_extension = path
        .rsplit_once('.')
        .map(|(stem, extension)| format!("{stem}.{}", extension.to_ascii_lowercase()));
    let document = docs_type(path)
        || folded_extension.as_deref().is_some_and(docs_type)
        || path
            .rsplit_once('.')
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("mdc"))
        || [".cursorrules", ".windsurfrules"]
            .iter()
            .any(|rule| name.eq_ignore_ascii_case(rule));
    !(ignored(path)
        || is_codeowners(path)
        || document
        || fixture_path(path)
        || path
            .rsplit_once('.')
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("snap"))
        || dependency::LOCKFILES.contains(&name)
        || non_production::story(path)
        || is_test(path)
        || non_production::non_production(path, repo))
}

/// Whether `file` is a pure move: a rename with the same bytes on both sides between two
/// production paths, with no mode or link change (contract §5, "`wide-change`"). A pure move
/// counts toward no level limit. A move with an edit, and a move from or to a path that is not
/// production code, count as before.
pub fn pure_move(file: &FileChange, repo: &RepoRules, is_test: &dyn Fn(&str) -> bool) -> bool {
    let Some(from) = file.status.renamed_from() else {
        return false;
    };
    let same_bytes = if file.binary {
        file.same_bytes
    } else {
        file.old.is_some() && file.old == file.new
    };
    same_bytes
        && !file.generated
        && !(file.mode_changed || file.symlink_changed || file.old_link || file.new_link)
        && production_path(from, repo, is_test)
        && production_path(&file.path, repo, is_test)
}

/// Whether `diff` holds a pure move whose source no generated mark of the base touches.
pub(crate) fn has_pure_move(diff: &Diff, repo: &RepoRules, is_test: &dyn Fn(&str) -> bool) -> bool {
    diff.files.iter().any(|file| {
        pure_move(file, repo, is_test)
            && file
                .status
                .renamed_from()
                .is_some_and(|from| !diff.generated_rename_sources.contains(from))
    })
}

fn counted(file: &FileChange, repo: &RepoRules, is_test: &dyn Fn(&str) -> bool) -> bool {
    if file.generated || !production_path(&file.path, repo, is_test) {
        return false;
    }
    // Content-only exemptions do not hide mode or link changes to production files.
    if file.mode_changed
        || file.status == Status::ModeOnly
        || file.symlink_changed
        || file.old_link
        || file.new_link
    {
        return true;
    }
    !(dependency::version_only(file)
        || non_production::ignore_list_only(file)
        || translations::translation_only(file, repo))
}

fn changed_lines(file: &FileChange) -> u64 {
    // A side without text counts no line. A binary file has text when it is UTF-8 or a code file.
    let count = |text: &Option<String>| text.as_deref().map_or(0, |t| t.lines().count());
    match (&file.status, &file.old, &file.new) {
        (Status::Added, _, new) => (count(new) as u64).div_ceil(2),
        (Status::Deleted, old, _) => count(old) as u64,
        (Status::Renamed { .. }, old, new) => (count(old) + count(new)) as u64,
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
            same_bytes: false,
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

        let diff = Diff {
            files: vec![file(&old, &new)],
            ..Diff::default()
        };
        let known = wide_counts(
            &diff,
            &RepoRules::default(),
            &|_| false,
            Some(&BTreeSet::new()),
        );
        let unknown = wide_counts(&diff, &RepoRules::default(), &|_| false, None);
        assert_eq!(
            known,
            WideCounts {
                lines: 8,
                files: 1,
                modules: Some(1)
            }
        );
        assert_eq!(
            unknown,
            WideCounts {
                modules: None,
                ..known
            }
        );

        let moved = |from: &str, to: &str, new: &str, mode_changed: bool| FileChange {
            path: to.into(),
            status: Status::Renamed { from: from.into() },
            old: Some("one\n".into()),
            new: Some(new.into()),
            binary: false,
            mode_changed,
            symlink_changed: false,
            old_link: false,
            new_link: false,
            generated: false,
            same_bytes: false,
        };
        // A pure move counts nothing; an edit, a mode change or a path that is not production
        // code makes it count both sides.
        for (name, file, expected) in [
            (
                "pure move",
                moved("a/x.ts", "b/x.ts", "one\n", false),
                (0, 0, 0),
            ),
            (
                "move with an edit",
                moved("a/x.ts", "b/x.ts", "two\n", false),
                (2, 2, 2),
            ),
            (
                "move with a mode change",
                moved("a/x.ts", "b/x.ts", "one\n", true),
                (2, 2, 2),
            ),
            (
                "move out of a test path",
                moved("tests/x.ts", "b/x.ts", "one\n", false),
                (1, 1, 1),
            ),
        ] {
            let diff = Diff {
                files: vec![file],
                ..Diff::default()
            };
            let counts = wide_counts(
                &diff,
                &RepoRules::default(),
                &|path| path.starts_with("tests/"),
                Some(&BTreeSet::new()),
            );
            assert_eq!(
                (counts.lines, counts.files, counts.modules),
                (expected.0, expected.1, Some(expected.2)),
                "{name}"
            );
        }

        let added = |path: &str, generated: bool, count: usize| FileChange {
            path: path.into(),
            status: Status::Added,
            old: None,
            new: Some(lines(0..count).join("\n")),
            binary: false,
            mode_changed: false,
            symlink_changed: false,
            old_link: false,
            new_link: false,
            generated,
            same_bytes: false,
        };
        let manifests = BTreeSet::new();
        let mut legacy_rules = RepoRules::default();
        legacy_rules.non_production.push(vec!["fixtures/**".into()]);
        for (name, files, expected) in [
            (
                "added at full weight",
                vec![added("src/new.rs", false, 501)],
                true,
            ),
            (
                "generated alone counts",
                vec![added("src/gen.rs", true, 501)],
                true,
            ),
            (
                "generated with other work is exempt",
                vec![added("src/gen.rs", true, 501), added("README.md", false, 1)],
                false,
            ),
            (
                "fixtures and configured non-production count",
                vec![added("fixtures/data.js", false, 501)],
                true,
            ),
            (
                "snapshots count",
                vec![added("src/data.snap", false, 501)],
                true,
            ),
            ("exact limit", vec![added("src/new.rs", false, 500)], false),
        ] {
            let diff = Diff {
                files,
                ..Diff::default()
            };
            assert_eq!(
                legacy_wide_change(&diff, &legacy_rules, &|_| false, Some(&manifests)).is_some(),
                expected,
                "{name}"
            );
        }
    }
}
