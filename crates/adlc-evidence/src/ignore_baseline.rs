//! Untracked ignore files that exist when a run starts, and the files they hide.
//!
//! An untracked ignore file counts as a change, even when it ignores itself, so an agent
//! cannot hide work with one (§9.2). A harness can write such a file before any run, for
//! example OpenCode's `.opencode/.gitignore`. `start` saves each untracked ignore file and
//! every file it hides, with a content hash. A later clean check exempts a saved ignore
//! file only while its bytes are unchanged, and still counts each file it hides that is
//! new or changed since start. Signal diffs, pack checks and review snapshots drop the
//! same unchanged files, so an unchanged harness or local file stays out of the change.
//!
//! The owner can also hide files with clone-local sources: `.git/info/exclude` or
//! `core.excludesFile`. These sources cannot exempt a change either. So `start` also saves
//! each untracked file that only such a source hides, with its hash. A later clean check
//! exempts it only while its hash is unchanged. It never reads the local sources again, so
//! a rule added after start hides nothing. Run files under `.adlc/changes/` are never saved.
//!
//! Git paths are data, never patterns. Listings pass folders as literal pathspecs, and
//! `check-ignore` reads each path as `./<path>`, so a name such as `:foo` keeps its
//! meaning. Each record git returns must match what was asked, and [`LIMITS`] bounds
//! every read. A read that breaks either rule refuses.

use crate::GitReader;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

pub const FILE: &str = "ignore-baseline.json";
pub const SCHEMA: &str = "adlc.ignore-baseline/1";
pub const INFO_EXCLUDE: &str = ".git/info/exclude";
pub const EXCLUDES_FILE: &str = "core.excludesFile";
const RUN_FILES: &str = ".adlc/changes/";

/// The next action of every refusal for a limit.
const LIMIT_NEXT: &str = "Ask the owner to remove the hidden files, or to move these ignore rules to a committed .gitignore, then retry.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
    pub next: String,
}

