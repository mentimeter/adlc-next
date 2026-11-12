use crate::{Diff, FileChange, Status};
use std::{io, path::Path, process::Command};

/// Reads two committed trees only. No index, worktree, filters or submodule programs.
pub fn diff_between(top: &Path, base: &str, head: &str) -> io::Result<Diff> {
    fn read(top: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
        let out = Command::new(if cfg!(windows) { "git" } else { "/usr/bin/git" })
            .current_dir(top)
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .args([
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.attributesFile=/dev/null",
            ])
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
    let out = Command::new("git")
        .args(args)
        .current_dir(top)
        .output()
        .map_err(|e| context(&e))?;
    if !out.status.success() {
        return Err(context(&String::from_utf8_lossy(&out.stderr)));
    }
    Ok(out.stdout)
}
pub fn read_diff(top: &Path, base: Option<&str>) -> io::Result<Diff> {
    let empty;
    let base = match base {
        Some(base) => base,
        None => {
            empty = String::from_utf8(git(top, &["mktree"])?).map_err(io::Error::other)?;
            empty.trim()
        }
    };
    let raw = git(
        top,
        &[
            "-c",
            "core.fileMode=true",
            "diff",
            "--no-ext-diff",
            "--ignore-submodules=none",
            "--raw",
            "--no-abbrev",
            "-M",
            "-z",
            base,
            "--",
        ],
    )?;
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
        let mode_changed = match status {
            Status::Added => parts[1] == "100755",
            Status::Deleted => matches!(old_mode, "100755" | "120000"),
            _ => old_mode != "000000" && parts[1] != "000000" && old_mode != parts[1],
        };
        if parts[0].trim_start_matches(':') == "160000" || parts[1] == "160000" {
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
            Some(git(top, &["show", &format!("{base}:{first}")])?)
        };
        let new_bytes = if status == Status::Deleted {
            None
        } else {
            Some(read_working(top, &path)?)
        };
        if status == Status::Modified
            && parts[0].trim_start_matches(':') != parts[1]
            && old_bytes == new_bytes
        {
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
