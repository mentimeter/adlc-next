//! External rule packs read from a base commit only (contract §11.2, "External rule
//! packs"). The core and the gate read the packs of a run base through this module.
//!
//! The reader uses the same trusted git reads as team rules ([`crate::team_rules`]): it lists
//! and reads objects of the base commit and never reads the working tree. It never follows
//! a symlink, and it refuses paths that the read rules block. The checks of the pack's
//! content are in [`crate::external`].

use crate::PackError;
use crate::external::{self, External, Loaded, MAX_BYTES, MAX_FILES};
use crate::rule_packs::Choice;
use crate::team_rules::{BLOCKED_READS, git, object, scrub};
use adlc_paths::glob;
use std::collections::BTreeMap;
use std::path::Path;

type Result<T> = std::result::Result<T, String>;

fn text(top: &Path, args: &[&str]) -> Result<String> {
    String::from_utf8(git(top, args)?)
        .map_err(|_| "A base file is not UTF-8. Use UTF-8 text and retry.".into())
}

/// The config file of a repository.
pub const CONFIG: &str = ".adlc/config.json";

fn blocked(path: &str) -> bool {
    scrub(path) != path || BLOCKED_READS.iter().any(|g| glob::matches(g, path))
}

/// One record of `git ls-tree -l -z`: mode, object id, size and name.
fn records(listed: &[u8]) -> Vec<(String, String, u64, String)> {
    listed
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
        .filter_map(|record| {
            let record = String::from_utf8_lossy(record);
            let (meta, name) = record.split_once('\t')?;
            let fields: Vec<&str> = meta.split_whitespace().collect();
            let mode = fields.first()?.to_string();
            let id = fields.get(2).copied().unwrap_or_default().to_string();
            let size = fields
                .get(3)
                .and_then(|size| size.parse().ok())
                .unwrap_or(0);
            Some((mode, id, size, name.to_string()))
        })
        .collect()
}

/// The files of the pack folder `path` at `base`, by path inside the folder.
///
/// The outer error is a git failure. The inner error is the reason that refuses the pack:
/// a missing folder, a symlink anywhere on the way or inside, a blocked path, or a folder
/// over the limits.
pub fn read_folder(
    top: &Path,
    base: &str,
    path: &str,
) -> Result<std::result::Result<BTreeMap<String, Vec<u8>>, String>> {
    object(base)?;
    if !external::path_valid(path) {
        return Ok(Err(format!(
            "The pack folder `{path}` is not inside the repository."
        )));
    }
    if blocked(path) || blocked(&format!("{path}/{}", external::MANIFEST)) {
        return Ok(Err(format!(
            "The read rules block the pack folder `{path}`."
        )));
    }
    let parts: Vec<&str> = path.split('/').collect();
    for end in 1..=parts.len() {
        let prefix = parts[..end].join("/");
        let listed = git(
            top,
            &[
                "--literal-pathspecs",
                "ls-tree",
                "-l",
                "-z",
                base,
                "--",
                &prefix,
            ],
        )?;
        let found = records(&listed)
            .into_iter()
            .find(|record| record.3 == prefix);
        match found.as_ref().map(|record| record.0.as_str()) {
            Some("040000") => {}
            Some("120000") => {
                return Ok(Err(format!(
                    "`{prefix}` is a symlink in the run base, and packs never follow symlinks."
                )));
            }
            Some(_) => {
                return Ok(Err(format!("`{prefix}` is not a folder in the run base.")));
            }
            None => {
                return Ok(Err(format!(
                    "The pack folder `{path}` is not in the run base."
                )));
            }
        }
    }
    let listed = git(
        top,
        &[
            "-c",
            "core.quotePath=false",
            "--literal-pathspecs",
            "ls-tree",
            "-r",
            "-l",
            "-z",
            base,
            "--",
            &format!("{path}/"),
        ],
    )?;
    let prefix = format!("{path}/");
    let mut blobs = Vec::new();
    let mut total = 0u64;
    for (mode, id, size, name) in records(&listed) {
        let Some(inner) = name.strip_prefix(&prefix) else {
            continue;
        };
        match mode.as_str() {
            "100644" | "100755" => {}
            "120000" => {
                return Ok(Err(format!(
                    "`{name}` is a symlink in the run base, and packs never follow symlinks."
                )));
            }
            _ => {
                return Ok(Err(format!("`{name}` is not a file in the run base.")));
            }
        }
        if blocked(&name) {
            return Ok(Err(format!("The read rules block the pack file `{name}`.")));
        }
        total = total.saturating_add(size);
        blobs.push((inner.to_string(), id));
    }
    if blobs.len() > MAX_FILES {
        return Ok(Err(format!(
            "The pack folder holds {} files, more than the limit of {MAX_FILES}.",
            blobs.len()
        )));
    }
    if total > MAX_BYTES {
        return Ok(Err(format!(
            "The pack folder holds {total} bytes, more than the limit of {} KB.",
            MAX_BYTES / 1024
        )));
    }
    let mut files = BTreeMap::new();
    for (inner, id) in blobs {
        object(&id)?;
        let bytes = git(top, &["cat-file", "blob", &id])?;
        files.insert(inner, bytes);
    }
    Ok(Ok(files))
}