impl Error {
    fn new(code: &'static str, message: impl Into<String>, next: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            next: next.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for Error {}

/// The bounds of one baseline read.
#[derive(Clone, Copy, Debug)]
struct Limits {
    /// Saved files in total. Every clean check hashes them again.
    files: usize,
    /// Paths that one git listing may return.
    entries: usize,
    /// Bytes that one git command may write.
    bytes: usize,
    /// Bytes of folder paths that one folder listing may name.
    batch: usize,
}

const LIMITS: Limits = Limits {
    files: 20_000,
    entries: 200_000,
    bytes: 32 * 1024 * 1024,
    batch: 16 * 1024,
};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Baseline {
    schema: String,
    ignore_files: BTreeMap<String, String>,
    hidden: BTreeMap<String, String>,
    /// Untracked files that only a clone-local source hides. A core that does not know
    /// this field cannot read the file, and so uses the strict rule.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    local_ignored: BTreeMap<String, LocalFile>,
    /// Locally hidden paths that `start` does not accept, with their source. Only a
    /// refusal message uses them.
    #[serde(skip)]
    refused_local: BTreeMap<String, String>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalFile {
    /// `.git/info/exclude` or `core.excludesFile`.
    pub source: String,
    pub hash: String,
}

fn failure(error: crate::Error) -> Error {
    Error::new("evidence", error.message, error.next)
}

fn is_ignore_file(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case(".gitignore"))
}

/// Run files under `.adlc/changes/` are never exempt (§9.2).
fn is_run_file(path: &str) -> bool {
    path.get(..RUN_FILES.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(RUN_FILES))
}

/// The baseline that `start` saved in the run folder `dir`. A missing or unreadable
/// file gives `None`, which exempts nothing: the strict rule.
pub fn saved(dir: &Path) -> Option<Baseline> {
    std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Baseline>(&bytes).ok())
        .filter(|baseline| baseline.schema == SCHEMA)
}

/// Saves the baseline in a new run folder. A tree without untracked ignore files and
/// without locally hidden files writes nothing.
pub fn save(dir: &Path, baseline: &Baseline) -> Result<(), Error> {
    if baseline.is_empty() {
        return Ok(());
    }
    let path = dir.join(FILE);
    let bytes = serde_json::to_vec_pretty(baseline).expect("a baseline is plain JSON");
    std::fs::write(&path, bytes).map_err(|error| {
        Error::new(
            "state-io",
            format!(
                "Could not write the run state at {}: {error}.",
                path.display()
            ),
            "Check that the folder is writable and the disk is not full, then repeat the request.",
        )
    })
}

/// Captures the ignore baseline of the repository at `top` (with Git common dir `common_dir`).
pub fn current(top: &Path, common_dir: &Path) -> Result<Baseline, Error> {
    current_with(top, common_dir, LIMITS)
}

fn current_with(top: &Path, common_dir: &Path, limits: Limits) -> Result<Baseline, Error> {
    let reader = GitReader::open(top).map_err(failure)?;
    let mut ignore_files = BTreeMap::new();
    let mut others = Vec::new();
    let untracked = reader.untracked().map_err(failure)?;
    // A tool-owned folder never counts, so the baseline does not need to save it.
    let owned = tool_owned(&reader, top, &untracked)?;
    for path in untracked {
        if in_tool_owned(&owned, &path) {
            continue;
        }
        if is_ignore_file(&path) {
            let digest = digest(top, &path)?;
            ignore_files.insert(path, digest);
        } else {
            others.push(path);
        }
    }
    let sources: BTreeSet<String> = ignore_files.keys().cloned().collect();
    let hidden = hidden(&reader, top, &sources, limits)?;
    let mut accepted = BTreeMap::new();
    let mut refused_local = BTreeMap::new();
    for (path, source) in local_sources(top, common_dir, &others, limits)? {
        if is_run_file(&path) {
            refused_local.insert(path, source);
        } else {
            accepted.insert(path, source);
        }
    }
    if hidden.len() + accepted.len() > limits.files {
        let mut names: Vec<String> = sources.into_iter().collect();
        names.extend(accepted.values().cloned().collect::<BTreeSet<_>>());
        return Err(Error::new(
            "uncommitted-changes",
            format!(
                "Ignore sources hide more than {} untracked files, too many to check: {}.",
                limits.files,
                names.join(", ")
            ),
            LIMIT_NEXT,
        ));
    }
    let mut local_ignored = BTreeMap::new();
    for (path, source) in accepted {
        let hash = local_digest(top, &path)?;
        local_ignored.insert(path, LocalFile { source, hash });
    }
    Ok(Baseline {
        schema: SCHEMA.to_owned(),
        hidden,
        ignore_files,
        local_ignored,
        refused_local,
    })
}

/// The `paths` that only a clone-local source hides, with that source's name. This
/// uses the owner's own git settings, like the run-documents check.
fn local_sources(
    top: &Path,
    common_dir: &Path,
    paths: &[String],
    limits: Limits,
) -> Result<BTreeMap<String, String>, Error> {
    let mut out = BTreeMap::new();
    if paths.is_empty() {
        return Ok(out);
    }
    let mut command = Command::new("git");
    command.current_dir(top).args([
        "-c",
        "core.fsmonitor=false",
        "check-ignore",
        "--no-index",
        "-v",
        "-z",
        "--stdin",
    ]);
    let output = run(&mut command, &check_input(paths), limits)?;
    // check-ignore exits 1 when it matched nothing.
    match output.status.code() {
        Some(0) => {}
        Some(1) => return Ok(out),
        _ => {
            return Err(Error::new(
                "evidence",
                format!(
                    "Cannot check the local ignore rules: {}.",
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
                "Fix the git error, then retry.",
            ));
        }
    }
    let info_exclude = common_dir.join("info").join("exclude");
    let info_exclude = info_exclude.canonicalize().unwrap_or(info_exclude);
    for Record {
        source,
        pattern,
        path,
    } in records(&output.stdout, paths, false)?
    {
        // A matching negation means git does not hide the path.
        if source.is_empty() || pattern.starts_with('!') {
            continue;
        }
        let file = top.join(&source);
        let label = if source == INFO_EXCLUDE
            || file.canonicalize().is_ok_and(|file| file == info_exclude)
        {
            INFO_EXCLUDE
        } else if Path::new(&source).is_relative()
            && is_ignore_file(&source)
            && !source.split('/').any(|part| part == "..")
        {
            // A per-directory ignore file would already hide the path from the
            // untracked listing. Stay strict.
            continue;
        } else {
            EXCLUDES_FILE
        };
        out.insert(path, label.to_owned());
    }
    Ok(out)
}

/// The most bytes of an ignore file that a tool-owned folder can hold. A tool writes a
/// short one.
const TOOL_IGNORE_BYTES: u64 = 4 * 1024;

/// True when the ignore file at `path` ignores its whole folder, itself included: it is a
/// regular file with a rule `*`, `/*`, `**` or `/**`, and with no negation (`!`) rule.
fn ignores_whole_folder(top: &Path, path: &str) -> bool {
    let disk = top.join(path);
    let Ok(metadata) = std::fs::symlink_metadata(&disk) else {
        return false;
    };
    if !metadata.is_file() || metadata.len() > TOOL_IGNORE_BYTES {
        return false;
    }
    let Ok(text) = std::fs::read_to_string(&disk) else {
        return false;
    };
    let mut whole = false;
    for line in text.split('\n') {
        // Git drops trailing spaces that a backslash does not escape. Any other form
        // keeps the strict rule.
        let rule = line.trim_end_matches(' ');
        if rule.is_empty() || rule.starts_with('#') {
            continue;
        }
        if rule.starts_with('!') {
            return false;
        }
        whole |= matches!(rule, "*" | "/*" | "**" | "/**");
    }
    whole
}

/// The tool-owned folders among the `untracked` paths of the top-level repository at
/// `top`, each as `path/` (contract §9.2, "Folders that tools own"). A folder is
/// tool-owned when all of these hold:
///
/// - it holds an untracked ignore file that ignores the whole folder, the file included;
/// - git tracks no file in the folder;
/// - it is not the repository root and not under `.adlc/changes/`.
pub fn tool_owned(
    reader: &GitReader,
    top: &Path,
    untracked: &[String],
) -> Result<BTreeSet<String>, Error> {
    let folders: Vec<String> = untracked
        .iter()
        .filter(|path| {
            is_ignore_file(path)
                && path.contains('/')
                && !is_run_file(path)
                && ignores_whole_folder(top, path)
        })
        .filter_map(|path| {
            path.rsplit_once('/')
                .map(|(folder, _)| format!("{folder}/"))
        })
        .collect();
    if folders.is_empty() {
        return Ok(BTreeSet::new());
    }
    // The reader passes `--literal-pathspecs`, so a folder name is never a pattern.
    let mut args = vec!["ls-files", "-z", "--"];
    args.extend(folders.iter().map(String::as_str));
    let tracked = paths(&git(reader, &args, None, LIMITS)?)?;
    Ok(folders
        .into_iter()
        .filter(|folder| !tracked.iter().any(|path| path.starts_with(folder.as_str())))
        .collect())
}

/// The tool-owned folders of the repository at `top` now. See [`tool_owned`].
pub fn tool_owned_now(top: &Path) -> Result<BTreeSet<String>, Error> {
    let reader = GitReader::open(top).map_err(failure)?;
    let untracked = reader.untracked().map_err(failure)?;
    tool_owned(&reader, top, &untracked)
}

/// True when `path` is in one of the tool-owned `folders`.
pub fn in_tool_owned(folders: &BTreeSet<String>, path: &str) -> bool {
    folders
        .iter()
        .any(|folder| path.starts_with(folder.as_str()))
}

/// The most local ignored files that [`local_ignored_digest`] reads.
const IGNORED_FILES: usize = 20_000;

/// A digest of the local files that git ignores in the top-level repository at `top`, for the
/// repeat guards of `done` (contract §7.2, "Rules for `done`: an unchanged repeat"). A test
/// command can read such files, so a change to them can change the result of a check.
///
/// The digest leaves out:
///
/// - each folder whose name is in `caches`, such as a pack's dependency or cache folder;
/// - each folder that ignores itself with its own ignore file, such as a tool-owned folder;
/// - run files under `.adlc/changes/`;
/// - each path that the ignore baseline of `run_dir` saved, because the clean check already
///   counts a change to it.
///
/// It hashes each file's path, kind, size, modification time and mode, not its content. A
/// nested repository counts by its `.git` entry and HEAD. It is `None` when a read fails or
/// passes a limit of [`LIMITS`] or [`IGNORED_FILES`]: the caller then runs the check.
pub fn local_ignored_digest(
    top: &Path,
    run_dir: Option<&Path>,
    caches: &BTreeSet<String>,
) -> Option<String> {
    let reader = GitReader::open(top).ok()?;
    // The reader passes `--literal-pathspecs`, so a folder name is never a pattern.
    let listing = |extra: &[&str]| -> Option<Vec<String>> {
        let mut args = vec![
            "ls-files",
            "--others",
            "--ignored",
            "-z",
            "--exclude-per-directory=.gitignore",
        ];
        args.extend(extra);
        let found = paths(&git(&reader, &args, None, LIMITS).ok()?).ok()?;
        (found.len() <= LIMITS.entries).then_some(found)
    };
    let baseline = run_dir.and_then(saved);
    let skip = |path: &str| {
        is_run_file(path)
            || path
                .trim_end_matches('/')
                .split('/')
                .any(|part| caches.contains(part))
            || baseline.as_ref().is_some_and(|baseline| {
                baseline.hidden.contains_key(path) || baseline.local_ignored.contains_key(path)
            })
    };
    let mut entries: Vec<String> = Vec::new();
    let mut folders: Vec<String> = Vec::new();
    for path in listing(&["--directory", "--no-empty-directory"])? {
        if skip(&path) {
            continue;
        }
        if !path.ends_with('/') {
            entries.push(path);
        } else if std::fs::symlink_metadata(top.join(&path).join(".git")).is_ok() {
            // Git lists a nested repository as one `path/` entry.
            entries.push(path);
        } else if !ignores_whole_folder(top, &format!("{path}.gitignore")) {
            folders.push(path);
        }
    }
    for batch in batches(&folders, LIMITS.batch) {
        let mut extra = vec!["--"];
        extra.extend(batch.iter().map(String::as_str));
        entries.extend(listing(&extra)?.into_iter().filter(|path| !skip(path)));
        if entries.len() > IGNORED_FILES {
            return None;
        }
    }
    if entries.len() > IGNORED_FILES {
        return None;
    }
    entries.sort();
    entries.dedup();
    let mut hash = Sha256::new();
    for path in &entries {
        hash.update(path.as_bytes());
        hash.update([0]);
        if path.ends_with('/') {
            hash.update(nested_repo_digest(top, path).ok()?.as_bytes());
        } else {
            match std::fs::symlink_metadata(top.join(path)) {
                Ok(meta) => hash.update(file_stamp(&meta)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    hash.update(b"gone");
                }
                Err(_) => return None,
            }
        }
        hash.update([0]);
    }
    Some(crate::lower_hex(&hash.finalize()))
}

/// The kind, size, modification time and mode of a file, as bytes.
fn file_stamp(meta: &std::fs::Metadata) -> Vec<u8> {
    let kind: &[u8] = if meta.file_type().is_symlink() {
        b"link"
    } else if meta.is_file() {
        b"file"
    } else {
        b"other"
    };
    let mut out = kind.to_vec();
    out.extend(meta.len().to_le_bytes());
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos());
    out.extend(modified.to_le_bytes());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        out.extend(meta.permissions().mode().to_le_bytes());
    }
    out
}

