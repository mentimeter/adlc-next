//! The ordinary, untransformed-file case needs no disposable index or stat cache.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

/// Raw objects already read while discovering a plain-file diff.
pub struct PlainSnapshot {
    pub blobs: BTreeMap<Vec<u8>, Vec<u8>>,
    pub contents: BTreeMap<Vec<u8>, Vec<u8>>,
    pub untracked: BTreeSet<Vec<u8>>,
}

/// Reuse discovery reads rather than asking Git for the same tree again.
pub struct DiffSnapshot {
    pub diff: Diff,
    pub plain: Option<PlainSnapshot>,
}

pub fn read_diff_snapshot(top: &Path, base: &str) -> io::Result<DiffSnapshot> {
    let reader = Git::new(top)?;
    if let Some(snapshot) = plain_snapshot(&reader, base)? {
        return Ok(snapshot);
    }
    Ok(DiffSnapshot {
        diff: read_diff_with(&reader, Some(base))?,
        plain: None,
    })
}

fn plain_snapshot(reader: &Git, base: &str) -> io::Result<Option<DiffSnapshot>> {
    let tree = reader.run(&["ls-tree", "-r", "-z", base])?;
    let mut blobs = BTreeMap::new();
    let mut modes = BTreeMap::new();
    for entry in tree.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let Some(tab) = entry.iter().position(|b| *b == b'\t') else {
            return Ok(None);
        };
        let fields: Vec<_> = entry[..tab].split(|b| *b == b' ').collect();
        let path = &entry[tab + 1..];
        if fields.len() != 3
            || !matches!(fields[0], b"100644" | b"100755")
            || path.rsplit(|b| *b == b'/').next() == Some(b".gitattributes")
            || path.contains(&b'\n')
            || path.contains(&b'\r')
        {
            return Ok(None);
        }
        blobs.insert(path.to_vec(), fields[2].to_vec());
        modes.insert(path.to_vec(), fields[0].to_vec());
    }
    // A flagged, conflicted or non-regular index takes the full reader, with
    // its existing refusals, sparse-checkout and submodule handling.
    let staged = reader.run(&["ls-files", "--stage", "-v", "--others", "-z"])?;
    let mut paths: BTreeSet<_> = blobs.keys().cloned().collect();
    let mut tracked = BTreeSet::new();
    for entry in staged.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        if let Some(path) = entry.strip_prefix(b"? ") {
            if path.rsplit(|b| *b == b'/').next() == Some(b".gitignore") {
                return Ok(None);
            }
            continue;
        }
        let Some(tab) = entry.iter().position(|b| *b == b'\t') else {
            return Ok(None);
        };
        let fields: Vec<_> = entry[..tab].split(|b| *b == b' ').collect();
        if fields.len() != 4
            || fields[0] != b"H"
            || !matches!(fields[1], b"100644" | b"100755")
            || fields[3] != b"0"
        {
            return Ok(None);
        }
        paths.insert(entry[tab + 1..].to_vec());
        tracked.insert(entry[tab + 1..].to_vec());
    }
    if blobs.keys().any(|path| !tracked.contains(path)) {
        return Ok(None);
    }
    // Its answer is used only after the raw comparison proves every tracked
    // ignore file still matches the base. Otherwise use committed ignore rules.
    let untracked = reader.run(&["ls-files", "--others", "--exclude-standard", "-z"])?;
    let visible: BTreeSet<_> = untracked
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(<[u8]>::to_vec)
        .collect();
    paths.extend(visible.iter().cloned());
    if paths.iter().any(|path| std::str::from_utf8(path).is_err()) {
        return Ok(None);
    }
    let input: Vec<_> = paths
        .iter()
        .flat_map(|p| p.iter().copied().chain([0]))
        .collect();
    let attrs = reader.run_input(
        &[
            "check-attr",
            "-z",
            "--stdin",
            "filter",
            "text",
            "eol",
            "ident",
            "working-tree-encoding",
        ],
        Some(&input),
    )?;
    let fields: Vec<_> = attrs.split(|b| *b == 0).collect();
    if fields[..fields.len().saturating_sub(1)]
        .chunks_exact(3)
        .any(|a| a[2] != b"unspecified")
    {
        return Ok(None);
    }
    let mut contents = BTreeMap::new();
    if !blobs.is_empty() {
        let ids: Vec<&[u8]> = blobs.values().map(Vec::as_slice).collect();
        // The bytes of a full blob id cannot change, so the snapshots of one request
        // read each base blob once. A reader with its own object store reads again.
        let bytes = if reader.objects.is_none() {
            adlc_evidence::reuse_blob_bytes(&reader.top, &ids, |ids| read_blobs(reader, ids))?
        } else {
            read_blobs(reader, &ids)?
        };
        contents.extend(blobs.keys().cloned().zip(bytes));
    }
    let mut files = Vec::new();
    for path in &paths {
        // Changed ignore rules need the committed-rule reader. When all ignore
        // files match the base, Git's ordinary exclude lookup is equivalent.
        let disk = checked_join(&reader.top, path)?;
        if beyond_symlink(&reader.top, path)? {
            return Ok(None);
        }
        match std::fs::symlink_metadata(&disk) {
            Ok(meta) if meta.is_file() => {}
            _ => return Ok(None), // Includes renames, links and nested repositories.
        }
        let path_text = diff_path(path)?;
        let new = read_working(&reader.top, &path_text)?;
        let old = contents.get(path);
        if path.rsplit(|b| *b == b'/').next() == Some(b".gitignore") && old != Some(&new) {
            return Ok(None);
        }
        let mode = if executable(&disk)? {
            b"100755"
        } else {
            b"100644"
        };
        let mode_changed = modes.get(path).map_or(mode == b"100755", |m| m != mode);
        if old == Some(&new) && !mode_changed {
            continue;
        }
        if reader.autocrlf && !mode_changed && old.is_some_and(|old| crlf_checkout(old, &new)) {
            continue;
        }
        let binary = old
            .into_iter()
            .chain([&new])
            .any(|b| b.contains(&0) || std::str::from_utf8(b).is_err());
        let link = modes.get(path).is_some_and(|mode| mode == b"120000");
        let old_text = old.and_then(|b| super::side_text(&path_text, b.clone(), link));
        let status = if old.is_none() {
            Status::Added
        } else if old == Some(&new) {
            Status::ModeOnly
        } else {
            Status::Modified
        };
        let new_text = super::side_text(&path_text, new, link);
        files.push(FileChange {
            path: path_text,
            status,
            old: old_text,
            new: new_text,
            binary,
            mode_changed,
            symlink_changed: modes.get(path).is_some_and(|mode| mode == b"120000"),
            old_link: false,
            new_link: false,
            generated: false,
            same_bytes: false,
        });
    }
    Ok(Some(DiffSnapshot {
        // The plain case refuses a base with links, so it has none to list.
        diff: Diff {
            files,
            base_links: vec![],
            base_rule_imports: vec![],
            base_paths: blobs
                .keys()
                .map(|path| String::from_utf8(path.clone()).ok())
                .collect(),
            generated_rename_sources: Default::default(),
        },
        plain: Some(PlainSnapshot {
            blobs,
            contents,
            untracked: visible,
        }),
    }))
}