/// Read and check each unread external pack from `base`. A pack that fails a check is
/// refused as a whole, with the reason.
pub fn load(top: &Path, base: &str, packs: &mut [External]) -> Result<()> {
    for index in 0..packs.len() {
        if packs[index].state != Loaded::Unread {
            continue;
        }
        let state = match read_folder(top, base, &packs[index].config.path)? {
            Err(reason) => Loaded::Refused(reason),
            Ok(files) => match external::validate(&packs[index].config, &files) {
                Ok(read) => match heading_clash(&packs[..index], &read)
                    .or_else(|| artifact_clash(&packs[..index], &read))
                {
                    Some(reason) => Loaded::Refused(reason),
                    None => Loaded::Active(read),
                },
                Err(reason) => Loaded::Refused(reason),
            },
        };
        packs[index].state = state;
    }
    Ok(())
}

/// The reason to refuse `pack` when a practice of it has the `measure.report.artifact` of a
/// practice of an earlier active pack (contract §11.2, "The measurement report"). Two reports
/// with one name would replace each other on the pull request.
fn artifact_clash(earlier: &[External], pack: &external::ExternalPack) -> Option<String> {
    let artifact = |practice: &external::Practice| {
        practice
            .measure
            .as_ref()
            .and_then(|measure| measure.report.as_ref())
            .map(|report| report.artifact.clone())
    };
    for practice in &pack.practices {
        let Some(name) = artifact(practice) else {
            continue;
        };
        for other in earlier {
            let Loaded::Active(first) = &other.state else {
                continue;
            };
            if let Some(item) = first
                .practices
                .iter()
                .find(|item| artifact(item).as_deref() == Some(name.as_str()))
            {
                return Some(format!(
                    "Practice `{}` has the report artifact `{name}`, which practice `{}/{}` already uses. Choose another artifact name.",
                    practice.id, first.id, item.id
                ));
            }
        }
    }
    None
}

/// The reason to refuse `pack` when a practice of it has the `plan.heading` of a practice of an
/// earlier active pack (contract §11.2, "The `plan` section"). Headings compare with ASCII
/// letters folded to lower case.
fn heading_clash(earlier: &[External], pack: &external::ExternalPack) -> Option<String> {
    for practice in &pack.practices {
        let Some(plan) = &practice.plan else { continue };
        for other in earlier {
            let Loaded::Active(first) = &other.state else {
                continue;
            };
            for item in &first.practices {
                if item
                    .plan
                    .as_ref()
                    .is_some_and(|p| p.heading.eq_ignore_ascii_case(&plan.heading))
                {
                    return Some(format!(
                        "Practice `{}` has the plan heading `{}`, which practice `{}/{}` already uses. Choose another heading.",
                        practice.id, plan.heading, first.id, item.id
                    ));
                }
            }
        }
    }
    None
}

/// The external packs of the config at `base`, read and checked from `base`. They include
/// the packs of nested configs. A config that [`base_choice`] refuses is an error.
pub fn base_packs(top: &Path, base: &str) -> Result<Vec<External>> {
    base_choice(top, base)?
        .map(|choice| choice.external)
        .map_err(|e| format!("{} {}", e.message, e.next))
}

fn blob_text(top: &Path, id: &str, file: &str) -> Result<std::result::Result<String, PackError>> {
    object(id)?;
    let bytes = git(top, &["cat-file", "blob", id])?;
    Ok(String::from_utf8(bytes).map_err(|_| {
        PackError::config(
            format!("{file} in the run base is not UTF-8."),
            format!("Save {file} as UTF-8 JSON on the base branch, then start a new run."),
        )
    }))
}