/// New untracked ignore files that the owner may accept into a run's baseline, with the
/// hash of each, and the hash of each file that they hide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Candidates {
    pub ignore_files: BTreeMap<String, String>,
    pub hidden: BTreeMap<String, String>,
}

/// Reads the untracked ignore files `paths` at `top` and the files that they hide.
pub fn candidates(top: &Path, paths: &[String]) -> Result<Candidates, Error> {
    let reader = GitReader::open(top).map_err(failure)?;
    let mut ignore_files = BTreeMap::new();
    for path in paths {
        if !is_ignore_file(path) || is_run_file(path) {
            return Err(Error::new(
                "uncommitted-changes",
                format!("{path} is not an ignore file that a baseline can accept."),
                "Commit or remove the file, then retry.",
            ));
        }
        ignore_files.insert(path.clone(), digest(top, path)?);
    }
    let sources: BTreeSet<String> = ignore_files.keys().cloned().collect();
    let hidden = hidden(&reader, top, &sources, LIMITS)?;
    if hidden.len() > LIMITS.files {
        return Err(Error::new(
            "uncommitted-changes",
            format!(
                "Ignore sources hide more than {} untracked files, too many to check: {}.",
                LIMITS.files,
                sources.into_iter().collect::<Vec<_>>().join(", ")
            ),
            LIMIT_NEXT,
        ));
    }
    Ok(Candidates {
        ignore_files,
        hidden,
    })
}

impl Baseline {
    /// A baseline that saves nothing, for a run whose `start` found nothing to save.
    pub fn empty() -> Self {
        Self {
            schema: SCHEMA.to_owned(),
            ignore_files: BTreeMap::new(),
            hidden: BTreeMap::new(),
            local_ignored: BTreeMap::new(),
            refused_local: BTreeMap::new(),
        }
    }

    /// Adds `accepted` when the files at `top` still match it byte for byte: the same
    /// ignore files, and the same hidden files. Any difference refuses and adds nothing.
    pub fn accept(&mut self, top: &Path, accepted: &Candidates) -> Result<(), Error> {
        let paths: Vec<String> = accepted.ignore_files.keys().cloned().collect();
        if candidates(top, &paths)? != *accepted {
            return Err(Error::new(
                "uncommitted-changes",
                format!(
                    "The ignore files or the files they hide changed after the owner was asked: {}.",
                    paths.join(", ")
                ),
                "Call done again, so that the core asks the owner about the current files.",
            ));
        }
        if self.hidden.len() + self.local_ignored.len() + accepted.hidden.len() > LIMITS.files {
            return Err(Error::new(
                "uncommitted-changes",
                format!(
                    "Ignore sources hide more than {} untracked files, too many to check: {}.",
                    LIMITS.files,
                    paths.join(", ")
                ),
                LIMIT_NEXT,
            ));
        }
        self.ignore_files.extend(accepted.ignore_files.clone());
        self.hidden.extend(accepted.hidden.clone());
        Ok(())
    }

