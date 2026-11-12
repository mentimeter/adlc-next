use crate::{Diff, FileChange, Status};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// Reads two committed trees only. No index, worktree, filters or submodule programs.
pub fn diff_between(top: &Path, base: &str, head: &str) -> io::Result<Diff> {
    let top = absolute_top(top)?;
    let top = top.as_path();
    fn read(top: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
        let out = adlc_evidence::git_read_command(top)
            .map_err(io::Error::other)?
            // Keep this pure reader's tracing behavior: callers trace the gate
            // and evidence commands, not every blob read used by signal rules.
            .env_remove("GIT_TRACE2_EVENT")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .arg("--work-tree")
            .arg(top)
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
struct Git {
    top: PathBuf,
    overrides: Vec<(OsString, OsString)>,
}

impl Git {
    fn context(&self, args: &[&str], error: &dyn std::fmt::Display) -> io::Error {
        io::Error::other(format!(
            "git {} in {} failed: {error}. Check the repository, changed paths and run base, then retry the diff.",
            args.join(" "),
            self.top.display()
        ))
    }

    fn new(top: &Path) -> io::Result<Self> {
        let mut git = Self {
            top: absolute_top(top)?,
            overrides: [
                ("core.fileMode", "true"),
                ("core.symlinks", "true"),
                ("core.ignoreStat", "false"),
                ("core.trustctime", "true"),
                ("core.checkStat", "default"),
                ("core.autocrlf", "false"),
                (
                    "core.excludesFile",
                    if cfg!(windows) { "NUL" } else { "/dev/null" },
                ),
                ("diff.ignoreSubmodules", "none"),
                // Some Git versions refresh diff's index even without optional
                // locks. Compare stat-only records by raw bytes instead.
                ("diff.autoRefreshIndex", "false"),
                ("diff.external", ""),
            ]
            .into_iter()
            .map(|(key, value)| (key.into(), value.into()))
            .collect(),
        };
        // Config inspection cannot run filters. Scan once per repository, and
        // read names only: commands can contain arbitrary bytes and newlines.
        let args = [
            "config",
            "--null",
            "--name-only",
            "--get-regexp",
            "^filter\\..*\\.(clean|smudge|process)$",
        ];
        let filters = git.command(&args)?.output()?;
        if !filters.status.success() && filters.status.code() != Some(1) {
            return Err(git.context(&args, &String::from_utf8_lossy(&filters.stderr)));
        }
        for name in filters.stdout.split(|b| *b == 0).filter(|b| !b.is_empty()) {
            let suffix = name.iter().rposition(|b| *b == b'.').ok_or_else(|| {
                io::Error::other("Invalid filter key; repair the repository config and retry.")
            })?;
            let mut required = name[..suffix].to_vec();
            required.extend_from_slice(b".required");
            git.overrides.push((os_string(name)?, OsString::new()));
            git.overrides.push((os_string(&required)?, "false".into()));
        }
        Ok(git)
    }

    fn command(&self, args: &[&str]) -> io::Result<Command> {
        let mut command =
            adlc_evidence::git_read_command(&self.top).map_err(|e| self.context(args, &e))?;
        command
            .env_remove("GIT_TRACE2_EVENT")
            .env("GIT_OPTIONAL_LOCKS", "0");
        // Preserve any config entries the shared command builder supplies.
        // Unlike -c key=value, separate env keys handle '=' in filter names.
        let count = command
            .get_envs()
            .find(|(key, _)| *key == "GIT_CONFIG_COUNT")
            .and_then(|(_, value)| value)
            .map(|value| {
                value
                    .to_str()
                    .and_then(|v| v.parse::<usize>().ok())
                    .ok_or_else(|| {
                        io::Error::other(
                            "Invalid git config count; repair the command configuration and retry.",
                        )
                    })
            })
            .transpose()?
            .unwrap_or(0);
        for (i, (key, value)) in self.overrides.iter().enumerate() {
            command
                .env(format!("GIT_CONFIG_KEY_{}", count + i), key)
                .env(format!("GIT_CONFIG_VALUE_{}", count + i), value);
        }
        command
            .env(
                "GIT_CONFIG_COUNT",
                (count + self.overrides.len()).to_string(),
            )
            .arg("--work-tree")
            .arg(&self.top)
            .args(args);
        Ok(command)
    }

    fn run(&self, args: &[&str]) -> io::Result<Vec<u8>> {
        self.run_input(args, None)
    }

    fn run_input(&self, args: &[&str], input: Option<&[u8]>) -> io::Result<Vec<u8>> {
        let mut command = self.command(args)?;
        let out = if let Some(input) = input {
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| self.context(args, &e))?;
            let mut stdin = child.stdin.take().expect("piped stdin");
            // Drain stdout while feeding the batch, even for large repositories.
            std::thread::scope(|scope| -> io::Result<_> {
                let writer = scope.spawn(move || stdin.write_all(input));
                let out = child.wait_with_output()?;
                writer.join().map_err(|_| {
                    io::Error::other("Cannot hash tracked paths; retry the diff.")
                })??;
                Ok(out)
            })
            .map_err(|e| self.context(args, &e))?
        } else {
            command.output().map_err(|e| self.context(args, &e))?
        };
        if !out.status.success() {
            return Err(self.context(args, &String::from_utf8_lossy(&out.stderr)));
        }
        Ok(out.stdout)
    }
}

fn absolute_top(top: &Path) -> io::Result<PathBuf> {
    top.canonicalize().map_err(|error| {
        io::Error::other(format!(
            "Cannot locate repository {}: {error}. Check the repository directory, then retry the diff.",
            top.display()
        ))
    })
}

#[cfg(unix)]
fn os_string(bytes: &[u8]) -> io::Result<OsString> {
    use std::os::unix::ffi::OsStringExt;
    Ok(OsString::from_vec(bytes.to_vec()))
}
#[cfg(not(unix))]
fn os_string(bytes: &[u8]) -> io::Result<OsString> {
    String::from_utf8(bytes.to_vec())
        .map(OsString::from)
        .map_err(|_| {
            io::Error::other(
                "Cannot read a non-UTF8 path or config key; rename it and retry the diff.",
            )
        })
}
pub fn read_diff(top: &Path, base: Option<&str>) -> io::Result<Diff> {
    let reader = Git::new(top)?;
    read_diff_with(&reader, base)
}

fn read_diff_with(reader: &Git, base: Option<&str>) -> io::Result<Diff> {
    let top = reader.top.as_path();
    let git = |args: &[&str]| reader.run(args);
    let sparse = git(&["config", "--bool", "--get", "core.sparseCheckout"])
        .is_ok_and(|value| value == b"true\n");
    let mut sparse_absent = HashSet::new();
    let mut flagged = vec![];
    let entries = git(&["ls-files", "-v", "-z"])?;
    for entry in entries.split(|b| *b == 0).filter(|b| !b.is_empty()) {
        if entry.len() < 3 {
            return Err(io::Error::other(
                "Invalid index entry; repair the clone and retry.",
            ));
        }
        // Most index entries need no decoding. Unchanged non-UTF8 names must
        // not prevent reading unrelated paths; diagnostics can be lossy.
        if !entry[0].is_ascii_lowercase() && entry[0] != b'S' {
            continue;
        }
        let path = &entry[2..];
        let absent = if entry[0] == b'S' && sparse {
            match std::fs::symlink_metadata(top.join(os_string(path)?)) {
                Ok(_) => false,
                Err(e) if e.kind() == io::ErrorKind::NotFound => true,
                Err(e) => return Err(e),
            }
        } else {
            false
        };
        if entry[0] == b'S' && sparse && absent {
            sparse_absent.insert(path.to_vec());
        } else if entry[0].is_ascii_lowercase() || entry[0] == b'S' {
            flagged.push(String::from_utf8_lossy(path).into_owned());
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
            empty = String::from_utf8(git(&["mktree"])?).map_err(io::Error::other)?;
            empty.trim()
        }
    };
    let mut raw = git(&[
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--no-relative",
        "--ignore-submodules=dirty",
        "--raw",
        "--no-abbrev",
        "-M",
        "-z",
        base,
        "--",
    ])?;
    // The index is only a cache. Also inspect committed paths, without
    // rebuilding the index (which would hash every file and run filters).
    let mut fallback = HashSet::new();
    if git(&["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok() {
        let committed = git(&[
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
        ])?;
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
                fallback.insert(diff_path(path)?);
                raw.extend_from_slice(header);
                raw.push(0);
                raw.extend_from_slice(path);
                raw.push(0);
            }
        }
    }
    let submodule_heads = complete_raw_diff(reader, base, &mut raw, &mut fallback, &sparse_absent)?;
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
        let first = diff_path(
            fields
                .next()
                .ok_or_else(|| io::Error::other("Missing diff path; retry git diff."))?,
        )?;
        let (path, mut status) =
            match parts[4].as_bytes()[0] {
                b'R' => (
                    diff_path(fields.next().ok_or_else(|| {
                        io::Error::other("Missing rename path; retry git diff.")
                    })?)?,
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
        let new_mode = if fallback.contains(&path) && !sparse_absent.contains(path.as_bytes()) {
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
                Some(submodule_heads.get(&path).cloned().unwrap_or_else(|| {
                    Git::new(&top.join(&path))
                        .and_then(|git| git.run(&["rev-parse", "--verify", "HEAD"]))
                        .ok()
                        .and_then(|bytes| String::from_utf8(bytes).ok())
                        .map(|s| s.trim().into())
                        .unwrap_or_else(|| parts[3].into())
                }))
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
            Some(git(&["cat-file", "blob", parts[2]])?)
        };
        let new_bytes = if status == Status::Deleted {
            None
        } else {
            Some(if sparse_absent.contains(path.as_bytes()) {
                git(&["cat-file", "blob", parts[3]])?
            } else {
                read_working(top, &path)?
            })
        };
        if (fallback.contains(&path) || status == Status::Modified)
            && old_bytes == new_bytes
            && !mode_changed
        {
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
    let untracked = git(&["ls-files", "--others", "--exclude-standard", "-z"])?;
    for bytes in untracked.split(|b| *b == 0).filter(|b| !b.is_empty()) {
        let path = diff_path(bytes)?;
        if path.ends_with('/') {
            let path = path.trim_end_matches('/').to_string();
            let new = Git::new(&top.join(&path))
                .and_then(|git| git.run(&["rev-parse", "--verify", "HEAD"]))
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

/// Git's stat cache and built-in attributes can declare raw bytes unchanged.
/// Batch-hash the remaining base paths without either, then reuse the raw-byte
/// fallback. No index refresh, attribute conversion or per-file hash process.
fn complete_raw_diff(
    reader: &Git,
    base: &str,
    raw: &mut Vec<u8>,
    fallback: &mut HashSet<String>,
    sparse_absent: &HashSet<Vec<u8>>,
) -> io::Result<HashMap<String, String>> {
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
    let tree = reader.run(&["ls-tree", "-r", "-z", base])?;
    let mut batch = vec![];
    let mut candidates = vec![];
    let mut links = vec![];
    let mut submodule_heads = HashMap::new();
    for entry in tree.split(|b| *b == 0).filter(|b| !b.is_empty()) {
        let tab = entry.iter().position(|b| *b == b'\t').ok_or_else(|| {
            io::Error::other("Invalid base tree entry; repair the clone and retry the diff.")
        })?;
        let header = std::str::from_utf8(&entry[..tab]).map_err(io::Error::other)?;
        let parts: Vec<_> = header.split_whitespace().collect();
        if parts.len() != 3 {
            return Err(io::Error::other(
                "Invalid base tree entry; repair the clone and retry the diff.",
            ));
        }
        let path = &entry[tab + 1..];
        if path.contains(&b'\n') || path.contains(&b'\r') {
            return Err(io::Error::other(
                "Cannot batch-hash a tracked path containing a newline. Rename the path without newlines, then retry the diff.",
            ));
        }
        if (present.contains(path) && parts[0] != "160000") || sparse_absent.contains(path) {
            continue;
        }
        let disk_path = reader.top.join(os_string(path)?);
        let meta = match std::fs::symlink_metadata(&disk_path) {
            Ok(meta) => Some(meta),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        if parts[0] == "160000" {
            if disk_path.join(".git").exists() {
                let module = Git::new(&disk_path)?;
                let head = String::from_utf8(module.run(&["rev-parse", "--verify", "HEAD"])?)
                    .map_err(io::Error::other)?;
                let name = String::from_utf8_lossy(path).into_owned();
                let dirty = (!present.contains(path) || fallback.contains(&name))
                    && !read_diff_with(&module, Some("HEAD"))?.files.is_empty();
                if !present.contains(path) && (dirty || head.trim() != parts[2]) {
                    diff_path(path)?;
                    append_raw(raw, parts[0], parts[2], head.trim(), path);
                }
                // A reverted gitlink with dirty contents is still a change,
                // even when the committed-tree fallback supplied its record.
                if dirty {
                    fallback.remove(&name);
                }
                submodule_heads.insert(name, head.trim().to_string());
            }
        } else if meta.as_ref().is_some_and(|m| m.is_file()) {
            // Prefixing ./ avoids hash-object's quoted-path syntax even for a
            // filename beginning with a double quote. Newlines are refused above.
            batch.extend_from_slice(b"./");
            batch.extend_from_slice(path);
            batch.push(b'\n');
            candidates.push((parts[0], parts[2], path));
        } else if parts[0] == "120000" && meta.is_some_and(|m| m.file_type().is_symlink()) {
            links.push((parts[0], parts[2], path));
        } else {
            let path = diff_path(path)?;
            fallback.insert(path.clone());
            append_raw(raw, parts[0], parts[2], parts[2], path.as_bytes());
        }
    }
    if !links.is_empty() {
        // hash-object follows symlinks. Compare their target bytes against a
        // single batch of base blobs instead, including dangling links.
        let input = links
            .iter()
            .map(|(_, oid, _)| format!("{oid}\n"))
            .collect::<String>();
        let output = reader.run_input(&["cat-file", "--batch"], Some(input.as_bytes()))?;
        let mut remaining = output.as_slice();
        for (mode, oid, path) in links {
            let invalid = || {
                io::Error::other("Invalid base symlink blob; repair the clone and retry the diff.")
            };
            let end = remaining
                .iter()
                .position(|b| *b == b'\n')
                .ok_or_else(invalid)?;
            let size = std::str::from_utf8(&remaining[..end])
                .ok()
                .and_then(|header| header.split_whitespace().nth(2))
                .and_then(|size| size.parse::<usize>().ok())
                .ok_or_else(invalid)?;
            remaining = &remaining[end + 1..];
            let bytes = remaining.get(..size).ok_or_else(invalid)?;
            let target = std::fs::read_link(reader.top.join(os_string(path)?))?;
            if target.as_os_str().as_encoded_bytes() != bytes {
                let path = diff_path(path)?;
                fallback.insert(path.clone());
                append_raw(raw, mode, oid, oid, path.as_bytes());
            }
            remaining = remaining.get(size + 1..).ok_or_else(invalid)?;
        }
    }
    if !candidates.is_empty() {
        let hashes = reader.run_input(
            &["hash-object", "--no-filters", "--stdin-paths"],
            Some(&batch),
        )?;
        let hashes: Vec<_> = hashes
            .split(|b| *b == b'\n')
            .filter(|b| !b.is_empty())
            .collect();
        if hashes.len() != candidates.len() {
            return Err(io::Error::other(
                "Cannot hash all tracked paths; check the working tree and retry the diff.",
            ));
        }
        for ((mode, oid, path), hash) in candidates.into_iter().zip(hashes) {
            if hash != oid.as_bytes() {
                let path = diff_path(path)?;
                fallback.insert(path.clone());
                append_raw(raw, mode, oid, oid, path.as_bytes());
            }
        }
    }
    Ok(submodule_heads)
}

fn diff_path(path: &[u8]) -> io::Result<String> {
    String::from_utf8(path.to_vec()).map_err(|_| {
        io::Error::other(
            "Cannot represent a changed non-UTF8 path. Rename it to UTF-8, then retry the diff.",
        )
    })
}

fn append_raw(raw: &mut Vec<u8>, mode: &str, old: &str, new: &str, path: &[u8]) {
    raw.extend_from_slice(format!(":{mode} {mode} {old} {new} M\0").as_bytes());
    raw.extend_from_slice(path);
    raw.push(0);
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
