//! The diff starts at the commit recorded when the run opened.
use crate::PackError;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

#[cfg(test)]
thread_local! {
    pub(crate) static SNAPSHOT_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn trusted_git(top: &Path) -> Result<Command, PackError> {
    adlc_evidence::git_read_command(top)
        .map_err(|e| error(format!("Cannot locate trusted git: {e}.")))
}

pub(crate) fn git(top: &Path, args: &[&str]) -> Result<Output, PackError> {
    let mut command = trusted_git(top)?;
    command.args(args).stdin(Stdio::null());
    if args.first() == Some(&"hash-object") && args.contains(&"-w") {
        return command
            .output()
            .map_err(|e| error(format!("Cannot run git: {e}.")));
    }
    // A read that names its objects by full id runs once per request.
    adlc_evidence::reuse_object_git(top, args, || {
        adlc_evidence::git_output(&mut command, &[])
            .map_err(|e| error(format!("Cannot run git: {e}.")))
    })
}

/// The run's saved state is missing or changed: only a restart can repair it.
fn state_error(message: String) -> PackError {
    PackError::new(
        message,
        "The run's saved state is missing or changed. Ask the owner to restart the run with /adlc-next.",
    )
}

/// A run-folder read or write failed, but the run state is intact: fix the cause and retry.
fn io_error(message: String) -> PackError {
    PackError::new(
        message,
        "Fix the cause that the message names, then call done again.",
    )
}

/// A file error: a missing file or folder is changed state; any other error is I/O.
fn fs_error(message: String, e: &std::io::Error) -> PackError {
    if e.kind() == std::io::ErrorKind::NotFound {
        state_error(message)
    } else {
        io_error(message)
    }
}

fn hash_error(path: &str, error: &std::io::Error) -> PackError {
    PackError::new(
        format!("Cannot hash changed file `{path}`: {error}."),
        "Make the changed file readable or remove it from the change, then call done again.",
    )
}

/// Include paths as well as content, including an explicit null for deletions.
pub(crate) fn snapshot(top: &Path, run_dir: &Path) -> Result<Value, PackError> {
    ChangeSnapshot::read_in(top, run_dir, &base(run_dir)?)?.snapshot()
}

/// Identify the current HEAD and Git-visible working files without running checkout filters.
/// An unreadable snapshot cannot establish that two checkouts match.
pub fn checkout_fingerprint(top: &Path) -> Option<String> {
    checkout_fingerprint_in(top, None)
}

/// [`checkout_fingerprint`], dropping unchanged untracked files that `run_dir`'s ignore
/// baseline exempts.
pub fn checkout_fingerprint_in(top: &Path, run_dir: Option<&Path>) -> Option<String> {
    let commit = match adlc_evidence::batched_rev(top, "HEAD") {
        Some(commit) => commit,
        None => {
            let head = git(top, &["rev-parse", "--verify", "--quiet", "HEAD"]).ok()?;
            match head.status.code()? {
                0 => String::from_utf8(head.stdout).ok()?.trim().to_owned(),
                1 => String::new(), // An unborn branch has no starting commit.
                _ => return None,
            }
        }
    };
    let base = if commit.is_empty() {
        empty_tree(top).ok()?
    } else {
        commit.clone()
    };
    let change = ChangeSnapshot::read_with_baseline(top, &base, run_dir).ok()?;
    let mut digest = Sha256::new();
    digest.update(commit.as_bytes());
    digest.update([0]);
    digest.update(serde_json::to_vec(&change.snapshot().ok()?).ok()?);
    #[cfg(unix)]
    for path in &change.paths {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::symlink_metadata(top.join(path)) {
            digest.update(meta.permissions().mode().to_le_bytes());
        }
    }
    Some(adlc_evidence::lower_hex(&digest.finalize()))
}

fn snapshot_paths(top: &Path, paths: &[String]) -> Result<Value, PackError> {
    let mut files = Vec::new();
    for path in paths {
        let full = top.join(path);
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
            Ok(bytes) => Some(adlc_evidence::lower_hex(&Sha256::digest(bytes))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(hash_error(path, &e)),
        };
        files.push(json!({"path":path, "sha256":sha256}));
    }
    Ok(json!({"files":files}))
}

/// A change snapshot without the run's own recognized data files: direct entries under
/// `.adlc/changes/<folder>/` whose name [`adlc_evidence::run_data::listed`] names. A later
/// step changes these files without changing the code that a passing result covers.
pub(crate) fn without_run_data(folder: &str, snapshot: &Value) -> Value {
    let mut out = snapshot.clone();
    let Some(files) = out.get_mut("files").and_then(Value::as_array_mut) else {
        return out;
    };
    let prefix = format!(".adlc/changes/{folder}/");
    files.retain(|file| {
        let Some(path) = file["path"].as_str() else {
            return true;
        };
        let Some(name) = path.strip_prefix(&prefix) else {
            return true;
        };
        !adlc_evidence::run_data::listed(name)
    });
    out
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
        .map_err(|e| fs_error(format!("Cannot read required built.json: {e}."), &e))?;
    serde_json::from_slice(&bytes).map_err(|e| state_error(format!("Invalid built.json: {e}.")))
}

/// [`load_built`], dropping each entry that `run_dir`'s ignore baseline exempts now
/// (contract §9.2, "The ignore baseline") and each entry in a tool-owned folder
/// ("Folders that tools own"). A `built.json` can hold such an entry when a `build`
/// that ignored the baseline saved it, or when a tool wrote the folder's `.gitignore`
/// before or after `build`.
pub(crate) fn load_built_in(top: &Path, run_dir: &Path) -> Result<Value, PackError> {
    let mut built = load_built(run_dir)?;
    let Some(files) = built["files"].as_array_mut() else {
        return Ok(built);
    };
    let path = |file: &Value| {
        file["path"]
            .as_str()
            .map(|path| path.trim_end_matches('/').to_owned())
    };
    if !files.is_empty() {
        let owned = adlc_evidence::ignore_baseline::tool_owned_now(top).map_err(baseline_error)?;
        if !owned.is_empty() {
            files.retain(|file| {
                path(file).is_none_or(|file| {
                    !adlc_evidence::ignore_baseline::in_tool_owned(&owned, &file)
                        && !owned.contains(&format!("{file}/"))
                })
            });
        }
    }
    let Some(baseline) = adlc_evidence::ignore_baseline::saved(run_dir) else {
        return Ok(built);
    };
    if !files
        .iter()
        .filter_map(path)
        .any(|file| baseline.may_exempt(&file))
    {
        return Ok(built);
    }
    let exempt: BTreeSet<String> = baseline
        .exempt(top)
        .map_err(baseline_error)?
        .into_iter()
        .map(|path| path.trim_end_matches('/').to_owned())
        .collect();
    files.retain(|file| path(file).is_none_or(|file| !exempt.contains(&file)));
    Ok(built)
}

/// The most record commits that [`reconcile_record_commits`] reads back from `HEAD`. A run
/// makes one at each passing `done`, and none at a refused one.
const RECORD_COMMITS_READ: usize = 32;

/// Applies the core's record commits between the run base and `HEAD` to the snapshot `built`,
/// and gives the paths that it applied (contract §7.2, "Folded run files").
///
/// After a step passes, the core commits the run record of `folder` and deletes the run files
/// that it folds. Those paths are the core's own, not a change of the step. A record commit has
/// one parent, the run record added or changed as a regular file, and each other path a
/// deleted run file that a record folds. The commits count also under later commits of another
/// shape, such as an agent's test commit. A path takes its state at `HEAD` only when `built`
/// holds its state before one of those commits, and no later commit changed the path after the
/// newest record commit that changed it. Any other path stays as `built` holds it, so a later
/// check still counts it.
pub(crate) fn reconcile_record_commits(
    top: &Path,
    folder: &str,
    base: &str,
    built: &mut Value,
) -> Result<BTreeSet<String>, PackError> {
    let mut applied = BTreeSet::new();
    let commits = record_commits(top, folder, base)?;
    let paths: BTreeSet<&str> = commits
        .iter()
        .flat_map(|commit| commit.paths.iter().map(String::as_str))
        .collect();
    if paths.is_empty() {
        return Ok(applied);
    }
    let names: Vec<&str> = paths.iter().copied().collect();
    let at_base = BaseFiles::read(top, base, &names)?;
    // The snapshot entry of `path` in a tree: none when it matches the base.
    let entry = |files: &BaseFiles, path: &str| -> Result<Option<Value>, PackError> {
        if files.entries.get(path) == at_base.entries.get(path) {
            return Ok(None);
        }
        Ok(Some(json!(files.bytes(path)?.map(|bytes| {
            adlc_evidence::lower_hex(&Sha256::digest(bytes))
        }))))
    };
    let head = BaseFiles::read(top, "HEAD", &names)?;
    let mut before = Vec::new();
    let mut after = Vec::new();
    for commit in &commits {
        before.push(BaseFiles::read(top, &commit.parent, &names)?);
        after.push(BaseFiles::read(top, &commit.id, &names)?);
    }
    let Some(files) = built["files"].as_array_mut() else {
        return Ok(applied);
    };
    for path in paths {
        // A later commit that changed the path, such as a run file that the agent adds again
        // after the record commit folded it, is the agent's change and counts.
        let Some(newest) = commits
            .iter()
            .position(|commit| commit.paths.iter().any(|p| p == path))
        else {
            continue;
        };
        if entry(&after[newest], path)? != entry(&head, path)? {
            continue;
        }
        let held = files
            .iter()
            .find(|file| file["path"] == path)
            .map(|file| file["sha256"].clone());
        let mut matched = false;
        for tree in &before {
            matched |= entry(tree, path)? == held;
        }
        if !matched {
            continue;
        }
        files.retain(|file| file["path"] != path);
        if let Some(sha256) = entry(&head, path)? {
            files.push(json!({"path": path, "sha256": sha256}));
        }
        applied.insert(path.to_owned());
    }
    Ok(applied)
}

/// A record commit of the run folder: its id, its one parent and the paths that it changes.
struct RecordCommit {
    id: String,
    parent: String,
    paths: Vec<String>,
}

/// The most commits that [`record_commits`] looks at from `HEAD` back to the run base. A
/// longer run counts the older record commits as changes. That refuses, it never hides.
const COMMITS_SCANNED: usize = 256;

/// The record commits of `folder` on the first-parent line from `HEAD` back to `base`, newest
/// first, up to [`RECORD_COMMITS_READ`] commits. A commit of another shape is skipped, not a
/// stop. A git failure, such as a `base` that git does not know, gives none.
fn record_commits(top: &Path, folder: &str, base: &str) -> Result<Vec<RecordCommit>, PackError> {
    let max = format!("--max-count={COMMITS_SCANNED}");
    let not_base = format!("^{base}");
    let Ok(list) = success(git(
        top,
        &[
            "rev-list",
            "--first-parent",
            "--parents",
            &max,
            "--end-of-options",
            "HEAD",
            &not_base,
        ],
    )?) else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for line in String::from_utf8_lossy(&list).lines() {
        if found.len() >= RECORD_COMMITS_READ {
            break;
        }
        if let Some(commit) = record_commit(top, folder, line)? {
            found.push(commit);
        }
    }
    Ok(found)
}

/// The record commit that a `rev-list --parents` line names, or `None` when the commit has
/// not exactly one parent or not the shape of a record commit of `folder`.
fn record_commit(top: &Path, folder: &str, line: &str) -> Result<Option<RecordCommit>, PackError> {
    let prefix = format!(".adlc/changes/{folder}/");
    let [id, parent] = line.trim().split(' ').collect::<Vec<_>>()[..] else {
        return Ok(None);
    };
    let raw = success(git(
        top,
        &[
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--end-of-options",
            parent,
            id,
        ],
    )?)?;
    Ok(record_paths(&raw, &prefix).map(|paths| RecordCommit {
        id: id.to_owned(),
        parent: parent.to_owned(),
        paths,
    }))
}

/// Whether `commit` has the shape of a record commit of `folder` (contract §7.2, "How the core
/// commits the record"): one parent, the run record added or changed as a regular file, and
/// besides it only deleted run files that a record folds. A git failure gives `false`, so the
/// caller still checks the commit.
pub fn is_record_commit(top: &Path, folder: &str, commit: &str) -> bool {
    let Ok(out) = git(
        top,
        &[
            "rev-list",
            "--parents",
            "--max-count=1",
            "--end-of-options",
            commit,
        ],
    ) else {
        return false;
    };
    let Ok(line) = success(out) else {
        return false;
    };
    matches!(
        record_commit(top, folder, &String::from_utf8_lossy(&line)),
        Ok(Some(_))
    )
}

/// The paths of a raw `diff-tree -z` output when it has the shape of a record commit under
/// `prefix`: the run record added or changed as a regular file, and only deleted run files that
/// a record folds besides it. `None` for any other shape.
fn record_paths(raw: &[u8], prefix: &str) -> Option<Vec<String>> {
    let mut fields = raw.split(|b| *b == 0).filter(|field| !field.is_empty());
    let mut paths = Vec::new();
    while let Some(header) = fields.next() {
        let header = std::str::from_utf8(header).ok()?;
        let path = std::str::from_utf8(fields.next()?).ok()?;
        let [_, new_mode, _, _, status] = header
            .trim_start_matches(':')
            .split(' ')
            .collect::<Vec<_>>()[..]
        else {
            return None;
        };
        let name = path
            .strip_prefix(prefix)
            .filter(|name| !name.contains('/'))?;
        let core_wrote = if name == adlc_evidence::run_data::RUN_RECORD {
            new_mode == "100644" && matches!(status, "A" | "M")
        } else {
            status == "D" && adlc_evidence::run_data::folds(name)
        };
        if !core_wrote {
            return None;
        }
        paths.push(path.to_owned());
    }
    (!paths.is_empty()).then_some(paths)
}

fn baseline_error(e: adlc_evidence::ignore_baseline::Error) -> PackError {
    let mut error = PackError::new(e.message, e.next);
    error.kind = crate::ErrorKind::Refusal(e.code);
    error
}

pub(crate) fn save_built(run_dir: &Path, snapshot: &Value) -> Result<(), PackError> {
    adlc_evidence::write_atomic(
        &run_dir.join("built.json"),
        format!("{snapshot}\n").as_bytes(),
    )
    .map_err(|e| fs_error(format!("Cannot save built.json: {e}."), &e))
}

/// Captures the current clean checkout into `built.json` when the owner chooses `continue`
/// past a failed `build` step, so later safe phases (`static-checks`, `mutation`, `review`)
/// check the exact tree whose `fail` statement was recorded.
pub fn record_built(top: &Path, run_dir: &Path) -> Result<(), PackError> {
    let snap = snapshot(top, run_dir)?;
    save_built(run_dir, &snap)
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
        Err(git_failed(&out))
    }
}