    /// True when no untracked ignore file and no locally hidden path was saved.
    pub fn is_empty(&self) -> bool {
        self.ignore_files.is_empty() && self.local_ignored.is_empty()
    }

    /// A start repair must not commit an untracked root ignore file as its own work.
    pub fn exclude_root_ignore(&mut self) {
        self.ignore_files.remove(".gitignore");
    }

    /// Saved untracked ignore files and their digests.
    pub fn ignore_files(&self) -> &BTreeMap<String, String> {
        &self.ignore_files
    }

    /// Saved files hidden by untracked ignore files and their digests.
    pub fn hidden(&self) -> &BTreeMap<String, String> {
        &self.hidden
    }

    /// Saved untracked paths hidden only by a clone-local source.
    pub fn local_ignored(&self) -> &BTreeMap<String, LocalFile> {
        &self.local_ignored
    }

    /// Locally hidden paths that `start` refused (such as `.adlc/changes/`), with their source.
    pub fn refused_local(&self) -> &BTreeMap<String, String> {
        &self.refused_local
    }

    /// Says why a listed path is a change when only a local source hides it.
    pub fn explain(&self, path: &str) -> String {
        if let Some(file) = self.local_ignored.get(path) {
            format!(
                "{path} (changed since start; ignored only by {})",
                file.source
            )
        } else if let Some(source) = self.refused_local.get(path) {
            format!("{path} (ignored only by {source})")
        } else {
            path.to_owned()
        }
    }

    /// True when `path` matches a saved key that [`Self::exempt`] could exempt.
    pub fn may_exempt(&self, path: &str) -> bool {
        let trimmed = path.trim_end_matches('/');
        if self.ignore_files.contains_key(trimmed)
            || self.hidden.contains_key(trimmed)
            || self.local_ignored.contains_key(trimmed)
        {
            return true;
        }
        let mut with_slash = String::with_capacity(trimmed.len() + 1);
        with_slash.push_str(trimmed);
        with_slash.push('/');
        self.local_ignored.contains_key(&with_slash)
    }

    /// Drops saved, unchanged ignore files and locally hidden files from `untracked`.
    /// Adds to `changed` each file the ignore files hide that is new or changed since
    /// start.
    pub fn apply(
        &self,
        reader: &GitReader,
        top: &Path,
        untracked: &mut Vec<String>,
        changed: &mut Vec<String>,
    ) -> Result<(), Error> {
        let (exempt, local) = self.unchanged(top, untracked)?;
        untracked.retain(|path| !exempt.contains(path) && !local.contains(path));
        if exempt.is_empty() {
            return Ok(());
        }
        for (path, now) in hidden(reader, top, &exempt, LIMITS)? {
            if self.hidden.get(&path) != Some(&now) {
                changed.push(path);
            }
        }
        Ok(())
    }

    /// The untracked paths that [`Baseline::apply`] exempts now: saved, unchanged
    /// ignore files and locally hidden files, and each file that those ignore files
    /// hide whose hash is unchanged.
    pub fn exempt(&self, top: &Path) -> Result<BTreeSet<String>, Error> {
        let reader = GitReader::open(top).map_err(failure)?;
        let untracked = reader.untracked().map_err(failure)?;
        let (sources, mut out) = self.unchanged(top, &untracked)?;
        for (path, now) in hidden(&reader, top, &sources, LIMITS)? {
            if self.hidden.get(&path) == Some(&now) {
                out.insert(path);
            }
        }
        out.extend(sources);
        Ok(out)
    }

    /// The saved ignore files, then the saved locally hidden files, in `untracked`
    /// whose hash is unchanged since start.
    fn unchanged(
        &self,
        top: &Path,
        untracked: &[String],
    ) -> Result<(BTreeSet<String>, BTreeSet<String>), Error> {
        let mut exempt = BTreeSet::new();
        let mut local = BTreeSet::new();
        for path in untracked {
            if is_ignore_file(path) {
                if let Some(saved) = self.ignore_files.get(path)
                    && *saved == digest(top, path)?
                {
                    exempt.insert(path.clone());
                }
            } else if let Some(saved) = self.local_ignored.get(path)
                && !is_run_file(path)
                && saved.hash == local_digest(top, path)?
            {
                local.insert(path.clone());
            }
        }
        Ok((exempt, local))
    }
}

