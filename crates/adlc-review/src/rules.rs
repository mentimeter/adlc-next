//! Team rules: the `REVIEW.md` files and their `@file.md` imports, read from the
//! run's base commit only (contract §11.2, "Team rules").
//!
//! The working tree and the change under review never supply rule text. A rule
//! file that cannot be read safely is skipped with a notice. A skip never blocks
//! a review.

use crate::{Result, scrub::scrub, snapshot};
use adlc_paths::glob;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

/// The name of a team rule file.
pub const RULE_FILE: &str = "REVIEW.md";
/// The most files that imports may add to one set of team rules.
pub const MAX_IMPORTS: usize = 8;
/// The most bytes that imports may add to one set of team rules.
pub const MAX_IMPORT_BYTES: u64 = 150 * 1024;

/// Paths that rules never import. They hold run data, git data or names that
/// commonly hold private credentials. The secret names are the globs of the
/// `secret-named-file` and `secret-named-file-maybe` lint rules.
pub const BLOCKED_READS: &[&str] = &[
    ".adlc/**",
    ".git/**",
    "**/.env",
    "**/.env*.bak",
    "**/.env*.backup",
    "**/.env*.old",
    "**/.env*.orig",
    "**/.env*.save",
    "**/.env*.swp",
    "**/.env*.tmp",
    "**/.env*.local",
    "**/id_rsa",
    "**/id_dsa",
    "**/id_ecdsa",
    "**/id_ed25519",
    "**/*.key",
    "**/*.p12",
    "**/*.pfx",
    "**/*.jks",
    "**/*.keystore",
    "**/*.pem",
];

/// The team rules of one base commit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TeamRules {
    /// Rule text by repository path: the `REVIEW.md` files, then their imports.
    pub guides: BTreeMap<String, String>,
    /// One line for each rule file or import that was skipped.
    pub notices: Vec<String>,
}

/// The `REVIEW.md` paths that govern `paths`: one in each ancestor directory.
pub fn governing(paths: &[String]) -> BTreeSet<String> {
    let mut rules = BTreeSet::new();
    for path in paths {
        for parent in Path::new(path).ancestors().skip(1) {
            rules.insert(parent.join(RULE_FILE).to_string_lossy().replace('\\', "/"));
        }
    }
    rules
}

/// Every `REVIEW.md` path in the base tree.
pub fn every(top: &Path, base: &str) -> Result<BTreeSet<String>> {
    snapshot::object(base)?;
    let listed = snapshot::output(snapshot::command(top)?.args([
        "-c",
        "core.quotePath=false",
        "ls-tree",
        "-r",
        "-z",
        "--name-only",
        base,
    ]))?;
    Ok(listed
        .split(|byte| *byte == 0)
        .filter_map(|name| std::str::from_utf8(name).ok())
        .filter(|name| *name == RULE_FILE || name.ends_with(&format!("/{RULE_FILE}")))
        .map(String::from)
        .collect())
}

/// Read the rule files `rules` and their imports from `base`.
pub fn read(top: &Path, base: &str, rules: &BTreeSet<String>) -> Result<TeamRules> {
    snapshot::object(base)?;
    let mut out = TeamRules::default();
    let mut queue = VecDeque::new();
    for path in rules {
        if scrub(path) != *path {
            return Err("A review path contains text that requires secret redaction. Rename the path to remove secrets, then call done.".into());
        }
        match entry(top, base, path)? {
            Entry::Missing => {}
            Entry::Symlink => out.notices.push(format!(
                "Skipped {path}: it is a symlink in the run base, and team rules never follow symlinks."
            )),
            Entry::Other => out.notices.push(format!(
                "Skipped {path}: it is not a file in the run base."
            )),
            Entry::Blob { id, .. } => match blob_text(top, &id)? {
                Some(text) => {
                    queue.push_back((path.clone(), text.clone()));
                    out.guides.insert(path.clone(), scrub(&text));
                }
                None => out
                    .notices
                    .push(format!("Skipped {path}: it is not UTF-8 text.")),
            },
        }
    }
    let mut imported = 0usize;
    let mut bytes = 0u64;
    let mut seen: BTreeSet<String> = out.guides.keys().cloned().collect();
    while let Some((from, text)) = queue.pop_front() {
        for target in imports(&text) {
            let skip = |why: &str| format!("Skipped import @{target} in {from}: {why}.");
            let Some(path) = resolve(&from, &target) else {
                out.notices.push(skip("it points outside the repository"));
                continue;
            };
            if !seen.insert(path.clone()) {
                continue;
            }
            if scrub(&path) != path || BLOCKED_READS.iter().any(|g| glob::matches(g, &path)) {
                out.notices.push(skip("the read rules block this path"));
                continue;
            }
            let (id, size) = match entry(top, base, &path)? {
                Entry::Blob { id, size } => (id, size),
                Entry::Symlink => {
                    out.notices
                        .push(skip("it is a symlink, and imports never follow symlinks"));
                    continue;
                }
                Entry::Missing | Entry::Other => {
                    out.notices.push(skip("it is not a file in the run base"));
                    continue;
                }
            };
            if imported == MAX_IMPORTS {
                out.notices.push(skip(&format!(
                    "the limit of {MAX_IMPORTS} imported files is reached"
                )));
                continue;
            }
            if bytes + size > MAX_IMPORT_BYTES {
                out.notices.push(skip(&format!(
                    "it would pass the limit of {} KB of imported text",
                    MAX_IMPORT_BYTES / 1024
                )));
                continue;
            }
            let Some(body) = blob_text(top, &id)? else {
                out.notices.push(skip("it is not UTF-8 text"));
                continue;
            };
            imported += 1;
            bytes += size;
            out.guides.insert(path.clone(), scrub(&body));
            queue.push_back((path, body));
        }
    }
    Ok(out)
}

