use crate::{Diff, FileChange, Status};
use std::{io, path::Path, process::Command};
fn git(top: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
    let out = Command::new("git").args(args).current_dir(top).output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "git {} failed: {}. Check the run base and retry.",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr)
        )));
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
        &["diff", "--raw", "--no-abbrev", "-M", "-z", base, "--"],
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
        });
    }
    let untracked = git(top, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    for bytes in untracked.split(|b| *b == 0).filter(|b| !b.is_empty()) {
        let path = String::from_utf8(bytes.to_vec()).map_err(io::Error::other)?;
        let data = read_working(top, &path)?;
        let binary = data.contains(&0) || std::str::from_utf8(&data).is_err();
        files.push(FileChange {
            path,
            status: Status::Added,
            old: None,
            new: String::from_utf8(data).ok(),
            binary,
        });
    }
    Ok(Diff { files })
}
fn read_working(top: &Path, path: &str) -> io::Result<Vec<u8>> {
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
