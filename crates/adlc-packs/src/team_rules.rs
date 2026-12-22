//! Team rules: the `REVIEW.md` files and their `@file.md` imports, read from the
//! run's base commit only (contract §11.2, "Team rules").
//!
//! The working tree and the change under review never supply rule text. A rule
//! file that cannot be read safely is skipped with a notice. A skip never blocks
//! a review.
//!
//! Review packets, the planner and builder file, and team lint rules at static
//! checks all read team rules through this module.

use adlc_paths::glob;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

type Result<T> = std::result::Result<T, String>;

/// Redact secrets the same way review packets do.
pub(crate) fn scrub(text: &str) -> String {
    let known = adlc_evidence::labelled_known_from_env();
    let known: Vec<_> = known
        .iter()
        .map(|(label, value)| (*label, value.as_str()))
        .collect();
    adlc_evidence::scrub_with_kinds(text, &known)
}

/// Trusted git for reads: clone config cannot run programs.
pub(crate) fn git(top: &Path, args: &[&str]) -> Result<Vec<u8>> {
    // Several steps of one request read the same base entries and blobs.
    adlc_evidence::reuse_object_output(top, args, || uncached_git(top, args))
}

fn uncached_git(top: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let mut command =
        adlc_evidence::git_read_command(top).map_err(|e| format!("{} {}", e.message, e.next))?;
    let output = command
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| {
            format!("Cannot run git to read team rules: {e}. Fix the cause, then retry.")
        })?;
    if !output.status.success() {
        return Err("Git could not read team rules from the run base. Check the run base and repository, then retry.".into());
    }
    Ok(output.stdout)
}

pub(crate) fn object(id: &str) -> Result<()> {
    if !adlc_evidence::object_id(id) {
        return Err("Invalid team rules commit id. Restore the run base and retry.".into());
    }
    Ok(())
}

/// The name of a team rule file.
pub use adlc_signals::team_rules::{RULE_FILE, imports, resolve};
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
    /// The `REVIEW.md` that each guide belongs to: itself, or the rule file
    /// whose imports reached it first.
    pub governed_by: BTreeMap<String, String>,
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
    object(base)?;
    let listed = git(
        top,
        &[
            "-c",
            "core.quotePath=false",
            "ls-tree",
            "-r",
            "-z",
            "--name-only",
            base,
        ],
    )?;
    Ok(listed
        .split(|byte| *byte == 0)
        .filter_map(|name| std::str::from_utf8(name).ok())
        .filter(|name| *name == RULE_FILE || name.ends_with(&format!("/{RULE_FILE}")))
        .map(String::from)
        .collect())
}

/// Read the rule files `rules` and their imports from `base`.
pub fn read(top: &Path, base: &str, rules: &BTreeSet<String>) -> Result<TeamRules> {
    object(base)?;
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
                    out.governed_by.insert(path.clone(), path.clone());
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
            let root = out
                .governed_by
                .get(&from)
                .cloned()
                .unwrap_or_else(|| from.clone());
            out.governed_by.insert(path.clone(), root);
            queue.push_back((path, body));
        }
    }
    Ok(out)
}

/// The text of one file at `base`, or `None` when it is missing. A symlink, a
/// folder or text that is not UTF-8 is an error.
pub fn base_text(top: &Path, base: &str, path: &str) -> Result<Option<String>> {
    object(base)?;
    match entry(top, base, path)? {
        Entry::Missing => Ok(None),
        Entry::Blob { id, .. } => blob_text(top, &id)?.map(Some).ok_or_else(|| {
            format!(
                "{path} in the run base is not UTF-8 text. Fix it in a commit on the base branch."
            )
        }),
        Entry::Symlink | Entry::Other => Err(format!(
            "{path} in the run base is not a regular file. Make it a file on the base branch."
        )),
    }
}

/// The pull request template files that the core reads, in the order it tries them.
pub const PULL_REQUEST_TEMPLATES: &[&str] = &[
    ".github/pull_request_template.md",
    ".github/PULL_REQUEST_TEMPLATE.md",
    "docs/pull_request_template.md",
    "pull_request_template.md",
];
/// The folder of several pull request templates.
pub const PULL_REQUEST_TEMPLATE_FOLDER: &str = ".github/PULL_REQUEST_TEMPLATE";
/// The most bytes of a pull request template that the core reads.
pub const MAX_TEMPLATE_BYTES: u64 = 64 * 1024;