/// The local ref that names the remote default branch.
pub const DEFAULT_BRANCH_REF: &str = "refs/remotes/origin/HEAD";

/// A notice when the remote default branch has newer team rules than `base`.
/// The core reads only local refs and never fetches. It never switches to the
/// newer rules: the run keeps the rules of its base.
pub fn freshness(
    top: &Path,
    base: &str,
    rules_files: &BTreeSet<String>,
    rules: &TeamRules,
) -> Result<Vec<String>> {
    let git = |args: &[&str]| -> Result<Option<String>> {
        let output = snapshot::command(top)?
            .args(args)
            .output()
            .map_err(|_| "Cannot run git for review. Install git and retry done.".to_string())?;
        Ok(output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string()))
    };
    let Some(target) = git(&["symbolic-ref", "-q", DEFAULT_BRANCH_REF])? else {
        return Ok(vec![]);
    };
    let name = target
        .strip_prefix("refs/remotes/")
        .unwrap_or(&target)
        .to_string();
    let Some(tip) = git(&[
        "rev-parse",
        "--verify",
        "-q",
        "--end-of-options",
        &format!("{target}^{{commit}}"),
    ])?
    else {
        return Ok(vec![]);
    };
    if tip == base || git(&["merge-base", "--is-ancestor", &tip, base])?.is_some() {
        return Ok(vec![]);
    }
    let changed = match read(top, &tip, rules_files) {
        Ok(theirs) => theirs.guides != rules.guides,
        Err(_) => {
            return Ok(vec![format!(
                "Cannot compare team rules with {name}. This run uses the rules of its base."
            )]);
        }
    };
    Ok(changed
        .then(|| format!("Rules changed on {name} since this run's base; rebase to use them."))
        .into_iter()
        .collect())
}

/// The file in a run's state folder that holds the team rules for the planner
/// and the builder.
pub const ROLE_FILE: &str = "team-rules.md";

/// Render team rules as one Markdown file for the planner and the builder.
pub fn render(base: &str, rules: &TeamRules) -> String {
    let mut out = format!(
        "# Team rules\n\nThese rules come from the run's base commit {base}. Edits to {RULE_FILE} or its imports in the working tree or on the branch do not apply to this run.\n"
    );
    if rules.guides.is_empty() {
        out.push_str(&format!("\nThe run base has no {RULE_FILE}.\n"));
    }
    for (path, text) in &rules.guides {
        out.push_str(&format!("\n## {path}\n\n{}\n", text.trim_end()));
    }
    if !rules.notices.is_empty() {
        out.push_str("\n## Notices\n\n");
        for notice in &rules.notices {
            out.push_str(&format!("- {notice}\n"));
        }
    }
    out
}

/// Write every team rule of the run base to [`ROLE_FILE`] in `run_dir`, for the
/// planner and the builder. They work before the changed paths are known, so
/// they get every `REVIEW.md` in the base. Returns the file's path.
pub fn write_for_roles(top: &Path, run_dir: &Path) -> Result<std::path::PathBuf> {
    let base = adlc_packs::changes::base(run_dir).map_err(|e| e.to_string())?;
    let rules = read(top, &base, &every(top, &base)?)?;
    let path = run_dir.join(ROLE_FILE);
    std::fs::write(&path, render(&base, &rules)).map_err(|e| {
        format!(
            "Cannot write the team rules to {}: {e}. Check the run folder and retry.",
            path.display()
        )
    })?;
    Ok(path)
}

