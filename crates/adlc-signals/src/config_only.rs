use crate::{Diff, Status, diff_between};
use std::{
    collections::{HashMap, HashSet},
    io,
    path::Path,
};

/// Classify a committed diff after checking both trees' modes for every changed path.
///
/// Missing paths are allowed. Every present path must be a non-executable regular
/// blob. Resolve refs once so the diff and mode checks use the same objects.
pub fn config_only_between(top: &Path, base: &str, head: &str, run: &str) -> io::Result<bool> {
    let base = resolve(top, base, "tree")?;
    let head = resolve(top, head, "commit")?;
    let diff = diff_between(top, &base, &head)?;
    if !config_only_diff(&diff, run) {
        return Ok(false);
    }
    if diff
        .files
        .iter()
        .any(|file| file.path.starts_with(".adlc/changes/"))
        && (!adlc_evidence::run_data::allows_run_data_exemption(top, &base)
            .map_err(io::Error::other)?
            || !adlc_evidence::run_data::allows_run_data_exemption(top, &head)
                .map_err(io::Error::other)?)
    {
        return Ok(false);
    }
    Ok(regular_entries(top, &base, &diff, true)? && regular_entries(top, &head, &diff, false)?)
}

fn read_git(top: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
    let output = adlc_evidence::git_output(
        adlc_evidence::git_read_command(top)
            .map_err(io::Error::other)?
            .env_remove("GIT_TRACE2_EVENT")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .args(args),
        &[],
    )?;
    if !output.status.success() {
        return Err(io::Error::other(
            "Cannot read committed configuration objects; fetch the base and head, then retry.",
        ));
    }
    Ok(output.stdout)
}

fn resolve(top: &Path, revision: &str, kind: &str) -> io::Result<String> {
    let bytes = read_git(
        top,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{revision}^{{{kind}}}"),
        ],
    )?;
    let id = std::str::from_utf8(&bytes)
        .map_err(io::Error::other)?
        .trim();
    if !adlc_evidence::object_id(id) {
        return Err(io::Error::other(
            "Invalid committed object id; repair the repository, then retry.",
        ));
    }
    Ok(id.into())
}

fn expected_paths(diff: &Diff, before: bool) -> io::Result<HashMap<&str, bool>> {
    let mut paths = HashMap::new();
    for file in &diff.files {
        let present = match file.status {
            Status::Added => !before,
            Status::Deleted => before,
            Status::Modified => true,
            Status::Renamed { .. } | Status::ModeOnly => {
                return Err(io::Error::other("Unexpected committed diff status; retry."));
            }
        };
        if paths.insert(file.path.as_str(), present).is_some() {
            return Err(io::Error::other("Duplicate committed diff path; retry."));
        }
    }
    Ok(paths)
}

fn regular_entries(top: &Path, tree: &str, diff: &Diff, before: bool) -> io::Result<bool> {
    let paths = expected_paths(diff, before)?;
    let mut args = vec![
        "--literal-pathspecs",
        "ls-tree",
        "--full-tree",
        "-r",
        "-t",
        "-z",
        tree,
        "--",
    ];
    args.extend(paths.keys().copied());
    let bytes = read_git(top, &args)?;
    entries_match(&bytes, &paths)
}

fn entries_match(bytes: &[u8], paths: &HashMap<&str, bool>) -> io::Result<bool> {
    if !bytes.is_empty() && !bytes.ends_with(&[0]) {
        return Err(io::Error::other("Invalid committed tree entries; retry."));
    }
    let mut seen = HashSet::new();
    for entry in bytes
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        let Some(tab) = entry.iter().position(|byte| *byte == b'\t') else {
            return Err(io::Error::other("Invalid committed tree entry; retry."));
        };
        let header = std::str::from_utf8(&entry[..tab]).map_err(io::Error::other)?;
        let path = std::str::from_utf8(&entry[tab + 1..]).map_err(io::Error::other)?;
        if !seen.insert(path) {
            return Err(io::Error::other("Duplicate committed tree path; retry."));
        }
        let mut fields = header.split(' ');
        let (Some(mode), Some(kind), Some(id), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err(io::Error::other("Invalid committed tree entry; retry."));
        };
        if !adlc_evidence::object_id(id) {
            return Err(io::Error::other("Invalid committed tree object id; retry."));
        }
        if let Some(expected) = paths.get(path) {
            if !*expected || mode != "100644" || kind != "blob" {
                return Ok(false);
            }
        } else if mode != "040000"
            || kind != "tree"
            || !paths.keys().any(|changed| {
                changed
                    .strip_prefix(path)
                    .is_some_and(|rest| rest.starts_with('/'))
            })
        {
            return Err(io::Error::other("Unexpected committed tree path; retry."));
        }
    }
    Ok(paths
        .iter()
        .all(|(path, expected)| *expected == seen.contains(path)))
}

