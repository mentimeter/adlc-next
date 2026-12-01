//! Untracked ignore files that exist when a run starts, and the files they hide (#509).
//!
//! An untracked ignore file counts as a change, even when it ignores itself, so an agent
//! cannot hide work with one (§9.2). A harness can write such a file before any run, for
//! example OpenCode's `.opencode/.gitignore`. `start` saves each untracked ignore file and
//! every file it hides, with a content hash. A later clean check exempts a saved ignore
//! file only while its bytes are unchanged, and still counts each file it hides that is
//! new or changed since start.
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

use crate::{git::Repo, refusal::Refusal, state};
use adlc_evidence::GitReader;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

pub(crate) const FILE: &str = "ignore-baseline.json";
const SCHEMA: &str = "adlc.ignore-baseline/1";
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
pub(crate) struct Baseline {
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
pub(crate) struct LocalFile {
    /// `.git/info/exclude` or `core.excludesFile`.
    source: String,
    hash: String,
}

/// The next action of every refusal for a limit.
const LIMIT_NEXT: &str = "Ask the owner to remove the hidden files, or to move these ignore rules to a committed .gitignore, then retry.";

const INFO_EXCLUDE: &str = ".git/info/exclude";
const EXCLUDES_FILE: &str = "core.excludesFile";
const RUN_FILES: &str = ".adlc/changes/";

fn failure(error: adlc_evidence::Error) -> Refusal {
    Refusal::new("evidence", error.message, error.next)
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

/// The baseline a clean check uses: the current files at `start`, the saved file of
/// this branch's open run later, or `None`, which exempts nothing.
pub(crate) fn for_step(repo: &Repo, step: &str) -> Result<Option<Baseline>, Refusal> {
    if step == "start" {
        return current(repo).map(Some);
    }
    let Some(run) = repo
        .branch
        .as_deref()
        .and_then(|branch| state::find_run(&repo.common_dir, branch))
        .filter(|run| run.status == state::RunStatus::Open)
    else {
        return Ok(None);
    };
    // A missing or unreadable file exempts nothing, which is the strict rule.
    let path = state::run_dir(&repo.common_dir, &run.run).join(FILE);
    Ok(std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Baseline>(&bytes).ok())
        .filter(|baseline| baseline.schema == SCHEMA))
}

/// Saves the baseline in a new run folder. A tree without untracked ignore files and
/// without locally hidden files writes nothing.
pub(crate) fn save(dir: &Path, baseline: &Baseline) -> Result<(), Refusal> {
    if baseline.ignore_files.is_empty() && baseline.local_ignored.is_empty() {
        return Ok(());
    }
    let path = dir.join(FILE);
    let bytes = serde_json::to_vec_pretty(baseline).expect("a baseline is plain JSON");
    std::fs::write(&path, bytes).map_err(|error| {
        Refusal::new(
            "state-io",
            format!(
                "Could not write the run state at {}: {error}.",
                path.display()
            ),
            "Check that the folder is writable and the disk is not full, then repeat the request.",
        )
    })
}

pub(crate) fn current(repo: &Repo) -> Result<Baseline, Refusal> {
    current_with(repo, LIMITS)
}

fn current_with(repo: &Repo, limits: Limits) -> Result<Baseline, Refusal> {
    let reader = GitReader::open(&repo.top).map_err(failure)?;
    let mut ignore_files = BTreeMap::new();
    let mut others = Vec::new();
    for path in reader.untracked().map_err(failure)? {
        if is_ignore_file(&path) {
            let digest = digest(&repo.top, &path)?;
            ignore_files.insert(path, digest);
        } else {
            others.push(path);
        }
    }
    let sources: BTreeSet<String> = ignore_files.keys().cloned().collect();
    let hidden = hidden(&reader, &repo.top, &sources, limits)?;
    let mut accepted = BTreeMap::new();
    let mut refused_local = BTreeMap::new();
    for (path, source) in local_sources(repo, &others, limits)? {
        // A folder entry is a nested repository; its contents cannot be hashed here.
        if is_run_file(&path) || path.ends_with('/') {
            refused_local.insert(path, source);
        } else {
            accepted.insert(path, source);
        }
    }
    if hidden.len() + accepted.len() > limits.files {
        let mut names: Vec<String> = sources.into_iter().collect();
        names.extend(accepted.values().cloned().collect::<BTreeSet<_>>());
        return Err(Refusal::new(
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
        let hash = digest(&repo.top, &path)?;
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
    repo: &Repo,
    paths: &[String],
    limits: Limits,
) -> Result<BTreeMap<String, String>, Refusal> {
    let mut out = BTreeMap::new();
    if paths.is_empty() {
        return Ok(out);
    }
    let mut command = Command::new("git");
    command.current_dir(&repo.top).args([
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
            return Err(Refusal::new(
                "evidence",
                format!(
                    "Cannot check the local ignore rules: {}.",
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
                "Fix the git error, then retry.",
            ));
        }
    }
    let info_exclude = repo.common_dir.join("info").join("exclude");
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
        let file = repo.top.join(&source);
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

impl Baseline {
    /// A start repair must not commit an untracked root ignore file as its own work.
    pub(crate) fn exclude_root_ignore(&mut self) {
        self.ignore_files.remove(".gitignore");
    }

    /// The notice for the start reply that names the locally hidden files `start`
    /// accepted, or `None` when there are none.
    pub(crate) fn local_notice(&self) -> Option<String> {
        if self.local_ignored.is_empty() {
            return None;
        }
        let sources: Vec<&str> = self
            .local_ignored
            .values()
            .map(|file| file.source.as_str())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let paths: Vec<&str> = self.local_ignored.keys().map(String::as_str).collect();
        Some(format!(
            "Start accepted untracked files that only {} hides: {}. A later step counts each of them that changes.",
            sources.join(" or "),
            crate::statements::list_paths(&paths)
        ))
    }

    /// Says why a listed path is a change when only a local source hides it.
    pub(crate) fn explain(&self, path: &str) -> String {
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

    /// Drops saved, unchanged ignore files and locally hidden files from `untracked`.
    /// Adds to `changed` each file the ignore files hide that is new or changed since
    /// start.
    pub(crate) fn apply(
        &self,
        reader: &GitReader,
        top: &Path,
        untracked: &mut Vec<String>,
        changed: &mut Vec<String>,
    ) -> Result<(), Refusal> {
        let mut exempt = BTreeSet::new();
        let mut local = BTreeSet::new();
        for path in untracked.iter() {
            if is_ignore_file(path) {
                if let Some(saved) = self.ignore_files.get(path)
                    && *saved == digest(top, path)?
                {
                    exempt.insert(path.clone());
                }
            } else if let Some(saved) = self.local_ignored.get(path)
                && !is_run_file(path)
                && saved.hash == digest(top, path)?
            {
                local.insert(path.clone());
            }
        }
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
}

/// The untracked files that `sources` hide, with their hashes.
fn hidden(
    reader: &GitReader,
    top: &Path,
    sources: &BTreeSet<String>,
    limits: Limits,
) -> Result<BTreeMap<String, String>, Refusal> {
    let mut out = BTreeMap::new();
    if sources.is_empty() {
        return Ok(out);
    }
    let names = || sources.iter().cloned().collect::<Vec<_>>().join(", ");
    let too_many = || {
        Refusal::new(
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
    let listing = |extra: &[&str]| -> Result<Vec<String>, Refusal> {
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
            return Err(Refusal::new(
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
        let digest = digest(top, &path)?;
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
fn records(output: &[u8], sent: &[String], every: bool) -> Result<Vec<Record>, Refusal> {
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
fn paths(output: &[u8]) -> Result<Vec<String>, Refusal> {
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

fn malformed(detail: &str) -> Refusal {
    Refusal::new(
        "evidence",
        format!("Cannot check ignored files: {detail}."),
        "Check that `git --version` runs a standard Git build, then retry.",
    )
}

/// NUL-separated fields, keeping empty ones and refusing lossy paths.
fn fields(bytes: &[u8]) -> Result<Vec<String>, Refusal> {
    bytes
        .split(|byte| *byte == 0)
        .map(|field| {
            std::str::from_utf8(field).map(str::to_owned).map_err(|_| {
                Refusal::new(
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
) -> Result<Vec<u8>, Refusal> {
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
        return Err(Refusal::new(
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
fn run(
    command: &mut Command,
    input: &[u8],
    limits: Limits,
) -> Result<std::process::Output, Refusal> {
    command.stdin(Stdio::piped());
    adlc_evidence::git_output_limited(command, input, limits.bytes).map_err(|error| {
        if error.kind() == std::io::ErrorKind::FileTooLarge {
            Refusal::new(
                "uncommitted-changes",
                format!(
                    "Git wrote more than {} of ignored paths, too many to check.",
                    size(limits.bytes)
                ),
                LIMIT_NEXT,
            )
        } else {
            Refusal::new(
                "evidence",
                format!("Cannot run git: {error}."),
                "Install git and put it on PATH, then retry.",
            )
        }
    })
}

/// Hashes a file's kind, execute bit and bytes, or a link's target.
fn digest(top: &Path, path: &str) -> Result<String, Refusal> {
    let disk = top.join(path);
    let unreadable = |error: std::io::Error| {
        Refusal::new(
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
    } else {
        hash.update(b"other\0");
    }
    Ok(adlc_evidence::lower_hex(&hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_in(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn write(dir: &Path, path: &str, text: &str) {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// Deletes the scratch repository when a test ends.
    struct Scratch(std::path::PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A committed root ignore file, plus OpenCode's own untracked one with the
    /// files it hides.
    fn repo() -> (Scratch, Repo) {
        let top = crate::testutil::temp_repo("ignore-baseline");
        let tmp = Scratch(top.clone());
        write(&top, ".gitignore", "*.log\n");
        git_in(&top, &["add", ".gitignore"]);
        git_in(&top, &["commit", "--quiet", "-m", "base"]);
        write(
            &top,
            ".opencode/.gitignore",
            "deps\nsettings.json\n.gitignore\n",
        );
        write(&top, ".opencode/settings.json", "{}\n");
        write(&top, ".opencode/deps/a/lib.txt", "a\n");
        write(&top, "debug.log", "committed rules hide this\n");
        let repo = Repo {
            common_dir: top.join(".git"),
            top,
            branch: Some("master".to_owned()),
        };
        (tmp, repo)
    }

    fn changes(repo: &Repo, baseline: &Baseline) -> Vec<String> {
        let reader = GitReader::open(&repo.top).unwrap();
        let mut untracked = reader.untracked().unwrap();
        let mut changed = Vec::new();
        baseline
            .apply(&reader, &repo.top, &mut untracked, &mut changed)
            .unwrap();
        changed.extend(untracked);
        changed.sort();
        changed
    }

    #[test]
    fn start_saves_the_ignore_file_and_the_files_it_hides_but_not_committed_ignores() {
        let (_tmp, repo) = repo();
        let baseline = current(&repo).unwrap();
        assert_eq!(
            baseline.ignore_files.keys().collect::<Vec<_>>(),
            [".opencode/.gitignore"]
        );
        assert_eq!(
            baseline.hidden.keys().collect::<Vec<_>>(),
            [".opencode/deps/a/lib.txt", ".opencode/settings.json"]
        );
        assert_eq!(changes(&repo, &baseline), Vec::<String>::new());
    }

    #[test]
    fn a_change_after_start_still_counts() {
        type Change = fn(&Path);
        let cases: [(&str, Change); 5] = [
            (".opencode/settings.json", |top| {
                write(top, ".opencode/settings.json", "{\"edited\":1}\n")
            }),
            (".opencode/deps/b.txt", |top| {
                write(top, ".opencode/deps/b.txt", "new\n")
            }),
            (".opencode/.gitignore", |top| {
                write(
                    top,
                    ".opencode/.gitignore",
                    "deps\nsettings.json\n.gitignore\nsrc\n",
                )
            }),
            ("src/.gitignore", |top| {
                write(top, "src/.gitignore", ".gitignore\n")
            }),
            ("notes.txt", |top| {
                write(top, "notes.txt", "plain untracked file\n")
            }),
        ];
        for (expected, change) in cases {
            let (_tmp, repo) = repo();
            let baseline = current(&repo).unwrap();
            change(&repo.top);
            assert!(
                changes(&repo, &baseline)
                    .iter()
                    .any(|path| path == expected),
                "{expected}: {:?}",
                changes(&repo, &baseline)
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_execute_bit_on_a_hidden_file_counts() {
        use std::os::unix::fs::PermissionsExt;
        let (_tmp, repo) = repo();
        let baseline = current(&repo).unwrap();
        let path = repo.top.join(".opencode/settings.json");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(changes(&repo, &baseline), [".opencode/settings.json"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_ignored_directory_refuses_instead_of_checking_an_alias() {
        use std::os::unix::ffi::OsStringExt;
        let (_tmp, repo) = repo();
        write(&repo.top, ".opencode/.gitignore", ".gitignore\n*/\n");
        let baseline = current(&repo).unwrap();
        let invalid = repo
            .top
            .join(".opencode")
            .join(std::ffi::OsString::from_vec(vec![0xff]));
        if let Err(error) = std::fs::create_dir_all(&invalid) {
            // APFS rejects byte names that are not UTF-8. The byte parser test
            // below still exercises the fail-closed path on those filesystems.
            #[cfg(target_os = "macos")]
            if error.raw_os_error() == Some(92) {
                assert!(fields(b"directory/\xff/\0").is_err());
                eprintln!(
                    "This filesystem rejects non-UTF-8 names; checked the raw Git fields instead."
                );
                return;
            }
            panic!("cannot create synthetic path: {error}");
        }
        std::fs::write(invalid.join("new.txt"), "new\n").unwrap();
        write(&repo.top, ".opencode/�/different.txt", "alias\n");
        let reader = GitReader::open(&repo.top).unwrap();
        let mut untracked = reader.untracked().unwrap();
        let error = baseline
            .apply(&reader, &repo.top, &mut untracked, &mut Vec::new())
            .unwrap_err();
        assert_eq!(error.code, "uncommitted-changes");
        assert!(error.message.contains("not UTF-8"), "{error:?}");
    }

    #[test]
    fn non_utf8_git_fields_refuse_before_they_can_be_reused_as_paths() {
        let error = fields(b"directory/\xff/\0").unwrap_err();
        assert_eq!(error.code, "uncommitted-changes");
        assert!(error.message.contains("not UTF-8"), "{error:?}");
    }

    #[test]
    fn streamed_file_digest_matches_the_original_hash_for_multiple_sizes() {
        let (_tmp, repo) = repo();
        let path = repo.top.join("digest-fixture");
        for size in [0, 1, 65_535, 65_536, 65_537, 131_079] {
            let bytes: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            std::fs::write(&path, &bytes).unwrap();
            let mut expected = Sha256::new();
            expected.update(b"file\0");
            expected.update(&bytes);
            assert_eq!(
                digest(&repo.top, "digest-fixture").unwrap(),
                adlc_evidence::lower_hex(&expected.finalize())
            );
        }
    }

    #[test]
    fn start_saves_files_that_only_a_local_source_hides_and_later_checks_count_changes() {
        let (_tmp, repo) = repo();
        write(&repo.top, ".git/info/exclude", "bin/x.mjs\n");
        write(&repo.top, "bin/x.mjs", "owner tool\n");
        let baseline = current(&repo).unwrap();
        assert_eq!(
            baseline.local_ignored.get("bin/x.mjs").map(|f| &f.source),
            Some(&INFO_EXCLUDE.to_owned())
        );
        assert_eq!(changes(&repo, &baseline), Vec::<String>::new());
        assert!(
            baseline
                .local_notice()
                .unwrap()
                .contains(".git/info/exclude hides: bin/x.mjs."),
            "{:?}",
            baseline.local_notice()
        );
        // A rule added after start hides nothing.
        write(&repo.top, ".git/info/exclude", "bin/x.mjs\nbin/y.mjs\n");
        write(&repo.top, "bin/y.mjs", "agent file\n");
        assert_eq!(changes(&repo, &baseline), ["bin/y.mjs"]);
        std::fs::remove_file(repo.top.join("bin/y.mjs")).unwrap();
        write(&repo.top, "bin/x.mjs", "edited\n");
        assert_eq!(changes(&repo, &baseline), ["bin/x.mjs"]);
        assert_eq!(
            baseline.explain("bin/x.mjs"),
            "bin/x.mjs (changed since start; ignored only by .git/info/exclude)"
        );
    }

    #[test]
    fn a_configured_excludes_file_is_named_as_the_source() {
        let (_tmp, repo) = repo();
        write(&repo.top, ".git/local-ignore", "scratch.txt\n");
        git_in(
            &repo.top,
            &["config", "core.excludesFile", ".git/local-ignore"],
        );
        write(&repo.top, "scratch.txt", "owner notes\n");
        let baseline = current(&repo).unwrap();
        assert_eq!(
            baseline.local_ignored.get("scratch.txt").map(|f| &f.source),
            Some(&EXCLUDES_FILE.to_owned())
        );
        assert_eq!(changes(&repo, &baseline), Vec::<String>::new());
    }

    #[test]
    fn run_files_and_negated_paths_are_never_saved() {
        let (_tmp, repo) = repo();
        write(&repo.top, ".git/info/exclude", ".adlc/\nkept.txt\n");
        write(&repo.top, ".adlc/changes/old/spec.md", "old run\n");
        write(&repo.top, "src/.gitignore", "!kept.txt\n.gitignore\n");
        write(&repo.top, "src/kept.txt", "visible\n");
        let baseline = current(&repo).unwrap();
        assert!(baseline.local_ignored.is_empty(), "{baseline:?}");
        assert_eq!(
            baseline.explain(".adlc/changes/old/spec.md"),
            ".adlc/changes/old/spec.md (ignored only by .git/info/exclude)"
        );
        assert!(
            changes(&repo, &baseline)
                .iter()
                .any(|path| path == ".adlc/changes/old/spec.md"),
            "{:?}",
            changes(&repo, &baseline)
        );
    }

    #[test]
    fn a_saved_baseline_keeps_local_files_and_reads_older_files() {
        let (_tmp, repo) = repo();
        std::fs::remove_file(repo.top.join(".opencode/.gitignore")).unwrap();
        write(&repo.top, ".git/info/exclude", ".opencode/\n");
        let baseline = current(&repo).unwrap();
        assert!(baseline.ignore_files.is_empty());
        let dir = repo.top.join(".git/run");
        std::fs::create_dir_all(&dir).unwrap();
        save(&dir, &baseline).unwrap();
        let saved: Baseline =
            serde_json::from_slice(&std::fs::read(dir.join(FILE)).unwrap()).unwrap();
        assert_eq!(saved, baseline);
        let older = format!(r#"{{"schema":"{SCHEMA}","ignoreFiles":{{}},"hidden":{{}}}}"#);
        let older: Baseline = serde_json::from_str(&older).unwrap();
        assert!(older.local_ignored.is_empty());
    }

    /// Names that git could read as pathspec magic or patterns keep their meaning.
    #[cfg(unix)]
    #[test]
    fn unusual_names_are_saved_and_checked_literally() {
        let (_tmp, repo) = repo();
        write(
            &repo.top,
            ".opencode/.gitignore",
            "deps\nsettings.json\n.gitignore\n:foo\n:(glob)x\n\\[ab\\]/\n\\*/\nsp ace/\n",
        );
        for path in [
            ".opencode/:foo",
            ".opencode/:(glob)x",
            ".opencode/[ab]/in.txt",
            ".opencode/*/star.txt",
            ".opencode/sp ace/in.txt",
        ] {
            write(&repo.top, path, "synthetic\n");
        }
        let baseline = current(&repo).unwrap();
        assert_eq!(
            baseline.hidden.keys().collect::<Vec<_>>(),
            [
                ".opencode/*/star.txt",
                ".opencode/:(glob)x",
                ".opencode/:foo",
                ".opencode/[ab]/in.txt",
                ".opencode/deps/a/lib.txt",
                ".opencode/settings.json",
                ".opencode/sp ace/in.txt",
            ]
        );
        assert_eq!(changes(&repo, &baseline), Vec::<String>::new());
        write(&repo.top, ".opencode/:foo", "edited\n");
        write(&repo.top, ".opencode/*/new.txt", "new\n");
        assert_eq!(
            changes(&repo, &baseline),
            [".opencode/*/new.txt", ".opencode/:foo"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_colon_name_that_only_a_local_source_hides_keeps_its_meaning() {
        let (_tmp, repo) = repo();
        write(&repo.top, ".git/info/exclude", "/:tool.mjs\n");
        write(&repo.top, ":tool.mjs", "owner tool\n");
        write(&repo.top, "tool.mjs", "not excluded\n");
        let baseline = current(&repo).unwrap();
        assert_eq!(
            baseline.local_ignored.keys().collect::<Vec<_>>(),
            [":tool.mjs"]
        );
    }

    #[test]
    fn folder_listings_in_small_batches_find_the_same_files() {
        let (_tmp, repo) = repo();
        write(
            &repo.top,
            ".opencode/.gitignore",
            "deps\nsettings.json\n.gitignore\ncache-*/\n",
        );
        for index in 0..5 {
            write(&repo.top, &format!(".opencode/cache-{index}/f.txt"), "x\n");
        }
        let small = Limits { batch: 1, ..LIMITS };
        assert_eq!(current_with(&repo, small).unwrap(), current(&repo).unwrap());
        assert_eq!(current(&repo).unwrap().hidden.len(), 7);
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
            let (_tmp, repo) = repo();
            let error = current_with(&repo, limits).unwrap_err();
            assert_eq!(error.code, code, "{error:?}");
            assert!(error.message.contains(text), "{error:?}");
            assert!(error.next.contains("then retry"), "{error:?}");
        }
        let (_tmp, repo) = repo();
        let mut local = Limits { files: 2, ..LIMITS };
        assert!(current_with(&repo, local).is_ok());
        write(&repo.top, ".git/info/exclude", "owner.txt\n");
        write(&repo.top, "owner.txt", "owner\n");
        let error = current_with(&repo, local).unwrap_err();
        assert!(error.message.contains(".git/info/exclude"), "{error:?}");
        local.files = 3;
        assert!(current_with(&repo, local).is_ok());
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

    #[test]
    fn a_run_without_a_saved_baseline_exempts_nothing() {
        let (_tmp, repo) = repo();
        assert_eq!(for_step(&repo, "build").unwrap(), None);
    }
}