fn git_failed(out: &Output) -> PackError {
    error(format!("Git {}.", git_stopped(out)))
}

/// Git's exit status and its first error line, such as `stopped with exit 128: fatal: ...`.
pub(crate) fn git_stopped(out: &Output) -> String {
    let line = String::from_utf8_lossy(&out.stderr)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("no error output")
        .trim_end_matches('.')
        .to_owned();
    let status = out
        .status
        .code()
        .map_or_else(|| "a signal".to_owned(), |code| format!("exit {code}"));
    format!("stopped with {status}: {line}")
}

/// List tracked and untracked paths. The reader blanks clone filters and config-defined
/// hooks, and clone config cannot name an excludes file that hides paths.
pub(crate) fn visible_paths(top: &Path) -> Result<Vec<u8>, PackError> {
    let reader = adlc_evidence::GitReader::open(top)
        .map_err(|e| error(format!("Cannot locate trusted git: {e}.")))?;
    let mut command = reader.command();
    command.stdin(Stdio::null()).args([
        "-c",
        "core.untrackedCache=false",
        "-c",
        if cfg!(windows) {
            "core.excludesFile=NUL"
        } else {
            "core.excludesFile=/dev/null"
        },
        "ls-files",
        "--cached",
        "--others",
        "--exclude-standard",
        "-z",
    ]);
    success(
        adlc_evidence::git_output(&mut command, &[])
            .map_err(|e| error(format!("Cannot run git: {e}.")))?,
    )
}
/// List the paths in the index, as `visible_paths` does with the same reader.
pub(crate) fn tracked_paths(top: &Path) -> Result<Vec<u8>, PackError> {
    let reader = adlc_evidence::GitReader::open(top)
        .map_err(|e| error(format!("Cannot locate trusted git: {e}.")))?;
    let mut command = reader.command();
    command
        .stdin(Stdio::null())
        .args(["ls-files", "--cached", "-z"]);
    success(
        adlc_evidence::git_output(&mut command, &[])
            .map_err(|e| error(format!("Cannot run git: {e}.")))?,
    )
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
        .map_err(|e| fs_error(format!("Cannot record the run base: {e}."), &e))?;
    clear_config_base(run_dir)
}
/// Retroactive runs measure all checks from their checked merge-base.
pub fn record_base_at(top: &Path, run_dir: &Path, base: &str) -> Result<(), PackError> {
    let bytes = success(git(
        top,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{commit}}"),
        ],
    )?)?;
    std::fs::write(run_dir.join("base"), bytes)
        .map_err(|e| fs_error(format!("Cannot record the run base: {e}."), &e))?;
    clear_config_base(run_dir)
}
/// The empty tree in this repository's object format, without writing an object.
pub fn empty_tree(top: &Path) -> Result<String, PackError> {
    if let Some(id) = adlc_evidence::empty_tree_id(top) {
        return Ok(id.into());
    }
    let bytes = success(git(top, &["hash-object", "-t", "tree", "--stdin"])?)?;
    Ok(String::from_utf8_lossy(&bytes).trim().into())
}
pub fn base(run_dir: &Path) -> Result<String, PackError> {
    let text = std::fs::read_to_string(run_dir.join("base"))
        .map_err(|e| fs_error(format!("Cannot read the run base: {e}."), &e))?;
    let id = text.trim();
    if !adlc_evidence::object_id(id) {
        return Err(state_error("The run base is not a git object id.".into()));
    }
    Ok(id.into())
}
/// The file in a run folder that names the run's config commit (contract §6, "The run's
/// config").
pub const CONFIG_BASE: &str = "config-base";