/// The bytes of each blob in `ids`, in order, through one `cat-file --batch`.
fn read_blobs(reader: &Git, ids: &[&[u8]]) -> io::Result<Vec<Vec<u8>>> {
    let input: Vec<_> = ids
        .iter()
        .flat_map(|oid| oid.iter().copied().chain([b'\n']))
        .collect();
    let batch = reader.run_input(&["cat-file", "--batch"], Some(&input))?;
    let mut rest = batch.as_slice();
    let mut contents = Vec::with_capacity(ids.len());
    for oid in ids {
        let newline = rest
            .iter()
            .position(|b| *b == b'\n')
            .ok_or_else(|| io::Error::other("Missing batch blob header; retry the diff."))?;
        let header = std::str::from_utf8(&rest[..newline]).map_err(io::Error::other)?;
        let fields: Vec<_> = header.split_whitespace().collect();
        if fields.len() != 3 || fields[0].as_bytes() != *oid || fields[1] != "blob" {
            return Err(io::Error::other(
                "Cannot read base blobs; fetch missing objects and retry the diff.",
            ));
        }
        let size = fields[2].parse::<usize>().map_err(io::Error::other)?;
        rest = &rest[newline + 1..];
        let bytes = rest
            .get(..size)
            .ok_or_else(|| io::Error::other("Incomplete batch blob; retry the diff."))?;
        contents.push(bytes.to_vec());
        rest = rest
            .get(size..)
            .and_then(|r| r.strip_prefix(b"\n"))
            .ok_or_else(|| io::Error::other("Incomplete batch blob; retry the diff."))?;
    }
    Ok(contents)
}