/// Whether a diff contains only supported root configuration and this run's data.
///
/// `folder` is the run's verified folder name under `.adlc/changes/` (contract §2, "Run folders").
/// The diff must contain at least one configuration path. `Diff` does not hold
/// unchanged file modes or tree-wide run-data safety. Use [`config_only_between`]
/// for committed changes that need those checks.
pub fn config_only_diff(diff: &Diff, folder: &str) -> bool {
    if folder.is_empty()
        || !folder
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return false;
    }

    let run_prefix = format!(".adlc/changes/{folder}/");
    let mut has_config = false;
    for file in &diff.files {
        if file.binary
            || file.mode_changed
            || file.symlink_changed
            || matches!(file.status, Status::ModeOnly | Status::Renamed { .. })
        {
            return false;
        }
        if matches!(
            file.path.as_str(),
            ".gitignore" | ".prettierignore" | "biome.json" | "biome.jsonc" | ".adlc/config.json"
        ) {
            has_config = true;
        } else if !file
            .path
            .strip_prefix(&run_prefix)
            .is_some_and(adlc_evidence::run_data::listed)
        {
            return false;
        }
    }
    has_config
}

#[cfg(test)]
mod tests {
    use super::{entries_match, expected_paths};
    use crate::{Diff, FileChange, Status};

    fn file(path: &str, status: Status) -> FileChange {
        FileChange {
            path: path.into(),
            status,
            old: None,
            new: None,
            binary: false,
            mode_changed: false,
            symlink_changed: false,
            old_link: false,
            new_link: false,
            generated: false,
            same_bytes: false,
        }
    }

    #[test]
    fn checks_changed_path_presence_on_each_side() {
        let diff = Diff {
            base_links: vec![],
            base_rule_imports: vec![],
            base_paths: None,
            generated_rename_sources: Default::default(),
            files: vec![
                file("biome.json", Status::Modified),
                file(".adlc/changes/RUN-123/spec.md", Status::Added),
                file(".adlc/changes/RUN-123/ticket.json", Status::Deleted),
            ],
        };
        let before = expected_paths(&diff, true).unwrap();
        let after = expected_paths(&diff, false).unwrap();
        let oid = "1".repeat(40);
        let config = format!("100644 blob {oid}\tbiome.json\0");
        let spec = format!("100644 blob {oid}\t.adlc/changes/RUN-123/spec.md\0");
        let ticket = format!("100644 blob {oid}\t.adlc/changes/RUN-123/ticket.json\0");
        let parents = format!(
            "040000 tree {oid}\t.adlc\0\
             040000 tree {oid}\t.adlc/changes\0\
             040000 tree {oid}\t.adlc/changes/RUN-123\0"
        );

        // A partial response, even one including parent trees, is not absence.
        assert!(!entries_match(b"", &before).unwrap());
        assert!(!entries_match(format!("{config}{parents}").as_bytes(), &before).unwrap());
        assert!(!entries_match(format!("{config}{parents}").as_bytes(), &after).unwrap());
        assert!(entries_match(format!("{config}{parents}{ticket}").as_bytes(), &before).unwrap());
        assert!(entries_match(format!("{config}{parents}{spec}").as_bytes(), &after).unwrap());
        assert!(!entries_match(format!("{config}{spec}{ticket}").as_bytes(), &before).unwrap());
        assert!(!entries_match(format!("{config}{spec}{ticket}").as_bytes(), &after).unwrap());
    }
}