/// The commit whose `.adlc/config.json` the run's checks read: the newer commit of origin's
/// default branch that the core recorded in [`CONFIG_BASE`], or the run base without one.
pub fn config_base(run_dir: &Path) -> Result<String, PackError> {
    match std::fs::read_to_string(run_dir.join(CONFIG_BASE)) {
        Ok(text) => {
            let id = text.trim();
            if !adlc_evidence::object_id(id) {
                return Err(state_error(
                    "The run's config commit is not a git object id.".into(),
                ));
            }
            Ok(id.into())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => base(run_dir),
        Err(e) => Err(fs_error(
            format!("Cannot read the run's config commit: {e}."),
            &e,
        )),
    }
}

/// Forgets the run's config commit, so the checks read the config at the run base again. A new
/// run base makes an older config commit wrong.
fn clear_config_base(run_dir: &Path) -> Result<(), PackError> {
    match std::fs::remove_file(run_dir.join(CONFIG_BASE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(fs_error(
            format!("Cannot reset the run's config commit: {e}."),
            &e,
        )),
        _ => Ok(()),
    }
}

/// Records `commit` as the run's config commit ([`config_base`]).
pub fn record_config_base(top: &Path, run_dir: &Path, commit: &str) -> Result<(), PackError> {
    let bytes = success(git(
        top,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{commit}^{{commit}}"),
        ],
    )?)?;
    adlc_evidence::write_atomic(&run_dir.join(CONFIG_BASE), &bytes)
        .map_err(|e| fs_error(format!("Cannot record the run's config commit: {e}."), &e))
}

pub fn changed_files(top: &Path, base: &str) -> Result<Vec<String>, PackError> {
    Ok(ChangeSnapshot::read(top, base)?.paths)
}

/// [`changed_files`], dropping unchanged untracked files that `run_dir`'s ignore baseline
/// exempts (contract §9.2, "The ignore baseline").
pub fn changed_files_in(top: &Path, run_dir: &Path, base: &str) -> Result<Vec<String>, PackError> {
    Ok(ChangeSnapshot::read_in(top, run_dir, base)?.paths)
}

pub(crate) struct BaseFiles<'a> {
    top: &'a Path,
    entries: BTreeMap<String, Option<String>>,
}

