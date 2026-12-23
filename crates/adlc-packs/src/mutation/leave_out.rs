//! The related command of a form with `leaveOut` (contract, "Mutation: related tests"): the
//! selected command, without the tests of each package that cannot reach the mutated file.
//!
//! A package is a folder with the pack's manifest that names the package. A package can reach
//! the file when it holds the file, or when its manifest lists, directly or through other
//! packages, the package that holds the file. The core reads the manifests as text and runs
//! no code of the repository.
use crate::manifest::{DependencyList, LeaveOut};
use std::{collections::BTreeSet, path::Path};

use super::related::{Why, literal, manifest_text, nearest_package};

/// The most manifests that the core reads for one plan.
const MAX_MANIFESTS: usize = 512;
/// The most bytes that the core reads of one manifest.
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

pub(crate) const NO_NAME: Why = "the core cannot read the package name of the file";
pub(crate) const NO_SMALLER: Why =
    "the package listings name no smaller set of tests than the selected command";
const UNSAFE_WORD: Why = "a word of the test command cannot be passed on as one plain word";

/// One package of the repository: its folder (empty at the top), its folded name, and the
/// folded names that its manifest lists, or `None` when the core cannot read them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Package {
    folder: String,
    name: Option<String>,
    needs: Option<BTreeSet<String>>,
}

/// The words that leave out the tests of each package folder that cannot reach `file`, in
/// folder order. Each word is a literal shell word.
pub(crate) fn words(top: &Path, rule: &LeaveOut, file: &str) -> Result<Vec<String>, Why> {
    let (own, _) = nearest_package(top, file, &rule.package).ok_or(NO_NAME)?;
    let packages = packages(top, rule).ok_or(NO_SMALLER)?;
    let folders = left_out(&[own.as_str()], &packages);
    if folders.is_empty() {
        return Err(NO_SMALLER);
    }
    each_words(rule, &folders)
}

/// Why `build` runs the whole selected command of a form with `leaveOut` (contract §11.1,
/// "Left-out packages").
pub(crate) const EVERY_PACKAGE: Why =
    "every workspace package can reach a changed file, so the whole command runs";
pub(crate) const NO_PACKAGES: Why =
    "the core cannot read the workspace packages of the changed files, so the whole command runs";

/// The words that leave out the tests of each package folder that no file of `files` can
/// reach, for `build`. `Err` gives why no package is left out: the whole command then runs.
pub(crate) fn build_words(
    top: &Path,
    rule: &LeaveOut,
    files: &[String],
) -> Result<Vec<String>, Why> {
    let owns = files
        .iter()
        .map(|file| nearest_package(top, file, &rule.package).map(|(own, _)| own))
        .collect::<Option<BTreeSet<String>>>()
        .ok_or(NO_PACKAGES)?;
    let packages = packages(top, rule).ok_or(NO_PACKAGES)?;
    let folders = left_out(
        &owns.iter().map(String::as_str).collect::<Vec<_>>(),
        &packages,
    );
    if folders.is_empty() {
        return Err(EVERY_PACKAGE);
    }
    each_words(rule, &folders)
}

/// The words of `each` for each folder of `folders`, each a literal shell word.
fn each_words(rule: &LeaveOut, folders: &[String]) -> Result<Vec<String>, Why> {
    let mut words = Vec::new();
    for folder in folders {
        for word in &rule.each {
            words.push(literal(&word.replace("{dir}", folder)).ok_or(UNSAFE_WORD)?);
        }
    }
    Ok(words)
}

/// The folders of the packages that cannot reach a file of a package in `owns`. A folder that
/// holds a package that can reach one, and the top folder, are never left out. A folder inside
/// another left-out folder is not named again.
fn left_out(owns: &[&str], packages: &[Package]) -> Vec<String> {
    let mut related: BTreeSet<&str> = owns.iter().copied().collect();
    let mut names: BTreeSet<&str> = packages
        .iter()
        .filter(|package| owns.contains(&package.folder.as_str()))
        .filter_map(|package| package.name.as_deref())
        .collect();
    // A package that lists a related package, or whose list the core cannot read, is related.
    loop {
        let before = related.len();
        for package in packages {
            if related.contains(package.folder.as_str()) {
                continue;
            }
            let reaches = package
                .needs
                .as_ref()
                .is_none_or(|needs| needs.iter().any(|need| names.contains(need.as_str())));
            if reaches {
                related.insert(&package.folder);
                if let Some(name) = &package.name {
                    names.insert(name);
                }
            }
        }
        if related.len() == before {
            break;
        }
    }
    let holds = |outer: &str, inner: &str| {
        outer.is_empty()
            || inner == outer
            || inner
                .strip_prefix(outer)
                .is_some_and(|rest| rest.starts_with('/'))
    };
    let candidates: Vec<&str> = packages
        .iter()
        .map(|package| package.folder.as_str())
        .filter(|folder| !folder.is_empty())
        .filter(|folder| !related.iter().any(|kept| holds(folder, kept)))
        .collect();
    let mut folders: Vec<String> = candidates
        .iter()
        .filter(|folder| {
            !candidates
                .iter()
                .any(|outer| outer != *folder && holds(outer, folder))
        })
        .map(|folder| (*folder).to_owned())
        .collect();
    folders.sort();
    folders.dedup();
    folders
}

