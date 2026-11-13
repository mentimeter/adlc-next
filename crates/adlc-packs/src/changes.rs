//! The diff starts at the commit recorded when the run opened.
use crate::PackError;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

fn trusted_git(top: &Path) -> Result<Command, PackError> {
    adlc_evidence::git_read_command(top)
        .map_err(|e| error(format!("Cannot locate trusted git: {e}.")))
}

fn git(top: &Path, args: &[&str]) -> Result<Output, PackError> {
    trusted_git(top)?
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| error(format!("Cannot run git: {e}.")))
}

fn state_error(message: String) -> PackError {
    PackError::new(
        message,
        "The run's saved state is missing or changed. Ask the owner to restart the run with /adlc-next.",
    )
}

fn hash_error(path: &str, error: &std::io::Error) -> PackError {
    PackError::new(
        format!("Cannot hash changed file `{path}`: {error}."),
        "Make the changed file readable or remove it from the change, then call done again.",
    )
}

/// Include paths as well as content, including an explicit null for deletions.
pub(crate) fn snapshot(top: &Path, run_dir: &Path) -> Result<Value, PackError> {
    let mut files = Vec::new();
    for path in changed_files(top, &base(run_dir)?)? {
        let full = top.join(&path);
        let content = match std::fs::symlink_metadata(&full) {
            Ok(meta) if meta.file_type().is_symlink() => std::fs::read_link(&full).map(|target| {
                [
                    b"symlink\0".as_slice(),
                    target.as_os_str().as_encoded_bytes(),
                ]
                .concat()
            }),
            // Gitlinks and nested repositories are identified by their commit.
            // An uninitialised repository gets a stable directory marker.
            Ok(meta) if meta.is_dir() => Ok(match git(&full, &["rev-parse", "--verify", "HEAD"]) {
                Ok(out) if out.status.success() => out.stdout,
                _ => b"directory\0".to_vec(),
            }),
            Err(e) => Err(e),
            _ => std::fs::read(&full),
        };
        let sha256 = match content {
            Ok(bytes) => Some(format!("{:x}", Sha256::digest(bytes))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(hash_error(&path, &e)),
        };
        files.push(json!({"path":path, "sha256":sha256}));
    }
    Ok(json!({"files":files}))
}

/// Paths whose content or presence changed, independent of snapshot entry order.
pub fn differ(before: &Value, after: &Value) -> Vec<String> {
    let files = |snapshot: &Value| -> BTreeMap<String, Value> {
        snapshot["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|file| Some((file["path"].as_str()?.into(), file["sha256"].clone())))
            .collect()
    };
    let before = files(before);
    let after = files(after);
    let paths: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    paths
        .into_iter()
        .filter(|path| before.get(*path) != after.get(*path))
        .cloned()
        .collect()
}

pub(crate) fn load_built(run_dir: &Path) -> Result<Value, PackError> {
    let bytes = std::fs::read(run_dir.join("built.json"))
        .map_err(|e| state_error(format!("Cannot read required built.json: {e}.")))?;
    serde_json::from_slice(&bytes).map_err(|e| state_error(format!("Invalid built.json: {e}.")))
}

pub(crate) fn save_built(run_dir: &Path, snapshot: &Value) -> Result<(), PackError> {
    let temp = run_dir.join("built.json.tmp");
    std::fs::write(&temp, format!("{snapshot}\n"))
        .and_then(|()| std::fs::rename(temp, run_dir.join("built.json")))
        .map_err(|e| state_error(format!("Cannot save built.json: {e}.")))
}
fn error(message: String) -> PackError {
    PackError::new(
        message,
        "Check git and the run folder, restore the run's base file if needed, then repeat the request.",
    )
}
fn success(out: Output) -> Result<Vec<u8>, PackError> {
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(error(format!(
            "Git failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )))
    }
}
pub fn record_base(top: &Path, run_dir: &Path) -> Result<(), PackError> {
    let head = git(top, &["rev-parse", "--verify", "-q", "HEAD^{commit}"])?;
    let bytes = if head.status.code() == Some(1) {
        // Write the empty tree too, so diff works in an otherwise empty object store.
        success(git(top, &["hash-object", "-w", "-t", "tree", "--stdin"])?)?
    } else {
        success(head)?
    };
    std::fs::write(run_dir.join("base"), bytes)
        .map_err(|e| state_error(format!("Cannot record the run base: {e}.")))
}
pub fn base(run_dir: &Path) -> Result<String, PackError> {
    let text = std::fs::read_to_string(run_dir.join("base"))
        .map_err(|e| state_error(format!("Cannot read the run base: {e}.")))?;
    let id = text.trim();
    if ![40, 64].contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(state_error("The run base is not a git object id.".into()));
    }
    Ok(id.into())
}
pub fn changed_files(top: &Path, base: &str) -> Result<Vec<String>, PackError> {
    let diff = adlc_signals::read_diff(top, Some(base)).map_err(|e| {
        if let Some(file) = e
            .get_ref()
            .and_then(|e| e.downcast_ref::<adlc_signals::WorkingFileError>())
        {
            hash_error(&file.path, &file.error)
        } else {
            error(format!("Cannot read changed files: {e}"))
        }
    })?;
    let mut paths = BTreeSet::new();
    for file in diff.files {
        if let adlc_signals::Status::Renamed { from } = file.status {
            paths.insert(from);
        }
        paths.insert(file.path);
    }
    filtered_changes(top, base, &mut paths)?;
    Ok(paths.into_iter().collect())
}

fn git_input(top: &Path, args: &[&str], input: &[u8]) -> Result<Vec<u8>, PackError> {
    let mut command = trusted_git(top)?;
    command.args(args);
    command_input(command, input)
}

fn command_input(mut command: Command, input: &[u8]) -> Result<Vec<u8>, PackError> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| error(format!("Cannot run git: {e}.")))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(input));
        let out = child.wait_with_output();
        writer
            .join()
            .map_err(|_| error("Cannot feed paths to git; retry the diff.".into()))?
            .map_err(|e| error(format!("Cannot feed paths to git: {e}.")))?;
        success(out.map_err(|e| error(format!("Cannot read git output: {e}.")))?)
    })
}