impl<'a> BaseFiles<'a> {
    pub(crate) fn read(top: &'a Path, base: &str, paths: &[&str]) -> Result<Self, PackError> {
        let mut args = vec!["ls-tree", "-z", base, "--"];
        args.extend_from_slice(paths);
        let raw = success(git(top, &args)?)?;
        let invalid = || error("Cannot read base tree entries.".into());
        let mut entries = BTreeMap::new();
        for entry in std::str::from_utf8(&raw)
            .map_err(|_| invalid())?
            .split_terminator('\0')
        {
            let (header, path) = entry.split_once('\t').ok_or_else(invalid)?;
            let oid = header
                .strip_prefix("100644 blob ")
                .or_else(|| header.strip_prefix("100755 blob "));
            entries.insert(path.into(), oid.map(str::to_owned));
        }
        Ok(Self { top, entries })
    }

    pub(crate) fn is_file(&self, path: &str) -> bool {
        matches!(self.entries.get(path), Some(Some(_)))
    }

    pub(crate) fn bytes(&self, path: &str) -> Result<Option<Vec<u8>>, PackError> {
        match self.entries.get(path) {
            None => Ok(None),
            Some(Some(oid)) => success(git(self.top, &["cat-file", "blob", oid])?).map(Some),
            Some(None) => Err(PackError::new(
                format!("`{path}` is not a regular file at the run base."),
                "Use a regular file and start a new run.",
            )),
        }
    }
}