/// Every package of the repository: each manifest file that Git tracks, or that is new and not
/// ignored. `None` when Git cannot list them or there are too many.
fn packages(top: &Path, rule: &LeaveOut) -> Option<Vec<Package>> {
    let out = crate::changes::git(
        top,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )
    .ok()?;
    if !out.status.success() {
        return None;
    }
    let mut seen = BTreeSet::new();
    let mut packages = Vec::new();
    for path in out.stdout.split(|byte| *byte == 0) {
        let path = std::str::from_utf8(path).ok()?;
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        if name != rule.package.manifest || !seen.insert(folder.to_owned()) {
            continue;
        }
        if seen.len() > MAX_MANIFESTS {
            return None;
        }
        // A manifest that is gone, too large, or no regular file reads as one that needs any
        // package, so its folder is never left out.
        let text = std::fs::symlink_metadata(top.join(path))
            .ok()
            .filter(|meta| meta.is_file() && meta.len() <= MAX_MANIFEST_BYTES)
            .and_then(|_| std::fs::read_to_string(top.join(path)).ok());
        let Some(text) = text else {
            packages.push(Package {
                folder: folder.to_owned(),
                name: None,
                needs: None,
            });
            continue;
        };
        packages.push(Package {
            folder: folder.to_owned(),
            name: manifest_text(&text, &rule.package)
                .filter(|name| {
                    !name.is_empty()
                        && name
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                })
                .map(|name| fold(&name)),
            needs: needs(&text, &rule.dependencies),
        });
    }
    Some(packages)
}

/// A package name in the form in which two spellings of one name are equal: lower case, and
/// each run of `-`, `_` and `.` as one `-`.
fn fold(name: &str) -> String {
    let mut folded = String::with_capacity(name.len());
    let mut separator = false;
    for c in name.chars() {
        if matches!(c, '-' | '_' | '.') {
            separator = true;
            continue;
        }
        if separator && !folded.is_empty() {
            folded.push('-');
        }
        separator = false;
        folded.push(c.to_ascii_lowercase());
    }
    folded
}

/// The folded package names that the lists `lists` of the manifest `text` name. Each list is
/// an array of texts, such as `dependencies = ["billing>=1", "shipping"]`, and each text starts
/// with a package name. `None` when a list has a form that the core does not read.
fn needs(text: &str, lists: &[DependencyList]) -> Option<BTreeSet<String>> {
    let mut found = BTreeSet::new();
    let mut table: Option<String> = None;
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if trimmed.starts_with("[[") {
            table = None;
            continue;
        }
        if let Some(header) = trimmed.strip_prefix('[') {
            let (name, rest) = header.split_once(']')?;
            let rest = rest.trim();
            if !rest.is_empty() && !rest.starts_with('#') {
                return None;
            }
            table = Some(name.trim().to_owned());
            continue;
        }
        let Some(current) = table.as_deref() else {
            continue;
        };
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim().trim_matches(['"', '\'']);
        let wanted = lists.iter().any(|list| {
            list.table == current && list.key.as_deref().is_none_or(|wanted| wanted == key)
        });
        if !wanted || key.starts_with('#') {
            continue;
        }
        let value = value.trim_start();
        if !value.starts_with('[') {
            return None;
        }
        // The array can go on over the next lines until its brackets close.
        let mut array = value.to_owned();
        while !closed(&array)? {
            array.push('\n');
            array.push_str(lines.next()?);
        }
        for text in strings(&array)? {
            let text = text.trim_start();
            let name: String = text
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                .collect();
            if name.is_empty() {
                return None;
            }
            found.insert(fold(&name));
        }
    }
    Some(found)
}

/// Whether the array that starts `text` closes in it. `None` for a form that the core does not
/// read, such as a text in three quotes.
fn closed(text: &str) -> Option<bool> {
    Some(scan(text)?.0)
}

/// The texts in quotes in the array that starts `text`, at any depth.
fn strings(text: &str) -> Option<Vec<String>> {
    let (closed, texts) = scan(text)?;
    closed.then_some(texts)
}