fn base_attributes(top: &Path, base: &str, input: &[u8]) -> Result<Vec<u8>, PackError> {
    let temp = LineDiffDir::new()?;
    let index = temp.0.join("index");
    let out = trusted_git(top)?
        .env("GIT_INDEX_FILE", &index)
        .args(["read-tree", base])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| error(format!("Cannot read base attributes: {e}.")))?;
    success(out)?;
    let mut command = trusted_git(top)?;
    command.env("GIT_INDEX_FILE", index).args([
        "check-attr",
        "--cached",
        "-z",
        "--stdin",
        "filter",
    ]);
    command_input(command, input)
}

/// Signals skips cached paths with committed transformations. Check filtered
/// paths by raw bytes here until that reader can own the same conservative rule.
fn filtered_changes(
    top: &Path,
    base: &str,
    changed: &mut BTreeSet<String>,
) -> Result<(), PackError> {
    let tree = success(git(top, &["ls-tree", "-r", "-z", base])?)?;
    let mut blobs = BTreeMap::new();
    for entry in tree.split(|b| *b == 0).filter(|entry| !entry.is_empty()) {
        let tab = entry
            .iter()
            .position(|b| *b == b'\t')
            .ok_or_else(|| error("Invalid base tree entry.".into()))?;
        let (header, path) = (&entry[..tab], &entry[tab + 1..]);
        let oid = header
            .split(|b| *b == b' ')
            .nth(2)
            .ok_or_else(|| error("Invalid base blob id.".into()))?;
        blobs.insert(path, oid);
    }
    let tracked = success(git(top, &["ls-files", "-z"])?)?;
    let paths: BTreeSet<_> = tracked
        .split(|b| *b == 0)
        .filter(|path| !path.is_empty())
        .chain(blobs.keys().copied())
        .collect();
    let input: Vec<_> = paths
        .into_iter()
        .flat_map(|p| p.iter().copied().chain([0]))
        .collect();
    let mut attrs = git_input(top, &["check-attr", "-z", "--stdin", "filter"], &input)?;
    attrs.extend(base_attributes(top, base, &input)?);
    let fields: Vec<_> = attrs.split(|b| *b == 0).collect();
    for attr in fields[..fields.len().saturating_sub(1)].chunks_exact(3) {
        if matches!(attr[2], b"unspecified" | b"unset") {
            continue;
        }
        let path = std::str::from_utf8(attr[0]).map_err(|_| {
            error("A filtered path is not UTF-8. Rename it to a UTF-8 path.".into())
        })?;
        if changed.contains(path) {
            continue;
        }
        let full = top.join(path);
        let hash = match std::fs::symlink_metadata(&full) {
            Ok(meta) if meta.is_file() => {
                // ./ prevents an option-shaped path; --no-filters ignores attributes.
                success(git(
                    top,
                    &["hash-object", "--no-filters", "--", &format!("./{path}")],
                )?)?
            }
            Ok(meta) if meta.is_symlink() => {
                let target = std::fs::read_link(&full)
                    .map_err(|e| error(format!("Cannot read filtered link `{path}`: {e}.")))?;
                git_input(
                    top,
                    &["hash-object", "--no-filters", "--stdin"],
                    target.as_os_str().as_encoded_bytes(),
                )?
            }
            Ok(_) => continue, // Gitlinks are handled by the signals reader.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                changed.insert(path.into());
                continue;
            }
            Err(e) => {
                return Err(error(format!(
                    "Cannot inspect filtered path `{path}`: {e}."
                )));
            }
        };
        if blobs.get(attr[0]).copied() != Some(hash.strip_suffix(b"\n").unwrap_or(&hash)) {
            changed.insert(path.into());
        }
    }
    Ok(())
}
/// A tracked file unchanged at build time is absent from the changed snapshot.
pub(crate) fn existed_at_base(top: &Path, base: &str, path: &str) -> Result<bool, PackError> {
    let out = git(top, &["ls-tree", "-z", "--name-only", base, "--", path])?;
    Ok(!success(out)?.is_empty())
}