fn signal_snapshot(top: &Path, base: &str) -> Result<adlc_signals::DiffSnapshot, PackError> {
    adlc_signals::read_diff_snapshot(top, base).map_err(|e| {
        if let Some(file) = e
            .get_ref()
            .and_then(|e| e.downcast_ref::<adlc_signals::WorkingFileError>())
        {
            hash_error(&file.path, &file.error)
        } else {
            error(format!("Cannot read changed files: {e}"))
        }
    })
}

fn signal_paths(diff: adlc_signals::Diff) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    for file in diff.files {
        if let adlc_signals::Status::Renamed { from } = file.status {
            paths.insert(from);
        }
        paths.insert(file.path);
    }
    paths
}

fn git_input(top: &Path, args: &[&str], input: &[u8]) -> Result<Vec<u8>, PackError> {
    let mut command = trusted_git(top)?;
    command.args(args);
    command_input(command, input)
}

fn command_input(mut command: Command, input: &[u8]) -> Result<Vec<u8>, PackError> {
    success(
        adlc_evidence::git_output(&mut command, input)
            .map_err(|e| error(format!("Cannot run git: {e}.")))?,
    )
}

/// Read attributes from the base's own attribute files through a temporary index.
/// Writing that index can start index hooks, so both steps carry the reader's
/// pins that turn off config-defined hooks.
fn base_attributes(top: &Path, base: &str, input: &[u8]) -> Result<Vec<u8>, PackError> {
    let reader = adlc_evidence::GitReader::open(top).map_err(|e| {
        PackError::new(
            format!("Cannot read base attributes: {}", e.message),
            e.next,
        )
    })?;
    let temp = LineDiffDir::new()?;
    let index = temp.0.join("index");
    let out = reader
        .command()
        .env("GIT_INDEX_FILE", &index)
        .args(["read-tree", base])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| error(format!("Cannot read base attributes: {e}.")))?;
    success(out)?;
    let mut command = reader.command();
    command.env("GIT_INDEX_FILE", index).args([
        "check-attr",
        "--cached",
        "-z",
        "--stdin",
        "filter",
        "text",
        "eol",
        "ident",
    ]);
    command_input(command, input)
}

fn base_blobs(top: &Path, base: &str) -> Result<BTreeMap<Vec<u8>, Vec<u8>>, PackError> {
    // The signal reader already listed this tree in the same snapshot read.
    let args = ["ls-tree", "-r", "-z", base];
    let tree = adlc_evidence::reuse_object_output(top, &args, || success(git(top, &args)?))?;
    let mut blobs = BTreeMap::new();
    for entry in tree.split(|b| *b == 0).filter(|entry| !entry.is_empty()) {
        let tab = entry
            .iter()
            .position(|b| *b == b'\t')
            .ok_or_else(|| error("Invalid base tree entry.".into()))?;
        let (header, path) = (&entry[..tab], &entry[tab + 1..]);
        if header.split(|b| *b == b' ').nth(1) != Some(b"blob") {
            continue;
        }
        let oid = header
            .split(|b| *b == b' ')
            .nth(2)
            .ok_or_else(|| error("Invalid base blob id.".into()))?;
        blobs.insert(path.to_vec(), oid.to_vec());
    }
    Ok(blobs)
}

#[derive(Default)]
struct Attributes {
    filter: Vec<u8>,
    text: Vec<u8>,
    eol: Vec<u8>,
    ident: Vec<u8>,
}

fn active(value: &[u8]) -> bool {
    !matches!(value, b"unspecified" | b"unset")
}

/// One attribute/config context for all paths and packs in a change snapshot.
pub(crate) struct ChangeSnapshot<'a> {
    top: &'a Path,
    base: String,
    renames: BTreeMap<String, String>,
    pub(crate) paths: Vec<String>,
    blobs: BTreeMap<Vec<u8>, Vec<u8>>,
    attrs: BTreeMap<Vec<u8>, Attributes>,
    filtered: BTreeSet<Vec<u8>>,
    autocrlf: Option<bool>,
    untracked: Option<BTreeSet<Vec<u8>>>,
    contents: BTreeMap<Vec<u8>, Vec<u8>>,
    lines_loaded: bool,
}

impl<'a> ChangeSnapshot<'a> {
    pub(crate) fn read(top: &'a Path, base: &str) -> Result<Self, PackError> {
        Self::read_with_baseline(top, base, None)
    }

    pub(crate) fn read_in(top: &'a Path, run_dir: &Path, base: &str) -> Result<Self, PackError> {
        Self::read_with_baseline(top, base, Some(run_dir))
    }

