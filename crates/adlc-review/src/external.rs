//! External rule packs read from the run's base commit only (contract §11.2,
//! "External rule packs").
//!
//! The reader uses the same trusted git reads as team rules ([`crate::rules`]): it lists
//! and reads objects of the base commit and never reads the working tree. It never follows
//! a symlink, and it refuses paths that the read rules block. The checks of the pack's
//! content are in [`adlc_packs::external`].

use crate::{Result, rules::BLOCKED_READS, scrub::scrub, snapshot};
use adlc_packs::external::{self, External, Loaded, MAX_BYTES, MAX_FILES};
use adlc_paths::glob;
use std::collections::BTreeMap;
use std::path::Path;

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
    snapshot::object(base)?;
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
        let listed = snapshot::output(snapshot::command(top)?.args([
            "--literal-pathspecs",
            "ls-tree",
            "-l",
            "-z",
            base,
            "--",
            &prefix,
        ]))?;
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
    let listed = snapshot::output(snapshot::command(top)?.args([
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
    ]))?;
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
        snapshot::object(&id)?;
        let bytes = snapshot::output(snapshot::command(top)?.args(["cat-file", "blob", &id]))?;
        files.insert(inner, bytes);
    }
    Ok(Ok(files))
}

/// Read and check each unread external pack from `base`. A pack that fails a check is
/// refused as a whole, with the reason.
pub fn load(top: &Path, base: &str, packs: &mut [External]) -> Result<()> {
    for pack in packs.iter_mut() {
        if pack.state != Loaded::Unread {
            continue;
        }
        pack.state = match read_folder(top, base, &pack.config.path)? {
            Err(reason) => Loaded::Refused(reason),
            Ok(files) => match external::validate(&pack.config, &files) {
                Ok(read) => Loaded::Active(read),
                Err(reason) => Loaded::Refused(reason),
            },
        };
    }
    Ok(())
}

/// The external packs of the config at `base`, read and checked from `base`.
pub fn base_packs(top: &Path, base: &str) -> Result<Vec<External>> {
    snapshot::object(base)?;
    let listed =
        snapshot::output(snapshot::command(top)?.args(["ls-tree", "-z", base, "--", CONFIG]))?;
    if listed.is_empty() {
        return Ok(vec![]);
    }
    let text = snapshot::text(top, &["show", &format!("{base}:{CONFIG}")])?;
    let mut choice = adlc_packs::rule_packs::parse(Some(&text))
        .map_err(|e| format!("{} {}", e.message, e.next))?;
    load(top, base, &mut choice.external)?;
    Ok(choice.external)
}

/// The reviewer prose of active external packs that apply to one of `changed`, by the
/// path of the prose file. Text is scrubbed like team rules.
pub fn reviewer_guides(packs: &[External], changed: &[String]) -> BTreeMap<String, String> {
    let mut guides = BTreeMap::new();
    for pack in packs {
        let Loaded::Active(read) = &pack.state else {
            continue;
        };
        if !changed.iter().any(|path| pack.config.applies_to(path)) {
            continue;
        }
        if let Some((file, text)) = read.prose.get("reviewer") {
            guides.insert(format!("{}/{file}", pack.config.path), scrub(text));
        }
    }
    guides
}

/// Add the planner and builder prose of active external packs, and the notices of
/// refused packs, to the role file that [`crate::rules::write_for_roles`] wrote.
pub fn append_for_roles(top: &Path, run_dir: &Path, path: &Path) -> Result<()> {
    let base = adlc_packs::changes::base(run_dir).map_err(|e| e.to_string())?;
    let packs = base_packs(top, &base)?;
    if packs.is_empty() {
        return Ok(());
    }
    let mut text = String::from("\n# External rule packs\n");
    for role in ["planner", "builder"] {
        text.push_str(&scrub(&external::role_prose(&packs, role)));
    }
    let notices: Vec<String> = packs.iter().filter_map(External::notice).collect();
    if !notices.is_empty() {
        text.push_str("\n## Pack notices\n\n");
        for notice in notices {
            text.push_str(&format!("- {}\n", scrub(&notice)));
        }
    }
    let write_error = |e: std::io::Error| {
        format!(
            "Cannot write the external pack prose to {}: {e}. Check the run folder and retry.",
            path.display()
        )
    };
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .map_err(write_error)?;
    std::io::Write::write_all(&mut file, text.as_bytes()).map_err(write_error)
}