/// Keep temporary indexes and comparisons outside the clone's working tree.
struct LineDiffDir(PathBuf);

impl LineDiffDir {
    fn new() -> Result<Self, PackError> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "adlc-pack-lines-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(|e| error(e.to_string()))?
                    .as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(error(format!("Cannot create line-diff folder: {e}."))),
            }
        }
    }
}

impl Drop for LineDiffDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn normalize_line_endings(
    top: &Path,
    base: &str,
    path: &str,
    before: &mut Vec<u8>,
    after: &mut Vec<u8>,
) -> Result<(), PackError> {
    let input = [path.as_bytes(), b"\0"].concat();
    let attrs = git_input(
        top,
        &["check-attr", "-z", "--stdin", "filter", "text", "eol"],
        &input,
    )?;
    let fields: Vec<_> = attrs.split(|b| *b == 0).collect();
    let value = |name: &[u8]| {
        fields[..fields.len().saturating_sub(1)]
            .chunks_exact(3)
            .find(|attr| attr[1] == name)
            .map(|attr| attr[2])
            .unwrap_or(b"unspecified")
    };
    let active = |value: &[u8]| !matches!(value, b"unspecified" | b"unset");
    let historical = base_attributes(top, base, &input)?;
    let historical: Vec<_> = historical.split(|b| *b == 0).collect();
    if active(value(b"filter"))
        || historical[..historical.len().saturating_sub(1)]
            .chunks_exact(3)
            .any(|attr| active(attr[2]))
        || value(b"text") == b"unset"
    {
        return Ok(());
    }
    let explicit = value(b"text") == b"set"
        || (value(b"text") != b"auto" && matches!(value(b"eol"), b"lf" | b"crlf"));
    // Only this config-value lookup may read system/global settings. `git config`
    // does not run filters, textconv, hooks or fsmonitor; all file reads stay isolated.
    let mut config = trusted_git(top)?;
    config
        .env("GIT_CONFIG_NOSYSTEM", "0")
        .env_remove("GIT_CONFIG_GLOBAL");
    for key in [
        "HOME",
        "USERPROFILE",
        "XDG_CONFIG_HOME",
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_GLOBAL",
    ] {
        if let Some(value) = std::env::var_os(key) {
            config.env(key, value);
        }
    }
    let autocrlf = config
        .args(["config", "--type=bool-or-str", "--get", "core.autocrlf"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| error(format!("Cannot read core.autocrlf: {e}.")))?;
    let autocrlf = if autocrlf.status.code() == Some(1) {
        Vec::new()
    } else {
        success(autocrlf)?
    };
    if !explicit
        && value(b"text") != b"auto"
        && !matches!(autocrlf.as_slice(), b"true\n" | b"input\n")
    {
        return Ok(());
    }
    for bytes in [before, after] {
        // Auto conversion leaves binary data and lone carriage returns alone.
        if !explicit
            && (bytes.contains(&0)
                || bytes
                    .iter()
                    .enumerate()
                    .any(|(i, b)| *b == b'\r' && bytes.get(i + 1) != Some(&b'\n')))
        {
            continue;
        }
        let mut written = 0;
        for i in 0..bytes.len() {
            if bytes[i] != b'\r' || bytes.get(i + 1) != Some(&b'\n') {
                bytes[written] = bytes[i];
                written += 1;
            }
        }
        bytes.truncate(written);
    }
    Ok(())
}

pub fn changed_lines(
    top: &Path,
    base: &str,
    path: &str,
) -> Result<Option<BTreeSet<usize>>, PackError> {
    if !top.join(path).is_file() {
        return Ok(Some(BTreeSet::new()));
    }
    let untracked = success(git(
        top,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            path,
        ],
    )?)?;
    if !untracked.is_empty() {
        return Ok(None);
    }
    let tree = success(git(top, &["ls-tree", "-z", base, "--", path])?)?;
    let mut before = if tree.is_empty() {
        Vec::new()
    } else {
        let oid = tree
            .split(|b| *b == b'\t')
            .next()
            .and_then(|header| header.split(|b| *b == b' ').nth(2))
            .and_then(|oid| std::str::from_utf8(oid).ok())
            .ok_or_else(|| error("Invalid base tree entry.".into()))?;
        success(git(top, &["cat-file", "blob", oid])?)?
    };
    let full = top.join(path);
    let symlink = std::fs::symlink_metadata(&full)
        .map_err(|e| error(format!("Cannot inspect changed file `{path}`: {e}.")))?
        .is_symlink();
    let mut after = if symlink {
        std::fs::read_link(&full).map(|target| target.as_os_str().as_encoded_bytes().to_vec())
    } else {
        std::fs::read(&full)
    }
    .map_err(|e| error(format!("Cannot read changed file `{path}`: {e}.")))?;
    if !symlink {
        normalize_line_endings(top, base, path, &mut before, &mut after)?;
    }
    let temp = LineDiffDir::new()?;
    std::fs::write(temp.0.join("before"), before)
        .and_then(|()| std::fs::write(temp.0.join("after"), after))
        .map_err(|e| error(format!("Cannot write line-diff files: {e}.")))?;
    let out = trusted_git(top)?
        .current_dir(&temp.0)
        .stdin(Stdio::null())
        .args([
            "diff",
            "--no-index",
            "--unified=0",
            "--inter-hunk-context=0",
            "--text",
            "--no-textconv",
            "--no-color",
            "--no-ext-diff",
            "--no-renames",
            "--diff-algorithm=histogram",
            "--",
            "before",
            "after",
        ])
        .output()
        .map_err(|e| error(format!("Cannot compare changed lines: {e}.")))?;
    // --no-index exits one when the raw bytes differ.
    let diff = if out.status.code() == Some(1) {
        out.stdout
    } else {
        success(out)?
    };
    let text = std::str::from_utf8(&diff).map_err(|_| error("Git diff is not UTF-8.".into()))?;
    let mut lines = BTreeSet::new();
    for header in text.lines().filter(|line| line.starts_with("@@ ")) {
        let range = header
            .split_whitespace()
            .nth(2)
            .and_then(|s| s.strip_prefix('+'))
            .ok_or_else(|| error("Invalid diff hunk header.".into()))?;
        let (start, count) = range.split_once(',').unwrap_or((range, "1"));
        let start = start.parse::<usize>().map_err(|e| error(e.to_string()))?;
        let count = count.parse::<usize>().map_err(|e| error(e.to_string()))?;
        let end = start
            .checked_add(count)
            .ok_or_else(|| error("Diff line number overflow.".into()))?;
        lines.extend(start..end);
    }
    Ok(Some(lines))
}