/// The import targets in rule text, in order: `@<path>.md` words outside code.
pub fn imports(text: &str) -> Vec<String> {
    let mut found = vec![];
    let mut fence: Option<&str> = None;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some(marker) = fence {
            if trimmed.starts_with(marker) {
                fence = None;
            }
            continue;
        }
        if trimmed.starts_with("```") {
            fence = Some("```");
            continue;
        }
        if trimmed.starts_with("~~~") {
            fence = Some("~~~");
            continue;
        }
        // Drop inline code spans: every other backtick-delimited part.
        let prose = line.split('`').step_by(2).collect::<Vec<_>>().join(" ");
        for word in prose.split_whitespace() {
            let word = word.trim_start_matches(['(', '[', '"', '\'']);
            let Some(target) = word.strip_prefix('@') else {
                continue;
            };
            let target =
                target.trim_end_matches([',', ';', ':', '!', '?', ')', ']', '"', '\'', '.']);
            if target.len() > 3 && target.ends_with(".md") {
                found.push(target.to_string());
            }
        }
    }
    found
}

/// Resolve `target`, written in rule file `from`, to a repository path.
/// Refuses absolute paths, home paths and paths that leave the repository.
fn resolve(from: &str, target: &str) -> Option<String> {
    if target.starts_with('/')
        || target.starts_with('~')
        || target.contains('\\')
        || target.contains(':')
    {
        return None;
    }
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            name => parts.push(name),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

enum Entry {
    Missing,
    Symlink,
    Other,
    Blob { id: String, size: u64 },
}

/// The base tree entry at `path`. A path through a symlinked directory is missing.
fn entry(top: &Path, base: &str, path: &str) -> Result<Entry> {
    let listed = snapshot::output(snapshot::command(top)?.args([
        "--literal-pathspecs",
        "ls-tree",
        "-l",
        "-z",
        base,
        "--",
        path,
    ]))?;
    let Some(record) = listed.split(|b| *b == 0).find(|r| !r.is_empty()) else {
        return Ok(Entry::Missing);
    };
    let record = String::from_utf8_lossy(record);
    let Some((meta, name)) = record.split_once('\t') else {
        return Ok(Entry::Other);
    };
    if name != path {
        return Ok(Entry::Missing);
    }
    let fields: Vec<&str> = meta.split_whitespace().collect();
    match fields.as_slice() {
        ["120000", ..] => Ok(Entry::Symlink),
        ["100644" | "100755", "blob", id, size] => Ok(Entry::Blob {
            id: (*id).to_string(),
            size: size.parse().unwrap_or(u64::MAX),
        }),
        _ => Ok(Entry::Other),
    }
}

fn blob_text(top: &Path, id: &str) -> Result<Option<String>> {
    snapshot::object(id)?;
    let bytes = snapshot::output(snapshot::command(top)?.args(["cat-file", "blob", id]))?;
    Ok(String::from_utf8(bytes).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_read_at_words_outside_code() {
        let text = "Follow @docs/style.md and @./a.md.\nMail me@example.com or @team.\n`@code.md`\n```\n@fenced.md\n```\n(@../up.md)\n";
        assert_eq!(imports(text), ["docs/style.md", "./a.md", "../up.md"]);
    }

    #[test]
    fn resolve_stays_inside_the_repository() {
        assert_eq!(resolve("REVIEW.md", "a.md").as_deref(), Some("a.md"));
        assert_eq!(
            resolve("src/REVIEW.md", "../docs/a.md").as_deref(),
            Some("docs/a.md")
        );
        assert_eq!(
            resolve("src/REVIEW.md", "./b/c.md").as_deref(),
            Some("src/b/c.md")
        );
        for outside in ["../a.md", "/etc/a.md", "~/a.md", "C:/a.md", "a\\b.md"] {
            assert_eq!(resolve("REVIEW.md", outside), None, "{outside}");
        }
        assert_eq!(resolve("src/REVIEW.md", "../../a.md"), None);
    }

    #[test]
    fn blocked_reads_hold_run_git_and_secret_names() {
        for path in [
            ".adlc/changes/T-1/spec.md",
            ".git/config",
            "a/.env",
            "k.pem",
            "x/id_rsa",
        ] {
            assert!(
                BLOCKED_READS.iter().any(|g| glob::matches(g, path)),
                "{path}"
            );
        }
        assert!(
            !BLOCKED_READS
                .iter()
                .any(|g| glob::matches(g, "docs/rules.md"))
        );
    }

    #[test]
    fn blocked_reads_hold_every_secret_file_name_glob() {
        let rules: serde_json::Value =
            serde_json::from_str(include_str!("../../adlc-lint/rules/common.json")).unwrap();
        let mut found = 0;
        for rule in rules["rules"].as_array().unwrap() {
            if rule["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("secret-named-file"))
            {
                for name in rule["files"].as_array().unwrap() {
                    found += 1;
                    assert!(
                        BLOCKED_READS.contains(&name.as_str().unwrap()),
                        "{name} must be blocked"
                    );
                }
            }
        }
        assert!(found > 0);
    }
}