/// The untracked files that `sources` hide, with their hashes.
fn hidden(
    reader: &GitReader,
    top: &Path,
    sources: &BTreeSet<String>,
    limits: Limits,
) -> Result<BTreeMap<String, String>, Error> {
    let mut out = BTreeMap::new();
    if sources.is_empty() {
        return Ok(out);
    }
    let names = || sources.iter().cloned().collect::<Vec<_>>().join(", ");
    let too_many = || {
        Error::new(
            "uncommitted-changes",
            format!(
                "Untracked ignore files hide more than {} files, too many to check: {}.",
                limits.files,
                names()
            ),
            LIMIT_NEXT,
        )
    };
    // The reader passes `--literal-pathspecs`, so a folder name is never a pattern.
    let listing = |extra: &[&str]| -> Result<Vec<String>, Error> {
        let mut args = vec![
            "ls-files",
            "--others",
            "--ignored",
            "-z",
            "--exclude-per-directory=.gitignore",
        ];
        args.extend(extra);
        let paths = paths(&git(reader, &args, None, limits)?)?;
        if paths.len() > limits.entries {
            return Err(Error::new(
                "uncommitted-changes",
                format!(
                    "Git lists more than {} ignored paths, too many to check for: {}.",
                    limits.entries,
                    names()
                ),
                LIMIT_NEXT,
            ));
        }
        Ok(paths)
    };
    let ignored = listing(&["--directory"])?;
    let matches = git(
        reader,
        &["check-ignore", "-v", "-z", "--non-matching", "--stdin"],
        Some(check_input(&ignored)),
        limits,
    )?;
    let (mut files, mut folders) = (Vec::new(), Vec::new());
    for Record { source, path, .. } in records(&matches, &ignored, true)? {
        // Tracked ignore files, unmatched folders and new untracked ignore files do not
        // hide a change from a saved file. An unexpected source counts, to stay strict.
        let counts = sources.contains(&source) || (!source.is_empty() && !is_ignore_file(&source));
        if !counts || sources.contains(&path) {
            continue;
        }
        if path.ends_with('/') {
            folders.push(path);
        } else {
            files.push(path);
        }
        if files.len() > limits.files {
            return Err(too_many());
        }
    }
    for batch in batches(&folders, limits.batch) {
        let mut extra = vec!["--"];
        extra.extend(batch.iter().map(String::as_str));
        for path in listing(&extra)? {
            if !batch.iter().any(|folder| path.starts_with(folder.as_str())) {
                return Err(malformed(&format!(
                    "{path} is outside the folders that were listed"
                )));
            }
            if !sources.contains(&path) {
                files.push(path);
            }
        }
        if files.len() > limits.files {
            return Err(too_many());
        }
    }
    for path in files {
        // Git lists a nested repository as one `path/` entry and never descends into it.
        let digest = local_digest(top, &path)?;
        out.insert(path, digest);
    }
    Ok(out)
}

/// Splits `folders` into groups whose names hold at most `bytes` bytes, so that no
/// command line grows too long. A longer single name forms its own group.
fn batches(folders: &[String], bytes: usize) -> Vec<&[String]> {
    let mut out = Vec::new();
    let (mut start, mut size) = (0, 0);
    for (index, folder) in folders.iter().enumerate() {
        if index > start && size + folder.len() > bytes {
            out.push(&folders[start..index]);
            (start, size) = (index, 0);
        }
        size += folder.len();
    }
    if start < folders.len() {
        out.push(&folders[start..]);
    }
    out
}

/// The `check-ignore --stdin -z` input for `paths`. The `./` prefix keeps a path that
/// starts with `:` from being read as pathspec magic.
fn check_input(paths: &[String]) -> Vec<u8> {
    paths
        .iter()
        .flat_map(|path| b"./".iter().copied().chain(path.bytes()).chain([0]))
        .collect()
}

/// One `check-ignore -v -z` record. Empty `source` and `pattern` mean no rule matched.
#[derive(Debug, PartialEq)]
struct Record {
    source: String,
    pattern: String,
    path: String,
}

/// Parses `check-ignore -v -z` output for the paths that [`check_input`] sent. Git
/// answers in input order. With `every`, it answers each path once (`--non-matching`).
fn records(output: &[u8], sent: &[String], every: bool) -> Result<Vec<Record>, Error> {
    let mut fields = fields(output)?;
    if fields.pop().is_none_or(|last| !last.is_empty()) || !fields.len().is_multiple_of(4) {
        return Err(malformed("git check-ignore wrote an incomplete record"));
    }
    let mut expected = sent.iter();
    let mut out = Vec::with_capacity(fields.len() / 4);
    for record in fields.chunks_exact(4) {
        let [source, line, pattern, path] = record else {
            unreachable!("chunks hold four fields");
        };
        let Some(path) = path.strip_prefix("./") else {
            return Err(malformed(&format!("{path} is not a path that was sent")));
        };
        let known = if every {
            expected.next().is_some_and(|next| next == path)
        } else {
            expected.any(|next| next == path)
        };
        let matched = !source.is_empty();
        let well_formed = matched != line.is_empty()
            && matched != pattern.is_empty()
            && line.bytes().all(|byte| byte.is_ascii_digit());
        if !known || !well_formed {
            return Err(malformed(&format!(
                "the record for {path} does not match the paths that were sent"
            )));
        }
        out.push(Record {
            source: source.clone(),
            pattern: pattern.clone(),
            path: path.to_owned(),
        });
    }
    if every && expected.next().is_some() {
        return Err(malformed("git check-ignore did not answer every path"));
    }
    Ok(out)
}

/// The paths in NUL-terminated `ls-files -z` output. Each one must be relative, with
/// no empty, `.` or `..` part. A folder ends in `/`.
fn paths(output: &[u8]) -> Result<Vec<String>, Error> {
    let mut paths = fields(output)?;
    if paths.pop().is_none_or(|last| !last.is_empty()) {
        return Err(malformed("git ls-files wrote an incomplete path"));
    }
    for path in &paths {
        let body = path.strip_suffix('/').unwrap_or(path);
        if body.is_empty()
            || body
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return Err(malformed(&format!("{path:?} is not a relative path")));
        }
    }
    Ok(paths)
}

fn malformed(detail: &str) -> Error {
    Error::new(
        "evidence",
        format!("Cannot check ignored files: {detail}."),
        "Check that `git --version` runs a standard Git build, then retry.",
    )
}

/// NUL-separated fields, keeping empty ones and refusing lossy paths.
fn fields(bytes: &[u8]) -> Result<Vec<String>, Error> {
    bytes
        .split(|byte| *byte == 0)
        .map(|field| {
            std::str::from_utf8(field).map(str::to_owned).map_err(|_| {
                Error::new(
                    "uncommitted-changes",
                    "Cannot safely check an ignored path or rule that is not UTF-8.",
                    "Rename or remove the path, or repair the ignore rule, then retry.",
                )
            })
        })
        .collect()
}