/// Reads `text` from its opening `[`: whether the brackets close, and the texts in quotes up
/// to there. Comments end at the line end.
fn scan(text: &str) -> Option<(bool, Vec<String>)> {
    if text.contains("\"\"\"") || text.contains("'''") {
        return None;
    }
    let mut depth = 0usize;
    let mut texts = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '[' | '{' => depth += 1,
            ']' | '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some((true, texts));
                }
            }
            '#' => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '"' => {
                let mut value = String::new();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => value.push(chars.next()?),
                        '\n' => return None,
                        c => value.push(c),
                    }
                }
                texts.push(value);
            }
            '\'' => {
                let mut value = String::new();
                loop {
                    match chars.next()? {
                        '\'' => break,
                        '\n' => return None,
                        c => value.push(c),
                    }
                }
                texts.push(value);
            }
            _ => {}
        }
    }
    Some((false, texts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lists() -> Vec<DependencyList> {
        crate::manifest::builtin()
            .unwrap()
            .iter()
            .find(|pack| pack.id == "python")
            .and_then(|pack| pack.mutation.related.first())
            .and_then(|form| form.leave_out.clone())
            .expect("the python pack has a leaveOut form")
            .dependencies
    }

    #[test]
    fn a_manifest_lists_the_names_it_needs_or_reads_as_unclear() {
        let none: &[&str] = &[];
        // Each row: the manifest text, then the folded names, or `None` when the core cannot
        // read a list and so treats the package as one that needs every package.
        let rows: &[(&str, Option<&[&str]>)] = &[
            ("[project]\nname = \"a\"\n", Some(none)),
            (
                "[project]\nname = \"a\"\ndependencies = [\"Billing>=1\", 'ship_ping[fast]; python_version>\"3\"']\n",
                Some(&["billing", "ship-ping"]),
            ),
            (
                "[project]\ndependencies = [\n  \"billing\", # the invoices\n  \"Zones.Core @ file:///z\",\n]\n",
                Some(&["billing", "zones-core"]),
            ),
            (
                "[project.optional-dependencies]\nfast = [\"speed\"]\nslow = [\"turtle\"]\n",
                Some(&["speed", "turtle"]),
            ),
            (
                "[dependency-groups]\ndev = [\"pytest>=8\", {include-group = \"lint\"}]\nlint = [\"ruff\"]\n",
                Some(&["lint", "pytest", "ruff"]),
            ),
            // Other tables and keys do not count.
            (
                "[tool.other]\ndependencies = [\"billing\"]\n[project]\nrequires-python = \">=3.10\"\n",
                Some(none),
            ),
            ("[project]\ndependencies = \"billing\"\n", None),
            ("[project]\ndependencies = [\"\"]\n", None),
            ("[project]\ndependencies = [\"\"\"billing\"\"\"]\n", None),
            ("[project]\ndependencies = [\"billing\",\n", None),
            ("[project] x\ndependencies = []\n", None),
        ];
        for (text, expected) in rows {
            let expected =
                expected.map(|names| names.iter().map(|name| (*name).to_owned()).collect());
            assert_eq!(needs(text, &lists()), expected, "{text}");
        }
    }

    #[test]
    fn only_folders_that_cannot_reach_the_file_are_left_out() {
        let package = |folder: &str, name: Option<&str>, needs: Option<&[&str]>| Package {
            folder: folder.into(),
            name: name.map(str::to_owned),
            needs: needs.map(|names| names.iter().map(|name| (*name).to_owned()).collect()),
        };
        let workspace = vec![
            package("", Some("shop"), Some(&["billing", "shipping"])),
            package("packages/billing", Some("billing"), Some(&[])),
            package("packages/shipping", Some("shipping"), Some(&[])),
            package("packages/zones", Some("zones"), Some(&["shipping"])),
            package("packages/tools", Some("tools"), None),
            package("packages/docs", None, Some(&[])),
            package("packages/docs/inner", Some("inner"), Some(&["billing"])),
            package("apps/web", Some("web"), Some(&["zones"])),
            package("apps/web/plugin", Some("plugin"), Some(&[])),
        ];
        // Each row: the folders of the changed files' packages, then the left-out folders.
        let rows: &[(&[&str], &[&str])] = &[
            (
                &["packages/billing"],
                &["apps/web", "packages/shipping", "packages/zones"],
            ),
            (
                &["packages/shipping"],
                &["apps/web/plugin", "packages/billing", "packages/docs"],
            ),
            // Two changed packages keep every package that reaches either one.
            (
                &["packages/billing", "packages/shipping"],
                &["apps/web/plugin"],
            ),
            (
                &["apps/web/plugin"],
                &[
                    "packages/billing",
                    "packages/docs",
                    "packages/shipping",
                    "packages/zones",
                ],
            ),
            (
                &[""],
                &[
                    "apps/web",
                    "packages/billing",
                    "packages/docs",
                    "packages/shipping",
                    "packages/zones",
                ],
            ),
        ];
        for (owns, expected) in rows {
            assert_eq!(left_out(owns, &workspace), *expected, "{owns:?}");
        }
    }
}