/// The `packs` choice of the run base, with its external packs read and checked from
/// `base` (§12, "Rule pack locks and nested configs").
///
/// It reads the root `.adlc/config.json`, the organisation policy file that it names, and
/// every nested `<folder>/.adlc/config.json`. The outer error is a git failure. The inner
/// error refuses the config.
pub fn base_choice(top: &Path, base: &str) -> Result<std::result::Result<Choice, PackError>> {
    object(base)?;
    let listed = git(
        top,
        &["-c", "core.quotePath=false", "ls-tree", "-r", "-z", base],
    )?;
    let entries = records(&listed);
    let find = |name: &str| entries.iter().find(|record| record.3 == name);
    let root = match find(CONFIG) {
        None => None,
        Some(_) => Some(text(top, &["show", &format!("{base}:{CONFIG}")])?),
    };
    let refuse = |message: String, next: String| Ok(Err(PackError::config(message, next)));
    // The policy file that the root config names. A root config that is not valid JSON is
    // refused below, with the rest of its checks.
    let named = root
        .as_deref()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        .and_then(|value| value.get("policy").cloned());
    let policy = match named {
        None => None,
        Some(value) => {
            let Some(file) = value
                .as_str()
                .filter(|path| external::path_valid(path))
                .map(str::to_owned)
            else {
                return refuse(
                    ".adlc/config.json: policy must name a file inside the repository.".into(),
                    "Set policy to a repository-relative path, such as `policy/org.json`, then start a new run.".into(),
                );
            };
            let parts: Vec<&str> = file.split('/').collect();
            if let Some(link) = (1..parts.len())
                .map(|end| parts[..end].join("/"))
                .find(|prefix| find(prefix).is_some_and(|record| record.0 == "120000"))
            {
                return refuse(
                    format!(
                        "`{link}` on the path of the organisation policy {file} is a symlink in the run base."
                    ),
                    format!(
                        "Replace `{link}` with a folder on the base branch, then start a new run."
                    ),
                );
            }
            // A policy file that the run base lacks gives no pack locks, like a config without
            // policy. The gate refuses a missing policy, and code-owner review guards
            // .adlc/config.json (§12, "Finding the policy").
            let Some((mode, id, _, _)) = find(&file) else {
                return finish(top, base, root.as_deref(), None, &entries);
            };
            if !matches!(mode.as_str(), "100644" | "100755") {
                return refuse(
                    format!(
                        "The organisation policy {file} is not a regular file in the run base."
                    ),
                    format!(
                        "Replace {file} with a regular, non-symlink file on the base branch, then start a new run."
                    ),
                );
            }
            let text = match blob_text(top, id, &file)? {
                Ok(text) => text,
                Err(error) => return Ok(Err(error)),
            };
            match crate::rule_packs::policy(&file, &text) {
                Ok(policy) => Some(policy),
                Err(error) => return Ok(Err(error)),
            }
        }
    };
    finish(top, base, root.as_deref(), policy.as_ref(), &entries)
}

/// Read the nested configs of `entries`, build the choice and load its external packs.
fn finish(
    top: &Path,
    base: &str,
    root: Option<&str>,
    policy: Option<&crate::rule_packs::Policy>,
    entries: &[(String, String, u64, String)],
) -> Result<std::result::Result<Choice, PackError>> {
    let refuse = |message: String, next: String| Ok(Err(PackError::config(message, next)));
    let mut nested = Vec::new();
    for (mode, id, _, name) in entries {
        if let Some(dir) = name.strip_suffix("/.adlc") {
            if mode == "120000" {
                return refuse(
                    format!(
                        "`{name}` is a symlink in the run base, and nested configs never follow symlinks."
                    ),
                    format!(
                        "Replace `{name}` with a folder, or remove it, then start a new run. Packs for {dir}/ go in {dir}/.adlc/config.json."
                    ),
                );
            }
            continue;
        }
        let Some(dir) = name.strip_suffix("/.adlc/config.json") else {
            continue;
        };
        if !matches!(mode.as_str(), "100644" | "100755") {
            return refuse(
                format!("`{name}` is not a regular file in the run base."),
                format!(
                    "Replace `{name}` with a regular, non-symlink file, or remove it, then start a new run."
                ),
            );
        }
        if nested.len() == crate::rule_packs::MAX_NESTED {
            return refuse(
                format!(
                    "The run base holds more than {} nested .adlc/config.json files.",
                    crate::rule_packs::MAX_NESTED
                ),
                "Merge the nested configs into fewer folders, then start a new run.".into(),
            );
        }
        match blob_text(top, id, name)? {
            Ok(text) => nested.push((dir.to_owned(), text)),
            Err(error) => return Ok(Err(error)),
        }
    }
    let mut choice = match crate::rule_packs::choice_with(root, policy, &nested) {
        Ok(choice) => choice,
        Err(error) => return Ok(Err(error)),
    };
    load(top, base, &mut choice.external)?;
    Ok(Ok(choice))
}
