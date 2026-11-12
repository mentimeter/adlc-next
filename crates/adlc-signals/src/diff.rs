use crate::{Diff, FileChange, Status};
use std::{collections::HashSet, io, path::Path};

/// Reads two committed trees only. No index, worktree, filters or submodule programs.
pub fn diff_between(top: &Path, base: &str, head: &str) -> io::Result<Diff> {
    fn read(top: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
        let out = adlc_evidence::git_read_command(top)
            .map_err(io::Error::other)?
            // Keep this pure reader's tracing behavior: callers trace the gate
            // and evidence commands, not every blob read used by signal rules.
            .env_remove("GIT_TRACE2_EVENT")
            .args(args)
            .output()?;
        if !out.status.success() {
            return Err(io::Error::other(
                "Cannot read committed diff objects; fetch the base and head, then retry.",
            ));
        }
        Ok(out.stdout)
    }
    let base = String::from_utf8(read(
        top,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{commit}}"),
        ],
    )?)
    .map_err(io::Error::other)?;
    let head = String::from_utf8(read(
        top,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{head}^{{commit}}"),
        ],
    )?)
    .map_err(io::Error::other)?;
    let raw = read(
        top,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--ignore-submodules=none",
            "--raw",
            "--no-abbrev",
            "-z",
            base.trim(),
            head.trim(),
            "--",
        ],
    )?;
    let mut fields = raw.split(|b| *b == 0).filter(|b| !b.is_empty());
    let mut files = vec![];
    while let Some(header) = fields.next() {
        let header = std::str::from_utf8(header).map_err(io::Error::other)?;
        let parts: Vec<_> = header.split_whitespace().collect();
        if parts.len() != 5 {
            return Err(io::Error::other(
                "Invalid raw diff; repair the clone and retry.",
            ));
        }
        let path = String::from_utf8(
            fields
                .next()
                .ok_or_else(|| io::Error::other("Missing diff path; retry."))?
                .to_vec(),
        )
        .map_err(io::Error::other)?;
        let before = parts[0].trim_start_matches(':');
        let after = parts[1];
        let status = match parts[4] {
            "A" => Status::Added,
            "D" => Status::Deleted,
            _ if before != after && parts[2] == parts[3] => Status::ModeOnly,
            _ => Status::Modified,
        };
        let submodule = before == "160000" || after == "160000";
        let blob = |mode: &str, oid: &str| -> io::Result<Option<Vec<u8>>> {
            if mode == "000000" {
                Ok(None)
            } else if mode == "160000" {
                Ok(Some(oid.as_bytes().to_vec()))
            } else {
                Ok(Some(read(top, &["cat-file", "blob", oid])?))
            }
        };
        let old = blob(before, parts[2])?;
        let new = blob(after, parts[3])?;
        let binary = submodule
            || old
                .iter()
                .chain(new.iter())
                .any(|b| b.contains(&0) || std::str::from_utf8(b).is_err());
        let mode_changed = match status {
            Status::Added => after == "100755" || after == "120000",
            Status::Deleted => before == "100755" || before == "120000",
            _ => before != after,
        };
        files.push(FileChange {
            path,
            status,
            old: old.and_then(|b| String::from_utf8(b).ok()),
            new: new.and_then(|b| String::from_utf8(b).ok()),
            binary,
            mode_changed,
        });
    }
    Ok(Diff { files })
}
fn git(top: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
    let context = |error: &dyn std::fmt::Display| {
        io::Error::other(format!(
            "git {} in {} failed: {error}. Check the repository, changed paths and run base, then retry the diff.",
            args.join(" "),
            top.display()
        ))
    };
    let mut command = adlc_evidence::git_read_command(top).map_err(|e| context(&e))?;
    command.env_remove("GIT_TRACE2_EVENT");
    // Config inspection itself cannot run filters. Read names, not values: a
    // filter command may contain newlines or other arbitrary bytes.
    let filters = adlc_evidence::git_read_command(top)
        .map_err(|e| context(&e))?
        .env_remove("GIT_TRACE2_EVENT")
        .args([
            "config",
            "--null",
            "--name-only",
            "--get-regexp",
            "^filter\\..*\\.(clean|smudge|process)$",
        ])
        .output()
        .map_err(|e| context(&e))?;
    if !filters.status.success() && filters.status.code() != Some(1) {
        return Err(context(&String::from_utf8_lossy(&filters.stderr)));
    }
    for name in filters.stdout.split(|b| *b == 0).filter(|b| !b.is_empty()) {
        let name = std::str::from_utf8(name).map_err(|e| context(&e))?;
        // Empty commands disable execution, but a required driver would still
        // reject the unfiltered bytes unless its required flag is cleared.
        let driver = name.rsplit_once('.').expect("filter key has a suffix").0;
        command.args([
            "-c",
            &format!("{name}="),
            "-c",
            &format!("{driver}.required=false"),
        ]);
    }
    let out = command
        .args([
            "-c",
            "core.fileMode=true",
            "-c",
            "core.symlinks=true",
            "-c",
            "core.ignoreStat=false",
            "-c",
            "core.autocrlf=false",
            "-c",
            "diff.ignoreSubmodules=none",
            "-c",
            "diff.external=",
        ])
        .args(args)
        .output()
        .map_err(|e| context(&e))?;
    if !out.status.success() {
        return Err(context(&String::from_utf8_lossy(&out.stderr)));
    }
    Ok(out.stdout)
}
pub fn read_diff(top: &Path, base: Option<&str>) -> io::Result<Diff> {
    let sparse = git(top, &["config", "--bool", "--get", "core.sparseCheckout"])
        .is_ok_and(|value| value == b"true\n");
    let mut sparse_absent = HashSet::new();
    let mut flagged = vec![];
    let entries = git(top, &["ls-files", "-v", "-z"])?;
    for entry in entries.split(|b| *b == 0).filter(|b| !b.is_empty()) {
        if entry.len() < 3 {
            return Err(io::Error::other(
                "Invalid index entry; repair the clone and retry.",
            ));
        }
        let path = std::str::from_utf8(&entry[2..]).map_err(io::Error::other)?;
        let absent = if entry[0] == b'S' && sparse {
            match std::fs::symlink_metadata(top.join(path)) {
                Ok(_) => false,
                Err(e) if e.kind() == io::ErrorKind::NotFound => true,
                Err(e) => return Err(e),
            }
        } else {
            false
        };
        if entry[0] == b'S' && sparse && absent {
            sparse_absent.insert(path.to_string());
        } else if entry[0].is_ascii_lowercase() || entry[0] == b'S' {
            flagged.push(path);
        }
    }
    if !flagged.is_empty() {
        return Err(io::Error::other(format!(
            "Cannot read paths with assume-unchanged or skip-worktree flags: {}. Run git update-index --no-assume-unchanged --no-skip-worktree -- {} and retry the diff.",
            flagged.join(", "),
            flagged
                .iter()
                .map(|p| format!("'{}'", p.replace('\'', "'\\''")))
                .collect::<Vec<_>>()
                .join(" ")
        )));
    }
    let empty;
    let base = match base {
        Some(base) => base,
        None => {
            empty = String::from_utf8(git(top, &["mktree"])?).map_err(io::Error::other)?;
            empty.trim()
        }
    };
    let mut raw = git(
        top,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-relative",
            "--ignore-submodules=none",
            "--raw",
            "--no-abbrev",
            "-M",
            "-z",
            base,
            "--",
        ],
    )?;
    // The index is only a cache. Also inspect committed paths, without
    // rebuilding the index (which would hash every file and run filters).
    let mut fallback = HashSet::new();
    if git(top, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok() {
        let committed = git(
            top,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--no-relative",
                "--ignore-submodules=none",
                "--no-renames",
                "--raw",
                "--no-abbrev",
                "-z",
                base,
                "HEAD",
                "--",
            ],
        )?;
        let mut present = HashSet::new();
        let mut fields = raw.split(|b| *b == 0).filter(|b| !b.is_empty());
        while let Some(header) = fields.next() {
            if let Some(path) = fields.next() {
                present.insert(path.to_vec());
            }
            if header
                .split(|b| *b == b' ')
                .next_back()
                .is_some_and(|s| s.starts_with(b"R"))
                && let Some(path) = fields.next()
            {
                present.insert(path.to_vec());
            }
        }
        let mut fields = committed.split(|b| *b == 0).filter(|b| !b.is_empty());
        while let Some(header) = fields.next() {
            let path = fields.next().ok_or_else(|| {
                io::Error::other("Missing committed diff path; repair the clone and retry.")
            })?;
            if !present.contains(path) {
                fallback.insert(String::from_utf8(path.to_vec()).map_err(io::Error::other)?);
                raw.extend_from_slice(header);
                raw.push(0);
                raw.extend_from_slice(path);
                raw.push(0);
            }
        }
    }
    let mut fields = raw.split(|b| *b == 0).filter(|b| !b.is_empty());
    let mut files = vec![];
    while let Some(header) = fields.next() {
        let header = String::from_utf8_lossy(header);
        let parts: Vec<_> = header.split_whitespace().collect();
        if parts.len() != 5 {
            return Err(io::Error::other(
                "Cannot parse git diff. Check the repository and retry.",
            ));
        }
        let first = String::from_utf8(
            fields
                .next()
                .ok_or_else(|| io::Error::other("Missing diff path; retry git diff."))?
                .to_vec(),
        )
        .map_err(io::Error::other)?;
        let (path, mut status) = match parts[4].as_bytes()[0] {
            b'R' => (
                String::from_utf8(
                    fields
                        .next()
                        .ok_or_else(|| io::Error::other("Missing rename path; retry git diff."))?
                        .to_vec(),
                )
                .map_err(io::Error::other)?,
                Status::Renamed {
                    from: first.clone(),
                },
            ),
            b'A' => (first.clone(), Status::Added),
            b'D' => (first.clone(), Status::Deleted),
            _ => (
                first.clone(),
                if parts[0].trim_start_matches(':') != parts[1] && parts[2] == parts[3] {
                    Status::ModeOnly
                } else {
                    Status::Modified
                },
            ),
        };
        let old_mode = parts[0].trim_start_matches(':');
        let new_mode = if fallback.contains(&path) && !sparse_absent.contains(&path) {
            let disk_mode = working_mode(top, &path)?;
            status = match (old_mode, disk_mode) {
                ("000000", _) => Status::Added,
                (_, "000000") => Status::Deleted,
                _ => Status::Modified,
            };
            disk_mode
        } else {
            parts[1]
        };
        if old_mode == "000000" && new_mode == "000000" {
            continue;
        }
        let mode_changed = match status {
            Status::Added => new_mode == "100755",
            Status::Deleted => matches!(old_mode, "100755" | "120000"),
            _ => old_mode != "000000" && new_mode != "000000" && old_mode != new_mode,
        };
        if old_mode == "160000" || new_mode == "160000" {
            let new = if status == Status::Deleted {
                None
            } else {
                Some(
                    git(&top.join(&path), &["rev-parse", "--verify", "HEAD"])
                        .ok()
                        .and_then(|bytes| String::from_utf8(bytes).ok())
                        .map(|s| s.trim().into())
                        .unwrap_or_else(|| parts[3].into()),
                )
            };
            if fallback.contains(&path) && new.as_deref() == Some(parts[2]) && !mode_changed {
                continue;
            }
            files.push(FileChange {
                path,
                status: status.clone(),
                old: (status != Status::Added).then(|| parts[2].into()),
                new,
                binary: true,
                mode_changed,
            });
            continue;
        }
        let old_bytes = if status == Status::Added {
            None
        } else {
            Some(git(top, &["cat-file", "blob", parts[2]])?)
        };
        let new_bytes = if status == Status::Deleted {
            None
        } else {
            Some(if sparse_absent.contains(&path) {
                git(top, &["cat-file", "blob", parts[3]])?
            } else {
                read_working(top, &path)?
            })
        };
        if fallback.contains(&path) && old_bytes == new_bytes && !mode_changed {
            continue;
        }
        if status == Status::Modified && old_mode != new_mode && old_bytes == new_bytes {
            status = Status::ModeOnly;
        }
        let binary = old_bytes
            .iter()
            .chain(new_bytes.iter())
            .any(|b| b.contains(&0) || std::str::from_utf8(b).is_err());
        files.push(FileChange {
            path,
            status,
            old: old_bytes.and_then(|b| String::from_utf8(b).ok()),
            new: new_bytes.and_then(|b| String::from_utf8(b).ok()),
            binary,
            mode_changed,
        });
    }
    let untracked = git(top, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    for bytes in untracked.split(|b| *b == 0).filter(|b| !b.is_empty()) {
        let path = String::from_utf8(bytes.to_vec()).map_err(io::Error::other)?;
        if path.ends_with('/') {
            let path = path.trim_end_matches('/').to_string();
            let new = git(&top.join(&path), &["rev-parse", "--verify", "HEAD"])
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .map(|s| s.trim().into());
            files.push(FileChange {
                path,
                status: Status::Added,
                old: None,
                new,
                binary: true,
                mode_changed: false,
            });
            continue;
        }
        let data = read_working(top, &path)?;
        let mode_changed = executable(&top.join(&path))?;
        let binary = data.contains(&0) || std::str::from_utf8(&data).is_err();
        files.push(FileChange {
            path,
            status: Status::Added,
            old: None,
            new: String::from_utf8(data).ok(),
            binary,
            mode_changed,
        });
    }
    Ok(Diff { files })
}
fn working_mode(top: &Path, path: &str) -> io::Result<&'static str> {
    let path = top.join(path);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok("000000"),
        Err(e) => Err(e),
        Ok(meta) if meta.file_type().is_symlink() => Ok("120000"),
        Ok(meta) if meta.is_dir() => Ok("160000"),
        Ok(_) if executable(&path)? => Ok("100755"),
        Ok(_) => Ok("100644"),
    }
}
fn read_working(top: &Path, path: &str) -> io::Result<Vec<u8>> {
    read_path(top, path).map_err(|error| {
        let message = format!(
            "Cannot read {} while collecting git diff in {}: {error}. \
             Check this changed path and its permissions, then retry the diff.",
            path,
            top.display()
        );
        io::Error::other(message)
    })
}
#[cfg(unix)]
fn executable(path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    Ok(std::fs::symlink_metadata(path)?.permissions().mode() & 0o111 != 0)
}
#[cfg(not(unix))]
fn executable(_: &Path) -> io::Result<bool> {
    Ok(false)
}
fn read_path(top: &Path, path: &str) -> io::Result<Vec<u8>> {
    let path = top.join(path);
    if std::fs::symlink_metadata(&path)?.file_type().is_symlink() {
        Ok(std::fs::read_link(path)?
            .to_string_lossy()
            .as_bytes()
            .to_vec())
    } else {
        std::fs::read(path)
    }
}