/// Runs git with the same ignore rules as the untracked-file listing.
fn git(
    reader: &GitReader,
    args: &[&str],
    input: Option<Vec<u8>>,
    limits: Limits,
) -> Result<Vec<u8>, Error> {
    let mut command = if args[0] == "check-ignore" {
        reader.check_ignore_command()
    } else {
        reader.command()
    };
    command
        .args([
            "-c",
            if cfg!(windows) {
                "core.excludesFile=NUL"
            } else {
                "core.excludesFile=/dev/null"
            },
            "-c",
            "core.ignoreCase=false",
        ])
        .args(args);
    let output = run(&mut command, input.as_deref().unwrap_or_default(), limits)?;
    // check-ignore exits 1 when it matched nothing.
    let matched_nothing = args[0] == "check-ignore" && output.status.code() == Some(1);
    if !output.status.success() && !matched_nothing {
        return Err(Error::new(
            "evidence",
            String::from_utf8_lossy(&output.stderr).trim(),
            "Fix the git error, then retry.",
        ));
    }
    Ok(output.stdout)
}

fn size(bytes: usize) -> String {
    const MIB: usize = 1024 * 1024;
    if bytes.is_multiple_of(MIB) {
        format!("{} MiB", bytes / MIB)
    } else {
        format!("{bytes} bytes")
    }
}

/// Runs a git command with at most `limits.bytes` of output. Git is killed and reaped
/// when it writes more.
fn run(command: &mut Command, input: &[u8], limits: Limits) -> Result<std::process::Output, Error> {
    command.stdin(Stdio::piped());
    crate::git_output_limited(command, input, limits.bytes).map_err(|error| {
        if error.kind() == std::io::ErrorKind::FileTooLarge {
            Error::new(
                "uncommitted-changes",
                format!(
                    "Git wrote more than {} of ignored paths, too many to check.",
                    size(limits.bytes)
                ),
                LIMIT_NEXT,
            )
        } else {
            Error::new(
                "evidence",
                format!("Cannot run git: {error}."),
                "Fix the cause that the message names, then retry.",
            )
        }
    })
}

const MAX_GITFILE_BYTES: u64 = 64 * 1024;

/// Hashes an ignored entry: a nested repository fingerprint for folder entries (`path/`),
/// or a file/link digest otherwise. A folder entry without a `.git` entry refuses.
fn local_digest(top: &Path, path: &str) -> Result<String, Error> {
    if path.ends_with('/') {
        nested_repo_digest(top, path)
    } else {
        digest(top, path)
    }
}

/// Fingerprints a nested repository by its kind, `.git` entry (folder or gitfile bytes)
/// and HEAD commit (`unborn` when HEAD has no commit). Never walks the nested tree.
fn nested_repo_digest(top: &Path, path: &str) -> Result<String, Error> {
    let trimmed = path.trim_end_matches('/');
    let dir = top.join(trimmed);
    let unreadable = |detail: String| {
        Error::new(
            "uncommitted-changes",
            format!("Cannot read nested repository {path}: {detail}."),
            "Move the nested repository out of the checkout, or repair it, then retry.",
        )
    };
    let dir_meta =
        std::fs::symlink_metadata(&dir).map_err(|error| unreadable(error.to_string()))?;
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        return Err(unreadable("not a regular folder".into()));
    }
    let dot_git = dir.join(".git");
    let dot_git_meta = std::fs::symlink_metadata(&dot_git).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            unreadable("it is a folder without a .git entry".into())
        } else {
            unreadable(error.to_string())
        }
    })?;
    let (kind, gitfile_bytes): (&[u8], Vec<u8>) = if dot_git_meta.file_type().is_symlink() {
        return Err(unreadable(".git is a symlink".into()));
    } else if dot_git_meta.is_dir() {
        (b"dir", Vec::new())
    } else if dot_git_meta.is_file() {
        let file = std::fs::File::open(&dot_git).map_err(|error| unreadable(error.to_string()))?;
        let mut bytes = Vec::new();
        file.take(MAX_GITFILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| unreadable(error.to_string()))?;
        if bytes.len() as u64 > MAX_GITFILE_BYTES {
            return Err(unreadable(format!(
                ".git file is larger than {MAX_GITFILE_BYTES} bytes"
            )));
        }
        (b"file", bytes)
    } else {
        return Err(unreadable(".git is not a regular file or folder".into()));
    };
    let head = nested_repo_head(&dir, path)?;
    let mut hash = Sha256::new();
    hash.update(b"nested-repo\0");
    hash.update(kind);
    hash.update(b"\0");
    hash.update(&gitfile_bytes);
    hash.update(b"\0");
    hash.update(head.as_bytes());
    Ok(crate::lower_hex(&hash.finalize()))
}

fn nested_repo_head(dir: &Path, path: &str) -> Result<String, Error> {
    let git_io = |error: std::io::Error| {
        Error::new(
            "evidence",
            format!("Cannot run git: {error}."),
            "Fix the cause that the message names, then retry.",
        )
    };
    let mut rev = crate::git_read_command(dir).map_err(failure)?;
    rev.args(["rev-parse", "--verify", "--quiet", "HEAD"]);
    let output = crate::git_output(&mut rev, &[]).map_err(git_io)?;
    if output.status.success() {
        let head = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if !head.is_empty() {
            return Ok(head);
        }
    }
    let mut sym = crate::git_read_command(dir).map_err(failure)?;
    sym.args(["symbolic-ref", "--quiet", "HEAD"]);
    let sym_out = crate::git_output(&mut sym, &[]).map_err(git_io)?;
    if sym_out.status.success() && !String::from_utf8_lossy(&sym_out.stdout).trim().is_empty() {
        return Ok("unborn".to_owned());
    }
    Err(Error::new(
        "uncommitted-changes",
        format!("Cannot read HEAD of nested repository {path}."),
        "Move the nested repository out of the checkout, or repair it, then retry.",
    ))
}