    fn read_with_baseline(
        top: &'a Path,
        base: &str,
        run_dir: Option<&Path>,
    ) -> Result<Self, PackError> {
        #[cfg(test)]
        SNAPSHOT_READS.set(SNAPSHOT_READS.get() + 1);
        let mut snapshot = signal_snapshot(top, base)?;
        if let Some(run_dir) = run_dir {
            adlc_signals::drop_baseline_exempt(top, run_dir, &mut snapshot.diff)
                .map_err(baseline_error)?;
        }
        let renames = snapshot
            .diff
            .files
            .iter()
            .filter_map(|file| match &file.status {
                adlc_signals::Status::Renamed { from } => Some((file.path.clone(), from.clone())),
                _ => None,
            })
            .collect();
        let mut changed = signal_paths(snapshot.diff);
        if let Some(plain) = snapshot.plain {
            return Ok(Self {
                top,
                base: base.into(),
                renames,
                paths: changed.into_iter().collect(),
                blobs: plain.blobs,
                contents: plain.contents,
                lines_loaded: true,
                attrs: BTreeMap::new(),
                filtered: BTreeSet::new(),
                autocrlf: None,
                untracked: Some(plain.untracked),
            });
        }
        let blobs = base_blobs(top, base)?;
        let tracked = success(git(top, &["ls-files", "-z"])?)?;
        let paths = tracked
            .split(|b| *b == 0)
            .filter(|path| !path.is_empty())
            .chain(blobs.keys().map(Vec::as_slice))
            .chain(changed.iter().map(|path| path.as_bytes()))
            .map(<[u8]>::to_vec)
            .collect();
        let mut context = Self::with_paths(top, base, blobs, paths)?;
        let inspect = context
            .filtered
            .iter()
            .filter(|path| !std::str::from_utf8(path).is_ok_and(|path| changed.contains(path)))
            .cloned()
            .collect();
        context.contents = blob_contents(top, &context.blobs, &inspect)?;
        filtered_changes(top, &context, &mut changed)?;
        Ok(Self {
            paths: changed.into_iter().collect(),
            renames,
            ..context
        })
    }

    fn with_paths(
        top: &'a Path,
        base: &str,
        blobs: BTreeMap<Vec<u8>, Vec<u8>>,
        paths: BTreeSet<Vec<u8>>,
    ) -> Result<Self, PackError> {
        let input: Vec<_> = paths
            .into_iter()
            .flat_map(|p| p.into_iter().chain([0]))
            .collect();
        let current = git_input(
            top,
            &[
                "check-attr",
                "-z",
                "--stdin",
                "filter",
                "text",
                "eol",
                "ident",
            ],
            &input,
        )?;
        let mut attrs: BTreeMap<Vec<u8>, Attributes> = BTreeMap::new();
        let fields: Vec<_> = current.split(|b| *b == 0).collect();
        for attr in fields[..fields.len().saturating_sub(1)].chunks_exact(3) {
            let entry = attrs.entry(attr[0].to_vec()).or_default();
            match attr[1] {
                b"filter" => entry.filter = attr[2].to_vec(),
                b"text" => entry.text = attr[2].to_vec(),
                b"eol" => entry.eol = attr[2].to_vec(),
                b"ident" => entry.ident = attr[2].to_vec(),
                _ => {}
            }
        }
        let mut filtered: BTreeSet<_> = attrs
            .iter()
            // `ident` collapses `$Id: ...$` when staged, so it can hide an edit too.
            .filter(|(_, attr)| active(&attr.filter) || active(&attr.ident))
            .map(|(path, _)| path.clone())
            .collect();
        // Without base .gitattributes, only info/attributes can set a base
        // filter. It overrides working-tree attributes too, so current covers it.
        if blobs
            .keys()
            .any(|path| path.rsplit(|b| *b == b'/').next() == Some(b".gitattributes".as_slice()))
        {
            let historical = base_attributes(top, base, &input)?;
            let fields: Vec<_> = historical.split(|b| *b == 0).collect();
            for attr in fields[..fields.len().saturating_sub(1)].chunks_exact(3) {
                if attr[1] == b"filter" && active(attr[2]) {
                    filtered.insert(attr[0].to_vec());
                }
            }
        }
        Ok(Self {
            top,
            base: base.into(),
            renames: BTreeMap::new(),
            paths: Vec::new(),
            blobs,
            attrs,
            filtered,
            autocrlf: None,
            untracked: None,
            contents: BTreeMap::new(),
            lines_loaded: false,
        })
    }

    pub(crate) fn snapshot(&self) -> Result<Value, PackError> {
        snapshot_paths(self.top, &self.paths)
    }
}