/// The pull request template of one base commit (contract §6, "`pull-request`: the guide
/// file").
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestTemplate {
    /// The template's repository path and its text with secrets redacted, when the base
    /// has exactly one template.
    pub file: Option<(String, String)>,
    /// The files of the template folder, when it holds more than one.
    pub choices: Vec<String>,
    /// One line for each template file that was skipped.
    pub notices: Vec<String>,
}

/// Read the pull request template of `base`. The first file of
/// [`PULL_REQUEST_TEMPLATES`] that is readable text wins. Without one, the only Markdown
/// file of [`PULL_REQUEST_TEMPLATE_FOLDER`] counts; several are listed as choices. A
/// symlink, a file over [`MAX_TEMPLATE_BYTES`] or text that is not UTF-8 is skipped with a
/// notice, as team rules are.
pub fn pull_request_template(top: &Path, base: &str) -> Result<PullRequestTemplate> {
    object(base)?;
    let mut out = PullRequestTemplate::default();
    let read = |path: &str, out: &mut PullRequestTemplate| -> Result<bool> {
        let skip = |why: &str| format!("Skipped the pull request template {path}: {why}.");
        match entry(top, base, path)? {
            Entry::Missing => Ok(false),
            Entry::Symlink => {
                out.notices
                    .push(skip("it is a symlink, and templates never follow symlinks"));
                Ok(false)
            }
            Entry::Other => {
                out.notices.push(skip("it is not a file in the run base"));
                Ok(false)
            }
            Entry::Blob { size, .. } if size > MAX_TEMPLATE_BYTES => {
                out.notices.push(skip(&format!(
                    "it is larger than {} KB",
                    MAX_TEMPLATE_BYTES / 1024
                )));
                Ok(false)
            }
            Entry::Blob { id, .. } => match blob_text(top, &id)? {
                Some(text) => {
                    out.file = Some((path.to_owned(), scrub(&text)));
                    Ok(true)
                }
                None => {
                    out.notices.push(skip("it is not UTF-8 text"));
                    Ok(false)
                }
            },
        }
    };
    for path in PULL_REQUEST_TEMPLATES {
        if read(path, &mut out)? {
            return Ok(out);
        }
    }
    let prefix = format!("{PULL_REQUEST_TEMPLATE_FOLDER}/");
    let mut files: Vec<String> = files_under(top, base, PULL_REQUEST_TEMPLATE_FOLDER)?
        .into_iter()
        .filter(|path| {
            path.strip_prefix(&prefix).is_some_and(|name| {
                !name.contains('/') && name.to_ascii_lowercase().ends_with(".md")
            })
        })
        .collect();
    files.sort();
    match files.as_slice() {
        [] => {}
        [only] => {
            read(only, &mut out)?;
        }
        _ => {
            if files.iter().any(|path| scrub(path) != *path) {
                out.notices.push(
                    "Skipped the pull request template folder: a file name needs secret redaction."
                        .into(),
                );
            } else {
                out.choices = files;
            }
        }
    }
    Ok(out)
}

/// The regular files under `folder` at `rev`, by repository path. Symlinks and
/// other entries are left out.
pub fn files_under(top: &Path, rev: &str, folder: &str) -> Result<Vec<String>> {
    object(rev)?;
    let listed = git(
        top,
        &[
            "-c",
            "core.quotePath=false",
            "--literal-pathspecs",
            "ls-tree",
            "-r",
            "-z",
            rev,
            "--",
            folder,
        ],
    )?;
    Ok(listed
        .split(|b| *b == 0)
        .filter_map(|record| std::str::from_utf8(record).ok())
        .filter_map(|record| {
            let (meta, name) = record.split_once('\t')?;
            (meta.starts_with("100644 blob ") || meta.starts_with("100755 blob "))
                .then(|| name.to_string())
        })
        .collect())
}

enum Entry {
    Missing,
    Symlink,
    Other,
    Blob { id: String, size: u64 },
}

/// The base tree entry at `path`. A path through a symlinked directory is missing.
fn entry(top: &Path, base: &str, path: &str) -> Result<Entry> {
    let listed = git(
        top,
        &[
            "--literal-pathspecs",
            "ls-tree",
            "-l",
            "-z",
            base,
            "--",
            path,
        ],
    )?;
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
    object(id)?;
    let bytes = git(top, &["cat-file", "blob", id])?;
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