/// Hashes a file's kind, execute bit and bytes, or a link's target.
fn digest(top: &Path, path: &str) -> Result<String, Error> {
    let disk = top.join(path);
    let unreadable = |error: std::io::Error| {
        Error::new(
            "uncommitted-changes",
            format!("Cannot read {path}: {error}."),
            "Make the file readable or remove it, then retry.",
        )
    };
    let metadata = std::fs::symlink_metadata(&disk).map_err(unreadable)?;
    let mut hash = Sha256::new();
    if metadata.file_type().is_symlink() {
        hash.update(b"link\0");
        let target = std::fs::read_link(&disk).map_err(unreadable)?;
        hash.update(target.as_os_str().as_encoded_bytes());
    } else if metadata.is_file() {
        #[cfg(unix)]
        let executable = {
            use std::os::unix::fs::PermissionsExt;
            metadata.permissions().mode() & 0o111 != 0
        };
        #[cfg(not(unix))]
        let executable = false;
        hash.update(if executable { b"exec\0" } else { b"file\0" });
        let mut file = std::fs::File::open(&disk).map_err(unreadable)?;
        let mut buffer = [0; 64 * 1024];
        loop {
            let count = match file.read(&mut buffer) {
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                other => other.map_err(unreadable)?,
            };
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
        }
    } else if metadata.is_dir() {
        // Only a nested repository may stand for a whole folder; see [`nested_repo_digest`].
        return Err(Error::new(
            "uncommitted-changes",
            format!("Cannot check {path}: it is a folder, not a file or a nested repository."),
            "Remove the folder, or move it out of the checkout, then retry.",
        ));
    } else {
        hash.update(b"other\0");
    }
    Ok(crate::lower_hex(&hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use adlc_conformance::{fixture::Scratch, test_env};

    fn write(dir: &Path, path: &str, text: &str) {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn repo() -> Scratch {
        let tmp = Scratch::temp("ignore-baseline");
        let top: &Path = &tmp;
        test_env::git_in(top, &["init", "--quiet"]).unwrap();
        test_env::git_in(top, &["config", "user.name", "Test"]).unwrap();
        test_env::git_in(top, &["config", "user.email", "test@example.invalid"]).unwrap();
        write(top, ".gitignore", "*.log\n");
        test_env::git_in(top, &["add", ".gitignore"]).unwrap();
        test_env::git_in(top, &["commit", "--quiet", "-m", "base"]).unwrap();
        write(
            top,
            ".opencode/.gitignore",
            "deps\nsettings.json\n.gitignore\n",
        );
        write(top, ".opencode/settings.json", "{}\n");
        write(top, ".opencode/deps/a/lib.txt", "a\n");
        write(top, "debug.log", "committed rules hide this\n");
        tmp
    }

    #[test]
    fn a_tool_owns_a_folder_only_when_its_own_ignore_file_hides_all_of_it_and_git_tracks_none_of_it()
     {
        // (case, ignore file, its bytes, a file that git tracks, tool-owned)
        let cases = [
            (
                "ignores everything",
                ".husky/_/.gitignore",
                "*\n",
                None,
                true,
            ),
            (
                "a comment, then everything",
                ".venv/.gitignore",
                "# created by a tool\n*\n",
                None,
                true,
            ),
            ("anchored", ".mypy_cache/.gitignore", "/*\n", None, true),
            ("not every file", ".tool/.gitignore", "deps/\n", None, false),
            ("a negation", ".tool/.gitignore", "*\n!keep\n", None, false),
            (
                "a tracked file",
                ".hooks/_/.gitignore",
                "*\n",
                Some(".hooks/_/run.sh"),
                false,
            ),
            (
                "the run folder",
                ".adlc/changes/x/.gitignore",
                "*\n",
                None,
                false,
            ),
            (
                "an escaped space",
                ".tool/.gitignore",
                "*\\ \n",
                None,
                false,
            ),
        ];
        for (case, path, text, tracked, owned) in cases {
            let tmp = repo();
            let top: &Path = &tmp;
            if let Some(tracked) = tracked {
                write(top, tracked, "tracked\n");
                test_env::git_in(top, &["add", "--force", tracked]).unwrap();
                test_env::git_in(top, &["commit", "--quiet", "-m", "tracked"]).unwrap();
            }
            write(top, path, text);
            let folder = format!("{}/", path.rsplit_once('/').unwrap().0);
            write(top, &format!("{folder}file"), "tool data\n");
            let found = tool_owned_now(top).unwrap();
            assert_eq!(found.contains(&folder), owned, "{case}: {found:?}");
            // A saved baseline never holds a tool-owned folder.
            let baseline = current(top, &top.join(".git")).unwrap();
            assert_eq!(!baseline.ignore_files().contains_key(path), owned, "{case}");
        }
    }

    #[test]
    fn accepted_ignore_files_bind_to_the_bytes_the_owner_was_asked_about() {
        /// A change to the files after the owner was asked.
        type Change = fn(&Path);
        // (case, change after the question, accepted)
        let cases: [(&str, Change, bool); 4] = [
            ("unchanged", |_| {}, true),
            (
                "ignore file changed",
                |top| write(top, ".hooks/_/.gitignore", "*\n!h\n"),
                false,
            ),
            (
                "hidden file changed",
                |top| write(top, ".hooks/_/h", "changed\n"),
                false,
            ),
            (
                "hidden file added",
                |top| write(top, ".hooks/_/pre-push", "new\n"),
                false,
            ),
        ];
        for (case, change, accepted) in cases {
            let tmp = repo();
            let top: &Path = &tmp;
            write(top, ".hooks/_/.gitignore", "*\n");
            write(top, ".hooks/_/h", "synthetic hook\n");
            let asked = candidates(top, &[".hooks/_/.gitignore".to_owned()]).unwrap();
            assert_eq!(
                asked.hidden.keys().collect::<Vec<_>>(),
                [".hooks/_/h"],
                "{case}"
            );
            change(top);
            let mut baseline = Baseline::empty();
            let result = baseline.accept(top, &asked);
            assert_eq!(result.is_ok(), accepted, "{case}: {result:?}");
            if accepted {
                let reader = GitReader::open(top).unwrap();
                let mut untracked = reader.untracked().unwrap();
                let mut changed = Vec::new();
                baseline
                    .apply(&reader, top, &mut untracked, &mut changed)
                    .unwrap();
                assert!(
                    !untracked.iter().any(|path| path.starts_with(".hooks/")) && changed.is_empty(),
                    "{case}: {untracked:?} {changed:?}"
                );
            } else {
                assert!(baseline.is_empty(), "{case}");
            }
        }
    }

    #[test]
    fn non_utf8_git_fields_refuse_before_they_can_be_reused_as_paths() {
        let error = fields(b"directory/\xff/\0").unwrap_err();
        assert_eq!(error.code, "uncommitted-changes");
        assert!(error.message.contains("not UTF-8"), "{error:?}");
    }

    #[test]
    fn streamed_file_digest_matches_the_original_hash_for_multiple_sizes() {
        let tmp = Scratch::temp("ignore-baseline-digest");
        let path = tmp.join("digest-fixture");
        for size in [0, 1, 65_535, 65_536, 65_537, 131_079] {
            let bytes: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            std::fs::write(&path, &bytes).unwrap();
            let mut expected = Sha256::new();
            expected.update(b"file\0");
            expected.update(&bytes);
            assert_eq!(
                digest(&tmp, "digest-fixture").unwrap(),
                crate::lower_hex(&expected.finalize())
            );
        }
    }

    #[test]
    fn folder_listings_in_small_batches_find_the_same_files() {
        let tmp = repo();
        let top: &Path = &tmp;
        let common = top.join(".git");
        write(
            top,
            ".opencode/.gitignore",
            "deps\nsettings.json\n.gitignore\ncache-*/\n",
        );
        for index in 0..5 {
            write(top, &format!(".opencode/cache-{index}/f.txt"), "x\n");
        }
        let small = Limits { batch: 1, ..LIMITS };
        assert_eq!(
            current_with(top, &common, small).unwrap(),
            current(top, &common).unwrap()
        );
        assert_eq!(current(top, &common).unwrap().hidden.len(), 7);
    }

    #[test]
    fn folder_batches_keep_order_and_respect_the_byte_limit() {
        let folders: Vec<String> = ["aa/", "bb/", "cccccc/", "d/"].map(str::to_owned).into();
        let sizes = |bytes| {
            batches(&folders, bytes)
                .iter()
                .map(|batch| batch.len())
                .collect::<Vec<_>>()
        };
        assert_eq!(sizes(6), [2, 1, 1]);
        assert_eq!(sizes(1), [1, 1, 1, 1]);
        assert_eq!(sizes(100), [4]);
        assert!(batches(&[], 10).is_empty());
    }

    #[test]
    fn each_limit_refuses_with_an_actionable_error() {
        let cases = [
            (
                Limits { files: 1, ..LIMITS },
                "uncommitted-changes",
                "more than 1 files",
            ),
            (
                Limits {
                    entries: 1,
                    ..LIMITS
                },
                "uncommitted-changes",
                "more than 1 ignored paths",
            ),
            (
                Limits {
                    bytes: 16,
                    ..LIMITS
                },
                "uncommitted-changes",
                "more than 16 bytes",
            ),
        ];
        for (limits, code, text) in cases {
            let tmp = repo();
            let error = current_with(&tmp, &tmp.join(".git"), limits).unwrap_err();
            assert_eq!(error.code, code, "{error:?}");
            assert!(error.message.contains(text), "{error:?}");
            assert!(error.next.contains("then retry"), "{error:?}");
        }
        let tmp = repo();
        let top: &Path = &tmp;
        let common = top.join(".git");
        let mut local = Limits { files: 2, ..LIMITS };
        assert!(current_with(top, &common, local).is_ok());
        write(top, ".git/info/exclude", "owner.txt\n");
        write(top, "owner.txt", "owner\n");
        let error = current_with(top, &common, local).unwrap_err();
        assert!(error.message.contains(".git/info/exclude"), "{error:?}");
        local.files = 3;
        assert!(current_with(top, &common, local).is_ok());
    }

    #[test]
    fn check_ignore_records_must_answer_the_paths_that_were_sent() {
        let sent: Vec<String> = ["a", "b/"].map(str::to_owned).into();
        assert_eq!(check_input(&sent), b"./a\0./b/\0");
        let good = b".gitignore\x003\0b/\0./a\0\0\0\0./b/\0";
        assert_eq!(
            records(good, &sent, true).unwrap(),
            [
                Record {
                    source: ".gitignore".to_owned(),
                    pattern: "b/".to_owned(),
                    path: "a".to_owned(),
                },
                Record {
                    source: String::new(),
                    pattern: String::new(),
                    path: "b/".to_owned(),
                },
            ]
        );
        assert_eq!(records(b"", &sent, false).unwrap(), []);
        assert_eq!(
            records(b".gitignore\x001\0x\0./b/\0", &sent, false)
                .unwrap()
                .len(),
            1
        );
        let bad: [&[u8]; 8] = [
            // Missing the final terminator.
            b".gitignore\x001\0x\0./a",
            // Not four fields per record.
            b".gitignore\x001\0./a\0",
            // A path without the `./` that was sent.
            b".gitignore\x001\0x\0a\0\0\0\0./b/\0",
            // Out of order.
            b"\0\0\0./b/\0\0\0\0./a\0",
            // A path that was not sent.
            b".gitignore\x001\0x\0./c\0",
            // A source without a line number.
            b".gitignore\0\0x\0./a\0\0\0\0./b/\0",
            // A line that is not a number.
            b".gitignore\0one\0x\0./a\0\0\0\0./b/\0",
            // A missing answer with --non-matching.
            b"\0\0\0./a\0",
        ];
        for output in bad {
            let error = records(output, &sent, true).unwrap_err();
            assert_eq!(error.code, "evidence", "{output:?}");
            assert!(error.message.starts_with("Cannot check ignored files"));
        }
        let error = records(b".gitignore\x001\0x\0./c\0", &sent, false).unwrap_err();
        assert_eq!(error.code, "evidence");
    }

    #[test]
    fn listed_paths_must_be_relative_and_terminated() {
        assert_eq!(paths(b"").unwrap(), Vec::<String>::new());
        assert_eq!(paths(b"a b\0[x]/\0:y\0").unwrap(), ["a b", "[x]/", ":y"]);
        for bad in [
            &b"a"[..],
            b"/abs\0",
            b"a//b\0",
            b"../a\0",
            b"a/./b\0",
            b"\0",
            b"/\0",
        ] {
            assert_eq!(paths(bad).unwrap_err().code, "evidence", "{bad:?}");
        }
    }
}