/// Signals skips cached paths with committed transformations. Check filtered
/// paths by raw bytes here until that reader can own the same conservative rule.
fn filtered_changes(
    top: &Path,
    context: &ChangeSnapshot,
    changed: &mut BTreeSet<String>,
) -> Result<(), PackError> {
    let contents = &context.contents;
    for raw_path in &context.filtered {
        let path = std::str::from_utf8(raw_path).map_err(|_| {
            error("A filtered path is not UTF-8. Rename it to a UTF-8 path.".into())
        })?;
        if changed.contains(path) {
            continue;
        }
        let full = top.join(path);
        let bytes = match std::fs::symlink_metadata(&full) {
            Ok(meta) if meta.is_file() => std::fs::read(&full)
                .map_err(|e| error(format!("Cannot read filtered path `{path}`: {e}.")))?,
            Ok(meta) if meta.is_symlink() => {
                let target = std::fs::read_link(&full)
                    .map_err(|e| error(format!("Cannot read filtered link `{path}`: {e}.")))?;
                target.as_os_str().as_encoded_bytes().to_vec()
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
        let Some(before) = contents.get(raw_path) else {
            changed.insert(path.into());
            continue;
        };
        let ident = context
            .attrs
            .get(raw_path)
            .is_some_and(|attr| active(&attr.ident) && !active(&attr.filter));
        let expanded = ident
            .then(|| context.blobs.get(raw_path))
            .flatten()
            .map(|oid| expand_ident(before, oid));
        if *before != bytes && expanded.as_ref() != Some(&bytes) {
            changed.insert(path.into());
        }
    }
    Ok(())
}

/// The checkout form of a base blob with `ident`: each `$Id$` becomes `$Id: <blob id> $`.
fn expand_ident(bytes: &[u8], oid: &[u8]) -> Vec<u8> {
    let mut keyword = b"$Id: ".to_vec();
    keyword.extend_from_slice(oid);
    keyword.extend_from_slice(b" $");
    let mut out = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some(at) = rest.windows(4).position(|w| w == b"$Id$") {
        out.extend_from_slice(&rest[..at]);
        out.extend_from_slice(&keyword);
        rest = &rest[at + 4..];
    }
    out.extend_from_slice(rest);
    out
}

pub(crate) fn blob_contents(
    top: &Path,
    blobs: &BTreeMap<Vec<u8>, Vec<u8>>,
    paths: &BTreeSet<Vec<u8>>,
) -> Result<BTreeMap<Vec<u8>, Vec<u8>>, PackError> {
    let selected: Vec<_> = paths
        .iter()
        .filter_map(|p| blobs.get(p).map(|oid| (p, oid)))
        .collect();
    if selected.is_empty() {
        return Ok(BTreeMap::new());
    }
    let ids: Vec<&[u8]> = selected.iter().map(|(_, oid)| oid.as_slice()).collect();
    let bytes = adlc_evidence::reuse_blob_bytes(top, &ids, |ids| read_blobs(top, ids))?;
    Ok(selected
        .into_iter()
        .map(|(path, _)| path.clone())
        .zip(bytes)
        .collect())
}

/// The bytes of each blob in `ids`, in order, through one `cat-file --batch`.
fn read_blobs(top: &Path, ids: &[&[u8]]) -> Result<Vec<Vec<u8>>, PackError> {
    let input: Vec<_> = ids
        .iter()
        .flat_map(|oid| oid.iter().copied().chain([b'\n']))
        .collect();
    let batch = git_input(top, &["cat-file", "--batch"], &input)?;
    let mut rest = batch.as_slice();
    let mut contents = Vec::with_capacity(ids.len());
    let invalid =
        || error("Cannot read base blobs; fetch missing objects and retry the diff.".into());
    for oid in ids {
        let newline = rest.iter().position(|b| *b == b'\n').ok_or_else(invalid)?;
        let header = std::str::from_utf8(&rest[..newline]).map_err(|_| invalid())?;
        let fields: Vec<_> = header.split_whitespace().collect();
        if fields.len() != 3 || fields[0].as_bytes() != *oid || fields[1] != "blob" {
            return Err(invalid());
        }
        let size = fields[2].parse::<usize>().map_err(|_| invalid())?;
        rest = &rest[newline + 1..];
        contents.push(rest.get(..size).ok_or_else(invalid)?.to_vec());
        rest = rest
            .get(size..)
            .and_then(|r| r.strip_prefix(b"\n"))
            .ok_or_else(invalid)?;
    }
    Ok(contents)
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
            // scratch: allow, production code; Drop removes this folder.
            let path = std::env::temp_dir().join(format!(
                "adlc-pack-lines-{}-{}-{}",
                std::process::id(),
                adlc_base::clock::system_now()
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

fn autocrlf(top: &Path) -> Result<bool, PackError> {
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
    Ok(matches!(autocrlf.as_slice(), b"true\n" | b"input\n"))
}

impl ChangeSnapshot<'_> {
    pub(crate) fn renamed_from(
        &mut self,
        path: &str,
        bytes: &[u8],
    ) -> Result<Option<String>, PackError> {
        let Some(from) = self.renames.get(path).cloned() else {
            return Ok(None);
        };
        if self.blobs.contains_key(path.as_bytes())
            || self.filtered.contains(path.as_bytes())
            || self.filtered.contains(from.as_bytes())
        {
            return Ok(None);
        }
        let entry = success(git(
            self.top,
            &[
                "--literal-pathspecs",
                "ls-tree",
                "-z",
                &self.base,
                "--",
                &from,
            ],
        )?)?;
        let mode = entry.split(|b| *b == b' ').next().unwrap_or_default();
        if !matches!(mode, b"100644" | b"100755") {
            return Ok(None);
        }
        let metadata = std::fs::symlink_metadata(self.top.join(path))
            .map_err(|e| error(format!("Cannot inspect renamed file `{path}`: {e}.")))?;
        if !metadata.is_file() {
            return Ok(None);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if (metadata.permissions().mode() & 0o111 != 0) != (mode == b"100755") {
                return Ok(None);
            }
        }
        #[cfg(not(unix))]
        {
            // Git keeps the executable bit in the index on filesystems without it.
            let index = success(git(
                self.top,
                &[
                    "--literal-pathspecs",
                    "ls-files",
                    "--stage",
                    "-z",
                    "--",
                    path,
                ],
            )?)?;
            if index.split(|b| *b == b' ').next() != Some(mode) {
                return Ok(None);
            }
        }
        let mut before = blob_contents(
            self.top,
            &self.blobs,
            &BTreeSet::from([from.as_bytes().to_vec()]),
        )?;
        let Some(mut before) = before.remove(from.as_bytes()) else {
            return Ok(None);
        };
        let mut after = bytes.to_vec();
        self.normalize_line_endings(path, &mut before, &mut after)?;
        Ok((before == after).then_some(from))
    }

    fn normalize_line_endings(
        &mut self,
        path: &str,
        before: &mut Vec<u8>,
        after: &mut Vec<u8>,
    ) -> Result<(), PackError> {
        let attr = self.attrs.get(path.as_bytes());
        let text = attr.map(|a| a.text.as_slice()).unwrap_or(b"unspecified");
        let eol = attr.map(|a| a.eol.as_slice()).unwrap_or(b"unspecified");
        if self.filtered.contains(path.as_bytes()) || text == b"unset" {
            return Ok(());
        }
        let explicit = text == b"set" || (text != b"auto" && matches!(eol, b"lf" | b"crlf"));
        let autocrlf = match self.autocrlf {
            Some(value) => value,
            None => {
                let value = autocrlf(self.top)?;
                self.autocrlf = Some(value);
                value
            }
        };
        if !explicit && text != b"auto" && !autocrlf {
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
}

pub fn changed_lines(
    top: &Path,
    base: &str,
    path: &str,
) -> Result<Option<BTreeSet<usize>>, PackError> {
    if !top.join(path).is_file() {
        return Ok(Some(BTreeSet::new()));
    }
    ChangeSnapshot::with_paths(
        top,
        base,
        base_blobs(top, base)?,
        BTreeSet::from([path.as_bytes().to_vec()]),
    )?
    .changed_lines(path)
}

impl ChangeSnapshot<'_> {
    pub(crate) fn changed_lines(
        &mut self,
        path: &str,
    ) -> Result<Option<BTreeSet<usize>>, PackError> {
        let top = self.top;
        if !top.join(path).is_file() {
            return Ok(Some(BTreeSet::new()));
        }
        if self.untracked.is_none() {
            let untracked = success(git(
                top,
                &["ls-files", "--others", "--exclude-standard", "-z"],
            )?)?;
            self.untracked = Some(
                untracked
                    .split(|b| *b == 0)
                    .filter(|p| !p.is_empty())
                    .map(<[u8]>::to_vec)
                    .collect(),
            );
        }
        if self
            .untracked
            .as_ref()
            .expect("loaded untracked paths")
            .contains(path.as_bytes())
        {
            return Ok(None);
        }
        if !self.lines_loaded {
            let paths = self
                .paths
                .iter()
                .map(|p| p.as_bytes().to_vec())
                .chain([path.as_bytes().to_vec()])
                .filter(|p| !self.contents.contains_key(p))
                .collect();
            self.contents
                .extend(blob_contents(top, &self.blobs, &paths)?);
            self.lines_loaded = true;
        }
        let mut before = if let Some(bytes) = self.contents.get(path.as_bytes()) {
            bytes.clone()
        } else {
            Vec::new()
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
            self.normalize_line_endings(path, &mut before, &mut after)?;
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
        // Only the hunk headers are read. The changed lines themselves may hold
        // any bytes: a binary file, or text in another encoding.
        let mut lines = BTreeSet::new();
        for header in diff
            .split(|byte| *byte == b'\n')
            .filter(|line| line.starts_with(b"@@ "))
        {
            // Git repeats the line after the range in the header. Read the range only.
            let range = header
                .split(|byte| *byte == b' ')
                .nth(2)
                .and_then(|range| std::str::from_utf8(range).ok())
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
}

#[cfg(test)]
mod record_commit_tests {
    use super::record_paths;

    /// Each row is a raw `diff-tree -z` entry list and the paths that a record commit of the
    /// run folder `.adlc/changes/r/` holds, or `None` for any other shape.
    #[test]
    fn only_the_shape_of_a_record_commit_is_the_core_own() {
        let id = "0".repeat(40);
        let entry = |mode: &str, status: &str, path: &str| {
            format!(":100644 {mode} {id} {id} {status}\0{path}\0")
        };
        let record = ".adlc/changes/r/run-record.json";
        let premortem = ".adlc/changes/r/premortem.json";
        let rows: [(&str, String, Option<Vec<&str>>); 8] = [
            (
                "record written",
                entry("100644", "M", record),
                Some(vec![record]),
            ),
            (
                "record with a folded file",
                entry("100644", "A", record) + &entry("000000", "D", premortem),
                Some(vec![record, premortem]),
            ),
            (
                "a code file",
                entry("100644", "M", record) + &entry("100644", "M", "src/lib.rs"),
                None,
            ),
            (
                "a folded file changed",
                entry("100644", "M", premortem),
                None,
            ),
            (
                "a kept file deleted",
                entry("000000", "D", ".adlc/changes/r/spec.md"),
                None,
            ),
            ("record removed", entry("000000", "D", record), None),
            ("record as a link", entry("120000", "M", record), None),
            (
                "another run folder",
                entry("100644", "M", ".adlc/changes/s/run-record.json"),
                None,
            ),
        ];
        for (name, raw, want) in rows {
            let want = want.map(|paths| paths.into_iter().map(String::from).collect::<Vec<_>>());
            assert_eq!(
                record_paths(raw.as_bytes(), ".adlc/changes/r/"),
                want,
                "{name}"
            );
        }
    }
}
